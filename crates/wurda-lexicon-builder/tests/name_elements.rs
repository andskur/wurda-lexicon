//! Integration tests for optional section 17 (`NAME_ELEMENTS`), Format 2.0/2.1 compatibility,
//! strict YAML loading, validation, and end-to-end `run_build` integration.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};
use wurda_lexicon::{
    AttestedNameRecord, FirstElementForm, FirstNameElement, Gender, HEADER_SIZE, NameElementsData,
    NameEvidence, NameReview, NameSource, Pack, PackHeader, PackSource, Pos, Position,
    ReviewStatus, SECTION_ENTRY_SIZE, SecondNameElement, SectionEntry, SectionKind,
};
use wurda_lexicon_builder::{
    BuildMode, BuildRequest, DataRepoLayout, EntryInput, EtymologyInput, FactInput, PackInput,
    PackMetaInput, PackWriter, ReviewInput, SourceInput, load_name_elements_file, run_build,
    validate_name_elements,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "wurda-lexicon-name-elements-{label}-{}-{id}",
            std::process::id()
        ));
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

fn wiktionary_source(page: &str) -> SourceInput {
    SourceInput::Wiktionary {
        page: page.to_owned(),
        url: format!("https://en.wiktionary.org/wiki/Reconstruction:Proto-Germanic/{page}"),
        dump_date: "2026-10-01".to_owned(),
    }
}

fn imported_review() -> ReviewInput {
    ReviewInput {
        status: ReviewStatus::Imported,
        by: None,
        date: None,
    }
}

fn sample_entry(id: &str, lemma: &str, class: &str, gender: Gender) -> EntryInput {
    EntryInput {
        id: id.to_owned(),
        lang: "gem-pro".to_owned(),
        lemma: lemma.to_owned(),
        pos: Pos::Noun,
        affix: None,
        gender: Some(FactInput {
            value: gender,
            source: wiktionary_source(lemma),
            review: imported_review(),
        }),
        class: Some(FactInput {
            value: class.to_owned(),
            source: wiktionary_source(lemma),
            review: imported_review(),
        }),
        stems: None,
        overrides: Vec::new(),
        senses: Vec::new(),
        name: None,
        wiktionary_forms: Vec::new(),
        rune_keys: Vec::new(),
        sources: vec![wiktionary_source(lemma)],
        review: imported_review(),
        forms: Vec::new(),
        etymology: EtymologyInput::default(),
    }
}

fn sample_pack_input() -> PackInput {
    PackInput {
        meta: PackMetaInput {
            data_version: "2026.12.21-1".to_owned(),
            languages: vec!["gem-pro".to_owned()],
            sources: vec![PackSource {
                id: "wiktionary-2026-10-01".to_owned(),
                name: "English Wiktionary via kaikki.org".to_owned(),
                licence: "CC BY-SA 4.0".to_owned(),
                url: "https://kaikki.org".to_owned(),
                attribution: "Wiktionary contributors (CC BY-SA 4.0)".to_owned(),
            }],
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: "Wurda Lexicon contributors (CC BY-SA 4.0)".to_owned(),
            builder_version: "0.1.0".to_owned(),
            alphabet_rule_pack: Some("elder-futhark-1.0".to_owned()),
            morphology_table_pack: Some("gem-pro-1.0".to_owned()),
            orthography_majors: BTreeMap::new(),
        },
        entries: vec![
            sample_entry("gem-pro/gastiz-1", "gastiz", "noun.i.m", Gender::Masc),
            sample_entry("gem-pro/hlewaz-1", "hlewaz", "noun.z.n", Gender::Neut),
        ],
        redirects: Vec::new(),
    }
}

fn sample_name_elements() -> NameElementsData {
    NameElementsData {
        format_version: 1,
        language: "gem-pro".to_owned(),
        dump_date: "2026-10-01".to_owned(),
        inscriptions_release: "2026.12.20-1".to_owned(),
        lemma_aliases: Vec::new(),
        first_elements: vec![FirstNameElement {
            entry_id: "gem-pro/hlewaz-1".to_owned(),
            lemma: "hlewaz".to_owned(),
            forms: vec![FirstElementForm {
                form: "hlewa".to_owned(),
                evidence: vec![NameEvidence::Inscription {
                    inscription: "dr-12".to_owned(),
                    token_index: 1,
                }],
            }],
            sources: vec![NameSource::Inscription {
                inscription: "dr-12".to_owned(),
            }],
            review: NameReview {
                status: ReviewStatus::Imported,
                by: None,
                date: None,
            },
        }],
        second_elements: vec![SecondNameElement {
            entry_id: "gem-pro/gastiz-1".to_owned(),
            lemma: "gastiz".to_owned(),
            ending_form: "gastiz".to_owned(),
            class: "noun.i.m".to_owned(),
            gender: Gender::Masc,
            female_ending: None,
            evidence: vec![NameEvidence::Inscription {
                inscription: "dr-12".to_owned(),
                token_index: 1,
            }],
            sources: vec![NameSource::Inscription {
                inscription: "dr-12".to_owned(),
            }],
            review: NameReview {
                status: ReviewStatus::Imported,
                by: None,
                date: None,
            },
        }],
        attested_names: vec![AttestedNameRecord {
            inscription_id: "dr-12".to_owned(),
            token_index: 1,
            agreed_form: "hlewagastiz".to_owned(),
            wiktionary_runic: "ᚺᛚᛖᚹᚨᚷᚨᛊᛏᛁᛉ".to_owned(),
            first_entry_id: "gem-pro/hlewaz-1".to_owned(),
            second_entry_id: "gem-pro/gastiz-1".to_owned(),
            wiktionary_entry_id: None,
            sources: vec![NameSource::Inscription {
                inscription: "dr-12".to_owned(),
            }],
            review: NameReview {
                status: ReviewStatus::Imported,
                by: None,
                date: None,
            },
        }],
        first_part_rules: Vec::new(),
        female_rules: Vec::new(),
    }
}

const SAMPLE_YAML: &str = r#"format_version: 1
language: "gem-pro"
dump_date: "2026-10-01"
source:
  name: "English Wiktionary via kaikki.org (wiktextract)"
  licence: "CC BY-SA 4.0"
  extract: "gem-pro-2026-10-01.jsonl.zst"
  inscriptions_release: "2026.12.20-1"
lemma_aliases: []
first_elements:
  - entry_id: "gem-pro/hlewaz-1"
    lemma: "hlewaz"
    forms:
      - form: "hlewa"
        evidence:
          - inscription: "dr-12"
            token_index: 1
    sources:
      - inscription: "dr-12"
    review:
      status: "imported"
second_elements:
  - entry_id: "gem-pro/gastiz-1"
    lemma: "gastiz"
    ending_form: "gastiz"
    class: "noun.i.m"
    gender: "Masc"
    female_ending: null
    evidence:
      - inscription: "dr-12"
        token_index: 1
    sources:
      - inscription: "dr-12"
    review:
      status: "imported"
attested_names:
  - inscription_id: "dr-12"
    token_index: 1
    agreed_form: "hlewagastiz"
    wiktionary_runic: "ᚺᛚᛖᚹᚨᚷᚨᛊᛏᛁᛉ"
    first_entry_id: "gem-pro/hlewaz-1"
    second_entry_id: "gem-pro/gastiz-1"
    wiktionary_entry_id: null
    sources:
      - inscription: "dr-12"
    review:
      status: "imported"
first_part_rules: []
female_rules: []
"#;

#[test]
fn pack_v2_0_has_no_name_elements_section() {
    let input = sample_pack_input();
    let bytes = PackWriter::write(&input).expect("write v2.0 pack");
    let pack = Pack::open(Arc::from(bytes)).expect("open v2.0 pack");
    pack.verify().expect("verify v2.0 pack");

    assert_eq!(pack.header().major, 2);
    assert_eq!(pack.header().minor, 0);
    assert_eq!(pack.header().section_count, 16);
    assert!(pack.name_elements_data().is_none());
}

#[test]
fn pack_v2_1_round_trips_name_elements_and_stays_v2_0_compatible() {
    let input = sample_pack_input();
    let data = sample_name_elements();
    let bytes = PackWriter::write_with_name_elements(&input, Some(&data)).expect("write v2.1 pack");

    // Simulate an older Format 2.0 reader that only knows sections 1..=16 and ignores section 17.
    let header = PackHeader::decode(&bytes).expect("decode header");
    assert_eq!(header.major, 2);
    assert_eq!(header.minor, 1);
    assert_eq!(header.section_count, 17);
    let table_end = HEADER_SIZE + header.section_count as usize * SECTION_ENTRY_SIZE;
    let mut seen_required = BTreeSet::new();
    let mut saw_17 = false;
    for i in 0..header.section_count as usize {
        let off = HEADER_SIZE + i * SECTION_ENTRY_SIZE;
        let entry = SectionEntry::decode(
            &bytes[off..off + SECTION_ENTRY_SIZE],
            table_end,
            bytes.len(),
        )
        .expect("decode section entry");
        let range = entry.byte_range().expect("section range");
        assert_eq!(Sha256::digest(&bytes[range]).as_slice(), &entry.sha256);
        if entry.kind_raw == SectionKind::NameElements.as_u32() {
            saw_17 = true;
        } else if let Some(kind) = entry.kind {
            seen_required.insert(kind);
        }
    }
    assert!(saw_17);
    assert_eq!(seen_required.len(), SectionKind::REQUIRED.len());

    let pack = Pack::open(Arc::from(bytes)).expect("open v2.1 pack");
    pack.verify().expect("verify v2.1 pack");
    assert_eq!(pack.name_elements_data(), Some(&data));
}

#[test]
fn yaml_loader_validates_and_rejects_invalid_inputs() {
    let dir = TempDir::new("yaml");
    let valid_path = dir.0.join("name-elements.yaml");
    fs::write(&valid_path, SAMPLE_YAML).expect("write yaml");

    let loaded = load_name_elements_file(&valid_path).expect("load valid yaml");
    let active: BTreeSet<String> = ["gem-pro/hlewaz-1", "gem-pro/gastiz-1"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    validate_name_elements(&loaded, "gem-pro", &active).expect("validate valid");

    // Unknown entry ID
    let smaller: BTreeSet<String> = ["gem-pro/hlewaz-1"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert!(validate_name_elements(&loaded, "gem-pro", &smaller).is_err());

    // Wrong language
    assert!(validate_name_elements(&loaded, "non", &active).is_err());

    // Bad format_version
    let mut bad_ver = loaded.clone();
    bad_ver.format_version = 2;
    assert!(validate_name_elements(&bad_ver, "gem-pro", &active).is_err());

    // Duplicate first element
    let mut dup = loaded.clone();
    dup.first_elements.push(dup.first_elements[0].clone());
    assert!(validate_name_elements(&dup, "gem-pro", &active).is_err());

    // YAML tag rejected
    let tag_path = dir.0.join("tag.yaml");
    fs::write(
        &tag_path,
        SAMPLE_YAML.replace("\"gem-pro\"", "!!str \"gem-pro\""),
    )
    .expect("write tag yaml");
    assert!(load_name_elements_file(&tag_path).is_err());

    // YAML anchor rejected
    let anchor_path = dir.0.join("anchor.yaml");
    fs::write(
        &anchor_path,
        SAMPLE_YAML.replace("\"gem-pro\"", "&lang \"gem-pro\""),
    )
    .expect("write anchor yaml");
    assert!(load_name_elements_file(&anchor_path).is_err());
}

#[test]
fn run_build_embeds_name_elements_and_indexes_section_11() {
    let dir = TempDir::new("build");
    let repo_root = dir.0.join("repo");
    fs::create_dir_all(repo_root.join("config")).expect("config dir");
    fs::create_dir_all(repo_root.join("ids")).expect("ids dir");
    fs::create_dir_all(repo_root.join("curated/gem-pro")).expect("curated dir");
    fs::create_dir_all(repo_root.join("sources")).expect("sources dir");
    fs::create_dir_all(repo_root.join("data/gem-pro")).expect("data dir");

    let jsonl = concat!(
        r#"{"word":"hlewaz","original_title":"Reconstruction:Proto-Germanic/hlewaz","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"n"}}],"forms":[{"form":"z-stem","tags":["class"]}],"senses":[{"glosses":["fame"]}]}"#,
        "\n",
        r#"{"word":"gastiz","original_title":"Reconstruction:Proto-Germanic/gastiz","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"m"}}],"forms":[{"form":"i-stem","tags":["class"]}],"senses":[{"glosses":["guest"]}]}"#,
        "\n"
    );
    let extract_path = dir.0.join("gem-pro-2026-10-01.jsonl.zst");
    let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), 3).expect("zstd enc");
    encoder.write_all(jsonl.as_bytes()).expect("write jsonl");
    let compressed = encoder.finish().expect("finish zstd");
    fs::write(&extract_path, &compressed).expect("write extract");

    let comp_sha = wurda_lexicon::sha256_hex(&compressed);
    let content_sha = wurda_lexicon::sha256_hex(jsonl.as_bytes());
    let config_toml = format!(
        r#"[source]
name = "English Wiktionary via kaikki.org"
dump_date = "2026-10-01"
extracted = "2026-10-30"
wiktextract_commit = "19f9a30"
extract = "gem-pro-2026-10-01.jsonl.zst"
extract_sha256 = "{comp_sha}"
extract_content_sha256 = "{content_sha}"

[release]
min_sdk = "0.1.0"
fail_on_unexplained_form_differences = false

[language.gem-pro]
pairings = ["gem-pro.elder-futhark"]
"#
    );
    fs::write(repo_root.join("config/build.toml"), config_toml).expect("write config");
    fs::write(
        repo_root.join("ids/gem-pro.tsv"),
        "id\tlemma\tpos\tpage\tetymology_number\tstate\tdate\n\
gem-pro/gastiz-1\tgastiz\tnoun\tReconstruction:Proto-Germanic/gastiz\t\tactive\t2026-10-01\n\
gem-pro/hlewaz-1\thlewaz\tnoun\tReconstruction:Proto-Germanic/hlewaz\t\tactive\t2026-10-01\n",
    )
    .expect("write ids");
    fs::write(repo_root.join("sources/works.yaml"), "works: {}\n").expect("write works");
    fs::write(repo_root.join("reviewers.yaml"), "reviewers: {}\n").expect("write reviewers");
    fs::write(
        repo_root.join("data/gem-pro/name-elements.yaml"),
        SAMPLE_YAML,
    )
    .expect("write name-elements");

    let out_dir = dir.0.join("out");
    let layout = DataRepoLayout::from_root(&repo_root, "gem-pro");
    let output = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2026.12.21-1",
        build_date: "2026-12-21",
        mode: BuildMode::Preview,
        repo: &layout,
        extract_path: &extract_path,
        output_dir: &out_dir,
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect("run_build");

    assert_eq!(output.manifest.packs[0].format, "2.1");
    let pack_bytes = fs::read(&output.pack_path).expect("read built pack");
    let pack = Pack::open(Arc::from(pack_bytes)).expect("open built pack");
    pack.verify().expect("verify built pack");
    assert_eq!(pack.header().minor, 1);
    assert_eq!(pack.meta().counts.entries, 2);
    let data = pack
        .name_elements_data()
        .expect("name_elements_data present");
    assert_eq!(data.first_elements.len(), 1);
    assert_eq!(data.second_elements.len(), 1);
    assert_eq!(data.attested_names.len(), 1);

    let first_ids: Vec<_> = pack
        .name_elements(Position::First)
        .into_iter()
        .map(|e| e.id)
        .collect();
    let second_ids: Vec<_> = pack
        .name_elements(Position::Second)
        .into_iter()
        .map(|e| e.id)
        .collect();
    assert_eq!(first_ids, vec!["gem-pro/hlewaz-1"]);
    assert_eq!(second_ids, vec!["gem-pro/gastiz-1"]);
}
