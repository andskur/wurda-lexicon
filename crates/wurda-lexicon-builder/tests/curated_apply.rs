//! Integration tests for curated YAML parsing, JSON Schemas, validation, and re-import survival.

use std::collections::BTreeSet;
use std::fs;
use std::sync::Arc;

use wurda_lexicon::{
    AffixKind, EtymologyRelation, Gender, NameKind, OverrideKind, Pack, PackSource, Pos, Position,
    Resolution, ReviewStatus,
};
use wurda_lexicon_builder::{
    BuildMode, CuratedError, CuratedFile, IdError, IdMap, IdState, ImportConfig,
    MAX_CURATED_YAML_BYTES, PackInput, PackMetaInput, PackWriter, ReviewersFile, WorksFile,
    apply_curated, apply_curated_on_import, import_jsonl, load_curated_dir,
};

fn sample_works() -> WorksFile {
    WorksFile::from_yaml_str(
        r#"
works:
  kroonen-2013:
    author: Guus Kroonen
    title: Etymological Dictionary of Proto-Germanic
    year: 2013
    publisher: Brill
    kind: dictionary
    url: https://brill.com/display/title/19843
  antonsen-2002:
    author: Elmer Antonsen
    title: Runes and Germanic Linguistics
    year: 2002
    publisher: Mouton de Gruyter
    kind: monograph
"#,
        "sources/works.yaml",
    )
    .expect("valid works.yaml")
}

fn sample_reviewers() -> ReviewersFile {
    ReviewersFile::from_yaml_str(
        r#"
reviewers:
  maintainer-1:
    name: Test Maintainer
    role: maintainer
  expert-1:
    role: verifier
"#,
        "reviewers.yaml",
    )
    .expect("valid reviewers.yaml")
}

fn schema_validate(schema_path: &str, value: &serde_json::Value) {
    let raw = fs::read_to_string(schema_path).expect("read schema");
    let schema_json: serde_json::Value = serde_json::from_str(&raw).expect("parse schema json");
    let compiled = jsonschema::draft202012::new(&schema_json).expect("compile schema");
    let msgs: Vec<String> = compiled.iter_errors(value).map(|e| e.to_string()).collect();
    assert!(
        msgs.is_empty(),
        "schema validation failed for {schema_path}: {msgs:?}"
    );
}

#[test]
fn schemas_validate_catalogs_and_curated_files() {
    let works = sample_works();
    let reviewers = sample_reviewers();
    schema_validate(
        "../../schemas/works.schema.json",
        &serde_json::to_value(&works).expect("works json"),
    );
    schema_validate(
        "../../schemas/reviewers.schema.json",
        &serde_json::to_value(&reviewers).expect("reviewers json"),
    );

    let curated = CuratedFile::from_yaml_str(
        r#"
id: gem-pro/gastiz-1
changes:
  - op: name.set
    kind: element
    positions: [second]
    gender: Masc
    source: { inscription: gallehus-horn }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
  - op: review.set
    target: gender
    expect: Masc
    review: { status: verified, by: expert-1, date: 2027-01-12 }
"#,
        "gastiz-1.yaml",
    )
    .expect("valid curated");
    schema_validate(
        "../../schemas/curated.schema.json",
        &serde_json::to_value(&curated).expect("curated json"),
    );

    // Invalid ID fails schema validation; omitting `sources` on entry.add fails BOTH schema and Rust parser.
    let bad = serde_json::json!({ "id": "BAD_ID", "changes": [] });
    let raw = fs::read_to_string("../../schemas/curated.schema.json").expect("schema");
    let compiled =
        jsonschema::draft202012::new(&serde_json::from_str(&raw).expect("json")).expect("compile");
    assert!(!compiled.is_valid(&bad));
    let bad_paths: Vec<String> = compiled
        .iter_errors(&bad)
        .map(|e| e.instance_path().as_str().to_owned())
        .collect();
    assert!(
        bad_paths.iter().any(|p| p == "/id"),
        "expected useful error path '/id' for invalid id, got: {bad_paths:?}"
    );

    let missing_sources_field = r#"
id: gem-pro/custom-1
changes:
  - op: entry.add
    lemma: customą
    pos: noun
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#;
    assert!(matches!(
        CuratedFile::from_yaml_str(missing_sources_field, "missing-sources.yaml"),
        Err(CuratedError::Yaml { .. })
    ));
    let missing_sources_json = serde_json::json!({
        "id": "gem-pro/custom-1",
        "changes": [{
            "op": "entry.add",
            "lemma": "customą",
            "pos": "noun",
            "review": { "status": "reviewed", "by": "maintainer-1", "date": "2027-01-10" }
        }]
    });
    assert!(!compiled.is_valid(&missing_sources_json));
}

#[test]
fn rejects_yaml_tags_including_core_tags_anchors_aliases_duplicates_size_and_free_wiktionary() {
    // Quoted strings containing '!' or '&' must NOT produce false positives.
    let quoted_bang = CuratedFile::from_yaml_str(
        r#"
id: gem-pro/gastiz-1
changes:
  - op: gloss.add
    sense: s1
    text: "guest! & visitor"
    source: { inscription: gallehus-horn }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#,
        "quoted.yaml",
    );
    assert!(quoted_bang.is_ok());

    // Unknown top-level and nested fields rejected.
    assert!(matches!(
        CuratedFile::from_yaml_str(
            "id: gem-pro/gastiz-1\nextra: true\nchanges: []\n",
            "bad.yaml"
        ),
        Err(CuratedError::Yaml { .. })
    ));

    // Spec-disallowed aliases / legacy operations (`entry.merge`, `forms.set`, `masc`, `full`, `replace`).
    for bad_yaml in [
        r#"
id: gem-pro/gastiz-1
changes:
  - op: entry.merge
    target: gem-pro/other-1
    reason: bad
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#,
        r#"
id: gem-pro/gastiz-1
changes:
  - op: forms.set
    overrides:
      - kind: form
        slot: nom.sg
        form: x
        source: { inscription: gallehus-horn }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#,
        r#"
id: gem-pro/gastiz-1
changes:
  - op: gender.set
    gender: masc
    source: { inscription: gallehus-horn }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#,
        r#"
id: gem-pro/gastiz-1
changes:
  - op: name.set
    kind: full
    source: { inscription: gallehus-horn }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#,
        r#"
id: gem-pro/gastiz-1
changes:
  - op: class.set
    class: noun.i.m
    source: { wiktionary: { page: X, url: "http://x", dump_date: "2026-10-01" } }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#,
    ] {
        assert!(
            matches!(
                CuratedFile::from_yaml_str(bad_yaml, "rejected.yaml"),
                Err(CuratedError::Yaml { .. })
            ),
            "expected YAML rejection for:\n{bad_yaml}"
        );
    }

    // Anchors, aliases, custom tags, core `!!str` tags, and duplicate keys are all rejected.
    for security_bad in [
        "id: gem-pro/gastiz-1\nchanges:\n  - op: class.set\n    class: !custom noun.i.m\n    source: { inscription: g }\n    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }\n",
        "id: gem-pro/gastiz-1\nchanges:\n  - op: class.set\n    class: !!str noun.i.m\n    source: { inscription: g }\n    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }\n",
        "id: gem-pro/gastiz-1\nchanges:\n  - op: class.set\n    class: &cls noun.i.m\n    source: { inscription: g }\n    review: &rev { status: reviewed, by: maintainer-1, date: 2027-01-10 }\n  - op: gender.set\n    gender: Masc\n    source: { inscription: g }\n    review: *rev\n",
        "id: gem-pro/gastiz-1\nid: gem-pro/gastiz-2\nchanges:\n  - op: gender.set\n    gender: Masc\n    source: { inscription: g }\n    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }\n",
    ] {
        assert!(
            matches!(
                CuratedFile::from_yaml_str(security_bad, "sec.yaml"),
                Err(CuratedError::Yaml { .. })
            ),
            "expected security YAML error for:\n{security_bad}"
        );
    }

    // Reject inputs > MAX_CURATED_YAML_BYTES using valid YAML padded past 1 MiB (both in-memory and from disk).
    let mut big_works = String::from("works:\n");
    let mut idx = 0usize;
    while big_works.len() <= MAX_CURATED_YAML_BYTES {
        idx += 1;
        big_works.push_str(&format!(
            "  w{idx:05}:\n    author: Author\n    title: Title\n    year: 2000\n    publisher: Pub\n    kind: book\n"
        ));
    }
    let mem_err = WorksFile::from_yaml_str(&big_works, "huge-works.yaml")
        .expect_err("in-memory >1 MiB valid YAML must fail size guard");
    assert!(
        matches!(mem_err, CuratedError::Yaml { ref reason, .. } if reason.contains("1048576 byte limit")),
        "unexpected error: {mem_err:?}"
    );

    let dir = std::env::temp_dir().join(format!("wurda-curated-size-{}", std::process::id()));
    let _ = fs::create_dir_all(&dir);
    let huge_works = dir.join("works.yaml");
    fs::write(&huge_works, &big_works).expect("write huge");
    let disk_err = WorksFile::from_path(&huge_works)
        .expect_err("on-disk >1 MiB valid YAML must fail size guard");
    assert!(
        matches!(disk_err, CuratedError::Yaml { ref reason, .. } if reason.contains("1048576 byte limit")),
        "unexpected error: {disk_err:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn validation_errors_error_codes_and_preview_vs_release_isolation() {
    let works = sample_works();
    let reviewers = sample_reviewers();

    let jsonl = r#"{"word":"gastiz","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"m"}}],"senses":[{"glosses":["guest"]}],"forms":[{"form":"gastiz","tags":["nominative","singular","class","i-stem"]}]}"#;
    let mut entries: Vec<_> = import_jsonl(
        jsonl.as_bytes(),
        &ImportConfig {
            dump_date: "2026-10-01".to_owned(),
            lang_code: "gem-pro".to_owned(),
        },
    )
    .expect("import")
    .imported;
    let mut id_map = IdMap::new();
    id_map
        .assign_ids(&mut entries, "gem-pro", "2026-10-30")
        .expect("assign");
    let mut active: Vec<_> = entries.into_iter().map(|e| e.entry).collect();

    // 1. Missing source on entry.add AND on non-add op (`name.set`, `class.set` empty locator).
    let unsourced_add = CuratedFile::from_yaml_str(
        r#"
id: gem-pro/custom-1
changes:
  - op: entry.add
    lemma: customą
    pos: noun
    sources: []
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#,
        "custom-1.yaml",
    )
    .expect("yaml");
    let err = apply_curated(
        std::slice::from_ref(&unsourced_add),
        &mut active,
        &mut id_map,
        &works,
        &reviewers,
        "2027-01-15",
        BuildMode::Release,
    )
    .expect_err("release must fail on unsourced entry.add");
    assert_eq!(err.code(), "unsourced_fact");

    // In Preview mode, unsourced facts do NOT fail and are recorded in `report.unsourced`,
    // leaving `active` unchanged!
    let preview_unsourced = apply_curated(
        &[unsourced_add],
        &mut active.clone(),
        &mut id_map,
        &works,
        &reviewers,
        "2027-01-15",
        BuildMode::Preview,
    )
    .expect("preview records unsourced");
    assert_eq!(preview_unsourced.unsourced.len(), 1);
    assert_eq!(preview_unsourced.unsourced[0].code, "unsourced_fact");
    assert_eq!(preview_unsourced.applied, 0);

    let unsourced_name = CuratedFile::from_yaml_str(
        r#"
id: gem-pro/gastiz-1
changes:
  - op: name.set
    kind: element
    positions: [second]
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#,
        "gastiz-1.yaml",
    )
    .expect("yaml");
    let name_err = apply_curated(
        &[unsourced_name],
        &mut active,
        &mut id_map,
        &works,
        &reviewers,
        "2027-01-15",
        BuildMode::Release,
    )
    .expect_err("unsourced name.set fails Release");
    assert_eq!(name_err.code(), "unsourced_fact");

    let empty_loc = CuratedFile::from_yaml_str(
        r#"
id: gem-pro/gastiz-1
changes:
  - op: class.set
    class: noun.i.m
    source: { work: kroonen-2013, locator: "  " }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#,
        "gastiz-1.yaml",
    )
    .expect("yaml");
    assert_eq!(
        apply_curated(
            &[empty_loc],
            &mut active,
            &mut id_map,
            &works,
            &reviewers,
            "2027-01-15",
            BuildMode::Release,
        )
        .expect_err("empty locator fails")
        .code(),
        "unsourced_fact"
    );

    // Unknown work key fails Release ("unsourced_fact") and is recorded in Preview.
    let unknown_work = CuratedFile::from_yaml_str(
        r#"
id: gem-pro/gastiz-1
changes:
  - op: class.set
    class: noun.i.m
    source: { work: missing-book, locator: "p. 1" }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#,
        "gastiz-1.yaml",
    )
    .expect("yaml");
    assert_eq!(
        apply_curated(
            std::slice::from_ref(&unknown_work),
            &mut active,
            &mut id_map,
            &works,
            &reviewers,
            "2027-01-15",
            BuildMode::Release,
        )
        .expect_err("unknown work fails Release")
        .code(),
        "unsourced_fact"
    );
    let preview_work = apply_curated(
        &[unknown_work],
        &mut active.clone(),
        &mut id_map,
        &works,
        &reviewers,
        "2027-01-15",
        BuildMode::Preview,
    )
    .expect("preview records unknown work");
    assert_eq!(preview_work.unsourced.len(), 1);
    assert_eq!(preview_work.unsourced[0].code, "unsourced_fact");

    // 2. MissingReason on remove/move/retire.
    for reasonless_yaml in [
        "id: gem-pro/gastiz-1\nchanges:\n  - op: entry.move\n    new_page: R/x\n    reason: \"   \"\n    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }\n",
        "id: gem-pro/gastiz-1\nchanges:\n  - op: entry.retire\n    reason: \"\"\n    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }\n",
        "id: gem-pro/gastiz-1\nchanges:\n  - op: gloss.remove\n    sense: s1\n    expect: guest\n    reason: \"\"\n    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }\n",
        "id: gem-pro/gastiz-1\nchanges:\n  - op: etymology.remove\n    relation: cognate\n    lang: got\n    term: gasts\n    reason: \"\"\n    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }\n",
    ] {
        let parsed = CuratedFile::from_yaml_str(reasonless_yaml, "reasonless.yaml").expect("yaml");
        assert!(matches!(
            apply_curated(
                &[parsed],
                &mut active,
                &mut id_map,
                &works,
                &reviewers,
                "2027-01-15",
                BuildMode::Release,
            ),
            Err(CuratedError::MissingReason { .. })
        ));
    }

    // 3. Invalid review metadata (including unknown `by` when status == imported!).
    for bad_rev in [
        "review: { status: reviewed, date: 2027-01-10 }",
        "review: { status: verified, by: expert-1 }",
        "review: { status: verified, by: nobody, date: 2027-01-10 }",
        "review: { status: imported, by: nobody }",
        "review: { status: reviewed, by: maintainer-1, date: 2027-02-30 }",
    ] {
        let yaml = format!(
            "id: gem-pro/gastiz-1\nchanges:\n  - op: gender.set\n    gender: Masc\n    source: {{ inscription: gallehus-horn }}\n    {bad_rev}\n"
        );
        let parsed = CuratedFile::from_yaml_str(&yaml, "gastiz-1.yaml").expect("yaml");
        let err = apply_curated(
            &[parsed],
            &mut active,
            &mut id_map,
            &works,
            &reviewers,
            "2027-01-15",
            BuildMode::Preview,
        )
        .expect_err("must reject invalid review");
        assert!(
            matches!(
                err,
                CuratedError::InvalidReview { .. } | CuratedError::Id(IdError::InvalidDate(_))
            ),
            "unexpected err: {err:?}"
        );
        assert_eq!(err.code(), "curated_invalid");
    }

    // 4. Per-override `ov.review: { status: imported }` inside a `reviewed` change MUST fail Release!
    let imported_ov = CuratedFile::from_yaml_str(
        r#"
id: gem-pro/gastiz-1
changes:
  - op: overrides.set
    overrides:
      - kind: form
        slot: nom.sg
        form: gastiz
        source: { inscription: gallehus-horn }
        review: { status: imported }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#,
        "gastiz-1.yaml",
    )
    .expect("yaml");
    let ov_err = apply_curated(
        &[imported_ov],
        &mut active,
        &mut id_map,
        &works,
        &reviewers,
        "2027-01-15",
        BuildMode::Release,
    )
    .expect_err("imported per-override review must fail Release");
    assert_eq!(ov_err.code(), "unreviewed_change");

    // 5. Preview leaves caller's `id_map` untouched even for `entry.retire` or `entry.add`!
    let snapshot_tsv = id_map.to_tsv_string();
    let preview_retire_and_add = vec![
        CuratedFile::from_yaml_str(
            r#"
id: gem-pro/gastiz-1
changes:
  - op: entry.retire
    reason: unreviewed preview test
    review: { status: imported }
"#,
            "gastiz-1.yaml",
        )
        .expect("yaml"),
        CuratedFile::from_yaml_str(
            r#"
id: gem-pro/newpropn-1
changes:
  - op: entry.add
    lemma: Wōdanaz
    pos: propn
    sources:
      - { inscription: nordendorf-fibula }
    review: { status: imported }
"#,
            "newpropn-1.yaml",
        )
        .expect("yaml"),
    ];
    let mut preview_entries = active.clone();
    let prev_rep = apply_curated(
        &preview_retire_and_add,
        &mut preview_entries,
        &mut id_map,
        &works,
        &reviewers,
        "2027-01-15",
        BuildMode::Preview,
    )
    .expect("preview succeeds");
    assert_eq!(prev_rep.unreviewed.len(), 2);
    assert_eq!(id_map.to_tsv_string(), snapshot_tsv);
    assert_eq!(
        id_map.get("gem-pro/gastiz-1").expect("still active").state,
        IdState::Active
    );

    // 6. Unknown entry ID -> `UnknownEntryId` ("unmatched_id").
    let unknown_id = CuratedFile::from_yaml_str(
        r#"
id: gem-pro/missing-1
changes:
  - op: gender.set
    gender: Masc
    source: { inscription: gallehus-horn }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#,
        "missing-1.yaml",
    )
    .expect("yaml");
    let unk_err = apply_curated(
        &[unknown_id],
        &mut active,
        &mut id_map,
        &works,
        &reviewers,
        "2027-01-15",
        BuildMode::Release,
    )
    .expect_err("unknown id");
    assert_eq!(unk_err.code(), "unmatched_id");

    // 7. Invalid self-redirect & transactional rollback + duplicate targets.
    let self_redirect = CuratedFile::from_yaml_str(
        r#"
id: gem-pro/gastiz-1
changes:
  - op: entry.retire
    redirect_to: gem-pro/gastiz-1
    reason: bad redirect
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#,
        "gastiz-1.yaml",
    )
    .expect("yaml");
    assert!(matches!(
        apply_curated(
            &[self_redirect],
            &mut active,
            &mut id_map,
            &works,
            &reviewers,
            "2027-01-15",
            BuildMode::Release,
        ),
        Err(CuratedError::Id(IdError::SelfRedirect(_)))
    ));
    assert_eq!(id_map.to_tsv_string(), snapshot_tsv);

    let f1 = CuratedFile::from_yaml_str(
        r#"
id: gem-pro/gastiz-1
changes:
  - op: class.set
    class: noun.i.m
    source: { inscription: gallehus-horn }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#,
        "gastiz-1.yaml",
    )
    .expect("yaml");
    assert!(matches!(
        apply_curated(
            &[f1.clone(), f1],
            &mut active,
            &mut id_map,
            &works,
            &reviewers,
            "2027-01-15",
            BuildMode::Release,
        ),
        Err(CuratedError::DuplicateTargetId(id)) if id == "gem-pro/gastiz-1"
    ));
}

#[test]
fn entry_add_uses_build_date_and_wiktextract_pos_in_id_map() {
    let works = sample_works();
    let reviewers = sample_reviewers();
    let mut id_map = IdMap::new();
    let mut entries = Vec::new();

    let add_file = CuratedFile::from_yaml_str(
        r#"
id: gem-pro/wodana-1
changes:
  - op: entry.add
    lemma: Wōdanaz
    pos: propn
    sources:
      - { inscription: nordendorf-fibula }
    review: { status: imported }
"#,
        "wodana-1.yaml",
    )
    .expect("yaml");

    // Verify Preview uses build_date (no 1970-01-01) and Release commits raw `name` pos.
    let rep_prev = apply_curated(
        std::slice::from_ref(&add_file),
        &mut entries,
        &mut id_map,
        &works,
        &reviewers,
        "2027-02-01",
        BuildMode::Preview,
    )
    .expect("preview");
    assert_eq!(rep_prev.added_entries, vec!["gem-pro/wodana-1"]);
    assert!(id_map.is_empty(), "Preview must not mutate caller IdMap");

    let mut entries_rel = Vec::new();
    let add_reviewed = CuratedFile::from_yaml_str(
        r#"
id: gem-pro/wodana-1
changes:
  - op: entry.add
    lemma: Wōdanaz
    pos: propn
    sources:
      - { inscription: nordendorf-fibula }
    review: { status: reviewed, by: maintainer-1, date: 2027-02-05 }
"#,
        "wodana-1.yaml",
    )
    .expect("yaml");
    apply_curated(
        &[add_reviewed],
        &mut entries_rel,
        &mut id_map,
        &works,
        &reviewers,
        "2027-02-01",
        BuildMode::Release,
    )
    .expect("release");
    let row = id_map.get("gem-pro/wodana-1").expect("registered");
    assert_eq!(row.pos, "name");
    assert_eq!(row.date, "2027-02-05");
}

#[test]
fn detects_exact_stale_operations_when_upstream_changes() {
    let works = sample_works();
    let reviewers = sample_reviewers();
    let jsonl = r#"{"word":"gastiz","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"m"}}],"senses":[{"glosses":["host"]}],"forms":[]}"#;
    let mut imported = import_jsonl(
        jsonl.as_bytes(),
        &ImportConfig {
            dump_date: "2026-10-01".to_owned(),
            lang_code: "gem-pro".to_owned(),
        },
    )
    .expect("import")
    .imported;
    let mut id_map = IdMap::new();
    id_map
        .assign_ids(&mut imported, "gem-pro", "2026-10-30")
        .expect("assign");
    let mut entries: Vec<_> = imported.into_iter().map(|e| e.entry).collect();

    let stale_file = CuratedFile::from_yaml_str(
        r#"
id: gem-pro/gastiz-1
changes:
  - op: gloss.add
    sense: s99
    text: nonexistent sense gloss
    source: { work: kroonen-2013, locator: "p. 170" }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
  - op: gloss.replace
    sense: s1
    expect: guest
    text: stranger
    source: { work: kroonen-2013, locator: "p. 170" }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
  - op: gloss.remove
    sense: s2
    expect: missing
    reason: absent upstream
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
  - op: etymology.remove
    relation: cognate
    lang: got
    term: gasts
    reason: absent upstream
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
  - op: review.set
    target: gender
    expect: Fem
    review: { status: verified, by: expert-1, date: 2027-01-12 }
  - op: review.set
    target: class
    expect: noun.a.m
    review: { status: verified, by: expert-1, date: 2027-01-12 }
"#,
        "gastiz-1.yaml",
    )
    .expect("yaml");

    let report = apply_curated(
        &[stale_file],
        &mut entries,
        &mut id_map,
        &works,
        &reviewers,
        "2027-01-15",
        BuildMode::Release,
    )
    .expect("stale changes are reported");
    assert_eq!(report.applied, 0);
    let stale_ops: Vec<&str> = report.stale.iter().map(|r| r.op.as_str()).collect();
    assert_eq!(
        stale_ops,
        vec![
            "gloss.add",
            "gloss.replace",
            "gloss.remove",
            "etymology.remove",
            "review.set",
            "review.set",
        ]
    );
    assert!(report.stale.iter().all(|r| r.code == "stale_change"));
    assert_eq!(entries[0].senses[0].glosses[0].text, "host");
    assert_eq!(
        entries[0].gender.as_ref().expect("g").review.status,
        ReviewStatus::Imported
    );
}

#[test]
fn real_reimport_sequence_handles_upstream_rename_and_all_curated_ops() {
    let works = sample_works();
    let reviewers = sample_reviewers();

    let dir = std::env::temp_dir().join(format!("wurda-curated-real-seq-{}", std::process::id()));
    let lang_dir = dir.join("curated").join("gem-pro");
    fs::create_dir_all(&lang_dir).expect("mkdir");
    fs::write(lang_dir.join(".gitkeep"), "").expect("gitkeep");

    // Step 1: Import dump v1 (`hildiz` at page `Reconstruction:Proto-Germanic/hildiz`, etc.)
    let dump_v1 = [
        r#"{"word":"gastiz","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"m"}}],"senses":[{"glosses":["guest"]},{"glosses":["remove-me"]}],"etymology_templates":[{"name":"cog","args":{"1":"got","2":"gasts"}}],"forms":[]}"#,
        r#"{"word":"hildiz","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"f"}}],"senses":[{"glosses":["battle"]}],"forms":[]}"#,
        r#"{"word":"oldword","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"m"}}],"senses":[{"glosses":["old"]}],"forms":[]}"#,
        r#"{"word":"defunct","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"n"}}],"senses":[{"glosses":["ghost"]}],"forms":[]}"#,
    ]
    .join("\n");

    let mut id_map = IdMap::new();
    let mut imp_v1 = import_jsonl(
        dump_v1.as_bytes(),
        &ImportConfig {
            dump_date: "2026-10-01".to_owned(),
            lang_code: "gem-pro".to_owned(),
        },
    )
    .expect("import v1")
    .imported;
    id_map
        .assign_ids(&mut imp_v1, "gem-pro", "2026-10-30")
        .expect("assign v1");

    // Step 2: Write curated files covering EVERY operation (including entry.move AFTER upstream move!).
    fs::write(
        lang_dir.join("gastiz-1.yaml"),
        r#"
id: gem-pro/gastiz-1
changes:
  - op: name.set
    kind: element
    positions: [second]
    gender: Masc
    source: { inscription: gallehus-horn }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
  - op: gloss.replace
    sense: s1
    expect: guest
    text: guest, stranger
    source: { work: kroonen-2013, locator: "p. 170" }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
  - op: gloss.add
    sense: s1
    lang: en
    text: visitor
    source: { work: kroonen-2013, locator: "p. 170" }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
  - op: gloss.add
    sense: s3
    new_sense: true
    text: added sense gloss
    tags: [poetic]
    source: { work: antonsen-2002, locator: "p. 10" }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
  - op: gloss.remove
    sense: s2
    expect: remove-me
    reason: spurious duplicate gloss
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
  - op: etymology.remove
    relation: cognate
    lang: got
    term: gasts
    reason: spurious link in test fixture
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
  - op: class.set
    class: noun.i.m
    source: { work: kroonen-2013, locator: "p. 170" }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
  - op: gender.set
    gender: Masc
    source: { work: kroonen-2013, locator: "p. 170" }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
  - op: stems.set
    stems: [gast]
    source: { work: kroonen-2013, locator: "p. 170" }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
  - op: overrides.set
    overrides:
      - kind: form
        slot: nom.sg
        form: gastiz
        source: { inscription: gallehus-horn }
      - kind: defective
        slot: voc.pl
        source: { work: kroonen-2013, locator: "p. 170" }
      - kind: full_table
        slot: full
        form: custom-table
        source: { work: kroonen-2013, locator: "p. 170" }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
  - op: etymology.add
    relation: inherited
    lang: ine-pro
    term: "*gʰóstis"
    gloss: stranger
    source: { work: kroonen-2013, locator: "p. 170" }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
  - op: descendant.add
    lang: non
    term: gestr
    source: { work: kroonen-2013, locator: "p. 170" }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
  - op: review.set
    target: entry
    expect: gastiz
    review: { status: verified, by: expert-1, date: 2027-01-12 }
  - op: review.set
    target: gender
    expect: Masc
    review: { status: verified, by: expert-1, date: 2027-01-12 }
  - op: review.set
    target: overrides.nom.sg
    expect: gastiz
    review: { status: verified, by: expert-1, date: 2027-01-12 }
  - op: review.set
    target: senses.s1.glosses.en
    expect: guest, stranger
    review: { status: verified, by: expert-1, date: 2027-01-12 }
"#,
    )
    .expect("write gastiz-1");

    // hildiz-1 moves upstream AND gets a gloss.add in the SAME curated file!
    fs::write(
        lang_dir.join("hildiz-1.yaml"),
        r#"
id: gem-pro/hildiz-1
changes:
  - op: entry.move
    new_page: Reconstruction:Proto-Germanic/hildiz_renamed
    new_lemma: hildiz
    reason: Wiktionary moved the page title
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
  - op: gloss.add
    sense: s1
    text: war, combat
    source: { work: kroonen-2013, locator: "p. 225" }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#,
    )
    .expect("write hildiz-1");

    // oldword-1 retires WITH redirect_to: gem-pro/gastiz-1
    fs::write(
        lang_dir.join("oldword-1.yaml"),
        r#"
id: gem-pro/oldword-1
changes:
  - op: entry.retire
    redirect_to: gem-pro/gastiz-1
    reason: duplicate lemma merged into gastiz-1
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#,
    )
    .expect("write oldword-1");

    // defunct-1 retires without redirect
    fs::write(
        lang_dir.join("defunct-1.yaml"),
        r#"
id: gem-pro/defunct-1
changes:
  - op: entry.retire
    reason: ghost reconstruction without attestation
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#,
    )
    .expect("write defunct-1");

    // custom-1 entry.add
    fs::write(
        lang_dir.join("custom-1.yaml"),
        r#"
id: gem-pro/custom-1
changes:
  - op: entry.add
    lemma: custom-
    pos: x
    affix: prefix
    senses:
      - id: s1
        glosses:
          - lang: en
            text: curated prefix
            source: { work: antonsen-2002, locator: "p. 42" }
            review: { status: verified, by: expert-1, date: 2027-01-12 }
    sources:
      - { work: antonsen-2002, locator: "p. 42" }
    review: { status: verified, by: expert-1, date: 2027-01-12 }
"#,
    )
    .expect("write custom-1");

    let files = load_curated_dir(&lang_dir, "gem-pro").expect("load curated dir");
    assert_eq!(files.len(), 5);

    // Real re-import sequence: dump v2 moves hildiz's page BEFORE apply_curated_on_import runs!
    let dump_v2 = [
        r#"{"word":"gastiz","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"m"}}],"senses":[{"glosses":["guest"]},{"glosses":["remove-me"]}],"etymology_templates":[{"name":"cog","args":{"1":"got","2":"gasts"}}],"forms":[]}"#,
        r#"{"word":"hildiz","original_title":"Reconstruction:Proto-Germanic/hildiz_renamed","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"f"}}],"senses":[{"glosses":["battle"]}],"forms":[]}"#,
    ]
    .join("\n");

    let mut imp_v2 = import_jsonl(
        dump_v2.as_bytes(),
        &ImportConfig {
            dump_date: "2026-11-01".to_owned(),
            lang_code: "gem-pro".to_owned(),
        },
    )
    .expect("import v2")
    .imported;

    // Step 3: assign_ids against unmoved id_map holds renamed hildiz in pending_new (entry.id == "").
    let assign_v2 = id_map
        .assign_ids(&mut imp_v2, "gem-pro", "2026-11-02")
        .expect("assign v2");
    assert_eq!(assign_v2.pending_new.len(), 1);
    assert!(imp_v2[1].entry.id.is_empty());

    // Step 4 (Preview first): resolves moved entry & applies gloss.add WITHOUT mutating caller's `id_map`!
    let unmoved_tsv = id_map.to_tsv_string();
    let (prev_entries, prev_report) = apply_curated_on_import(
        &files,
        &mut imp_v2,
        &mut id_map,
        &works,
        &reviewers,
        "2027-01-15",
        BuildMode::Preview,
    )
    .expect("preview apply_curated_on_import");
    assert_eq!(id_map.to_tsv_string(), unmoved_tsv);
    assert!(prev_report.stale.is_empty());
    let prev_hildiz = prev_entries
        .iter()
        .find(|e| e.id == "gem-pro/hildiz-1")
        .expect("moved hildiz-1 present in preview");
    assert!(
        prev_hildiz.senses[0]
            .glosses
            .iter()
            .any(|g| g.text == "war, combat")
    );

    // Step 4 (Release): commits moved IdMap, retires oldword-1/defunct-1, adds custom-1, applies all ops.
    let (entries_v2, report_v2) = apply_curated_on_import(
        &files,
        &mut imp_v2,
        &mut id_map,
        &works,
        &reviewers,
        "2027-01-15",
        BuildMode::Release,
    )
    .expect("release apply_curated_on_import");
    assert!(report_v2.stale.is_empty());
    assert!(report_v2.unreviewed.is_empty());
    assert_eq!(report_v2.added_entries, vec!["gem-pro/custom-1"]);
    assert_eq!(report_v2.moved_entries, vec!["gem-pro/hildiz-1"]);
    assert_eq!(
        report_v2.retired_entries,
        vec!["gem-pro/defunct-1", "gem-pro/oldword-1"]
    );

    let pack_v2 = build_pack(&entries_v2, &id_map);

    // Re-importing dump v2 a second time is byte-identical.
    let mut imp_v2_again = import_jsonl(
        dump_v2.as_bytes(),
        &ImportConfig {
            dump_date: "2026-11-01".to_owned(),
            lang_code: "gem-pro".to_owned(),
        },
    )
    .expect("import v2 again")
    .imported;
    let assign_again = id_map
        .assign_ids(&mut imp_v2_again, "gem-pro", "2026-11-02")
        .expect("assign v2 again");
    assert!(assign_again.unmatched.is_empty());
    assert!(assign_again.newly_created.is_empty());
    let (entries_v2_again, report_again) = apply_curated_on_import(
        &files,
        &mut imp_v2_again,
        &mut id_map,
        &works,
        &reviewers,
        "2027-01-15",
        BuildMode::Release,
    )
    .expect("apply v2 again");
    assert!(report_again.stale.is_empty());
    assert_eq!(pack_v2, build_pack(&entries_v2_again, &id_map));

    // Verify all applied changes, removals, redirects, and reviews inside opened pack!
    let pack = Pack::open(Arc::from(pack_v2)).expect("open pack");
    let active_ids: BTreeSet<&str> = entries_v2.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(
        active_ids,
        BTreeSet::from(["gem-pro/custom-1", "gem-pro/gastiz-1", "gem-pro/hildiz-1"])
    );
    assert_eq!(
        pack.resolve("gem-pro/oldword-1"),
        Resolution::Redirected {
            to: "gem-pro/gastiz-1".to_owned()
        }
    );
    assert_eq!(pack.resolve("gem-pro/defunct-1"), Resolution::Retired);

    let custom = pack
        .entry("gem-pro/custom-1")
        .expect("custom-1")
        .to_owned()
        .expect("owned");
    assert_eq!(custom.pos, Pos::X);
    assert_eq!(custom.affix, Some(AffixKind::Prefix));

    let gastiz = entries_v2
        .iter()
        .find(|e| e.id == "gem-pro/gastiz-1")
        .expect("gastiz-1");
    assert_eq!(gastiz.review.status, ReviewStatus::Verified);
    assert_eq!(gastiz.class.as_ref().expect("class").value, "noun.i.m");
    assert_eq!(gastiz.gender.as_ref().expect("gender").value, Gender::Masc);
    assert_eq!(
        gastiz.gender.as_ref().expect("gender").review.status,
        ReviewStatus::Verified
    );
    assert_eq!(gastiz.stems.as_ref().expect("stems").value, vec!["gast"]);
    assert_eq!(gastiz.overrides.len(), 3);
    assert_eq!(gastiz.overrides[0].kind, OverrideKind::FullTable);
    assert_eq!(gastiz.overrides[1].kind, OverrideKind::Form);
    assert_eq!(gastiz.overrides[1].review.status, ReviewStatus::Verified);
    assert_eq!(gastiz.overrides[2].kind, OverrideKind::Defective);
    // s2 ("remove-me") removed cleanly, s1 replaced+added, s3 created via new_sense: true.
    assert_eq!(gastiz.senses.len(), 2);
    assert_eq!(gastiz.senses[0].id, "s1");
    assert_eq!(gastiz.senses[0].glosses[0].text, "guest, stranger");
    assert_eq!(
        gastiz.senses[0].glosses[0].review.status,
        ReviewStatus::Verified
    );
    assert_eq!(gastiz.senses[0].glosses[1].text, "visitor");
    assert_eq!(gastiz.senses[1].id, "s3");
    // Cognate got/gasts removed; inherited ine-pro/*ghostis added.
    assert_eq!(gastiz.etymology.links.len(), 1);
    assert_eq!(
        gastiz.etymology.links[0].relation,
        EtymologyRelation::Inherited
    );
    assert_eq!(gastiz.etymology.descendants[0].term, "gestr");
    let name = gastiz.name.as_ref().expect("name");
    assert_eq!(name.kind, NameKind::Element);
    assert_eq!(name.positions, vec![Position::Second]);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn entry_move_rejects_upstream_split_collision_and_resolves_or_reports_pending_entries() {
    let works = sample_works();
    let reviewers = sample_reviewers();

    // Split repro: dump v1 has G (gastiz) and H (hildiz).
    // Dump v2 has H at the old page, H at a new page, and no G.
    let dump_v1 = [
        r#"{"word":"gastiz","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"m"}}],"senses":[{"glosses":["guest"]}],"forms":[]}"#,
        r#"{"word":"hildiz","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"f"}}],"senses":[{"glosses":["battle"]}],"forms":[]}"#,
    ]
    .join("\n");

    let mut id_map = IdMap::new();
    let mut imp_v1 = import_jsonl(
        dump_v1.as_bytes(),
        &ImportConfig {
            dump_date: "2026-10-01".to_owned(),
            lang_code: "gem-pro".to_owned(),
        },
    )
    .expect("v1")
    .imported;
    id_map
        .assign_ids(&mut imp_v1, "gem-pro", "2026-10-30")
        .expect("assign v1");

    let dump_split = [
        r#"{"word":"hildiz","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"f"}}],"senses":[{"glosses":["battle"]}],"forms":[]}"#,
        r#"{"word":"hildiz","original_title":"Reconstruction:Proto-Germanic/hildiz_new","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"f"}}],"senses":[{"glosses":["combat"]}],"forms":[]}"#,
    ]
    .join("\n");
    let mut imp_split = import_jsonl(
        dump_split.as_bytes(),
        &ImportConfig {
            dump_date: "2026-11-01".to_owned(),
            lang_code: "gem-pro".to_owned(),
        },
    )
    .expect("split import")
    .imported;
    let assign_split = id_map
        .assign_ids(&mut imp_split, "gem-pro", "2026-11-02")
        .expect("assign split");
    assert_eq!(assign_split.pending_new.len(), 1);
    assert_eq!(imp_split[0].entry.id, "gem-pro/hildiz-1");

    let move_hildiz = CuratedFile::from_yaml_str(
        r#"
id: gem-pro/hildiz-1
changes:
  - op: entry.move
    new_page: Reconstruction:Proto-Germanic/hildiz_new
    reason: upstream move
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#,
        "hildiz-1.yaml",
    )
    .expect("yaml");

    let split_err = apply_curated_on_import(
        std::slice::from_ref(&move_hildiz),
        &mut imp_split,
        &mut id_map,
        &works,
        &reviewers,
        "2027-01-15",
        BuildMode::Release,
    )
    .expect_err("split collision must fail instead of emitting duplicate IDs");
    assert!(matches!(
        split_err,
        CuratedError::InvalidOperation { ref id, ref op, .. }
        if id == "gem-pro/hildiz-1" && op == "entry.move"
    ));

    // Scenario 2: dump_v2 has renamed hildiz AND brand-new word nyjaz, while G is missing.
    // 2a) Without retiring G, nyjaz remains held in report.pending_new (and G in report.unmatched).
    let dump_with_new = [
        r#"{"word":"hildiz","original_title":"Reconstruction:Proto-Germanic/hildiz_new","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"f"}}],"senses":[{"glosses":["battle"]}],"forms":[]}"#,
        r#"{"word":"nyjaz","lang_code":"gem-pro","pos":"adj","senses":[{"glosses":["new"]}],"forms":[]}"#,
    ]
    .join("\n");
    let mut imp_new = import_jsonl(
        dump_with_new.as_bytes(),
        &ImportConfig {
            dump_date: "2026-11-01".to_owned(),
            lang_code: "gem-pro".to_owned(),
        },
    )
    .expect("new import")
    .imported;
    id_map
        .assign_ids(&mut imp_new, "gem-pro", "2026-11-02")
        .expect("assign");

    let (prev_entries, prev_rep) = apply_curated_on_import(
        std::slice::from_ref(&move_hildiz),
        &mut imp_new,
        &mut id_map,
        &works,
        &reviewers,
        "2027-01-15",
        BuildMode::Preview,
    )
    .expect("preview with pending");
    assert_eq!(prev_entries.len(), 1);
    assert_eq!(prev_entries[0].id, "gem-pro/hildiz-1");
    assert_eq!(prev_rep.unmatched.len(), 1);
    assert_eq!(prev_rep.unmatched[0].id, "gem-pro/gastiz-1");
    assert_eq!(prev_rep.pending_new.len(), 1);
    assert_eq!(prev_rep.pending_new[0].key.page, "nyjaz");

    // 2b) Retiring G unblocks nyjaz during the SAME build!
    let retire_gastiz = CuratedFile::from_yaml_str(
        r#"
id: gem-pro/gastiz-1
changes:
  - op: entry.retire
    reason: removed upstream
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#,
        "gastiz-1.yaml",
    )
    .expect("yaml");
    let (rel_entries, rel_rep) = apply_curated_on_import(
        &[retire_gastiz, move_hildiz],
        &mut imp_new,
        &mut id_map,
        &works,
        &reviewers,
        "2027-01-15",
        BuildMode::Release,
    )
    .expect("release unblocks nyjaz");
    assert!(rel_rep.unmatched.is_empty());
    assert!(rel_rep.pending_new.is_empty());
    assert_eq!(rel_rep.newly_assigned_ids, vec!["gem-pro/nyjaz-1"]);
    let ids: BTreeSet<&str> = rel_entries.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, BTreeSet::from(["gem-pro/hildiz-1", "gem-pro/nyjaz-1"]));
}

#[test]
fn entry_move_new_lemma_updates_entry_lemma_first_run_and_idempotently() {
    let dump = r#"{"word":"ginn(ij)az","original_title":"Reconstruction:Proto-Germanic/ginn(ij)az","lang_code":"gem-pro","pos":"adj","head_templates":[{"name":"gem-adj","args":{}}],"senses":[{"glosses":["wide, spacious"]}],"forms":[]}"#;
    let mut imp = import_jsonl(
        dump.as_bytes(),
        &ImportConfig {
            dump_date: "2026-10-01".to_owned(),
            lang_code: "gem-pro".to_owned(),
        },
    )
    .expect("import")
    .imported;
    let mut id_map = IdMap::default();
    id_map
        .assign_ids(&mut imp, "gem-pro", "2026-10-30")
        .expect("assign");
    let assigned_id = imp[0].entry.id.clone();
    assert_eq!(imp[0].entry.lemma, "ginn(ij)az");

    let yaml = format!(
        r#"
id: {assigned_id}
changes:
  - op: entry.move
    new_page: "Reconstruction:Proto-Germanic/ginn(ij)az"
    new_lemma: "ginnaz"
    reason: "Use canonical Wiktionary lemma without optional parentheses"
    review: {{ status: reviewed, by: maintainer-1, date: 2026-12-19 }}
"#
    );
    let file = CuratedFile::from_yaml_str(&yaml, "ginn-ij-az-1.yaml").expect("yaml");
    let works = WorksFile::from_yaml_str("works: {}\n", "works.yaml").expect("works");
    let reviewers = ReviewersFile::from_yaml_str(
        "reviewers:\n  maintainer-1:\n    role: maintainer\n",
        "reviewers.yaml",
    )
    .expect("reviewers");

    // First run (updates id_map + entry.lemma)
    let (entries1, _) = apply_curated_on_import(
        std::slice::from_ref(&file),
        &mut imp,
        &mut id_map,
        &works,
        &reviewers,
        "2026-12-19",
        BuildMode::Release,
    )
    .expect("first release run");
    assert_eq!(entries1[0].id, assigned_id);
    assert_eq!(entries1[0].lemma, "ginnaz");
    assert_eq!(id_map.get(&assigned_id).unwrap().lemma, "ginnaz");

    // Second run (idempotent with updated id_map)
    let mut imp2 = import_jsonl(
        dump.as_bytes(),
        &ImportConfig {
            dump_date: "2026-10-01".to_owned(),
            lang_code: "gem-pro".to_owned(),
        },
    )
    .expect("reimport")
    .imported;
    let (entries2, _) = apply_curated_on_import(
        &[file],
        &mut imp2,
        &mut id_map,
        &works,
        &reviewers,
        "2026-12-19",
        BuildMode::Release,
    )
    .expect("second idempotent release run");
    assert_eq!(entries2[0].id, assigned_id);
    assert_eq!(entries2[0].lemma, "ginnaz");
}

fn build_pack(entries: &[wurda_lexicon_builder::EntryInput], id_map: &IdMap) -> Vec<u8> {
    PackWriter::write(&PackInput {
        meta: PackMetaInput {
            data_version: "2027.01.15-1".to_owned(),
            languages: vec!["gem-pro".to_owned()],
            sources: vec![PackSource {
                id: "enwiktionary-2026-10-01".to_owned(),
                name: "wiktionary".to_owned(),
                licence: "CC BY-SA 4.0".to_owned(),
                url: "https://en.wiktionary.org".to_owned(),
                attribution: "Wiktionary contributors".to_owned(),
            }],
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: "Wiktionary contributors".to_owned(),
            builder_version: "0.1.0".to_owned(),
            alphabet_rule_pack: None,
            morphology_table_pack: None,
            orthography_majors: Default::default(),
        },
        entries: entries.to_vec(),
        redirects: id_map.redirects(),
    })
    .expect("pack write")
}
