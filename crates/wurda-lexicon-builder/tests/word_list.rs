//! Integration tests for packs built from the word list of a text edition.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use wurda_lexicon::{Pack, Pos, ReviewStatus, sha256_hex};
use wurda_lexicon_builder::pack_writer::{
    EntryInput, EtymologyInput, GlossInput, PackInput, PackMetaInput, PackWriter, ReviewInput,
    SenseInput, SourceInput,
};
use wurda_lexicon_builder::{WordListError, WordListOutput, WordListRequest, build_word_list_pack};

const WORKS: &str = "works:
  edition-1905:
    author: A. Editor
    title: Test edition
    year: 1905
    publisher: Test Press
    kind: dictionary
    url: https://example.org/edition
";

const WORDS: &str = r#"{"id":"gmq-ogt/oyra-1","lemma":"oyra","pos":"NOUN","gender":"n","grammar":"n.","page":61,"senses":[{"en":"ear","sv":"öra"}],"forms":[{"form":"oyra","text":"A","slot":{"Case":"Nom","Number":"Sing"},"at":["26:9"]},{"form":"oyra","text":"B","slot":{"Case":"Nom","Number":"Sing"},"count":2}],"related":{"term":"eyra","gloss":"ear","targets":["non/eyra-1"],"why":"ey as oy"}}
{"id":"gmq-ogt/kexi-1","lemma":"kexi","pos":"NOUN","gender":"n","page":43,"senses":[{"en":"boathook"}],"forms":[{"form":"kexi","text":"A","at":["56:2"],"note":"a remark"}]}
"#;

static DIRS: AtomicU32 = AtomicU32::new(0);

struct Fixture {
    dir: PathBuf,
}

impl Fixture {
    fn new(words: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "wurda_word_list_{}_{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).expect("create fixture directory");
        fs::write(dir.join("works.yaml"), WORKS).expect("write works");
        fs::write(dir.join("words.jsonl"), words).expect("write words");
        fs::write(dir.join("related.wpk"), related_pack()).expect("write related pack");
        let config = format!(
            r#"
language = "gmq-ogt"
related_language = "non"
language_name = "Old Gutnish"
place_label = "On Gotland"
inscription_prefixes = ["G "]
words = "words.jsonl"
words_sha256 = "{}"
work = "edition-1905"
licence = "CC BY-SA 4.0"
attribution = "fixture"
min_sdk = "0.1.0"

[[texts]]
code = "A"
id = "law"
name = "The law"
description = "main text"

[[texts]]
code = "B"
id = "law-b"
name = "The law, copy B"
description = "a copy"

[[sources]]
id = "edition-1905"
name = "Test edition"
licence = "Public Domain"
url = "https://example.org/edition"
attribution = "A. Editor"

[runes]
pairing = "non.younger-futhark.long-branch"
without_rule = ["oy"]
spelling = [{{ from = "c", to = "k", source = "edition-1905 § 1" }}]
"#,
            sha256_hex(words.as_bytes())
        );
        fs::write(dir.join("word-list.toml"), config).expect("write configuration");
        Self { dir }
    }

    fn build(&self, out: &str) -> Result<WordListOutput, WordListError> {
        build_word_list_pack(&WordListRequest {
            config_path: &self.dir.join("word-list.toml"),
            works_path: &self.dir.join("works.yaml"),
            related_pack: &self.dir.join("related.wpk"),
            data_version: "2026.12.25-1",
            output_dir: &self.dir.join(out),
            download_base_url: None,
            max_pack_bytes: 5_000_000,
        })
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn related_pack() -> Vec<u8> {
    let source = SourceInput::Work {
        work: "zoega-1910".to_owned(),
        locator: "eyra".to_owned(),
    };
    let review = ReviewInput {
        status: ReviewStatus::Imported,
        by: None,
        date: None,
    };
    PackWriter::write(&PackInput {
        meta: PackMetaInput {
            data_version: "2026.12.24-1".to_owned(),
            languages: vec!["non".to_owned()],
            sources: Vec::new(),
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: "fixture".to_owned(),
            builder_version: "0.3.0".to_owned(),
            alphabet_rule_pack: None,
            morphology_table_pack: None,
            orthography_majors: BTreeMap::new(),
        },
        entries: vec![EntryInput {
            id: "non/eyra-1".to_owned(),
            lang: "non".to_owned(),
            lemma: "eyra".to_owned(),
            pos: Pos::Noun,
            affix: None,
            gender: None,
            class: None,
            stems: None,
            overrides: Vec::new(),
            senses: vec![SenseInput {
                id: "s1".to_owned(),
                glosses: vec![GlossInput {
                    lang: "en".to_owned(),
                    text: "ear".to_owned(),
                    source: source.clone(),
                    review: review.clone(),
                }],
                tags: Vec::new(),
            }],
            name: None,
            wiktionary_forms: Vec::new(),
            rune_keys: Vec::new(),
            sources: vec![source],
            review,
            forms: Vec::new(),
            etymology: EtymologyInput::default(),
        }],
        redirects: Vec::new(),
    })
    .expect("write related pack")
}

#[test]
fn words_carry_their_places_and_links() {
    let fixture = Fixture::new(WORDS);
    let output = fixture.build("out").expect("build word list pack");
    assert_eq!(output.report.words, 2);
    assert_eq!(output.report.form_lines, 3);
    assert_eq!(output.report.forms, 2);
    assert_eq!(output.report.linked_words, 1);

    let bytes = fs::read(&output.pack_path).expect("read pack");
    assert_eq!(sha256_hex(&bytes), output.report.pack_sha256);
    let pack = Pack::open(Arc::from(bytes)).expect("open pack");
    pack.verify().expect("verify pack");
    assert_eq!((pack.header().major, pack.header().minor), (2, 4));
    let section = pack.text_forms().expect("text forms");
    assert_eq!(section.related_language, "non");
    assert_eq!(section.place_label, "On Gotland");

    let linked = pack.cross_links_to("non/eyra-1");
    assert_eq!(linked.len(), 1);
    let record = pack.text_forms_for("gmq-ogt/oyra-1").expect("record");
    // Two texts have the same form in the same slot: one form row, two lines of evidence.
    assert_eq!(record.rows.len(), 2);
    assert_eq!(record.rows[0].form_row, record.rows[1].form_row);
    assert_eq!(record.rows[0].places, ["26:9"]);
    assert_eq!((record.rows[1].text, record.rows[1].count), (1, 2));
    assert_eq!(record.runic_text, None, "oy has no sourced rule");
}

#[test]
fn builds_are_reproducible() {
    let fixture = Fixture::new(WORDS);
    let first = fixture.build("one").expect("first build");
    let second = fixture.build("two").expect("second build");
    assert_eq!(first.report.pack_sha256, second.report.pack_sha256);
}

#[test]
fn a_form_without_a_place_is_refused() {
    let fixture = Fixture::new(&WORDS.replace(r#""at":["56:2"],"#, ""));
    let err = fixture.build("out").expect_err("no place");
    assert!(matches!(err, WordListError::Line { line: 2, .. }), "{err}");
}

#[test]
fn a_link_without_a_reason_is_refused() {
    let fixture = Fixture::new(&WORDS.replace("ey as oy", " "));
    let err = fixture.build("out").expect_err("no reason");
    assert!(matches!(err, WordListError::Line { line: 1, .. }), "{err}");
}

#[test]
fn a_link_to_a_missing_entry_is_refused() {
    let fixture = Fixture::new(&WORDS.replace("non/eyra-1", "non/eyra-9"));
    fixture.build("out").expect_err("missing entry");
}

#[test]
fn a_changed_word_list_is_refused() {
    let fixture = Fixture::new(WORDS);
    fs::write(fixture.dir.join("words.jsonl"), WORDS.replace("ear", "eye")).expect("change words");
    let err = fixture.build("out").expect_err("wrong checksum");
    assert!(matches!(err, WordListError::Config(_)), "{err}");
}
