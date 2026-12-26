//! Full conformance vector generator and verifier for `wurda-lexicon` and `wurda-lexicon-builder`.
//!
//! Run normal verification (including byte-for-byte vector comparison):
//!   `cargo test -p wurda-lexicon-builder -p wurda-lexicon --test conformance_vectors --all-features`
//! Regenerate `tests/vectors/lexicon_conformance.json` from real deterministic outputs:
//!   `cargo test -p wurda-lexicon-builder --test conformance_vectors --all-features -- --ignored regenerate_lexicon_conformance_vectors`

use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use wurda_alphabet::{Alphabet, WriteRequest};
use wurda_lexicon::{
    AffixKind, EntryForms, EntryRecord, EntryRef, EtymologyRelation, EtymologyStep, EtymologyWalk,
    Fact, FormHit, FormOrigin, FormOverride, FormRow, Gender, Gloss, HitKind, MatchKind, NameData,
    NameKind, Pack, PackSource, Pos, Position, RedirectRecord, RedirectTarget, ReleasePublicKey,
    Resolution, ResolvedDescendant, ResolvedEtymologyLink, ResolvedReview, ResolvedSource,
    ReviewStatus, SearchHit, SearchMode, SearchQuery, SearchResults, Sense, VerifiedManifest,
    WiktionaryForm, sha256_hex,
};
use wurda_lexicon_builder::{
    DescendantInput, EntryInput, EtymologyInput, EtymologyLinkInput, FormInput, GlossInput, IdMap,
    ImportConfig, NameInput, PackInput, PackMetaInput, PackWriter, ReviewInput, SenseInput,
    SourceInput, import_jsonl,
};

const REAL_SAMPLE_JSONL: &str = include_str!("../../../tests/vectors/fixture/gem-pro-sample.jsonl");
const STORED_CONFORMANCE_JSON: &str =
    include_str!("../../../tests/vectors/lexicon_conformance.json");

#[cfg(feature = "test-signing")]
const DETERMINISTIC_TEST_SEED: [u8; 32] = [0x42; 32];
#[cfg(feature = "test-signing")]
const DETERMINISTIC_TEST_KEY_ID: [u8; 8] = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConformanceDoc {
    format_version: u32,
    fold_cases: Vec<FoldCase>,
    manifest_cases: ManifestCases,
    real_pack: PackSummary,
    synthetic_pack: PackSummary,
    real_entries: Vec<CanonicalEntryBundle>,
    synthetic_entries: Vec<CanonicalEntryBundle>,
    resolve_cases: Vec<CanonicalResolveCase>,
    lookup_cases: Vec<CanonicalLookupCase>,
    by_lemma_cases: Vec<CanonicalByLemmaCase>,
    by_form_cases: Vec<CanonicalFormHitCase>,
    by_rune_key_cases: Vec<CanonicalFormHitCase>,
    name_elements_cases: Vec<CanonicalNameElementsCase>,
    search_cases: Vec<CanonicalSearchCase>,
    search_error_cases: Vec<CanonicalSearchErrorCase>,
    etymology_cases: Vec<CanonicalEtymologyCase>,
    manifest_signing: CanonicalManifestSigning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FoldCase {
    input: String,
    expected: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestCases {
    minisign_vector_trusted_comment: String,
    minisign_legacy_error_code: String,
    data_version_ordered: Vec<String>,
    invalid_data_versions: Vec<String>,
    incompatible_sdk_error_code: String,
    invalid_manifest_error_code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PackSummary {
    data_version: String,
    languages: Vec<String>,
    entry_count: u32,
    byte_len: usize,
    sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalEntryBundle {
    entry: CanonicalEntry,
    forms: Vec<CanonicalFormRow>,
    etymology: CanonicalEtymology,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalEntry {
    id: String,
    lang: String,
    lemma: String,
    pos: String,
    affix: Option<String>,
    gender: Option<CanonicalFact<String>>,
    class: Option<CanonicalFact<String>>,
    stems: Option<CanonicalFact<Vec<String>>>,
    overrides: Vec<CanonicalFormOverride>,
    senses: Vec<CanonicalSense>,
    name: Option<CanonicalNameData>,
    wiktionary_forms: Vec<CanonicalWiktionaryForm>,
    rune_keys: Vec<String>,
    sources: Vec<CanonicalSource>,
    review: CanonicalReview,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalFact<T> {
    value: T,
    source: CanonicalSource,
    review: CanonicalReview,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum CanonicalSource {
    Wiktionary {
        page: String,
        url: String,
        dump_date: String,
    },
    Work {
        work: String,
        locator: String,
    },
    Inscription {
        inscription: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalReview {
    status: String,
    by: Option<String>,
    date: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalFormOverride {
    kind: String,
    slot: String,
    form: Option<String>,
    source: CanonicalSource,
    review: CanonicalReview,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalSense {
    id: String,
    glosses: Vec<CanonicalGloss>,
    tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalGloss {
    lang: String,
    text: String,
    source: CanonicalSource,
    review: CanonicalReview,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalNameData {
    kind: String,
    positions: Vec<String>,
    compounding_stem: Option<String>,
    gender: Option<String>,
    sources: Vec<CanonicalSource>,
    review: CanonicalReview,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalWiktionaryForm {
    slot: String,
    form: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalFormRow {
    slot: String,
    form: String,
    origin: String,
    rune_keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalEtymology {
    text: Option<String>,
    links: Vec<CanonicalEtymologyLink>,
    descendants: Vec<CanonicalDescendant>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalEtymologyLink {
    relation: String,
    lang: String,
    term: Option<String>,
    gloss: Option<String>,
    target_id: Option<String>,
    source: CanonicalSource,
    review: CanonicalReview,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalDescendant {
    lang: String,
    term: String,
    target_id: Option<String>,
    uncertain: bool,
    source: CanonicalSource,
    review: CanonicalReview,
    children: Vec<CanonicalDescendant>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalResolveCase {
    id: String,
    resolution: CanonicalResolution,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[serde(tag = "state", rename_all = "snake_case")]
enum CanonicalResolution {
    Found { entry_index: u32 },
    Redirected { to: String },
    Retired,
    NotFound,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalLookupCase {
    pack: String,
    id: String,
    outcome: CanonicalLookupOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[serde(tag = "status", rename_all = "snake_case")]
enum CanonicalLookupOutcome {
    Entry { entry: Box<CanonicalEntry> },
    Error { code: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalEntryRef {
    id: String,
    lang: String,
    lemma: String,
    pos: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalByLemmaCase {
    query: String,
    entries: Vec<CanonicalEntryRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalFormHit {
    entry: CanonicalEntryRef,
    form: String,
    kind: CanonicalHitKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[serde(tag = "type", rename_all = "snake_case")]
enum CanonicalHitKind {
    Lemma,
    Form { slot: String, origin: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalFormHitCase {
    query: String,
    hits: Vec<CanonicalFormHit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalNameElementsCase {
    position: String,
    entries: Vec<CanonicalEntryRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalSearchCase {
    query: String,
    mode: String,
    language: Option<String>,
    limit: u16,
    typos: bool,
    result: CanonicalSearchResults,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalSearchResults {
    hits: Vec<CanonicalSearchHit>,
    truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalSearchHit {
    entry: CanonicalEntryRef,
    matched: CanonicalMatchKind,
    score: u32,
    gloss_preview: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum CanonicalMatchKind {
    Headword,
    HeadwordVariant,
    HeadwordPrefix,
    HeadwordTypo { edits: u8 },
    Gloss { sense: String },
    Form { slot: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalSearchErrorCase {
    query_repeat_char: String,
    repeat_len: usize,
    error_code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalEtymologyCase {
    pack: String,
    id: String,
    max_depth: u8,
    walk: CanonicalEtymologyWalk,
    bounded_limit: usize,
    bounded: CanonicalBoundedDescendants,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalEtymologyWalk {
    root: CanonicalEntryRef,
    steps: Vec<CanonicalEtymologyStep>,
    cognates: Vec<CanonicalEtymologyLink>,
    descendants: Vec<CanonicalDescendant>,
    truncated: bool,
    cycle_detected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalEtymologyStep {
    entry: CanonicalEntryRef,
    depth: u8,
    via_relation: Option<String>,
    text: Option<String>,
    links: Vec<CanonicalEtymologyLink>,
    descendants: Vec<CanonicalDescendant>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalBoundedDescendants {
    roots: Vec<CanonicalDescendant>,
    truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CanonicalManifestSigning {
    public_key: String,
    manifest_json: String,
    manifest_sha256: String,
    manifest_signature: String,
    pack_signature: String,
    verified_data_version: String,
    verified_next_key: Option<String>,
    verified_pack_name: String,
    verified_pack_entry_count: u32,
    tamper_error_code: String,
}

fn map_wikt_noun_slot(raw_slot: &str) -> Option<&'static str> {
    match raw_slot {
        "nominative.singular" => Some("Case=Nom|Number=Sing"),
        "nominative.plural" => Some("Case=Nom|Number=Plur"),
        "singular.vocative" => Some("Case=Voc|Number=Sing"),
        "plural.vocative" => Some("Case=Voc|Number=Plur"),
        "accusative.singular" => Some("Case=Acc|Number=Sing"),
        "accusative.plural" => Some("Case=Acc|Number=Plur"),
        "genitive.singular" => Some("Case=Gen|Number=Sing"),
        "genitive.plural" => Some("Case=Gen|Number=Plur"),
        "dative.singular" => Some("Case=Dat|Number=Sing"),
        "dative.plural" => Some("Case=Dat|Number=Plur"),
        "instrumental.singular" => Some("Case=Ins|Number=Sing"),
        "instrumental.plural" => Some("Case=Ins|Number=Plur"),
        _ => None,
    }
}

fn strip_separators(translit: &str) -> String {
    translit
        .chars()
        .filter(|c| !matches!(c, ' ' | ':' | '·' | '᛫' | '᛬' | '᛭'))
        .collect()
}

fn spell_rune_keys(alphabet: &Alphabet, text: &str, pairing_id: &str) -> Vec<String> {
    let rendering = alphabet
        .write(&WriteRequest::new(text, pairing_id))
        .expect("alphabet writes Proto-Germanic form cleanly");
    let ortho_id = &rendering.pairing.orthography.id;
    let ortho_major = rendering
        .pairing
        .orthography
        .version
        .split('.')
        .next()
        .unwrap_or("1");
    let mut keys = Vec::with_capacity(1 + rendering.alternatives.len());
    keys.push(format!(
        "{ortho_id}@{ortho_major}:{}",
        strip_separators(&rendering.transliteration)
    ));
    for alt in &rendering.alternatives {
        keys.push(format!(
            "{ortho_id}@{ortho_major}:{}",
            strip_separators(&alt.transliteration)
        ));
    }
    keys
}

fn build_real_fixture_pack_bytes() -> Vec<u8> {
    let report = import_jsonl(
        Cursor::new(REAL_SAMPLE_JSONL.as_bytes()),
        &ImportConfig {
            dump_date: "2026-10-01".to_owned(),
            lang_code: "gem-pro".to_owned(),
        },
    )
    .expect("import verbatim gem-pro sample");
    assert!(report.unmapped.is_empty(), "all 10 verbatim records import");
    let mut imported = report.imported;

    let mut id_map = IdMap::default();
    let id_report = id_map
        .assign_ids(&mut imported, "gem-pro", "2026-10-01")
        .expect("assign deterministic stable IDs");
    assert!(id_report.unmatched.is_empty());
    assert!(id_report.ambiguous_records.is_empty());

    let mut entries: Vec<EntryInput> = imported.into_iter().map(|i| i.entry).collect();
    let exact_index: BTreeMap<String, Vec<String>> = {
        let mut idx: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for e in &entries {
            let key: String = e.lemma.trim_start_matches('*').nfc().collect();
            idx.entry(key).or_default().push(e.id.clone());
        }
        idx
    };

    let alphabet = Alphabet::builtin();
    let pairing = "gem-pro.elder-futhark";
    let ortho_major: u16 = alphabet
        .orthography_profiles()
        .iter()
        .find(|p| p.id == "elder-futhark.early")
        .and_then(|p| p.version.split('.').next()?.parse().ok())
        .unwrap_or(1);

    for entry in &mut entries {
        let mut lemma_keys = BTreeSet::new();
        for k in spell_rune_keys(alphabet, &entry.lemma, pairing) {
            lemma_keys.insert(k);
        }
        entry.rune_keys = lemma_keys.into_iter().collect();

        let mut forms_by_slot: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
        for wf in &entry.wiktionary_forms {
            let trimmed = wf.form.trim();
            if trimmed.starts_with('-') || trimmed.is_empty() {
                continue;
            }
            if let Some(ud_slot) = map_wikt_noun_slot(&wf.slot) {
                let norm: String = trimmed.trim_start_matches('*').nfc().collect();
                let mut fkeys = BTreeSet::new();
                for k in spell_rune_keys(alphabet, &norm, pairing) {
                    fkeys.insert(k);
                }
                forms_by_slot
                    .entry((ud_slot.to_owned(), norm))
                    .or_default()
                    .extend(fkeys);
            }
        }
        entry.forms = forms_by_slot
            .into_iter()
            .map(|((slot, form), keys)| FormInput {
                slot,
                form,
                origin: FormOrigin::Wiktionary,
                rune_keys: keys.into_iter().collect(),
            })
            .collect();

        for link in &mut entry.etymology.links {
            if link.target_id.is_none()
                && link.lang == "gem-pro"
                && let Some(term) = &link.term
            {
                let norm: String = term.trim_start_matches('*').nfc().collect();
                if let Some(ids) = exact_index.get(&norm)
                    && ids.len() == 1
                    && ids[0] != entry.id
                {
                    link.target_id = Some(ids[0].clone());
                }
            }
        }
    }

    let input = PackInput {
        meta: PackMetaInput {
            data_version: "2026.10.01-1".to_owned(),
            languages: vec!["gem-pro".to_owned()],
            sources: vec![PackSource {
                id: "enwiktionary-2026-10-01".to_owned(),
                name: "English Wiktionary via kaikki.org (wiktextract)".to_owned(),
                licence: "CC BY-SA 4.0".to_owned(),
                url: "https://kaikki.org/dictionary/raw-wiktextract-data.jsonl.gz".to_owned(),
                attribution: "English Wiktionary contributors via kaikki.org (wiktextract; Tatu Ylonen, LREC 2022), CC BY-SA 4.0".to_owned(),
            }],
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: "English Wiktionary contributors via kaikki.org (wiktextract; Tatu Ylonen, LREC 2022), CC BY-SA 4.0".to_owned(),
            builder_version: "conformance-fixture-1".to_owned(),
            alphabet_rule_pack: Some(alphabet.rule_pack_version().to_owned()),
            morphology_table_pack: None,
            orthography_majors: BTreeMap::from([("elder-futhark.early".to_owned(), ortho_major)]),
        },
        entries,
        redirects: Vec::new(),
    };

    let bytes = PackWriter::write(&input).expect("write deterministic real fixture pack");
    let second = PackWriter::write(&input).expect("determinism check");
    assert_eq!(bytes, second, "real fixture pack must be byte-identical");
    bytes
}

fn synth_source(locator: &str) -> SourceInput {
    SourceInput::Work {
        work: "synthetic-test-work".to_owned(),
        locator: locator.to_owned(),
    }
}

fn synth_review() -> ReviewInput {
    ReviewInput {
        status: ReviewStatus::Reviewed,
        by: Some("fixture-test-reviewer".to_owned()),
        date: Some("2026-01-01".to_owned()),
    }
}

fn build_synthetic_fixture_pack_bytes() -> Vec<u8> {
    let synth_word = EntryInput {
        id: "test/synth-word-1".to_owned(),
        lang: "gem-pro".to_owned(),
        lemma: "synthword".to_owned(),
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
                text: "synthetic test word".to_owned(),
                source: synth_source("fixture-1"),
                review: synth_review(),
            }],
            tags: Vec::new(),
        }],
        name: None,
        wiktionary_forms: Vec::new(),
        rune_keys: Vec::new(),
        sources: vec![synth_source("fixture-1")],
        review: synth_review(),
        forms: vec![FormInput {
            slot: "Case=Gen|Number=Sing".to_owned(),
            form: "synthwordas".to_owned(),
            origin: FormOrigin::Curated,
            rune_keys: Vec::new(),
        }],
        etymology: EtymologyInput {
            text: Some("Synthetic etymology note.".to_owned()),
            links: vec![
                EtymologyLinkInput {
                    relation: EtymologyRelation::Inherited,
                    lang: "ine-pro".to_owned(),
                    term: Some("*synthroot".to_owned()),
                    gloss: Some("synthetic root".to_owned()),
                    target_id: Some("test/synth-root-1".to_owned()),
                    source: synth_source("fixture-2"),
                    review: synth_review(),
                },
                EtymologyLinkInput {
                    relation: EtymologyRelation::Cognate,
                    lang: "art-x-synth".to_owned(),
                    term: Some("synthcog".to_owned()),
                    gloss: Some("synthetic cognate".to_owned()),
                    target_id: None,
                    source: synth_source("fixture-3"),
                    review: synth_review(),
                },
            ],
            descendants: vec![DescendantInput {
                lang: "art-x-child".to_owned(),
                term: "synthchild".to_owned(),
                roman: None,
                target_id: Some("test/synth-name-elem-1".to_owned()),
                uncertain: true,
                source: synth_source("fixture-4"),
                review: synth_review(),
                children: vec![DescendantInput {
                    lang: "art-x-grand".to_owned(),
                    term: "synthgrand".to_owned(),
                    roman: None,
                    target_id: None,
                    uncertain: false,
                    source: synth_source("fixture-5"),
                    review: synth_review(),
                    children: Vec::new(),
                }],
            }],
        },
    };

    let synth_root = EntryInput {
        id: "test/synth-root-1".to_owned(),
        lang: "gem-pro".to_owned(),
        lemma: "synthroot".to_owned(),
        pos: Pos::X,
        affix: Some(AffixKind::Prefix),
        gender: None,
        class: None,
        stems: None,
        overrides: Vec::new(),
        senses: vec![SenseInput {
            id: "s1".to_owned(),
            glosses: vec![GlossInput {
                lang: "en".to_owned(),
                text: "synthetic root prefix".to_owned(),
                source: synth_source("fixture-2"),
                review: synth_review(),
            }],
            tags: Vec::new(),
        }],
        name: None,
        wiktionary_forms: Vec::new(),
        rune_keys: Vec::new(),
        sources: vec![synth_source("fixture-2")],
        review: synth_review(),
        forms: Vec::new(),
        etymology: EtymologyInput {
            text: Some("Intentional synthetic cycle back-edge.".to_owned()),
            links: vec![EtymologyLinkInput {
                relation: EtymologyRelation::Derived,
                lang: "gem-pro".to_owned(),
                term: Some("synthword".to_owned()),
                gloss: None,
                target_id: Some("test/synth-word-1".to_owned()),
                source: synth_source("fixture-2"),
                review: synth_review(),
            }],
            descendants: Vec::new(),
        },
    };

    let synth_name = EntryInput {
        id: "test/synth-name-elem-1".to_owned(),
        lang: "gem-pro".to_owned(),
        lemma: "synthname".to_owned(),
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
                text: "synthetic name element".to_owned(),
                source: synth_source("fixture-6"),
                review: synth_review(),
            }],
            tags: Vec::new(),
        }],
        name: Some(NameInput {
            kind: NameKind::Element,
            positions: vec![Position::First, Position::Second],
            compounding_stem: Some("synth-".to_owned()),
            gender: Some(Gender::Masc),
            sources: vec![synth_source("fixture-6")],
            review: synth_review(),
        }),
        wiktionary_forms: Vec::new(),
        rune_keys: Vec::new(),
        sources: vec![synth_source("fixture-6")],
        review: synth_review(),
        forms: Vec::new(),
        etymology: EtymologyInput::default(),
    };

    let input = PackInput {
        meta: PackMetaInput {
            data_version: "2026.10.01-1".to_owned(),
            languages: vec!["gem-pro".to_owned()],
            sources: vec![PackSource {
                id: "synthetic-test-source".to_owned(),
                name: "Synthetic Test Fixture".to_owned(),
                licence: "CC0-1.0".to_owned(),
                url: "https://example.invalid/synthetic-test".to_owned(),
                attribution: "Wurda synthetic test fixture".to_owned(),
            }],
            licence: "CC0-1.0".to_owned(),
            attribution: "Wurda synthetic test fixture".to_owned(),
            builder_version: "conformance-fixture-1".to_owned(),
            alphabet_rule_pack: None,
            morphology_table_pack: None,
            orthography_majors: BTreeMap::new(),
        },
        entries: vec![synth_name, synth_root, synth_word],
        redirects: vec![
            RedirectRecord {
                old_id: "test/synth-cycle-a-1".to_owned(),
                target: RedirectTarget::Redirect("test/synth-cycle-b-1".to_owned()),
            },
            RedirectRecord {
                old_id: "test/synth-cycle-b-1".to_owned(),
                target: RedirectTarget::Redirect("test/synth-cycle-a-1".to_owned()),
            },
            RedirectRecord {
                old_id: "test/synth-redirect-1".to_owned(),
                target: RedirectTarget::Redirect("test/synth-redirect-2".to_owned()),
            },
            RedirectRecord {
                old_id: "test/synth-redirect-2".to_owned(),
                target: RedirectTarget::Redirect("test/synth-word-1".to_owned()),
            },
            RedirectRecord {
                old_id: "test/synth-retired-1".to_owned(),
                target: RedirectTarget::Retired,
            },
        ],
    };

    let bytes = PackWriter::write(&input).expect("write deterministic synthetic pack");
    let second = PackWriter::write(&input).expect("determinism check");
    assert_eq!(bytes, second, "synthetic pack must be byte-identical");
    bytes
}

fn fmt_pos(pos: Pos) -> String {
    format!("{pos:?}")
}

fn fmt_gender(g: Gender) -> String {
    format!("{g:?}")
}

fn fmt_status(s: ReviewStatus) -> String {
    format!("{s:?}")
}

fn fmt_origin(o: FormOrigin) -> String {
    format!("{o:?}")
}

fn fmt_relation(r: EtymologyRelation) -> String {
    format!("{r:?}")
}

fn canonical_source(src: &ResolvedSource) -> CanonicalSource {
    match src {
        ResolvedSource::Wiktionary {
            page,
            url,
            dump_date,
        } => CanonicalSource::Wiktionary {
            page: page.clone(),
            url: url.clone(),
            dump_date: dump_date.clone(),
        },
        ResolvedSource::Work { work, locator } => CanonicalSource::Work {
            work: work.clone(),
            locator: locator.clone(),
        },
        ResolvedSource::Inscription { inscription } => CanonicalSource::Inscription {
            inscription: inscription.clone(),
        },
    }
}

fn canonical_review(rev: &ResolvedReview) -> CanonicalReview {
    let ResolvedReview { status, by, date } = rev;
    CanonicalReview {
        status: fmt_status(*status),
        by: by.clone(),
        date: date.clone(),
    }
}

fn canonical_entry_ref(r: &EntryRef) -> CanonicalEntryRef {
    let EntryRef {
        id,
        lang,
        lemma,
        pos,
    } = r;
    CanonicalEntryRef {
        id: id.clone(),
        lang: lang.clone(),
        lemma: lemma.clone(),
        pos: fmt_pos(*pos),
    }
}

fn canonical_form_hit(hit: &FormHit) -> CanonicalFormHit {
    let FormHit { entry, form, kind } = hit;
    CanonicalFormHit {
        entry: canonical_entry_ref(entry),
        form: form.clone(),
        kind: match kind {
            HitKind::Lemma => CanonicalHitKind::Lemma,
            HitKind::Form { slot, origin } => CanonicalHitKind::Form {
                slot: slot.clone(),
                origin: fmt_origin(*origin),
            },
        },
    }
}

fn canonical_entry(pack: &Pack, entry_id: &str) -> CanonicalEntry {
    let view = pack.entry(entry_id).expect("entry exists");
    let EntryRecord {
        id,
        lang,
        lemma,
        pos,
        affix,
        gender,
        class,
        stems,
        overrides,
        senses,
        name,
        wiktionary_forms,
        rune_keys,
        sources,
        review,
    } = view.to_owned().expect("owned entry record");
    let resolve_src = |s: wurda_lexicon::SourceId| {
        canonical_source(&pack.resolve_source_id(s).expect("resolve source"))
    };
    let resolve_rev = |r: wurda_lexicon::ReviewId| {
        canonical_review(&pack.resolve_review_id(r).expect("resolve review"))
    };
    let pstr = |id: wurda_lexicon::StringId| pack.string(id).expect("string");

    CanonicalEntry {
        id: pstr(id),
        lang: pstr(lang),
        lemma: pstr(lemma),
        pos: fmt_pos(pos),
        affix: affix.map(|a| format!("{a:?}")),
        gender: gender.map(
            |Fact {
                 value,
                 source,
                 review,
             }| CanonicalFact {
                value: fmt_gender(value),
                source: resolve_src(source),
                review: resolve_rev(review),
            },
        ),
        class: class.map(
            |Fact {
                 value,
                 source,
                 review,
             }| CanonicalFact {
                value: pstr(value),
                source: resolve_src(source),
                review: resolve_rev(review),
            },
        ),
        stems: stems.map(
            |Fact {
                 value,
                 source,
                 review,
             }| CanonicalFact {
                value: value.into_iter().map(pstr).collect(),
                source: resolve_src(source),
                review: resolve_rev(review),
            },
        ),
        overrides: overrides
            .into_iter()
            .map(
                |FormOverride {
                     kind,
                     slot,
                     form,
                     source,
                     review,
                 }| CanonicalFormOverride {
                    kind: format!("{kind:?}"),
                    slot: pstr(slot),
                    form: form.map(pstr),
                    source: resolve_src(source),
                    review: resolve_rev(review),
                },
            )
            .collect(),
        senses: senses
            .into_iter()
            .map(|Sense { id, glosses, tags }| CanonicalSense {
                id: pstr(id),
                glosses: glosses
                    .into_iter()
                    .map(
                        |Gloss {
                             lang,
                             text,
                             source,
                             review,
                         }| CanonicalGloss {
                            lang: pstr(lang),
                            text: pstr(text),
                            source: resolve_src(source),
                            review: resolve_rev(review),
                        },
                    )
                    .collect(),
                tags: tags.into_iter().map(pstr).collect(),
            })
            .collect(),
        name: name.map(
            |NameData {
                 kind,
                 positions,
                 compounding_stem,
                 gender,
                 sources,
                 review,
             }| CanonicalNameData {
                kind: format!("{kind:?}"),
                positions: positions.into_iter().map(|p| format!("{p:?}")).collect(),
                compounding_stem: compounding_stem.map(pstr),
                gender: gender.map(fmt_gender),
                sources: sources.into_iter().map(resolve_src).collect(),
                review: resolve_rev(review),
            },
        ),
        wiktionary_forms: wiktionary_forms
            .into_iter()
            .map(|WiktionaryForm { slot, form }| CanonicalWiktionaryForm {
                slot: pstr(slot),
                form: pstr(form),
            })
            .collect(),
        rune_keys: rune_keys
            .into_iter()
            .map(|rk| pack.resolve_rune_key(rk).expect("resolve rune key"))
            .collect(),
        sources: sources.into_iter().map(resolve_src).collect(),
        review: resolve_rev(review),
    }
}

fn canonical_descendant(d: &ResolvedDescendant) -> CanonicalDescendant {
    let ResolvedDescendant {
        lang,
        term,
        roman: _,
        target_id,
        uncertain,
        source,
        review,
        children,
    } = d;
    CanonicalDescendant {
        lang: lang.clone(),
        term: term.clone(),
        target_id: target_id.clone(),
        uncertain: *uncertain,
        source: canonical_source(source),
        review: canonical_review(review),
        children: children.iter().map(canonical_descendant).collect(),
    }
}

fn canonical_link(l: &ResolvedEtymologyLink) -> CanonicalEtymologyLink {
    let ResolvedEtymologyLink {
        relation,
        lang,
        term,
        gloss,
        target_id,
        source,
        review,
    } = l;
    CanonicalEtymologyLink {
        relation: fmt_relation(*relation),
        lang: lang.clone(),
        term: term.clone(),
        gloss: gloss.clone(),
        target_id: target_id.clone(),
        source: canonical_source(source),
        review: canonical_review(review),
    }
}

fn canonical_entry_bundle(pack: &Pack, id: &str) -> CanonicalEntryBundle {
    let entry = canonical_entry(pack, id);
    let forms_view = pack.forms(id).expect("forms view");
    let EntryForms { rows } = forms_view.to_owned().expect("owned forms");
    let forms = rows
        .into_iter()
        .map(
            |FormRow {
                 slot,
                 form,
                 origin,
                 rune_keys,
             }| CanonicalFormRow {
                slot: pack.string(slot).expect("slot string"),
                form: pack.string(form).expect("form string"),
                origin: fmt_origin(origin),
                rune_keys: rune_keys
                    .into_iter()
                    .map(|rk| pack.resolve_rune_key(rk).expect("resolve form rune key"))
                    .collect(),
            },
        )
        .collect();

    let etym_view = pack.etymology(id).expect("etymology view");
    let text = etym_view
        .etymology()
        .text
        .map(|t| pack.string(t).expect("etym text"));
    let links = etym_view
        .resolved_links()
        .expect("resolved links")
        .iter()
        .map(canonical_link)
        .collect();
    let descendants = etym_view
        .descendants_tree()
        .expect("descendants tree")
        .iter()
        .map(canonical_descendant)
        .collect();

    CanonicalEntryBundle {
        entry,
        forms,
        etymology: CanonicalEtymology {
            text,
            links,
            descendants,
        },
    }
}

fn canonical_walk(walk: &EtymologyWalk) -> CanonicalEtymologyWalk {
    let EtymologyWalk {
        root,
        steps,
        cognates,
        descendants,
        truncated,
        cycle_detected,
    } = walk;
    CanonicalEtymologyWalk {
        root: canonical_entry_ref(root),
        steps: steps
            .iter()
            .map(
                |EtymologyStep {
                     entry,
                     depth,
                     via_relation,
                     text,
                     links,
                     descendants,
                 }| CanonicalEtymologyStep {
                    entry: canonical_entry_ref(entry),
                    depth: *depth,
                    via_relation: via_relation.map(fmt_relation),
                    text: text.clone(),
                    links: links.iter().map(canonical_link).collect(),
                    descendants: descendants.iter().map(canonical_descendant).collect(),
                },
            )
            .collect(),
        cognates: cognates.iter().map(canonical_link).collect(),
        descendants: descendants.iter().map(canonical_descendant).collect(),
        truncated: *truncated,
        cycle_detected: *cycle_detected,
    }
}

fn canonical_search_results(res: &SearchResults) -> CanonicalSearchResults {
    let SearchResults { hits, truncated } = res;
    CanonicalSearchResults {
        hits: hits
            .iter()
            .map(
                |SearchHit {
                     entry,
                     matched,
                     score,
                     gloss_preview,
                 }| CanonicalSearchHit {
                    entry: canonical_entry_ref(entry),
                    matched: match matched {
                        MatchKind::Headword => CanonicalMatchKind::Headword,
                        MatchKind::HeadwordVariant => CanonicalMatchKind::HeadwordVariant,
                        MatchKind::HeadwordPrefix => CanonicalMatchKind::HeadwordPrefix,
                        MatchKind::HeadwordTypo(n) => {
                            CanonicalMatchKind::HeadwordTypo { edits: *n }
                        }
                        MatchKind::Gloss { sense } => CanonicalMatchKind::Gloss {
                            sense: sense.clone(),
                        },
                        MatchKind::Form { slot } => CanonicalMatchKind::Form { slot: slot.clone() },
                    },
                    score: *score,
                    gloss_preview: gloss_preview.clone(),
                },
            )
            .collect(),
        truncated: *truncated,
    }
}

fn parse_mode(mode: &str) -> SearchMode {
    match mode {
        "Auto" => SearchMode::Auto,
        "Headword" => SearchMode::Headword,
        "Gloss" => SearchMode::Gloss,
        other => panic!("unsupported SearchMode: {other}"),
    }
}

fn build_manifest_signing_vector(
    real_pack_bytes: &[u8],
    stored: Option<&CanonicalManifestSigning>,
) -> CanonicalManifestSigning {
    #[cfg(feature = "test-signing")]
    {
        let _ = stored;
        use wurda_lexicon::ReleaseManifest;
        use wurda_lexicon_builder::{MinisignKeyPair, build_manifest_pack, sign_manifest};

        let kp = MinisignKeyPair::from_seed(DETERMINISTIC_TEST_SEED, DETERMINISTIC_TEST_KEY_ID);
        let public_key = kp.public_key_base64();
        let pub_verifier = ReleasePublicKey::parse(&public_key).expect("parse test pub key");

        let pack_entry = build_manifest_pack(
            "lexicon-gem-pro",
            "gem-pro",
            "https://github.com/andskur/wurda-lexicon-data/releases/download/2026.10.01-1/wurda-lexicon-gem-pro-2026.10.01-1.wpk",
            real_pack_bytes,
            "wurda-lexicon-gem-pro-2026.10.01-1.wpk.minisig",
        );
        let pack_signature = kp
            .sign_bytes(
                real_pack_bytes,
                "wurda-test-key-do-not-trust",
                "conformance-pack",
            )
            .expect("sign pack deterministically");
        let manifest = ReleaseManifest::new("2026.10.01-1", "0.1.0", vec![pack_entry]);
        let (manifest_json_bytes, manifest_signature) = sign_manifest(
            &manifest,
            &kp,
            "wurda-test-key-do-not-trust",
            "conformance-manifest",
        )
        .expect("sign manifest deterministically");
        let manifest_sha256 = sha256_hex(&manifest_json_bytes);
        let manifest_json = String::from_utf8(manifest_json_bytes.clone()).expect("utf8 manifest");

        let verified = VerifiedManifest::verify_and_parse(
            &manifest_json_bytes,
            &manifest_signature,
            &pub_verifier,
            "0.1.0",
        )
        .expect("verify manifest");
        let verified_pack = verified
            .verify_pack("lexicon-gem-pro", real_pack_bytes, &pack_signature)
            .expect("verify pack");

        let mut tampered = real_pack_bytes.to_vec();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        let tamper_err = verified
            .verify_pack("lexicon-gem-pro", &tampered, &pack_signature)
            .expect_err("tampered pack must error");

        CanonicalManifestSigning {
            public_key,
            manifest_json,
            manifest_sha256,
            manifest_signature,
            pack_signature,
            verified_data_version: verified.data_version().to_string(),
            verified_next_key: verified.next_key().map(str::to_owned),
            verified_pack_name: "lexicon-gem-pro".to_owned(),
            verified_pack_entry_count: verified_pack.entry_count(),
            tamper_error_code: tamper_err.code().to_owned(),
        }
    }

    #[cfg(not(feature = "test-signing"))]
    {
        let exp = stored.expect("lexicon_conformance.json must supply manifest_signing when test-signing feature is disabled");
        let pub_verifier = ReleasePublicKey::parse(&exp.public_key).expect("parse stored pub key");
        let manifest_bytes = exp.manifest_json.as_bytes();
        let manifest_sha256 = sha256_hex(manifest_bytes);
        let verified = VerifiedManifest::verify_and_parse(
            manifest_bytes,
            &exp.manifest_signature,
            &pub_verifier,
            "0.1.0",
        )
        .expect("verify stored manifest");
        let verified_pack = verified
            .verify_pack(
                &exp.verified_pack_name,
                real_pack_bytes,
                &exp.pack_signature,
            )
            .expect("verify pack against stored manifest");

        let mut tampered = real_pack_bytes.to_vec();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        let tamper_err = verified
            .verify_pack(&exp.verified_pack_name, &tampered, &exp.pack_signature)
            .expect_err("tampered pack must error");

        CanonicalManifestSigning {
            public_key: exp.public_key.clone(),
            manifest_json: exp.manifest_json.clone(),
            manifest_sha256,
            manifest_signature: exp.manifest_signature.clone(),
            pack_signature: exp.pack_signature.clone(),
            verified_data_version: verified.data_version().to_string(),
            verified_next_key: verified.next_key().map(str::to_owned),
            verified_pack_name: exp.verified_pack_name.clone(),
            verified_pack_entry_count: verified_pack.entry_count(),
            tamper_error_code: tamper_err.code().to_owned(),
        }
    }
}

fn generate_conformance_doc(stored: Option<&ConformanceDoc>) -> ConformanceDoc {
    let real_bytes = build_real_fixture_pack_bytes();
    let real_pack = Pack::open(Arc::from(real_bytes.clone())).expect("open real pack");
    real_pack.verify().expect("verify real pack");

    let synth_bytes = build_synthetic_fixture_pack_bytes();
    let synth_pack = Pack::open(Arc::from(synth_bytes.clone())).expect("open synthetic pack");
    synth_pack.verify().expect("verify synthetic pack");

    let swerda_view = real_pack.entry("gem-pro/swerda-1").expect("swerda-1");
    let swerda_lemma_rk = real_pack
        .resolve_rune_key(swerda_view.record().rune_keys[0])
        .expect("swerda lemma rk");
    let swerda_gen_rk = real_pack
        .forms("gem-pro/swerda-1")
        .expect("swerda forms")
        .forms()
        .rows
        .iter()
        .find(|r| real_pack.string(r.form).as_deref() == Some("swerdas"))
        .map(|r| {
            real_pack
                .resolve_rune_key(r.rune_keys[0])
                .expect("swerdas rk")
        })
        .expect("real genitive form swerdas");
    let mekijaz_rk = real_pack
        .resolve_rune_key(
            real_pack
                .entry("gem-pro/mekijaz-1")
                .expect("mekijaz-1")
                .record()
                .rune_keys[0],
        )
        .expect("mekijaz rk");
    let thurisaz_rk = real_pack
        .resolve_rune_key(
            real_pack
                .entry("gem-pro/thurisaz-1")
                .expect("thurisaz-1")
                .record()
                .rune_keys[0],
        )
        .expect("thurisaz rk");

    let search_queries: Vec<(&str, &str, Option<&str>, u16, bool)> = vec![
        ("swerda", "Auto", None, 10, true),
        ("swerdą", "Auto", None, 10, true),
        ("*swerdą", "Auto", None, 10, true),
        ("sword", "Auto", None, 10, true),
        ("sword", "Gloss", Some("gem-pro"), 1, true),
        ("swerd", "Headword", None, 10, true),
        ("swerdai", "Auto", None, 10, true),
        ("swerdx", "Headword", None, 10, true),
        ("durisaz", "Auto", None, 10, true),
        ("thurasiz", "Auto", None, 10, true),
        ("thurasiz", "Auto", None, 10, false),
        ("hlw", "Auto", None, 10, true),
        ("hsa", "Auto", None, 10, true),
        ("husx", "Auto", None, 10, true),
        ("horses", "Auto", None, 10, true),
        ("houses", "Auto", None, 10, true),
        ("berries", "Auto", None, 10, true),
        ("sword", "Auto", Some("ang"), 10, true),
        ("nonexistentqueryxyz", "Auto", None, 10, true),
    ];

    let search_cases = search_queries
        .into_iter()
        .map(|(q, mode, lang, limit, typos)| {
            let res = real_pack
                .search(&SearchQuery {
                    text: q,
                    language: lang,
                    mode: parse_mode(mode),
                    limit,
                    typos,
                })
                .expect("search executes");
            CanonicalSearchCase {
                query: q.to_owned(),
                mode: mode.to_owned(),
                language: lang.map(str::to_owned),
                limit,
                typos,
                result: canonical_search_results(&res),
            }
        })
        .collect();

    let resolve_cases = [
        "test/synth-word-1",
        "test/synth-redirect-1",
        "test/synth-retired-1",
        "test/synth-missing-99",
    ]
    .into_iter()
    .map(|id| CanonicalResolveCase {
        id: id.to_owned(),
        resolution: match synth_pack.resolve(id) {
            Resolution::Found { entry_index } => CanonicalResolution::Found { entry_index },
            Resolution::Redirected { to } => CanonicalResolution::Redirected { to },
            Resolution::Retired => CanonicalResolution::Retired,
            Resolution::NotFound => CanonicalResolution::NotFound,
        },
    })
    .collect();

    let lookup_cases = vec![
        ("real", "gem-pro/swerda-1"),
        ("synthetic", "test/synth-redirect-1"),
        ("synthetic", "test/synth-retired-1"),
        ("synthetic", "test/synth-missing-99"),
        ("synthetic", "test/synth-cycle-a-1"),
    ]
    .into_iter()
    .map(|(pack_label, id)| {
        let pack = if pack_label == "real" {
            &real_pack
        } else {
            &synth_pack
        };
        let outcome = match pack.lookup(id) {
            Ok(view) => CanonicalLookupOutcome::Entry {
                entry: Box::new(canonical_entry(pack, view.id())),
            },
            Err(err) => CanonicalLookupOutcome::Error {
                code: err.code().to_owned(),
            },
        };
        CanonicalLookupCase {
            pack: pack_label.to_owned(),
            id: id.to_owned(),
            outcome,
        }
    })
    .collect();

    let by_lemma_cases = ["swerdą", "*swerdą", "þurisaz", "nonexistentlemma"]
        .into_iter()
        .map(|q| CanonicalByLemmaCase {
            query: q.to_owned(),
            entries: real_pack
                .by_lemma(q)
                .iter()
                .map(canonical_entry_ref)
                .collect(),
        })
        .collect();

    let by_form_cases = ["swerdai", "swerdas", "hildīz", "nonexistentform"]
        .into_iter()
        .map(|q| CanonicalFormHitCase {
            query: q.to_owned(),
            hits: real_pack
                .by_form(q)
                .iter()
                .map(canonical_form_hit)
                .collect(),
        })
        .collect();

    let by_rune_key_cases = [
        swerda_lemma_rk,
        swerda_gen_rk,
        mekijaz_rk,
        thurisaz_rk,
        "elder-futhark.early@1:nonexistent".to_owned(),
    ]
    .into_iter()
    .map(|key| CanonicalFormHitCase {
        hits: real_pack
            .by_rune_key(&key)
            .iter()
            .map(canonical_form_hit)
            .collect(),
        query: key,
    })
    .collect();

    let name_elements_cases = [Position::First, Position::Second]
        .into_iter()
        .map(|pos| CanonicalNameElementsCase {
            position: format!("{pos:?}"),
            entries: synth_pack
                .name_elements(pos)
                .iter()
                .map(canonical_entry_ref)
                .collect(),
        })
        .collect();

    let etymology_cases = vec![
        ("real", "gem-pro/swerdo-1", 4u8, 1usize),
        ("real", "gem-pro/swerda-1", 4u8, 1usize),
        ("synthetic", "test/synth-redirect-1", 4u8, 1usize),
    ]
    .into_iter()
    .map(|(pack_label, id, max_depth, bounded_limit)| {
        let pack = if pack_label == "real" {
            &real_pack
        } else {
            &synth_pack
        };
        let walk = pack.walk_etymology(id, max_depth).expect("walk etymology");
        let etym_view = pack.etymology(id).expect("etym view");
        let (bounded_roots, bounded_truncated) = etym_view
            .descendants_tree_bounded(bounded_limit)
            .expect("bounded descendants");
        CanonicalEtymologyCase {
            pack: pack_label.to_owned(),
            id: id.to_owned(),
            max_depth,
            walk: canonical_walk(&walk),
            bounded_limit,
            bounded: CanonicalBoundedDescendants {
                roots: bounded_roots.iter().map(canonical_descendant).collect(),
                truncated: bounded_truncated,
            },
        }
    })
    .collect();

    ConformanceDoc {
        format_version: 1,
        fold_cases: vec![
            FoldCase {
                input: "*swerdą".to_owned(),
                expected: "swerda".to_owned(),
            },
            FoldCase {
                input: "*swerdǫ̂".to_owned(),
                expected: "swerdo".to_owned(),
            },
            FoldCase {
                input: "þurisaz".to_owned(),
                expected: "thurisaz".to_owned(),
            },
            FoldCase {
                input: "Þurisaz".to_owned(),
                expected: "thurisaz".to_owned(),
            },
            FoldCase {
                input: "ƕat".to_owned(),
                expected: "hwat".to_owned(),
            },
            FoldCase {
                input: "ǣr".to_owned(),
                expected: "aer".to_owned(),
            },
            FoldCase {
                input: "hlewaz-1₂".to_owned(),
                expected: "hlewaz1".to_owned(),
            },
            FoldCase {
                input: "mēkijaz".to_owned(),
                expected: "mekijaz".to_owned(),
            },
        ],
        manifest_cases: ManifestCases {
            minisign_vector_trusted_comment: "timestamp:1556193335\tfile:test".to_owned(),
            minisign_legacy_error_code: "signature".to_owned(),
            data_version_ordered: vec![
                "2026.10.01-1".to_owned(),
                "2027.01.15-2".to_owned(),
                "2027.01.15-10".to_owned(),
            ],
            invalid_data_versions: vec![
                "2026.02.29-1".to_owned(),
                "2026.10.01-0".to_owned(),
                "1.0.0".to_owned(),
            ],
            incompatible_sdk_error_code: "incompatible".to_owned(),
            invalid_manifest_error_code: "manifest".to_owned(),
        },
        real_pack: PackSummary {
            data_version: real_pack.meta().data_version.clone(),
            languages: real_pack.meta().languages.clone(),
            entry_count: real_pack.entry_count(),
            byte_len: real_bytes.len(),
            sha256: sha256_hex(&real_bytes),
        },
        synthetic_pack: PackSummary {
            data_version: synth_pack.meta().data_version.clone(),
            languages: synth_pack.meta().languages.clone(),
            entry_count: synth_pack.entry_count(),
            byte_len: synth_bytes.len(),
            sha256: sha256_hex(&synth_bytes),
        },
        real_entries: [
            "gem-pro/swerda-1",
            "gem-pro/swerdo-1",
            "gem-pro/mekijaz-1",
            "gem-pro/thurisaz-1",
            "gem-pro/hildiz-1",
        ]
        .into_iter()
        .map(|id| canonical_entry_bundle(&real_pack, id))
        .collect(),
        synthetic_entries: ["test/synth-word-1", "test/synth-name-elem-1"]
            .into_iter()
            .map(|id| canonical_entry_bundle(&synth_pack, id))
            .collect(),
        resolve_cases,
        lookup_cases,
        by_lemma_cases,
        by_form_cases,
        by_rune_key_cases,
        name_elements_cases,
        search_cases,
        search_error_cases: {
            let too_long = "a".repeat(65);
            let err = real_pack
                .search(&SearchQuery::new(&too_long))
                .expect_err("65-char query must exceed MAX_QUERY_CHARS");
            vec![CanonicalSearchErrorCase {
                query_repeat_char: "a".to_owned(),
                repeat_len: 65,
                error_code: err.code().to_owned(),
            }]
        },
        etymology_cases,
        manifest_signing: build_manifest_signing_vector(
            &real_bytes,
            stored.map(|d| &d.manifest_signing),
        ),
    }
}

fn serialize_doc(doc: &ConformanceDoc) -> String {
    let mut s = serde_json::to_string_pretty(doc).expect("serialize ConformanceDoc");
    s.push('\n');
    s
}

fn assert_json_eq_concise(actual_json: &str, expected_json: &str) {
    if actual_json == expected_json {
        return;
    }
    let mut actual_lines = actual_json.lines();
    let mut expected_lines = expected_json.lines();
    let mut line_no = 1usize;
    loop {
        match (actual_lines.next(), expected_lines.next()) {
            (Some(a), Some(e)) if a == e => {
                line_no += 1;
            }
            (a, e) => {
                panic!(
                    "lexicon_conformance.json drift at line {line_no} (regenerate with `--all-features -- --ignored regenerate_lexicon_conformance_vectors`):\n  actual:   {a:?}\n  expected: {e:?}"
                );
            }
        }
    }
}

#[test]
fn lexicon_pack_and_reader_conformance_vectors() {
    let expected: ConformanceDoc = serde_json::from_str(STORED_CONFORMANCE_JSON)
        .expect("stored lexicon_conformance.json must conform to schema");
    let actual = generate_conformance_doc(Some(&expected));
    let actual_json = serialize_doc(&actual);

    assert_json_eq_concise(&actual_json, STORED_CONFORMANCE_JSON);
    assert!(
        actual == expected,
        "parsed ConformanceDoc mismatch after JSON equality check"
    );
}

#[cfg(feature = "test-signing")]
#[test]
#[ignore = "run manually with --all-features -- --ignored when regenerating tests/vectors/lexicon_conformance.json"]
fn regenerate_lexicon_conformance_vectors() {
    use std::path::PathBuf;
    let doc = generate_conformance_doc(None);
    let json = serialize_doc(&doc);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/vectors/lexicon_conformance.json");
    std::fs::write(&path, json.as_bytes()).expect("write lexicon_conformance.json");
}
