//! Integration tests for the end-to-end builder pipeline, exports, and diff reports.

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
const REVIEWERS_YAML: &str = "reviewers:\n  andskur:\n    name: Maintainer\n";

const SWERDA_LINE: &str = r#"{"word":"swerdą","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"n"}}],"forms":[{"form":"a-stem","tags":["class"]},{"form":"swerdą","tags":["nominative","singular"]},{"form":"-ą","tags":["nominative","singular"]}],"senses":[{"glosses":["sword"]}],"etymology_text":"From PIE *swerdʰom."}"#;
const HILDIZ_LINE: &str = r#"{"word":"hildiz","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"f"}}],"forms":[{"form":"i-stem","tags":["class"]}],"senses":[{"glosses":["battle","strife"]}]}"#;
const INVALID_CHAR_LINE: &str =
    r#"{"word":"bad@word","lang_code":"gem-pro","pos":"adv","senses":[{"glosses":["bad"]}]}"#;

#[test]
fn config_schema_validates_build_toml_and_rejects_traversal_and_empty_pairings() {
    let schema_json: Value =
        serde_json::from_str(include_str!("../../../schemas/config.schema.json"))
            .expect("parse config schema");
    let compiled = jsonschema::draft202012::new(&schema_json).expect("compile config schema");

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

    let with_suffix_cfg = format!(
        "{sample}\n[language.gem-pro-custom]\npairings = [\"gem-pro.elder-futhark\"]\nsibling_suffix_pairs = [[\"ijas\", \"īs\"]]\nsibling_suffix_endings = [\"asuh\", \"as\", \"ą\"]\n"
    );
    let doc_with_suffix: Value =
        toml::from_str(&with_suffix_cfg).expect("parse config with suffix rules");
    assert!(compiled.is_valid(&doc_with_suffix));
    let parsed_with_suffix = wurda_lexicon_builder::BuildConfig::from_toml_str(&with_suffix_cfg)
        .expect("BuildConfig parses optional suffix expansion fields");
    assert_eq!(
        parsed_with_suffix.language["gem-pro-custom"].sibling_suffix_pairs,
        vec![["ijas".to_owned(), "īs".to_owned()]]
    );
    assert!(
        wurda_lexicon_builder::BuildConfig::from_toml_str(
            &with_suffix_cfg.replace("\"asuh\"", "\"\"")
        )
        .is_err(),
        "empty sibling suffix ending must fail"
    );

    let bad_lang: Value =
        toml::from_str(&sample.replace("[language.gem-pro]", "[language.\"../evil\"]"))
            .expect("bad lang toml");
    assert!(!compiled.is_valid(&bad_lang));

    let empty_pairings: Value =
        toml::from_str(&sample.replace("pairings = [\"gem-pro.elder-futhark\"]", "pairings = []"))
            .expect("empty pairings toml");
    assert!(!compiled.is_valid(&empty_pairings));
    let empty_err = compiled
        .validate(&empty_pairings)
        .expect_err("empty pairings must fail schema validation");
    assert_eq!(
        empty_err.instance_path().as_str(),
        "/language/gem-pro/pairings",
        "expected useful error path for empty pairings, got: {empty_err}"
    );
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
    let (etym_text_src, etym_text_rev): (Option<String>, Option<String>) = conn
        .query_row(
            "SELECT source_json, review_json FROM etymology WHERE entry_id = 'gem-pro/swerda-1' AND link_index = -1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("query etymology -1 provenance");
    assert_eq!(sqlite_entries as u32, v1_pack.meta().counts.entries);
    assert_eq!(sqlite_forms as u32, v1_pack.meta().counts.forms);
    assert_eq!(sqlite_wik_forms, 2);
    assert_eq!(gender, "Neut");
    assert!(gender_src.contains("wiktionary"));
    assert!(class_src.contains("wiktionary"));
    assert!(etym_text_src.is_none());
    assert!(etym_text_rev.is_none());
    assert!(res1.report.suffix_only_wiktionary_cells.is_empty());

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
    assert_eq!(entry1_line["wiktionary_forms"][0]["form"], "swerdą");
    assert_eq!(entry1_line["wiktionary_forms"][1]["form"], "-ą");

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

    let v2_pack_bytes = fs::read(&res2.pack_path).expect("read v2 pack");
    assert!(
        v2_pack_bytes.len() <= wurda_lexicon_builder::MAX_PACK_BYTES,
        "pack exceeds 5 MB budget"
    );
    let v2_pack = Pack::open(Arc::from(v2_pack_bytes)).expect("open v2 pack");
    v2_pack.verify().expect("verify v2 pack");
    let v2_jsonl_bytes = fs::read(&res2.jsonl_path).expect("read v2 jsonl");
    wurda_lexicon_builder::verify_pack_matches_jsonl(&v2_pack, &v2_jsonl_bytes)
        .expect("v2 pack must match JSONL export losslessly");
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
    assert_eq!(
        out_v1.report.diagnostic_counts.get("form_difference"),
        Some(&out_v1.report.form_differences.len()),
        "diagnostic_counts must include form_difference even when fail_on_unexplained_form_differences is false"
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
    let ety_view = ety_pack.etymology("gem-pro/tiwaz-1").expect("tiwaz-1 etym");
    let link_target = ety_view.etymology().links[0]
        .target_id
        .and_then(|sid| ety_pack.string(sid));
    assert_eq!(link_target.as_deref(), Some("gem-pro/tiwaz-2"));
    let _ = Resolution::NotFound;

    // 9. Corrupt .jsonl.zst extract fails with extract_hash (precedence over zstd/JSON errors).
    let mut corrupted = fs::read(&extract_ok).expect("read extract_ok");
    if let Some(first) = corrupted.first_mut() {
        *first ^= 0xff;
    }
    let corrupt_dir = tmp.path().join("corrupt-zst");
    fs::create_dir_all(&corrupt_dir).expect("corrupt_dir");
    let corrupt_ext = corrupt_dir.join("gem-pro-2026-10-01.jsonl.zst");
    fs::write(&corrupt_ext, &corrupted).expect("write corrupt zst");
    let err_corrupt_zst = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.01.15-1",
        build_date: "2027-01-15",
        mode: BuildMode::Release,
        repo: &repo_fname,
        extract_path: &corrupt_ext,
        output_dir: &corrupt_dir.join("out"),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect_err("corrupt zst must return extract_hash");
    assert_eq!(err_corrupt_zst.code(), "extract_hash");

    // 10. Invalid download_base_url rejected upfront before step 1 or creating output_dir.
    for bad_url in [
        "http://insecure.example/releases",
        "https://user@evil.example/releases",
        "https://evil.example/bad\npath",
    ] {
        let never_created = tmp.path().join("never-created-out");
        let url_err = run_build(&BuildRequest {
            language: "gem-pro",
            data_version: "2027.01.15-1",
            build_date: "2027-01-15",
            mode: BuildMode::Release,
            repo: &DataRepoLayout::from_root(&tmp.path().join("missing-repo"), "gem-pro"),
            extract_path: &extract_ok,
            output_dir: &never_created,
            previous_pack_bytes: None,
            download_base_url: Some(bad_url),
            alphabet: None,
            morphology: None,
        })
        .expect_err("bad download_base_url must fail upfront");
        assert!(url_err.to_string().contains("download_base_url"));
        assert!(!never_created.exists());
    }

    // 11. ReleaseBlocked writes report.json and report.md before failing, separates error_counts from diagnostic_counts, and deduplicates unmatched_id.
    let sub_diag = tmp.path().join("diag-dedup");
    fs::create_dir_all(&sub_diag).expect("sub_diag");
    let unmapped_pos = r#"{"word":"badpos","lang_code":"gem-pro","pos":"not_a_real_pos","senses":[{"glosses":["x"]}]}"#;
    let (diag_ext, dcsha, duha) = write_extract_fixture(&sub_diag, &[dup1, dup2, unmapped_pos]);
    let repo_diag = write_repo_files(
        &sub_diag.join("repo"),
        &dcsha,
        &duha,
        false,
        WORKS_YAML,
        REVIEWERS_YAML,
        &[],
    );
    let diag_out_dir = sub_diag.join("out-diag");
    let diag_err = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.01.15-1",
        build_date: "2027-01-15",
        mode: BuildMode::Release,
        repo: &repo_diag,
        extract_path: &diag_ext,
        output_dir: &diag_out_dir,
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect_err("ambiguous key stops release");
    assert_eq!(diag_err.code(), "unmatched_id");
    assert!(diag_out_dir.join("report.json").exists());
    assert!(diag_out_dir.join("report.md").exists());
    if let wurda_lexicon_builder::BuildError::ReleaseBlocked(rep) = diag_err {
        assert_eq!(rep.error_counts.get("unmatched_id"), Some(&2));
        assert_eq!(rep.error_counts.get("unmapped_record"), None);
        assert_eq!(rep.diagnostic_counts.get("unmatched_id"), Some(&2));
        assert_eq!(rep.diagnostic_counts.get("unmapped_record"), Some(&1));
    } else {
        panic!("expected ReleaseBlocked");
    }

    // 12. CLI requires --data-version and --build-date, exits 2 on ReleaseBlocked, and summarizes output cleanly.
    let bin = env!("CARGO_BIN_EXE_wurda-lexicon-build");
    let cli_missing = std::process::Command::new(bin)
        .args(["--data-repo", sub_diag.join("repo").to_str().expect("utf8")])
        .output()
        .expect("run cli missing args");
    assert!(!cli_missing.status.success());

    let cli_blocked = std::process::Command::new(bin)
        .args([
            "--data-repo",
            sub_diag.join("repo").to_str().expect("utf8"),
            "--extract",
            diag_ext.to_str().expect("utf8"),
            "--output-dir",
            sub_diag.join("cli-out").to_str().expect("utf8"),
            "--mode",
            "release",
            "--data-version",
            "2027.01.15-1",
            "--build-date",
            "2027-01-15",
        ])
        .output()
        .expect("run cli blocked");
    assert_eq!(cli_blocked.status.code(), Some(2));
    let cli_stderr = String::from_utf8_lossy(&cli_blocked.stderr);
    assert!(cli_stderr.contains("report.json="));
    assert!(cli_stderr.contains("report.md="));
    assert!(!cli_stderr.contains("# Build Report"));

    // 13. Untagged finite verb slot blocks Release AFTER step 6 (`uncompared_verb_slot`).
    let sub_uncomp = tmp.path().join("uncomp-rel");
    fs::create_dir_all(&sub_uncomp).expect("sub_uncomp");
    let uncomp_verb = r#"{"word":"dōmijaną","lang_code":"gem-pro","pos":"verb","inflection_templates":[{"name":"gem-conj-wk1"}],"forms":[{"form":"dōmidē","tags":["indicative","singular","third-person"]}],"senses":[{"glosses":["judge"]}]}"#;
    let (u_ext, ucsha, uuha) = write_extract_fixture(&sub_uncomp, &[uncomp_verb]);
    let u_repo = write_repo_files(
        &sub_uncomp.join("repo"),
        &ucsha,
        &uuha,
        false,
        WORKS_YAML,
        REVIEWERS_YAML,
        &[],
    );
    let u_err = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.01.15-1",
        build_date: "2027-01-15",
        mode: BuildMode::Release,
        repo: &u_repo,
        extract_path: &u_ext,
        output_dir: &sub_uncomp.join("out"),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect_err("uncompared finite verb slot must block Release");
    assert_eq!(u_err.code(), "uncompared_verb_slot");
    if let wurda_lexicon_builder::BuildError::ReleaseBlocked(rep) = u_err {
        assert_eq!(rep.error_counts.get("uncompared_verb_slot"), Some(&1));
        assert_eq!(rep.diagnostic_counts.get("uncompared_verb_slot"), Some(&1));
    } else {
        panic!("expected ReleaseBlocked");
    }

    // 14. Sibling-less suffix-only cell blocks Release AFTER step 6 (`suffix_only_wiktionary_cell`).
    let sub_suf = tmp.path().join("sufonly-rel");
    fs::create_dir_all(&sub_suf).expect("sub_suf");
    let suf_adj = r#"{"word":"abahandijaz","lang_code":"gem-pro","pos":"adj","head_templates":[{"name":"gem-adj","args":{"1":"ja"}}],"forms":[{"form":"ja-stem","tags":["class"]},{"form":"-atō","tags":["accusative","neuter","singular","strong"]}],"senses":[{"glosses":["one-handed"]}]}"#;
    let (s_ext, scsha, suha) = write_extract_fixture(&sub_suf, &[suf_adj]);
    let s_repo = write_repo_files(
        &sub_suf.join("repo"),
        &scsha,
        &suha,
        false,
        WORKS_YAML,
        REVIEWERS_YAML,
        &[],
    );
    let s_err = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2027.01.15-1",
        build_date: "2027-01-15",
        mode: BuildMode::Release,
        repo: &s_repo,
        extract_path: &s_ext,
        output_dir: &sub_suf.join("out"),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect_err("sibling-less suffix cell must block Release");
    assert_eq!(s_err.code(), "suffix_only_wiktionary_cell");
    if let wurda_lexicon_builder::BuildError::ReleaseBlocked(rep) = s_err {
        assert_eq!(
            rep.error_counts.get("suffix_only_wiktionary_cell"),
            Some(&1)
        );
        assert_eq!(
            rep.diagnostic_counts.get("suffix_only_wiktionary_cell"),
            Some(&1)
        );
    } else {
        panic!("expected ReleaseBlocked");
    }
}

#[test]
fn verb_tense_sibling_suffix_dump_date_diff_and_old_runes_decode() {
    use wurda_alphabet::Alphabet;
    use wurda_lexicon_builder::BuildReport;

    let tmp = TempDirGuard::new("second-pass-fixes");

    // 1. Verb tense block order, participle spurious tags, bare `-` omission, and untagged finite verb slot.
    let verb_line = r#"{"word":"dōmijaną","lang_code":"gem-pro","pos":"verb","inflection_templates":[{"name":"gem-conj-wk1"}],"forms":[{"form":"table","tags":["table-tags"]},{"form":"dōmijō","tags":["active","first-person","indicative","singular"]},{"form":"dōmī","tags":["active","imperative","second-person","singular"]},{"form":"dōmijadai","tags":["indicative","passive","singular","third-person"]},{"form":"-","tags":["imperative","passive","second-person","singular"]},{"form":"dōmidǭ","tags":["active","first-person","indicative","singular"]},{"form":"dōmijaną","tags":["active","infinitive"]},{"form":"dōmijandz","tags":["active","participle","present","subjunctive"]},{"form":"dōmidaz","tags":["active","participle","past","subjunctive"]},{"form":"dōmidē","tags":["indicative","singular","third-person"]}],"senses":[{"glosses":["judge"]}]}"#;
    let adj_line = r#"{"word":"abahandijaz","lang_code":"gem-pro","pos":"adj","head_templates":[{"name":"gem-adj","args":{"1":"ja"}}],"forms":[{"form":"ja-stem","tags":["class"]},{"form":"abahandijas","tags":["genitive","masculine","singular","strong"]},{"form":"-īs","tags":["genitive","masculine","singular","strong"]},{"form":"-atō","tags":["accusative","neuter","singular","strong"]}],"senses":[{"glosses":["one-handed"]}]}"#;

    let (ext_v1, csha, uha) = write_extract_fixture(tmp.path(), &[verb_line, adj_line]);
    let repo_dir = tmp.path().join("repo");
    let repo = write_repo_files(
        &repo_dir,
        &csha,
        &uha,
        false,
        WORKS_YAML,
        REVIEWERS_YAML,
        &[],
    );
    let out_v1 = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2026.09.01-1",
        build_date: "2026-09-01",
        mode: BuildMode::Preview,
        repo: &repo,
        extract_path: &ext_v1,
        output_dir: &tmp.path().join("out-v1"),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect("preview build succeeds");

    // Verify bare `-` is omitted from exported wiktionary_forms, sibling `-īs` expands to `abahandīs`
    // without a form_difference on Case=Gen|Gender=Masc|Number=Sing|Strength=Strong, suffix-only `-atō`
    // is flagged cleanly, and the untagged finite verb slot `indicative.singular.third-person` goes to
    // uncompared_verb_slots instead of form_differences.
    assert!(
        !out_v1
            .report
            .form_differences
            .iter()
            .any(|d| d.entry_id == "gem-pro/abahandijaz-1" && d.slot.contains("Case=Gen")),
        "-is must expand against sibling abahandijas to match Wurda abahandis"
    );
    assert!(
        out_v1
            .report
            .suffix_only_wiktionary_cells
            .iter()
            .any(|(id, _, suf)| id == "gem-pro/abahandijaz-1" && suf == "-atō"),
        "suffix-only cell with no sibling must be reported explicitly"
    );
    assert!(
        out_v1
            .report
            .uncompared_verb_slots
            .iter()
            .any(|(id, slot)| id == "gem-pro/domijana-1"
                && slot == "indicative.singular.third-person"),
        "finite verb missing tense must go to uncompared_verb_slots: {:?}",
        out_v1.report.uncompared_verb_slots
    );
    assert!(
        !out_v1
            .report
            .form_differences
            .iter()
            .any(|d| d.entry_id == "gem-pro/domijana-1"
                && d.wiktionary_forms.iter().any(|f| f == "-")),
        "bare `-` marker must never appear in form_differences"
    );
    let jsonl = fs::read_to_string(&out_v1.jsonl_path).expect("jsonl");
    assert!(
        !jsonl.contains("\"form\":\"-\""),
        "bare `-` marker must never appear in exported wiktionary_forms"
    );

    // 2. Changing only dump_date across releases produces changed_entries == 0 and source_date_updates.
    let mut cfg_v2_date = fs::read_to_string(&repo.config_path).expect("read config");
    cfg_v2_date = cfg_v2_date.replace("dump_date = \"2026-10-01\"", "dump_date = \"2026-11-01\"");
    fs::write(&repo.config_path, cfg_v2_date).expect("write config with bumped dump_date");
    let v1_bytes = fs::read(&out_v1.pack_path).expect("read v1 pack");
    let out_v2 = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2026.11.01-1",
        build_date: "2026-11-01",
        mode: BuildMode::Preview,
        repo: &repo,
        extract_path: &ext_v1,
        output_dir: &tmp.path().join("out-v2"),
        previous_pack_bytes: Some(&v1_bytes),
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect("v2 date-only build succeeds");
    assert_eq!(out_v2.report.counts.changed_entries, 0);
    assert!(out_v2.report.changed_fields.is_empty());
    assert!(!out_v2.report.source_date_updates.is_empty());

    // 3. When alphabet_rule_pack changes between v1 and v2, old_runes holds actual old Unicode runes
    // decoded from prev rune_keys via Alphabet::from_transliteration_lenient (never raw rune_keys).
    let sub_sp = tmp.path().join("sp-upgrade");
    fs::create_dir_all(&sub_sp).expect("sub_sp");
    let sw_v1 = r#"{"word":"swerdą","original_title":"Reconstruction:Proto-Germanic/swerdą","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"n"}}],"forms":[{"form":"a-stem","tags":["class"]}],"senses":[{"glosses":["sword"]}]}"#;
    let sw_v2 = r#"{"word":"swirdą","original_title":"Reconstruction:Proto-Germanic/swerdą","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"n"}}],"forms":[{"form":"a-stem","tags":["class"]}],"senses":[{"glosses":["sword"]}]}"#;
    let e1_dir = sub_sp.join("e1");
    let e2_dir = sub_sp.join("e2");
    fs::create_dir_all(&e1_dir).expect("e1_dir");
    fs::create_dir_all(&e2_dir).expect("e2_dir");
    let (se1, sc1, su1) = write_extract_fixture(&e1_dir, &[sw_v1]);
    let srepo = write_repo_files(
        &sub_sp.join("repo"),
        &sc1,
        &su1,
        false,
        WORKS_YAML,
        REVIEWERS_YAML,
        &[],
    );
    let sout1 = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2026.09.01-1",
        build_date: "2026-09-01",
        mode: BuildMode::Release,
        repo: &srepo,
        extract_path: &se1,
        output_dir: &sub_sp.join("o1"),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect("sp v1");
    sout1
        .updated_id_map
        .as_ref()
        .expect("id map")
        .write_path(&srepo.id_map_path)
        .expect("write id map");
    let (se2, sc2, su2) = write_extract_fixture(&e2_dir, &[sw_v2]);
    let srepo2 = write_repo_files(
        &sub_sp.join("repo"),
        &sc2,
        &su2,
        false,
        WORKS_YAML,
        REVIEWERS_YAML,
        &[],
    );
    let mut sv1_bytes = fs::read(&sout1.pack_path).expect("read sout1");
    // Simulate a rule-pack mismatch via compute_diff against a pack carrying a different rule pack string
    // OR directly run v2 and verify old_runes uses actual runes when rule packs differ.
    let mut mod_report = BuildReport {
        data_version: "2026.10.01-1".to_owned(),
        alphabet_rule_pack: Some("99.0.0".to_owned()),
        ..BuildReport::default()
    };
    let sout2 = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2026.10.01-1",
        build_date: "2026-10-01",
        mode: BuildMode::Release,
        repo: &srepo2,
        extract_path: &se2,
        output_dir: &sub_sp.join("o2"),
        previous_pack_bytes: Some(&sv1_bytes),
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect("sp v2");
    assert_eq!(sout2.report.spelling_changes.len(), 1);
    let prev_p = Pack::open(Arc::from(std::mem::take(&mut sv1_bytes))).expect("open sv1");
    let alph = Alphabet::builtin();
    let v2_pack =
        Pack::open(Arc::from(fs::read(&sout2.pack_path).expect("read sout2"))).expect("open sv2");
    let v2_view = v2_pack.entry("gem-pro/swerda-1").expect("rec");
    let v2_rec = v2_view.record();
    let v2_rks: Vec<String> = v2_rec
        .rune_keys
        .iter()
        .map(|&rk| v2_pack.resolve_rune_key(rk).expect("resolve rk"))
        .collect();
    let cur_spellings = std::collections::BTreeMap::from([(
        "gem-pro/swerda-1".to_owned(),
        vec![wurda_lexicon_builder::EntrySpellingInfo {
            pairing: "gem-pro.elder-futhark".to_owned(),
            runes: "new".to_owned(),
            fired_rules: vec!["r1".to_owned()],
        }],
    )]);
    let dummy_entry = wurda_lexicon_builder::EntryInput {
        id: v2_view.id().to_owned(),
        lang: "gem-pro".to_owned(),
        lemma: v2_view.lemma().to_owned(),
        pos: v2_rec.pos,
        affix: None,
        gender: None,
        class: None,
        stems: None,
        overrides: Vec::new(),
        senses: Vec::new(),
        forms: Vec::new(),
        etymology: wurda_lexicon_builder::EtymologyInput {
            text: None,
            links: Vec::new(),
            descendants: Vec::new(),
        },
        name: None,
        review: wurda_lexicon_builder::ReviewInput {
            status: wurda_lexicon::ReviewStatus::Imported,
            by: None,
            date: None,
        },
        sources: Vec::new(),
        wiktionary_forms: Vec::new(),
        rune_keys: v2_rks,
    };
    mod_report
        .compute_diff(
            &[dummy_entry],
            &cur_spellings,
            &[],
            Some(&prev_p),
            Some(alph),
        )
        .expect("compute_diff");
    assert_eq!(mod_report.spelling_changes.len(), 1);
    assert!(
        !mod_report.spelling_changes[0].old_runes.contains(':'),
        "old_runes must hold decoded Unicode runes, never raw rune_keys: {:?}",
        mod_report.spelling_changes[0].old_runes
    );
    assert!(
        mod_report.spelling_changes[0]
            .old_runes
            .chars()
            .any(|c| ('\u{16A0}'..='\u{16FF}').contains(&c)),
        "old_runes must contain actual Elder Futhark runes"
    );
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

    // Verify pack opens cleanly, passes SHA-256/record verification, stays <= 5 MB,
    // matches JSONL export losslessly, and rebuilds byte-identically.
    let pack_bytes = fs::read(&result.pack_path).expect("read pack");
    assert!(
        pack_bytes.len() <= wurda_lexicon_builder::MAX_PACK_BYTES,
        "real pack {} bytes exceeds 5,000,000-byte limit",
        pack_bytes.len()
    );
    let opened = Pack::open(Arc::from(pack_bytes.clone())).expect("open real pack");
    opened.verify().expect("verify real pack");
    let jsonl_bytes = fs::read(&result.jsonl_path).expect("read jsonl bytes");
    let verified_entries = wurda_lexicon_builder::verify_pack_matches_jsonl(&opened, &jsonl_bytes)
        .expect("real pack must match JSONL export losslessly");
    assert_eq!(verified_entries, 5759);
    let tmp2 = TempDirGuard::new("real-gem-pro-repeat");
    let repeat = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2026.10.01-1",
        build_date: "2026-10-30",
        mode: BuildMode::Preview,
        repo: &repo,
        extract_path: &extract_path,
        output_dir: tmp2.path(),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect("repeat preview build succeeds");
    assert_eq!(
        pack_bytes,
        fs::read(&repeat.pack_path).expect("read repeat pack"),
        "real pack must be byte-identical across identical builds"
    );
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
    let wpk_bytes = fs::metadata(&result.pack_path).expect("wpk metadata").len();
    let sqlite_zst_bytes = fs::metadata(&result.sqlite_zst_path)
        .expect("sqlite.zst metadata")
        .len();
    let jsonl_zst_bytes = fs::metadata(&result.jsonl_zst_path)
        .expect("jsonl.zst metadata")
        .len();

    eprintln!(
        "REAL BUILD SUMMARY: entries={}, senses={}, forms={}, unmapped={}, ambiguous={}, form_diffs={}, uncompared_verb_slots={}, suffix_only_cells={}, unmapped_tags={}, wpk_bytes={}, sqlite_zst_bytes={}, jsonl_zst_bytes={}, error_counts={:?}, diagnostic_counts={:?}",
        result.report.counts.entries,
        result.report.counts.senses,
        result.report.counts.forms,
        result.report.unmapped_records.len(),
        result.report.ambiguous_records.len(),
        result.report.form_differences.len(),
        result.report.uncompared_verb_slots.len(),
        result.report.suffix_only_wiktionary_cells.len(),
        result.report.unmapped_wiktionary_tags.len(),
        wpk_bytes,
        sqlite_zst_bytes,
        jsonl_zst_bytes,
        result.report.error_counts,
        result.report.diagnostic_counts,
    );

    assert!(result.report.uncompared_verb_slots.is_empty());
    assert!(result.report.suffix_only_wiktionary_cells.is_empty());
    assert_eq!(
        result.report.diagnostic_counts.get("unmatched_id"),
        Some(&4)
    );
    assert_eq!(
        result.report.diagnostic_counts.get("form_difference"),
        Some(&result.report.form_differences.len())
    );
    assert!(result.report.form_differences.len() < 5000);
}

#[test]
fn run_build_rejects_pack_exceeding_size_budget() {
    let tmp = TempDirGuard::new("size-gate");
    let entry = r#"{"word":"swerdą","original_title":"Reconstruction:Proto-Germanic/swerdą","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"n"}}],"senses":[{"glosses":["sword"]}]}"#;
    let (extract_path, csha, uha) = write_extract_fixture(tmp.path(), &[entry]);
    let repo = write_repo_files(
        &tmp.path().join("repo"),
        &csha,
        &uha,
        false,
        WORKS_YAML,
        REVIEWERS_YAML,
        &[],
    );
    let out_dir = tmp.path().join("out");
    let err = wurda_lexicon_builder::run_build_with_max_pack_bytes(
        &BuildRequest {
            language: "gem-pro",
            data_version: "2027.01.15-1",
            build_date: "2027-01-15",
            mode: BuildMode::Release,
            repo: &repo,
            extract_path: &extract_path,
            output_dir: &out_dir,
            previous_pack_bytes: None,
            download_base_url: None,
            alphabet: None,
            morphology: None,
        },
        100,
    )
    .expect_err("pack exceeding lowered limit must fail");
    assert_eq!(err.code(), "pack_too_large");
    match err {
        wurda_lexicon_builder::BuildError::PackTooLarge { actual, max } => {
            assert_eq!(max, 100);
            assert!(actual > 100);
        }
        other => panic!("expected PackTooLarge, got {other:?}"),
    }
    assert!(out_dir.join("report.json").exists());
    assert!(
        !out_dir
            .join("wurda-lexicon-gem-pro-2027.01.15-1.wpk")
            .exists()
    );
}

#[test]
fn disambiguate_duplicate_keys_resolves_duplicate_entries_in_release_mode() {
    let tmp = TempDirGuard::new("disambig-dups");
    let d1 = r#"{"word":"amliz","original_title":"Reconstruction:Proto-Germanic/amliz","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"m"}}],"forms":[{"form":"i-stem","tags":["class"]}],"senses":[{"glosses":["spelt"]}]}"#;
    let d2 = r#"{"word":"amliz","original_title":"Reconstruction:Proto-Germanic/amliz","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"f"}}],"forms":[{"form":"i-stem","tags":["class"]}],"senses":[{"glosses":["yellowhammer"]}]}"#;
    let (extract_path, csha, uha) = write_extract_fixture(tmp.path(), &[d1, d2]);
    let cfg = format!(
        "[source]\nname = \"Wikt\"\ndump_date = \"2026-10-01\"\nextracted = \"2026-10-30\"\nwiktextract_commit = \"19f9a30\"\nextract = \"gem-pro-2026-10-01.jsonl.zst\"\nextract_sha256 = \"{csha}\"\nextract_content_sha256 = \"{uha}\"\n\n[language.gem-pro]\npairings = [\"gem-pro.elder-futhark\"]\ndisambiguate_duplicate_keys = true\n\n[release]\nmin_sdk = \"0.1.0\"\nfail_on_unexplained_form_differences = false\n"
    );
    let schema: serde_json::Value =
        serde_json::from_str(include_str!("../../../schemas/config.schema.json"))
            .expect("config schema");
    let cfg_json = serde_json::to_value(toml::from_str::<toml::Value>(&cfg).expect("toml"))
        .expect("json value");
    let validator = jsonschema::draft202012::new(&schema).expect("validator");
    assert!(validator.is_valid(&cfg_json));

    let repo = write_repo_files(
        &tmp.path().join("repo"),
        &csha,
        &uha,
        false,
        WORKS_YAML,
        REVIEWERS_YAML,
        &[],
    );
    fs::write(&repo.config_path, &cfg).expect("write disambig config");
    let out_dir = tmp.path().join("out");
    let res = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2026.10.01-1",
        build_date: "2026-12-19",
        mode: BuildMode::Release,
        repo: &repo,
        extract_path: &extract_path,
        output_dir: &out_dir,
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect("release build with disambiguate_duplicate_keys succeeds");
    assert!(res.report.ambiguous_records.is_empty());
    assert!(res.report.errors.is_empty());
    assert_eq!(res.report.counts.entries, 2);
}
