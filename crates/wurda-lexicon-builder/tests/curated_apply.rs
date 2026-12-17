//! Integration tests for curated YAML parsing, strict validation, and re-import survival.

use std::collections::BTreeSet;
use std::fs;
use std::sync::Arc;

use wurda_lexicon::{
    AffixKind, EtymologyRelation, Gender, NameKind, OverrideKind, Pack, PackSource, Pos, Position,
    Resolution, ReviewStatus,
};
use wurda_lexicon_builder::{
    BuildMode, CuratedError, CuratedFile, IdError, IdMap, IdState, ImportConfig, PackInput,
    PackMetaInput, PackWriter, ReviewersFile, WorksFile, apply_curated, import_jsonl,
    load_curated_dir,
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
  inge-2006:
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
    name: Test Linguist
    role: verifier
"#,
        "reviewers.yaml",
    )
    .expect("valid reviewers.yaml")
}

#[test]
fn rejects_yaml_tags_anchors_duplicates_and_unknown_fields() {
    let valid_base = r#"
id: gem-pro/gastiz-1
changes:
  - op: name.set
    kind: element
    positions: [second]
    gender: Masc
    source: { inscription: gallehus-horn }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#;
    assert!(CuratedFile::from_yaml_str(valid_base, "gastiz-1.yaml").is_ok());

    // Unknown top-level field
    assert!(matches!(
        CuratedFile::from_yaml_str(&format!("{valid_base}\nextra: true\n"), "bad.yaml"),
        Err(CuratedError::Yaml { .. })
    ));

    // Unknown field inside nested CuratedSource
    let bad_source_extra = r#"
id: gem-pro/gastiz-1
changes:
  - op: class.set
    class: noun.i.m
    source: { work: kroonen-2013, locator: "p. 170", extra: 1 }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#;
    assert!(matches!(
        CuratedFile::from_yaml_str(bad_source_extra, "bad-src.yaml"),
        Err(CuratedError::Yaml { .. })
    ));

    // Anchors and aliases are forbidden
    let with_anchor = r#"
id: gem-pro/gastiz-1
changes:
  - op: class.set
    class: &cls noun.i.m
    source: { inscription: gallehus-horn }
    review: &rev { status: reviewed, by: maintainer-1, date: 2027-01-10 }
  - op: gender.set
    gender: Masc
    source: { inscription: gallehus-horn }
    review: *rev
"#;
    assert!(matches!(
        CuratedFile::from_yaml_str(with_anchor, "anchor.yaml"),
        Err(CuratedError::Yaml { .. })
    ));

    // Custom YAML tags are forbidden
    let with_tag = r#"
id: gem-pro/gastiz-1
changes:
  - op: class.set
    class: !custom noun.i.m
    source: { inscription: gallehus-horn }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#;
    assert!(matches!(
        CuratedFile::from_yaml_str(with_tag, "tag.yaml"),
        Err(CuratedError::Yaml { .. })
    ));

    // Duplicate YAML keys are forbidden
    let dup_key = r#"
id: gem-pro/gastiz-1
id: gem-pro/gastiz-2
changes:
  - op: gender.set
    gender: Masc
    source: { inscription: gallehus-horn }
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#;
    assert!(matches!(
        CuratedFile::from_yaml_str(dup_key, "dup.yaml"),
        Err(CuratedError::Yaml { .. })
    ));
}

#[test]
fn rejects_unsourced_unreviewed_invalid_ops_unknown_ids_and_duplicate_targets() {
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

    // 1. Missing source on entry.add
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
    .expect("yaml parses");
    assert!(matches!(
        apply_curated(
            &[unsourced_add],
            &mut active,
            &mut id_map,
            &works,
            &reviewers,
            BuildMode::Release
        ),
        Err(CuratedError::MissingSource { .. })
    ));

    // 2. Unknown work key in works.yaml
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
    .expect("yaml parses");
    assert!(matches!(
        apply_curated(
            &[unknown_work],
            &mut active,
            &mut id_map,
            &works,
            &reviewers,
            BuildMode::Release
        ),
        Err(CuratedError::UnknownWork { .. })
    ));

    // 3. Missing reviewer or date or unknown reviewer on reviewed/verified
    for bad_rev in [
        "review: { status: reviewed, date: 2027-01-10 }",
        "review: { status: verified, by: expert-1 }",
        "review: { status: verified, by: nobody, date: 2027-01-10 }",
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
    }

    // 4. Unreviewed `imported` change succeeds in Preview (logged in report.unreviewed) and fails Release
    let unreviewed_file = CuratedFile::from_yaml_str(
        r#"
id: gem-pro/gastiz-1
changes:
  - op: gender.set
    gender: Neut
    source: { inscription: gallehus-horn }
    review: { status: imported }
"#,
        "gastiz-1.yaml",
    )
    .expect("yaml");
    assert!(matches!(
        apply_curated(
            std::slice::from_ref(&unreviewed_file),
            &mut active,
            &mut id_map,
            &works,
            &reviewers,
            BuildMode::Release
        ),
        Err(CuratedError::UnreviewedChangeInRelease { .. })
    ));

    let mut preview_entries = active.clone();
    let mut preview_map = id_map.clone();
    let preview_report = apply_curated(
        &[unreviewed_file],
        &mut preview_entries,
        &mut preview_map,
        &works,
        &reviewers,
        BuildMode::Preview,
    )
    .expect("preview accepts imported");
    assert_eq!(preview_report.unreviewed.len(), 1);
    assert_eq!(
        preview_entries[0].gender.as_ref().expect("g").value,
        Gender::Neut
    );

    // 5. Unknown entry ID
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
    assert!(matches!(
        apply_curated(
            &[unknown_id],
            &mut active,
            &mut id_map,
            &works,
            &reviewers,
            BuildMode::Release
        ),
        Err(CuratedError::UnknownEntryId(id)) if id == "gem-pro/missing-1"
    ));

    // 6. Invalid self-merge and transactional rollback (state remains untouched on error)
    let snapshot_entries = active.clone();
    let snapshot_tsv = id_map.to_tsv_string();
    let self_merge = CuratedFile::from_yaml_str(
        r#"
id: gem-pro/gastiz-1
changes:
  - op: entry.merge
    target: gem-pro/gastiz-1
    reason: bad merge
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#,
        "gastiz-1.yaml",
    )
    .expect("yaml");
    assert!(matches!(
        apply_curated(
            &[self_merge],
            &mut active,
            &mut id_map,
            &works,
            &reviewers,
            BuildMode::Release
        ),
        Err(CuratedError::Id(IdError::SelfRedirect(_)))
    ));
    assert_eq!(active, snapshot_entries);
    assert_eq!(id_map.to_tsv_string(), snapshot_tsv);

    // 7. Duplicate targets rejected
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
            BuildMode::Release
        ),
        Err(CuratedError::DuplicateTargetId(id)) if id == "gem-pro/gastiz-1"
    ));
}

#[test]
fn detects_stale_changes_without_corrupting_entries() {
    let works = sample_works();
    let reviewers = sample_reviewers();
    let jsonl = r#"{"word":"gastiz","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"m"}}],"senses":[{"glosses":["guest"]}],"forms":[]}"#;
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
  - op: gloss.replace
    sense: s1
    expect: vanished upstream gloss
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
    target: class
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
        BuildMode::Release,
    )
    .expect("stale changes are reported rather than crashing");
    assert_eq!(report.applied, 0);
    assert_eq!(report.stale.len(), 4);
    assert_eq!(entries[0].senses[0].glosses[0].text, "guest");
}

#[test]
fn load_dir_all_operations_and_survives_reimport_idempotently() {
    let works = sample_works();
    let reviewers = sample_reviewers();

    let dir = std::env::temp_dir().join(format!("wurda-curated-test-{}", std::process::id()));
    let lang_dir = dir.join("curated").join("gem-pro");
    fs::create_dir_all(&lang_dir).expect("mkdir");
    fs::write(lang_dir.join(".gitkeep"), "").expect("gitkeep");

    // 1. gastiz-1: name.set, gloss.add, gloss.replace, class.set, gender.set, stems.set,
    //    overrides.set, etymology.add, descendant.add, review.set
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
      - kind: replace
        slot: nom.sg
        form: gastiz
        source: { inscription: gallehus-horn }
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
    target: senses.s1.glosses.en
    review: { status: verified, by: expert-1, date: 2027-01-12 }
"#,
    )
    .expect("write gastiz-1");

    // 2. hildiz-1: entry.move to track upstream page rename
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
"#,
    )
    .expect("write hildiz-1");

    // 3. oldword-1: entry.merge into gastiz-1
    fs::write(
        lang_dir.join("oldword-1.yaml"),
        r#"
id: gem-pro/oldword-1
changes:
  - op: entry.merge
    target: gem-pro/gastiz-1
    reason: duplicate lemma merged into gastiz-1
    review: { status: reviewed, by: maintainer-1, date: 2027-01-10 }
"#,
    )
    .expect("write oldword-1");

    // 4. defunct-1: entry.retire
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

    // 5. custom-1: entry.add (new curated-only entry with affix=prefix on x)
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
            source: { work: inge-2006, locator: "p. 42" }
            review: { status: verified, by: expert-1, date: 2027-01-12 }
    sources:
      - { work: inge-2006, locator: "p. 42" }
    review: { status: verified, by: expert-1, date: 2027-01-12 }
"#,
    )
    .expect("write custom-1");

    let files = load_curated_dir(&lang_dir, "gem-pro").expect("load curated dir");
    assert_eq!(files.len(), 5);

    // Import v1 dump
    let dump_v1 = [
        r#"{"word":"gastiz","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"m"}}],"senses":[{"glosses":["guest"]}],"forms":[]}"#,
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
    let mut entries_v1: Vec<_> = imp_v1.into_iter().map(|e| e.entry).collect();

    let report_v1 = apply_curated(
        &files,
        &mut entries_v1,
        &mut id_map,
        &works,
        &reviewers,
        BuildMode::Release,
    )
    .expect("apply v1");
    assert!(report_v1.stale.is_empty());
    assert!(report_v1.unreviewed.is_empty());
    assert_eq!(report_v1.added_entries, vec!["gem-pro/custom-1"]);
    assert_eq!(report_v1.moved_entries, vec!["gem-pro/hildiz-1"]);
    assert_eq!(
        report_v1.retired_or_merged,
        vec!["gem-pro/defunct-1", "gem-pro/oldword-1"]
    );

    let pack_v1 = build_pack(&entries_v1, &id_map);

    // Simulate v2 re-import where:
    // - hildiz moved to Reconstruction:Proto-Germanic/hildiz_renamed
    // - oldword and defunct dropped upstream
    // - gastiz reverted to upstream "guest" in the raw dump
    let dump_v2 = [
        r#"{"word":"gastiz","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"m"}}],"senses":[{"glosses":["guest"]}],"forms":[]}"#,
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
    let assign_v2 = id_map
        .assign_ids(&mut imp_v2, "gem-pro", "2026-11-02")
        .expect("assign v2");
    // Entry.add `custom-1`, moved `hildiz-1`, merged `oldword-1`, retired `defunct-1` all align cleanly!
    assert!(assign_v2.unmatched.is_empty());
    assert!(assign_v2.newly_created.is_empty());

    let mut entries_v2: Vec<_> = imp_v2.into_iter().map(|e| e.entry).collect();
    let report_v2 = apply_curated(
        &files,
        &mut entries_v2,
        &mut id_map,
        &works,
        &reviewers,
        BuildMode::Release,
    )
    .expect("apply v2");
    assert!(report_v2.stale.is_empty());

    let pack_v2 = build_pack(&entries_v2, &id_map);
    assert_ne!(
        pack_v1, pack_v2,
        "v2 carries the new dump_date and moved Wiktionary URL"
    );

    // Re-importing dump_v2 and re-applying curated changes is byte-identical.
    let mut imp_v2_again = import_jsonl(
        dump_v2.as_bytes(),
        &ImportConfig {
            dump_date: "2026-11-01".to_owned(),
            lang_code: "gem-pro".to_owned(),
        },
    )
    .expect("import v2 again")
    .imported;
    id_map
        .assign_ids(&mut imp_v2_again, "gem-pro", "2026-11-02")
        .expect("assign v2 again");
    let mut entries_v2_again: Vec<_> = imp_v2_again.into_iter().map(|e| e.entry).collect();
    apply_curated(
        &files,
        &mut entries_v2_again,
        &mut id_map,
        &works,
        &reviewers,
        BuildMode::Release,
    )
    .expect("apply v2 again");
    let pack_v2_again = build_pack(&entries_v2_again, &id_map);
    assert_eq!(
        pack_v2, pack_v2_again,
        "curated layer must be byte-identical across re-import"
    );

    // Empty catalog seed files (`works: {}`, `reviewers: {}`) parse cleanly.
    assert!(
        WorksFile::from_yaml_str("works: {}\n", "works.yaml")
            .expect("empty works")
            .works
            .is_empty()
    );
    assert!(
        ReviewersFile::from_yaml_str("reviewers: {}\n", "reviewers.yaml")
            .expect("empty reviewers")
            .reviewers
            .is_empty()
    );

    // Verify all applied fields & redirects in opened pack!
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
    assert_eq!(gastiz.class.as_ref().expect("class").value, "noun.i.m");
    assert_eq!(gastiz.gender.as_ref().expect("gender").value, Gender::Masc);
    assert_eq!(gastiz.stems.as_ref().expect("stems").value, vec!["gast"]);
    assert_eq!(gastiz.overrides[0].kind, OverrideKind::Form);
    assert_eq!(gastiz.overrides[0].slot, "nom.sg");
    assert_eq!(gastiz.senses[0].glosses[0].text, "guest, stranger");
    assert_eq!(
        gastiz.senses[0].glosses[0].review.status,
        ReviewStatus::Verified
    );
    assert_eq!(gastiz.senses[0].glosses[1].text, "visitor");
    assert_eq!(
        gastiz.etymology.links[0].relation,
        EtymologyRelation::Inherited
    );
    assert_eq!(gastiz.etymology.descendants[0].term, "gestr");
    let name = gastiz.name.as_ref().expect("name");
    assert_eq!(name.kind, NameKind::Element);
    assert_eq!(name.positions, vec![Position::Second]);

    assert_eq!(
        id_map.get("gem-pro/oldword-1").expect("oldword").state,
        IdState::Redirect("gem-pro/gastiz-1".to_owned())
    );
    assert_eq!(
        id_map.get("gem-pro/defunct-1").expect("defunct").state,
        IdState::Retired
    );

    let _ = fs::remove_dir_all(&dir);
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
