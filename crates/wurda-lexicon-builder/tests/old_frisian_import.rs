//! Tests for Old Frisian (`ofs`): the Wiktionary table reader, word lists, further spellings, and
//! search in German meanings.

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};
use wurda_lexicon::{Gender, MatchKind, Pack, SearchMode, SearchQuery};
use wurda_lexicon_builder::{
    BuildError, BuildMode, BuildOutput, BuildRequest, DataRepoLayout, ImportConfig, ImportOptions,
    TableReader, import_jsonl_with_options, run_build,
};

const KENING: &str = r#"{"word":"kening","lang_code":"ofs","pos":"noun","head_templates":[{"name":"ofs-noun","args":{"1":"m"}}],"inflection_templates":[{"name":"ofs-decl-noun-a-m","args":{"1":"kening"}}],"forms":[{"form":"koning","tags":["alternative"]}],"senses":[{"glosses":["king"]}],"etymology_templates":[{"name":"inh","args":{"1":"ofs","2":"gmw-pro","3":"*kuning"}}]}"#;
const DEI: &str = r#"{"word":"dei","lang_code":"ofs","pos":"noun","head_templates":[{"name":"ofs-noun","args":{"1":"m"}}],"inflection_templates":[{"name":"ofs-decl-noun-a-m","args":{"1":"deg","pal":"dei"}}],"forms":[{"form":"a-stem","source":"inflection","tags":["class"]},{"form":"dei","source":"inflection","tags":["nominative","singular"]},{"form":"degar","source":"inflection","tags":["nominative","plural"]}],"senses":[{"glosses":["day"]}]}"#;
const HERTE: &str = r#"{"word":"herte","lang_code":"ofs","pos":"noun","head_templates":[{"name":"head","args":{"1":"ofs","2":"noun","g":"f","g2":"n"}}],"inflection_templates":[{"name":"ofs-decl-noun-n-n","args":{"1":"hert"}}],"senses":[{"glosses":["heart"]}]}"#;
const KIASA: &str = r#"{"word":"kiasa","lang_code":"ofs","pos":"verb","head_templates":[{"name":"head","args":{"1":"ofs","2":"verb"}}],"inflection_templates":[{"name":"ofs-conj-st","args":{"class":"2","1":"kiās","mutstem":"kius","2":"kās","3":"ker","4":"ker"}}],"forms":[{"form":"kiāsa","tags":["canonical"]},{"form":"kiāsa","source":"conjugation","tags":["infinitive"]},{"form":"kiāse","source":"conjugation","tags":["first-person","present","singular"]},{"form":"kās","source":"conjugation","tags":["first-person","past","singular"]},{"form":"kiāsath","source":"conjugation","tags":["plural","present"]},{"form":"keren","source":"conjugation","tags":["past","plural"]},{"form":"kiāse","source":"conjugation","tags":["present","singular"]},{"form":"kere","source":"conjugation","tags":["past","singular"]},{"form":"kiāse","source":"conjugation","tags":["plural","present"]},{"form":"kiās","source":"conjugation","tags":["present","singular"]},{"form":"kiāsande","source":"conjugation","tags":["present"]},{"form":"ekeren","source":"conjugation","tags":["past"]}],"senses":[{"glosses":["to choose"]}]}"#;

fn import(line: &str) -> wurda_lexicon_builder::EntryInput {
    let cfg = ImportConfig {
        dump_date: "2026-10-01".to_owned(),
        lang_code: "ofs".to_owned(),
    };
    let opts = ImportOptions {
        head_templates: vec!["ofs-noun".to_owned()],
        table_reader: TableReader::OldFrisian,
        head_gender: true,
        headword: wurda_lexicon_builder::extract::HeadwordSource::Canonical,
        ..ImportOptions::default()
    };
    let mut report =
        import_jsonl_with_options(Cursor::new(line.as_bytes()), &cfg, &opts).expect("import ofs");
    report.imported.remove(0).entry
}

#[test]
fn a_class_is_only_given_to_regular_tables() {
    let class = |line| import(line).class.map(|c| c.value);
    assert_eq!(class(KENING).as_deref(), Some("noun.a.m"));
    // A second stem changes endings that the class does not know.
    assert_eq!(class(DEI), None);
    assert_eq!(class(KIASA), None);
}

#[test]
fn a_word_with_two_genders_takes_the_gender_of_its_table() {
    let herte = import(HERTE);
    assert_eq!(herte.class.map(|c| c.value).as_deref(), Some("noun.n.n"));
    assert_eq!(herte.gender.map(|g| g.value), Some(Gender::Neut));
}

#[test]
fn verb_cells_without_a_mood_are_read_by_position() {
    let kiasa = import(KIASA);
    assert_eq!(kiasa.lemma, "kiāsa");
    let forms = |slot: &str| -> Vec<&str> {
        kiasa
            .wiktionary_forms
            .iter()
            .filter(|f| f.slot == slot)
            .map(|f| f.form.as_str())
            .collect()
    };
    let fin = |s: &str| forms(&format!("{s}|VerbForm=Fin|Voice=Act"));
    assert_eq!(fin("Mood=Ind|Number=Plur|Tense=Pres"), ["kiāsath"]);
    assert_eq!(fin("Mood=Ind|Number=Plur|Tense=Past"), ["keren"]);
    assert_eq!(fin("Mood=Sub|Number=Sing|Tense=Pres"), ["kiāse"]);
    assert_eq!(fin("Mood=Sub|Number=Sing|Tense=Past"), ["kere"]);
    assert_eq!(fin("Mood=Sub|Number=Plur|Tense=Pres"), ["kiāse"]);
    assert_eq!(fin("Mood=Imp|Number=Sing|Person=2|Tense=Pres"), ["kiās"]);
    assert_eq!(forms("Tense=Pres|VerbForm=Part"), ["kiāsande"]);
    assert_eq!(forms("Tense=Past|VerbForm=Part"), ["ekeren"]);
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("wurda-ofs-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

const BOOK: &str = r#"{"lemma":"kining","pos":"noun","join":["kening","noun",""],"gender":"m","spellings":["kinig"],"meanings":[{"lang":"de","text":"könig"}],"locator":"p. 870"}
{"lemma":"swerd","pos":"noun","gender":"n","spellings":["swird","swērd"],"meanings":[{"lang":"de","text":"schwert"}],"locator":"p. 1059"}
{"lemma":"ieft","pos":"noun","meanings":[{"lang":"de","text":"gift"}],"locator":"p. 840"}
"#;
const TREES: &str = r#"{"lemma":"swerd","pos":"noun","page":"Reconstruction:Proto-West Germanic/swerd","join":["richthofen-1840:swerd","noun",""],"ancestors":[{"relation":"inherited","lang":"gmw-pro","term":"*swerd","gloss":"sword"}],"meanings":[{"lang":"en","text":"Proto-West Germanic *swerd “sword”"}]}
{"lemma":"jeft","pos":"noun","page":"Reconstruction:Proto-West Germanic/gifti","ancestors":[{"relation":"inherited","lang":"gmw-pro","term":"*gifti","gloss":"gift"}],"meanings":[{"lang":"en","text":"Proto-West Germanic *gifti “gift”"}],"reconstructed":true}
"#;

fn build(root: &Path, book: &str, trees: &str) -> Result<BuildOutput, BuildError> {
    let repo_dir = root.join("repo");
    for dir in ["config", "ids", "curated/ofs", "sources", "data/ofs"] {
        fs::create_dir_all(repo_dir.join(dir)).expect("create repo dir");
    }
    let raw = format!("{KENING}\n{DEI}\n");
    let packed = zstd::stream::encode_all(raw.as_bytes(), 3).expect("compress extract");
    let extract = root.join("ofs.jsonl.zst");
    fs::write(&extract, &packed).expect("write extract");
    let config = format!(
        r#"[source]
name = "Wiktionary"
dump_date = "2026-10-01"
extracted = "2026-10-30"
wiktextract_commit = "19f9a30"
extract = "ofs.jsonl.zst"
extract_sha256 = "{}"
extract_content_sha256 = "{}"

[language.ofs]
pairings = ["ofs.anglo-frisian-futhorc"]
dictionary_attested = true
head_templates = ["ofs-noun"]
table_reader = "old-frisian"
head_gender = true
plus_etymology_templates = true
headword = "canonical"
wiktionary_spellings = true

[language.ofs.spelling_replacements]
"ë" = "e"

[[language.ofs.word_lists]]
file = "data/ofs/book.jsonl"
work = "richthofen-1840"
licence = "Public Domain"

[[language.ofs.word_lists]]
file = "data/ofs/trees.jsonl"

[release]
min_sdk = "0.1.0"
fail_on_unexplained_form_differences = false
"#,
        hex(&packed),
        hex(raw.as_bytes())
    );
    let schema: serde_json::Value =
        serde_json::from_str(include_str!("../../../schemas/config.schema.json"))
            .expect("config schema");
    let as_json = serde_json::to_value(toml::from_str::<toml::Value>(&config).expect("toml"))
        .expect("json value");
    let validator = jsonschema::draft202012::new(&schema).expect("validator");
    assert!(validator.is_valid(&as_json), "config must match its schema");

    for (path, text) in [
        ("config/ofs.toml", config.as_str()),
        (
            "sources/works.yaml",
            "works:\n  richthofen-1840:\n    author: Karl von Richthofen\n    title: Altfriesisches Wörterbuch\n    year: 1840\n    publisher: Dieterich\n    kind: dictionary\n",
        ),
        (
            "reviewers.yaml",
            "reviewers:\n  andskur:\n    name: Maintainer\n",
        ),
        ("data/ofs/book.jsonl", book),
        ("data/ofs/trees.jsonl", trees),
    ] {
        fs::write(repo_dir.join(path), text).expect("write repo file");
    }
    run_build(&BuildRequest {
        language: "ofs",
        data_version: "2026.12.25-1",
        build_date: "2026-12-25",
        mode: BuildMode::Preview,
        repo: &DataRepoLayout::from_root(&repo_dir, "ofs"),
        extract_path: &extract,
        output_dir: &root.join("out"),
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
}

fn open_pack(root: &Path) -> Pack {
    let bytes = fs::read(root.join("out/wurda-lexicon-ofs-2026.12.25-1.wpk")).expect("read pack");
    let pack = Pack::open(Arc::from(bytes)).expect("open pack");
    pack.verify().expect("verify pack");
    pack
}

fn hits(pack: &Pack, text: &str) -> Vec<(String, u32, MatchKind, String)> {
    pack.search(&SearchQuery {
        text,
        language: Some("ofs"),
        mode: SearchMode::Auto,
        limit: 10,
        typos: false,
    })
    .expect("search")
    .hits
    .into_iter()
    .map(|h| (h.entry.id, h.score, h.matched, h.gloss_preview))
    .collect()
}

#[test]
fn word_lists_join_and_add_entries() {
    let tmp = TempDir::new("lists");
    let result = build(&tmp.0, BOOK, TREES).expect("build");
    assert!(
        result.report.errors.is_empty(),
        "{:?}",
        result.report.errors
    );
    let pack = open_pack(&tmp.0);
    assert_eq!(result.report.counts.entries, 5);
    let spellings = |id: &str| {
        let ids = pack.id_index_entries().expect("ids");
        let (_, idx) = ids.iter().find(|(i, _)| i == id).expect("entry index");
        pack.other_spellings(*idx)
    };

    // The book joins the Wiktionary entry, whose headword stays.
    let kening = pack.entry("ofs/kening-1").expect("kening");
    assert_eq!(kening.record().sources.len(), 2);
    assert_eq!(spellings("ofs/kening-1"), ["kinig", "kining", "koning"]);

    // Wiktionary's cells are stored as they are when the word has no class.
    let dei = pack.forms("ofs/dei-1").expect("dei");
    assert_eq!(dei.forms().rows.len(), 2);

    // The family tree joins the entry of the book and adds the ancestor.
    let (id, score, matched, preview) = hits(&pack, "swird").remove(0);
    assert_eq!((id.as_str(), score), ("ofs/swerd-1", 950));
    assert_eq!(matched, MatchKind::Headword);
    // A spelling that differs only in marks is not listed, since search ignores them.
    assert_eq!(spellings("ofs/swerd-1"), ["swird"]);
    // An English meaning is shown before the German one of the book.
    assert_eq!(preview, "Proto-West Germanic *swerd “sword”");
    assert_eq!(hits(&pack, "sword")[0].1, 620);
}

#[test]
fn german_meanings_rank_below_english_ones_and_name_their_language() {
    let tmp = TempDir::new("german");
    build(&tmp.0, BOOK, TREES).expect("build");
    let pack = open_pack(&tmp.0);
    let found = hits(&pack, "gift");
    let ids: Vec<&str> = found.iter().map(|h| h.0.as_str()).collect();
    assert_eq!(ids, ["ofs/jeft-1", "ofs/ieft-1"]);
    assert_eq!(found[1].3, "German: gift");
    assert_eq!(hits(&pack, "schwert")[0].0, "ofs/swerd-1");
    assert_eq!(hits(&pack, "ieft")[0].3, "German: gift");
}

#[test]
fn invalid_rows_stop_the_build_with_file_and_line() {
    let tmp = TempDir::new("invalid");
    for (row, reason) in [
        (
            r#"{"lemma":"*a","pos":"noun","locator":"p. 1"}"#,
            "asterisk",
        ),
        (
            r#"{"lemma":"a","pos":"noun","page":"a"}"#,
            "needs a locator",
        ),
        (
            r#"{"lemma":"a","pos":"noun","locator":"p. 1","join":["b","noun",""]}"#,
            "to join",
        ),
        (
            r#"{"lemma":"a","pos":"noun","locator":"p. 1","sense":"b"}"#,
            "unknown field",
        ),
    ] {
        let err = build(&tmp.0, row, "")
            .expect_err("row must be refused")
            .to_string();
        assert!(err.contains("data/ofs/book.jsonl:1"), "{err}");
        assert!(err.contains(reason), "{err}");
    }
    let err = build(&tmp.0, r#"{"lemma":"a","pos":"noun","locator":"p. 1"}"#, "")
        .expect_err("a word without any meaning must be refused")
        .to_string();
    assert!(err.contains("ofs/a-1"), "{err}");
}

#[test]
fn articles_are_read_for_old_frisian_only() {
    let line =
        r#"{"word":"thi","lang_code":"LANG","pos":"article","senses":[{"glosses":["the"]}]}"#;
    let imported = |lang: &str, table_reader| {
        let cfg = ImportConfig {
            dump_date: "2026-10-01".to_owned(),
            lang_code: lang.to_owned(),
        };
        let opts = ImportOptions {
            table_reader,
            ..ImportOptions::default()
        };
        let line = line.replace("LANG", lang);
        import_jsonl_with_options(Cursor::new(line.into_bytes()), &cfg, &opts)
            .expect("import")
            .imported
            .len()
    };
    assert_eq!(imported("ofs", TableReader::OldFrisian), 1);
    assert_eq!(imported("non", TableReader::OldNorse), 0);
    assert_eq!(imported("gem-pro", TableReader::ProtoGermanic), 0);
}

#[test]
fn non_ofs_packs_keep_1000_for_further_spellings_and_600_for_ancestor_glosses() {
    use std::collections::BTreeMap;
    use wurda_lexicon::{EntryExtrasSection, EntrySpellings, Pos, ReviewStatus};
    use wurda_lexicon_builder::{
        EntryInput, EtymologyInput, GlossInput, OptionalSections, PackInput, PackMetaInput,
        PackWriter, ReviewInput, SenseInput, SourceInput,
    };

    let review = ReviewInput {
        status: ReviewStatus::Imported,
        by: None,
        date: None,
    };
    let source = SourceInput::Wiktionary {
        page: "swerd".to_owned(),
        url: "https://en.wiktionary.org/wiki/swerd".to_owned(),
        dump_date: "2026-10-01".to_owned(),
    };
    let input = PackInput {
        meta: PackMetaInput {
            data_version: "2026.12.27-1".to_owned(),
            languages: vec!["got".to_owned()],
            sources: vec![],
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: "test".to_owned(),
            builder_version: "0.8.0".to_owned(),
            alphabet_rule_pack: None,
            morphology_table_pack: None,
            orthography_majors: BTreeMap::new(),
        },
        entries: vec![EntryInput {
            id: "got/swerd-1".to_owned(),
            lang: "got".to_owned(),
            lemma: "swerd".to_owned(),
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
                    text: "Proto-West Germanic *swerd “sword”".to_owned(),
                    source: source.clone(),
                    review: review.clone(),
                }],
                tags: vec![],
            }],
            name: None,
            wiktionary_forms: vec![],
            rune_keys: vec![],
            sources: vec![source],
            review,
            forms: vec![],
            etymology: EtymologyInput::default(),
        }],
        redirects: vec![],
    };
    let extras = EntryExtrasSection {
        spellings: vec![EntrySpellings {
            entry_idx: 0,
            spellings: vec!["swird".to_owned()],
            forms: vec![],
        }],
        text: None,
    };
    let bytes = PackWriter::write_with_sections(
        &input,
        OptionalSections {
            entry_extras: Some(&extras),
            ..OptionalSections::default()
        },
    )
    .expect("write got pack");
    let pack = Pack::open(Arc::from(bytes)).expect("open got pack");

    // Search keeps 1000 for further spellings and 600 for ancestor-style glosses on non-ofs packs.
    let search_got = |text: &str| {
        pack.search(&SearchQuery {
            text,
            language: Some("got"),
            mode: SearchMode::Auto,
            limit: 10,
            typos: false,
        })
        .expect("search")
        .hits
    };
    let swird_hit = &search_got("swird")[0];
    assert_eq!(
        (
            swird_hit.entry.id.as_str(),
            swird_hit.score,
            &swird_hit.matched
        ),
        ("got/swerd-1", 1000, &MatchKind::Headword)
    );
    assert_eq!(search_got("sword")[0].score, 600);
}
