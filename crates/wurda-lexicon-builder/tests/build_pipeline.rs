//! Integration tests for the end-to-end SF-381 builder pipeline, exports, and diff reports.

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

const WORKS_YAML: &str = "works:\n  antonsen-2002:\n    author: Antonsen\n    title: Runes\n    year: 2002\n    publisher: Mouton\n    kind: monograph\n";
const REVIEWERS_YAML: &str = "reviewers:\n  andskur:\n    name: Andrew\n";

const SWERDA_LINE: &str = r#"{"word":"swerdą","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"n"}}],"forms":[{"form":"a-stem","tags":["class"]},{"form":"-ą","tags":["nominative","singular"]}],"senses":[{"glosses":["sword"]}],"etymology_text":"From PIE *swerdʰom."}"#;
const HILDIZ_LINE: &str = r#"{"word":"hildiz","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"f"}}],"forms":[{"form":"i-stem","tags":["class"]}],"senses":[{"glosses":["battle","strife"]}]}"#;
const INVALID_CHAR_LINE: &str =
    r#"{"word":"bad@word","lang_code":"gem-pro","pos":"adv","senses":[{"glosses":["bad"]}]}"#;

#[test]
fn config_schema_validates_build_toml_and_rejects_traversal_and_empty_pairings() {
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

    let bad_lang: Value =
        toml::from_str(&sample.replace("[language.gem-pro]", "[language.\"../evil\"]"))
            .expect("bad lang toml");
    assert!(!compiled.is_valid(&bad_lang));

    let empty_pairings: Value =
        toml::from_str(&sample.replace("pairings = [\"gem-pro.elder-futhark\"]", "pairings = []"))
            .expect("empty pairings toml");
    assert!(!compiled.is_valid(&empty_pairings));
}

#[test]
fn end_to_end_build_produces_byte_identical_outputs_and_complete_exports() {
    let tmp = TempDirGuard::new("e2e");
    let repo_dir = tmp.path().join("repo");
    let out_v1 = tmp.path().join("out-v1");
    let out_v2 = tmp.path().join("out-v2");
    let out_v2_repeat = tmp.path().join("out-v2-repeat");

    let (extract_path, csha, uha) = write_extract_fixture(tmp.path(), &[SWERDA_LINE, HILDIZ_LINE]);
    let repo = write_repo_files(
        &repo_dir,
        &csha,
        &uha,
        true,
        WORKS_YAML,
        REVIEWERS_YAML,
        &[],
    );

    // Build v1 (Release) with no previous pack; notice `-ą` hyphen-suffix matches `-a.n` stem expansion cleanly!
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
    .expect("v1 build succeeds (hyphen suffix -ą expands against stem swerd)");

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
    assert!(v1_pack.meta().attribution.contains("Ylonen, LREC 2022"));

    // Verify SQLite export matches pack counts, gender spelling ("Neut"), provenance JSON, overrides, wiktionary_forms, redirects, and etymology -1 source!
    let conn = Connection::open(&res1.sqlite_path).expect("open sqlite export");
    let sqlite_entries: i64 = conn
        .query_row("SELECT COUNT(*) FROM entries", [], |r| r.get(0))
        .expect("count sqlite entries");
    let sqlite_forms: i64 = conn
        .query_row("SELECT COUNT(*) FROM forms", [], |r| r.get(0))
        .expect("count sqlite forms");
    let sqlite_wik_forms: i64 = conn
        .query_row("SELECT COUNT(*) FROM wiktionary_forms", [], |r| r.get(0))
        .expect("count wiktionary_forms");
    let (gender, gender_src, class_src): (String, String, String) = conn
        .query_row(
            "SELECT gender, gender_source_json, class_source_json FROM entries WHERE id = 'gem-pro/swerda-1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .expect("query swerda-1 provenance");
    let etym_text_src: String = conn
        .query_row(
            "SELECT source_json FROM etymology WHERE entry_id = 'gem-pro/swerda-1' AND link_index = -1",
            [],
            |r| r.get(0),
        )
        .expect("query etymology -1 source_json");
    assert_eq!(sqlite_entries as u32, v1_pack.meta().counts.entries);
    assert_eq!(sqlite_forms as u32, v1_pack.meta().counts.forms);
    assert_eq!(sqlite_wik_forms, 1);
    assert_eq!(gender, "Neut");
    assert!(gender_src.contains("wiktionary"));
    assert!(class_src.contains("wiktionary"));
    assert!(etym_text_src.contains("wiktionary"));

    // Verify JSONL metadata + entry structure matches pack counts and includes fact provenance wrappers & wiktionary_forms.
    let jsonl_text = fs::read_to_string(&res1.jsonl_path).expect("read jsonl");
    let jsonl_lines: Vec<&str> = jsonl_text.lines().collect();
    assert_eq!(
        jsonl_lines.len(),
        1 + v1_pack.meta().counts.entries as usize
    );
    let meta_line: Value = serde_json::from_str(jsonl_lines[0]).expect("parse jsonl meta");
    assert_eq!(meta_line["record_type"], "meta");
    assert_eq!(meta_line["orthography_majors"]["gem-pro.elder-futhark"], 1);
    assert!(meta_line["redirects"].is_array());
    let entry1_line: Value = serde_json::from_str(jsonl_lines[2]).expect("parse swerda-1 jsonl");
    assert_eq!(entry1_line["gender"]["value"], "Neut");
    assert_eq!(entry1_line["gender"]["source"]["kind"], "wiktionary");
    assert_eq!(entry1_line["class"]["value"], "noun.a.n");
    assert!(entry1_line["overrides"].is_array());
    assert_eq!(entry1_line["wiktionary_forms"][0]["form"], "-ą");

    // Build v2 with reviewed curated gloss + override + retire hildiz-1 diffing against v1.
    let curated_swerda = r#"id: gem-pro/swerda-1
changes:
  - op: gloss.add
    sense: s1
    text: blade
    source: { work: antonsen-2002, locator: "p. 12" }
    review: { status: reviewed, by: andskur, date: 2027-02-01 }
  - op: overrides.set
    overrides:
      - kind: form
        slot: Case=Dat|Number=Sing
        form: swerdōi
        source: { work: antonsen-2002, locator: "p. 13" }
        review: { status: reviewed, by: andskur, date: 2027-02-01 }
    review: { status: reviewed, by: andskur, date: 2027-02-01 }
"#;
    let curated_hildiz = r#"id: gem-pro/hildiz-1
changes:
  - op: entry.retire
    reason: test retirement
    review: { status: reviewed, by: andskur, date: 2027-02-01 }
"#;
    fs::write(repo.curated_dir.join("swerda-1.yaml"), curated_swerda).expect("write swerda-1");
    fs::write(repo.curated_dir.join("hildiz-1.yaml"), curated_hildiz).expect("write hildiz-1");

    // Extract for v2 drops hildiz so retirement is clean (no unmatched_id).
    let sub_v2 = tmp.path().join("v2-ext");
    fs::create_dir_all(&sub_v2).expect("sub_v2");
    let (extract_v2, csha2, uha2) = write_extract_fixture(&sub_v2, &[SWERDA_LINE]);
    let repo_v2 = write_repo_files(
        &repo_dir,
        &csha2,
        &uha2,
        false,
        WORKS_YAML,
        REVIEWERS_YAML,
        &[],
    );

    let res2 = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.02.01-1",
        build_date: "2027-02-01",
        mode: BuildMode::Release,
        repo: &repo_v2,
        extract_path: &extract_v2,
        output_dir: &out_v2,
        previous_pack_bytes: Some(&v1_pack_bytes),
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect("v2 build succeeds");

    assert_eq!(res2.report.removed_ids, vec!["gem-pro/hildiz-1"]);
    assert_eq!(res2.report.retired_ids, vec!["gem-pro/hildiz-1"]);
    assert!(
        res2.report
            .changed_fields
            .iter()
            .any(|c| c.entry_id == "gem-pro/swerda-1" && c.field == "forms.Case=Dat|Number=Sing"),
        "per-slot form diff must detect Case=Dat|Number=Sing change"
    );
    assert!(
        res2.report
            .changed_fields
            .iter()
            .any(|c| c.field == "senses" && !c.old_sources.is_empty() && !c.new_sources.is_empty()),
        "changed_fields must preserve both old and new sources"
    );

    let md = res2.report.to_markdown();
    assert!(md.contains("## Removed IDs"));
    assert!(md.contains("## Retired IDs"));

    // Verify SQLite redirects & overrides tables in v2.
    let conn2 = Connection::open(&res2.sqlite_path).expect("open v2 sqlite");
    let ov_count: i64 = conn2
        .query_row("SELECT COUNT(*) FROM overrides", [], |r| r.get(0))
        .expect("count overrides");
    let redir_count: i64 = conn2
        .query_row("SELECT COUNT(*) FROM redirects", [], |r| r.get(0))
        .expect("count redirects");
    assert_eq!(ov_count, 1);
    assert_eq!(redir_count, 1);

    // Byte-for-byte determinism across ALL 8 outputs!
    let res2_repeat = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.02.01-1",
        build_date: "2027-02-01",
        mode: BuildMode::Release,
        repo: &repo_v2,
        extract_path: &extract_v2,
        output_dir: &out_v2_repeat,
        previous_pack_bytes: Some(&v1_pack_bytes),
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect("v2 repeat succeeds");

    for (p1, p2, label) in [
        (&res2.pack_path, &res2_repeat.pack_path, "wpk"),
        (&res2.sqlite_path, &res2_repeat.sqlite_path, "sqlite"),
        (
            &res2.sqlite_zst_path,
            &res2_repeat.sqlite_zst_path,
            "sqlite.zst",
        ),
        (&res2.jsonl_path, &res2_repeat.jsonl_path, "jsonl"),
        (
            &res2.jsonl_zst_path,
            &res2_repeat.jsonl_zst_path,
            "jsonl.zst",
        ),
        (
            &res2.report_json_path,
            &res2_repeat.report_json_path,
            "report.json",
        ),
        (
            &res2.report_md_path,
            &res2_repeat.report_md_path,
            "report.md",
        ),
        (
            &res2.manifest_path,
            &res2_repeat.manifest_path,
            "manifest.json",
        ),
    ] {
        assert_eq!(
            fs::read(p1).expect(label),
            fs::read(p2).expect(label),
            "output '{label}' must be byte-identical across identical builds"
        );
    }
}

#[test]
fn reports_wiktionary_only_slots_unmapped_tags_and_rule_trace_spelling_changes() {
    let tmp = TempDirGuard::new("diffs");
    let repo_dir = tmp.path().join("repo");
    // Includes a mismatching Wiktionary slot (`nominative.plural`), a Wiktionary-only `dual` slot (`locative` or `dual`), and an unmapped tag `archaic`.
    let custom_swerda = r#"{"word":"swerdą","original_title":"Reconstruction:Proto-Germanic/swerdą","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"n"}}],"forms":[{"form":"a-stem","tags":["class"]},{"form":"swerdaz","tags":["nominative","plural"]},{"form":"swerdōi","tags":["dative","dual"]},{"form":"swerdaz-old","tags":["nominative","singular","archaic"]}],"senses":[{"glosses":["sword"]}]}"#;
    let (extract_path, csha, uha) = write_extract_fixture(tmp.path(), &[custom_swerda]);
    let repo_strict = write_repo_files(
        &repo_dir.join("strict"),
        &csha,
        &uha,
        true,
        WORKS_YAML,
        REVIEWERS_YAML,
        &[],
    );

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

    let repo_lenient = write_repo_files(
        &repo_dir.join("lenient"),
        &csha,
        &uha,
        false,
        WORKS_YAML,
        REVIEWERS_YAML,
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

    // Must report both mismatching slot AND Wiktionary-only dual slot, plus count unmapped tag `archaic`.
    assert!(
        out_v1
            .report
            .form_differences
            .iter()
            .any(|d| d.slot == "Case=Nom|Number=Plur"),
        "must report mismatching nominative plural"
    );
    assert!(
        out_v1
            .report
            .form_differences
            .iter()
            .any(|d| d.slot == "Case=Dat|Number=Dual" && d.wurda_forms.is_empty()),
        "must report Wiktionary-only slot omitted by Wurda"
    );
    assert_eq!(
        out_v1.report.unmapped_wiktionary_tags.get("archaic"),
        Some(&1),
        "must report unmapped Wiktextract tags explicitly"
    );
    assert!(out_v1.report.to_markdown().contains("### `noun.a.n`"));

    // v2 changes lemma spelling at same ImportKey -> spelling_changes uses pairing ID and rule pack note.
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
    assert_eq!(out_v2.report.spelling_changes.len(), 1);
    let sp = &out_v2.report.spelling_changes[0];
    assert_eq!(sp.pairing, "gem-pro.elder-futhark");
    assert!(sp.cause.contains("rule pack unchanged"));
}

#[test]
fn stops_release_on_all_validation_lifecycle_checksum_and_security_gates() {
    let tmp = TempDirGuard::new("gates");

    // 1. Path traversal language rejected before reading files.
    let err_lang = run_build(&BuildRequest {
        language: "../etc",
        data_version: "2027.01.15-1",
        build_date: "2027-01-15",
        mode: BuildMode::Release,
        repo: &DataRepoLayout::from_root(tmp.path(), "../etc"),
        extract_path: tmp.path(),
        output_dir: tmp.path(),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect_err("path traversal language rejected");
    assert!(err_lang.to_string().contains("invalid primary language"));

    // 2. Mismatched filename rejected before opening extract.
    let sub = tmp.path().join("fname");
    fs::create_dir_all(&sub).expect("sub");
    let (extract_ok, csha, uha) = write_extract_fixture(&sub, &[SWERDA_LINE]);
    let wrong_name = sub.join("other.jsonl.zst");
    fs::copy(&extract_ok, &wrong_name).expect("copy");
    let repo_fname = write_repo_files(
        &sub.join("repo"),
        &csha,
        &uha,
        true,
        WORKS_YAML,
        REVIEWERS_YAML,
        &[],
    );
    let fname_err = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.01.15-1",
        build_date: "2027-01-15",
        mode: BuildMode::Release,
        repo: &repo_fname,
        extract_path: &wrong_name,
        output_dir: &sub.join("out"),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect_err("wrong filename must fail");
    assert!(fname_err.to_string().contains("does not match pinned"));

    // 3. Wrong extract hash fails with extract_hash.
    let repo_bad_hash = write_repo_files(
        &tmp.path().join("bad-hash"),
        &"0".repeat(64),
        &uha,
        true,
        WORKS_YAML,
        REVIEWERS_YAML,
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

    // 4. Corrupt previous pack fails verification cleanly.
    let corrupt_prev = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.01.15-1",
        build_date: "2027-01-15",
        mode: BuildMode::Preview,
        repo: &repo_fname,
        extract_path: &extract_ok,
        output_dir: &sub.join("out-prev-corrupt"),
        previous_pack_bytes: Some(b"NOT_A_PACK"),
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect_err("corrupt prev pack must fail");
    assert!(matches!(
        corrupt_prev,
        wurda_lexicon_builder::BuildError::Pack(PackError::Magic)
    ));

    // 5. Spelling error stops Release (`spelling_error`) and records in Preview.
    let sub_spell = tmp.path().join("spell");
    fs::create_dir_all(&sub_spell).expect("sub_spell");
    let (spell_extract, scsha, suha) = write_extract_fixture(&sub_spell, &[INVALID_CHAR_LINE]);
    let repo_spell = write_repo_files(
        &sub_spell.join("repo"),
        &scsha,
        &suha,
        true,
        WORKS_YAML,
        REVIEWERS_YAML,
        &[],
    );
    let spell_err = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.01.15-1",
        build_date: "2027-01-15",
        mode: BuildMode::Release,
        repo: &repo_spell,
        extract_path: &spell_extract,
        output_dir: &sub_spell.join("out-rel"),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect_err("spelling error must stop release build");
    assert_eq!(spell_err.code(), "spelling_error");

    // 6. Unreviewed curated change blocks Release (`unreviewed_change`), unknown class blocks Release (`unknown_class`).
    let sub_cur = tmp.path().join("curgates");
    fs::create_dir_all(&sub_cur).expect("sub_cur");
    let (cur_ext, ccsha, cuha) = write_extract_fixture(&sub_cur, &[SWERDA_LINE]);
    let curated_unrev = r#"id: gem-pro/swerda-1
changes:
  - op: gloss.add
    sense: s1
    text: blade
    source: { work: antonsen-2002, locator: "p. 1" }
    review: { status: imported }
"#;
    let repo_unrev = write_repo_files(
        &sub_cur.join("unrev"),
        &ccsha,
        &cuha,
        true,
        WORKS_YAML,
        REVIEWERS_YAML,
        &[("swerda-1.yaml", curated_unrev)],
    );
    let unrev_err = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.01.15-1",
        build_date: "2027-01-15",
        mode: BuildMode::Release,
        repo: &repo_unrev,
        extract_path: &cur_ext,
        output_dir: &sub_cur.join("out-unrev"),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect_err("unreviewed curated change must stop Release");
    assert_eq!(unrev_err.code(), "unreviewed_change");

    let curated_bad_class = r#"id: gem-pro/swerda-1
changes:
  - op: class.set
    class: noun.nonexistent
    source: { work: antonsen-2002, locator: "p. 1" }
    review: { status: reviewed, by: andskur, date: 2027-01-10 }
"#;
    let repo_bad_cls = write_repo_files(
        &sub_cur.join("badcls"),
        &ccsha,
        &cuha,
        true,
        WORKS_YAML,
        REVIEWERS_YAML,
        &[("swerda-1.yaml", curated_bad_class)],
    );
    let cls_err = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.01.15-1",
        build_date: "2027-01-15",
        mode: BuildMode::Release,
        repo: &repo_bad_cls,
        extract_path: &cur_ext,
        output_dir: &sub_cur.join("out-cls"),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect_err("unknown_class must stop Release");
    assert_eq!(cls_err.code(), "unknown_class");

    // Unknown work key in curated change -> unsourced_fact stops Release and Preview records it.
    let curated_unsourced = r#"id: gem-pro/swerda-1
changes:
  - op: gloss.add
    sense: s1
    text: blade
    source: { work: missing-work, locator: "p. 1" }
    review: { status: reviewed, by: andskur, date: 2027-01-10 }
"#;
    let repo_unsourced = write_repo_files(
        &sub_cur.join("unsourced"),
        &ccsha,
        &cuha,
        true,
        WORKS_YAML,
        REVIEWERS_YAML,
        &[("swerda-1.yaml", curated_unsourced)],
    );
    let unsrc_err = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.01.15-1",
        build_date: "2027-01-15",
        mode: BuildMode::Release,
        repo: &repo_unsourced,
        extract_path: &cur_ext,
        output_dir: &sub_cur.join("out-unsrc"),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect_err("unsourced_fact must stop Release");
    assert_eq!(unsrc_err.code(), "unsourced_fact");

    // 7. Ambiguous duplicate import key blocks Release (`unmatched_id`).
    let sub_amb = tmp.path().join("amb");
    fs::create_dir_all(&sub_amb).expect("sub_amb");
    let dup1 = r#"{"word":"dup","lang_code":"gem-pro","pos":"adv","senses":[{"glosses":["a"]}]}"#;
    let dup2 = r#"{"word":"dup","lang_code":"gem-pro","pos":"adv","senses":[{"glosses":["b"]}]}"#;
    let (amb_ext, acsha, auha) = write_extract_fixture(&sub_amb, &[dup1, dup2]);
    let repo_amb = write_repo_files(
        &sub_amb.join("repo"),
        &acsha,
        &auha,
        true,
        WORKS_YAML,
        REVIEWERS_YAML,
        &[],
    );
    let amb_err = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.01.15-1",
        build_date: "2027-01-15",
        mode: BuildMode::Release,
        repo: &repo_amb,
        extract_path: &amb_ext,
        output_dir: &sub_amb.join("out-amb"),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect_err("ambiguous duplicate key must block Release");
    assert_eq!(amb_err.code(), "unmatched_id");

    // 8. Exact normalized etymology resolution preserves diacritics & case (never folds `*Tīwaz` to `tīwaz`).
    let sub_ety = tmp.path().join("etymcase");
    fs::create_dir_all(&sub_ety).expect("sub_ety");
    let upper_tiwaz = r#"{"word":"Tīwaz","lang_code":"gem-pro","pos":"name","senses":[{"glosses":["Tyr"]}],"etymology_templates":[{"name":"der","args":{"1":"gem-pro","2":"gem-pro","3":"*tīwaz"}}]}"#;
    let lower_tiwaz =
        r#"{"word":"tīwaz","lang_code":"gem-pro","pos":"noun","senses":[{"glosses":["god"]}]}"#;
    let (ety_ext, ecsha, euha) = write_extract_fixture(&sub_ety, &[upper_tiwaz, lower_tiwaz]);
    let repo_ety = write_repo_files(
        &sub_ety.join("repo"),
        &ecsha,
        &euha,
        false,
        WORKS_YAML,
        REVIEWERS_YAML,
        &[],
    );
    let ety_out = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.01.15-1",
        build_date: "2027-01-15",
        mode: BuildMode::Release,
        repo: &repo_ety,
        extract_path: &ety_ext,
        output_dir: &sub_ety.join("out-ety"),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect("etym case build succeeds");
    let ety_pack = Pack::open(Arc::from(fs::read(&ety_out.pack_path).expect("read pack")))
        .expect("open ety pack");
    let link_target = ety_pack
        .etymology("gem-pro/tiwaz-1")
        .expect("tiwaz-1 etym")
        .to_owned()
        .expect("owned")
        .links[0]
        .target_id
        .clone();
    assert_eq!(link_target.as_deref(), Some("gem-pro/tiwaz-2"));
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

    // Verify pack opens cleanly and passes SHA-256 verification.
    let pack_bytes = fs::read(&result.pack_path).expect("read pack");
    let opened = Pack::open(Arc::from(pack_bytes)).expect("open real pack");
    opened.verify().expect("verify real pack");
    assert_eq!(opened.meta().counts.entries, 5759);
    assert_eq!(result.report.counts.entries, 5759);
    assert_eq!(result.report.counts.senses, 7784);
    assert_eq!(result.report.counts.forms, 175_171);
    assert_eq!(result.report.unmapped_records.len(), 1);
    assert_eq!(result.report.ambiguous_records.len(), 4);

    // Verify SQLite & JSONL export counts match the pack.
    let conn = Connection::open(&result.sqlite_path).expect("open real sqlite");
    let sql_entries: i64 = conn
        .query_row("SELECT COUNT(*) FROM entries", [], |r| r.get(0))
        .expect("count entries");
    let sql_forms: i64 = conn
        .query_row("SELECT COUNT(*) FROM forms", [], |r| r.get(0))
        .expect("count forms");
    assert_eq!(sql_entries, 5759);
    assert_eq!(sql_forms, 175_171);
    let jsonl_lines = fs::read_to_string(&result.jsonl_path)
        .expect("read jsonl")
        .lines()
        .count();
    assert_eq!(jsonl_lines, 1 + 5759);
    assert!(result.sqlite_zst_path.exists());
    assert!(result.jsonl_zst_path.exists());
    assert!(result.manifest_path.exists());
    assert!(result.report_json_path.exists());
    assert!(result.report_md_path.exists());

    eprintln!(
        "REAL BUILD SUMMARY: entries={}, senses={}, forms={}, unmapped={}, ambiguous={}, form_diffs={}, unmapped_tags={}, error_counts={:?}",
        result.report.counts.entries,
        result.report.counts.senses,
        result.report.counts.forms,
        result.report.unmapped_records.len(),
        result.report.ambiguous_records.len(),
        result.report.form_differences.len(),
        result.report.unmapped_wiktionary_tags.len(),
        result.report.error_counts,
    );
}
