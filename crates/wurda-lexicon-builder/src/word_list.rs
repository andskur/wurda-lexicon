//! Builds a small pack from the word list of a text edition (JSON Lines).
//!
//! Every form in the list stands in a text and carries its places, so nothing is generated here:
//! no paradigm tables, no inflection classes, and no meanings taken from a related language. The
//! pack goes beside the pack of the related language, whose entries the words link to.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use unicode_normalization::is_nfc;
use wurda_alphabet::{Alphabet, WriteRequest};
use wurda_lexicon::{
    AffixKind, DataVersion, EntryMetaRecord, EntryMetaSection, EtymologyRelation, FormOrigin,
    Gender, ManifestError, Pack, PackError, PackSource, Pos, ReleaseManifest, ReviewStatus,
    TextFormRow, TextFormsRecord, TextFormsSection, TextSource, sha256_hex,
};

use crate::build::{BuildError, resolve_cross_pack_links};
use crate::curated::{CuratedError, WorksFile};
use crate::export::{
    ExportError, compress_asset_zst, write_jsonl_export_file, write_sqlite_export_file,
};
use crate::extract::validate_language_tag;
use crate::ids::parse_entry_id;
use crate::pack_writer::{
    EntryInput, EtymologyInput, EtymologyLinkInput, FactInput, FormInput, GlossInput, PackInput,
    PackMetaInput, PackWriter, ReviewInput, SenseInput, SourceInput, WriterError,
};

/// Slot written for words and forms without inflection features, as in the CoNLL-U format.
pub const NO_FEATURES_SLOT: &str = "_";

/// Errors returned while building a pack from a word list.
#[derive(Debug, Error)]
pub enum WordListError {
    /// Filesystem failure.
    #[error("word list I/O error: {0}")]
    Io(#[from] io::Error),
    /// Invalid configuration file.
    #[error("invalid word list configuration: {0}")]
    Config(String),
    /// Invalid line in the word list.
    #[error("word list line {line}: {reason}")]
    Line {
        /// One-based line number.
        line: usize,
        /// What is wrong with the line.
        reason: String,
    },
    /// The works catalogue could not be read.
    #[error(transparent)]
    Works(#[from] CuratedError),
    /// The pack could not be written.
    #[error(transparent)]
    Writer(#[from] WriterError),
    /// The written or the related pack could not be read.
    #[error(transparent)]
    Pack(#[from] PackError),
    /// Links to the related pack could not be resolved.
    #[error(transparent)]
    Links(#[from] BuildError),
    /// An export could not be written.
    #[error(transparent)]
    Export(#[from] ExportError),
    /// The manifest draft is invalid.
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    /// The pack is larger than allowed.
    #[error("pack is {actual} bytes, more than the limit of {max}")]
    TooLarge {
        /// Size of the pack.
        actual: usize,
        /// Largest allowed size.
        max: usize,
    },
}

/// Configuration beside the word list (`word-list.toml`).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WordListConfig {
    /// Language code of the words.
    pub language: String,
    /// Language code of the pack the words link to.
    pub related_language: String,
    /// Display name of the language.
    pub language_name: String,
    /// Heading for the words beside an entry of the related language.
    pub place_label: String,
    /// Beginnings of the inscription numbers that belong to the same place.
    #[serde(default)]
    pub inscription_prefixes: Vec<String>,
    /// File name of the word list beside the configuration.
    pub words: String,
    /// SHA-256 of the word list.
    pub words_sha256: String,
    /// Key in `sources/works.yaml` of the edition the list was read from.
    pub work: String,
    /// Licence of the pack.
    pub licence: String,
    /// Attribution text of the pack.
    pub attribution: String,
    /// Oldest SDK version that opens the pack.
    pub min_sdk: String,
    /// Texts the forms are cited from.
    pub texts: Vec<TextConfig>,
    /// Sources listed in the pack.
    pub sources: Vec<SourceConfigEntry>,
    /// Rules that respell a headword for the rune rules of the related language.
    pub runes: RuneConfig,
}

/// One text cited by the forms.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextConfig {
    /// Letter that marks the text in the word list.
    pub code: String,
    /// Stable identifier inside the pack.
    pub id: String,
    /// Short display name.
    pub name: String,
    /// Description naming the manuscript.
    pub description: String,
}

/// One source listed in the pack.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceConfigEntry {
    /// Stable identifier, a key of `sources/works.yaml`.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Licence or rights statement.
    pub licence: String,
    /// Address of the source.
    pub url: String,
    /// Attribution text.
    pub attribution: String,
}

/// How headwords are respelled for the rune rules.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuneConfig {
    /// Alphabet pairing used to check that each respelled word can be written.
    pub pairing: String,
    /// Letters and groups without a sourced rule: a word with one of them gets no runes.
    pub without_rule: Vec<String>,
    /// Respelling rules, longest `from` first.
    pub spelling: Vec<RuneSpelling>,
}

/// One respelling rule with its source.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuneSpelling {
    /// Letters in the word list.
    pub from: String,
    /// Letters in the notation of the related language.
    pub to: String,
    /// When `true`, the rule applies only before a consonant or at the end of a word.
    #[serde(default)]
    pub before_consonant: bool,
    /// Key in `sources/works.yaml` and paragraph.
    pub source: String,
}

/// One word of the list.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct WordLine {
    id: String,
    lemma: String,
    #[serde(default)]
    printed: Option<String>,
    #[serde(default)]
    also: Vec<String>,
    pos: String,
    #[serde(default)]
    gender: Option<String>,
    #[serde(default = "yes")]
    headword_attested: bool,
    #[serde(default)]
    uncertain: bool,
    #[serde(default)]
    grammar: Option<String>,
    page: u32,
    senses: Vec<SenseLine>,
    #[serde(default)]
    forms: Vec<FormLine>,
    #[serde(default)]
    places_under: Vec<String>,
    #[serde(default)]
    related: Option<RelatedLine>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct SenseLine {
    en: String,
    #[serde(default)]
    sv: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct FormLine {
    form: String,
    text: String,
    #[serde(default)]
    slot: BTreeMap<String, String>,
    #[serde(default)]
    at: Vec<String>,
    #[serde(default)]
    count: Option<u32>,
    #[serde(default)]
    note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RelatedLine {
    term: String,
    gloss: String,
    targets: Vec<String>,
    why: String,
}

const fn yes() -> bool {
    true
}

/// Inputs of [`build_word_list_pack`].
#[derive(Debug, Clone)]
pub struct WordListRequest<'a> {
    /// Path of `word-list.toml`.
    pub config_path: &'a Path,
    /// Path of `sources/works.yaml`.
    pub works_path: &'a Path,
    /// Verified pack of the related language.
    pub related_pack: &'a Path,
    /// Data version (`YYYY.MM.DD-N`).
    pub data_version: &'a str,
    /// Directory for the results.
    pub output_dir: &'a Path,
    /// Optional prefix of the download address in the manifest.
    pub download_base_url: Option<&'a str>,
    /// Largest allowed pack size in bytes.
    pub max_pack_bytes: usize,
}

/// Counts of a word list build, written to `report.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct WordListReport {
    /// Data version of the pack.
    pub data_version: String,
    /// Version of the related pack that the links were checked against.
    pub related_data_version: String,
    /// Number of words.
    pub words: usize,
    /// Number of form lines with a text.
    pub form_lines: usize,
    /// Number of different forms per word and slot.
    pub forms: usize,
    /// Words with an entry in the related pack.
    pub linked_words: usize,
    /// Words with a related word that has no entry of its own in the related pack.
    pub linked_without_entry: Vec<String>,
    /// Entries of the related pack that carry at least one of the words.
    pub related_entries: usize,
    /// Words whose headword does not stand in a text itself.
    pub headword_not_attested: usize,
    /// Words that can be written in runes.
    pub words_with_runes: usize,
    /// Size of the pack in bytes.
    pub pack_bytes: usize,
    /// SHA-256 of the pack.
    pub pack_sha256: String,
}

/// Files and counts produced by [`build_word_list_pack`].
#[derive(Debug, Clone)]
pub struct WordListOutput {
    /// Path of the pack.
    pub pack_path: PathBuf,
    /// Path of the unsigned manifest draft.
    pub manifest_path: PathBuf,
    /// Counts of the build.
    pub report: WordListReport,
}

/// Reads and checks a word list configuration.
pub fn read_word_list_config(path: &Path) -> Result<WordListConfig, WordListError> {
    let text = fs::read_to_string(path)?;
    let config: WordListConfig =
        toml::from_str(&text).map_err(|err| WordListError::Config(err.to_string()))?;
    for lang in [&config.language, &config.related_language] {
        validate_language_tag(lang).map_err(|err| WordListError::Config(err.to_string()))?;
    }
    let mut parts = Path::new(&config.words).components();
    if !matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    ) {
        return Err(WordListError::Config(
            "words must be a file name beside the configuration".to_owned(),
        ));
    }
    if config.texts.is_empty() {
        return Err(WordListError::Config("no texts listed".to_owned()));
    }
    if config.runes.spelling.iter().any(|r| r.from.is_empty())
        || config.runes.without_rule.iter().any(String::is_empty)
    {
        return Err(WordListError::Config("empty rune rule".to_owned()));
    }
    Ok(config)
}

/// Builds the pack, its exports, the manifest draft and `report.json`.
pub fn build_word_list_pack(req: &WordListRequest<'_>) -> Result<WordListOutput, WordListError> {
    DataVersion::parse(req.data_version).map_err(WordListError::Config)?;
    let config = read_word_list_config(req.config_path)?;
    let works = WorksFile::from_yaml_str(
        &fs::read_to_string(req.works_path)?,
        &req.works_path.display().to_string(),
    )?;
    check_works(&config, &works)?;

    let words_path = req.config_path.with_file_name(&config.words);
    let words_text = fs::read_to_string(&words_path)?;
    let actual_sha = sha256_hex(words_text.as_bytes());
    if actual_sha != config.words_sha256 {
        return Err(WordListError::Config(format!(
            "{} has SHA-256 {actual_sha}, the configuration names {}",
            config.words, config.words_sha256
        )));
    }
    let words = read_words(&words_text, &config)?;

    let related = Pack::open(Arc::from(fs::read(req.related_pack)?))?;
    related.verify()?;
    if !related.meta().languages.contains(&config.related_language) {
        return Err(WordListError::Config(format!(
            "the related pack does not hold '{}'",
            config.related_language
        )));
    }
    let alphabet = Alphabet::builtin();

    let mut report = WordListReport {
        data_version: req.data_version.to_owned(),
        related_data_version: related.meta().data_version.clone(),
        words: words.len(),
        ..WordListReport::default()
    };
    let mut entries = Vec::with_capacity(words.len());
    let mut records = Vec::with_capacity(words.len());
    for (idx, word) in words.iter().enumerate() {
        let (entry, rows) = convert_word(word, &config);
        report.form_lines += rows.len();
        report.forms += entry.forms.len();
        if !word.headword_attested {
            report.headword_not_attested += 1;
        }
        if let Some(rel) = &word.related {
            if rel.targets.is_empty() {
                report.linked_without_entry.push(word.id.clone());
            } else {
                report.linked_words += 1;
            }
        }
        let runic_text = runic_text(word, &config.runes, &related).filter(|text| {
            alphabet
                .write(&WriteRequest::new(text, &config.runes.pairing))
                .is_ok()
        });
        if runic_text.is_some() {
            report.words_with_runes += 1;
        }
        records.push(TextFormsRecord {
            entry_idx: idx as u32,
            headword_attested: word.headword_attested,
            uncertain: word.uncertain,
            printed: word.printed.clone(),
            other_headwords: word.also.clone(),
            grammar: word.grammar.clone(),
            runic_text,
            places_under: word.places_under.clone(),
            rows,
        });
        entries.push(entry);
    }

    let cross_links = resolve_cross_pack_links(&mut entries, &related)?;
    report.related_entries = cross_links.buckets.len();
    let entry_meta = EntryMetaSection {
        records: (0..entries.len() as u32)
            .map(|entry_idx| EntryMetaRecord {
                entry_idx,
                dictionary_attested: true,
                no_table_reason: None,
                reconstructed_senses: Vec::new(),
            })
            .collect(),
    };
    let text_forms = TextFormsSection {
        related_language: config.related_language.clone(),
        language_name: config.language_name.clone(),
        place_label: config.place_label.clone(),
        inscription_prefixes: config.inscription_prefixes.clone(),
        texts: config
            .texts
            .iter()
            .map(|t| TextSource {
                id: t.id.clone(),
                name: t.name.clone(),
                description: t.description.clone(),
                work: config.work.clone(),
            })
            .collect(),
        records,
    };
    let input = PackInput {
        meta: PackMetaInput {
            data_version: req.data_version.to_owned(),
            languages: vec![config.language.clone()],
            sources: config
                .sources
                .iter()
                .map(|s| PackSource {
                    id: s.id.clone(),
                    name: s.name.clone(),
                    licence: s.licence.clone(),
                    url: s.url.clone(),
                    attribution: s.attribution.clone(),
                })
                .collect(),
            licence: config.licence.clone(),
            attribution: config.attribution.clone(),
            builder_version: env!("CARGO_PKG_VERSION").to_owned(),
            alphabet_rule_pack: Some(alphabet.rule_pack_version().to_owned()),
            morphology_table_pack: None,
            orthography_majors: BTreeMap::new(),
        },
        entries,
        redirects: Vec::new(),
    };
    let bytes = PackWriter::write_with_text_forms(
        &input,
        None,
        Some(&entry_meta),
        Some(&cross_links),
        Some(&text_forms),
    )?;
    if bytes.len() > req.max_pack_bytes {
        return Err(WordListError::TooLarge {
            actual: bytes.len(),
            max: req.max_pack_bytes,
        });
    }
    report.pack_bytes = bytes.len();
    report.pack_sha256 = sha256_hex(&bytes);
    let opened = Pack::open(Arc::from(bytes.as_slice()))?;
    opened.verify()?;

    fs::create_dir_all(req.output_dir)?;
    let stem = format!("wurda-lexicon-{}-{}", config.language, req.data_version);
    let pack_path = req.output_dir.join(format!("{stem}.wpk"));
    fs::write(&pack_path, &bytes)?;
    let sqlite = req.output_dir.join(format!("{stem}.sqlite"));
    write_sqlite_export_file(&sqlite, &input)?;
    compress_asset_zst(&sqlite, &req.output_dir.join(format!("{stem}.sqlite.zst")))?;
    let jsonl = req.output_dir.join(format!("{stem}.jsonl"));
    write_jsonl_export_file(&jsonl, &input)?;
    compress_asset_zst(&jsonl, &req.output_dir.join(format!("{stem}.jsonl.zst")))?;

    let base_url = req.download_base_url.map_or_else(
        || {
            format!(
                "https://github.com/wurdanet/wurda-lexicon-data/releases/download/{}",
                req.data_version
            )
        },
        str::to_owned,
    );
    let mut manifest_pack = crate::build_manifest_pack(
        format!("lexicon-{}", config.language),
        config.language.as_str(),
        format!("{}/{stem}.wpk", base_url.trim_end_matches('/')),
        &bytes,
        format!("{stem}.wpk.minisig"),
    );
    manifest_pack.format = format!("{}.{}", opened.header().major, opened.header().minor);
    let manifest = ReleaseManifest::new(req.data_version, &config.min_sdk, vec![manifest_pack]);
    let manifest_path = req.output_dir.join("manifest.json");
    fs::write(&manifest_path, manifest.to_json_vec()?)?;
    let report_json = serde_json::to_vec_pretty(&report).map_err(ExportError::from)?;
    fs::write(req.output_dir.join("report.json"), report_json)?;

    Ok(WordListOutput {
        pack_path,
        manifest_path,
        report,
    })
}

fn check_works(config: &WordListConfig, works: &WorksFile) -> Result<(), WordListError> {
    let rune_works = config
        .runes
        .spelling
        .iter()
        .map(|r| r.source.split_whitespace().next().unwrap_or_default());
    for key in std::iter::once(config.work.as_str())
        .chain(config.sources.iter().map(|s| s.id.as_str()))
        .chain(rune_works)
    {
        if !works.works.contains_key(key) {
            return Err(WordListError::Config(format!(
                "'{key}' is not listed in sources/works.yaml"
            )));
        }
    }
    Ok(())
}

/// Parses the list and returns the words sorted by identifier, as the pack stores them.
fn read_words(text: &str, config: &WordListConfig) -> Result<Vec<WordLine>, WordListError> {
    let codes: BTreeSet<&str> = config.texts.iter().map(|t| t.code.as_str()).collect();
    let prefix = format!("{}/", config.language);
    let related_prefix = format!("{}/", config.related_language);
    let mut seen = BTreeSet::new();
    let mut words = Vec::new();
    for (idx, raw) in text.lines().enumerate() {
        let fail = |reason: String| WordListError::Line {
            line: idx + 1,
            reason,
        };
        let word: WordLine = serde_json::from_str(raw).map_err(|err| fail(err.to_string()))?;
        parse_entry_id(&word.id).map_err(|err| fail(err.to_string()))?;
        if !word.id.starts_with(&prefix) {
            return Err(fail(format!(
                "'{}' does not start with '{prefix}'",
                word.id
            )));
        }
        if !seen.insert(word.id.clone()) {
            return Err(fail(format!("'{}' occurs twice", word.id)));
        }
        if word.lemma.trim().is_empty() || !is_nfc(&word.lemma) {
            return Err(fail("the headword is empty or not in NFC".to_owned()));
        }
        if parse_pos(&word.pos).is_none() {
            return Err(fail(format!("unknown part of speech '{}'", word.pos)));
        }
        if word
            .gender
            .as_deref()
            .is_some_and(|g| parse_gender(g).is_none())
        {
            return Err(fail("unknown gender".to_owned()));
        }
        if word.senses.is_empty() || word.senses.iter().any(|s| s.en.trim().is_empty()) {
            return Err(fail("a word needs an English meaning".to_owned()));
        }
        for form in &word.forms {
            if form.form.trim().is_empty() || !is_nfc(&form.form) {
                return Err(fail("a form is empty or not in NFC".to_owned()));
            }
            if !codes.contains(form.text.as_str()) {
                return Err(fail(format!("unknown text '{}'", form.text)));
            }
            if form.at.is_empty() && form.count.is_none() {
                return Err(fail(format!("form '{}' has no place", form.form)));
            }
        }
        if let Some(rel) = &word.related {
            if rel.why.trim().is_empty() {
                return Err(fail("a related word needs a reason".to_owned()));
            }
            if rel.targets.iter().any(|t| !t.starts_with(&related_prefix)) {
                return Err(fail(format!(
                    "a related entry must start with '{related_prefix}'"
                )));
            }
        }
        words.push(word);
    }
    if let Some((word, id)) = words
        .iter()
        .flat_map(|w| w.places_under.iter().map(move |id| (w, id)))
        .find(|(_, id)| !seen.contains(*id))
    {
        return Err(WordListError::Config(format!(
            "'{}' has its places under '{id}', which is not in the list",
            word.id
        )));
    }
    words.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(words)
}

fn convert_word(word: &WordLine, config: &WordListConfig) -> (EntryInput, Vec<TextFormRow>) {
    let source = SourceInput::Work {
        work: config.work.clone(),
        locator: format!("p. {}", word.page),
    };
    let review = ReviewInput {
        status: ReviewStatus::Imported,
        by: None,
        date: None,
    };
    let gloss = |lang: &str, text: &str| GlossInput {
        lang: lang.to_owned(),
        text: text.to_owned(),
        source: source.clone(),
        review: review.clone(),
    };
    let senses = word
        .senses
        .iter()
        .enumerate()
        .map(|(i, s)| SenseInput {
            id: format!("s{}", i + 1),
            glosses: std::iter::once(gloss("en", &s.en))
                .chain(s.sv.as_deref().map(|sv| gloss("sv", sv)))
                .collect(),
            tags: Vec::new(),
        })
        .collect();

    let mut forms: Vec<FormInput> = Vec::new();
    let mut rows = Vec::with_capacity(word.forms.len());
    for line in &word.forms {
        let slot = if line.slot.is_empty() {
            NO_FEATURES_SLOT.to_owned()
        } else {
            line.slot
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("|")
        };
        let form_row = forms
            .iter()
            .position(|f| f.slot == slot && f.form == line.form)
            .unwrap_or_else(|| {
                forms.push(FormInput {
                    slot,
                    form: line.form.clone(),
                    origin: FormOrigin::Curated,
                    rune_keys: Vec::new(),
                });
                forms.len() - 1
            });
        let text = config
            .texts
            .iter()
            .position(|t| t.code == line.text)
            .unwrap_or_default();
        rows.push(TextFormRow {
            form_row: form_row as u32,
            text: text as u16,
            count: line.count.unwrap_or(line.at.len() as u32),
            places: line.at.clone(),
            note: line.note.clone(),
        });
    }

    let etymology = word
        .related
        .as_ref()
        .map(|rel| {
            let link = |target_id: Option<String>| EtymologyLinkInput {
                relation: EtymologyRelation::Cognate,
                lang: config.related_language.clone(),
                term: Some(rel.term.clone()),
                gloss: Some(rel.gloss.clone()),
                target_id,
                source: source.clone(),
                review: review.clone(),
            };
            EtymologyInput {
                text: Some(rel.why.clone()),
                links: if rel.targets.is_empty() {
                    vec![link(None)]
                } else {
                    rel.targets.iter().cloned().map(Some).map(link).collect()
                },
                descendants: Vec::new(),
            }
        })
        .unwrap_or_default();

    let pos = parse_pos(&word.pos).unwrap_or(Pos::X);
    let entry = EntryInput {
        id: word.id.clone(),
        lang: config.language.clone(),
        lemma: word.lemma.clone(),
        pos,
        affix: (pos == Pos::X && word.lemma.starts_with('-')).then_some(AffixKind::Suffix),
        gender: word
            .gender
            .as_deref()
            .and_then(parse_gender)
            .map(|value| FactInput {
                value,
                source: source.clone(),
                review: review.clone(),
            }),
        class: None,
        stems: None,
        overrides: Vec::new(),
        senses,
        name: None,
        wiktionary_forms: Vec::new(),
        rune_keys: Vec::new(),
        sources: vec![source],
        review,
        forms,
        etymology,
    };
    (entry, rows)
}

/// Respells a headword for the rune rules of the related language, or returns `None` when a sound
/// has no sourced rule. The yr rune (written `ʀ`) is taken from the related word. A final `r`
/// without a related word could be either rune, so such a word gets no runes.
fn runic_text(word: &WordLine, config: &RuneConfig, related: &Pack) -> Option<String> {
    if word.uncertain || word.lemma.starts_with('-') {
        return None;
    }
    let respelled = respell(&word.lemma, config)?;
    if !respelled.contains('r') {
        return Some(respelled);
    }
    let related_keys: Vec<String> = word
        .related
        .iter()
        .flat_map(|rel| &rel.targets)
        .filter_map(|id| related.entry(id))
        .filter_map(|view| {
            let key = view.record().rune_keys.first()?;
            related.string(key.body)
        })
        .collect();
    let Some(key) = related_keys.first() else {
        return (!ends_with_r(&respelled)).then_some(respelled);
    };
    place_yr(&respelled, key)
}

fn ends_with_r(text: &str) -> bool {
    text.split(' ').any(|part| part.ends_with('r'))
}

fn respell(lemma: &str, config: &RuneConfig) -> Option<String> {
    let lower = lemma.to_lowercase();
    if config.without_rule.iter().any(|s| lower.contains(s)) {
        return None;
    }
    let mut out = String::with_capacity(lower.len());
    let mut rest = lower.as_str();
    'letters: while let Some(first) = rest.chars().next() {
        for rule in &config.spelling {
            let Some(tail) = rest.strip_prefix(rule.from.as_str()) else {
                continue;
            };
            if rule.before_consonant && tail.starts_with(['a', 'e', 'i', 'o', 'u', 'y']) {
                continue;
            }
            out.push_str(&rule.to);
            rest = tail;
            continue 'letters;
        }
        out.push(first);
        rest = &rest[first.len_utf8()..];
    }
    Some(out)
}

/// Writes `ʀ` where the rune key of the related word has the yr rune (`R`). Returns `None` when
/// the two words do not have the same number of places with an r and the difference matters.
///
/// Where the related word has `r` and `ʀ` together but this one is spelled with a single `r`
/// (*hamar* beside *hamarr*), only the `r` of the stem is written: the text has no second one.
fn place_yr(text: &str, key: &str) -> Option<String> {
    let key_runs: Vec<&str> = key
        .split(|c| !matches!(c, 'r' | 'R'))
        .filter(|run| !run.is_empty())
        .collect();
    let text_runs = text.split(|c| c != 'r').filter(|run| !run.is_empty());
    if text_runs.count() != key_runs.len() {
        return (!key.contains('R') && !ends_with_r(text)).then(|| text.to_owned());
    }
    let mut out = String::with_capacity(text.len() + 2);
    let mut runs = key_runs.into_iter();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != 'r' {
            out.push(c);
            continue;
        }
        let mut len = 1;
        while chars.next_if_eq(&'r').is_some() {
            len += 1;
        }
        let run = runs.next()?;
        match (run.contains('r'), run.contains('R')) {
            (_, false) => out.extend(std::iter::repeat_n('r', len)),
            (false, true) => out.push('ʀ'),
            (true, true) if len > 1 => out.push_str("rʀ"),
            (true, true) => out.push('r'),
        }
    }
    Some(out)
}

fn parse_pos(raw: &str) -> Option<Pos> {
    Some(match raw {
        "NOUN" => Pos::Noun,
        "PROPN" => Pos::Propn,
        "VERB" => Pos::Verb,
        "ADJ" => Pos::Adj,
        "ADV" => Pos::Adv,
        "PRON" => Pos::Pron,
        "DET" => Pos::Det,
        "NUM" => Pos::Num,
        "ADP" => Pos::Adp,
        "CCONJ" => Pos::Cconj,
        "PART" => Pos::Part,
        "INTJ" => Pos::Intj,
        "X" => Pos::X,
        _ => return None,
    })
}

fn parse_gender(raw: &str) -> Option<Gender> {
    Some(match raw {
        "m" => Gender::Masc,
        "f" => Gender::Fem,
        "n" => Gender::Neut,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> RuneConfig {
        let rule = |from: &str, to: &str, before_consonant| RuneSpelling {
            from: from.to_owned(),
            to: to.to_owned(),
            before_consonant,
            source: "noreen-1904 § 29".to_owned(),
        };
        RuneConfig {
            pairing: "non.younger-futhark.long-branch".to_owned(),
            without_rule: vec!["oy".to_owned(), "ie".to_owned()],
            spelling: vec![
                rule("ch", "k", false),
                rule("c", "k", false),
                rule("v", "u", true),
            ],
        }
    }

    #[test]
    fn respelling_follows_the_listed_rules_only() {
        let cfg = rules();
        assert_eq!(respell("schip", &cfg).as_deref(), Some("skip"));
        assert_eq!(respell("vlfr", &cfg).as_deref(), Some("ulfr"));
        assert_eq!(respell("vega", &cfg).as_deref(), Some("vega"));
        assert_eq!(respell("oyra", &cfg), None);
        assert_eq!(respell("biera", &cfg), None);
    }

    #[test]
    fn yr_comes_from_the_related_word() {
        assert_eq!(place_yr("ulfr", "ulfR").as_deref(), Some("ulfʀ"));
        assert_eq!(place_yr("faþir", "faþir").as_deref(), Some("faþir"));
        assert_eq!(place_yr("andrar", "antraR").as_deref(), Some("andraʀ"));
        // A single r beside r and yr in the related word is the r of the stem.
        assert_eq!(place_yr("hamar", "hamarR").as_deref(), Some("hamar"));
        assert_eq!(place_yr("hamarr", "hamarR").as_deref(), Some("hamarʀ"));
        assert_eq!(place_yr("lamb", "lamb").as_deref(), Some("lamb"));
        // A different number of places with an r: only safe when no yr rune is involved.
        assert_eq!(place_yr("bryr", "bru"), None);
        assert_eq!(place_yr("bryst", "bust").as_deref(), Some("bryst"));
        assert_eq!(place_yr("brysta", "bRustaR"), None);
    }
}
