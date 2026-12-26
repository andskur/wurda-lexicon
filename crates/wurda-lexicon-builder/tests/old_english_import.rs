//! Tests for the Old English (`ang`) Wiktionary import.
//!
//! `fixtures/ang.jsonl` holds shortened records of the English Wiktionary (CC BY-SA 4.0) from the
//! kaikki.org extract of 2026-10-30.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;
use std::sync::Arc;

use wurda_lexicon::{COMPOUND_LAST_PART_MARKER, FormOrigin, Pack, Pos, ReviewStatus};
use wurda_lexicon_builder::extract::HeadwordSource;
use wurda_lexicon_builder::import::{ImportReport, ImportedEntry};
use wurda_lexicon_builder::pack_writer::{
    EntryInput, EtymologyInput, FormInput, GlossInput, PackInput, PackMetaInput, ReviewInput,
    SenseInput, SourceInput,
};
use wurda_lexicon_builder::{
    CLARK_HALL_WORK_ID, ImportConfig, ImportOptions, PackWriter, TableReader,
    import_jsonl_with_options,
};

fn old_english() -> ImportReport {
    let cfg = ImportConfig {
        dump_date: "2026-10-01".to_owned(),
        lang_code: "ang".to_owned(),
    };
    let opts = ImportOptions {
        skip_form_of: true,
        head_templates: vec!["ang-noun".to_owned()],
        table_reader: TableReader::OldEnglish,
        head_gender: true,
        headword: HeadwordSource::Canonical,
        search_spellings: true,
        ..ImportOptions::default()
    };
    let fixture = include_str!("fixtures/ang.jsonl");
    import_jsonl_with_options(Cursor::new(fixture), &cfg, &opts).expect("import ang")
}

fn entry<'a>(report: &'a ImportReport, lemma: &str) -> &'a ImportedEntry {
    report
        .imported
        .iter()
        .find(|e| e.entry.lemma == lemma)
        .unwrap_or_else(|| panic!("no entry {lemma}"))
}

fn class(report: &ImportReport, lemma: &str) -> Option<String> {
    entry(report, lemma)
        .entry
        .class
        .as_ref()
        .map(|c| c.value.clone())
}

fn forms(item: &ImportedEntry, slot: &str) -> BTreeSet<String> {
    item.entry
        .wiktionary_forms
        .iter()
        .filter(|f| f.slot == slot)
        .map(|f| f.form.clone())
        .collect()
}

fn set(words: &[&str]) -> BTreeSet<String> {
    words.iter().map(|w| (*w).to_owned()).collect()
}

#[test]
fn headwords_have_length_marks_and_dots() {
    let report = old_english();
    assert_eq!(entry(&report, "dæġ").key.page, "dæg");
    assert_eq!(entry(&report, "hāliġ").key.page, "halig");
    entry(&report, "lǣran");
}

#[test]
fn classes_come_from_the_templates() {
    let report = old_english();
    for (lemma, expected) in [
        ("dæġ", "noun.a.m"),
        ("dōgor", "noun.a.m"),
        ("gōd", "adj.a"),
        ("hāliġ", "adj.ig"),
        ("helpan", "verb.st.3"),
        ("lǣran", "verb.wk.1"),
        ("lufian", "verb.wk.2"),
        ("bēon", "verb.irreg"),
    ] {
        assert_eq!(class(&report, lemma).as_deref(), Some(expected), "{lemma}");
    }
}

#[test]
fn strong_verb_has_four_stems_and_a_full_table() {
    let report = old_english();
    let helpan = entry(&report, "helpan");
    let stems = helpan.entry.stems.as_ref().expect("stems");
    assert_eq!(stems.value, ["help", "healp", "hulp", "holp"]);
    assert_eq!(forms(helpan, "infinitive"), set(&["helpan"]));
    assert_eq!(
        forms(helpan, "active.third-person.indicative.present.singular"),
        set(&["hilpþ"])
    );
    assert_eq!(
        forms(helpan, "active.subjunctive.past.plural"),
        set(&["hulpen"])
    );
    assert_eq!(forms(helpan, "dative.infinitive"), set(&["helpenne"]));
    assert!(forms(helpan, "participle.past").contains("holpen"));
}

#[test]
fn a_pronoun_keeps_only_its_own_row() {
    let report = old_english();
    let ic = entry(&report, "iċ");
    let all: BTreeSet<&str> = ic
        .entry
        .wiktionary_forms
        .iter()
        .map(|f| f.form.as_str())
        .collect();
    assert!(all.contains("mē"));
    assert!(!all.contains("hē"), "{all:?}");
}

#[test]
fn spelling_pages_without_a_table_find_their_word() {
    let report = old_english();
    let at = report
        .imported
        .iter()
        .position(|e| e.entry.lemma == "lufian")
        .expect("lufian");
    assert!(
        report.search_spellings[&at]
            .iter()
            .any(|s| wurda_lexicon::fold_term(s) == "lufgean")
    );
    assert!(report.imported.iter().all(|e| e.key.page != "lufgean"));
    // With a table of its own a spelling stays an entry, because its forms differ too.
    assert!(report.imported.iter().any(|e| e.key.page == "deg"));
}

#[test]
fn reconstruction_pages_are_marked() {
    let report = old_english();
    let item = report
        .imported
        .iter()
        .find(|e| e.key.page.starts_with("Reconstruction:"))
        .expect("reconstructed word");
    assert!(
        item.entry
            .senses
            .iter()
            .all(|s| s.tags.iter().any(|t| t == "reconstruction"))
    );
    assert!(
        entry(&report, "dæġ")
            .entry
            .senses
            .iter()
            .all(|s| !s.tags.iter().any(|t| t == "reconstruction"))
    );
}

/// A compound gets the stored table of its last part. The participle prefix of the simple verb
/// does not stand after another prefix.
#[test]
fn a_prefixed_verb_takes_the_table_of_the_simple_one() {
    let review = ReviewInput {
        status: ReviewStatus::Imported,
        by: None,
        date: None,
    };
    let source = |locator: &str| SourceInput::Work {
        work: CLARK_HALL_WORK_ID.to_owned(),
        locator: locator.to_owned(),
    };
    let verb = |lemma: &str, slug: &str, locator: &str, forms: &[(&str, &str)]| EntryInput {
        id: format!("ang/{slug}-1"),
        lang: "ang".to_owned(),
        lemma: lemma.to_owned(),
        pos: Pos::Verb,
        affix: None,
        gender: None,
        class: None,
        stems: None,
        overrides: vec![],
        senses: vec![SenseInput {
            id: "s1".to_owned(),
            glosses: vec![GlossInput {
                lang: "en".to_owned(),
                text: "to bake".to_owned(),
                source: source("1916"),
                review: review.clone(),
            }],
            tags: vec![],
        }],
        name: None,
        wiktionary_forms: vec![],
        rune_keys: vec![],
        sources: vec![source(locator)],
        review: review.clone(),
        forms: forms
            .iter()
            .map(|(slot, form)| FormInput {
                slot: (*slot).to_owned(),
                form: (*form).to_owned(),
                origin: FormOrigin::Wiktionary,
                rune_keys: vec![],
            })
            .collect(),
        etymology: EtymologyInput::default(),
    };
    let input = PackInput {
        meta: PackMetaInput {
            data_version: "2026.12.25-1".to_owned(),
            languages: vec!["ang".to_owned()],
            sources: vec![],
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: "test".to_owned(),
            builder_version: "0.3.0".to_owned(),
            alphabet_rule_pack: None,
            morphology_table_pack: None,
            orthography_majors: BTreeMap::new(),
        },
        entries: vec![
            verb(
                "ābacan",
                "abacan",
                &format!("1916 ({COMPOUND_LAST_PART_MARKER}ang/bacan-1)"),
                &[],
            ),
            verb(
                "bacan",
                "bacan",
                "1916",
                &[
                    ("VerbForm=Inf", "bacan"),
                    ("Tense=Past|VerbForm=Part", "bacen"),
                    ("Tense=Past|VerbForm=Part", "ġebacen"),
                ],
            ),
        ],
        redirects: vec![],
    };
    let pack = Pack::open(Arc::from(PackWriter::write(&input).expect("write"))).expect("open");
    let entry = pack.entry("ang/abacan-1").expect("entry");
    let rows = pack
        .resolve_compound_forms(&entry)
        .expect("read")
        .expect("table");
    let forms: Vec<&str> = rows.iter().map(|r| r.form.as_str()).collect();
    assert_eq!(forms, ["ābacan", "ābacen"]);
}

/// Pages in runes and pages that only write `ð` for `þ` are spellings of the word, not words.
#[test]
fn rune_and_eth_pages_become_spellings() {
    let report = old_english();
    let spellings = |lemma: &str| -> Vec<String> {
        let idx = report
            .imported
            .iter()
            .position(|e| e.entry.lemma == lemma)
            .unwrap_or_else(|| panic!("no entry {lemma}"));
        report.search_spellings[&idx].iter().cloned().collect()
    };
    assert!(spellings("wylf").contains(&"ᚹᚣᛚᛁᚠ".to_owned()));
    assert!(spellings("þeġn").contains(&"ðeġn".to_owned()));
    assert!(
        report
            .imported
            .iter()
            .all(|e| e.entry.lemma != "ᚹᚣᛚᛁᚠ" && e.entry.lemma != "ðeġn")
    );
}
