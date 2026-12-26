//! Tests for the Gothic (`got`) Wiktionary import and the optional section 23.
//!
//! `fixtures/got.jsonl` holds shortened records of the English Wiktionary (CC BY-SA 4.0) from the
//! kaikki.org extract of 2026-10-30.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Write};
use std::sync::Arc;

use wurda_lexicon::{
    EntryExtrasSection, EntrySpellings, EtymologyRelation, FormVerses, Pack, Pos, ReviewStatus,
    SearchMode, SearchQuery, TextAttestation, VerseRef, sha256_hex, text_form_key,
};
use wurda_lexicon_builder::extract::HeadwordSource;
use wurda_lexicon_builder::import::{ImportReport, ImportedEntry};
use wurda_lexicon_builder::pack_writer::{
    EntryInput, EtymologyInput, GlossInput, OptionalSections, PackInput, PackMetaInput,
    ReviewInput, SenseInput, SourceInput,
};
use wurda_lexicon_builder::{
    BuildError, BuildExtraOptions, BuildMode, BuildRequest, DataRepoLayout, ImportConfig,
    ImportOptions, MAX_PACK_BYTES, PackWriter, TableReader, import_jsonl_with_options,
    run_build_with_options,
};

fn gothic() -> ImportReport {
    let cfg = ImportConfig {
        dump_date: "2026-10-01".to_owned(),
        lang_code: "got".to_owned(),
    };
    let opts = ImportOptions {
        skip_form_of: true,
        head_templates: vec!["got-noun".to_owned()],
        table_reader: TableReader::Gothic,
        head_gender: true,
        headword: HeadwordSource::Romanization,
        search_spellings: true,
        etymon_templates: true,
        ..ImportOptions::default()
    };
    let fixture = include_str!("fixtures/got.jsonl");
    import_jsonl_with_options(Cursor::new(fixture), &cfg, &opts).expect("import got")
}

fn entry<'a>(report: &'a ImportReport, lemma: &str) -> &'a ImportedEntry {
    report
        .imported
        .iter()
        .find(|e| e.entry.lemma == lemma)
        .unwrap_or_else(|| panic!("no entry {lemma}"))
}

/// Forms in the slot that has every one of `features`.
fn forms(item: &ImportedEntry, features: &[&str]) -> BTreeSet<String> {
    item.entry
        .wiktionary_forms
        .iter()
        .filter(|f| {
            let have: BTreeSet<&str> = f.slot.split(['.', '|']).collect();
            features.iter().all(|x| have.contains(x))
        })
        .map(|f| f.form.clone())
        .collect()
}

fn set(words: &[&str]) -> BTreeSet<String> {
    words.iter().map(|w| (*w).to_owned()).collect()
}

#[test]
fn headwords_are_latin_and_the_page_stays_gothic() {
    let report = gothic();
    let wulfs = entry(&report, "wulfs");
    assert_eq!(wulfs.key.page, "𐍅𐌿𐌻𐍆𐍃");
    assert!(
        report
            .imported
            .iter()
            .all(|e| !e.entry.lemma.chars().any(|c| c >= '\u{10330}'))
    );
    // A romanization page is another way to write the page title, not another word.
    assert_eq!(
        report
            .imported
            .iter()
            .filter(|e| e.entry.lemma == "wulfs")
            .count(),
        1
    );
}

#[test]
fn starred_page_is_marked_reconstructed() {
    let report = gothic();
    let tags = |lemma: &str| entry(&report, lemma).entry.senses[0].tags.clone();
    assert!(tags("liuþs").iter().any(|t| t == "reconstruction"));
    assert!(!tags("wulfs").iter().any(|t| t == "reconstruction"));
}

#[test]
fn alternative_spelling_leads_to_the_main_word() {
    let report = gothic();
    assert!(report.imported.iter().all(|e| e.entry.lemma != "judaius"));
    let at = report
        .imported
        .iter()
        .position(|e| e.entry.lemma == "iudaius")
        .expect("iudaius");
    assert!(report.search_spellings[&at].contains("judaius"));
}

#[test]
fn listed_forms_go_to_their_word_unless_the_table_has_them() {
    let report = gothic();
    let at = |lemma: &str| {
        report
            .imported
            .iter()
            .position(|e| e.entry.lemma == lemma)
            .expect(lemma)
    };
    // A form of the participle briggands, which has no page of its own.
    assert_eq!(report.listed_forms[&at("briggan")], set(&["briggandans"]));
    assert!(!report.listed_forms.contains_key(&at("wulfs")));
    // The reflexive pronoun has no headword page, so its forms are entries.
    assert_eq!(entry(&report, "sik").key.page, "𐍃𐌹𐌺");
}

#[test]
fn the_etymon_template_names_the_parent_once() {
    let report = gothic();
    let links = &entry(&report, "giban").entry.etymology.links;
    let parents: Vec<_> = links
        .iter()
        .filter(|l| l.lang == "gem-pro")
        .map(|l| (l.relation, l.term.as_deref()))
        .collect();
    assert_eq!(parents, [(EtymologyRelation::Inherited, Some("*gebaną"))]);
}

#[test]
fn the_drawn_etymology_tree_is_not_prose() {
    let report = gothic();
    assert_eq!(entry(&report, "giban").entry.etymology.text, None);
    let dry = &entry(&report, "þaursjan").entry.etymology;
    let text = dry.text.as_deref().expect("prose");
    assert!(
        text.starts_with("Inherited from Proto-Germanic *þurzijaną."),
        "{text}"
    );
    let parents = dry.links.iter().filter(|l| l.lang == "gem-pro").count();
    assert_eq!(parents, 1, "etymon and inh name the same parent");
}

#[test]
fn a_cell_with_two_forms_keeps_both() {
    let report = gothic();
    let word = entry(&report, "iudaius");
    assert_eq!(
        forms(word, &["genitive", "plural"]),
        set(&["iudaiē", "iudaiei"])
    );
    assert_eq!(forms(word, &["nominative", "plural"]), set(&["iudaieis"]));
}

#[test]
fn passive_and_subjunctive_are_told_apart_by_position() {
    let report = gothic();
    let word = entry(&report, "briggan");
    let get = |mood: &str, voice: &str, tense: &str| {
        forms(word, &[mood, voice, tense, "singular", "third-person"])
    };
    assert_eq!(get("indicative", "active", "present"), set(&["briggiþ"]));
    assert_eq!(get("indicative", "passive", "present"), set(&["briggada"]));
    assert_eq!(get("subjunctive", "active", "present"), set(&["briggai"]));
    assert_eq!(
        get("subjunctive", "passive", "present"),
        set(&["briggadau"])
    );
    assert_eq!(get("indicative", "active", "past"), set(&["brāhta"]));
}

#[test]
fn a_pronoun_record_with_all_persons_keeps_only_its_own() {
    let report = gothic();
    let word = entry(&report, "ik");
    assert_eq!(forms(word, &["dative"]), set(&["mis"]));
    assert_eq!(forms(word, &["accusative"]), set(&["mik"]));
}

fn pack_input(lemmas: &[&str]) -> PackInput {
    let review = ReviewInput {
        status: ReviewStatus::Imported,
        by: None,
        date: None,
    };
    let entry = |lemma: &str| {
        let source = SourceInput::Wiktionary {
            page: lemma.to_owned(),
            url: format!("https://en.wiktionary.org/wiki/{lemma}"),
            dump_date: "2026-10-01".to_owned(),
        };
        EntryInput {
            id: format!("got/{lemma}-1"),
            lang: "got".to_owned(),
            lemma: lemma.to_owned(),
            pos: Pos::Noun,
            affix: None,
            gender: None,
            class: None,
            stems: None,
            overrides: vec![],
            senses: vec![SenseInput {
                id: "s1".to_owned(),
                glosses: vec![GlossInput {
                    lang: "en".to_owned(),
                    text: "test".to_owned(),
                    source: source.clone(),
                    review: review.clone(),
                }],
                tags: vec![],
            }],
            name: None,
            wiktionary_forms: vec![],
            rune_keys: vec![],
            sources: vec![source],
            review: review.clone(),
            forms: vec![],
            etymology: EtymologyInput::default(),
        }
    };
    PackInput {
        meta: PackMetaInput {
            data_version: "2026.12.25-1".to_owned(),
            languages: vec!["got".to_owned()],
            sources: vec![],
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: "test".to_owned(),
            builder_version: "0.3.0".to_owned(),
            alphabet_rule_pack: None,
            morphology_table_pack: None,
            orthography_majors: BTreeMap::new(),
        },
        entries: lemmas.iter().map(|l| entry(l)).collect(),
        redirects: vec![],
    }
}

fn write(extras: &EntryExtrasSection) -> Result<Pack, String> {
    let bytes = PackWriter::write_with_sections(
        &pack_input(&["iudaius", "wulfs"]),
        OptionalSections {
            entry_extras: Some(extras),
            ..OptionalSections::default()
        },
    )
    .map_err(|e| e.to_string())?;
    Pack::open(Arc::from(bytes)).map_err(|e| e.to_string())
}

fn sample() -> EntryExtrasSection {
    EntryExtrasSection {
        spellings: vec![EntrySpellings {
            entry_idx: 0,
            spellings: vec!["judaius".to_owned()],
            forms: vec!["iudaiau".to_owned()],
        }],
        text: Some(TextAttestation {
            name: "Gothic Bible".to_owned(),
            edition: "test".to_owned(),
            url: "https://example.org/".to_owned(),
            books: vec!["Matthew".to_owned()],
            forms: vec![FormVerses {
                key: "wulfos".to_owned(),
                places: 1,
                headwords: 1,
                verses: vec![VerseRef {
                    book: 0,
                    chapter: 7,
                    verse: 15,
                }],
            }],
        }),
    }
}

#[test]
fn section_23_round_trips_and_other_spellings_are_searchable() {
    let extras = sample();
    let pack = write(&extras).expect("write and open");
    assert_eq!(pack.header().minor, 5);
    assert_eq!(pack.other_spellings(0), ["judaius"]);
    assert_eq!(pack.listed_forms(0), ["iudaiau"]);
    assert!(pack.other_spellings(1).is_empty());
    assert_eq!(pack.text_attestation(), extras.text.as_ref());
    // The text writes no vowel length.
    assert_eq!(pack.verses_of_form("wulfōs").map(|f| f.places), Some(1));
    assert!(pack.verses_of_form("wulfam").is_none());

    let hits = pack
        .search(&SearchQuery {
            text: "judaius",
            language: None,
            mode: SearchMode::Auto,
            limit: 5,
            typos: true,
        })
        .expect("search");
    assert_eq!(hits.hits[0].entry.id, "got/iudaius-1");
}

#[test]
fn section_23_with_bad_references_is_rejected() {
    let mut extras = sample();
    extras.spellings[0].entry_idx = 9;
    assert!(write(&extras).is_err());

    let mut extras = sample();
    extras.text.as_mut().unwrap().forms[0].verses[0].book = 3;
    assert!(write(&extras).is_err());
}

#[test]
fn text_key_drops_length_and_capitals_only() {
    assert_eq!(text_form_key("*Iēsus"), "iesus");
    assert_eq!(text_form_key("ƕaþar"), "ƕaþar");
}

const TEI: &str = r#"<TEI><text><body><div type="book" n="1"><div type="chapter" n="7">
<ab type="verse" n="15"><w>wulfos</w></ab></div></div></body></text></TEI>"#;

/// Builds the fixture as a data repository would, with or without the text.
fn build(name: &str, mode: BuildMode, with_text: bool) -> Result<Pack, BuildError> {
    let root = std::env::temp_dir().join(format!("wurda_gothic_{name}_{}", std::process::id()));
    for dir in ["config", "ids", "sources"] {
        std::fs::create_dir_all(root.join(dir)).expect("directories");
    }
    let write = |path: &str, bytes: &[u8]| {
        std::fs::write(root.join(path), bytes).expect("write");
        root.join(path)
    };
    let raw = include_str!("fixtures/got.jsonl").as_bytes();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(raw).expect("compress");
    let gz = gz.finish().expect("compress");
    let extract = write("got.jsonl.gz", &gz);
    let text = write("text.xml", TEI.as_bytes());
    write("sources/works.yaml", b"works: {}\n");
    write("reviewers.yaml", b"reviewers: {}\n");
    let config = format!(
        r#"
[source]
name = "test"
dump_date = "2026-10-01"
extracted = "2026-10-30"
wiktextract_commit = "abc"
extract = "got.jsonl.gz"
extract_sha256 = "{}"
extract_content_sha256 = "{}"

[language.got]
pairings = ["got.gothic"]
disambiguate_duplicate_keys = true
disambiguate_shared_numbers = true
skip_form_of = true
dictionary_attested = true
headword = "romanization"
search_spellings = true
table_reader = "gothic"
link_homographs = true

[language.got.text]
name = "Gothic Bible"
edition = "test edition"
url = "https://example.org/"
licence = "test terms"
attribution = "Text of the test edition"
sha256 = "{}"
books = ["Matthew"]
max_verses = 1
cleared_for_release = false

[release]
min_sdk = "0.9.0"
fail_on_unexplained_form_differences = false
"#,
        sha256_hex(&gz),
        sha256_hex(raw),
        sha256_hex(TEI.as_bytes()),
    );
    write("config/got.toml", config.as_bytes());

    let mut parent = pack_input(&["wulfaz"]);
    parent.meta.languages = vec!["gem-pro".to_owned()];
    parent.entries[0].id = "gem-pro/wulfaz-1".to_owned();
    parent.entries[0].lang = "gem-pro".to_owned();
    let cross_pack = write(
        "gem-pro.wpk",
        &PackWriter::write(&parent).expect("write gem-pro"),
    );

    let repo = DataRepoLayout::from_root(&root, "got");
    let result = run_build_with_options(
        &BuildRequest {
            language: "got",
            data_version: "2026.12.26-1",
            build_date: "2026-12-26",
            mode,
            repo: &repo,
            extract_path: &extract,
            output_dir: &root.join("out"),
            previous_pack_bytes: None,
            download_base_url: None,
            alphabet: None,
            morphology: None,
        },
        MAX_PACK_BYTES,
        &BuildExtraOptions {
            clark_hall: None,
            zoega: None,
            cross_pack: Some(&cross_pack),
            text: with_text.then_some(text.as_path()),
        },
    );
    let pack = result.map(|out| {
        let bytes = std::fs::read(out.pack_path).expect("read pack");
        Pack::open(Arc::from(bytes)).expect("open pack")
    });
    let _ = std::fs::remove_dir_all(&root);
    pack
}

#[test]
fn a_pack_names_the_text_and_its_terms_only_when_it_has_verses() {
    let plain = build("plain", BuildMode::Preview, false).expect("build");
    assert!(plain.text_attestation().is_none());
    assert_eq!(plain.meta().sources.len(), 1);
    assert!(!plain.meta().attribution.contains("test edition"));
    // The Gothic word and its Proto-Germanic parent show each other.
    let back = plain.cross_links_to("gem-pro/wulfaz-1");
    assert_eq!(back[0].id, "got/wulfs-1");

    let with_text = build("text", BuildMode::Preview, true).expect("build");
    assert!(with_text.verses_of_form("wulfōs").is_some());
    assert_eq!(with_text.meta().sources[1].licence, "test terms");
    let credit = "; Text of the test edition";
    assert!(with_text.meta().attribution.ends_with(credit));
}

#[test]
fn a_text_without_permission_stops_a_release() {
    let blocked = |with_text| match build("release", BuildMode::Release, with_text) {
        Err(BuildError::ReleaseBlocked(report)) => {
            report.errors.iter().any(|e| e.code == "text_not_cleared")
        }
        Err(other) => panic!("{other}"),
        Ok(_) => false,
    };
    assert!(blocked(true));
    assert!(!blocked(false));
}
