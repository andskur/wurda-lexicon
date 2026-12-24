//! Wiktextract JSONL importer mapping pinned Kaikki records to Wurda entry inputs.

use std::collections::{BTreeMap, BTreeSet};
use std::io::BufRead;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use unicode_normalization::UnicodeNormalization;
use wurda_lexicon::{AffixKind, EtymologyRelation, Gender, OverrideKind, Pos, ReviewStatus};

use crate::extract::{LineReadError, MAX_JSONL_LINE_BYTES, read_bounded_line};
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
}

/// Returns `true` when `lemma` contains any Unicode Runic character (`U+16A0..=U+16FF`).
pub fn is_runic_headword(lemma: &str) -> bool {
    lemma.chars().any(|c| matches!(c, '\u{16A0}'..='\u{16FF}'))
}

#[derive(Deserialize)]
struct RawRecord {
    word: String,
    lang_code: String,
    pos: String,
    original_title: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_string_or_u64")]
    etymology_number: Option<String>,
    #[serde(default)]
    head_templates: Vec<RawTemplate>,
    #[serde(default)]
    inflection_templates: Vec<RawTemplate>,
    #[serde(default)]
    senses: Vec<RawSense>,
    etymology_text: Option<String>,
    #[serde(default)]
    etymology_templates: Vec<RawTemplate>,
    #[serde(default)]
    descendants: Vec<RawDescendant>,
    #[serde(default)]
    forms: Vec<RawForm>,
}

#[derive(Deserialize)]
struct RawTemplate {
    name: String,
    #[serde(default)]
    args: BTreeMap<String, serde_json::Value>,
}

#[derive(Deserialize)]
struct RawSense {
    #[serde(default)]
    glosses: Vec<String>,
    #[serde(default)]
    raw_glosses: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
}

#[derive(Deserialize)]
struct RawForm {
    form: String,
    #[serde(default)]
    tags: Vec<String>,
}

#[derive(Deserialize)]
struct RawDescendant {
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
    };

    let mut line_no = 0usize;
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

        if options.skip_form_of && is_form_of_record(&rec) {
            report.skipped_form_of += 1;
            continue;
        }

        match map_record(&rec, &key, config, options) {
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
                    word: rec.word,
                    page,
                    pos: rec.pos,
                    etymology_number: etym_num,
                    reason,
                });
            }
        }
    }

    Ok(report)
}

fn map_record(
    rec: &RawRecord,
    key: &ImportKey,
    config: &ImportConfig,
    options: &ImportOptions,
) -> Result<MapOutcome, String> {
    let lemma_raw = rec.word.trim();
    let lemma_stripped = lemma_raw.strip_prefix('*').unwrap_or(lemma_raw);
    let lemma: String = lemma_stripped.nfc().collect();
    if lemma.is_empty() {
        return Err("empty lemma".to_owned());
    }

    let (pos, affix) = map_pos(&rec.pos).ok_or_else(|| format!("unmapped pos: {}", rec.pos))?;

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

    let gender_val = extract_gender(rec, pos, options);
    let gender = gender_val.map(|g| FactInput {
        value: g,
        source: source.clone(),
        review: review.clone(),
    });

    let class_info = map_class(rec, pos, gender_val, options);
    let class = class_info.class_id.as_ref().map(|c| FactInput {
        value: c.clone(),
        source: source.clone(),
        review: review.clone(),
    });

    let overrides =
        extract_non_overrides(rec, pos, class_info.class_id.as_deref(), &source, &review);

    let (stem_vals, stem_warning) = extract_stems(rec);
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

    let senses = map_senses(rec, &source, &review);
    if senses.is_empty() {
        return Err("no English glosses in senses".to_owned());
    }

    let wiktionary_forms = map_wiktionary_forms(rec, pos);
    let (etymology, skipped_non_cognates) = map_etymology(rec, &config.lang_code, &source, &review);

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
    })
}

fn percent_encode_wiki_path(page: &str) -> String {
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

fn map_pos(pos: &str) -> Option<(Pos, Option<AffixKind>)> {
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

fn template_arg<'a>(tpl: &'a RawTemplate, key: &str) -> Option<&'a str> {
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
        } else if tpl.name == "head" && rec.lang_code != "gem-pro" {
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

struct ClassInfo {
    class_id: Option<String>,
    unmapped: Option<String>,
    needs_override_review: bool,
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
        if pos == Pos::Adj {
            let has_non_adj = rec.head_templates.iter().any(|t| t.name == "non-adj");
            let lemma: String = rec.word.trim().nfc().collect();
            if has_non_adj && lemma.ends_with('r') {
                return ClassInfo {
                    class_id: Some("adj.a".to_owned()),
                    unmapped: None,
                    needs_override_review: false,
                };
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
            if rec.lang_code == "non" {
                map_non_noun_class(&rec.word, &templates)
            } else {
                map_noun_class(&templates, &class_tags, gender)
            }
        }
        Pos::Adj | Pos::Det | Pos::Num => {
            let (class_id, unmapped) = if pos == Pos::Adj
                && (rec.head_templates.iter().any(|t| t.name == "non-adj")
                    || templates.contains("non-decl-cell"))
            {
                let lemma: String = rec.word.trim().nfc().collect();
                if lemma.ends_with('r') {
                    (Some("adj.a".to_owned()), None)
                } else {
                    (None, None)
                }
            } else if rec.lang_code == "non" {
                (None, None)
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
            let (class_id, unmapped) = if rec.lang_code == "non" {
                map_non_verb_class(&templates)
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
            "non-decl-f-o" => Some("noun.o.f"),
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
            "non-decl-f-i" => Some("noun.i.f"),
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

fn map_non_verb_class(templates: &BTreeSet<&str>) -> (Option<String>, Option<String>) {
    let conj_tpls: Vec<&str> = templates
        .iter()
        .copied()
        .filter(|t| t.starts_with("non-conj-weak") || t.starts_with("non-conj-strong"))
        .collect();
    if conj_tpls.len() == 1 {
        let mapped = match conj_tpls[0] {
            "non-conj-weak2" => Some("verb.wk.2"),
            "non-conj-weak2-j" => Some("verb.wk.2.j"),
            "non-conj-weak1-long" => Some("verb.wk.1.long"),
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
    if rec.lang_code != "non" {
        return Vec::new();
    }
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

fn extract_stems(rec: &RawRecord) -> (Option<Vec<String>>, Option<String>) {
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
            "gem-conj-st" | "gem-conj-st-j" | "non-conj-strong" => 4,
            "gem-conj-pp" => 3,
            _ => continue,
        };
        let mut slots = Vec::with_capacity(expected_count);
        let mut present = 0usize;
        for idx in 1..=expected_count {
            let val = template_arg(tpl, &idx.to_string()).map(str::to_owned);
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

fn map_etymology(
    rec: &RawRecord,
    entry_lang: &str,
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

        let (relation, lang, term, gloss_arg4) = match tpl.name.as_str() {
            "inh" => (
                EtymologyRelation::Inherited,
                template_arg(tpl, "2"),
                template_arg(tpl, "3")
                    .or_else(|| template_arg(tpl, "4"))
                    .or_else(|| template_arg(tpl, "tr")),
                None,
            ),
            "inh+" if entry_lang != "gem-pro" => (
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
            "der+" if entry_lang != "gem-pro" => (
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

    let mut descendants = Vec::new();
    for d in &rec.descendants {
        collect_descendants(d, source, review, &mut descendants);
    }

    (
        EtymologyInput {
            text: rec.etymology_text.clone(),
            links,
            descendants,
        },
        skipped_non_cognates,
    )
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
