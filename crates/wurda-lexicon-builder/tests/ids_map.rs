//! Integration tests for deterministic stable IDs and the persistent `ids/<lang>.tsv` map.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use wurda_lexicon::{Pack, PackSource, Pos, RedirectTarget, Resolution};
use wurda_lexicon_builder::{
    BuildConfig, EntryInput, GlossInput, ID_MAP_HEADER, IdError, IdMap, IdMapEntry, IdState,
    ImportConfig, ImportKey, ImportedEntry, PackInput, PackMetaInput, PackWriter, ReviewInput,
    SenseInput, SourceInput, import_jsonl, lemma_slug, open_extract_reader, parse_entry_id,
};

fn dummy_imported(page: &str, lemma: &str, pos: &str, etym: &str) -> ImportedEntry {
    ImportedEntry {
        key: ImportKey {
            page: page.to_owned(),
            pos: pos.to_owned(),
            etymology_number: etym.to_owned(),
        },
        attribution_id: format!("enwiktionary:2026-10-01:{page}"),
        entry: EntryInput {
            id: String::new(),
            lang: "gem-pro".to_owned(),
            lemma: lemma.to_owned(),
            pos: Pos::Noun,
            affix: None,
            gender: None,
            class: None,
            stems: None,
            overrides: Vec::new(),
            senses: Vec::new(),
            name: None,
            wiktionary_forms: Vec::new(),
            rune_keys: Vec::new(),
            sources: vec![SourceInput::Wiktionary {
                page: page.to_owned(),
                url: format!("https://en.wiktionary.org/wiki/{page}"),
                dump_date: "2026-10-01".to_owned(),
            }],
            review: ReviewInput {
                status: wurda_lexicon::ReviewStatus::Imported,
                by: None,
                date: None,
            },
            forms: Vec::new(),
            etymology: Default::default(),
        },
    }
}

#[test]
fn slug_and_id_format_rules() {
    assert_eq!(lemma_slug("swerdą"), "swerda");
    assert_eq!(lemma_slug("þurisaz"), "thurisaz");
    assert_eq!(lemma_slug("Þurisaz"), "thurisaz");
    assert_eq!(lemma_slug("ƕaz"), "hwaz");
    assert_eq!(lemma_slug("Ƕaz"), "hwaz");
    assert_eq!(lemma_slug("æz"), "aez");
    assert_eq!(lemma_slug("Æz"), "aez");
    assert_eq!(lemma_slug("*hildiz"), "hildiz");
    assert_eq!(lemma_slug("ga-"), "ga");
    assert_eq!(lemma_slug("foo -- bar!"), "foo-bar");
    assert_eq!(lemma_slug("---"), "entry");

    let parsed = parse_entry_id("gem-pro/foo-bar-12").expect("valid ID");
    assert_eq!(parsed.lang, "gem-pro");
    assert_eq!(parsed.slug, "foo-bar");
    assert_eq!(parsed.number, 12);

    for bad in [
        "gem-pro-foo-1",
        "gem-pro/a/b-1",
        "gem-pro/Foo-1",
        "gem-pro/foo-0",
        "gem-pro/foo-01",
        "gem-pro/foo-",
        "gem-pro/-1",
    ] {
        assert!(
            matches!(parse_entry_id(bad), Err(IdError::InvalidId { .. })),
            "expected InvalidId for {bad}"
        );
    }
}

#[test]
fn initial_assignment_collision_disambiguation_and_determinism() {
    let base = vec![
        dummy_imported(
            "Reconstruction:Proto-Germanic/hildiz",
            "hildiz",
            "noun",
            "10",
        ),
        dummy_imported(
            "Reconstruction:Proto-Germanic/hildiz",
            "hildiz",
            "noun",
            "2",
        ),
        dummy_imported("Reconstruction:Proto-Germanic/hildiz", "hildiz", "noun", ""),
        dummy_imported("Reconstruction:Proto-Germanic/swerdą", "swerdą", "noun", ""),
    ];

    let mut forward = base.clone();
    let mut map_forward = IdMap::new();
    let report_forward = map_forward
        .assign_ids(&mut forward, "gem-pro", "2026-10-30")
        .expect("assign forward");
    assert_eq!(report_forward.assigned, 4);
    assert_eq!(report_forward.matched, 0);
    assert_eq!(report_forward.newly_created.len(), 4);
    assert!(report_forward.unmatched.is_empty());

    // Ordering for same page/pos: absent < 2 < 10.
    assert_eq!(forward[2].entry.id, "gem-pro/hildiz-1");
    assert_eq!(forward[1].entry.id, "gem-pro/hildiz-2");
    assert_eq!(forward[0].entry.id, "gem-pro/hildiz-3");
    assert_eq!(forward[3].entry.id, "gem-pro/swerda-1");

    // Reversed input slice must yield byte-identical ID map and identical IDs per key.
    let mut reversed = base;
    reversed.reverse();
    let mut map_reversed = IdMap::new();
    map_reversed
        .assign_ids(&mut reversed, "gem-pro", "2026-10-30")
        .expect("assign reversed");
    assert_eq!(map_forward.to_tsv_string(), map_reversed.to_tsv_string());
    assert_eq!(reversed[0].entry.id, "gem-pro/swerda-1");
    assert_eq!(reversed[1].entry.id, "gem-pro/hildiz-1");
    assert_eq!(reversed[2].entry.id, "gem-pro/hildiz-2");
    assert_eq!(reversed[3].entry.id, "gem-pro/hildiz-3");
}

#[test]
fn reimport_preserves_ids_when_reordered_and_reports_unmatched() {
    let mut initial = vec![
        dummy_imported("Reconstruction:Proto-Germanic/hildiz", "hildiz", "noun", ""),
        dummy_imported("Reconstruction:Proto-Germanic/swerdą", "swerdą", "noun", ""),
    ];
    let mut map = IdMap::new();
    map.assign_ids(&mut initial, "gem-pro", "2026-10-30")
        .expect("initial assign");

    // Second dump reverses order, removes swerdą, and adds another *hildiz entry.
    let mut newer = vec![
        dummy_imported(
            "Reconstruction:Proto-Germanic/hildiz",
            "hildiz",
            "noun",
            "2",
        ),
        dummy_imported("Reconstruction:Proto-Germanic/hildiz", "hildiz", "noun", ""),
    ];
    let report = map
        .assign_ids(&mut newer, "gem-pro", "2026-11-15")
        .expect("reimport");
    assert_eq!(report.matched, 1);
    assert_eq!(report.assigned, 2);
    assert_eq!(report.newly_created, vec!["gem-pro/hildiz-2"]);
    assert_eq!(newer[1].entry.id, "gem-pro/hildiz-1");
    assert_eq!(newer[0].entry.id, "gem-pro/hildiz-2");
    assert_eq!(report.unmatched.len(), 1);
    assert_eq!(report.unmatched[0].id, "gem-pro/swerda-1");
    // Unmatched entry remains active in the map and is never silently dropped or reassigned.
    assert_eq!(
        map.get("gem-pro/swerda-1").expect("still present").state,
        IdState::Active
    );
}

#[test]
fn rename_move_and_merge_redirect_preserve_permanent_ids() {
    let mut initial = vec![
        dummy_imported("Reconstruction:Proto-Germanic/hildiz", "hildiz", "noun", ""),
        dummy_imported("Reconstruction:Proto-Germanic/hildō", "hildō", "noun", ""),
    ];
    let mut map = IdMap::new();
    map.assign_ids(&mut initial, "gem-pro", "2026-10-30")
        .expect("initial");

    // 1. Page rename keeps permanent ID `gem-pro/hildiz-1` via `move_entry`.
    map.move_entry(
        "gem-pro/hildiz-1",
        "Reconstruction:Proto-Germanic/hildiz_renamed",
        None,
        None,
        "2026-11-01",
    )
    .expect("move_entry");

    let mut moved_dump = vec![
        dummy_imported(
            "Reconstruction:Proto-Germanic/hildiz_renamed",
            "hildiz",
            "noun",
            "",
        ),
        dummy_imported("Reconstruction:Proto-Germanic/hildō", "hildō", "noun", ""),
    ];
    let report = map
        .assign_ids(&mut moved_dump, "gem-pro", "2026-11-02")
        .expect("reimport after move");
    assert_eq!(report.matched, 2);
    assert!(report.newly_created.is_empty());
    assert!(report.unmatched.is_empty());
    assert_eq!(moved_dump[0].entry.id, "gem-pro/hildiz-1");

    // 2. Page merge redirects old ID to permanent survivor ID.
    map.merge_or_redirect("gem-pro/hildo-1", "gem-pro/hildiz-1", "2026-11-03")
        .expect("merge_or_redirect");
    assert_eq!(
        map.resolve_id("gem-pro/hildo-1").expect("resolve"),
        Some("gem-pro/hildiz-1")
    );
    let redirects = map.redirects();
    assert_eq!(redirects.len(), 1);
    assert_eq!(redirects[0].old_id, "gem-pro/hildo-1");
    assert_eq!(
        redirects[0].target,
        RedirectTarget::Redirect("gem-pro/hildiz-1".to_owned())
    );
}

#[test]
fn retired_ids_are_never_reused() {
    let mut initial = vec![dummy_imported(
        "Reconstruction:Proto-Germanic/hildiz",
        "hildiz",
        "noun",
        "",
    )];
    let mut map = IdMap::new();
    map.assign_ids(&mut initial, "gem-pro", "2026-10-30")
        .expect("initial");
    map.retire("gem-pro/hildiz-1", "2026-11-01")
        .expect("retire");

    assert_eq!(map.resolve_id("gem-pro/hildiz-1").expect("retired"), None);
    assert!(matches!(
        map.merge_or_redirect("gem-pro/hildiz-1", "gem-pro/hildiz-1", "2026-11-02"),
        Err(IdError::SelfRedirect(_))
    ));

    // Adding a brand new entry with slug `hildiz` must allocate `-2`, never reusing `-1`.
    let mut next_dump = vec![dummy_imported(
        "Reconstruction:Proto-Germanic/hildīz",
        "hildīz",
        "noun",
        "",
    )];
    let report = map
        .assign_ids(&mut next_dump, "gem-pro", "2026-11-05")
        .expect("assign after retire");
    assert_eq!(next_dump[0].entry.id, "gem-pro/hildiz-2");
    assert_eq!(report.newly_created, vec!["gem-pro/hildiz-2"]);

    let redirects = map.redirects();
    assert_eq!(redirects.len(), 1);
    assert_eq!(redirects[0].old_id, "gem-pro/hildiz-1");
    assert_eq!(redirects[0].target, RedirectTarget::Retired);
}

#[test]
fn rejects_malformed_tsv_duplicates_unknown_fields_and_cycles() {
    assert!(matches!(
        IdMap::from_tsv_str(""),
        Err(IdError::InvalidTsv { line: 1, .. })
    ));
    assert!(matches!(
        IdMap::from_tsv_str("wrong\theader\n"),
        Err(IdError::InvalidTsv { line: 1, .. })
    ));
    assert!(matches!(
        IdMap::from_tsv_str(&format!(
            "{ID_MAP_HEADER}\ngem-pro/a-1\ta\tnoun\tP\t\tactive\t2026-10-30\textra\n"
        )),
        Err(IdError::InvalidTsv { line: 2, .. })
    ));
    assert!(matches!(
        IdMap::from_tsv_str(&format!(
            "{ID_MAP_HEADER}\ngem-pro/a-1\ta\tnoun\tP\t\tdeleted\t2026-10-30\n"
        )),
        Err(IdError::InvalidTsv { line: 2, .. })
    ));

    // Reject duplicate IDs (including reusing a retired ID in the same map).
    let dup_tsv = format!(
        "{ID_MAP_HEADER}\n\
         gem-pro/a-1\ta\tnoun\tP1\t\tretired\t2026-10-30\n\
         gem-pro/a-1\ta\tnoun\tP2\t\tactive\t2026-11-01\n"
    );
    assert!(matches!(
        IdMap::from_tsv_str(&dup_tsv),
        Err(IdError::DuplicateId(id)) if id == "gem-pro/a-1"
    ));

    // Reject dangling redirect targets, self-redirects, redirect cycles, and redirects to retired.
    let dangling = format!(
        "{ID_MAP_HEADER}\n\
         gem-pro/a-1\ta\tnoun\tP1\t\tredirect:gem-pro/missing-1\t2026-10-30\n"
    );
    assert!(matches!(
        IdMap::from_tsv_str(&dangling),
        Err(IdError::UnknownRedirectTarget { .. })
    ));

    let self_redir = format!(
        "{ID_MAP_HEADER}\n\
         gem-pro/a-1\ta\tnoun\tP1\t\tredirect:gem-pro/a-1\t2026-10-30\n"
    );
    assert!(matches!(
        IdMap::from_tsv_str(&self_redir),
        Err(IdError::SelfRedirect(_))
    ));

    let cycle = format!(
        "{ID_MAP_HEADER}\n\
         gem-pro/a-1\ta\tnoun\tP1\t\tredirect:gem-pro/b-1\t2026-10-30\n\
         gem-pro/b-1\tb\tnoun\tP2\t\tredirect:gem-pro/a-1\t2026-10-30\n"
    );
    assert!(matches!(
        IdMap::from_tsv_str(&cycle),
        Err(IdError::RedirectCycle(_))
    ));

    let to_retired = format!(
        "{ID_MAP_HEADER}\n\
         gem-pro/a-1\ta\tnoun\tP1\t\tredirect:gem-pro/b-1\t2026-10-30\n\
         gem-pro/b-1\tb\tnoun\tP2\t\tretired\t2026-10-30\n"
    );
    assert!(matches!(
        IdMap::from_tsv_str(&to_retired),
        Err(IdError::RedirectToRetired { .. })
    ));

    // Serde structs enforce `deny_unknown_fields`.
    let bad_json = r#"{"id":"gem-pro/a-1","lemma":"a","pos":"noun","page":"P","etymology_number":"","state":"Active","date":"2026-10-30","extra":1}"#;
    assert!(serde_json::from_str::<IdMapEntry>(bad_json).is_err());

    // Round-trip TSV via atomic write_path / from_path.
    let valid_tsv = format!(
        "{ID_MAP_HEADER}\n\
         gem-pro/a-1\ta\tnoun\tP1\t\tredirect:gem-pro/b-1\t2026-10-30\n\
         gem-pro/b-1\tb\tnoun\tP2\t\tactive\t2026-10-30\n\
         gem-pro/c-1\tc\tverb\tP3\t1\tretired\t2026-11-01\n"
    );
    let parsed = IdMap::from_tsv_str(&valid_tsv).expect("valid TSV");
    assert_eq!(parsed.to_tsv_string(), valid_tsv);

    let dir = std::env::temp_dir().join(format!("wurda-ids-test-{}", std::process::id()));
    let path = dir.join("gem-pro.tsv");
    parsed.write_path(&path).expect("write_path");
    let reloaded = IdMap::from_path(&path).expect("from_path");
    assert_eq!(reloaded, parsed);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn optional_real_extract_id_map_and_stability() {
    let Some(extract_os) = std::env::var_os("WURDA_GEM_PRO_EXTRACT") else {
        return;
    };
    let extract_path = PathBuf::from(extract_os);

    if let Some(cfg_os) = std::env::var_os("WURDA_BUILD_CONFIG") {
        let cfg = BuildConfig::from_path(&PathBuf::from(cfg_os)).expect("valid build.toml");
        cfg.verify_pinned_extract(&extract_path)
            .expect("pinned extract SHA check");
    }

    let reader = open_extract_reader(&extract_path).expect("open extract");
    let import_report = import_jsonl(
        reader,
        &ImportConfig {
            dump_date: "2026-10-01".to_owned(),
            lang_code: "gem-pro".to_owned(),
        },
    )
    .expect("import_jsonl");

    assert_eq!(import_report.total_records, 5764);
    assert_eq!(import_report.imported.len(), 5763);

    let mut entries = import_report.imported;
    let mut map = IdMap::new();
    let assign_report = map
        .assign_ids(&mut entries, "gem-pro", "2026-10-30")
        .expect("assign_ids");
    assert_eq!(assign_report.assigned, 5763);
    assert_eq!(assign_report.newly_created.len(), 5763);
    assert!(assign_report.unmatched.is_empty());
    assert!(assign_report.ambiguous_keys.is_empty());

    let unique_ids: BTreeSet<&str> = entries.iter().map(|e| e.entry.id.as_str()).collect();
    assert_eq!(unique_ids.len(), 5763);

    // Re-importing in reverse order must change zero IDs.
    let mut reversed = entries.clone();
    reversed.reverse();
    for item in &mut reversed {
        item.entry.id.clear();
    }
    let reimport = map
        .assign_ids(&mut reversed, "gem-pro", "2026-10-30")
        .expect("reimport real extract");
    assert_eq!(reimport.matched, 5763);
    assert!(reimport.newly_created.is_empty());
    assert!(reimport.unmatched.is_empty());

    let parsed = IdMap::from_tsv_str(&map.to_tsv_string()).expect("reparse TSV");
    assert_eq!(parsed, map);

    if let Some(out_os) = std::env::var_os("WURDA_WRITE_IDS_TSV") {
        let out_path = PathBuf::from(out_os);
        map.write_path(&out_path).expect("write ids TSV");
    }
}

#[test]
fn id_map_redirects_round_trip_through_pack() {
    let mut initial = vec![
        dummy_imported("Reconstruction:Proto-Germanic/hildiz", "hildiz", "noun", ""),
        dummy_imported("Reconstruction:Proto-Germanic/hildō", "hildō", "noun", ""),
        dummy_imported("Reconstruction:Proto-Germanic/old", "old", "noun", ""),
    ];
    for item in &mut initial {
        let src = item.entry.sources[0].clone();
        let rev = item.entry.review.clone();
        item.entry.senses.push(SenseInput {
            id: "s1".to_owned(),
            glosses: vec![GlossInput {
                lang: "en".to_owned(),
                text: "battle".to_owned(),
                source: src,
                review: rev,
            }],
            tags: Vec::new(),
        });
    }

    let mut map = IdMap::new();
    map.assign_ids(&mut initial, "gem-pro", "2026-10-30")
        .expect("assign");
    map.merge_or_redirect("gem-pro/hildo-1", "gem-pro/hildiz-1", "2026-11-01")
        .expect("redirect");
    map.retire("gem-pro/old-1", "2026-11-02").expect("retire");

    let active_entries: Vec<EntryInput> = initial
        .into_iter()
        .filter(|e| {
            map.get(&e.entry.id)
                .is_some_and(|row| row.state == IdState::Active)
        })
        .map(|e| e.entry)
        .collect();

    let pack_bytes = PackWriter::write(&PackInput {
        meta: PackMetaInput {
            data_version: "2026.11.02-1".to_owned(),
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
        entries: active_entries,
        redirects: map.redirects(),
    })
    .expect("pack write");

    let pack = Pack::open(Arc::from(pack_bytes)).expect("pack open");
    assert_eq!(
        pack.resolve("gem-pro/hildo-1"),
        Resolution::Redirected {
            to: "gem-pro/hildiz-1".to_owned()
        }
    );
    assert_eq!(pack.resolve("gem-pro/old-1"), Resolution::Retired);
    assert_eq!(
        pack.entry("gem-pro/hildo-1").expect("follow redirect").id(),
        "gem-pro/hildiz-1"
    );
}
