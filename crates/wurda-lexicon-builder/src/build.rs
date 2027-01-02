//! End-to-end release and preview builder pipeline combining import, IDs, curated layer,
//! Morphology inflection generation, Alphabet runic spelling, exports, and diff reports.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};
use thiserror::Error;
use unicode_normalization::UnicodeNormalization;
use wurda_alphabet::{Alphabet, AlphabetError, WriteRequest};
use wurda_lexicon::{
    CrossLinkBucket, CrossLinksSection, DataVersion, EntryExtrasSection, EntryMetaRecord,
    EntryMetaSection, EntrySpellings, EtymologyRelation, FormOrigin, Gender, ManifestError,
    NameElementsData, NameKind, NameSource, OverrideKind, Pack, PackError, PackSource, Pos,
    Position, RedirectRecord, RedirectTarget, ReleaseManifest, ResolvedDescendant, sha256_hex,
};
use wurda_morphology::tags::{Feature, Gender as MorphGender, Slot, Value};
use wurda_morphology::{
    AcceptedDifference, ClassInfo, GenerateRequest, Morphology, Origin as MorphOrigin, Override,
    PrincipalParts, Row as MorphRow, StemRule,
};

use crate::build_manifest_pack;
use crate::clark_hall::{CLARK_HALL_WORK_ID, ClarkHallError, ClarkHallSource, merge_clark_hall};
use crate::curated::{
    BuildMode, CuratedError, CuratedFile, ReviewersFile, WorksFile,
    apply_curated_on_import_with_scratch, load_curated_dir,
};
use crate::export::{
    ExportError, compress_asset_zst, write_jsonl_export_file, write_sqlite_export_file,
};
use crate::extra_words::{ExtraWordsError, add_spellings, merge_extra_words};
use crate::extract::{BuildConfig, ExtractError, LanguageConfig, validate_language_tag};
use crate::ids::{IdError, IdMap, IdState};
use crate::import::{
    AdjFormOfRecord, ImportConfig, ImportError, ImportOptions, ImportReport, ImportedEntry,
    import_jsonl_with_options,
};
use crate::name_elements::{load_name_elements_file, validate_name_elements};
use crate::pack_writer::{
    DescendantInput, EntryInput, FormInput, FormOverrideInput, NameInput, OptionalSections,
    PackInput, PackMetaInput, PackWriter, ReviewInput, SourceInput, WriterError,
};
use crate::report::{
    BuildReport, CuratedDiffRecord, DiagnosticItem, EntrySpellingInfo, FormDiffItem,
    SkippedWiktionaryCell,
};
use crate::resolutions::{ResolutionsFile, RunicSpellingOverrides};
use crate::text_source::{attest_forms, read_tei_words, text_report};
use crate::zoega::{
    ZoegaError, ZoegaFormPointer, ZoegaSource, assign_zoega_compound_tables,
    has_compound_last_part_source, is_dictionary_only, madr_compound_overrides,
    merge_zoega_with_pointers,
};

/// Maximum allowed size in bytes for a generated `.wpk` lexicon pack (5,000,000 bytes).
pub const MAX_PACK_BYTES: usize = 5_000_000;

/// Errors returned by the builder pipeline.
#[derive(Debug, Error)]
pub enum BuildError {
    /// Filesystem I/O failure.
    #[error("build I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Configuration or pinned extract checksum failure (`extract_hash`).
    #[error("extract verification or config error: {0}")]
    Extract(#[from] ExtractError),

    /// JSONL extract stream error.
    #[error("import stream error: {0}")]
    Import(#[from] ImportError),

    /// Stable ID map parsing or lifecycle error.
    #[error("ID map error: {0}")]
    IdMap(#[from] IdError),

    /// Curated layer parsing or release validation error.
    #[error("curated layer error: {0}")]
    Curated(#[from] CuratedError),

    /// Release manifest validation or encoding error.
    #[error("manifest error: {0}")]
    Manifest(#[from] ManifestError),

    /// Binary `.wpk` serialization error.
    #[error("pack writer error: {0}")]
    Writer(#[from] WriterError),

    /// Verification of generated `.wpk` or opening `previous_pack` failed.
    #[error("pack verification error: {0}")]
    Pack(#[from] PackError),

    /// SQLite or JSONL export error.
    #[error("export error: {0}")]
    Export(#[from] ExportError),

    /// Zoëga dictionary verification, parsing, or ID assignment error.
    #[error("Clark Hall error: {0}")]
    ClarkHall(#[from] ClarkHallError),
    /// Zoëga source verification or import error.
    #[error("Zoega error: {0}")]
    Zoega(#[from] ZoegaError),
    /// Error in a list of further words.
    #[error("word list {0}")]
    ExtraWords(#[from] ExtraWordsError),

    /// Build configuration or dependency engine validation error.
    #[error("invalid build request: {0}")]
    InvalidRequest(String),

    /// Generated `.wpk` pack exceeded the 5,000,000-byte size budget.
    #[error("generated pack size {actual} bytes exceeds maximum budget of {max} bytes")]
    PackTooLarge {
        /// Measured `.wpk` byte length.
        actual: usize,
        /// Maximum allowed `.wpk` byte length.
        max: usize,
    },

    /// Release build stopped due to validation, form difference, morphology, spelling, or lifecycle errors.
    #[error("release build blocked with {} diagnostic error(s): {:?}", .0.errors.len(), .0.error_counts)]
    ReleaseBlocked(Box<BuildReport>),

    /// One or more stored forms contradict Wiktionary's inflection table (fails preview and release).
    #[error("{count} stored form cell(s) contradict Wiktionary tables: {samples:?}")]
    WiktionaryContradiction {
        /// Number of contradicting cells.
        count: usize,
        /// Up to 20 sample contradiction descriptions.
        samples: Vec<String>,
    },
}

impl BuildError {
    /// Returns a specification builder error code when applicable.
    pub fn code(&self) -> &str {
        match self {
            Self::Extract(ExtractError::HashMismatch { .. }) => "extract_hash",
            Self::Curated(err) => err.code(),
            Self::PackTooLarge { .. } => "pack_too_large",
            Self::WiktionaryContradiction { .. } => "wiktionary_contradiction",
            Self::ReleaseBlocked(report) => report
                .errors
                .first()
                .map_or("validation_error", |d| d.code.as_str()),
            _ => "build_error",
        }
    }
}

/// Paths inside a `wurda-lexicon-data` repository layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataRepoLayout {
    /// Path to `config/build.toml`.
    pub config_path: PathBuf,
    /// Path to `ids/<lang>.tsv`.
    pub id_map_path: PathBuf,
    /// Path to `curated/<lang>/`.
    pub curated_dir: PathBuf,
    /// Path to `sources/works.yaml`.
    pub works_path: PathBuf,
    /// Path to `reviewers.yaml`.
    pub reviewers_path: PathBuf,
}

impl DataRepoLayout {
    /// Resolves standard `wurda-lexicon-data` paths for `lang` under `root`.
    /// Prefers `config/<lang>.toml` when present and falls back to `config/build.toml`.
    pub fn from_root(root: &Path, lang: &str) -> Self {
        let safe_lang = if validate_language_tag(lang).is_ok() {
            lang
        } else {
            "_invalid_lang"
        };
        let lang_cfg_path = root.join("config").join(format!("{safe_lang}.toml"));
        let config_path = if lang_cfg_path.is_file() {
            lang_cfg_path
        } else {
            root.join("config").join("build.toml")
        };
        Self {
            config_path,
            id_map_path: root.join("ids").join(format!("{safe_lang}.tsv")),
            curated_dir: root.join("curated").join(safe_lang),
            works_path: root.join("sources").join("works.yaml"),
            reviewers_path: root.join("reviewers.yaml"),
        }
    }
}

/// Inputs required to execute [`run_build`].
pub struct BuildRequest<'a> {
    /// Target language code (for example `"gem-pro"`).
    pub language: &'a str,
    /// Release data version tag (`YYYY.MM.DD-N`).
    pub data_version: &'a str,
    /// ISO build date (`YYYY-MM-DD`) used for new ID map rows.
    pub build_date: &'a str,
    /// Build mode (`Preview` records failures; `Release` stops on failures).
    pub mode: BuildMode,
    /// Layout pointing at config, ID map, curated YAML dir, works, and reviewers.
    pub repo: &'a DataRepoLayout,
    /// Path to the pinned `.jsonl.zst` or `.jsonl` extract file matching `config.source.extract`.
    pub extract_path: &'a Path,
    /// Directory where release assets (`*.wpk`, `*.sqlite.zst`, `*.jsonl.zst`, `manifest.json`, `report.*`) are written.
    pub output_dir: &'a Path,
    /// Optional previous release `.wpk` bytes for computing [`BuildReport`] diffs.
    pub previous_pack_bytes: Option<&'a [u8]>,
    /// Optional release download URL prefix (defaults to `https://github.com/wurdanet/wurda-lexicon-data/releases/download/<data_version>`).
    pub download_base_url: Option<&'a str>,
    /// Optional custom Alphabet engine; defaults to [`Alphabet::builtin`].
    pub alphabet: Option<&'a Alphabet>,
    /// Optional custom Morphology engine; defaults to [`Morphology::builtin`].
    pub morphology: Option<&'a Morphology>,
}

/// Artifact paths, counts, report, and manifest produced by [`run_build`].
#[derive(Debug, Clone)]
pub struct BuildOutput {
    /// Path to the generated `.wpk` pack file.
    pub pack_path: PathBuf,
    /// SHA-256 hex digest of the `.wpk` pack file.
    pub pack_sha256: String,
    /// Path to the uncompressed `.sqlite` export.
    pub sqlite_path: PathBuf,
    /// Path to the compressed `.sqlite.zst` export.
    pub sqlite_zst_path: PathBuf,
    /// Path to the uncompressed `.jsonl` export.
    pub jsonl_path: PathBuf,
    /// Path to the compressed `.jsonl.zst` export.
    pub jsonl_zst_path: PathBuf,
    /// Path to `manifest.json` (unsigned draft ready for `wurda sign`).
    pub manifest_path: PathBuf,
    /// Path to `report.json`.
    pub report_json_path: PathBuf,
    /// Path to `report.md`.
    pub report_md_path: PathBuf,
    /// Unsigned draft manifest describing the built pack.
    pub manifest: ReleaseManifest,
    /// Structured diff and diagnostic report.
    pub report: BuildReport,
    /// Updated ID map in `Release` mode (never persisted in `Preview` mode).
    pub updated_id_map: Option<IdMap>,
}

struct HashingReader<R> {
    inner: R,
    hasher: Sha256,
}

impl<R: Read> HashingReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
        }
    }

    fn finish(self) -> (R, String) {
        let digest = self.hasher.finalize();
        let mut hex = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write as _;
            let _ = write!(hex, "{b:02x}");
        }
        (self.inner, hex)
    }
}

impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            self.hasher.update(&buf[..n]);
        }
        Ok(n)
    }
}

fn is_valid_https_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    !authority.is_empty()
        && !authority.contains('@')
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn disambiguate_shared_etymology_numbers(imported: &mut [ImportedEntry]) {
    let mut seen: BTreeMap<crate::import::ImportKey, u32> = BTreeMap::new();
    for item in imported {
        let count = seen.entry(item.key.clone()).or_default();
        *count += 1;
        if *count > 1 {
            item.key.etymology_number = format!("{}-{count}", item.key.etymology_number);
        }
    }
}

fn disambiguate_duplicate_import_keys(imported: &mut [ImportedEntry]) {
    let mut used_nums: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    let mut dup_groups: BTreeMap<(String, String, String), Vec<usize>> = BTreeMap::new();

    for (idx, item) in imported.iter().enumerate() {
        let pair = (item.key.page.clone(), item.key.pos.clone());
        if !item.key.etymology_number.is_empty() {
            used_nums
                .entry(pair.clone())
                .or_default()
                .insert(item.key.etymology_number.clone());
        }
        dup_groups
            .entry((pair.0, pair.1, item.key.etymology_number.clone()))
            .or_default()
            .push(idx);
    }

    for ((page, pos, orig_num), idxs) in dup_groups {
        if idxs.len() <= 1 {
            continue;
        }
        let used = used_nums.entry((page, pos)).or_default();
        let mut next: u32 = 1;
        // For non-empty duplicate keys (e.g. two Wiktionary records both numbered "1"),
        // keep the first record's existing number and assign unused integers to the rest.
        let start = if orig_num.is_empty() { 0 } else { 1 };
        for &idx in &idxs[start..] {
            while used.contains(&next.to_string()) {
                next += 1;
            }
            let assigned = next.to_string();
            used.insert(assigned.clone());
            imported[idx].key.etymology_number = assigned;
            next += 1;
        }
    }
}

/// Optional additive inputs for [`run_build_with_options`].
#[derive(Debug, Clone, Copy, Default)]
pub struct BuildExtraOptions<'a> {
    /// Optional Zoëga (1910) JSON dictionary source merged after Wiktionary import.
    pub zoega: Option<ZoegaSource<'a>>,
    /// Optional text of Clark Hall's Old English dictionary (1916), merged after Wiktionary import.
    pub clark_hall: Option<ClarkHallSource<'a>>,
    /// Optional verified sibling-language `.wpk` pack for resolving cross-language etymology
    /// links and populating reverse `CrossLinks` (section 20).
    pub cross_pack: Option<&'a Path>,
    /// Optional TEI file of the text in the language's `text` setting. Without it the pack has no
    /// verses.
    pub text: Option<&'a Path>,
}

/// Executes all nine steps of the Wurda Lexicon builder pipeline using [`MAX_PACK_BYTES`].
pub fn run_build(req: &BuildRequest<'_>) -> Result<BuildOutput, BuildError> {
    run_build_with_options(req, MAX_PACK_BYTES, &BuildExtraOptions::default())
}

/// Executes all nine steps of the Wurda Lexicon builder pipeline with an explicit pack size limit.
pub fn run_build_with_max_pack_bytes(
    req: &BuildRequest<'_>,
    max_pack_bytes: usize,
) -> Result<BuildOutput, BuildError> {
    run_build_with_options(req, max_pack_bytes, &BuildExtraOptions::default())
}

/// Executes all nine steps of the Wurda Lexicon builder pipeline with an explicit pack size limit
/// and optional additive inputs (such as Zoëga 1910).
pub fn run_build_with_options(
    req: &BuildRequest<'_>,
    max_pack_bytes: usize,
    extra: &BuildExtraOptions<'_>,
) -> Result<BuildOutput, BuildError> {
    validate_language_tag(req.language).map_err(BuildError::InvalidRequest)?;
    DataVersion::parse(req.data_version).map_err(|reason| {
        BuildError::InvalidRequest(format!(
            "invalid data_version '{}': {reason}",
            req.data_version
        ))
    })?;
    if let Some(base_url) = req.download_base_url {
        let trimmed = base_url.trim_end_matches('/');
        if !is_valid_https_url(trimmed) {
            return Err(BuildError::InvalidRequest(format!(
                "invalid download_base_url '{base_url}': expected valid https:// URL without userinfo or control characters"
            )));
        }
    }

    let config = BuildConfig::from_path(&req.repo.config_path)?;
    let lang_cfg = config.language.get(req.language).ok_or_else(|| {
        BuildError::InvalidRequest(format!(
            "config/build.toml missing [language.{}] section",
            req.language
        ))
    })?;

    let max_pack_bytes = config.release.max_pack_bytes.unwrap_or(max_pack_bytes);

    // Check pinned filename before opening.
    let actual_name = req.extract_path.file_name().and_then(|n| n.to_str());
    if actual_name != Some(config.source.extract.as_str()) {
        return Err(BuildError::Extract(ExtractError::InvalidConfig(format!(
            "extract filename '{}' does not match pinned config.source.extract '{}'",
            actual_name.unwrap_or(""),
            config.source.extract
        ))));
    }

    let alphabet = req.alphabet.unwrap_or_else(|| Alphabet::builtin());
    let morphology = req.morphology.unwrap_or_else(|| Morphology::builtin());

    // Step 1 & Step 2: Single-open streaming SHA-256 verification alongside JSONL import.
    let import_opts = ImportOptions {
        skip_form_of: lang_cfg.skip_form_of,
        head_templates: lang_cfg.head_templates.clone(),
        template_classes: lang_cfg.template_classes.clone(),
        table_classes: lang_cfg.table_classes.clone(),
        table_reader: lang_cfg.table_reader,
        head_gender: lang_cfg.head_gender,
        plus_etymology_templates: lang_cfg.plus_etymology_templates,
        etymon_templates: lang_cfg.etymon_templates,
        headword: lang_cfg.headword,
        search_spellings: lang_cfg.search_spellings,
    };
    let import_report =
        stream_verify_and_import(&config, req.extract_path, req.language, &import_opts)?;

    // Step 3 & 4: Load ID map + catalogs + curated files and apply transitions cleanly.
    let works = if req.repo.works_path.exists() {
        WorksFile::from_path(&req.repo.works_path)?
    } else {
        WorksFile::default()
    };
    let reviewers = if req.repo.reviewers_path.exists() {
        ReviewersFile::from_path(&req.repo.reviewers_path)?
    } else {
        ReviewersFile::default()
    };
    let mut id_map = if req.repo.id_map_path.exists() {
        IdMap::from_path(&req.repo.id_map_path)?
    } else {
        IdMap::default()
    };
    if !lang_cfg.slug_replacements.is_empty() {
        id_map.set_slug_replacements(req.language, lang_cfg.slug_replacements.clone());
    }
    let curated_files: Vec<CuratedFile> = load_curated_dir(&req.repo.curated_dir, req.language)?;

    let extra_wiktionary_forms_by_idx = import_report.extra_wiktionary_forms;
    let adj_form_of_records = import_report.adj_form_of_records;
    let runic_form_of_records = import_report.runic_form_of_records;
    let defective_slots_by_idx = import_report.defective_wiktionary_slots;
    let defective_table_indices = import_report.defective_table_indices;
    let skipped_cells_by_idx = import_report.skipped_wiktionary_cells;
    let search_spellings_by_idx = import_report.search_spellings;
    let listed_forms_by_idx = import_report.listed_forms;
    let class_candidates_by_idx = import_report.class_candidates;
    let wiktionary_forms_lead = lang_cfg
        .wiktionary_forms_lead
        .unwrap_or(lang_cfg.dictionary_attested);

    let alt_spellings_by_key = import_report.alt_spellings;
    let mut imported_work = import_report.imported;
    if lang_cfg.disambiguate_duplicate_keys {
        disambiguate_duplicate_import_keys(&mut imported_work);
    }
    if lang_cfg.disambiguate_shared_numbers {
        disambiguate_shared_etymology_numbers(&mut imported_work);
    }
    let key_by_idx: Vec<crate::import::ImportKey> =
        imported_work.iter().map(|i| i.key.clone()).collect();
    let mut working_id_map = id_map.clone();
    let (mut entries, apply_report) = apply_curated_on_import_with_scratch(
        &curated_files,
        &mut imported_work,
        &mut working_id_map,
        &works,
        &reviewers,
        req.build_date,
        req.mode,
        true,
    )?;

    // Build key -> entry_id lookup for builder-side Wiktionary tables and defective metadata.
    let mut id_by_import_key: BTreeMap<crate::import::ImportKey, String> = BTreeMap::new();
    for row in working_id_map.entries().values() {
        if row.state == IdState::Active {
            id_by_import_key.insert(row.import_key(), row.id.clone());
        }
    }
    let mut extra_wikt_by_id: BTreeMap<String, Vec<crate::pack_writer::WiktionaryFormInput>> =
        BTreeMap::new();
    for (idx, forms) in extra_wiktionary_forms_by_idx {
        if let Some(k) = key_by_idx.get(idx)
            && let Some(id) = id_by_import_key.get(k)
        {
            extra_wikt_by_id
                .entry(id.clone())
                .or_default()
                .extend(forms);
        }
    }
    let mut defective_slots_by_id: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (idx, slots) in defective_slots_by_idx {
        if let Some(k) = key_by_idx.get(idx)
            && let Some(id) = id_by_import_key.get(k)
        {
            defective_slots_by_id
                .entry(id.clone())
                .or_default()
                .extend(slots);
        }
    }
    let mut spellings_by_id: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (idx, spellings) in search_spellings_by_idx {
        if let Some(k) = key_by_idx.get(idx)
            && let Some(id) = id_by_import_key.get(k)
        {
            spellings_by_id
                .entry(id.clone())
                .or_default()
                .extend(spellings);
        }
    }
    let mut listed_forms_by_id: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (idx, forms) in listed_forms_by_idx {
        if let Some(k) = key_by_idx.get(idx)
            && let Some(id) = id_by_import_key.get(k)
        {
            listed_forms_by_id
                .entry(id.clone())
                .or_default()
                .extend(forms);
        }
    }
    let mut class_candidates_by_id: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (idx, classes) in class_candidates_by_idx {
        if let Some(k) = key_by_idx.get(idx)
            && let Some(id) = id_by_import_key.get(k)
        {
            class_candidates_by_id.insert(id.clone(), classes);
        }
    }
    let mut defective_table_ids: BTreeSet<String> = BTreeSet::new();
    for idx in defective_table_indices {
        if let Some(k) = key_by_idx.get(idx)
            && let Some(id) = id_by_import_key.get(k)
        {
            defective_table_ids.insert(id.clone());
        }
    }
    if wiktionary_forms_lead && !adj_form_of_records.is_empty() {
        attach_adj_form_of_records(&entries, &adj_form_of_records, &mut extra_wikt_by_id);
    }

    let (mut zoega_stats, zoega_pointers): (Option<_>, Vec<ZoegaFormPointer>) =
        if let Some(zoega_src) = extra.zoega {
            let mut alt_spellings_by_id: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for row in working_id_map.entries().values() {
                if row.state == IdState::Active
                    && let Some(alts) = alt_spellings_by_key.get(&row.import_key())
                {
                    alt_spellings_by_id.insert(row.id.clone(), alts.clone());
                }
            }
            for entry in &entries {
                working_id_map.ensure_reserved_id(
                    &entry.id,
                    &entry.lemma,
                    &format!("{:?}", entry.pos).to_ascii_lowercase(),
                    req.build_date,
                );
            }
            let (stats, pointers) = merge_zoega_with_pointers(
                zoega_src,
                req.language,
                req.build_date,
                &mut entries,
                &alt_spellings_by_id,
                &mut working_id_map,
                true,
            )?;
            (Some(stats), pointers)
        } else {
            (None, Vec::new())
        };

    let clark_hall_stats = match extra.clark_hall {
        Some(source) => {
            for entry in &entries {
                working_id_map.ensure_reserved_id(
                    &entry.id,
                    &entry.lemma,
                    &format!("{:?}", entry.pos).to_ascii_lowercase(),
                    req.build_date,
                );
            }
            Some(merge_clark_hall(
                source,
                req.language,
                req.build_date,
                &mut entries,
                &mut spellings_by_id,
                &mut working_id_map,
            )?)
        }
        None => None,
    };
    // Word lists of the data repository, and further spellings of the headwords.
    if lang_cfg.wiktionary_spellings {
        let lemma_by_id: BTreeMap<&str, &str> = entries
            .iter()
            .map(|e| (e.id.as_str(), e.lemma.as_str()))
            .collect();
        for (key, alts) in &alt_spellings_by_key {
            if let Some(id) = id_by_import_key.get(key)
                && let Some(lemma) = lemma_by_id.get(id.as_str())
            {
                let words = alts
                    .iter()
                    .map(|a| a.trim_start_matches('*').to_owned())
                    .collect();
                add_spellings(&mut spellings_by_id, id, lemma, words);
            }
        }
    }
    let extra_words_stats = if lang_cfg.word_lists.is_empty() {
        Vec::new()
    } else {
        for entry in &entries {
            working_id_map.ensure_reserved_id(
                &entry.id,
                &entry.lemma,
                &format!("{:?}", entry.pos).to_ascii_lowercase(),
                req.build_date,
            );
        }
        let root = req.repo.config_path.parent().and_then(Path::parent);
        merge_extra_words(
            &lang_cfg.word_lists,
            root.unwrap_or(Path::new(".")),
            &config.source.dump_date,
            req.language,
            req.build_date,
            &mut entries,
            &mut working_id_map,
            &mut spellings_by_id,
        )?
    };

    let present_ids: BTreeSet<&str> = entries.iter().map(|e| e.id.as_str()).collect();
    let mut report = BuildReport {
        data_version: req.data_version.to_owned(),
        alphabet_rule_pack: Some(alphabet.rule_pack_version().to_owned()),
        new_ids: apply_report.newly_assigned_ids.clone(),
        unmatched_ids: apply_report
            .unmatched
            .iter()
            .filter(|r| !present_ids.contains(r.id.as_str()))
            .map(|r| r.id.clone())
            .collect(),
        pending_records: apply_report
            .pending_new
            .iter()
            .map(|r| format!("{} ({})", r.key.page, r.reason))
            .collect(),
        ambiguous_records: apply_report
            .ambiguous_records
            .iter()
            .enumerate()
            .map(|(idx, r)| format!("{} [{} #{}]: {}", r.key.page, r.key.pos, idx + 1, r.reason))
            .collect(),
        unmapped_records: import_report.unmapped,
        without_class: import_report
            .without_class
            .iter()
            .map(|k| format!("{} ({})", k.page, k.pos))
            .collect(),
        unmapped_classes: import_report
            .unmapped_classes
            .iter()
            .map(|(k, desc)| (format!("{} ({})", k.page, k.pos), desc.clone()))
            .collect(),
        needs_override_review: import_report
            .needs_override_review
            .iter()
            .map(|k| format!("{} ({})", k.page, k.pos))
            .collect(),
        stale_changes: apply_report
            .stale
            .iter()
            .map(CuratedDiffRecord::from)
            .collect(),
        unreviewed_changes: apply_report
            .unreviewed
            .iter()
            .map(CuratedDiffRecord::from)
            .collect(),
        unsourced_changes: apply_report
            .unsourced
            .iter()
            .map(CuratedDiffRecord::from)
            .collect(),
        ..BuildReport::default()
    };

    for (idx, form_or_label, reason) in skipped_cells_by_idx {
        let entry_id = key_by_idx
            .get(idx)
            .and_then(|k| {
                id_by_import_key
                    .get(k)
                    .cloned()
                    .or_else(|| Some(format!("{} ({})", k.page, k.pos)))
            })
            .unwrap_or_else(|| format!("entry#{idx}"));
        report.skipped_wiktionary_cells.push(SkippedWiktionaryCell {
            entry_id,
            form: form_or_label,
            reason,
        });
    }

    for item in &report.unsourced_changes {
        report.errors.push(DiagnosticItem {
            code: "unsourced_fact".to_owned(),
            entry_id: item.id.clone(),
            detail: item.detail.clone(),
        });
    }

    // Release gate on unresolved ID lifecycle records (unmatched / pending / ambiguous).
    if req.mode == BuildMode::Release {
        for id in &report.unmatched_ids {
            report.errors.push(DiagnosticItem {
                code: "unmatched_id".to_owned(),
                entry_id: id.clone(),
                detail: "active ID map row unmatched in release build".to_owned(),
            });
        }
        for pending in &report.pending_records {
            report.errors.push(DiagnosticItem {
                code: "unmatched_id".to_owned(),
                entry_id: pending.clone(),
                detail: "pending record unresolved in release build".to_owned(),
            });
        }
        for amb in &report.ambiguous_records {
            report.errors.push(DiagnosticItem {
                code: "unmatched_id".to_owned(),
                entry_id: amb.clone(),
                detail: "ambiguous duplicate import key unresolved in release build".to_owned(),
            });
        }
    }

    let mut redirects = collect_redirects(&working_id_map);
    let mut active_ids: BTreeSet<String> = working_id_map
        .entries()
        .values()
        .filter(|e| e.state == IdState::Active)
        .map(|e| e.id.clone())
        .chain(entries.iter().map(|e| e.id.clone()))
        .collect();
    if !zoega_pointers.is_empty() {
        let mut lemma_to_ids: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for entry in &entries {
            lemma_to_ids
                .entry(entry.lemma.clone())
                .or_default()
                .push(&entry.id);
        }
        let mut seen_redir: BTreeSet<String> = redirects.iter().map(|r| r.old_id.clone()).collect();
        for ptr in &zoega_pointers {
            let Some(cands) = lemma_to_ids.get(&ptr.target_lemma) else {
                continue;
            };
            if cands.len() != 1 {
                continue;
            }
            let target_id = cands[0];
            let slug = crate::ids::lemma_slug_with_replacements(
                &ptr.form_lemma,
                &lang_cfg.slug_replacements,
            );
            if slug.is_empty() {
                continue;
            }
            let old_id = format!("{}/{slug}-1", req.language);
            if old_id == target_id
                || active_ids.contains(&old_id)
                || !seen_redir.insert(old_id.clone())
            {
                continue;
            }
            working_id_map.reserve_redirect(
                &old_id,
                &ptr.form_lemma,
                "pointer",
                target_id,
                req.build_date,
            )?;
            redirects.push(RedirectRecord {
                old_id,
                target: RedirectTarget::Redirect(target_id.to_owned()),
            });
        }
        redirects.sort_by(|a, b| a.old_id.cmp(&b.old_id));
    }
    let mut redirect_map: BTreeMap<String, RedirectTarget> = redirects
        .iter()
        .map(|r| (r.old_id.clone(), r.target.clone()))
        .collect();

    // Step 4b: Load optional data/<lang>/name-elements.yaml and populate section 11 metadata.
    let name_elements_path = req
        .repo
        .config_path
        .parent()
        .and_then(Path::parent)
        .map(|root| {
            root.join("data")
                .join(req.language)
                .join("name-elements.yaml")
        });
    let name_elements: Option<NameElementsData> = match name_elements_path {
        Some(path) if path.exists() => {
            let data = load_name_elements_file(&path)?;
            validate_name_elements(&data, req.language, &active_ids)?;
            apply_name_elements_to_entries(&mut entries, &data);
            Some(data)
        }
        _ => None,
    };

    let resolutions = if let Some(rel_path) = &lang_cfg.resolutions_file {
        let repo_root = req
            .repo
            .config_path
            .parent()
            .and_then(Path::parent)
            .unwrap_or_else(|| Path::new("."));
        let full_path = repo_root.join(rel_path);
        Some(
            ResolutionsFile::from_path(&full_path, &works)
                .map_err(|e| BuildError::InvalidRequest(e.to_string()))?,
        )
    } else {
        None
    };

    if let Some(res) = &resolutions {
        let applied = res
            .apply_pre_morphology(&mut entries, &mut active_ids)
            .map_err(|e| BuildError::InvalidRequest(e.to_string()))?;
        for id in &applied.omitted_ids {
            extra_wikt_by_id.remove(id);
            defective_slots_by_id.remove(id);
            defective_table_ids.remove(id);
        }
        for id in &applied.drop_wiktionary_form_ids {
            extra_wikt_by_id.remove(id);
            defective_slots_by_id.remove(id);
            defective_table_ids.remove(id);
        }
    }

    // Step 5: Validate sources and classes.
    let classes_by_id: BTreeMap<String, &ClassInfo> = morphology
        .classes(req.language)
        .map_err(|err| BuildError::InvalidRequest(err.to_string()))?
        .iter()
        .map(|c| (c.id.clone(), c))
        .collect();
    let accepted_diffs = morphology
        .accepted(req.language)
        .map_err(|err| BuildError::InvalidRequest(err.to_string()))?;

    validate_entry_sources(&entries, &works, &mut report);

    // Step 6: Generate forms with Morphology and compare against Wiktionary.
    let suffix_rules = SuffixExpansionRules::from_language_config(req.language, lang_cfg);
    let wik_ctx = WiktionaryLeadContext {
        enabled: wiktionary_forms_lead,
        extra_by_id: &extra_wikt_by_id,
        defective_slots_by_id: &defective_slots_by_id,
        defective_table_ids: &defective_table_ids,
    };
    assign_table_classes(
        &mut entries,
        morphology,
        &classes_by_id,
        &class_candidates_by_id,
        &suffix_rules,
        &wik_ctx,
        &mut report,
    );
    let (runic_texts, _expected_wikt_tables) = generate_and_compare_forms(
        &mut entries,
        morphology,
        &classes_by_id,
        accepted_diffs,
        &suffix_rules,
        config.release.fail_on_unexplained_form_differences,
        req.mode,
        &wik_ctx,
        &mut report,
    );

    // Anti-regression gate: fail BOTH preview and release builds if any stored form contradicts
    // an independently rebuilt Wiktionary cell list for that entry (including form order).
    if wiktionary_forms_lead {
        let independent_expected = rebuild_expected_wiktionary_tables(
            &entries,
            &extra_wikt_by_id,
            &classes_by_id,
            &suffix_rules,
        );
        verify_no_wiktionary_contradictions(&entries, &independent_expected)?;
    }

    // Part C: link Zoëga-only compounds without dictionary endings to unique Wiktionary base
    // tables now that all Wiktionary `forms` are populated (resolved on demand at runtime).
    if let Some(ref mut zstats) = zoega_stats {
        assign_zoega_compound_tables(&mut entries, zstats);
    }

    if req.mode == BuildMode::Release {
        for (entry_id, raw_slot) in &report.uncompared_verb_slots {
            report.errors.push(DiagnosticItem {
                code: "uncompared_verb_slot".to_owned(),
                entry_id: entry_id.clone(),
                detail: format!("finite Wiktionary verb slot '{raw_slot}' lacks tense tag"),
            });
        }
        for (entry_id, ud_slot, raw_suffix) in &report.suffix_only_wiktionary_cells {
            report.errors.push(DiagnosticItem {
                code: "suffix_only_wiktionary_cell".to_owned(),
                entry_id: entry_id.clone(),
                detail: format!("suffix form '{raw_suffix}' at {ud_slot} has no sibling full form"),
            });
        }
    }

    // Step 7: Spell every lemma and form with Alphabet and build rune keys + rule traces.
    let runic_overrides = if let Some(res) = &resolutions {
        res.build_runic_spelling_overrides(&entries)
            .map_err(|e| BuildError::InvalidRequest(e.to_string()))?
    } else {
        RunicSpellingOverrides::default()
    };
    let (orthography_majors, current_spellings) = spell_entries_and_forms(
        &mut entries,
        alphabet,
        lang_cfg,
        &runic_texts,
        &runic_overrides,
        &mut report,
    )?;

    // Step 7b: Fold Wiktionary "Runic spelling of ..." entries onto their exact-lemma target
    // headwords, recording redirects and keeping standalone rune/sign entries intact.
    let (mut runic_spellings, runic_report) =
        crate::runic_spellings::fold_runic_spelling_entries(&mut entries, &mut redirects);
    if !runic_form_of_records.is_empty() {
        crate::runic_spellings::attach_runic_form_of_records(
            &entries,
            &runic_report,
            &runic_form_of_records,
            &import_report.dump_date,
            &mut runic_spellings,
        );
    }
    if runic_report.folded_count > 0 {
        for item in &runic_report.entries {
            if item.action == "folded" {
                active_ids.remove(&item.old_id);
                if let Some(target_id) = item.targets.first() {
                    redirect_map.insert(
                        item.old_id.clone(),
                        RedirectTarget::Redirect(target_id.clone()),
                    );
                }
            }
        }
    }

    if req.mode == BuildMode::Release {
        id_map = working_id_map.clone();
    }

    // Step 8: Resolve cross-language links (if `--cross-pack` is supplied), then intra-pack
    // etymology and descendant targets.
    let (cross_links, cross_target_ids) = if let Some(cross_path) = extra.cross_pack {
        let bytes = fs::read(cross_path)?;
        let target_pack = Pack::open(Arc::from(bytes))?;
        target_pack.verify()?;
        if let Some(res) = &resolutions {
            res.apply_cross_pack_links(&mut entries)
                .map_err(|e| BuildError::InvalidRequest(e.to_string()))?;
        }
        let section = link_to_pack(&mut entries, &target_pack, lang_cfg.link_homographs)?;
        let id_set: BTreeSet<String> = section
            .buckets
            .iter()
            .map(|b| b.target_id.clone())
            .collect();
        (Some(section), id_set)
    } else {
        (None, BTreeSet::new())
    };
    if let Some(res) = &resolutions {
        let redirect_ids: BTreeSet<String> = redirect_map.keys().cloned().collect();
        res.apply_link_resolutions(&mut entries, &active_ids, &cross_target_ids, &redirect_ids)
            .map_err(|e| BuildError::InvalidRequest(e.to_string()))?;
    }
    resolve_and_validate_targets(
        &mut entries,
        &active_ids,
        &cross_target_ids,
        &redirect_map,
        &mut report,
    );

    // Compute diff against verified previous pack if provided.
    let text = match (extra.text, &lang_cfg.text) {
        (Some(path), Some(config)) => {
            let bytes = fs::read(path)?;
            let actual = sha256_hex(&bytes);
            if actual != config.sha256 {
                return Err(BuildError::InvalidRequest(format!(
                    "text SHA-256 mismatch: expected {}, got {actual}",
                    config.sha256
                )));
            }
            let xml = String::from_utf8(bytes)
                .map_err(|_| BuildError::InvalidRequest("the text is not UTF-8".to_owned()))?;
            if !config.cleared_for_release {
                report.errors.push(DiagnosticItem {
                    code: "text_not_cleared".to_owned(),
                    entry_id: String::new(),
                    detail: format!("the terms of {} are not cleared for a release", config.url),
                });
            }
            let words = read_tei_words(&xml, config.books.len())
                .map_err(|err| BuildError::InvalidRequest(err.to_string()))?;
            let text = attest_forms(
                &entries,
                &[&spellings_by_id, &listed_forms_by_id],
                &words,
                config,
            );
            report.text = Some(text_report(&words, &text));
            Some((text, config))
        }
        (Some(_), None) => {
            return Err(BuildError::InvalidRequest(format!(
                "language '{}' has no text setting",
                req.language
            )));
        }
        (None, _) => None,
    };

    let prev_pack = req
        .previous_pack_bytes
        .map(|bytes| -> Result<Pack, PackError> {
            let p = Pack::open(Arc::from(bytes))?;
            p.verify()?;
            Ok(p)
        })
        .transpose()?;
    report.compute_diff(
        &entries,
        &current_spellings,
        &redirects,
        prev_pack.as_ref(),
        Some(alphabet),
    )?;

    fs::create_dir_all(req.output_dir)?;
    if runic_report.total_inspected > 0 {
        let rbytes = serde_json::to_vec_pretty(&runic_report)
            .map_err(|e| BuildError::InvalidRequest(e.to_string()))?;
        write_atomic(&req.output_dir.join("runic-spellings-report.json"), &rbytes)?;
    }
    if let Some(ref zstats) = zoega_stats {
        let zbytes = serde_json::to_vec_pretty(zstats)
            .map_err(|e| BuildError::InvalidRequest(e.to_string()))?;
        write_atomic(&req.output_dir.join("zoega-report.json"), &zbytes)?;
    }
    if !extra_words_stats.is_empty() {
        let bytes = serde_json::to_vec_pretty(&extra_words_stats)
            .map_err(|e| BuildError::InvalidRequest(e.to_string()))?;
        write_atomic(&req.output_dir.join("word-lists.json"), &bytes)?;
    }
    if let Some(stats) = &clark_hall_stats {
        let bytes = serde_json::to_vec_pretty(stats)
            .map_err(|e| BuildError::InvalidRequest(e.to_string()))?;
        write_atomic(&req.output_dir.join("clark-hall-report.json"), &bytes)?;
    }
    let report_json_path = req.output_dir.join("report.json");
    let report_md_path = req.output_dir.join("report.md");
    write_atomic(
        &report_json_path,
        &report
            .to_json_vec()
            .map_err(|e| BuildError::InvalidRequest(e.to_string()))?,
    )?;
    write_atomic(&report_md_path, report.to_markdown().as_bytes())?;

    if req.mode == BuildMode::Release && !report.errors.is_empty() {
        return Err(BuildError::ReleaseBlocked(Box::new(report)));
    }

    // Step 9: Assemble PackInput, write `.wpk`, SQLite, JSONL, diff report, and manifest draft.
    let mut pack_sources = vec![PackSource {
        id: format!("enwiktionary-{}", config.source.dump_date),
        name: config.source.name.clone(),
        licence: "CC BY-SA 4.0".to_owned(),
        url: "https://kaikki.org/dictionary/raw-wiktextract-data.jsonl.gz".to_owned(),
        attribution: "English Wiktionary contributors via kaikki.org (wiktextract; Tatu Ylonen, LREC 2022), CC BY-SA 4.0".to_owned(),
    }];
    if let Some((_, config)) = &text {
        pack_sources.push(PackSource {
            id: "text".to_owned(),
            name: format!("{}: {}", config.name, config.edition),
            licence: config.licence.clone(),
            url: config.url.clone(),
            attribution: config.attribution.clone(),
        });
    }
    let pack_attribution = if zoega_stats.is_some() {
        pack_sources.push(PackSource {
            id: "zoega-1910".to_owned(),
            name: "Geir T. Zoëga, A Concise Dictionary of Old Icelandic (Oxford: Clarendon Press, 1910, public domain)".to_owned(),
            licence: "Public domain (1910 book); digital text licence not stated".to_owned(),
            url: "https://germanic-lexicon-project.org/texts/oi_zoega_about.html".to_owned(),
            attribution: "Geir T. Zoëga, A Concise Dictionary of Old Icelandic (Oxford: Clarendon Press, 1910, public domain). Page scans by Sean Crist for the Germanic Lexicon Project (https://germanic-lexicon-project.org/texts/oi_zoega_about.html); digital text via Northvegr, Tim Stridmann (https://norroen.info/dct/zoega/), and old-icelandic-zoega 1.2.5 (https://github.com/stscoundrel/old-icelandic-zoega). No licence is stated for the digital text.".to_owned(),
        });
        "English Wiktionary contributors via kaikki.org (wiktextract; Tatu Ylonen, LREC 2022), CC BY-SA 4.0; Geir T. Zoëga, A Concise Dictionary of Old Icelandic (Oxford: Clarendon Press, 1910, public domain; scans by Sean Crist for the Germanic Lexicon Project; digital text via Northvegr, Tim Stridmann, and old-icelandic-zoega 1.2.5; no licence stated for the digital text); Wurda contributors"
    } else if clark_hall_stats.is_some() {
        pack_sources.push(PackSource {
            id: CLARK_HALL_WORK_ID.to_owned(),
            name: "J. R. Clark Hall, A Concise Anglo-Saxon Dictionary (2nd ed., 1916)".to_owned(),
            licence: "Public Domain (text)".to_owned(),
            url: "https://www.gutenberg.org/ebooks/31543".to_owned(),
            attribution: "J. R. Clark Hall, A Concise Anglo-Saxon Dictionary (2nd ed., 1916), public domain text".to_owned(),
        });
        "English Wiktionary contributors via kaikki.org (wiktextract; Tatu Ylonen, LREC 2022), CC BY-SA 4.0; J. R. Clark Hall, A Concise Anglo-Saxon Dictionary (2nd ed., 1916), public domain text; Wurda contributors"
    } else {
        "English Wiktionary contributors via kaikki.org (wiktextract; Tatu Ylonen, LREC 2022) and Wurda contributors, CC BY-SA 4.0"
    };
    let mut pack_attribution = pack_attribution.to_owned();
    for list in &lang_cfg.word_lists {
        let Some(key) = &list.work else { continue };
        let work = works.works.get(key).ok_or_else(|| {
            BuildError::InvalidRequest(format!("word list work '{key}' is not in works.yaml"))
        })?;
        let licence = list.licence.clone().unwrap_or_default();
        let name = format!("{}, {} ({})", work.author, work.title, work.year);
        pack_attribution = format!("{name}, {licence}; {pack_attribution}");
        pack_sources.push(PackSource {
            id: key.clone(),
            attribution: format!("{name}, {licence}"),
            name,
            licence,
            url: work.url.clone().unwrap_or_default(),
        });
    }
    if let Some((_, config)) = &text {
        pack_attribution = format!("{pack_attribution}; {}", config.attribution);
    }
    let pack_input = PackInput {
        meta: PackMetaInput {
            data_version: req.data_version.to_owned(),
            languages: vec![req.language.to_owned()],
            sources: pack_sources,
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: pack_attribution,
            builder_version: env!("CARGO_PKG_VERSION").to_owned(),
            alphabet_rule_pack: Some(alphabet.rule_pack_version().to_owned()),
            morphology_table_pack: Some(morphology.table_pack_version().to_owned()),
            orthography_majors,
        },
        entries,
        redirects,
    };

    fs::create_dir_all(req.output_dir)?;

    let stem = format!("wurda-lexicon-{}-{}", req.language, req.data_version);
    let pack_filename = format!("{stem}.wpk");
    let pack_path = req.output_dir.join(&pack_filename);
    let entry_meta = if lang_cfg.dictionary_attested {
        Some(build_entry_meta_section(&pack_input.entries))
    } else {
        None
    };
    let entry_extras = EntryExtrasSection {
        spellings: build_entry_spellings(
            &pack_input.entries,
            &spellings_by_id,
            &listed_forms_by_id,
        ),
        text: text.map(|(text, _)| text),
    };
    let pack_arc: Arc<[u8]> = Arc::from(PackWriter::write_with_sections(
        &pack_input,
        OptionalSections {
            name_elements: name_elements.as_ref(),
            entry_meta: entry_meta.as_ref(),
            cross_links: cross_links.as_ref(),
            runic_spellings: &runic_spellings,
            entry_extras: Some(&entry_extras),
            ..OptionalSections::default()
        },
    )?);
    let opened = Pack::open(Arc::clone(&pack_arc))?;
    opened.verify()?;
    if pack_arc.len() > max_pack_bytes {
        return Err(BuildError::PackTooLarge {
            actual: pack_arc.len(),
            max: max_pack_bytes,
        });
    }
    write_atomic(&pack_path, &pack_arc)?;
    let pack_sha256 = sha256_hex(&pack_arc);

    let sqlite_path = req.output_dir.join(format!("{stem}.sqlite"));
    let sqlite_zst_path = req.output_dir.join(format!("{stem}.sqlite.zst"));
    write_sqlite_export_file(&sqlite_path, &pack_input)?;
    compress_asset_zst(&sqlite_path, &sqlite_zst_path)?;

    let jsonl_path = req.output_dir.join(format!("{stem}.jsonl"));
    let jsonl_zst_path = req.output_dir.join(format!("{stem}.jsonl.zst"));
    write_jsonl_export_file(&jsonl_path, &pack_input)?;
    compress_asset_zst(&jsonl_path, &jsonl_zst_path)?;

    let base_url = req.download_base_url.map(str::to_owned).unwrap_or_else(|| {
        format!(
            "https://github.com/wurdanet/wurda-lexicon-data/releases/download/{}",
            req.data_version
        )
    });
    let pack_url = format!("{}/{}", base_url.trim_end_matches('/'), pack_filename);
    let mut manifest_pack = build_manifest_pack(
        format!("lexicon-{}", req.language),
        req.language,
        pack_url,
        &pack_arc,
        format!("{pack_filename}.minisig"),
    );
    manifest_pack.format = format!("{}.{}", opened.header().major, opened.header().minor);
    let manifest = ReleaseManifest::new(
        req.data_version,
        &config.release.min_sdk,
        vec![manifest_pack],
    );
    let manifest_bytes = manifest.to_json_vec()?;
    let manifest_path = req.output_dir.join("manifest.json");
    write_atomic(&manifest_path, &manifest_bytes)?;

    Ok(BuildOutput {
        pack_path,
        pack_sha256,
        sqlite_path,
        sqlite_zst_path,
        jsonl_path,
        jsonl_zst_path,
        manifest_path,
        report_json_path,
        report_md_path,
        manifest,
        report,
        updated_id_map: (req.mode == BuildMode::Release).then_some(id_map),
    })
}

fn stream_verify_and_import(
    config: &BuildConfig,
    extract_path: &Path,
    language: &str,
    import_opts: &ImportOptions,
) -> Result<ImportReport, BuildError> {
    let ext = extract_path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let is_zst = ext.as_deref() == Some("zst");
    let is_gz = ext.as_deref() == Some("gz");
    if !is_zst && !is_gz {
        return Err(BuildError::Extract(ExtractError::InvalidConfig(format!(
            "extract '{}' must be a pinned .jsonl.zst or .jsonl.gz file",
            extract_path.display()
        ))));
    }

    let file = File::open(extract_path)?;
    let import_cfg = ImportConfig {
        dump_date: config.source.dump_date.clone(),
        lang_code: language.to_owned(),
    };

    let (import_res, drain_content_err, drain_compressed_err, content_sha, compressed_sha) =
        if is_zst {
            let compressed_hasher = HashingReader::new(file);
            let decoder = zstd::stream::read::Decoder::new(compressed_hasher)?;
            let mut content_hasher = HashingReader::new(decoder);
            let import_res = {
                let reader = BufReader::new(&mut content_hasher);
                import_jsonl_with_options(reader, &import_cfg, import_opts)
            };
            let drain_content_err = io::copy(&mut content_hasher, &mut io::sink()).err();
            let (decoder, content_sha) = content_hasher.finish();
            let mut compressed_reader = decoder.finish();
            let drain_compressed_err = io::copy(&mut compressed_reader, &mut io::sink()).err();
            let (_file, compressed_sha) = compressed_reader.into_inner().finish();
            (
                import_res,
                drain_content_err,
                drain_compressed_err,
                content_sha,
                compressed_sha,
            )
        } else {
            let compressed_hasher = HashingReader::new(file);
            let decoder = flate2::read::MultiGzDecoder::new(compressed_hasher);
            let mut content_hasher = HashingReader::new(decoder);
            let import_res = {
                let reader = BufReader::new(&mut content_hasher);
                import_jsonl_with_options(reader, &import_cfg, import_opts)
            };
            let drain_content_err = io::copy(&mut content_hasher, &mut io::sink()).err();
            let (decoder, content_sha) = content_hasher.finish();
            let mut compressed_reader = decoder.into_inner();
            let drain_compressed_err = io::copy(&mut compressed_reader, &mut io::sink()).err();
            let (_file, compressed_sha) = compressed_reader.finish();
            (
                import_res,
                drain_content_err,
                drain_compressed_err,
                content_sha,
                compressed_sha,
            )
        };

    // Always report compressed or uncompressed checksum mismatch before any zstd/JSON parse error.
    if compressed_sha != config.source.extract_sha256 {
        return Err(BuildError::Extract(ExtractError::HashMismatch {
            expected: config.source.extract_sha256.clone(),
            actual: compressed_sha,
        }));
    }
    if content_sha != config.source.extract_content_sha256 {
        return Err(BuildError::Extract(ExtractError::HashMismatch {
            expected: config.source.extract_content_sha256.clone(),
            actual: content_sha,
        }));
    }
    if let Some(err) = drain_compressed_err {
        return Err(BuildError::Io(err));
    }
    if let Some(err) = drain_content_err {
        return Err(BuildError::Io(err));
    }
    Ok(import_res?)
}

fn collect_redirects(id_map: &IdMap) -> Vec<RedirectRecord> {
    let mut out = Vec::new();
    for row in id_map.entries().values() {
        match &row.state {
            IdState::Active => {}
            IdState::Redirect(target) => {
                out.push(RedirectRecord {
                    old_id: row.id.clone(),
                    target: RedirectTarget::Redirect(target.clone()),
                });
            }
            IdState::Retired => {
                out.push(RedirectRecord {
                    old_id: row.id.clone(),
                    target: RedirectTarget::Retired,
                });
            }
        }
    }
    out.sort_by(|a, b| a.old_id.cmp(&b.old_id));
    out
}

fn name_sources_to_inputs(sources: &[NameSource]) -> Vec<SourceInput> {
    sources
        .iter()
        .map(|src| match src {
            NameSource::Wiktionary { page, dump_date } => SourceInput::Wiktionary {
                page: page.clone(),
                url: format!("https://en.wiktionary.org/wiki/{}", page.replace(' ', "_")),
                dump_date: dump_date.clone(),
            },
            NameSource::Inscription { inscription } => SourceInput::Inscription {
                inscription: inscription.clone(),
            },
        })
        .collect()
}

fn apply_name_elements_to_entries(entries: &mut [EntryInput], data: &NameElementsData) {
    let first_by_id: BTreeMap<&str, _> = data
        .first_elements
        .iter()
        .map(|el| (el.entry_id.as_str(), el))
        .collect();
    let second_by_id: BTreeMap<&str, _> = data
        .second_elements
        .iter()
        .map(|el| (el.entry_id.as_str(), el))
        .collect();

    for entry in entries {
        if entry.name.is_some() {
            continue;
        }
        let first = first_by_id.get(entry.id.as_str()).copied();
        let second = second_by_id.get(entry.id.as_str()).copied();
        if first.is_none() && second.is_none() {
            continue;
        }

        let mut positions = Vec::new();
        let mut sources = Vec::new();
        let mut compounding_stem = None;
        let mut gender = None;
        let mut review = None;

        if let Some(el) = first {
            positions.push(Position::First);
            compounding_stem = el.forms.first().map(|f| f.form.clone());
            sources.extend(name_sources_to_inputs(&el.sources));
            review = Some(ReviewInput {
                status: el.review.status,
                by: el.review.by.clone(),
                date: el.review.date.clone(),
            });
        }
        if let Some(el) = second {
            positions.push(Position::Second);
            gender = Some(el.gender);
            if sources.is_empty() {
                sources.extend(name_sources_to_inputs(&el.sources));
            }
            if review.is_none() {
                review = Some(ReviewInput {
                    status: el.review.status,
                    by: el.review.by.clone(),
                    date: el.review.date.clone(),
                });
            }
        }

        entry.name = Some(NameInput {
            kind: NameKind::Element,
            positions,
            compounding_stem,
            gender,
            sources,
            review: review.expect("at least one element matched"),
        });
    }
}

fn validate_entry_sources(entries: &[EntryInput], works: &WorksFile, report: &mut BuildReport) {
    for entry in entries {
        if entry.sources.is_empty() {
            report.errors.push(DiagnosticItem {
                code: "unsourced_fact".to_owned(),
                entry_id: entry.id.clone(),
                detail: "entry has no sources".to_owned(),
            });
        }
        for src in &entry.sources {
            check_source(src, &entry.id, "entry", works, report);
        }
        if let Some(g) = &entry.gender {
            check_source(&g.source, &entry.id, "gender", works, report);
        }
        if let Some(c) = &entry.class {
            check_source(&c.source, &entry.id, "class", works, report);
        }
        if let Some(s) = &entry.stems {
            check_source(&s.source, &entry.id, "stems", works, report);
        }
        for ov in &entry.overrides {
            check_source(&ov.source, &entry.id, "override", works, report);
        }
        for sense in &entry.senses {
            for gloss in &sense.glosses {
                check_source(&gloss.source, &entry.id, "gloss", works, report);
            }
        }
        if let Some(name) = &entry.name {
            if name.sources.is_empty() {
                report.errors.push(DiagnosticItem {
                    code: "unsourced_fact".to_owned(),
                    entry_id: entry.id.clone(),
                    detail: "name metadata has no sources".to_owned(),
                });
            }
            for src in &name.sources {
                check_source(src, &entry.id, "name", works, report);
            }
        }
        for link in &entry.etymology.links {
            check_source(&link.source, &entry.id, "etymology", works, report);
        }
        check_descendant_sources(&entry.etymology.descendants, &entry.id, works, report);
    }
}

fn check_descendant_sources(
    nodes: &[DescendantInput],
    entry_id: &str,
    works: &WorksFile,
    report: &mut BuildReport,
) {
    for node in nodes {
        check_source(&node.source, entry_id, "descendant", works, report);
        check_descendant_sources(&node.children, entry_id, works, report);
    }
}

fn check_source(
    src: &SourceInput,
    entry_id: &str,
    fact_name: &str,
    works: &WorksFile,
    report: &mut BuildReport,
) {
    match src {
        SourceInput::Wiktionary {
            page,
            url,
            dump_date,
        } => {
            if page.trim().is_empty() || url.trim().is_empty() || dump_date.trim().is_empty() {
                report.errors.push(DiagnosticItem {
                    code: "unsourced_fact".to_owned(),
                    entry_id: entry_id.to_owned(),
                    detail: format!("{fact_name} Wiktionary source has empty field"),
                });
            }
        }
        SourceInput::Work { work, locator } => {
            if work.trim().is_empty() || locator.trim().is_empty() {
                report.errors.push(DiagnosticItem {
                    code: "unsourced_fact".to_owned(),
                    entry_id: entry_id.to_owned(),
                    detail: format!("{fact_name} work source has empty key or locator"),
                });
            } else if !works.works.contains_key(work) {
                report.errors.push(DiagnosticItem {
                    code: "unsourced_fact".to_owned(),
                    entry_id: entry_id.to_owned(),
                    detail: format!("{fact_name} cites unknown work '{work}'"),
                });
            }
        }
        SourceInput::Inscription { inscription } => {
            if inscription.trim().is_empty() {
                report.errors.push(DiagnosticItem {
                    code: "unsourced_fact".to_owned(),
                    entry_id: entry_id.to_owned(),
                    detail: format!("{fact_name} inscription source is empty"),
                });
            }
        }
    }
}

struct WiktionaryLeadContext<'a> {
    enabled: bool,
    extra_by_id: &'a BTreeMap<String, Vec<crate::pack_writer::WiktionaryFormInput>>,
    defective_slots_by_id: &'a BTreeMap<String, BTreeSet<String>>,
    defective_table_ids: &'a BTreeSet<String>,
}

fn attach_adj_form_of_records(
    entries: &[EntryInput],
    records: &[AdjFormOfRecord],
    extra_by_id: &mut BTreeMap<String, Vec<crate::pack_writer::WiktionaryFormInput>>,
) {
    let mut adj_by_lemma: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for entry in entries {
        if entry.pos == Pos::Adj {
            let norm: String = entry.lemma.trim().nfc().collect();
            adj_by_lemma.entry(norm).or_default().push(&entry.id);
        }
    }

    let mut existing_slots: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for entry in entries {
        if entry.pos != Pos::Adj {
            continue;
        }
        let mut set = BTreeSet::new();
        for wf in &entry.wiktionary_forms {
            set.insert(wf.slot.clone());
        }
        if let Some(extras) = extra_by_id.get(&entry.id) {
            for wf in extras {
                set.insert(wf.slot.clone());
            }
        }
        existing_slots.insert(entry.id.clone(), set);
    }

    // Track already-attached `(entry_id, slot, form)` to deduplicate preserving order.
    let mut seen_form: BTreeSet<(String, String, String)> = BTreeSet::new();
    for rec in records {
        let Some(cands) = adj_by_lemma.get(&rec.base_lemma) else {
            continue;
        };
        if cands.len() != 1 {
            continue;
        }
        let entry_id = cands[0];
        let base_slots = existing_slots.get(entry_id);
        for slot in expand_adj_form_of_tags(&rec.tags) {
            // Do not overwrite a slot already populated by a Wiktionary table (`forms` / `non-decl-cell`).
            if base_slots.is_some_and(|s| s.contains(&slot)) {
                continue;
            }
            if seen_form.insert((entry_id.to_owned(), slot.clone(), rec.form.clone())) {
                extra_by_id.entry(entry_id.to_owned()).or_default().push(
                    crate::pack_writer::WiktionaryFormInput {
                        slot,
                        form: rec.form.clone(),
                    },
                );
            }
        }
    }
}

fn expand_adj_form_of_tags(tags: &[String]) -> Vec<String> {
    let has = |t: &str| tags.iter().any(|x| x == t);
    let mut degrees = Vec::new();
    if has("comparative") {
        degrees.push("comparative");
    }
    if has("superlative") {
        degrees.push("superlative");
    }
    if degrees.is_empty() || has("positive") {
        degrees.push("");
    }

    let mut cases = Vec::new();
    for c in ["nominative", "accusative", "dative", "genitive"] {
        if has(c) {
            cases.push(c);
        }
    }
    let mut genders = Vec::new();
    for g in ["masculine", "feminine", "neuter"] {
        if has(g) {
            genders.push(g);
        }
    }
    let mut numbers = Vec::new();
    for n in ["singular", "plural"] {
        if has(n) {
            numbers.push(n);
        }
    }
    let mut strengths = Vec::new();
    for s in ["strong", "weak"] {
        if has(s) {
            strengths.push(s);
        }
    }

    // Bare comparative / superlative headword form-of.
    if cases.is_empty() && genders.is_empty() && numbers.is_empty() && strengths.is_empty() {
        return degrees
            .into_iter()
            .filter(|d| !d.is_empty())
            .map(str::to_owned)
            .collect();
    }

    // Require positive degree + case + gender + number + strength for full paradigm slots.
    if !degrees.contains(&"")
        || cases.is_empty()
        || genders.is_empty()
        || numbers.is_empty()
        || strengths.is_empty()
    {
        return Vec::new();
    }

    let mut out = Vec::new();
    for c in &cases {
        for g in &genders {
            for n in &numbers {
                for s in &strengths {
                    let mut parts = [*c, *g, *n, *s];
                    parts.sort();
                    out.push(parts.join("."));
                }
            }
        }
    }
    out
}

fn collect_ordered_wiktionary_forms(
    entry: &EntryInput,
    extra: &[crate::pack_writer::WiktionaryFormInput],
    suffix_rules: &SuffixExpansionRules,
    report: &mut BuildReport,
) -> BTreeMap<String, Vec<String>> {
    let is_suffix_lemma = entry.lemma.trim_start_matches('*').starts_with('-');
    let mut raw_by_slot: BTreeMap<String, RawCellForms> = BTreeMap::new();
    for wf in entry.wiktionary_forms.iter().chain(extra.iter()) {
        let trimmed = wf.form.trim();
        if matches!(trimmed, "" | "-" | "\u{2014}" | "\u{2013}" | "?") {
            continue;
        }
        match map_wiktextract_slot_to_ud(&wf.slot, &mut report.unmapped_wiktionary_tags) {
            MappedSlot::Slot(ud_slot) => {
                let cell = raw_by_slot.entry(ud_slot).or_default();
                if !is_suffix_lemma && trimmed.starts_with('-') && trimmed.len() > 1 {
                    cell.suffixes.push(trimmed.to_owned());
                } else {
                    let norm = trimmed.trim_start_matches('*').nfc().collect::<String>();
                    if !norm.is_empty() && !cell.full_forms.contains(&norm) {
                        cell.full_forms.push(norm);
                    }
                }
            }
            MappedSlot::UntaggedFiniteVerb => {
                report
                    .uncompared_verb_slots
                    .push((entry.id.clone(), wf.slot.clone()));
            }
            MappedSlot::Unmapped => {}
        }
    }

    let mut wik_by_slot: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (ud_slot, raw_cell) in raw_by_slot {
        let mut forms_vec = raw_cell.full_forms;
        if !raw_cell.suffixes.is_empty() {
            if let Some(sibling) = forms_vec.first().cloned() {
                for suf in &raw_cell.suffixes {
                    if let Some(expanded) =
                        expand_suffix_against_sibling(&sibling, suf, suffix_rules)
                    {
                        let norm = expanded.trim_start_matches('*').nfc().collect::<String>();
                        if !norm.is_empty() && !forms_vec.contains(&norm) {
                            forms_vec.push(norm);
                        }
                    } else {
                        report.suffix_only_wiktionary_cells.push((
                            entry.id.clone(),
                            ud_slot.clone(),
                            suf.clone(),
                        ));
                    }
                }
            } else {
                for suf in raw_cell.suffixes {
                    report.suffix_only_wiktionary_cells.push((
                        entry.id.clone(),
                        ud_slot.clone(),
                        suf,
                    ));
                }
            }
        }
        if !forms_vec.is_empty() {
            wik_by_slot.insert(ud_slot, forms_vec);
        }
    }
    wik_by_slot
}

fn apply_class_runic_ending(
    class_info: &ClassInfo,
    slot_str: &str,
    form_text: &str,
) -> Option<String> {
    let target_slot = Slot::parse(slot_str).ok()?;
    let class_slot = class_info.slots.iter().find(|s| s.slot == target_slot)?;
    let strip_markers = |s: &str| s.replace("~i", "").replace("~u", "").replace("~a", "");

    let mut best: Option<(usize, String)> = None;
    for ending in &class_slot.endings {
        let Some(rt_raw) = &ending.runic_text else {
            continue;
        };
        let lat = strip_markers(&ending.text);
        let rt = strip_markers(rt_raw);
        if lat.is_empty() || lat == rt {
            continue;
        }
        if let Some(stem) = form_text.strip_suffix(lat.as_str()) {
            // Avoid rewriting `rr` -> `rʀ` when the ending is bare `r`.
            if lat == "r" && stem.ends_with('r') {
                continue;
            }
            let cand = format!("{stem}{rt}");
            if cand != form_text {
                match &best {
                    Some((len, _)) if *len >= lat.len() => {}
                    _ => best = Some((lat.len(), cand)),
                }
            }
        }
    }
    best.map(|(_, s)| s)
}

fn rebuild_expected_wiktionary_tables(
    entries: &[EntryInput],
    extra_by_id: &BTreeMap<String, Vec<crate::pack_writer::WiktionaryFormInput>>,
    classes_by_id: &BTreeMap<String, &ClassInfo>,
    suffix_rules: &SuffixExpansionRules,
) -> BTreeMap<String, BTreeMap<String, Vec<String>>> {
    let mut out = BTreeMap::new();
    let mut scratch_report = BuildReport::default();
    for entry in entries {
        if is_dictionary_only(entry) {
            continue;
        }
        if let Some(cls) = &entry.class
            && !classes_by_id.contains_key(cls.value.as_str())
        {
            continue;
        }
        let extra = extra_by_id.get(&entry.id).map(Vec::as_slice).unwrap_or(&[]);
        if entry.wiktionary_forms.is_empty() && extra.is_empty() {
            continue;
        }
        let tbl = collect_ordered_wiktionary_forms(entry, extra, suffix_rules, &mut scratch_report);
        if !tbl.is_empty() {
            out.insert(entry.id.clone(), tbl);
        }
    }
    out
}

fn verify_no_wiktionary_contradictions(
    entries: &[EntryInput],
    expected_tables: &BTreeMap<String, BTreeMap<String, Vec<String>>>,
) -> Result<(), BuildError> {
    let mut count = 0usize;
    let mut samples = Vec::new();
    for entry in entries {
        let Some(expected) = expected_tables.get(&entry.id) else {
            continue;
        };
        let mut stored: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for fm in &entry.forms {
            stored
                .entry(fm.slot.as_str())
                .or_default()
                .push(fm.form.as_str());
        }
        for (slot, wforms) in expected {
            let sforms: Vec<&str> = stored.get(slot.as_str()).cloned().unwrap_or_default();
            let wrefs: Vec<&str> = wforms.iter().map(String::as_str).collect();
            if sforms != wrefs {
                count += 1;
                if samples.len() < 20 {
                    samples.push(format!(
                        "{} [{}]: stored={:?} wiktionary={:?}",
                        entry.id, slot, sforms, wrefs
                    ));
                }
            }
        }
    }
    if count > 0 {
        return Err(BuildError::WiktionaryContradiction { count, samples });
    }
    Ok(())
}

/// Cells that a verb with principal parts may have different from its class: the ablaut and the
/// endings are safe, only single forms such as the second person singular vary.
const MAX_IRREGULAR_CELLS: usize = 2;

/// Gives each entry with candidate classes the first class that generates its Wiktionary table.
///
/// The class must fill the same slots as the table. Entries without a fitting class keep their
/// Wiktionary forms and are listed in the report with the closest class.
fn assign_table_classes(
    entries: &mut [EntryInput],
    morphology: &Morphology,
    classes_by_id: &BTreeMap<String, &ClassInfo>,
    candidates_by_id: &BTreeMap<String, Vec<String>>,
    suffix_rules: &SuffixExpansionRules,
    wik_ctx: &WiktionaryLeadContext<'_>,
    report: &mut BuildReport,
) {
    for entry in entries.iter_mut() {
        let Some(candidates) = candidates_by_id.get(&entry.id) else {
            continue;
        };
        if entry.class.is_some() || entry.wiktionary_forms.is_empty() {
            continue;
        }
        let table =
            collect_ordered_wiktionary_forms(entry, &[], suffix_rules, &mut BuildReport::default());
        let empty: BTreeSet<String> = wik_ctx
            .defective_slots_by_id
            .get(&entry.id)
            .into_iter()
            .flatten()
            .filter_map(
                |raw| match map_wiktextract_slot_to_ud(raw, &mut BTreeMap::new()) {
                    MappedSlot::Slot(slot) => Some(slot),
                    _ => None,
                },
            )
            .collect();
        let mut closest: Option<(Vec<String>, &str)> = None;
        let mut reasons = Vec::new();
        for class_id in candidates {
            let Some(class_info) = classes_by_id.get(class_id) else {
                report.errors.push(DiagnosticItem {
                    code: "unknown_class".to_owned(),
                    entry_id: entry.id.clone(),
                    detail: format!("inflection class '{class_id}' is not defined in Morphology"),
                });
                continue;
            };
            let generated = build_principal_parts(class_info, entry).and_then(|stems| {
                morphology
                    .generate(&GenerateRequest {
                        language: &entry.lang,
                        lemma: &entry.lemma,
                        class: class_id,
                        gender: entry.gender.as_ref().map(|g| to_morph_gender(g.value)),
                        stems: stems.as_ref(),
                        overrides: &[],
                    })
                    .map_err(|err| err.to_string())
            });
            let paradigm = match generated {
                Ok(paradigm) => paradigm,
                Err(reason) => {
                    reasons.push(reason);
                    continue;
                }
            };
            let mut different = Vec::new();
            let mut slots = BTreeSet::new();
            for row in &paradigm.rows {
                let slot = row.slot.to_string();
                let ours: BTreeSet<&str> = row.forms.iter().map(|f| f.text.as_str()).collect();
                let theirs: BTreeSet<&str> = table
                    .get(&slot)
                    .into_iter()
                    .flatten()
                    .map(String::as_str)
                    .collect();
                if ours != theirs && !(theirs.is_empty() && empty.contains(&slot)) {
                    different.push(slot.clone());
                }
                slots.insert(slot);
            }
            different.extend(
                table
                    .keys()
                    .filter(|slot| !slots.contains(*slot) && !slot.starts_with("Degree="))
                    .cloned(),
            );
            if closest
                .as_ref()
                .is_none_or(|(d, _)| different.len() < d.len())
            {
                closest = Some((different, class_id));
            }
        }
        let allowed = |class_id: &str| match classes_by_id[class_id].stem {
            StemRule::PrincipalParts { .. } => MAX_IRREGULAR_CELLS,
            _ => 0,
        };
        match closest {
            Some((different, class_id)) if different.len() <= allowed(class_id) => {
                let source = entry.sources[0].clone();
                entry.class = Some(crate::pack_writer::FactInput {
                    value: class_id.to_owned(),
                    source,
                    review: entry.review.clone(),
                });
            }
            Some((different, class_id)) => report.tables_without_class.push(DiagnosticItem {
                code: "no_class_fits".to_owned(),
                entry_id: entry.id.clone(),
                detail: format!(
                    "closest class '{class_id}' differs in {}: {}",
                    different.len(),
                    different.join(", ")
                ),
            }),
            None => report.tables_without_class.push(DiagnosticItem {
                code: "no_class_fits".to_owned(),
                entry_id: entry.id.clone(),
                detail: reasons.join("; "),
            }),
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn generate_and_compare_forms(
    entries: &mut [EntryInput],
    morphology: &Morphology,
    classes_by_id: &BTreeMap<String, &ClassInfo>,
    accepted: &[AcceptedDifference],
    suffix_rules: &SuffixExpansionRules,
    fail_on_diff: bool,
    mode: BuildMode,
    wik_ctx: &WiktionaryLeadContext<'_>,
    report: &mut BuildReport,
) -> (
    BTreeMap<(String, String), String>,
    BTreeMap<String, BTreeMap<String, Vec<String>>>,
) {
    let mut runic_texts = BTreeMap::new();
    let mut expected_wikt_tables: BTreeMap<String, BTreeMap<String, Vec<String>>> = BTreeMap::new();
    for entry in entries {
        let extra_slice = wik_ctx
            .extra_by_id
            .get(&entry.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let has_any_wikt = !entry.wiktionary_forms.is_empty() || !extra_slice.is_empty();

        // The table of a compound comes from its last part when it is asked for.
        if has_compound_last_part_source(entry) {
            continue;
        }

        // When Wiktionary leads and an entry has Wiktionary forms but no Morphology class,
        // store Wiktionary's forms directly with FormOrigin::Wiktionary.
        let Some(class_fact) = &entry.class else {
            if wik_ctx.enabled && has_any_wikt && !is_dictionary_only(entry) {
                let wik_map =
                    collect_ordered_wiktionary_forms(entry, extra_slice, suffix_rules, report);
                if !wik_map.is_empty() {
                    let mut form_rows = Vec::new();
                    for (slot, forms) in &wik_map {
                        for form in forms {
                            form_rows.push(FormInput {
                                slot: slot.clone(),
                                form: form.clone(),
                                origin: FormOrigin::Wiktionary,
                                rune_keys: Vec::new(),
                            });
                        }
                    }
                    entry.forms = form_rows;
                    expected_wikt_tables.insert(entry.id.clone(), wik_map);
                }
            }
            continue;
        };

        let class_id = class_fact.value.as_str();
        let Some(class_info) = classes_by_id.get(class_id) else {
            report.errors.push(DiagnosticItem {
                code: "unknown_class".to_owned(),
                entry_id: entry.id.clone(),
                detail: format!("inflection class '{class_id}' is not defined in Morphology"),
            });
            continue;
        };

        let mut wik_map_opt: Option<BTreeMap<String, Vec<String>>> = None;
        if wik_ctx.enabled && has_any_wikt && !is_dictionary_only(entry) {
            let wm = collect_ordered_wiktionary_forms(entry, extra_slice, suffix_rules, report);
            if !wm.is_empty() {
                wik_map_opt = Some(wm);
            }
        }

        let store_wikt_only =
            |entry: &mut EntryInput,
             wik_map: &BTreeMap<String, Vec<String>>,
             class_info: &ClassInfo,
             runic_texts: &mut BTreeMap<(String, String), String>| {
                let mut form_rows = Vec::new();
                for (slot, forms) in wik_map {
                    for form in forms {
                        if let Some(rt) = apply_class_runic_ending(class_info, slot, form) {
                            runic_texts
                                .entry((entry.id.clone(), form.clone()))
                                .or_insert(rt);
                        }
                        form_rows.push(FormInput {
                            slot: slot.clone(),
                            form: form.clone(),
                            origin: FormOrigin::Wiktionary,
                            rune_keys: Vec::new(),
                        });
                    }
                }
                entry.forms = form_rows;
            };

        let record_morph_err =
            |entry: &mut EntryInput,
             detail: String,
             wik_map_opt: Option<BTreeMap<String, Vec<String>>>,
             runic_texts: &mut BTreeMap<(String, String), String>,
             expected_wikt_tables: &mut BTreeMap<String, BTreeMap<String, Vec<String>>>,
             report: &mut BuildReport| {
                let is_gender_conflict = detail.starts_with("gender_mismatch");
                if wik_ctx.enabled
                    && !is_gender_conflict
                    && let Some(wm) = wik_map_opt
                {
                    report.wiktionary_morphology_notes.push(DiagnosticItem {
                        code: "morphology_error_wiktionary_table".to_owned(),
                        entry_id: entry.id.clone(),
                        detail,
                    });
                    store_wikt_only(entry, &wm, class_info, runic_texts);
                    expected_wikt_tables.insert(entry.id.clone(), wm);
                } else {
                    report.errors.push(DiagnosticItem {
                        code: "morphology_error".to_owned(),
                        entry_id: entry.id.clone(),
                        detail,
                    });
                    if let Some(wm) = wik_map_opt {
                        store_wikt_only(entry, &wm, class_info, runic_texts);
                        expected_wikt_tables.insert(entry.id.clone(), wm);
                    }
                }
            };

        let morph_gender = entry.gender.as_ref().map(|g| to_morph_gender(g.value));
        let morph_stems = match build_principal_parts(class_info, entry) {
            Ok(stems) => stems,
            Err(detail) => {
                record_morph_err(
                    entry,
                    detail,
                    wik_map_opt,
                    &mut runic_texts,
                    &mut expected_wikt_tables,
                    report,
                );
                continue;
            }
        };
        let mut morph_overrides = match convert_overrides(&entry.overrides) {
            Ok(ovs) => ovs,
            Err(detail) => {
                record_morph_err(
                    entry,
                    detail,
                    wik_map_opt,
                    &mut runic_texts,
                    &mut expected_wikt_tables,
                    report,
                );
                continue;
            }
        };
        if is_dictionary_only(entry)
            && morph_overrides.is_empty()
            && class_id == "noun.c1.m"
            && let Some(comp_ovs) = madr_compound_overrides(&entry.lemma)
        {
            let mut full_rows: BTreeMap<Slot, Vec<wurda_morphology::Form>> = BTreeMap::new();
            for (slot_str, form_text) in comp_ovs {
                if let Ok(slot) = Slot::parse(slot_str) {
                    full_rows
                        .entry(slot)
                        .or_default()
                        .push(wurda_morphology::Form {
                            text: form_text,
                            runic_text: None,
                            origin: MorphOrigin::Override,
                            rules: Vec::new(),
                        });
                }
            }
            if !full_rows.is_empty() {
                let rows = full_rows
                    .into_iter()
                    .map(|(slot, forms)| MorphRow { slot, forms })
                    .collect();
                morph_overrides.push(Override::Full { rows });
            }
        }

        let req = GenerateRequest {
            language: &entry.lang,
            lemma: &entry.lemma,
            class: class_id,
            gender: morph_gender,
            stems: morph_stems.as_ref(),
            overrides: &morph_overrides,
        };
        match morphology.generate(&req) {
            Ok(paradigm) => {
                if is_dictionary_only(entry) {
                    // Zoëga-only entries keep their verified class/stems/overrides and generate
                    // forms on demand so the full pack stays within the 5,000,000 B budget.
                    continue;
                }
                if wik_ctx.enabled
                    && let Some(wm) = wik_map_opt
                {
                    compare_with_wiktionary(
                        entry,
                        class_info,
                        &paradigm.rows,
                        accepted,
                        suffix_rules,
                        fail_on_diff,
                        mode,
                        report,
                    );

                    // Determine whether generated cells agree with every cell Wiktionary fills.
                    let mut gen_by_slot: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
                    for row in &paradigm.rows {
                        let fset: BTreeSet<String> = row
                            .forms
                            .iter()
                            .map(|f| f.text.trim().trim_start_matches('*').nfc().collect())
                            .collect();
                        gen_by_slot.insert(row.slot.to_string(), fset);
                    }
                    let mut compared_any = false;
                    let mut all_agree = true;
                    for (slot, wforms) in &wm {
                        if let Some(gset) = gen_by_slot.get(slot) {
                            compared_any = true;
                            let wset: BTreeSet<String> = wforms.iter().cloned().collect();
                            if *gset != wset {
                                all_agree = false;
                                break;
                            }
                        }
                    }
                    let allow_fill_empty = compared_any
                        && all_agree
                        && !wik_ctx.defective_table_ids.contains(&entry.id);
                    let defective_slots = wik_ctx.defective_slots_by_id.get(&entry.id);

                    let mut form_rows = Vec::new();
                    let mut seen_slots = BTreeSet::new();
                    for row in &paradigm.rows {
                        let slot = row.slot.to_string();
                        seen_slots.insert(slot.clone());
                        if let Some(wforms) = wm.get(&slot) {
                            for wf in wforms {
                                if let Some(rt) = row
                                    .forms
                                    .iter()
                                    .find(|f| f.text == *wf)
                                    .and_then(|f| f.runic_text.clone())
                                    .or_else(|| apply_class_runic_ending(class_info, &slot, wf))
                                {
                                    runic_texts
                                        .entry((entry.id.clone(), wf.clone()))
                                        .or_insert(rt);
                                }
                                form_rows.push(FormInput {
                                    slot: slot.clone(),
                                    form: wf.clone(),
                                    origin: FormOrigin::Wiktionary,
                                    rune_keys: Vec::new(),
                                });
                            }
                        } else if allow_fill_empty
                            && !defective_slots.is_some_and(|ds| {
                                ds.iter().any(|raw| {
                                    matches!(
                                        map_wiktextract_slot_to_ud(
                                            raw,
                                            &mut BTreeMap::new()
                                        ),
                                        MappedSlot::Slot(s) if s == slot
                                    )
                                })
                            })
                        {
                            for form in &row.forms {
                                let origin = match form.origin {
                                    MorphOrigin::Generated => FormOrigin::Generated,
                                    MorphOrigin::Override => FormOrigin::Overridden,
                                };
                                if let Some(rt) = &form.runic_text {
                                    runic_texts
                                        .entry((entry.id.clone(), form.text.clone()))
                                        .or_insert_with(|| rt.clone());
                                }
                                form_rows.push(FormInput {
                                    slot: slot.clone(),
                                    form: form.text.clone(),
                                    origin,
                                    rune_keys: Vec::new(),
                                });
                            }
                        }
                    }
                    // Include any Wiktionary slot not present in the generated paradigm.
                    for (slot, wforms) in &wm {
                        if seen_slots.contains(slot) {
                            continue;
                        }
                        for wf in wforms {
                            if let Some(rt) = apply_class_runic_ending(class_info, slot, wf) {
                                runic_texts
                                    .entry((entry.id.clone(), wf.clone()))
                                    .or_insert(rt);
                            }
                            form_rows.push(FormInput {
                                slot: slot.clone(),
                                form: wf.clone(),
                                origin: FormOrigin::Wiktionary,
                                rune_keys: Vec::new(),
                            });
                        }
                    }
                    entry.forms = form_rows;
                    expected_wikt_tables.insert(entry.id.clone(), wm);
                    continue;
                }

                let mut form_rows = Vec::new();
                for row in &paradigm.rows {
                    let slot = row.slot.to_string();
                    for form in &row.forms {
                        let origin = match form.origin {
                            MorphOrigin::Generated => FormOrigin::Generated,
                            MorphOrigin::Override => FormOrigin::Overridden,
                        };
                        if let Some(rt) = &form.runic_text {
                            runic_texts
                                .entry((entry.id.clone(), form.text.clone()))
                                .or_insert_with(|| rt.clone());
                        }
                        form_rows.push(FormInput {
                            slot: slot.clone(),
                            form: form.text.clone(),
                            origin,
                            rune_keys: Vec::new(),
                        });
                    }
                }
                entry.forms = form_rows;

                compare_with_wiktionary(
                    entry,
                    class_info,
                    &paradigm.rows,
                    accepted,
                    suffix_rules,
                    fail_on_diff,
                    mode,
                    report,
                );
            }
            Err(err) => {
                record_morph_err(
                    entry,
                    err.to_string(),
                    wik_map_opt,
                    &mut runic_texts,
                    &mut expected_wikt_tables,
                    report,
                );
            }
        }
    }
    (runic_texts, expected_wikt_tables)
}

fn build_principal_parts(
    class_info: &ClassInfo,
    entry: &EntryInput,
) -> Result<Option<PrincipalParts>, String> {
    match &class_info.stem {
        StemRule::PrincipalParts { count } => {
            let Some(stems_fact) = &entry.stems else {
                return Err(format!(
                    "class '{}' requires {count} principal-part stems",
                    class_info.id
                ));
            };
            let s = &stems_fact.value;
            match (*count, s.len()) {
                (4, 4) => Ok(Some(PrincipalParts {
                    present: s[0].clone(),
                    past_sing: s[1].clone(),
                    past_plur: s[2].clone(),
                    past_participle: s[3].clone(),
                })),
                (3, 3) => Ok(Some(PrincipalParts {
                    present: s[0].clone(),
                    past_sing: s[1].clone(),
                    past_plur: s[2].clone(),
                    past_participle: String::new(),
                })),
                (_, got) => Err(format!(
                    "class '{}' requires {count} principal-part stems, got {got}",
                    class_info.id
                )),
            }
        }
        StemRule::Strip { .. } | StemRule::StripAny { .. } | StemRule::FullOverride => Ok(None),
    }
}

fn convert_overrides(overrides: &[FormOverrideInput]) -> Result<Vec<Override>, String> {
    let mut out = Vec::with_capacity(overrides.len());
    let mut form_rows: BTreeMap<Slot, Vec<String>> = BTreeMap::new();
    let mut full_rows: BTreeMap<Slot, Vec<wurda_morphology::Form>> = BTreeMap::new();

    for ov in overrides {
        let slot = Slot::parse(&ov.slot)
            .map_err(|err| format!("invalid override slot '{}': {err}", ov.slot))?;
        match ov.kind {
            OverrideKind::Form => {
                let text = ov
                    .form
                    .clone()
                    .ok_or_else(|| format!("form override for '{}' missing form text", ov.slot))?;
                let bucket = form_rows.entry(slot).or_default();
                if !bucket.contains(&text) {
                    bucket.push(text);
                }
            }
            OverrideKind::Addition => {
                let text = ov.form.clone().ok_or_else(|| {
                    format!("addition override for '{}' missing form text", ov.slot)
                })?;
                out.push(Override::Add { slot, form: text });
            }
            OverrideKind::Defective => {
                out.push(Override::Defective { slot });
            }
            OverrideKind::FullTable => {
                let text = ov.form.clone().ok_or_else(|| {
                    format!("full_table override for '{}' missing form text", ov.slot)
                })?;
                full_rows
                    .entry(slot)
                    .or_default()
                    .push(wurda_morphology::Form {
                        text,
                        runic_text: None,
                        origin: MorphOrigin::Override,
                        rules: Vec::new(),
                    });
            }
        }
    }

    for (slot, forms) in form_rows {
        out.push(Override::Forms { slot, forms });
    }
    if !full_rows.is_empty() {
        let rows = full_rows
            .into_iter()
            .map(|(slot, forms)| MorphRow { slot, forms })
            .collect();
        out.push(Override::Full { rows });
    }
    Ok(out)
}

#[derive(Default)]
struct RawCellForms {
    full_forms: Vec<String>,
    suffixes: Vec<String>,
}

struct SuffixExpansionRules {
    pairs: Vec<(String, String)>,
    endings: Vec<String>,
}

impl SuffixExpansionRules {
    fn from_language_config(language: &str, cfg: &LanguageConfig) -> Self {
        if !cfg.sibling_suffix_pairs.is_empty() || !cfg.sibling_suffix_endings.is_empty() {
            return Self {
                pairs: cfg
                    .sibling_suffix_pairs
                    .iter()
                    .map(|p| (p[0].clone(), p[1].clone()))
                    .collect(),
                endings: cfg.sibling_suffix_endings.clone(),
            };
        }
        if language == "gem-pro" {
            // Legacy fallback when `[language.gem-pro]` in `config/build.toml` omits
            // `sibling_suffix_pairs` / `sibling_suffix_endings`.
            return Self {
                pairs: vec![("ijas".to_owned(), "īs".to_owned())],
                endings: vec![
                    "asuh".to_owned(),
                    "as".to_owned(),
                    "ą".to_owned(),
                    "į".to_owned(),
                    "ų".to_owned(),
                ],
            };
        }
        Self {
            pairs: Vec::new(),
            endings: Vec::new(),
        }
    }
}

fn expand_suffix_against_sibling(
    sibling: &str,
    raw_suffix: &str,
    rules: &SuffixExpansionRules,
) -> Option<String> {
    let suffix = raw_suffix.strip_prefix('-')?;
    if suffix.is_empty() {
        return None;
    }
    let clean_sib = sibling.trim().trim_start_matches('*');
    for (sib_ending, target_suffix) in &rules.pairs {
        if suffix == target_suffix
            && let Some(stem) = clean_sib.strip_suffix(sib_ending.as_str())
        {
            return Some(format!("{stem}{suffix}"));
        }
    }
    for ending in &rules.endings {
        if let Some(stem) = clean_sib.strip_suffix(ending.as_str()) {
            return Some(format!("{stem}{suffix}"));
        }
    }
    None
}

#[derive(Debug, PartialEq, Eq)]
enum MappedSlot {
    Slot(String),
    UntaggedFiniteVerb,
    Unmapped,
}

#[allow(clippy::too_many_arguments)]
fn compare_with_wiktionary(
    entry: &EntryInput,
    class_info: &ClassInfo,
    generated_rows: &[MorphRow],
    accepted: &[AcceptedDifference],
    suffix_rules: &SuffixExpansionRules,
    fail_on_diff: bool,
    mode: BuildMode,
    report: &mut BuildReport,
) {
    if entry.wiktionary_forms.is_empty() {
        return;
    }

    let is_suffix_lemma = entry.lemma.trim_start_matches('*').starts_with('-');
    let mut raw_by_slot: BTreeMap<String, RawCellForms> = BTreeMap::new();
    for wf in &entry.wiktionary_forms {
        let trimmed = wf.form.trim();
        if matches!(trimmed, "" | "-" | "\u{2014}" | "\u{2013}" | "?") {
            continue;
        }
        match map_wiktextract_slot_to_ud(&wf.slot, &mut report.unmapped_wiktionary_tags) {
            MappedSlot::Slot(ud_slot) => {
                let cell = raw_by_slot.entry(ud_slot).or_default();
                if !is_suffix_lemma && trimmed.starts_with('-') && trimmed.len() > 1 {
                    cell.suffixes.push(trimmed.to_owned());
                } else {
                    let norm = trimmed.trim_start_matches('*').nfc().collect::<String>();
                    if !norm.is_empty() {
                        cell.full_forms.push(norm);
                    }
                }
            }
            MappedSlot::UntaggedFiniteVerb => {
                report
                    .uncompared_verb_slots
                    .push((entry.id.clone(), wf.slot.clone()));
            }
            MappedSlot::Unmapped => {}
        }
    }

    let mut wik_by_slot: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (ud_slot, raw_cell) in raw_by_slot {
        let mut forms_set: BTreeSet<String> = raw_cell.full_forms.iter().cloned().collect();
        if !raw_cell.suffixes.is_empty() {
            if let Some(sibling) = raw_cell.full_forms.first() {
                for suf in &raw_cell.suffixes {
                    if let Some(expanded) =
                        expand_suffix_against_sibling(sibling, suf, suffix_rules)
                    {
                        let norm = expanded.trim_start_matches('*').nfc().collect::<String>();
                        if !norm.is_empty() {
                            forms_set.insert(norm);
                        }
                    } else {
                        report.suffix_only_wiktionary_cells.push((
                            entry.id.clone(),
                            ud_slot.clone(),
                            suf.clone(),
                        ));
                    }
                }
            } else {
                for suf in raw_cell.suffixes {
                    report.suffix_only_wiktionary_cells.push((
                        entry.id.clone(),
                        ud_slot.clone(),
                        suf,
                    ));
                }
            }
        }
        if !forms_set.is_empty() {
            wik_by_slot.insert(ud_slot, forms_set);
        }
    }

    let mut wurda_by_slot: BTreeMap<String, (Option<Slot>, BTreeSet<String>)> = BTreeMap::new();
    for row in generated_rows {
        let forms: BTreeSet<String> = row
            .forms
            .iter()
            .map(|f| f.text.trim().trim_start_matches('*').nfc().collect())
            .collect();
        wurda_by_slot.insert(row.slot.to_string(), (Some(row.slot.clone()), forms));
    }

    let all_slots: BTreeSet<String> = wurda_by_slot
        .keys()
        .chain(wik_by_slot.keys())
        .cloned()
        .collect();

    for slot_str in all_slots {
        let Some(wik_set) = wik_by_slot.get(&slot_str) else {
            continue;
        };
        let (parsed_slot_opt, wurda_set) = wurda_by_slot
            .get(&slot_str)
            .cloned()
            .unwrap_or_else(|| (Slot::parse(&slot_str).ok(), BTreeSet::new()));
        if wurda_set == *wik_set {
            continue;
        }

        let is_accepted = parsed_slot_opt.as_ref().is_some_and(|slot_obj| {
            accepted.iter().any(|acc| {
                if acc.entry_id != entry.id || &acc.slot != slot_obj {
                    return false;
                }
                let acc_wurda: BTreeSet<&str> =
                    acc.wurda_forms.iter().map(String::as_str).collect();
                let acc_wik: BTreeSet<&str> =
                    acc.wiktionary_forms.iter().map(String::as_str).collect();
                let cur_wurda: BTreeSet<&str> = wurda_set.iter().map(String::as_str).collect();
                let cur_wik: BTreeSet<&str> = wik_set.iter().map(String::as_str).collect();
                acc_wurda == cur_wurda && acc_wik == cur_wik
            })
        });
        if is_accepted {
            report.accepted_form_differences += 1;
            continue;
        }

        report.form_differences.push(FormDiffItem {
            entry_id: entry.id.clone(),
            class: class_info.id.clone(),
            slot: slot_str.clone(),
            wurda_forms: wurda_set.into_iter().collect(),
            wiktionary_forms: wik_set.iter().cloned().collect(),
        });
        if fail_on_diff && mode == BuildMode::Release {
            report.errors.push(DiagnosticItem {
                code: "form_difference".to_owned(),
                entry_id: entry.id.clone(),
                detail: format!(
                    "unexplained form difference for {} at {slot_str}",
                    class_info.id
                ),
            });
        }
    }
}

fn map_wiktextract_slot_to_ud(
    raw_slot: &str,
    unmapped_tags: &mut BTreeMap<String, usize>,
) -> MappedSlot {
    if raw_slot == "untagged" {
        return MappedSlot::Unmapped;
    }
    // Readers that know the cell by its position in the table give the slot itself.
    if raw_slot.contains('=') {
        return match Slot::parse(raw_slot) {
            Ok(slot) => MappedSlot::Slot(slot.to_string()),
            Err(_) => {
                *unmapped_tags.entry(raw_slot.to_owned()).or_default() += 1;
                MappedSlot::Unmapped
            }
        };
    }
    let is_participle = raw_slot.split('.').any(|t| t == "participle");
    let is_infinitive = raw_slot.split('.').any(|t| t == "infinitive");
    let mut features = Vec::new();
    let mut has_person = false;
    let mut has_mood = false;
    let mut has_tense = false;
    let mut has_verb_form = false;

    for tag in raw_slot.split('.') {
        match tag {
            "nominative" => features.push((Feature::Case, Value::Nom)),
            "definite" => features.push((Feature::Definite, Value::Def)),
            "indefinite" => features.push((Feature::Definite, Value::IndDef)),
            "vocative" => features.push((Feature::Case, Value::Voc)),
            "accusative" => features.push((Feature::Case, Value::Acc)),
            "genitive" => features.push((Feature::Case, Value::Gen)),
            "dative" => features.push((Feature::Case, Value::Dat)),
            "instrumental" => features.push((Feature::Case, Value::Ins)),
            "positive" => features.push((Feature::Degree, Value::Pos)),
            "comparative" => features.push((Feature::Degree, Value::Cmp)),
            "superlative" => features.push((Feature::Degree, Value::Sup)),
            "masculine" => features.push((Feature::Gender, Value::Masc)),
            "feminine" => features.push((Feature::Gender, Value::Fem)),
            "neuter" => features.push((Feature::Gender, Value::Neut)),
            "indicative" => {
                has_mood = true;
                features.push((Feature::Mood, Value::Ind));
            }
            "subjunctive" => {
                if !is_participle {
                    has_mood = true;
                    features.push((Feature::Mood, Value::Sub));
                }
            }
            "imperative" => {
                has_mood = true;
                features.push((Feature::Mood, Value::Imp));
            }
            "singular" => features.push((Feature::Number, Value::Sing)),
            "dual" => features.push((Feature::Number, Value::Dual)),
            "plural" => features.push((Feature::Number, Value::Plur)),
            "first-person" => {
                has_person = true;
                features.push((Feature::Person, Value::First));
            }
            "second-person" => {
                has_person = true;
                features.push((Feature::Person, Value::Second));
            }
            "third-person" => {
                has_person = true;
                features.push((Feature::Person, Value::Third));
            }
            "strong" => features.push((Feature::Strength, Value::Strong)),
            "weak" => features.push((Feature::Strength, Value::Weak)),
            "present" => {
                has_tense = true;
                features.push((Feature::Tense, Value::Pres));
            }
            "past" => {
                has_tense = true;
                features.push((Feature::Tense, Value::Past));
            }
            "infinitive" => {
                has_verb_form = true;
                features.push((Feature::VerbForm, Value::Inf));
            }
            "participle" => {
                has_verb_form = true;
                features.push((Feature::VerbForm, Value::Part));
            }
            "active" => {
                if !is_participle && !is_infinitive {
                    features.push((Feature::Voice, Value::Act));
                }
            }
            "passive" => features.push((Feature::Voice, Value::Pass)),
            "mediopassive" => features.push((Feature::Voice, Value::Mid)),
            other => {
                *unmapped_tags.entry(other.to_owned()).or_default() += 1;
                return MappedSlot::Unmapped;
            }
        }
    }

    if (has_person || has_mood) && !has_verb_form {
        if !has_tense {
            return MappedSlot::UntaggedFiniteVerb;
        }
        features.push((Feature::VerbForm, Value::Fin));
    }
    match Slot::new(features).ok() {
        Some(s) => MappedSlot::Slot(s.to_string()),
        None => MappedSlot::Unmapped,
    }
}

/// Lists the other spellings of every entry in the order the pack writer numbers the entries.
fn build_entry_spellings(
    entries: &[EntryInput],
    spellings: &BTreeMap<String, BTreeSet<String>>,
    forms: &BTreeMap<String, BTreeSet<String>>,
) -> Vec<EntrySpellings> {
    let list = |by_id: &BTreeMap<String, BTreeSet<String>>, id: &str| -> Vec<String> {
        by_id.get(id).into_iter().flatten().cloned().collect()
    };
    let mut ids: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
    ids.sort_unstable();
    ids.iter()
        .enumerate()
        .map(|(idx, id)| EntrySpellings {
            entry_idx: idx as u32,
            spellings: list(spellings, id),
            forms: list(forms, id),
        })
        .filter(|rec| !rec.spellings.is_empty() || !rec.forms.is_empty())
        .collect()
}

fn build_entry_meta_section(entries: &[EntryInput]) -> EntryMetaSection {
    let mut sorted: Vec<&EntryInput> = entries.iter().collect();
    sorted.sort_by(|a, b| a.id.cmp(&b.id));
    let mut records = Vec::new();
    for (idx, entry) in sorted.iter().enumerate() {
        let reconstructed_senses: Vec<u16> = entry
            .senses
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                s.tags
                    .iter()
                    .any(|t| t == "reconstruction" || t == "reconstructed")
            })
            .filter_map(|(i, _)| u16::try_from(i).ok())
            .collect();
        let no_table_reason = if entry.class.is_none()
            && entry.forms.is_empty()
            && !has_compound_last_part_source(entry)
            && matches!(
                entry.pos,
                wurda_lexicon::Pos::Noun | wurda_lexicon::Pos::Verb | wurda_lexicon::Pos::Adj
            ) {
            Some("no safe inflection class identified".to_owned())
        } else {
            None
        };
        records.push(EntryMetaRecord {
            entry_idx: idx as u32,
            dictionary_attested: true,
            no_table_reason,
            reconstructed_senses,
        });
    }
    EntryMetaSection { records }
}

/// How rendered spellings become rune keys, from the language's build configuration.
#[derive(Clone, Copy)]
struct RuneKeyRules<'a> {
    shared_family: Option<&'a str>,
    default_only: bool,
}

#[allow(clippy::type_complexity)]
fn spell_entries_and_forms(
    entries: &mut [EntryInput],
    alphabet: &Alphabet,
    config: &LanguageConfig,
    runic_texts: &BTreeMap<(String, String), String>,
    runic_overrides: &RunicSpellingOverrides,
    report: &mut BuildReport,
) -> Result<
    (
        BTreeMap<String, u16>,
        BTreeMap<String, Vec<EntrySpellingInfo>>,
    ),
    BuildError,
> {
    let pairings = config.pairings.as_slice();
    let rune_keys = RuneKeyRules {
        shared_family: config.shared_rune_key_family.as_deref(),
        default_only: config.default_rune_keys_only,
    };
    let replacements = &config.spelling_replacements;
    let mut orthography_majors = BTreeMap::new();
    for pairing_id in pairings {
        let pairing = alphabet
            .pairings()
            .iter()
            .find(|p| &p.id == pairing_id)
            .ok_or_else(|| {
                BuildError::InvalidRequest(format!(
                    "Alphabet pairing '{pairing_id}' from config/build.toml not found in rule pack"
                ))
            })?;
        let major: u16 = pairing
            .orthography
            .version
            .split('.')
            .next()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| {
                BuildError::InvalidRequest(format!(
                    "invalid orthography version '{}' for pairing '{pairing_id}'",
                    pairing.orthography.version
                ))
            })?;
        orthography_majors.insert(pairing_id.clone(), major);
    }

    let mut lemma_cache: BTreeMap<
        (String, String),
        Result<(Vec<String>, EntrySpellingInfo), String>,
    > = BTreeMap::new();
    let mut form_cache: BTreeMap<(String, String), Result<Vec<String>, String>> = BTreeMap::new();
    let mut entry_spellings: BTreeMap<String, Vec<EntrySpellingInfo>> = BTreeMap::new();

    for entry in entries {
        if crate::runic_spellings::is_rune_or_sign_lemma(&entry.lemma)
            || runic_overrides.skip_ids.contains(&entry.id)
        {
            entry.rune_keys = Vec::new();
            entry_spellings.insert(entry.id.clone(), Vec::new());
            continue;
        }
        let lemma_raw = runic_overrides
            .text_overrides
            .get(&entry.id)
            .map(String::as_str)
            .or_else(|| {
                runic_texts
                    .get(&(entry.id.clone(), entry.lemma.clone()))
                    .map(String::as_str)
            })
            .unwrap_or(entry.lemma.as_str());
        let lemma_norm = apply_spelling_replacements(lemma_raw, replacements);
        let lemma_spelling_input = lemma_norm.as_ref();
        let mut entry_keys = BTreeSet::new();
        let mut per_entry_info = Vec::with_capacity(pairings.len());
        for pairing_id in pairings {
            let key = (lemma_spelling_input.to_owned(), pairing_id.clone());
            let res = if let Some(cached) = lemma_cache.get(&key) {
                cached.clone()
            } else {
                let computed =
                    compute_rune_keys_traced(alphabet, lemma_spelling_input, pairing_id, rune_keys)
                        .map_err(|e| e.to_string());
                lemma_cache.insert(key, computed.clone());
                computed
            };
            match res {
                Ok((keys, info)) => {
                    entry_keys.extend(keys);
                    per_entry_info.push(info);
                }
                Err(err) => {
                    report.errors.push(DiagnosticItem {
                        code: "spelling_error".to_owned(),
                        entry_id: entry.id.clone(),
                        detail: format!("lemma '{}' ({pairing_id}): {err}", entry.lemma),
                    });
                }
            }
        }
        entry.rune_keys = entry_keys.into_iter().collect();
        entry_spellings.insert(entry.id.clone(), per_entry_info);

        for form in &mut entry.forms {
            let raw_input = runic_texts
                .get(&(entry.id.clone(), form.form.clone()))
                .map(String::as_str)
                .unwrap_or(form.form.as_str());
            let norm_input = apply_spelling_replacements(raw_input, replacements);
            let spelling_input = norm_input.as_ref();
            let mut form_keys = BTreeSet::new();
            for pairing_id in pairings {
                let key = (spelling_input.to_owned(), pairing_id.clone());
                let res = if let Some(cached) = form_cache.get(&key) {
                    cached.clone()
                } else {
                    let computed =
                        compute_rune_keys_untraced(alphabet, spelling_input, pairing_id, rune_keys)
                            .map_err(|e| e.to_string());
                    form_cache.insert(key, computed.clone());
                    computed
                };
                match res {
                    Ok(keys) => form_keys.extend(keys),
                    Err(err) => {
                        report.errors.push(DiagnosticItem {
                            code: "spelling_error".to_owned(),
                            entry_id: entry.id.clone(),
                            detail: format!("form '{}' ({}): {err}", form.form, form.slot),
                        });
                    }
                }
            }
            form.rune_keys = form_keys.into_iter().collect();
        }
    }

    Ok((orthography_majors, entry_spellings))
}

/// Applies the language's `spelling_replacements` to the text handed to Alphabet. Stored lemma
/// and form text is never modified.
fn apply_spelling_replacements<'a>(
    text: &'a str,
    replacements: &BTreeMap<char, String>,
) -> std::borrow::Cow<'a, str> {
    if replacements.is_empty() || !text.chars().any(|c| replacements.contains_key(&c)) {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match replacements.get(&ch) {
            Some(rep) => out.push_str(rep),
            None => out.push(ch),
        }
    }
    std::borrow::Cow::Owned(out)
}

fn compute_rune_keys_traced(
    alphabet: &Alphabet,
    text: &str,
    pairing_id: &str,
    rune_keys: RuneKeyRules<'_>,
) -> Result<(Vec<String>, EntrySpellingInfo), AlphabetError> {
    let rendering = alphabet.write(&WriteRequest {
        text,
        pairing: pairing_id,
        separator: None,
        direction: None,
        max_alternatives: if rune_keys.default_only { 0 } else { 4 },
        trace: true,
    })?;
    let keys = collect_rune_keys_from_rendering(&rendering, rune_keys.shared_family);
    let mut fired_rules = Vec::new();
    let mut seen_rules = BTreeSet::new();
    for step in &rendering.trace {
        if seen_rules.insert(step.rule.clone()) {
            fired_rules.push(step.rule.clone());
        }
    }
    let info = EntrySpellingInfo {
        pairing: pairing_id.to_owned(),
        runes: rendering.text,
        fired_rules,
    };
    Ok((keys, info))
}

fn compute_rune_keys_untraced(
    alphabet: &Alphabet,
    text: &str,
    pairing_id: &str,
    rune_keys: RuneKeyRules<'_>,
) -> Result<Vec<String>, AlphabetError> {
    let mut request = WriteRequest::new(text, pairing_id);
    if rune_keys.default_only {
        request.max_alternatives = 0;
    }
    let rendering = alphabet.write(&request)?;
    Ok(collect_rune_keys_from_rendering(
        &rendering,
        rune_keys.shared_family,
    ))
}

fn collect_rune_keys_from_rendering(
    rendering: &wurda_alphabet::Rendering,
    shared_family: Option<&str>,
) -> Vec<String> {
    let ortho_id = shared_family.unwrap_or(rendering.pairing.orthography.id.as_str());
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

fn strip_separators(translit: &str) -> String {
    translit
        .chars()
        .filter(|c| !matches!(c, ' ' | ':' | '·' | '᛫' | '᛬' | '᛭'))
        .collect()
}

fn normalize_exact_lemma(term: &str) -> String {
    term.trim().trim_start_matches('*').nfc().collect()
}

/// Resolves cross-language etymology links from `entries` against a verified `target_pack`
/// and returns the reverse [`CrossLinksSection`] (section 20) indexed by the entry order that
/// `PackWriter` writes (`entries` sorted by `id`).
///
/// Explicit `target_id` values targeting a language present in `target_pack` must exist in
/// `target_pack` (directly or via redirect), or this function returns [`BuildError::InvalidRequest`].
/// Ambiguous homographs (multiple entries with the same normalized lemma) are left unresolved,
/// except for `Inherited` links where a unique POS match exists.
pub fn resolve_cross_pack_links(
    entries: &mut [EntryInput],
    target_pack: &Pack,
) -> Result<CrossLinksSection, BuildError> {
    link_to_pack(entries, target_pack, false)
}

/// Like [`resolve_cross_pack_links`], and links that are still ambiguous go to the homograph that lists the entry's Wiktionary page among its descendants. When that leaves
/// several, or none lists it, the meaning given in the link decides.
pub fn resolve_cross_pack_links_with_homographs(
    entries: &mut [EntryInput],
    target_pack: &Pack,
) -> Result<CrossLinksSection, BuildError> {
    link_to_pack(entries, target_pack, true)
}

fn link_to_pack(
    entries: &mut [EntryInput],
    target_pack: &Pack,
    link_homographs: bool,
) -> Result<CrossLinksSection, BuildError> {
    let target_langs: BTreeSet<String> = target_pack.meta().languages.iter().cloned().collect();
    let id_entries = target_pack.id_index_entries()?;
    let mut target_id_set = BTreeSet::new();
    let mut target_exact_index: BTreeMap<String, Vec<(String, Pos)>> = BTreeMap::new();
    for (id, idx) in id_entries {
        target_id_set.insert(id.clone());
        if let Some(view) = target_pack.entry_by_index(idx) {
            target_exact_index
                .entry(normalize_exact_lemma(view.lemma()))
                .or_default()
                .push((id, view.record().pos));
        }
    }

    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by(|&a, &b| entries[a].id.cmp(&entries[b].id));
    let mut reverse_links: BTreeMap<String, BTreeSet<u32>> = BTreeMap::new();

    for (sorted_idx, &orig_idx) in order.iter().enumerate() {
        let entry = &mut entries[orig_idx];
        let self_id = entry.id.clone();
        let entry_pos = entry.pos;
        let entry_lang = entry.lang.clone();
        let page = entry.sources.iter().find_map(|source| match source {
            SourceInput::Wiktionary { page, .. } => Some(normalize_exact_lemma(page)),
            _ => None,
        });
        for link in &mut entry.etymology.links {
            if let Some(explicit_id) = link.target_id.clone() {
                let targets_pack = target_langs.contains(&link.lang)
                    || explicit_id
                        .split_once('/')
                        .is_some_and(|(lang_prefix, _)| target_langs.contains(lang_prefix));
                if targets_pack && !target_id_set.contains(&explicit_id) {
                    if let Some(view) = target_pack.entry(&explicit_id) {
                        link.target_id = Some(view.id().to_owned());
                    } else {
                        return Err(BuildError::InvalidRequest(format!(
                            "dangling cross-pack link in '{self_id}': target '{explicit_id}' does not exist"
                        )));
                    }
                }
            } else if target_langs.contains(&link.lang)
                && let Some(term) = &link.term
            {
                let key = normalize_exact_lemma(term);
                if let Some(matches) = target_exact_index.get(&key) {
                    if matches.len() == 1 {
                        link.target_id = Some(matches[0].0.clone());
                    } else if matches.len() > 1 && link.relation == EtymologyRelation::Inherited {
                        let pos_matches: Vec<&str> = matches
                            .iter()
                            .filter(|(_, pos)| *pos == entry_pos)
                            .map(|(id, _)| id.as_str())
                            .collect();
                        if pos_matches.len() == 1 {
                            link.target_id = Some(pos_matches[0].to_owned());
                        }
                    }
                    if link_homographs && link.target_id.is_none() {
                        let ids: Vec<&str> = matches.iter().map(|(id, _)| id.as_str()).collect();
                        link.target_id = choose_homograph(
                            target_pack,
                            &ids,
                            &entry_lang,
                            page.as_deref(),
                            link.gloss.as_deref(),
                        )?;
                    }
                }
            }
            if let Some(target_id) = &link.target_id
                && target_id_set.contains(target_id)
            {
                reverse_links
                    .entry(target_id.clone())
                    .or_default()
                    .insert(sorted_idx as u32);
            }
        }
    }

    let buckets = reverse_links
        .into_iter()
        .map(|(target_id, idxs)| CrossLinkBucket {
            target_id,
            entry_indices: idxs.into_iter().collect(),
        })
        .collect();
    Ok(CrossLinksSection { buckets })
}

/// Picks the homograph a link means, or none when the pack does not tell.
fn choose_homograph(
    pack: &Pack,
    ids: &[&str],
    lang: &str,
    page: Option<&str>,
    gloss: Option<&str>,
) -> Result<Option<String>, BuildError> {
    let mut listing: Vec<&str> = Vec::new();
    for id in ids {
        if let (Some(page), Some(etymology)) = (page, pack.etymology(id))
            && lists_descendant(&etymology.descendants_tree()?, lang, page)
        {
            listing.push(id);
        }
    }
    if let [only] = listing[..] {
        return Ok(Some(only.to_owned()));
    }
    let candidates = if listing.is_empty() { ids } else { &listing };
    let Some(wanted) = gloss.map(gloss_parts).filter(|parts| !parts.is_empty()) else {
        return Ok(None);
    };
    let mut same_meaning = candidates.iter().filter(|id| {
        let Some(entry) = pack.entry(id) else {
            return false;
        };
        let meanings: BTreeSet<String> = entry
            .record()
            .senses
            .iter()
            .flat_map(|sense| &sense.glosses)
            .filter_map(|g| pack.string(g.text))
            .flat_map(|text| gloss_parts(&text))
            .collect();
        wanted.is_subset(&meanings)
    });
    Ok(match (same_meaning.next(), same_meaning.next()) {
        (Some(only), None) => Some((*only).to_owned()),
        _ => None,
    })
}

fn lists_descendant(nodes: &[ResolvedDescendant], lang: &str, page: &str) -> bool {
    nodes.iter().any(|node| {
        (node.lang == lang && normalize_exact_lemma(&node.term) == page)
            || lists_descendant(&node.children, lang, page)
    })
}

/// The single meanings in a gloss: "to be, remain" gives "be" and "remain".
fn gloss_parts(gloss: &str) -> BTreeSet<String> {
    gloss
        .split([',', ';'])
        .map(|part| part.trim().to_lowercase())
        .map(|part| part.strip_prefix("to ").unwrap_or(&part).to_owned())
        .filter(|part| !part.is_empty())
        .collect()
}

fn resolve_and_validate_targets(
    entries: &mut [EntryInput],
    active_ids: &BTreeSet<String>,
    cross_target_ids: &BTreeSet<String>,
    redirect_map: &BTreeMap<String, RedirectTarget>,
    report: &mut BuildReport,
) {
    let mut exact_index: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for e in entries.iter() {
        exact_index
            .entry(normalize_exact_lemma(&e.lemma))
            .or_default()
            .push(e.id.clone());
    }

    for entry in entries.iter_mut() {
        let self_id = entry.id.clone();
        let entry_lang = entry.lang.clone();

        for link in &mut entry.etymology.links {
            if link.target_id.is_none()
                && link.lang == entry_lang
                && let Some(term) = &link.term
            {
                let key = normalize_exact_lemma(term);
                if let Some(matches) = exact_index.get(&key) {
                    let candidates: Vec<&str> = matches
                        .iter()
                        .map(String::as_str)
                        .filter(|id| *id != self_id)
                        .collect();
                    if candidates.len() == 1 {
                        link.target_id = Some(candidates[0].to_owned());
                    } else if candidates.len() > 1 {
                        report.errors.push(DiagnosticItem {
                            code: "dangling_target".to_owned(),
                            entry_id: self_id.clone(),
                            detail: format!(
                                "ambiguous etymology link term '{term}' matches multiple entries: {candidates:?}"
                            ),
                        });
                    }
                }
            }
            if let Some(target_id) = &mut link.target_id
                && !cross_target_ids.contains(target_id.as_str())
                && !resolve_target_id(target_id, active_ids, redirect_map)
            {
                report.errors.push(DiagnosticItem {
                    code: "dangling_target".to_owned(),
                    entry_id: self_id.clone(),
                    detail: format!("etymology link target_id '{target_id}' does not exist"),
                });
            }
        }

        resolve_descendant_targets(
            &mut entry.etymology.descendants,
            &self_id,
            &entry_lang,
            &exact_index,
            active_ids,
            redirect_map,
            report,
        );
    }
}

fn resolve_descendant_targets(
    nodes: &mut [DescendantInput],
    self_id: &str,
    entry_lang: &str,
    exact_index: &BTreeMap<String, Vec<String>>,
    active_ids: &BTreeSet<String>,
    redirect_map: &BTreeMap<String, RedirectTarget>,
    report: &mut BuildReport,
) {
    for node in nodes {
        if node.target_id.is_none() && node.lang == entry_lang {
            let key = normalize_exact_lemma(&node.term);
            if let Some(matches) = exact_index.get(&key) {
                let candidates: Vec<&str> = matches
                    .iter()
                    .map(String::as_str)
                    .filter(|id| *id != self_id)
                    .collect();
                if candidates.len() == 1 {
                    node.target_id = Some(candidates[0].to_owned());
                } else if candidates.len() > 1 {
                    report.errors.push(DiagnosticItem {
                        code: "dangling_target".to_owned(),
                        entry_id: self_id.to_owned(),
                        detail: format!(
                            "ambiguous descendant term '{}' matches multiple entries: {candidates:?}",
                            node.term
                        ),
                    });
                }
            }
        }
        if let Some(target_id) = &mut node.target_id
            && !resolve_target_id(target_id, active_ids, redirect_map)
        {
            report.errors.push(DiagnosticItem {
                code: "dangling_target".to_owned(),
                entry_id: self_id.to_owned(),
                detail: format!("descendant target_id '{target_id}' does not exist"),
            });
        }
        resolve_descendant_targets(
            &mut node.children,
            self_id,
            entry_lang,
            exact_index,
            active_ids,
            redirect_map,
            report,
        );
    }
}

fn resolve_target_id(
    target_id: &mut String,
    active_ids: &BTreeSet<String>,
    redirect_map: &BTreeMap<String, RedirectTarget>,
) -> bool {
    let mut current = target_id.clone();
    let mut visited = BTreeSet::new();
    for _ in 0..8 {
        if active_ids.contains(&current) {
            *target_id = current;
            return true;
        }
        if !visited.insert(current.clone()) {
            return false;
        }
        match redirect_map.get(&current) {
            Some(RedirectTarget::Redirect(next)) => current = next.clone(),
            Some(RedirectTarget::Retired) | None => return false,
        }
    }
    false
}

const fn to_morph_gender(gender: Gender) -> MorphGender {
    match gender {
        Gender::Masc => MorphGender::Masc,
        Gender::Fem => MorphGender::Fem,
        Gender::Neut => MorphGender::Neut,
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), io::Error> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("artifact");
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let write_res = fs::write(&tmp, bytes);
    match write_res {
        Ok(()) => fs::rename(&tmp, path),
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            Err(err)
        }
    }
}

#[cfg(test)]
mod part_a_tests {
    use super::*;
    use crate::pack_writer::{EtymologyInput, FactInput};
    use wurda_lexicon::ReviewStatus;

    fn minimal_entry(id: &str, lemma: &str, forms: Vec<FormInput>) -> EntryInput {
        let src = SourceInput::Wiktionary {
            page: lemma.to_owned(),
            url: format!("https://en.wiktionary.org/wiki/{lemma}"),
            dump_date: "2026-10-01".to_owned(),
        };
        let rev = ReviewInput {
            status: ReviewStatus::Imported,
            by: None,
            date: None,
        };
        EntryInput {
            id: id.to_owned(),
            lang: "non".to_owned(),
            lemma: lemma.to_owned(),
            pos: Pos::Noun,
            affix: None,
            gender: Some(FactInput {
                value: Gender::Masc,
                source: src.clone(),
                review: rev.clone(),
            }),
            class: None,
            stems: None,
            overrides: Vec::new(),
            senses: Vec::new(),
            name: None,
            wiktionary_forms: Vec::new(),
            rune_keys: Vec::new(),
            sources: vec![src],
            review: rev,
            forms,
            etymology: EtymologyInput::default(),
        }
    }

    #[test]
    fn verify_no_wiktionary_contradictions_rejects_mismatch_and_order_swap() {
        let slot = "Case=Dat|Definite=Ind|Number=Sing".to_owned();
        let mut expected = BTreeMap::new();
        let mut tbl = BTreeMap::new();
        tbl.insert(slot.clone(), vec!["degi".to_owned()]);
        expected.insert("non/dagr-1".to_owned(), tbl);

        let wrong = vec![minimal_entry(
            "non/dagr-1",
            "dagr",
            vec![FormInput {
                slot: slot.clone(),
                form: "dagi".to_owned(),
                origin: FormOrigin::Generated,
                rune_keys: Vec::new(),
            }],
        )];
        let err = verify_no_wiktionary_contradictions(&wrong, &expected)
            .expect_err("must reject contradiction");
        assert!(matches!(
            err,
            BuildError::WiktionaryContradiction { count: 1, .. }
        ));

        let ok = vec![minimal_entry(
            "non/dagr-1",
            "dagr",
            vec![FormInput {
                slot: slot.clone(),
                form: "degi".to_owned(),
                origin: FormOrigin::Wiktionary,
                rune_keys: Vec::new(),
            }],
        )];
        verify_no_wiktionary_contradictions(&ok, &expected).expect("exact match passes");

        // Form order must also match Wiktionary's order (`gott`, `gótt`).
        let mut order_expected = BTreeMap::new();
        let mut order_tbl = BTreeMap::new();
        order_tbl.insert(
            "Case=Nom|Gender=Neut|Number=Sing|Strength=Strong".to_owned(),
            vec!["gott".to_owned(), "gótt".to_owned()],
        );
        order_expected.insert("non/godr-1".to_owned(), order_tbl);
        let swapped = vec![minimal_entry(
            "non/godr-1",
            "góðr",
            vec![
                FormInput {
                    slot: "Case=Nom|Gender=Neut|Number=Sing|Strength=Strong".to_owned(),
                    form: "gótt".to_owned(),
                    origin: FormOrigin::Wiktionary,
                    rune_keys: Vec::new(),
                },
                FormInput {
                    slot: "Case=Nom|Gender=Neut|Number=Sing|Strength=Strong".to_owned(),
                    form: "gott".to_owned(),
                    origin: FormOrigin::Wiktionary,
                    rune_keys: Vec::new(),
                },
            ],
        )];
        assert!(matches!(
            verify_no_wiktionary_contradictions(&swapped, &order_expected),
            Err(BuildError::WiktionaryContradiction { count: 1, .. })
        ));
    }

    #[test]
    fn map_wiktextract_slot_to_ud_maps_indefinite_and_definite() {
        let mut unmapped = BTreeMap::new();
        assert_eq!(
            map_wiktextract_slot_to_ud("dative.indefinite.singular", &mut unmapped),
            MappedSlot::Slot("Case=Dat|Definite=Ind|Number=Sing".to_owned())
        );
        assert_eq!(
            map_wiktextract_slot_to_ud("dative.definite.singular", &mut unmapped),
            MappedSlot::Slot("Case=Dat|Definite=Def|Number=Sing".to_owned())
        );
        assert!(unmapped.is_empty(), "unexpected unmapped: {unmapped:?}");
    }

    #[test]
    fn spelling_replacements_change_only_listed_characters() {
        let repls: BTreeMap<char, String> = [('ā', "á"), ('ō', "ó"), ('ǣ', "æ"), ('ę', "e")]
            .map(|(from, to)| (from, to.to_owned()))
            .into();
        assert_eq!(apply_spelling_replacements("brō", &repls), "bró");
        assert_eq!(apply_spelling_replacements("ávęxti", &repls), "ávexti");
        assert_eq!(apply_spelling_replacements("ǣr", &repls), "ær");
        assert!(matches!(
            apply_spelling_replacements("konungr", &repls),
            std::borrow::Cow::Borrowed("konungr")
        ));
        assert_eq!(apply_spelling_replacements("brō", &BTreeMap::new()), "brō");
    }

    #[test]
    fn wiktionary_lead_falls_back_without_blocking_morphology_error() {
        use crate::pack_writer::WiktionaryFormInput;

        let slot = "nominative.indefinite.singular".to_owned();
        let mut entry = minimal_entry("non/afl-1", "afl", Vec::new());
        entry.class = Some(FactInput {
            value: "noun.a.m".to_owned(),
            source: entry.sources[0].clone(),
            review: entry.review.clone(),
        });
        entry.wiktionary_forms = vec![WiktionaryFormInput {
            slot: slot.clone(),
            form: "afl".to_owned(),
        }];
        let morph = Morphology::builtin();
        let classes: BTreeMap<String, &ClassInfo> = morph
            .classes("non")
            .expect("non classes")
            .iter()
            .map(|c| (c.id.clone(), c))
            .collect();
        let suffix_rules = SuffixExpansionRules {
            pairs: Vec::new(),
            endings: Vec::new(),
        };
        let mut report = BuildReport::default();
        let mut entries_lead = vec![entry.clone()];
        let lead_ctx = WiktionaryLeadContext {
            enabled: true,
            extra_by_id: &BTreeMap::new(),
            defective_slots_by_id: &BTreeMap::new(),
            defective_table_ids: &BTreeSet::new(),
        };
        generate_and_compare_forms(
            &mut entries_lead,
            morph,
            &classes,
            &[],
            &suffix_rules,
            false,
            BuildMode::Preview,
            &lead_ctx,
            &mut report,
        );
        assert!(
            report.errors.is_empty(),
            "expected no blocking morphology_error for lemma_class_mismatch when Wiktionary supplies table: {:?}",
            report.errors
        );
        assert_eq!(report.wiktionary_morphology_notes.len(), 1);
        assert_eq!(
            report.wiktionary_morphology_notes[0].code,
            "morphology_error_wiktionary_table"
        );
        report.finalize_diagnostics();
        assert_eq!(
            report
                .diagnostic_counts
                .get("morphology_error_wiktionary_table"),
            Some(&1)
        );
        assert_eq!(entries_lead[0].forms.len(), 1);
        assert_eq!(entries_lead[0].forms[0].form, "afl");
        assert_eq!(entries_lead[0].forms[0].origin, FormOrigin::Wiktionary);

        // Gender conflicts remain blocking even when Wiktionary supplies a table.
        let mut gender_entry = minimal_entry("non/gratr-1", "grátr", Vec::new());
        gender_entry.gender = Some(FactInput {
            value: Gender::Neut,
            source: gender_entry.sources[0].clone(),
            review: gender_entry.review.clone(),
        });
        gender_entry.class = Some(FactInput {
            value: "noun.a.m".to_owned(),
            source: gender_entry.sources[0].clone(),
            review: gender_entry.review.clone(),
        });
        gender_entry.wiktionary_forms = vec![WiktionaryFormInput {
            slot: slot.clone(),
            form: "grátr".to_owned(),
        }];
        let mut report_gender = BuildReport::default();
        let mut entries_gender = vec![gender_entry];
        generate_and_compare_forms(
            &mut entries_gender,
            morph,
            &classes,
            &[],
            &suffix_rules,
            false,
            BuildMode::Preview,
            &lead_ctx,
            &mut report_gender,
        );
        assert!(
            report_gender
                .errors
                .iter()
                .any(|e| e.code == "morphology_error" && e.detail.starts_with("gender_mismatch")),
            "expected gender_mismatch to stay blocking: {:?}",
            report_gender.errors
        );
        assert_eq!(entries_gender[0].forms.len(), 1);

        // Non-Wiktionary-lead mode (e.g. gem-pro) keeps morphology_error blocking.
        let mut report_strict = BuildReport::default();
        let mut entries_strict = vec![entry];
        let strict_ctx = WiktionaryLeadContext {
            enabled: false,
            extra_by_id: &BTreeMap::new(),
            defective_slots_by_id: &BTreeMap::new(),
            defective_table_ids: &BTreeSet::new(),
        };
        generate_and_compare_forms(
            &mut entries_strict,
            morph,
            &classes,
            &[],
            &suffix_rules,
            false,
            BuildMode::Preview,
            &strict_ctx,
            &mut report_strict,
        );
        assert!(
            report_strict
                .errors
                .iter()
                .any(|e| e.code == "morphology_error")
        );
    }

    #[test]
    fn disambiguate_duplicate_import_keys_handles_non_empty_etym_numbers() {
        let make = |page: &str, pos: &str, etym: &str| ImportedEntry {
            key: crate::import::ImportKey {
                page: page.to_owned(),
                pos: pos.to_owned(),
                etymology_number: etym.to_owned(),
            },
            attribution_id: format!("{page}:{pos}:{etym}"),
            entry: EntryInput {
                id: String::new(),
                lang: "non".to_owned(),
                lemma: page.to_owned(),
                pos: wurda_lexicon::Pos::Noun,
                affix: None,
                gender: None,
                class: None,
                stems: None,
                overrides: Vec::new(),
                senses: Vec::new(),
                name: None,
                wiktionary_forms: Vec::new(),
                rune_keys: Vec::new(),
                sources: Vec::new(),
                review: ReviewInput {
                    status: ReviewStatus::Imported,
                    by: None,
                    date: None,
                },
                forms: Vec::new(),
                etymology: crate::pack_writer::EtymologyInput::default(),
            },
        };
        let mut items = vec![
            make("seiðr", "noun", "1"),
            make("seiðr", "noun", "1"),
            make("seiðr", "noun", "2"),
        ];
        disambiguate_duplicate_import_keys(&mut items);
        assert_eq!(items[0].key.etymology_number, "1");
        assert_eq!(items[1].key.etymology_number, "3");
        assert_eq!(items[2].key.etymology_number, "2");
    }
}
