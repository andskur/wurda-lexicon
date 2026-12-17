//! Integration tests for the end-to-end SF-381 builder pipeline, exports, and diff reports.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::Connection;
use serde_json::Value;
use sha2::{Digest, Sha256};
use wurda_lexicon::{Pack, PackError, Resolution};
use wurda_lexicon_builder::{
    BuildMode, BuildRequest, DataRepoLayout, ZSTD_COMPRESSION_LEVEL, run_build,
};

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "wurda-lexicon-test-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).expect("create temp test dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sha256_hex_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(64);
    for b in Sha256::digest(bytes) {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn write_extract_fixture(dir: &Path, jsonl_lines: &[&str]) -> (PathBuf, String, String) {
    let raw = if jsonl_lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", jsonl_lines.join("\n"))
    };
    let content_sha = sha256_hex_bytes(raw.as_bytes());
    let zst_bytes = zstd::stream::encode_all(raw.as_bytes(), ZSTD_COMPRESSION_LEVEL)
        .expect("encode extract fixture zst");
    let compressed_sha = sha256_hex_bytes(&zst_bytes);
    let extract_path = dir.join("gem-pro-2026-10-01.jsonl.zst");
    fs::write(&extract_path, &zst_bytes).expect("write extract zst");
    (extract_path, compressed_sha, content_sha)
}

fn write_repo_files(
    root: &Path,
    compressed_sha: &str,
    content_sha: &str,
    fail_on_diff: bool,
    works_yaml: &str,
    reviewers_yaml: &str,
    curated_files: &[(&str, &str)],
) -> DataRepoLayout {
    fs::create_dir_all(root.join("config")).expect("config dir");
    fs::create_dir_all(root.join("ids")).expect("ids dir");
    fs::create_dir_all(root.join("curated/gem-pro")).expect("curated dir");
    fs::create_dir_all(root.join("sources")).expect("sources dir");

    let build_toml = format!(
        r#"[source]
name = "English Wiktionary via kaikki.org (wiktextract)"
dump_date = "2026-10-01"
extracted = "2026-10-30"
wiktextract_commit = "19f9a30"
extract = "gem-pro-2026-10-01.jsonl.zst"
extract_sha256 = "{compressed_sha}"
extract_content_sha256 = "{content_sha}"

[language.gem-pro]
pairings = ["gem-pro.elder-futhark"]

[release]
min_sdk = "0.1.0"
fail_on_unexplained_form_differences = {fail_on_diff}
"#
    );
    fs::write(root.join("config/build.toml"), build_toml).expect("write build.toml");
    fs::write(root.join("sources/works.yaml"), works_yaml).expect("write works.yaml");
    fs::write(root.join("reviewers.yaml"), reviewers_yaml).expect("write reviewers.yaml");
    for (name, body) in curated_files {
        fs::write(root.join("curated/gem-pro").join(name), body).expect("write curated yaml");
    }
    DataRepoLayout::from_root(root, "gem-pro")
}

const SWERDA_LINE: &str = r#"{"word":"swerdą","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"n"}}],"forms":[{"form":"a-stem","tags":["class"]}],"senses":[{"glosses":["sword"]}]}"#;
const HILDIZ_LINE: &str = r#"{"word":"hildiz","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"f"}}],"forms":[{"form":"i-stem","tags":["class"]}],"senses":[{"glosses":["battle","strife"]}]}"#;
const INVALID_CHAR_LINE: &str =
    r#"{"word":"bad@word","lang_code":"gem-pro","pos":"adv","senses":[{"glosses":["bad"]}]}"#;

#[test]
fn config_schema_validates_build_toml() {
    let schema_json: Value =
        serde_json::from_str(include_str!("../../../schemas/config.schema.json"))
            .expect("parse config schema");
    let compiled = jsonschema::JSONSchema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .compile(&schema_json)
        .expect("compile config schema");

    let sample = format!(
        r#"[source]
name = "English Wiktionary via kaikki.org (wiktextract)"
dump_date = "2026-10-01"
extracted = "2026-10-30"
wiktextract_commit = "19f9a30"
extract = "gem-pro-2026-10-01.jsonl.zst"
extract_sha256 = "{}"
extract_content_sha256 = "{}"

[language.gem-pro]
pairings = ["gem-pro.elder-futhark"]

[release]
min_sdk = "0.1.0"
fail_on_unexplained_form_differences = true
"#,
        "a".repeat(64),
        "b".repeat(64)
    );
    let doc: Value = toml::from_str(&sample).expect("parse sample toml as json value");
    assert!(compiled.is_valid(&doc), "sample config must validate");

    let bad_cfg: Value =
        toml::from_str(&sample.replace("min_sdk = \"0.1.0\"", "min_sdk = \"bad\""))
            .expect("bad toml");
    assert!(!compiled.is_valid(&bad_cfg));
}

#[test]
fn end_to_end_build_produces_reproducible_pack_exports_manifest_and_diff_report() {
    let tmp = TempDirGuard::new("e2e");
    let repo_dir = tmp.path().join("repo");
    let out_v1 = tmp.path().join("out-v1");
    let out_v2 = tmp.path().join("out-v2");
    let out_v2_repeat = tmp.path().join("out-v2-repeat");

    let (extract_path, csha, uha) = write_extract_fixture(tmp.path(), &[SWERDA_LINE, HILDIZ_LINE]);
    let works = "works:\n  antonsen-2002:\n    author: Antonsen\n    title: Runes\n    year: 2002\n    publisher: Mouton\n    kind: monograph\n";
    let reviewers = "reviewers:\n  andskur:\n    name: Andrew\n";
    let repo = write_repo_files(&repo_dir, &csha, &uha, true, works, reviewers, &[]);

    // Build v1 (Release) with no previous pack.
    let res1 = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.01.15-1",
        build_date: "2027-01-15",
        mode: BuildMode::Release,
        repo: &repo,
        extract_path: &extract_path,
        output_dir: &out_v1,
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect("v1 build succeeds");

    // Persist updated ID map for v2.
    let id_map_v1 = res1
        .updated_id_map
        .as_ref()
        .expect("release updates id map");
    id_map_v1
        .write_path(&repo.id_map_path)
        .expect("write v1 ids");

    let v1_pack_bytes = fs::read(&res1.pack_path).expect("read v1 pack");
    let v1_pack = Pack::open(Arc::from(v1_pack_bytes.clone())).expect("open v1 pack");
    v1_pack.verify().expect("verify v1 pack");
    assert_eq!(v1_pack.meta().counts.entries, 2);
    assert!(v1_pack.meta().counts.forms > 0);
    assert_eq!(res1.report.counts.added_entries, 2);
    assert_eq!(res1.report.counts.entries, 2);

    // Check rune keys for *hildiz ("elder-futhark.early@1:hildiz").
    let rune_hits = v1_pack.by_rune_key("elder-futhark.early@1:hildiz");
    assert!(
        rune_hits.iter().any(|h| h.entry.id == "gem-pro/hildiz-1"),
        "hildiz must be indexed by its Elder Futhark rune key"
    );

    // Verify SQLite counts and metadata match the pack.
    let conn = Connection::open(&res1.sqlite_path).expect("open sqlite export");
    let sqlite_entries: i64 = conn
        .query_row("SELECT COUNT(*) FROM entries", [], |r| r.get(0))
        .expect("count sqlite entries");
    let sqlite_forms: i64 = conn
        .query_row("SELECT COUNT(*) FROM forms", [], |r| r.get(0))
        .expect("count sqlite forms");
    let sqlite_licence: String = conn
        .query_row("SELECT value FROM meta WHERE key = 'licence'", [], |r| {
            r.get(0)
        })
        .expect("sqlite licence");
    assert_eq!(sqlite_entries as u32, v1_pack.meta().counts.entries);
    assert_eq!(sqlite_forms as u32, v1_pack.meta().counts.forms);
    assert_eq!(sqlite_licence, "CC BY-SA 4.0");

    // Verify JSONL metadata + entry line count matches pack.
    let jsonl_text = fs::read_to_string(&res1.jsonl_path).expect("read jsonl");
    let jsonl_lines: Vec<&str> = jsonl_text.lines().collect();
    assert_eq!(
        jsonl_lines.len(),
        1 + v1_pack.meta().counts.entries as usize
    );
    let meta_line: Value = serde_json::from_str(jsonl_lines[0]).expect("parse jsonl meta");
    assert_eq!(meta_line["record_type"], "meta");
    assert_eq!(meta_line["licence"], "CC BY-SA 4.0");
    assert!(res1.sqlite_zst_path.exists() && res1.jsonl_zst_path.exists());
    assert!(
        res1.manifest_path.exists()
            && res1.report_json_path.exists()
            && res1.report_md_path.exists()
    );

    // Build v2 adding a reviewed curated gloss change on hildiz-1 and diffing against v1.
    let curated_hildiz = r#"id: gem-pro/hildiz-1
changes:
  - op: gloss.add
    sense: s1
    text: war
    source: { work: antonsen-2002, locator: "p. 12" }
    review: { status: reviewed, by: andskur, date: 2027-02-01 }
"#;
    fs::write(repo.curated_dir.join("hildiz-1.yaml"), curated_hildiz)
        .expect("write curated hildiz");

    let res2 = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.02.01-1",
        build_date: "2027-02-01",
        mode: BuildMode::Release,
        repo: &repo,
        extract_path: &extract_path,
        output_dir: &out_v2,
        previous_pack_bytes: Some(&v1_pack_bytes),
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect("v2 build succeeds");

    assert_eq!(
        res2.report.previous_data_version.as_deref(),
        Some("2027.01.15-1")
    );
    assert_eq!(res2.report.counts.added_entries, 0);
    assert_eq!(res2.report.counts.changed_entries, 1);
    assert!(
        res2.report
            .changed_fields
            .iter()
            .any(|c| c.entry_id == "gem-pro/hildiz-1" && c.field == "senses"),
        "diff report must record gloss addition"
    );

    // Reproducibility: a second identical build gives byte-identical packs!
    let res2_repeat = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.02.01-1",
        build_date: "2027-02-01",
        mode: BuildMode::Release,
        repo: &repo,
        extract_path: &extract_path,
        output_dir: &out_v2_repeat,
        previous_pack_bytes: Some(&v1_pack_bytes),
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect("v2 repeat succeeds");
    assert_eq!(res2.pack_sha256, res2_repeat.pack_sha256);
    assert_eq!(
        fs::read(&res2.pack_path).expect("p1"),
        fs::read(&res2_repeat.pack_path).expect("p2")
    );
}

#[test]
fn detects_form_differences_and_spelling_changes_in_diff_report() {
    let tmp = TempDirGuard::new("diffs");
    let repo_dir = tmp.path().join("repo");
    // Construct a noun with a mismatching Wiktionary nominative plural to test form_difference gating.
    let custom_swerda = r#"{"word":"swerdą","original_title":"Reconstruction:Proto-Germanic/swerdą","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"n"}}],"forms":[{"form":"a-stem","tags":["class"]},{"form":"swerdaz","tags":["nominative","plural"]}],"senses":[{"glosses":["sword"]}]}"#;
    let (extract_path, csha, uha) = write_extract_fixture(tmp.path(), &[custom_swerda]);
    let works = "works:\n  antonsen-2002:\n    author: Antonsen\n    title: Runes\n    year: 2002\n    publisher: Mouton\n    kind: monograph\n";
    let reviewers = "reviewers:\n  andskur:\n    name: Andrew\n";
    let repo_strict = write_repo_files(
        &repo_dir.join("strict"),
        &csha,
        &uha,
        true,
        works,
        reviewers,
        &[],
    );

    // fail_on_unexplained_form_differences = true blocks Release.
    let diff_err = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.01.15-1",
        build_date: "2027-01-15",
        mode: BuildMode::Release,
        repo: &repo_strict,
        extract_path: &extract_path,
        output_dir: &tmp.path().join("out-strict"),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect_err("unexplained form difference must block strict Release");
    assert_eq!(diff_err.code(), "form_difference");

    // fail_on_unexplained_form_differences = false allows Release and logs diff in BuildReport.
    let repo_lenient = write_repo_files(
        &repo_dir.join("lenient"),
        &csha,
        &uha,
        false,
        works,
        reviewers,
        &[],
    );
    let out_v1 = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.01.15-1",
        build_date: "2027-01-15",
        mode: BuildMode::Release,
        repo: &repo_lenient,
        extract_path: &extract_path,
        output_dir: &tmp.path().join("out-lenient-1"),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect("lenient Release succeeds");
    assert!(!out_v1.report.form_differences.is_empty());

    // Simulate a second release changing the lemma spelling in extract -> spelling_changes populated.
    out_v1
        .updated_id_map
        .as_ref()
        .expect("id map")
        .write_path(&repo_lenient.id_map_path)
        .expect("write id map");
    let v2_swerda = r#"{"word":"swirdą","original_title":"Reconstruction:Proto-Germanic/swerdą","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"n"}}],"forms":[{"form":"a-stem","tags":["class"]}],"senses":[{"glosses":["sword"]}]}"#;
    let sub_v2 = tmp.path().join("v2");
    fs::create_dir_all(&sub_v2).expect("sub_v2");
    let (extract_v2, csha2, uha2) = write_extract_fixture(&sub_v2, &[v2_swerda]);
    fs::write(
        repo_lenient.config_path.clone(),
        format!(
            "[source]\nname = \"Wikt\"\ndump_date = \"2026-10-01\"\nextracted = \"2026-10-30\"\nwiktextract_commit = \"19f9a30\"\nextract = \"gem-pro-2026-10-01.jsonl.zst\"\nextract_sha256 = \"{csha2}\"\nextract_content_sha256 = \"{uha2}\"\n\n[language.gem-pro]\npairings = [\"gem-pro.elder-futhark\"]\n\n[release]\nmin_sdk = \"0.1.0\"\nfail_on_unexplained_form_differences = false\n"
        ),
    )
    .expect("update build.toml");

    let v1_bytes = fs::read(&out_v1.pack_path).expect("v1 pack bytes");
    let out_v2 = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.02.01-1",
        build_date: "2027-02-01",
        mode: BuildMode::Release,
        repo: &repo_lenient,
        extract_path: &extract_v2,
        output_dir: &tmp.path().join("out-lenient-2"),
        previous_pack_bytes: Some(&v1_bytes),
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect("v2 build succeeds");
    assert!(!out_v2.report.spelling_changes.is_empty());
    assert!(out_v2.report.to_markdown().contains("## Spelling Changes"));
}

#[test]
fn stops_release_on_checksum_spelling_and_dangling_errors_while_preview_records() {
    let tmp = TempDirGuard::new("errors");

    // 1. Wrong extract hash fails with extract_hash.
    let repo_bad_hash_dir = tmp.path().join("bad-hash");
    let (extract_ok, _csha, uha) = write_extract_fixture(tmp.path(), &[SWERDA_LINE]);
    let repo_bad_hash = write_repo_files(
        &repo_bad_hash_dir,
        &"0".repeat(64),
        &uha,
        true,
        "works: {}\n",
        "reviewers: {}\n",
        &[],
    );
    let err = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.01.15-1",
        build_date: "2027-01-15",
        mode: BuildMode::Release,
        repo: &repo_bad_hash,
        extract_path: &extract_ok,
        output_dir: &tmp.path().join("out-hash"),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect_err("wrong extract hash must fail");
    assert_eq!(err.code(), "extract_hash");

    // 2. Unmapped character in Alphabet fails Release with spelling_error and succeeds in Preview recording error.
    let sub = tmp.path().join("spell");
    fs::create_dir_all(&sub).expect("sub dir");
    let (spell_extract, spell_csha, spell_uha) = write_extract_fixture(&sub, &[INVALID_CHAR_LINE]);
    let repo_spell = write_repo_files(
        &sub.join("repo"),
        &spell_csha,
        &spell_uha,
        true,
        "works: {}\n",
        "reviewers: {}\n",
        &[],
    );
    let spell_err = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.01.15-1",
        build_date: "2027-01-15",
        mode: BuildMode::Release,
        repo: &repo_spell,
        extract_path: &spell_extract,
        output_dir: &sub.join("out-rel"),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect_err("spelling error must stop release build");
    assert_eq!(spell_err.code(), "spelling_error");

    let preview_spell = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.01.15-1",
        build_date: "2027-01-15",
        mode: BuildMode::Preview,
        repo: &repo_spell,
        extract_path: &spell_extract,
        output_dir: &sub.join("out-prev"),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect("preview records spelling error without stopping");
    assert!(
        preview_spell
            .report
            .errors
            .iter()
            .any(|d| d.code == "spelling_error")
    );

    // 3. Dangling target_id in etymology stops Release with dangling_target.
    let sub_etym = tmp.path().join("dangling");
    fs::create_dir_all(&sub_etym).expect("sub_etym");
    let (etym_extract, ecsha, euha) = write_extract_fixture(&sub_etym, &[SWERDA_LINE]);
    let curated_dangling = r#"id: gem-pro/swerda-1
changes:
  - op: etymology.add
    relation: inherited
    lang: gem-pro
    term: "*ghost"
    target_id: gem-pro/missing-99
    source: { work: antonsen-2002, locator: "p. 1" }
    review: { status: reviewed, by: andskur, date: 2027-01-10 }
"#;
    let repo_dangling = write_repo_files(
        &sub_etym.join("repo"),
        &ecsha,
        &euha,
        true,
        "works:\n  antonsen-2002:\n    author: Antonsen\n    title: Runes\n    year: 2002\n    publisher: Mouton\n    kind: monograph\n",
        "reviewers:\n  andskur:\n    name: Andrew\n",
        &[("swerda-1.yaml", curated_dangling)],
    );
    let dang_err = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.01.15-1",
        build_date: "2027-01-15",
        mode: BuildMode::Release,
        repo: &repo_dangling,
        extract_path: &etym_extract,
        output_dir: &sub_etym.join("out-rel"),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect_err("dangling etymology target must fail");
    assert_eq!(dang_err.code(), "dangling_target");
    assert!(matches!(
        Pack::open(Arc::from(b"BAD!".as_slice())),
        Err(PackError::Magic)
    ));
    let _ = Resolution::NotFound;
}

#[test]
#[ignore = "set WURDA_GEM_PRO_EXTRACT and WURDA_DATA_DIR to test the real Proto-Germanic build"]
fn verify_real_gem_pro_build_pipeline() {
    let Some(extract_os) = std::env::var_os("WURDA_GEM_PRO_EXTRACT") else {
        eprintln!("skipping: WURDA_GEM_PRO_EXTRACT not set");
        return;
    };
    let Some(data_os) = std::env::var_os("WURDA_DATA_DIR") else {
        eprintln!("skipping: WURDA_DATA_DIR not set");
        return;
    };

    let tmp = TempDirGuard::new("real-gem-pro");
    let extract_path = PathBuf::from(extract_os);
    let repo = DataRepoLayout::from_root(&PathBuf::from(data_os), "gem-pro");
    let result = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2026.10.01-1",
        build_date: "2026-10-30",
        mode: BuildMode::Preview,
        repo: &repo,
        extract_path: &extract_path,
        output_dir: tmp.path(),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect("preview build on real extract runs");

    eprintln!(
        "REAL BUILD SUMMARY: entries={}, senses={}, forms={}, names={}, unmapped={}, without_class={}, unmapped_classes={}, form_diffs={}, errors={}",
        result.report.counts.entries,
        result.report.counts.senses,
        result.report.counts.forms,
        result.report.counts.names,
        result.report.unmapped_records.len(),
        result.report.without_class.len(),
        result.report.unmapped_classes.len(),
        result.report.form_differences.len(),
        result.report.errors.len(),
    );
    let mut err_counts: BTreeMap<String, usize> = BTreeMap::new();
    for err in &result.report.errors {
        *err_counts.entry(err.code.clone()).or_default() += 1;
    }
    eprintln!("ERROR BREAKDOWN BY CODE: {err_counts:?}");
    let pack_bytes = fs::read(&result.pack_path).expect("read pack");
    let opened = Pack::open(Arc::from(pack_bytes)).expect("open pack");
    for sec in opened.sections() {
        eprintln!("  SECTION {:?}: {} bytes", sec.kind, sec.length);
    }
    let pack_len = fs::metadata(&result.pack_path).expect("pack meta").len();
    let sqlite_len = fs::metadata(&result.sqlite_zst_path)
        .expect("sqlite.zst meta")
        .len();
    let jsonl_len = fs::metadata(&result.jsonl_zst_path)
        .expect("jsonl.zst meta")
        .len();
    eprintln!(
        "ASSET SIZES (bytes): wpk={pack_len}, sqlite.zst={sqlite_len}, jsonl.zst={jsonl_len}"
    );
}
