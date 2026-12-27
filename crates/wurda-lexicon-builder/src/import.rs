//! Wiktextract JSONL importer mapping pinned Kaikki records to Wurda entry inputs.

use std::collections::{BTreeMap, BTreeSet};
use std::io::BufRead;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use unicode_normalization::UnicodeNormalization;
use wurda_lexicon::{AffixKind, EtymologyRelation, Gender, OverrideKind, Pos, ReviewStatus};

use crate::extract::{
    HeadwordSource, LineReadError, MAX_JSONL_LINE_BYTES, TableReader, read_bounded_line,
};
use crate::gothic;
use crate::old_english;
use crate::old_frisian;
use crate::pack_writer::{
    DescendantInput, EntryInput, EtymologyInput, EtymologyLinkInput, FactInput, FormOverrideInput,
    GlossInput, ReviewInput, SenseInput, SourceInput, WiktionaryFormInput,
};

/// Errors returned when reading the JSONL import stream.
#[derive(Debug, Error)]
pub enum ImportError {
    /// Underlying stream I/O failure.
    #[error("import I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Configuration for importing a pinned Wiktextract JSONL extract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportConfig {
    /// Wiktionary dump date string (for example `"2026-10-01"`).
    pub dump_date: String,
    /// Target language code to import (for example `"gem-pro"`).
    pub lang_code: String,
}

/// Optional per-language import rules sourced from `config/<lang>.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportOptions {
    /// When `true`, skip records whose senses are all tagged `"form-of"`.
    pub skip_form_of: bool,
    /// Additional Wiktionary head template names carrying noun gender in arg `1`.
    pub head_templates: Vec<String>,
    /// Explicit mapping from Wiktionary inflection template name to Morphology class ID.
    pub template_classes: BTreeMap<String, String>,
    /// Morphology classes that the tables of an inflection template can have.
    pub table_classes: BTreeMap<String, Vec<String>>,
    /// Reader for this language's inflection templates and tables.
    pub table_reader: TableReader,
    /// When `true`, the generic `{{head}}` template supplies noun gender in arg `g`.
    pub head_gender: bool,
    /// When `true`, `{{inh+}}` and `{{der+}}` create etymology links.
    pub plus_etymology_templates: bool,
    /// When `true`, `{{etymon}}` creates etymology links.
    pub etymon_templates: bool,
    /// Where the headword of a record comes from.
    pub headword: HeadwordSource,
    /// When `true`, alternative spellings are collected for the search.
    pub search_spellings: bool,
}

/// Composite key used to match Wiktextract records to stable IDs.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ImportKey {
    /// Wiktionary page title (`original_title`, or `word` if absent).
    pub page: String,
    /// Raw Wiktextract part of speech string.
    pub pos: String,
    /// Etymology number within the page (empty string when absent).
    pub etymology_number: String,
}

/// Single successfully mapped entry awaiting stable ID assignment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedEntry {
    /// Matching key for stable ID assignment.
    pub key: ImportKey,
    /// Canonical attribution tag (`enwiktionary:<dump_date>:<page>`).
    pub attribution_id: String,
    /// Mapped entry payload (`entry.id` is empty until stable IDs are assigned).
    pub entry: EntryInput,
}

/// Record that could not be mapped cleanly, preserved in the import report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnmappedRecord {
    /// One-based JSONL line number.
    pub line: usize,
    /// Headword string if JSON parsing succeeded, else empty.
    pub word: String,
    /// Wiktionary page title if available.
    pub page: String,
    /// Raw Wiktextract part of speech if available.
    pub pos: String,
    /// Etymology number if available.
    pub etymology_number: String,
    /// Deterministic reason explaining why the record did not import.
    pub reason: String,
}

/// Adjective `form-of` record harvested before `skip_form_of` filtering (used by `non`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdjFormOfRecord {
    /// Inflected surface form text (NFC).
    pub form: String,
    /// Base adjective lemma cited by `form_of[0].word` (NFC).
    pub base_lemma: String,
    /// Raw Wiktextract sense tags (excluding `"form-of"`).
    pub tags: Vec<String>,
}

/// Runic `form-of` record harvested before `skip_form_of` filtering (used by `non`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunicFormOfRecord {
    /// Inflected runic surface form text (NFC).
    pub form: String,
    /// Target lemma or runic headword cited by `form_of[0].word` (NFC).
    pub target: String,
}

/// Structured result of importing a pinned Wiktextract JSONL extract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportReport {
    /// Configured dump date for this import run.
    pub dump_date: String,
    /// Total non-empty JSONL records inspected.
    pub total_records: usize,
    /// Successfully mapped entries.
    pub imported: Vec<ImportedEntry>,
    /// Records that failed validation or mapping, each with an explicit reason.
    pub unmapped: Vec<UnmappedRecord>,
    /// Keys of imported entries that carry no Morphology inflection class.
    pub without_class: Vec<ImportKey>,
    /// Keys and template/tag descriptions for classes not yet mapped to Morphology IDs.
    pub unmapped_classes: Vec<(ImportKey, String)>,
    /// Keys of untagged `gem-decl-noun` entries defaulted to `noun.root` that need override review.
    pub needs_override_review: Vec<ImportKey>,
    /// Keys and details for strong/pp verbs with incomplete positional stem arguments.
    pub stem_warnings: Vec<(ImportKey, String)>,
    /// Keys and template lists for entries carrying multiple inflection templates.
    pub multi_template_entries: Vec<(ImportKey, String)>,
    /// Count of `ncog`/`noncog` templates intentionally skipped (no non-cognate relation in v1).
    pub skipped_non_cognates: usize,
    /// Count of Wiktionary `"form-of"` records skipped as standalone entries (for example `non`).
    pub skipped_form_of: usize,
    /// Keys of headwords written in runes (kept out of Latin spelling rules).
    pub runic_headwords: Vec<ImportKey>,
    /// Alternative spellings listed on Wiktionary entries, keyed by `ImportKey`.
    pub alt_spellings: BTreeMap<ImportKey, Vec<String>>,
    /// Spellings that find an entry in a search, keyed by index into `imported`.
    pub search_spellings: BTreeMap<usize, BTreeSet<String>>,
    /// Inflected forms that have a Wiktionary page but no cell in the table of their word, keyed by
    /// index into `imported`.
    pub listed_forms: BTreeMap<usize, BTreeSet<String>>,
    /// Morphology classes to try for an entry, keyed by index into `imported`.
    pub class_candidates: BTreeMap<usize, Vec<String>>,
    /// Builder-side Wiktionary table forms not duplicated into `EntryRecord.wiktionary_forms`
    /// (such as `non-decl-cell` positive adjective paradigms), keyed by index into `imported`.
    pub extra_wiktionary_forms: BTreeMap<usize, Vec<WiktionaryFormInput>>,
    /// Adjective `form-of` records harvested for `non` before `skip_form_of` drops them.
    pub adj_form_of_records: Vec<AdjFormOfRecord>,
    /// Runic `form-of` records harvested for `non` before `skip_form_of` drops them.
    pub runic_form_of_records: Vec<RunicFormOfRecord>,
    /// Slots explicitly marked defective (`-`/`U+2014`/`U+2013`) in Wiktionary tables,
    /// keyed by index into `imported`.
    pub defective_wiktionary_slots: BTreeMap<usize, Vec<String>>,
    /// Indices into `imported` whose Wiktionary table is intentionally defective
    /// (singular-only, plural-only, active-only).
    pub defective_table_indices: BTreeSet<usize>,
    /// Skipped Wiktionary cells or secondary tables: `(imported_idx, form_or_label, reason)`.
    pub skipped_wiktionary_cells: Vec<(usize, String, String)>,
}

/// Returns `true` when `lemma` contains any Unicode Runic character (`U+16A0..=U+16FF`).
pub fn is_runic_headword(lemma: &str) -> bool {
    lemma.chars().any(|c| matches!(c, '\u{16A0}'..='\u{16FF}'))
}

#[derive(Deserialize)]
pub(crate) struct RawRecord {
    pub(crate) word: String,
    lang_code: String,
    pub(crate) pos: String,
    original_title: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_string_or_u64")]
    etymology_number: Option<String>,
    #[serde(default)]
    pub(crate) head_templates: Vec<RawTemplate>,
    #[serde(default)]
    pub(crate) inflection_templates: Vec<RawTemplate>,
    #[serde(default)]
    senses: Vec<RawSense>,
    etymology_text: Option<String>,
    #[serde(default)]
    etymology_templates: Vec<RawTemplate>,
    #[serde(default)]
    descendants: Vec<RawDescendant>,
    #[serde(default)]
    pub(crate) forms: Vec<RawForm>,
}

#[derive(Deserialize)]
pub(crate) struct RawTemplate {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) args: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    expansion: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct RawFormOfRef {
    word: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct RawSense {
    #[serde(default)]
    glosses: Vec<String>,
    #[serde(default)]
    raw_glosses: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    form_of: Vec<RawFormOfRef>,
    #[serde(default)]
    alt_of: Vec<RawFormOfRef>,
}

#[derive(Deserialize)]
pub(crate) struct RawForm {
    pub(crate) form: String,
    pub(crate) roman: Option<String>,
    pub(crate) source: Option<String>,
    #[serde(default)]
    pub(crate) tags: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct RawDescendant {
    lang_code: Option<String>,
    word: Option<String>,
    roman: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    raw_tags: Vec<String>,
    #[serde(default)]
    descendants: Vec<RawDescendant>,
}

fn deserialize_opt_string_or_u64<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StrOrNum {
        Str(String),
        Num(u64),
    }

    let opt = Option::<StrOrNum>::deserialize(deserializer)?;
    Ok(opt.map(|v| match v {
        StrOrNum::Str(s) => s,
        StrOrNum::Num(n) => n.to_string(),
    }))
}

struct MapOutcome {
    entry: EntryInput,
    unmapped_class: Option<String>,
    needs_override_review: bool,
    stem_warning: Option<String>,
    multi_template: Option<String>,
    skipped_non_cognates: usize,
    extra_wiktionary_forms: Vec<WiktionaryFormInput>,
    defective_slots: Vec<String>,
    is_defective_table: bool,
    skipped_cells: Vec<(String, String)>,
}

/// Imports every JSONL line from `reader` according to `config`.
///
/// Every non-empty record is either added to `ImportReport::imported` or
/// recorded in `ImportReport::unmapped` with a reason (including malformed JSON,
/// invalid UTF-8, and oversized lines), so `imported.len() + unmapped.len() == total_records`.
pub fn import_jsonl<R: BufRead>(
    reader: R,
    config: &ImportConfig,
) -> Result<ImportReport, ImportError> {
    import_jsonl_with_options(reader, config, &ImportOptions::default())
}

/// Imports every JSONL line from `reader` using `config` and per-language `options`.
pub fn import_jsonl_with_options<R: BufRead>(
    mut reader: R,
    config: &ImportConfig,
    options: &ImportOptions,
) -> Result<ImportReport, ImportError> {
    let mut report = ImportReport {
        dump_date: config.dump_date.clone(),
        total_records: 0,
        imported: Vec::new(),
        unmapped: Vec::new(),
        without_class: Vec::new(),
        unmapped_classes: Vec::new(),
        needs_override_review: Vec::new(),
        stem_warnings: Vec::new(),
        multi_template_entries: Vec::new(),
        skipped_non_cognates: 0,
        skipped_form_of: 0,
        runic_headwords: Vec::new(),
        alt_spellings: BTreeMap::new(),
        search_spellings: BTreeMap::new(),
        listed_forms: BTreeMap::new(),
        class_candidates: BTreeMap::new(),
        extra_wiktionary_forms: BTreeMap::new(),
        adj_form_of_records: Vec::new(),
        runic_form_of_records: Vec::new(),
        defective_wiktionary_slots: BTreeMap::new(),
        defective_table_indices: BTreeSet::new(),
        skipped_wiktionary_cells: Vec::new(),
    };

    let mut line_no = 0usize;
    let mut spellings = PendingSpellings::default();
    let mut buf = Vec::with_capacity(4096);

    loop {
        line_no += 1;
        let line = match read_bounded_line(&mut reader, &mut buf, MAX_JSONL_LINE_BYTES) {
            Ok(Some(s)) => s,
            Ok(None) => break,
            Err(LineReadError::Io(err)) => return Err(ImportError::Io(err)),
            Err(LineReadError::TooLong) => {
                report.total_records += 1;
                report.unmapped.push(UnmappedRecord {
                    line: line_no,
                    word: String::new(),
                    page: String::new(),
                    pos: String::new(),
                    etymology_number: String::new(),
                    reason: format!("line exceeds maximum size of {MAX_JSONL_LINE_BYTES} bytes"),
                });
                continue;
            }
            Err(LineReadError::InvalidUtf8) => {
                report.total_records += 1;
                report.unmapped.push(UnmappedRecord {
                    line: line_no,
                    word: String::new(),
                    page: String::new(),
                    pos: String::new(),
                    etymology_number: String::new(),
                    reason: "invalid UTF-8 on JSONL line".to_owned(),
                });
                continue;
            }
        };

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        report.total_records += 1;

        let rec: RawRecord = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(err) => {
                report.unmapped.push(UnmappedRecord {
                    line: line_no,
                    word: String::new(),
                    page: String::new(),
                    pos: String::new(),
                    etymology_number: String::new(),
                    reason: format!("invalid json: {err}"),
                });
                continue;
            }
        };

        let page = rec
            .original_title
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| rec.word.clone());
        let etym_num = rec.etymology_number.clone().unwrap_or_default();
        let key = ImportKey {
            page: page.clone(),
            pos: rec.pos.clone(),
            etymology_number: etym_num.clone(),
        };

        if rec.lang_code != config.lang_code {
            report.unmapped.push(UnmappedRecord {
                line: line_no,
                word: rec.word,
                page,
                pos: rec.pos,
                etymology_number: etym_num,
                reason: format!("unexpected lang_code: {}", rec.lang_code),
            });
            continue;
        }

        if options.headword == HeadwordSource::Romanization && is_romanization_record(&rec) {
            report.skipped_form_of += 1;
            continue;
        }

        if options.skip_form_of && is_form_of_record(&rec) && !points_to_no_page(&rec, options) {
            if options.search_spellings
                && let Some(base) = rec.senses.iter().find_map(|s| first_word(&s.form_of))
            {
                spellings.form_of.entry(page.clone()).or_insert(base);
            }
            if options.table_reader == TableReader::OldNorse {
                let form_nfc: String = rec.word.trim().nfc().collect();
                if !form_nfc.is_empty() && crate::runic_spellings::contains_runic(&form_nfc) {
                    for s in &rec.senses {
                        if !s.tags.iter().any(|t| t == "form-of") {
                            continue;
                        }
                        if let Some(target) = s
                            .form_of
                            .first()
                            .and_then(|r| r.word.as_deref())
                            .map(|w| w.trim().trim_start_matches('*').nfc().collect::<String>())
                            .filter(|w| !w.is_empty())
                        {
                            report.runic_form_of_records.push(RunicFormOfRecord {
                                form: form_nfc.clone(),
                                target,
                            });
                        }
                    }
                }
                if rec.pos == "adj" && !form_nfc.is_empty() {
                    for s in &rec.senses {
                        if !s.tags.iter().any(|t| t == "form-of") {
                            continue;
                        }
                        if let Some(base) = s
                            .form_of
                            .first()
                            .and_then(|r| r.word.as_deref())
                            .map(|w| w.trim().nfc().collect::<String>())
                            .filter(|w| !w.is_empty())
                        {
                            let tags: Vec<String> = s
                                .tags
                                .iter()
                                .filter(|t| t.as_str() != "form-of")
                                .cloned()
                                .collect();
                            report.adj_form_of_records.push(AdjFormOfRecord {
                                form: form_nfc.clone(),
                                base_lemma: base,
                                tags,
                            });
                        }
                    }
                }
            }
            report.skipped_form_of += 1;
            continue;
        }

        if options.search_spellings
            && let Some(target) = alternative_spelling_target(&rec)
        {
            spellings.waiting.push(WaitingSpelling {
                line: line_no,
                key,
                target,
                rec,
            });
            continue;
        }

        add_record(&mut report, &rec, key, line_no, config, options);
    }

    attach_waiting_spellings(&mut report, spellings, config, options);
    Ok(report)
}

/// Maps one record and files the result in `report`.
fn add_record(
    report: &mut ImportReport,
    rec: &RawRecord,
    key: ImportKey,
    line_no: usize,
    config: &ImportConfig,
    options: &ImportOptions,
) {
    match map_record(rec, &key, config, options) {
        Ok(outcome) => {
            if is_runic_headword(&outcome.entry.lemma) {
                report.runic_headwords.push(key.clone());
            }
            let alts: Vec<String> = rec
                .forms
                .iter()
                .filter(|fm| fm.tags.iter().any(|t| t == "alternative"))
                .map(|fm| fm.form.trim().nfc().collect::<String>())
                .filter(|s| !s.is_empty())
                .collect();
            if !alts.is_empty() {
                report.alt_spellings.insert(key.clone(), alts);
            }
            if outcome.entry.class.is_none() {
                report.without_class.push(key.clone());
            }
            if let Some(cls) = outcome.unmapped_class {
                report.unmapped_classes.push((key.clone(), cls));
            }
            if outcome.needs_override_review {
                report.needs_override_review.push(key.clone());
            }
            if let Some(warn) = outcome.stem_warning {
                report.stem_warnings.push((key.clone(), warn));
            }
            if let Some(multi) = outcome.multi_template {
                report.multi_template_entries.push((key.clone(), multi));
            }
            report.skipped_non_cognates += outcome.skipped_non_cognates;
            let imp_idx = report.imported.len();
            if options.search_spellings {
                let own = listed_spellings(rec, &outcome.entry.lemma, options);
                if !own.is_empty() {
                    report.search_spellings.insert(imp_idx, own);
                }
            }
            let candidates = class_candidates(rec, options);
            if !candidates.is_empty() {
                report.class_candidates.insert(imp_idx, candidates);
            }
            if !outcome.extra_wiktionary_forms.is_empty() {
                report
                    .extra_wiktionary_forms
                    .insert(imp_idx, outcome.extra_wiktionary_forms);
            }
            if !outcome.defective_slots.is_empty() {
                report
                    .defective_wiktionary_slots
                    .insert(imp_idx, outcome.defective_slots);
            }
            if outcome.is_defective_table {
                report.defective_table_indices.insert(imp_idx);
            }
            for (form_or_label, reason) in outcome.skipped_cells {
                report
                    .skipped_wiktionary_cells
                    .push((imp_idx, form_or_label, reason));
            }
            let attribution_id = format!("enwiktionary:{}:{}", config.dump_date, key.page);
            report.imported.push(ImportedEntry {
                key,
                attribution_id,
                entry: outcome.entry,
            });
        }
        Err(reason) => {
            report.unmapped.push(UnmappedRecord {
                line: line_no,
                word: rec.word.clone(),
                page: key.page,
                pos: key.pos,
                etymology_number: key.etymology_number,
                reason,
            });
        }
    }
}

/// Records set aside until every page of the extract has been read.
#[derive(Default)]
struct PendingSpellings {
    /// Page of an inflected form, and the page of the word it belongs to.
    form_of: BTreeMap<String, String>,
    /// Records that are only an alternative spelling of another page.
    waiting: Vec<WaitingSpelling>,
}

struct WaitingSpelling {
    line: usize,
    key: ImportKey,
    target: String,
    rec: RawRecord,
}

fn first_word(refs: &[RawFormOfRef]) -> Option<String> {
    refs.first()
        .and_then(|r| r.word.as_deref())
        .map(|w| w.trim().trim_start_matches('*').to_owned())
        .filter(|w| !w.is_empty())
}

/// Returns `true` for a page that only gives the transliteration of another page.
fn is_romanization_record(rec: &RawRecord) -> bool {
    rec.pos == "romanization"
        || (!rec.senses.is_empty()
            && rec
                .senses
                .iter()
                .all(|s| s.tags.iter().any(|t| t == "romanization")))
}

/// Returns the word that a page in runes spells ("Runic spelling of wylf (“she-wolf”)").
fn runic_spelling_target(rec: &RawRecord) -> Option<String> {
    if rec.senses.is_empty() {
        return None;
    }
    let mut target = None;
    for sense in &rec.senses {
        let rest = sense.glosses.first()?.strip_prefix("Runic spelling of ")?;
        let word = rest.split(" (").next()?.trim().trim_start_matches('*');
        target.get_or_insert_with(|| word.to_owned());
    }
    target.filter(|w| !w.is_empty())
}

/// Returns `true` when `spelling` writes `ð` where `word` has `þ`, and is otherwise the same.
fn only_writes_eth(spelling: &str, word: &str) -> bool {
    spelling.contains(['ð', 'Ð'])
        && wurda_lexicon::fold_term(&spelling.replace('ð', "þ").replace('Ð', "Þ"))
            == wurda_lexicon::fold_term(word)
}

/// Returns the page a record points to when it is nothing but an alternative spelling. A record
/// with its own inflection table stays an entry, because its forms are spelled differently too,
/// unless it only writes `ð` for `þ`.
fn alternative_spelling_target(rec: &RawRecord) -> Option<String> {
    if let Some(word) = runic_spelling_target(rec) {
        return Some(word);
    }
    let only_alternative = !rec.senses.is_empty()
        && rec.senses.iter().all(|s| {
            s.tags.iter().any(|t| t == "alt-of")
                && s.tags
                    .iter()
                    .any(|t| matches!(t.as_str(), "alternative" | "misspelling" | "obsolete"))
        });
    if !only_alternative {
        return None;
    }
    let target = first_word(&rec.senses.first()?.alt_of)?;
    // A few links name two pronunciations of one spelling: "þing /þinġ".
    let target = target.split(" /").next().unwrap_or(&target).to_owned();
    (rec.inflection_templates.is_empty() || only_writes_eth(&rec.word, &target)).then_some(target)
}

/// Spellings listed on the word's own page, without those the search folds together anyway.
fn listed_spellings(rec: &RawRecord, lemma: &str, options: &ImportOptions) -> BTreeSet<String> {
    let lemma_key = wurda_lexicon::fold_term(lemma);
    let mut out: BTreeSet<String> = rec
        .forms
        .iter()
        .filter(|f| f.tags.iter().any(|t| t == "alternative"))
        .map(|f| match options.headword {
            HeadwordSource::Romanization => f.roman.as_deref().unwrap_or(&f.form),
            HeadwordSource::Page | HeadwordSource::Canonical => &f.form,
        })
        .map(clean_headword)
        .collect();
    if options.headword == HeadwordSource::Romanization && is_runic_headword(&rec.word) {
        out.insert(clean_headword(&rec.word));
    }
    out.retain(|s| {
        let key = wurda_lexicon::fold_term(s);
        !key.is_empty() && key != lemma_key
    });
    out
}

fn clean_headword(raw: &str) -> String {
    raw.trim().trim_start_matches('*').nfc().collect()
}

/// Returns `true` for an inflected form without a headword page: Wiktionary has *sik* only as a form
/// "of the reflexive pronoun".
fn points_to_no_page(rec: &RawRecord, options: &ImportOptions) -> bool {
    options.table_reader == TableReader::Gothic
        && rec
            .senses
            .iter()
            .flat_map(|s| &s.form_of)
            .filter_map(|target| target.word.as_deref())
            .all(|word| !gothic::is_gothic(word))
}

/// Gives inflected forms with a page of their own to their word when its tables lack them, such as
/// *qiþandans*, a form of the participle *qiþands*, to *qiþan*.
fn attach_listed_forms(
    report: &mut ImportReport,
    form_of: &BTreeMap<String, String>,
    by_page: &BTreeMap<String, Vec<usize>>,
) {
    let mut by_form: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    for (idx, imp) in report.imported.iter().enumerate() {
        for form in &imp.entry.wiktionary_forms {
            by_form.entry(form.form.clone()).or_default().insert(idx);
        }
    }
    for (page, base) in form_of {
        let base = base.trim_start_matches('*');
        let form = gothic::transliterate(page.trim_start_matches('*'));
        let owners: Vec<usize> = match by_page.get(base) {
            Some(found) => found.clone(),
            None => by_form
                .get(&gothic::transliterate(base))
                .into_iter()
                .flatten()
                .copied()
                .collect(),
        };
        let known = by_form.get(&form);
        for idx in owners {
            if known.is_none_or(|k| !k.contains(&idx)) && report.imported[idx].entry.lemma != form {
                report
                    .listed_forms
                    .entry(idx)
                    .or_default()
                    .insert(form.clone());
            }
        }
    }
}

/// Gives every waiting spelling to the word it points to. A spelling of an inflected form goes to
/// the word of that form. A record whose word is not in the extract becomes an entry after all.
fn attach_waiting_spellings(
    report: &mut ImportReport,
    pending: PendingSpellings,
    config: &ImportConfig,
    options: &ImportOptions,
) {
    let mut by_page: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (idx, imp) in report.imported.iter().enumerate() {
        let title = imp.key.page.rsplit('/').next().unwrap_or(&imp.key.page);
        by_page.entry(title.to_owned()).or_default().push(idx);
    }
    if options.table_reader == TableReader::Gothic {
        attach_listed_forms(report, &pending.form_of, &by_page);
    }
    // A link can name the headword with its length marks (dæġ) where the page title has none (dæg).
    let page_of_folded: BTreeMap<String, String> = by_page
        .keys()
        .chain(pending.form_of.keys())
        .map(|title| (wurda_lexicon::fold_term(title), title.clone()))
        .collect();
    let alternatives: BTreeMap<String, String> = pending
        .waiting
        .iter()
        .map(|w| (w.key.page.clone(), w.target.clone()))
        .collect();
    for item in pending.waiting {
        let mut target = item.target.clone();
        let mut found: Option<&Vec<usize>> = None;
        // Follow at most: alternative spelling, inflected form, alternative spelling, word, each
        // with one step from the headword to its page title.
        for _ in 0..8 {
            found = by_page.get(&target);
            if found.is_some() {
                break;
            }
            match pending
                .form_of
                .get(&target)
                .or_else(|| alternatives.get(&target))
            {
                Some(next) => target = next.clone(),
                None => match page_of_folded.get(&wurda_lexicon::fold_term(&target)) {
                    Some(page) if *page != target => target = page.clone(),
                    _ => break,
                },
            }
        }
        let Some(candidates) = found else {
            add_record(report, &item.rec, item.key, item.line, config, options);
            continue;
        };
        let same_pos: Vec<usize> = candidates
            .iter()
            .copied()
            .filter(|&i| report.imported[i].key.pos == item.key.pos)
            .collect();
        let targets = if same_pos.is_empty() {
            candidates.clone()
        } else {
            same_pos
        };
        report.skipped_form_of += 1;
        let Some(spelling) = headword(&item.rec, &item.key.page, options.headword) else {
            continue;
        };
        let key = wurda_lexicon::fold_term(&spelling);
        for idx in targets {
            if key != wurda_lexicon::fold_term(&report.imported[idx].entry.lemma) {
                report
                    .search_spellings
                    .entry(idx)
                    .or_default()
                    .insert(spelling.clone());
            }
        }
    }
}

/// Returns the headword of a record as the language setting wants it.
fn headword(rec: &RawRecord, page: &str, source: HeadwordSource) -> Option<String> {
    let tagged = |tag: &str| {
        rec.forms
            .iter()
            .find(|f| f.tags.iter().any(|t| t == tag))
            .map(|f| f.form.as_str())
    };
    let head_arg = || {
        rec.head_templates
            .iter()
            .find_map(|t| template_arg(t, "head"))
    };
    let raw = match source {
        HeadwordSource::Page => Some(rec.word.as_str()),
        // A headword line that spells another word is a mistake on the page, or names the base
        // word of an inflected form. The page title is right then.
        HeadwordSource::Canonical => {
            let title_key = wurda_lexicon::fold_term(&rec.word);
            tagged("canonical")
                .filter(|h| wurda_lexicon::fold_term(h) == title_key)
                .or_else(|| head_arg().filter(|h| wurda_lexicon::fold_term(h) == title_key))
                .or(Some(rec.word.as_str()))
        }
        HeadwordSource::Romanization => {
            // The headword line of a reconstructed word reads `*𐌻𐌹𐌿𐌸𐍃 • (*liuþs) m`, or only
            // `*lūkan`.
            let from_line = || {
                rec.head_templates.iter().find_map(|t| {
                    let line = t.expansion.as_deref()?.trim();
                    match line.split_once("• (") {
                        Some((_, rest)) => rest.split_once(')').map(|(roman, _)| roman),
                        None => (!line.is_empty() && !line.contains(' ')).then_some(line),
                    }
                })
            };
            tagged("romanization").or_else(from_line).or_else(head_arg)
        }
    };
    let clean = clean_headword(raw?);
    if clean.is_empty() || (clean == page && source == HeadwordSource::Romanization) {
        return None;
    }
    Some(clean)
}

/// Returns `true` when the headword line or the page marks the word as reconstructed.
fn is_starred_headword(rec: &RawRecord, page: &str) -> bool {
    page.starts_with("Reconstruction:")
        || rec
            .head_templates
            .iter()
            .filter_map(|t| t.expansion.as_deref())
            .any(|line| line.starts_with('*'))
}

fn map_record(
    rec: &RawRecord,
    key: &ImportKey,
    config: &ImportConfig,
    options: &ImportOptions,
) -> Result<MapOutcome, String> {
    let lemma = match options.headword {
        HeadwordSource::Page => {
            let lemma_raw = rec.word.trim();
            let lemma_stripped = lemma_raw.strip_prefix('*').unwrap_or(lemma_raw);
            lemma_stripped.nfc().collect()
        }
        source => headword(rec, &key.page, source).unwrap_or_default(),
    };
    if lemma.is_empty() {
        return Err("empty lemma".to_owned());
    }

    let pos_name = match (options.table_reader, rec.pos.as_str()) {
        // Other languages keep articles out until their IDs are reserved.
        (TableReader::OldFrisian, "article") => "det",
        (_, name) => name,
    };
    let (pos, affix) = map_pos(pos_name).ok_or_else(|| format!("unmapped pos: {}", rec.pos))?;

    let url = format!(
        "https://en.wiktionary.org/wiki/{}",
        percent_encode_wiki_path(&key.page)
    );
    let source = SourceInput::Wiktionary {
        page: key.page.clone(),
        url,
        dump_date: config.dump_date.clone(),
    };
    let review = ReviewInput {
        status: ReviewStatus::Imported,
        by: None,
        date: None,
    };

    let mut gender_val = extract_gender(rec, pos, options);
    if options.table_reader == TableReader::OldFrisian {
        gender_val = old_frisian::table_gender(rec).or(gender_val);
    }
    let gender = gender_val.map(|g| FactInput {
        value: g,
        source: source.clone(),
        review: review.clone(),
    });

    let mut own_stems = None;
    let class_info = match options.table_reader {
        TableReader::OldEnglish => old_english::map_class(rec, &lemma, pos, gender_val),
        TableReader::OldFrisian => {
            let (class_id, stems) = old_frisian::class_and_stems(rec);
            own_stems = stems;
            ClassInfo {
                class_id,
                unmapped: None,
                needs_override_review: false,
            }
        }
        TableReader::ProtoGermanic | TableReader::OldNorse | TableReader::Gothic => {
            map_class(rec, pos, gender_val, options)
        }
    };
    let class = class_info.class_id.as_ref().map(|c| FactInput {
        value: c.clone(),
        source: source.clone(),
        review: review.clone(),
    });

    let overrides = match options.table_reader {
        TableReader::ProtoGermanic
        | TableReader::OldEnglish
        | TableReader::OldFrisian
        | TableReader::Gothic => Vec::new(),
        TableReader::OldNorse => {
            extract_non_overrides(rec, pos, class_info.class_id.as_deref(), &source, &review)
        }
    };

    let (stem_vals, stem_warning) = match options.table_reader {
        TableReader::OldEnglish => (old_english::strong_stems(rec, &lemma), None),
        TableReader::OldFrisian => {
            let (stems, warning) = extract_stems(rec, options.table_reader);
            (stems.or(own_stems), warning)
        }
        TableReader::ProtoGermanic | TableReader::OldNorse | TableReader::Gothic => {
            extract_stems(rec, options.table_reader)
        }
    };
    let stems = stem_vals.map(|s| FactInput {
        value: s,
        source: source.clone(),
        review: review.clone(),
    });

    let multi_template = if rec.inflection_templates.len() > 1 {
        let names: Vec<&str> = rec
            .inflection_templates
            .iter()
            .map(|t| t.name.as_str())
            .collect();
        Some(format!(
            "multiple inflection templates: {}",
            names.join(", ")
        ))
    } else {
        None
    };

    let mut senses = map_senses(rec, &source, &review);
    if matches!(
        options.table_reader,
        TableReader::Gothic | TableReader::OldEnglish
    ) && is_starred_headword(rec, &key.page)
    {
        for sense in &mut senses {
            if !sense.tags.iter().any(|t| t == "reconstruction") {
                sense.tags.push("reconstruction".to_owned());
            }
        }
    }
    if senses.is_empty() {
        return Err("no English glosses in senses".to_owned());
    }

    let NonWiktionaryForms {
        primary: wiktionary_forms,
        extra: extra_wiktionary_forms,
        defective_slots,
        is_defective_table,
        skipped_cells,
    } = match options.table_reader {
        TableReader::OldNorse => map_non_wiktionary_forms(rec, &lemma, pos),
        TableReader::OldFrisian => old_frisian::table_forms(rec, pos),
        TableReader::OldEnglish => old_english::map_forms(rec, &lemma, pos),
        TableReader::Gothic => {
            let table = gothic::read_tables(rec, &lemma);
            NonWiktionaryForms {
                primary: table.forms,
                extra: Vec::new(),
                defective_slots: table.empty_slots,
                is_defective_table: false,
                skipped_cells: table.skipped,
            }
        }
        TableReader::ProtoGermanic => NonWiktionaryForms {
            primary: map_wiktionary_forms(rec, pos),
            extra: Vec::new(),
            defective_slots: Vec::new(),
            is_defective_table: false,
            skipped_cells: Vec::new(),
        },
    };
    let (etymology, skipped_non_cognates) =
        map_etymology(rec, &config.lang_code, options, &source, &review);

    let entry = EntryInput {
        id: String::new(),
        lang: config.lang_code.clone(),
        lemma,
        pos,
        affix,
        gender,
        class,
        stems,
        overrides,
        senses,
        name: None,
        wiktionary_forms,
        rune_keys: Vec::new(),
        sources: vec![source],
        review,
        forms: Vec::new(),
        etymology,
    };

    Ok(MapOutcome {
        entry,
        unmapped_class: class_info.unmapped,
        needs_override_review: class_info.needs_override_review,
        stem_warning,
        multi_template,
        skipped_non_cognates,
        extra_wiktionary_forms,
        defective_slots,
        is_defective_table,
        skipped_cells,
    })
}

pub(crate) fn percent_encode_wiki_path(page: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(page.len());
    for byte in page.bytes() {
        match byte {
            b' ' => out.push('_'),
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'.'
            | b'_'
            | b'~'
            | b'/'
            | b':'
            | b'('
            | b')' => out.push(byte as char),
            other => {
                out.push('%');
                out.push(HEX[(other >> 4) as usize] as char);
                out.push(HEX[(other & 0x0f) as usize] as char);
            }
        }
    }
    out
}

pub(crate) fn map_pos(pos: &str) -> Option<(Pos, Option<AffixKind>)> {
    match pos {
        "noun" => Some((Pos::Noun, None)),
        "name" => Some((Pos::Propn, None)),
        "verb" => Some((Pos::Verb, None)),
        "adj" => Some((Pos::Adj, None)),
        "adv" => Some((Pos::Adv, None)),
        "pron" => Some((Pos::Pron, None)),
        "det" => Some((Pos::Det, None)),
        "num" => Some((Pos::Num, None)),
        "prep" => Some((Pos::Adp, None)),
        "conj" => Some((Pos::Cconj, None)),
        "particle" => Some((Pos::Part, None)),
        "intj" => Some((Pos::Intj, None)),
        "prefix" => Some((Pos::X, Some(AffixKind::Prefix))),
        "suffix" => Some((Pos::X, Some(AffixKind::Suffix))),
        _ => None,
    }
}

pub(crate) fn template_arg<'a>(tpl: &'a RawTemplate, key: &str) -> Option<&'a str> {
    tpl.args
        .get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn is_form_of_record(rec: &RawRecord) -> bool {
    !rec.senses.is_empty()
        && rec
            .senses
            .iter()
            .all(|s| s.tags.iter().any(|t| t == "form-of"))
}

fn extract_gender(rec: &RawRecord, pos: Pos, options: &ImportOptions) -> Option<Gender> {
    if !matches!(pos, Pos::Noun | Pos::Propn) {
        return None;
    }
    for tpl in &rec.head_templates {
        let arg = if options.head_templates.iter().any(|name| name == &tpl.name)
            || (options.head_templates.is_empty()
                && matches!(
                    tpl.name.as_str(),
                    "gem-noun" | "gem-proper noun" | "non-noun" | "non-proper noun" | "non-prop"
                )) {
            template_arg(tpl, "1")
        } else if tpl.name == "head" && options.head_gender {
            template_arg(tpl, "g")
        } else {
            None
        };
        if let Some(arg) = arg {
            return match arg {
                "m" | "m-p" => Some(Gender::Masc),
                "f" | "f-p" => Some(Gender::Fem),
                "n" | "n-p" => Some(Gender::Neut),
                _ => None,
            };
        }
    }
    None
}

pub(crate) struct ClassInfo {
    pub(crate) class_id: Option<String>,
    pub(crate) unmapped: Option<String>,
    pub(crate) needs_override_review: bool,
}

fn map_class(
    rec: &RawRecord,
    pos: Pos,
    gender: Option<Gender>,
    options: &ImportOptions,
) -> ClassInfo {
    let mut templates: BTreeSet<&str> = BTreeSet::new();
    for tpl in &rec.inflection_templates {
        templates.insert(tpl.name.as_str());
    }
    let mut class_tags: BTreeSet<&str> = BTreeSet::new();
    for f in &rec.forms {
        if f.tags.iter().any(|t| t == "class") {
            let trimmed = f.form.trim();
            if !trimmed.is_empty() {
                class_tags.insert(trimmed);
            }
        }
    }

    if !options.template_classes.is_empty() {
        let matched: Vec<&str> = templates
            .iter()
            .filter_map(|tpl| options.template_classes.get(*tpl).map(String::as_str))
            .collect();
        if matched.len() == 1 {
            return ClassInfo {
                class_id: Some(matched[0].to_owned()),
                unmapped: None,
                needs_override_review: false,
            };
        }
    }

    if templates.is_empty() && class_tags.is_empty() {
        if pos == Pos::Adj && options.table_reader == TableReader::OldNorse {
            let has_non_adj = rec.head_templates.iter().any(|t| t.name == "non-adj");
            if has_non_adj {
                return map_non_adj_class(&rec.word);
            }
        }
        return ClassInfo {
            class_id: None,
            unmapped: None,
            needs_override_review: false,
        };
    }

    match pos {
        Pos::Noun | Pos::Propn => {
            if options.table_reader == TableReader::OldNorse {
                map_non_noun_class(&rec.word, &templates)
            } else {
                map_noun_class(&templates, &class_tags, gender)
            }
        }
        Pos::Adj | Pos::Det | Pos::Num => {
            let (class_id, unmapped) = if options.table_reader == TableReader::OldNorse {
                if pos == Pos::Adj
                    && (rec.head_templates.iter().any(|t| t.name == "non-adj")
                        || templates.contains("non-decl-cell"))
                {
                    (map_non_adj_class(&rec.word).class_id, None)
                } else {
                    (None, None)
                }
            } else {
                map_adj_class(&templates, &class_tags)
            };
            ClassInfo {
                class_id,
                unmapped,
                needs_override_review: false,
            }
        }
        Pos::Verb => {
            let (class_id, unmapped) = if options.table_reader == TableReader::OldNorse {
                map_non_verb_class(rec, &templates)
            } else {
                map_verb_class(rec, &templates)
            };
            ClassInfo {
                class_id,
                unmapped,
                needs_override_review: false,
            }
        }
        _ => ClassInfo {
            class_id: None,
            unmapped: Some(format!(
                "templates={:?},class_tags={:?}",
                templates.into_iter().collect::<Vec<_>>(),
                class_tags.into_iter().collect::<Vec<_>>()
            )),
            needs_override_review: false,
        },
    }
}

fn map_noun_class(
    templates: &BTreeSet<&str>,
    class_tags: &BTreeSet<&str>,
    gender: Option<Gender>,
) -> ClassInfo {
    if class_tags.len() == 1
        && let Some(&tag) = class_tags.iter().next()
    {
        let mapped = match (tag, gender) {
            ("a-stem", Some(Gender::Masc)) => Some("noun.a.m"),
            ("a-stem", Some(Gender::Neut)) => Some("noun.a.n"),
            ("ō-stem", _) => Some("noun.o.f"),
            ("an-stem", Some(Gender::Masc)) => Some("noun.an.m"),
            ("an-stem", Some(Gender::Neut)) => Some("noun.an.n"),
            ("i-stem", Some(Gender::Masc)) => Some("noun.i.m"),
            ("i-stem", Some(Gender::Fem)) => Some("noun.i.f"),
            ("i-stem", Some(Gender::Neut)) => Some("noun.i.n"),
            ("ōn-stem" | "on-stem", _) => Some("noun.on.f"),
            ("ja-stem", Some(Gender::Masc)) => Some("noun.ja.m"),
            ("ja-stem", Some(Gender::Neut)) => Some("noun.ja.n"),
            ("u-stem", Some(Gender::Masc)) => Some("noun.u.m"),
            ("u-stem", Some(Gender::Fem)) => Some("noun.u.f"),
            ("u-stem", Some(Gender::Neut)) => Some("noun.u.n"),
            ("īn-stem", _) => Some("noun.in.f"),
            ("z-stem", _) => Some("noun.z.n"),
            ("ī/jō-stem", _) => Some("noun.i-jo.f"),
            ("r-stem", _) => Some("noun.r"),
            _ => None,
        };
        if let Some(id) = mapped {
            return ClassInfo {
                class_id: Some(id.to_owned()),
                unmapped: None,
                needs_override_review: false,
            };
        }
    }

    if class_tags.is_empty() && templates.contains("gem-decl-noun") {
        return ClassInfo {
            class_id: Some("noun.root".to_owned()),
            unmapped: None,
            needs_override_review: true,
        };
    }

    ClassInfo {
        class_id: None,
        unmapped: Some(format!(
            "noun:templates={:?},class_tags={:?},gender={gender:?}",
            templates.iter().copied().collect::<Vec<_>>(),
            class_tags.iter().copied().collect::<Vec<_>>()
        )),
        needs_override_review: false,
    }
}

fn map_adj_class(
    templates: &BTreeSet<&str>,
    class_tags: &BTreeSet<&str>,
) -> (Option<String>, Option<String>) {
    for tpl in [
        "gem-decl-adj-a",
        "gem-decl-adj-i",
        "gem-decl-adj-u",
        "gem-decl-adj-n",
        "gem-decl-adj-in",
    ] {
        if templates.contains(tpl) {
            let id = tpl.replace("gem-decl-adj-", "adj.");
            return (Some(id), None);
        }
    }
    if class_tags.len() == 1
        && let Some(&tag) = class_tags.iter().next()
    {
        let mapped = match tag {
            "a-stem" => Some("adj.a"),
            "i-stem" => Some("adj.i"),
            "ja-stem" => Some("adj.ja"),
            "u-stem" => Some("adj.u"),
            "n-stem" => Some("adj.n"),
            "an/īn-stem" => Some("adj.in"),
            _ => None,
        };
        if let Some(id) = mapped {
            return (Some(id.to_owned()), None);
        }
    }
    (
        None,
        Some(format!(
            "adj:templates={:?},class_tags={:?}",
            templates.iter().copied().collect::<Vec<_>>(),
            class_tags.iter().copied().collect::<Vec<_>>()
        )),
    )
}

fn map_verb_class(rec: &RawRecord, templates: &BTreeSet<&str>) -> (Option<String>, Option<String>) {
    if templates.len() == 1
        && let Some(&tpl_name) = templates.iter().next()
    {
        match tpl_name {
            "gem-conj-wk1" => return (Some("verb.wk.1".to_owned()), None),
            "gem-conj-wk2" => return (Some("verb.wk.2".to_owned()), None),
            "gem-conj-wk3" => return (Some("verb.wk.3".to_owned()), None),
            "gem-conj-wk4" => return (Some("verb.wk.4".to_owned()), None),
            "gem-conj-pp" => return (Some("verb.pp".to_owned()), None),
            "gem-conj-irreg" => return (Some("verb.irreg".to_owned()), None),
            "gem-conj-st" => {
                if let Some(cls) = rec
                    .inflection_templates
                    .iter()
                    .find(|t| t.name == "gem-conj-st")
                    .and_then(|t| template_arg(t, "class"))
                {
                    let base = cls.trim_end_matches(|c: char| c.is_ascii_alphabetic());
                    if matches!(base, "1" | "2" | "3" | "4" | "5" | "6" | "7") {
                        return (Some(format!("verb.st.{base}")), None);
                    }
                }
            }
            "gem-conj-st-j" => {
                if let Some(cls) = rec
                    .inflection_templates
                    .iter()
                    .find(|t| t.name == "gem-conj-st-j")
                    .and_then(|t| template_arg(t, "class"))
                {
                    let base = cls.trim_end_matches(|c: char| c.is_ascii_alphabetic());
                    if matches!(base, "5" | "6" | "7") {
                        return (Some(format!("verb.st-j.{base}")), None);
                    }
                }
            }
            _ => {}
        }
    }

    (
        None,
        Some(format!(
            "verb:templates={:?}",
            templates.iter().copied().collect::<Vec<_>>()
        )),
    )
}

fn has_non_vowel(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(
            c,
            'a' | 'á'
                | 'e'
                | 'é'
                | 'i'
                | 'í'
                | 'o'
                | 'ó'
                | 'u'
                | 'ú'
                | 'y'
                | 'ý'
                | 'æ'
                | 'ǽ'
                | 'ø'
                | 'ǿ'
                | 'œ'
                | 'ǫ'
        )
    })
}

/// Maps Old Norse adjectives without a full Wiktionary table only when the subclass meets the
/// 98% cell accuracy threshold against Wiktionary (`adj.a` for `-ligr` and `adj.al` for
/// disyllabic `-all`). Adjectives with Wiktionary `non-decl-cell` or `table-tags` tables still
/// receive their exact Wiktionary forms directly with `FormOrigin::Wiktionary`.
fn map_non_adj_class(word: &str) -> ClassInfo {
    let lemma: String = word.trim().nfc().collect();
    let class_id = if lemma.ends_with("ligr") {
        Some("adj.a".to_owned())
    } else if let Some(stem) = lemma.strip_suffix("all")
        && has_non_vowel(stem)
    {
        Some("adj.al".to_owned())
    } else {
        None
    };
    ClassInfo {
        class_id,
        unmapped: None,
        needs_override_review: false,
    }
}

fn map_non_noun_class(word: &str, templates: &BTreeSet<&str>) -> ClassInfo {
    let lemma: String = word.trim().nfc().collect();
    let decl_tpls: Vec<&str> = templates
        .iter()
        .copied()
        .filter(|t| {
            t.starts_with("non-decl-m-")
                || t.starts_with("non-decl-n-")
                || t.starts_with("non-decl-f-")
        })
        .collect();
    if decl_tpls.len() == 1 {
        let mapped = match decl_tpls[0] {
            "non-decl-m-a" => {
                if lemma.ends_with("nn") {
                    Some("noun.a-nn.m")
                } else if lemma.ends_with("ll") {
                    Some("noun.a-ll.m")
                } else if lemma.ends_with("ss") {
                    Some("noun.a-ss.m")
                } else {
                    Some("noun.a.m")
                }
            }
            "non-decl-n-a" => Some("noun.a.n"),
            "non-decl-m-ja" => Some("noun.ja.m"),
            "non-decl-n-ja" => {
                if lemma.ends_with('i') {
                    Some("noun.ja.n")
                } else {
                    Some("noun.ja-short.n")
                }
            }
            "non-decl-m-wa" => Some("noun.wa.m"),
            "non-decl-n-wa" => Some("noun.wa.n"),
            "non-decl-f-o" => {
                if lemma.ends_with("ing") || lemma.ends_with("ung") {
                    Some("noun.o-ing.f")
                } else {
                    Some("noun.o.f")
                }
            }
            "non-decl-f-o2" => Some("noun.o2.f"),
            "non-decl-f-jo" => {
                if lemma.ends_with('r') {
                    Some("noun.jo.f")
                } else {
                    Some("noun.jo-short.f")
                }
            }
            "non-decl-f-wo" => Some("noun.wo.f"),
            "non-decl-m-i1" => Some("noun.i1.m"),
            "non-decl-m-i2" => Some("noun.i2.m"),
            "non-decl-m-i3" => Some("noun.i3.m"),
            "non-decl-f-i" => {
                if lemma.ends_with("an") {
                    Some("noun.i-an.f")
                } else {
                    Some("noun.i.f")
                }
            }
            "non-decl-m-u" => Some("noun.u.m"),
            "non-decl-m-an" => Some("noun.an.m"),
            "non-decl-n-an" => Some("noun.an.n"),
            "non-decl-f-on" => Some("noun.on.f"),
            "non-decl-f-jon" => Some("noun.jon.f"),
            "non-decl-f-won" => Some("noun.won.f"),
            "non-decl-f-in" => Some("noun.in.f"),
            "non-decl-f-c" => Some("noun.c.f"),
            "non-decl-m-c1" => Some("noun.c1.m"),
            "non-decl-m-c2" => Some("noun.c2.m"),
            "non-decl-m-nd" => Some("noun.nd.m"),
            "non-decl-m-r" => Some("noun.r.m"),
            "non-decl-f-r" => Some("noun.r.f"),
            _ => None,
        };
        if let Some(id) = mapped {
            return ClassInfo {
                class_id: Some(id.to_owned()),
                unmapped: None,
                needs_override_review: false,
            };
        }
    }
    ClassInfo {
        class_id: None,
        unmapped: if decl_tpls.is_empty() {
            None
        } else {
            Some(format!("non-noun:templates={decl_tpls:?}"))
        },
        needs_override_review: false,
    }
}

fn map_non_verb_class(
    rec: &RawRecord,
    templates: &BTreeSet<&str>,
) -> (Option<String>, Option<String>) {
    let lemma: String = rec.word.trim().nfc().collect();
    let conj_tpls: Vec<&str> = templates
        .iter()
        .copied()
        .filter(|t| t.starts_with("non-conj-weak") || t.starts_with("non-conj-strong"))
        .collect();
    if conj_tpls.len() == 1 {
        let mapped = match conj_tpls[0] {
            "non-conj-weak2" => Some("verb.wk.2"),
            "non-conj-weak2-j" => Some("verb.wk.2.j"),
            "non-conj-weak1-long" => {
                let tpl = rec
                    .inflection_templates
                    .iter()
                    .find(|t| t.name == "non-conj-weak1-long");
                if tpl.is_some_and(|t| template_arg(t, "1j").is_some()) && lemma.ends_with("ja") {
                    Some("verb.wk.1.long.j")
                } else if tpl.is_some_and(|t| template_arg(t, "1v").is_some())
                    && lemma.ends_with("va")
                {
                    Some("verb.wk.1.long.v")
                } else {
                    Some("verb.wk.1.long")
                }
            }
            "non-conj-weak1-short" => Some("verb.wk.1.short"),
            "non-conj-strong" => Some("verb.st"),
            _ => None,
        };
        if let Some(id) = mapped {
            return (Some(id.to_owned()), None);
        }
    }
    if conj_tpls.is_empty() {
        (None, None)
    } else {
        (None, Some(format!("non-verb:templates={conj_tpls:?}")))
    }
}

fn split_non_override_forms(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !matches!(*s, "" | "-" | "\u{2014}" | "\u{2013}" | "?"))
        .map(str::to_owned)
        .collect()
}

fn extract_non_overrides(
    rec: &RawRecord,
    pos: Pos,
    class_id: Option<&str>,
    source: &SourceInput,
    review: &ReviewInput,
) -> Vec<FormOverrideInput> {
    let mut out = Vec::new();
    match (pos, class_id) {
        (Pos::Noun | Pos::Propn, Some("noun.c1.m" | "noun.c2.m" | "noun.r.m" | "noun.r.f")) => {
            const NOUN_SLOTS: [(&str, &str); 16] = [
                ("nsi", "Case=Nom|Definite=Ind|Number=Sing"),
                ("nsd", "Case=Nom|Definite=Def|Number=Sing"),
                ("asi", "Case=Acc|Definite=Ind|Number=Sing"),
                ("asd", "Case=Acc|Definite=Def|Number=Sing"),
                ("dsi", "Case=Dat|Definite=Ind|Number=Sing"),
                ("dsd", "Case=Dat|Definite=Def|Number=Sing"),
                ("gsi", "Case=Gen|Definite=Ind|Number=Sing"),
                ("gsd", "Case=Gen|Definite=Def|Number=Sing"),
                ("npi", "Case=Nom|Definite=Ind|Number=Plur"),
                ("npd", "Case=Nom|Definite=Def|Number=Plur"),
                ("api", "Case=Acc|Definite=Ind|Number=Plur"),
                ("apd", "Case=Acc|Definite=Def|Number=Plur"),
                ("dpi", "Case=Dat|Definite=Ind|Number=Plur"),
                ("dpd", "Case=Dat|Definite=Def|Number=Plur"),
                ("gpi", "Case=Gen|Definite=Ind|Number=Plur"),
                ("gpd", "Case=Gen|Definite=Def|Number=Plur"),
            ];
            if let Some(tpl) = rec
                .inflection_templates
                .iter()
                .find(|t| t.name == "non-decl-blank-full")
            {
                for (arg_key, slot) in NOUN_SLOTS {
                    if let Some(raw) = template_arg(tpl, arg_key) {
                        for form in split_non_override_forms(raw) {
                            out.push(FormOverrideInput {
                                slot: slot.to_owned(),
                                kind: OverrideKind::FullTable,
                                form: Some(form),
                                source: source.clone(),
                                review: review.clone(),
                            });
                        }
                    }
                }
            }
        }
        (Pos::Adj, Some("adj.a")) => {
            let mut seen: BTreeSet<(&'static str, String)> = BTreeSet::new();
            for tpl in &rec.head_templates {
                if tpl.name != "non-adj" {
                    continue;
                }
                for (arg_key, slot) in [("1", "Degree=Cmp"), ("2", "Degree=Sup")] {
                    if let Some(raw) = template_arg(tpl, arg_key) {
                        for form in split_non_override_forms(raw) {
                            if seen.insert((slot, form.clone())) {
                                out.push(FormOverrideInput {
                                    slot: slot.to_owned(),
                                    kind: OverrideKind::Form,
                                    form: Some(form),
                                    source: source.clone(),
                                    review: review.clone(),
                                });
                            }
                        }
                    }
                }
            }
            if seen.is_empty() {
                for fm in &rec.forms {
                    let slot = if fm.tags.iter().any(|t| t == "comparative") {
                        Some("Degree=Cmp")
                    } else if fm.tags.iter().any(|t| t == "superlative") {
                        Some("Degree=Sup")
                    } else {
                        None
                    };
                    if let Some(slot) = slot {
                        for form in split_non_override_forms(&fm.form) {
                            if seen.insert((slot, form.clone())) {
                                out.push(FormOverrideInput {
                                    slot: slot.to_owned(),
                                    kind: OverrideKind::Form,
                                    form: Some(form),
                                    source: source.clone(),
                                    review: review.clone(),
                                });
                            }
                        }
                    }
                }
            }
        }
        (Pos::Verb, Some("verb.st" | "verb.wk.1.short")) => {
            let tpl = rec
                .inflection_templates
                .iter()
                .find(|t| matches!(t.name.as_str(), "non-conj-strong" | "non-conj-weak1-short"));
            let Some(tpl) = tpl else {
                return out;
            };
            let is_strong = tpl.name == "non-conj-strong";
            let has_1i = template_arg(tpl, "1i").is_some();
            let has_3i = is_strong && template_arg(tpl, "3i").is_some();
            let has_2ts = template_arg(tpl, "2t").is_some() || template_arg(tpl, "2s").is_some();
            if !has_1i && !has_3i && !has_2ts {
                return out;
            }
            let mut slot_keys: Vec<(&str, &str, &str)> = Vec::new();
            if has_1i {
                slot_keys.push((
                    "pres_ind_1sg",
                    "Mood=Ind|Number=Sing|Person=1|Tense=Pres|VerbForm=Fin|Voice=Act",
                    "Mood=Ind|Number=Sing|Person=1|Tense=Pres|VerbForm=Fin|Voice=Mid",
                ));
                slot_keys.push((
                    "pres_ind_2sg",
                    "Mood=Ind|Number=Sing|Person=2|Tense=Pres|VerbForm=Fin|Voice=Act",
                    "Mood=Ind|Number=Sing|Person=2|Tense=Pres|VerbForm=Fin|Voice=Mid",
                ));
                slot_keys.push((
                    "pres_ind_3sg",
                    "Mood=Ind|Number=Sing|Person=3|Tense=Pres|VerbForm=Fin|Voice=Act",
                    "Mood=Ind|Number=Sing|Person=3|Tense=Pres|VerbForm=Fin|Voice=Mid",
                ));
            }
            if has_3i {
                slot_keys.extend_from_slice(&[
                    (
                        "past_sub_1sg",
                        "Mood=Sub|Number=Sing|Person=1|Tense=Past|VerbForm=Fin|Voice=Act",
                        "Mood=Sub|Number=Sing|Person=1|Tense=Past|VerbForm=Fin|Voice=Mid",
                    ),
                    (
                        "past_sub_2sg",
                        "Mood=Sub|Number=Sing|Person=2|Tense=Past|VerbForm=Fin|Voice=Act",
                        "Mood=Sub|Number=Sing|Person=2|Tense=Past|VerbForm=Fin|Voice=Mid",
                    ),
                    (
                        "past_sub_3sg",
                        "Mood=Sub|Number=Sing|Person=3|Tense=Past|VerbForm=Fin|Voice=Act",
                        "Mood=Sub|Number=Sing|Person=3|Tense=Past|VerbForm=Fin|Voice=Mid",
                    ),
                    (
                        "past_sub_1pl",
                        "Mood=Sub|Number=Plur|Person=1|Tense=Past|VerbForm=Fin|Voice=Act",
                        "Mood=Sub|Number=Plur|Person=1|Tense=Past|VerbForm=Fin|Voice=Mid",
                    ),
                    (
                        "past_sub_2pl",
                        "Mood=Sub|Number=Plur|Person=2|Tense=Past|VerbForm=Fin|Voice=Act",
                        "Mood=Sub|Number=Plur|Person=2|Tense=Past|VerbForm=Fin|Voice=Mid",
                    ),
                    (
                        "past_sub_3pl",
                        "Mood=Sub|Number=Plur|Person=3|Tense=Past|VerbForm=Fin|Voice=Act",
                        "Mood=Sub|Number=Plur|Person=3|Tense=Past|VerbForm=Fin|Voice=Mid",
                    ),
                ]);
            }
            if has_2ts {
                slot_keys.push((
                    "past_ind_2sg",
                    "Mood=Ind|Number=Sing|Person=2|Tense=Past|VerbForm=Fin|Voice=Act",
                    "Mood=Ind|Number=Sing|Person=2|Tense=Past|VerbForm=Fin|Voice=Mid",
                ));
            }
            for table in rec
                .inflection_templates
                .iter()
                .filter(|t| t.name == "non-conj-table")
            {
                let mode = template_arg(table, "mode").unwrap_or("");
                let is_mid = match mode {
                    "act" => false,
                    "mpass" => true,
                    _ => continue,
                };
                for &(arg_key, act_slot, mid_slot) in &slot_keys {
                    let slot = if is_mid { mid_slot } else { act_slot };
                    if let Some(raw) = template_arg(table, arg_key) {
                        for form in split_non_override_forms(raw) {
                            out.push(FormOverrideInput {
                                slot: slot.to_owned(),
                                kind: OverrideKind::Form,
                                form: Some(form),
                                source: source.clone(),
                                review: review.clone(),
                            });
                        }
                    }
                }
            }
        }
        _ => {}
    }
    out
}

fn class_candidates(rec: &RawRecord, options: &ImportOptions) -> Vec<String> {
    let mut out = Vec::new();
    for tpl in &rec.inflection_templates {
        for class in options.table_classes.get(&tpl.name).into_iter().flatten() {
            let class = match template_arg(tpl, "class") {
                Some(value) => class.replace("{class}", value),
                None if class.contains("{class}") => continue,
                None => class.clone(),
            };
            if !out.contains(&class) {
                out.push(class);
            }
        }
    }
    out
}

fn extract_stems(
    rec: &RawRecord,
    table_reader: TableReader,
) -> (Option<Vec<String>>, Option<String>) {
    for tpl in &rec.inflection_templates {
        if matches!(
            tpl.name.as_str(),
            "non-conj-weak1-long" | "non-conj-weak1-short"
        ) {
            if let (Some(s1), Some(s2)) = (template_arg(tpl, "1"), template_arg(tpl, "2")) {
                return (
                    Some(vec![
                        s1.to_owned(),
                        s2.to_owned(),
                        s2.to_owned(),
                        s2.to_owned(),
                    ]),
                    None,
                );
            }
            continue;
        }
        let expected_count = match tpl.name.as_str() {
            "gem-conj-st" | "gem-conj-st-j" | "non-conj-strong" | "got-conj-st" => 4,
            "gem-conj-pp" | "got-conj-pp" => 3,
            _ => continue,
        };
        let mut slots = Vec::with_capacity(expected_count);
        let mut present = 0usize;
        for idx in 1..=expected_count {
            let val = template_arg(tpl, &idx.to_string()).map(|s| {
                if table_reader == TableReader::Gothic {
                    gothic::transliterate(s.trim_start_matches('*'))
                } else {
                    s.to_owned()
                }
            });
            if val.is_some() {
                present += 1;
            }
            slots.push(val);
        }
        if present == 0 {
            continue;
        }
        if present < expected_count {
            return (
                None,
                Some(format!(
                    "{} has {present} of {expected_count} positional stem args",
                    tpl.name
                )),
            );
        }
        let stems: Vec<String> = slots.into_iter().flatten().collect();
        return (Some(stems), None);
    }
    (None, None)
}

fn map_senses(rec: &RawRecord, source: &SourceInput, review: &ReviewInput) -> Vec<SenseInput> {
    let mut out = Vec::new();
    for sense in &rec.senses {
        let texts = if !sense.glosses.is_empty() {
            &sense.glosses
        } else {
            &sense.raw_glosses
        };
        let mut glosses = Vec::new();
        for g in texts {
            let trimmed = g.trim();
            if !trimmed.is_empty() {
                glosses.push(GlossInput {
                    lang: "en".to_owned(),
                    text: trimmed.to_owned(),
                    source: source.clone(),
                    review: review.clone(),
                });
            }
        }
        if glosses.is_empty() {
            continue;
        }
        out.push(SenseInput {
            id: format!("s{}", out.len() + 1),
            glosses,
            tags: sense.tags.clone(),
        });
    }
    out
}

fn map_wiktionary_forms(rec: &RawRecord, pos: Pos) -> Vec<WiktionaryFormInput> {
    let mut out = Vec::new();
    let mut in_past_block = false;
    let mut saw_pres_marker = false;

    for fm in &rec.forms {
        if fm.tags.iter().any(|t| t == "table-tags") {
            in_past_block = false;
            saw_pres_marker = false;
            continue;
        }
        if fm.tags.iter().any(|t| {
            matches!(
                t.as_str(),
                "inflection-template"
                    | "class"
                    | "alternative"
                    | "canonical"
                    | "error-unrecognized-form"
            )
        }) {
            continue;
        }

        // Update verb tense block state BEFORE filtering bare `-`/`U+2014`/`?` markers so defective
        // cells cannot shift the transition between Present and Past rows.
        let mut tags = fm.tags.clone();
        if pos == Pos::Verb {
            let has_explicit_tense = tags.iter().any(|t| t == "present" || t == "past");
            let is_imp = tags.iter().any(|t| t == "imperative");
            let is_pass = tags.iter().any(|t| t == "passive");
            let is_part_or_inf = tags.iter().any(|t| t == "participle" || t == "infinitive");
            let is_ind_or_sub = tags.iter().any(|t| t == "indicative" || t == "subjunctive");
            let is_active = tags.iter().any(|t| t == "active");

            if is_imp || is_pass {
                saw_pres_marker = true;
                if !has_explicit_tense {
                    tags.push("present".to_owned());
                }
            } else if !is_part_or_inf && !has_explicit_tense && is_ind_or_sub && is_active {
                let is_first_sg_ind = tags.iter().any(|t| t == "first-person")
                    && tags.iter().any(|t| t == "indicative")
                    && tags.iter().any(|t| t == "singular");
                if !in_past_block && saw_pres_marker && is_first_sg_ind {
                    in_past_block = true;
                }
                tags.push(if in_past_block { "past" } else { "present" }.to_owned());
            }
        }

        let form = fm.form.trim();
        if matches!(form, "" | "-" | "\u{2014}" | "\u{2013}" | "?") {
            continue;
        }

        tags.sort();
        tags.dedup();
        let slot = if tags.is_empty() {
            "untagged".to_owned()
        } else {
            tags.join(".")
        };
        out.push(WiktionaryFormInput {
            slot,
            form: form.to_owned(),
        });
    }
    out
}

pub(crate) fn is_non_defective_marker(form: &str) -> bool {
    matches!(form, "-" | "\u{2014}" | "\u{2013}")
}

pub(crate) fn check_non_cell_validity(lemma: &str, raw_form: &str) -> Option<&'static str> {
    let trimmed = raw_form.trim();
    if trimmed.is_empty() || trimmed == "?" || is_non_defective_marker(trimmed) {
        return None;
    }
    if trimmed.contains('{')
        || trimmed.contains('}')
        || trimmed.contains('[')
        || trimmed.contains(']')
    {
        return Some("unexpanded template markup");
    }
    if !lemma.starts_with('-') && trimmed.starts_with('-') && trimmed.len() > 1 {
        return Some("suffix-only cell without full stem");
    }
    if !lemma.contains(' ') && trimmed.contains(' ') {
        return Some("multi-word parse artifact");
    }
    None
}

fn is_non_skipped_tag(tag: &str) -> bool {
    matches!(
        tag,
        "romanization" | "adverb" | "supine" | "oblique" | "preterite"
    )
}

fn expand_non_adj_cell_key(key: &str, strength: &str) -> Vec<&'static str> {
    match (strength, key) {
        ("strong", "gp") => vec![
            "genitive.masculine.plural.strong",
            "feminine.genitive.plural.strong",
            "genitive.neuter.plural.strong",
        ],
        ("weak", "gp") => vec![
            "genitive.masculine.plural.weak",
            "feminine.genitive.plural.weak",
            "genitive.neuter.plural.weak",
        ],
        ("strong", "dp") => vec![
            "dative.masculine.plural.strong",
            "dative.feminine.plural.strong",
            "dative.neuter.plural.strong",
        ],
        ("weak", "dp") => vec![
            "dative.masculine.plural.weak",
            "dative.feminine.plural.weak",
            "dative.neuter.plural.weak",
        ],
        ("strong", "nsm") => vec!["masculine.nominative.singular.strong"],
        ("strong", "nsf") => vec!["feminine.nominative.singular.strong"],
        ("strong", "nsn") => vec!["neuter.nominative.singular.strong"],
        ("strong", "asm") => vec!["accusative.masculine.singular.strong"],
        ("strong", "asf") => vec!["accusative.feminine.singular.strong"],
        ("strong", "asn") => vec!["accusative.neuter.singular.strong"],
        ("strong", "dsm") => vec!["dative.masculine.singular.strong"],
        ("strong", "dsf") => vec!["dative.feminine.singular.strong"],
        ("strong", "dsn") => vec!["dative.neuter.singular.strong"],
        ("strong", "gsm") => vec!["genitive.masculine.singular.strong"],
        ("strong", "gsf") => vec!["feminine.genitive.singular.strong"],
        ("strong", "gsn") => vec!["genitive.neuter.singular.strong"],
        ("strong", "npm") => vec!["masculine.nominative.plural.strong"],
        ("strong", "npf") => vec!["feminine.nominative.plural.strong"],
        ("strong", "npn") => vec!["neuter.nominative.plural.strong"],
        ("strong", "apm") => vec!["accusative.masculine.plural.strong"],
        ("strong", "apf") => vec!["accusative.feminine.plural.strong"],
        ("strong", "apn") => vec!["accusative.neuter.plural.strong"],
        ("weak", "nsm") => vec!["masculine.nominative.singular.weak"],
        ("weak", "nsf") => vec!["feminine.nominative.singular.weak"],
        ("weak", "nsn") => vec!["neuter.nominative.singular.weak"],
        ("weak", "asm") => vec!["accusative.masculine.singular.weak"],
        ("weak", "asf") => vec!["accusative.feminine.singular.weak"],
        ("weak", "asn") => vec!["accusative.neuter.singular.weak"],
        ("weak", "dsm") => vec!["dative.masculine.singular.weak"],
        ("weak", "dsf") => vec!["dative.feminine.singular.weak"],
        ("weak", "dsn") => vec!["dative.neuter.singular.weak"],
        ("weak", "gsm") => vec!["genitive.masculine.singular.weak"],
        ("weak", "gsf") => vec!["feminine.genitive.singular.weak"],
        ("weak", "gsn") => vec!["genitive.neuter.singular.weak"],
        ("weak", "npm") => vec!["masculine.nominative.plural.weak"],
        ("weak", "npf") => vec!["feminine.nominative.plural.weak"],
        ("weak", "npn") => vec!["neuter.nominative.plural.weak"],
        ("weak", "apm") => vec!["accusative.masculine.plural.weak"],
        ("weak", "apf") => vec!["accusative.feminine.plural.weak"],
        ("weak", "apn") => vec!["accusative.neuter.plural.weak"],
        _ => Vec::new(),
    }
}

pub(crate) struct FormBlock<'a> {
    pub(crate) header: &'a str,
    pub(crate) tpl_name: Option<&'a str>,
    pub(crate) rows: &'a [RawForm],
}

pub(crate) fn split_form_blocks(forms: &[RawForm]) -> (&[RawForm], Vec<FormBlock<'_>>) {
    let mut tt_indices = Vec::new();
    for (idx, fm) in forms.iter().enumerate() {
        if fm.tags.iter().any(|t| t == "table-tags") {
            tt_indices.push(idx);
        }
    }
    let Some(&first_tt) = tt_indices.first() else {
        return (forms, Vec::new());
    };
    let pre = &forms[..first_tt];
    let mut blocks = Vec::with_capacity(tt_indices.len());
    for (bi, &start) in tt_indices.iter().enumerate() {
        let end = tt_indices.get(bi + 1).copied().unwrap_or(forms.len());
        let header = forms[start].form.trim();
        let rows = &forms[start + 1..end];
        let tpl_name = rows
            .iter()
            .find(|r| r.tags.iter().any(|t| t == "inflection-template"))
            .map(|r| r.form.trim());
        blocks.push(FormBlock {
            header,
            tpl_name,
            rows,
        });
    }
    (pre, blocks)
}

fn is_noun_declension_block(block: &FormBlock<'_>) -> bool {
    if block
        .tpl_name
        .is_some_and(|n| n.starts_with("non-decl-") && n != "non-decl-cell")
    {
        return true;
    }
    block
        .rows
        .iter()
        .any(|r| r.tags.iter().any(|t| t == "definite" || t == "indefinite"))
}

fn is_mediopassive_verb_block(block: &FormBlock<'_>) -> bool {
    if let Some(inf) = block.rows.iter().find(|r| {
        r.tags.iter().any(|t| t == "infinitive")
            && !r
                .tags
                .iter()
                .any(|t| t == "inflection-template" || t == "class")
    }) {
        let f = inf.form.trim();
        if f.ends_with("sk") || f.ends_with("st") {
            return true;
        }
    }
    let mut total = 0usize;
    let mut mp = 0usize;
    for r in block.rows.iter().take(12) {
        if r.tags.iter().any(|t| {
            matches!(
                t.as_str(),
                "inflection-template" | "class" | "alternative" | "canonical"
            )
        }) {
            continue;
        }
        let f = r.form.trim();
        if f.is_empty() || f == "?" || is_non_defective_marker(f) {
            continue;
        }
        total += 1;
        if f.ends_with("sk") || f.ends_with("zk") || f.ends_with("mk") || f.ends_with("st") {
            mp += 1;
        }
    }
    total > 0 && mp * 2 > total
}

pub(crate) struct NonWiktionaryForms {
    pub(crate) primary: Vec<WiktionaryFormInput>,
    pub(crate) extra: Vec<WiktionaryFormInput>,
    pub(crate) defective_slots: Vec<String>,
    pub(crate) is_defective_table: bool,
    pub(crate) skipped_cells: Vec<(String, String)>,
}

fn map_non_wiktionary_forms(rec: &RawRecord, lemma: &str, pos: Pos) -> NonWiktionaryForms {
    let mut out = Vec::new();
    let mut extra = Vec::new();
    let mut defective_slots = Vec::new();
    let mut skipped_cells = Vec::new();
    let is_defective_table = rec.inflection_templates.iter().any(|t| {
        matches!(
            t.name.as_str(),
            "non-decl-blank-sing"
                | "non-decl-blank-plur"
                | "non-decl-blank-sing-indef"
                | "non-decl-blank-plur-indef"
                | "non-conj-blank-active"
                | "non-conj-table-impers"
        ) || template_arg(t, "form")
            .is_some_and(|v| matches!(v, "sing" | "plur" | "sing-indef" | "plur-indef"))
            || template_arg(t, "voice").is_some_and(|v| v == "active")
            || template_arg(t, "personal").is_some_and(|v| v == "no")
    });

    let (pre_rows, blocks) = split_form_blocks(&rec.forms);

    match pos {
        Pos::Noun | Pos::Propn => {
            let mut seen_pairs: BTreeSet<(String, String)> = BTreeSet::new();
            for block in &blocks {
                for fm in block.rows {
                    if fm.tags.iter().any(|t| {
                        matches!(
                            t.as_str(),
                            "inflection-template"
                                | "class"
                                | "alternative"
                                | "canonical"
                                | "error-unrecognized-form"
                        )
                    }) {
                        continue;
                    }
                    let mut tags = fm.tags.clone();
                    tags.retain(|t| !is_non_skipped_tag(t));
                    if tags.is_empty() {
                        continue;
                    }
                    tags.sort();
                    tags.dedup();
                    let slot = tags.join(".");
                    let form = fm.form.trim();
                    if is_non_defective_marker(form) {
                        if !defective_slots.contains(&slot) {
                            defective_slots.push(slot);
                        }
                        continue;
                    }
                    if form.is_empty() || form == "?" {
                        if form == "?" {
                            skipped_cells
                                .push((form.to_owned(), format!("uncertain cell at {slot}")));
                        }
                        continue;
                    }
                    if let Some(reason) = check_non_cell_validity(lemma, form) {
                        skipped_cells.push((form.to_owned(), reason.to_owned()));
                        continue;
                    }
                    let norm: String = form.nfc().collect();
                    if seen_pairs.insert((slot.clone(), norm.clone())) {
                        out.push(WiktionaryFormInput { slot, form: norm });
                    }
                }
            }
        }
        Pos::Verb => {
            let mut act_blocks: Vec<&FormBlock<'_>> = Vec::new();
            let mut mid_blocks: Vec<&FormBlock<'_>> = Vec::new();
            for (bi, block) in blocks.iter().enumerate() {
                if is_noun_declension_block(block) {
                    skipped_cells.push((
                        format!("table#{} ({})", bi + 1, block.tpl_name.unwrap_or("unknown")),
                        "mismatched noun declension table on verb".to_owned(),
                    ));
                    continue;
                }
                if is_mediopassive_verb_block(block) {
                    mid_blocks.push(block);
                } else {
                    act_blocks.push(block);
                }
            }

            let mut seen_pairs: BTreeSet<(String, String)> = BTreeSet::new();
            let mut process_verb_block =
                |block: &FormBlock<'_>,
                 is_mid: bool,
                 out: &mut Vec<WiktionaryFormInput>,
                 defective_slots: &mut Vec<String>,
                 skipped_cells: &mut Vec<(String, String)>| {
                    let mut in_past_block = false;
                    let mut saw_pres_marker = false;
                    for fm in block.rows {
                        if fm.tags.iter().any(|t| {
                            matches!(
                                t.as_str(),
                                "inflection-template"
                                    | "class"
                                    | "alternative"
                                    | "canonical"
                                    | "error-unrecognized-form"
                            )
                        }) {
                            continue;
                        }
                        let mut tags = fm.tags.clone();
                        tags.retain(|t| {
                            !is_non_skipped_tag(t) && t != "active" && t != "mediopassive"
                        });
                        if tags.is_empty() {
                            continue;
                        }
                        let has_tense = tags.iter().any(|t| t == "present" || t == "past");
                        let has_ind = tags.iter().any(|t| t == "indicative");
                        let has_sub = tags.iter().any(|t| t == "subjunctive");
                        let has_imp = tags.iter().any(|t| t == "imperative");
                        let has_part = tags.iter().any(|t| t == "participle");
                        let has_inf = tags.iter().any(|t| t == "infinitive");
                        let has_person = tags.iter().any(|t| {
                            matches!(
                                t.as_str(),
                                "first-person" | "second-person" | "third-person"
                            )
                        });
                        let has_num = tags.iter().any(|t| t == "singular" || t == "plural");

                        if has_imp
                            || (has_person
                                && has_num
                                && !has_ind
                                && !has_sub
                                && !has_tense
                                && !has_part
                                && !has_inf)
                            || (has_person
                                && has_num
                                && !has_ind
                                && !has_sub
                                && !has_part
                                && !has_inf
                                && tags.iter().any(|t| t == "present"))
                        {
                            saw_pres_marker = true;
                            if !has_imp {
                                tags.push("imperative".to_owned());
                            }
                            if !has_tense {
                                tags.push("present".to_owned());
                            }
                        } else if !has_part && !has_inf && !has_tense && (has_ind || has_sub) {
                            let is_first_sg_ind = tags.iter().any(|t| t == "first-person")
                                && has_ind
                                && tags.iter().any(|t| t == "singular");
                            if !in_past_block && saw_pres_marker && is_first_sg_ind {
                                in_past_block = true;
                            }
                            tags.push(if in_past_block { "past" } else { "present" }.to_owned());
                        } else if has_part && tags.iter().any(|t| t == "present") {
                            saw_pres_marker = true;
                        }

                        if is_mid {
                            tags.push("mediopassive".to_owned());
                        } else if !has_part
                            && !has_inf
                            && (has_ind || has_sub || tags.iter().any(|t| t == "imperative"))
                        {
                            tags.push("active".to_owned());
                        }

                        tags.sort();
                        tags.dedup();
                        let slot = tags.join(".");
                        let form = fm.form.trim();
                        if is_non_defective_marker(form) {
                            if !defective_slots.contains(&slot) {
                                defective_slots.push(slot);
                            }
                            continue;
                        }
                        if form.is_empty() || form == "?" {
                            if form == "?" {
                                skipped_cells
                                    .push((form.to_owned(), format!("uncertain cell at {slot}")));
                            }
                            continue;
                        }
                        if let Some(reason) = check_non_cell_validity(lemma, form) {
                            skipped_cells.push((form.to_owned(), reason.to_owned()));
                            continue;
                        }
                        let norm: String = form.nfc().collect();
                        if seen_pairs.insert((slot.clone(), norm.clone())) {
                            out.push(WiktionaryFormInput { slot, form: norm });
                        }
                    }
                };

            for act in act_blocks {
                process_verb_block(
                    act,
                    false,
                    &mut out,
                    &mut defective_slots,
                    &mut skipped_cells,
                );
            }
            for mid in mid_blocks {
                process_verb_block(
                    mid,
                    true,
                    &mut out,
                    &mut defective_slots,
                    &mut skipped_cells,
                );
            }
        }
        Pos::Adj => {
            // 1. Merge all positive strong/weak blocks from `rec.forms` (e.g. blár, ungr, ǫflugr).
            let mut saw_strong = false;
            let mut saw_weak = false;
            let mut seen_adj_pairs: BTreeSet<(String, String)> = BTreeSet::new();
            for (bi, block) in blocks.iter().enumerate() {
                if is_noun_declension_block(block) {
                    skipped_cells.push((
                        format!("table#{}", bi + 1),
                        "mismatched noun declension table on adjective".to_owned(),
                    ));
                    continue;
                }
                let strength_tag = match block.header {
                    "strong" => {
                        saw_strong = true;
                        Some("strong")
                    }
                    "weak" => {
                        saw_weak = true;
                        Some("weak")
                    }
                    _ => continue,
                };
                if let Some(st) = strength_tag {
                    for fm in block.rows {
                        if fm.tags.iter().any(|t| {
                            matches!(
                                t.as_str(),
                                "inflection-template"
                                    | "class"
                                    | "alternative"
                                    | "canonical"
                                    | "error-unrecognized-form"
                                    | "comparative"
                                    | "superlative"
                            )
                        }) {
                            continue;
                        }
                        let mut tags = fm.tags.clone();
                        tags.retain(|t| !is_non_skipped_tag(t) && t != "positive");
                        if tags.is_empty() {
                            continue;
                        }
                        if !tags.iter().any(|t| t == "strong" || t == "weak") {
                            tags.push(st.to_owned());
                        }
                        tags.sort();
                        tags.dedup();
                        let slot = tags.join(".");
                        let form = fm.form.trim();
                        if is_non_defective_marker(form) {
                            if !defective_slots.contains(&slot) {
                                defective_slots.push(slot);
                            }
                            continue;
                        }
                        if form.is_empty() || form == "?" {
                            if form == "?" {
                                skipped_cells
                                    .push((form.to_owned(), format!("uncertain cell at {slot}")));
                            }
                            continue;
                        }
                        if let Some(reason) = check_non_cell_validity(lemma, form) {
                            skipped_cells.push((form.to_owned(), reason.to_owned()));
                            continue;
                        }
                        let norm: String = form.nfc().collect();
                        if seen_adj_pairs.insert((slot.clone(), norm.clone())) {
                            extra.push(WiktionaryFormInput { slot, form: norm });
                        }
                    }
                }
            }

            // 2. Builder-side `non-decl-cell` positive tables (471 adjectives like kaldr, góðr, harðr, dauðr).
            let skip_cell_str = saw_strong;
            let skip_cell_wk = saw_weak;
            for tpl in &rec.inflection_templates {
                if tpl.name != "non-decl-cell" {
                    continue;
                }
                let Some(mode) = template_arg(tpl, "3") else {
                    continue;
                };
                let Some(cell_key) = template_arg(tpl, "2") else {
                    continue;
                };
                let strength = match mode {
                    "str" => {
                        if skip_cell_str {
                            continue;
                        }
                        "strong"
                    }
                    "wk" => {
                        if skip_cell_wk {
                            continue;
                        }
                        "weak"
                    }
                    _ => continue,
                };
                let raw_val = tpl
                    .args
                    .get("1")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                let slots = expand_non_adj_cell_key(cell_key, strength);
                if slots.is_empty() {
                    continue;
                }
                if raw_val.is_empty() || is_non_defective_marker(raw_val) {
                    if is_non_defective_marker(raw_val) {
                        for sl in slots {
                            let sl_owned = sl.to_owned();
                            if !defective_slots.contains(&sl_owned) {
                                defective_slots.push(sl_owned);
                            }
                        }
                    }
                    continue;
                }
                for part in raw_val.split(',') {
                    let form = part.trim();
                    if form.is_empty() || form == "?" || is_non_defective_marker(form) {
                        continue;
                    }
                    if let Some(reason) = check_non_cell_validity(lemma, form) {
                        skipped_cells.push((form.to_owned(), reason.to_owned()));
                        continue;
                    }
                    let norm: String = form.nfc().collect();
                    for sl in &slots {
                        if seen_adj_pairs.insert(((*sl).to_owned(), norm.clone())) {
                            extra.push(WiktionaryFormInput {
                                slot: (*sl).to_owned(),
                                form: norm.clone(),
                            });
                        }
                    }
                }
            }

            // 3. Headword comparative / superlative forms (`non-adj` args 1/2, else pre-table `forms`).
            let mut saw_cmp = false;
            let mut saw_sup = false;
            for tpl in &rec.head_templates {
                if tpl.name != "non-adj" {
                    continue;
                }
                for (arg_key, slot, flag) in [
                    ("1", "comparative", &mut saw_cmp),
                    ("2", "superlative", &mut saw_sup),
                ] {
                    if let Some(raw) = template_arg(tpl, arg_key) {
                        for form in split_non_override_forms(raw) {
                            if let Some(reason) = check_non_cell_validity(lemma, &form) {
                                skipped_cells.push((form, reason.to_owned()));
                                continue;
                            }
                            *flag = true;
                            extra.push(WiktionaryFormInput {
                                slot: slot.to_owned(),
                                form: form.nfc().collect(),
                            });
                        }
                    }
                }
            }
            if !saw_cmp || !saw_sup {
                for fm in pre_rows {
                    if fm.tags.iter().any(|t| t == "comparative") && !saw_cmp {
                        for form in split_non_override_forms(&fm.form) {
                            if check_non_cell_validity(lemma, &form).is_none() {
                                extra.push(WiktionaryFormInput {
                                    slot: "comparative".to_owned(),
                                    form: form.nfc().collect(),
                                });
                            }
                        }
                    } else if fm.tags.iter().any(|t| t == "superlative") && !saw_sup {
                        for form in split_non_override_forms(&fm.form) {
                            if check_non_cell_validity(lemma, &form).is_none() {
                                extra.push(WiktionaryFormInput {
                                    slot: "superlative".to_owned(),
                                    form: form.nfc().collect(),
                                });
                            }
                        }
                    }
                }
            }
        }
        _ => {}
    }

    NonWiktionaryForms {
        primary: out,
        extra,
        defective_slots,
        is_defective_table,
        skipped_cells,
    }
}

fn map_etymology(
    rec: &RawRecord,
    entry_lang: &str,
    options: &ImportOptions,
    source: &SourceInput,
    review: &ReviewInput,
) -> (EtymologyInput, usize) {
    let mut links = Vec::new();
    let mut skipped_non_cognates = 0usize;

    for tpl in &rec.etymology_templates {
        if matches!(tpl.name.as_str(), "ncog" | "noncog") {
            skipped_non_cognates += 1;
            continue;
        }

        if tpl.name == "unc" {
            let linked_term = template_arg(tpl, "3").or_else(|| template_arg(tpl, "4"));
            let (lang, term, gloss) = if let Some(t) = linked_term {
                let l = template_arg(tpl, "2")
                    .or_else(|| template_arg(tpl, "1"))
                    .unwrap_or(entry_lang);
                let g = template_arg(tpl, "t")
                    .or_else(|| template_arg(tpl, "gloss"))
                    .map(str::to_owned);
                (l, Some(t.to_owned()), g)
            } else {
                let l = template_arg(tpl, "1").unwrap_or(entry_lang);
                let g = template_arg(tpl, "t")
                    .or_else(|| template_arg(tpl, "gloss"))
                    .or_else(|| template_arg(tpl, "2"))
                    .map(str::to_owned);
                (l, None, g)
            };
            links.push(EtymologyLinkInput {
                relation: EtymologyRelation::Uncertain,
                lang: lang.to_owned(),
                term,
                gloss,
                target_id: None,
                source: source.clone(),
                review: review.clone(),
            });
            continue;
        }

        if tpl.name == "etymon" && options.etymon_templates {
            for (relation, lang, term) in etymon_parents(tpl) {
                links.push(EtymologyLinkInput {
                    relation,
                    lang: lang.to_owned(),
                    term: Some(term.to_owned()),
                    gloss: None,
                    target_id: None,
                    source: source.clone(),
                    review: review.clone(),
                });
            }
            continue;
        }

        let (relation, lang, term, gloss_arg4) = match tpl.name.as_str() {
            "inh" => (
                EtymologyRelation::Inherited,
                template_arg(tpl, "2"),
                template_arg(tpl, "3")
                    .or_else(|| template_arg(tpl, "4"))
                    .or_else(|| template_arg(tpl, "tr")),
                None,
            ),
            "inh+" if options.plus_etymology_templates => (
                EtymologyRelation::Inherited,
                template_arg(tpl, "2"),
                template_arg(tpl, "3")
                    .or_else(|| template_arg(tpl, "4"))
                    .or_else(|| template_arg(tpl, "tr")),
                None,
            ),
            "der" => (
                EtymologyRelation::Derived,
                template_arg(tpl, "2"),
                template_arg(tpl, "3")
                    .or_else(|| template_arg(tpl, "4"))
                    .or_else(|| template_arg(tpl, "tr")),
                None,
            ),
            "der+" if options.plus_etymology_templates => (
                EtymologyRelation::Derived,
                template_arg(tpl, "2"),
                template_arg(tpl, "3")
                    .or_else(|| template_arg(tpl, "4"))
                    .or_else(|| template_arg(tpl, "tr")),
                None,
            ),
            "bor" => (
                EtymologyRelation::Borrowed,
                template_arg(tpl, "2"),
                template_arg(tpl, "3")
                    .or_else(|| template_arg(tpl, "4"))
                    .or_else(|| template_arg(tpl, "tr")),
                None,
            ),
            "cog" => (
                EtymologyRelation::Cognate,
                template_arg(tpl, "1"),
                template_arg(tpl, "2")
                    .or_else(|| template_arg(tpl, "3"))
                    .or_else(|| template_arg(tpl, "tr")),
                template_arg(tpl, "4"),
            ),
            _ => continue,
        };
        let (Some(lang), Some(term)) = (lang, term) else {
            continue;
        };
        let gloss = template_arg(tpl, "t")
            .or_else(|| template_arg(tpl, "gloss"))
            .or(gloss_arg4)
            .map(str::to_owned);
        links.push(EtymologyLinkInput {
            relation,
            lang: lang.to_owned(),
            term: Some(term.to_owned()),
            gloss,
            target_id: None,
            source: source.clone(),
            review: review.clone(),
        });
    }

    if options.etymon_templates {
        drop_repeated_links(&mut links);
    }

    let mut descendants = Vec::new();
    for d in &rec.descendants {
        collect_descendants(d, source, review, &mut descendants);
    }

    (
        EtymologyInput {
            text: if options.etymon_templates {
                rec.etymology_text
                    .as_deref()
                    .and_then(|text| without_etymology_tree(text, &rec.word))
                    .map(str::to_owned)
            } else {
                rec.etymology_text.clone()
            },
            links,
            descendants,
        },
        skipped_non_cognates,
    )
}

/// Parents in `{{etymon|got|:inh|gem-pro:*gebaną<id:to give>}}`. A keyword applies to every
/// argument up to the next keyword. Affixes and other keywords name no parent in another language.
fn etymon_parents(tpl: &RawTemplate) -> Vec<(EtymologyRelation, &str, &str)> {
    let mut parents = Vec::new();
    let mut relation = None;
    for value in (2..).map_while(|n: usize| template_arg(tpl, &n.to_string())) {
        if let Some(keyword) = value.strip_prefix(':') {
            relation = match keyword {
                "inh" => Some(EtymologyRelation::Inherited),
                "der" => Some(EtymologyRelation::Derived),
                "bor" => Some(EtymologyRelation::Borrowed),
                _ => None,
            };
            continue;
        }
        let bare = value.split('<').next().unwrap_or(value);
        if let (Some(relation), Some((lang, term))) = (relation, bare.split_once(':'))
            && !term.trim().is_empty()
        {
            parents.push((relation, lang.trim(), term.trim()));
        }
    }
    parents
}

/// Leaves out the drawn tree that `{{etymon|tree=1}}` puts before the prose. Its lines lose their
/// indents in the extract, and the last one names the page itself. `None` when nothing else is left.
fn without_etymology_tree<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let Some(tree) = text.strip_prefix("Etymology tree\n") else {
        return Some(text);
    };
    let mut start = 0;
    for line in tree.split_inclusive('\n') {
        start += line.len();
        let names_page = line
            .trim_end()
            .strip_suffix(word)
            .is_some_and(|before| before.ends_with(' '));
        if names_page {
            return Some(tree[start..].trim()).filter(|prose| !prose.is_empty());
        }
    }
    Some(text)
}

/// Keeps the first link to a word. A page often names the same parent in `{{etymon}}` and in
/// `{{inh}}`, and it can hold `{{etymon}}` twice. A later link with a gloss fills in a missing one.
fn drop_repeated_links(links: &mut Vec<EtymologyLinkInput>) {
    let mut kept: Vec<EtymologyLinkInput> = Vec::with_capacity(links.len());
    for link in links.drain(..) {
        let same = kept
            .iter_mut()
            .find(|k| k.relation == link.relation && k.lang == link.lang && k.term == link.term);
        match same {
            Some(first) if link.term.is_some() => {
                if first.gloss.is_none() {
                    first.gloss = link.gloss;
                }
            }
            _ => kept.push(link),
        }
    }
    *links = kept;
}

fn collect_descendants(
    raw: &RawDescendant,
    source: &SourceInput,
    review: &ReviewInput,
    out: &mut Vec<DescendantInput>,
) {
    let mut children = Vec::new();
    for child in &raw.descendants {
        collect_descendants(child, source, review, &mut children);
    }

    let lang = raw.lang_code.as_deref().unwrap_or("").trim();
    let term = raw.word.as_deref().unwrap_or("").trim();
    if lang.is_empty() || term.is_empty() {
        out.extend(children);
        return;
    }

    let uncertain = raw
        .tags
        .iter()
        .chain(raw.raw_tags.iter())
        .any(|t| t.eq_ignore_ascii_case("uncertain"));

    let roman = raw
        .roman
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    out.push(DescendantInput {
        lang: lang.to_owned(),
        term: term.to_owned(),
        roman,
        target_id: None,
        uncertain,
        source: source.clone(),
        review: review.clone(),
        children,
    });
}
