use std::collections::BTreeMap;
use std::sync::Arc;

use wurda_lexicon::{
    Pack, PackSource, Pos, RedirectTarget, Resolution, ReviewStatus, RunicSpellingEntry,
    RunicSpellingRecord, RunicSpellingsSection, SearchMode, SearchQuery, SourceId,
    decode_runic_spellings_section, encode_runic_spellings_section,
};
use wurda_lexicon_builder::{
    EntryInput, EtymologyInput, PackInput, PackMetaInput, PackWriter, ReviewInput, SenseInput,
    SourceInput, extract_runic_spelling_targets, fold_runic_spelling_entries,
    is_rune_or_sign_lemma,
};

fn wik_src(page: &str) -> SourceInput {
    SourceInput::Wiktionary {
        page: page.to_owned(),
        url: format!("https://en.wiktionary.org/wiki/{page}"),
        dump_date: "2026-10-01".to_owned(),
    }
}

fn entry(id: &str, lemma: &str, pos: Pos, glosses: &[&str]) -> EntryInput {
    let src = wik_src(lemma);
    let rev = ReviewInput {
        status: ReviewStatus::Imported,
        by: None,
        date: None,
    };
    EntryInput {
        id: id.to_owned(),
        lang: "non".to_owned(),
        lemma: lemma.to_owned(),
        pos,
        affix: None,
        gender: None,
        class: None,
        stems: None,
        overrides: Vec::new(),
        senses: glosses
            .iter()
            .enumerate()
            .map(|(i, g)| SenseInput {
                id: format!("s{}", i + 1),
                glosses: vec![wurda_lexicon_builder::GlossInput {
                    lang: "en".to_owned(),
                    text: (*g).to_owned(),
                    source: src.clone(),
                    review: rev.clone(),
                }],
                tags: Vec::new(),
            })
            .collect(),
        name: None,
        wiktionary_forms: Vec::new(),
        rune_keys: Vec::new(),
        sources: vec![src],
        review: rev,
        forms: Vec::new(),
        etymology: EtymologyInput::default(),
    }
}

fn meta() -> PackMetaInput {
    PackMetaInput {
        data_version: "2026.12.25-1".to_owned(),
        languages: vec!["non".to_owned()],
        sources: vec![PackSource {
            id: "wikt".to_owned(),
            name: "English Wiktionary".to_owned(),
            licence: "CC BY-SA 4.0".to_owned(),
            url: "https://en.wiktionary.org/".to_owned(),
            attribution: "Wiktionary".to_owned(),
        }],
        licence: "CC BY-SA 4.0".to_owned(),
        attribution: "Wiktionary".to_owned(),
        builder_version: "0.3.0".to_owned(),
        alphabet_rule_pack: None,
        morphology_table_pack: None,
        orthography_majors: BTreeMap::new(),
    }
}

#[test]
fn extracts_targets_from_all_real_gloss_shapes() {
    assert_eq!(
        extract_runic_spelling_targets("Runic spelling of steinn"),
        vec!["steinn"]
    );
    assert_eq!(
        extract_runic_spelling_targets("Runic spelling of Óláfr."),
        vec!["Óláfr"]
    );
    assert_eq!(
        extract_runic_spelling_targets("Runic spelling of þýft (“theft, thieving”)"),
        vec!["þýft"]
    );
    assert_eq!(
        extract_runic_spelling_targets("Runic spelling of guð: God; god, deity"),
        vec!["guð"]
    );
    assert_eq!(
        extract_runic_spelling_targets("Runic spelling of øy (East Norse), ey (West Norse)"),
        vec!["øy", "ey"]
    );
    assert_eq!(
        extract_runic_spelling_targets("Runic spelling of reisa /ræisa (“to raise, erect”)"),
        vec!["reisa", "ræisa"]
    );
    assert_eq!(
        extract_runic_spelling_targets("Runic spelling of *iarmunʀ"),
        vec!["iarmunʀ"]
    );
    assert_eq!(
        extract_runic_spelling_targets("Runic spelling of -r"),
        vec!["-r"]
    );
    assert!(extract_runic_spelling_targets("abbreviation of fé").is_empty());
    assert!(extract_runic_spelling_targets("a male given name").is_empty());

    assert!(is_rune_or_sign_lemma("ᛋᛏᛅᛁᚾ"));
    assert!(is_rune_or_sign_lemma("-ᚱ"));
    assert!(is_rune_or_sign_lemma("ꝥ"));
    assert!(is_rune_or_sign_lemma("ꝧ"));
    assert!(!is_rune_or_sign_lemma("steinn"));
}

#[test]
fn encodes_decodes_and_validates_runic_spellings_section() {
    let section = RunicSpellingsSection {
        records: vec![RunicSpellingRecord {
            entry_idx: 1,
            spellings: vec![RunicSpellingEntry {
                runes: "ᛋᛏᛅᛁᚾ".to_owned(),
                source: SourceId(0),
            }],
        }],
    };
    let bytes = encode_runic_spellings_section(&section).expect("encode");
    let decoded = decode_runic_spellings_section(&bytes, 2, 1).expect("decode");
    assert_eq!(decoded, section);
    assert!(decode_runic_spellings_section(&bytes, 1, 1).is_err());
    assert!(decode_runic_spellings_section(&bytes, 2, 0).is_err());
}

#[test]
fn folds_named_runic_spellings_and_preserves_search_and_redirects() {
    let mut entries = vec![
        entry("non/steinn-1", "steinn", Pos::Noun, &["a stone"]),
        entry("non/ey-1", "ey", Pos::Adv, &["always, ever"]),
        entry("non/ey-2", "ey", Pos::Noun, &["island"]),
        entry("non/ey-3", "ey", Pos::Noun, &["luck, fortune"]),
        entry(
            "non/entry-27",
            "ᛋᛏᛅᛁᚾ",
            Pos::Noun,
            &["Runic spelling of steinn", "Runic spelling of stein"],
        ),
        entry(
            "non/entry-8",
            "ᚢ",
            Pos::Noun,
            &["Runic spelling of øy (East Norse), ey (West Norse)"],
        ),
        entry(
            "non/entry-9",
            "ᚢᛁᚦᛒᛁᛅᚱᚾ",
            Pos::Propn,
            &["a male given name"],
        ),
        entry(
            "non/entry-31",
            "ꝥ",
            Pos::Pron,
            &["abbreviation of þat, þæt, þess."],
        ),
        entry("non/entry-6", "ᚠ", Pos::Noun, &["abbreviation of fé"]),
        entry(
            "non/entry-99",
            "ᛅᛒᚴ",
            Pos::Noun,
            &["Runic spelling of nonexistentword"],
        ),
    ];
    let mut redirects = Vec::new();

    let (attachments, report) = fold_runic_spelling_entries(&mut entries, &mut redirects);
    assert_eq!(report.total_inspected, 6);
    assert_eq!(report.folded_count, 2);
    assert_eq!(report.kept_count, 4);

    // Folded entries removed; unlinked runic and scribal signs kept.
    assert!(
        entries
            .iter()
            .all(|e| e.id != "non/entry-27" && e.id != "non/entry-8")
    );
    assert!(entries.iter().any(|e| e.id == "non/entry-9"));
    assert!(entries.iter().any(|e| e.id == "non/entry-31"));
    assert!(entries.iter().any(|e| e.id == "non/entry-6"));
    assert!(entries.iter().any(|e| e.id == "non/entry-99"));

    // ᚢ (Noun) links to both noun ey entries, NOT adverb ey-1.
    let ey_targets: Vec<&str> = attachments
        .iter()
        .filter(|a| a.runes == "ᚢ")
        .map(|a| a.entry_id.as_str())
        .collect();
    assert_eq!(ey_targets, vec!["non/ey-2", "non/ey-3"]);

    // Redirects created for folded IDs.
    assert!(redirects.iter().any(|r| {
        r.old_id == "non/entry-27"
            && r.target == RedirectTarget::Redirect("non/steinn-1".to_owned())
    }));

    let bytes = PackWriter::write_extended_with_runic(
        &PackInput {
            meta: meta(),
            entries,
            redirects,
        },
        None,
        None,
        None,
        &attachments,
    )
    .expect("write pack");
    let pack = Pack::open(Arc::from(bytes)).expect("open pack");
    pack.verify().expect("verify pack");
    assert_eq!(pack.header().minor, 4);

    // Old ID still resolves via redirect.
    match pack.resolve("non/entry-27") {
        Resolution::Redirected { to, .. } => assert_eq!(to, "non/steinn-1"),
        other => panic!("expected redirect, got {other:?}"),
    }

    // steinn carries ᛋᛏᛅᛁᚾ with its Wiktionary source.
    let sps = pack.runic_spellings_for_id("non/steinn-1");
    assert_eq!(sps.len(), 1);
    assert_eq!(sps[0].runes, "ᛋᛏᛅᛁᚾ");
    assert!(pack.resolve_source_id(sps[0].source).is_ok());

    // Searching for the runes finds steinn.
    let hits = pack
        .search(&SearchQuery {
            text: "ᛋᛏᛅᛁᚾ",
            language: Some("non"),
            mode: SearchMode::Auto,
            limit: 10,
            typos: false,
        })
        .expect("search runes");
    assert!(hits.hits.iter().any(|h| h.entry.id == "non/steinn-1"));

    // Pack without runic spellings stays format minor <= 2.
    let plain = PackWriter::write(&PackInput {
        meta: meta(),
        entries: vec![entry("non/steinn-1", "steinn", Pos::Noun, &["a stone"])],
        redirects: Vec::new(),
    })
    .expect("write plain");
    let plain_pack = Pack::open(Arc::from(plain)).expect("open plain");
    assert!(plain_pack.header().minor <= 2);
}
