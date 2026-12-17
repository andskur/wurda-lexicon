//! End-to-end release and preview builder pipeline combining import, IDs, curated layer,
//! Morphology inflection generation, Alphabet runic spelling, exports, and diff reports.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use thiserror::Error;
use unicode_normalization::UnicodeNormalization;
use wurda_alphabet::{Alphabet, AlphabetError, WriteRequest};
use wurda_lexicon::{
    DataVersion, FormOrigin, Gender, ManifestError, OverrideKind, Pack, PackError, PackSource,
    RedirectRecord, RedirectTarget, ReleaseManifest, fold_term, sha256_hex,
};
use wurda_morphology::tags::{Feature, Gender as MorphGender, Slot, Value};
use wurda_morphology::{
    AcceptedDifference, ClassInfo, GenerateRequest, Morphology, Origin as MorphOrigin, Override,
    PrincipalParts, Row as MorphRow, StemRule,
};

use crate::build_manifest_pack;
use crate::curated::{
    BuildMode, CuratedError, CuratedFile, ReviewersFile, WorksFile, apply_curated_on_import,
    load_curated_dir,
};
use crate::export::{
    ExportError, compress_asset_zst, write_jsonl_export_file, write_sqlite_export_file,
};
use crate::extract::{
    BuildConfig, ExtractError, open_extract_reader, sha256_reader, verify_file_sha256,
};
use crate::ids::{IdError, IdMap, IdState};
use crate::import::{ImportConfig, ImportError, import_jsonl};
use crate::pack_writer::{
    DescendantInput, EntryInput, FormInput, FormOverrideInput, PackInput, PackMetaInput,
    PackWriter, SourceInput, WriterError,
};
use crate::report::{BuildReport, CuratedDiffRecord, DiagnosticItem, FormDiffItem};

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

    /// Build configuration or dependency engine validation error.
    #[error("invalid build request: {0}")]
    InvalidRequest(String),

    /// Release build stopped due to validation, form difference, or spelling diagnostics.
    #[error("release build blocked with {} diagnostic error(s)", .0.errors.len())]
    ReleaseBlocked(Box<BuildReport>),
}

impl BuildError {
    /// Returns a specification builder error code when applicable.
    pub fn code(&self) -> &str {
        match self {
            Self::Extract(ExtractError::HashMismatch { .. }) => "extract_hash",
            Self::Curated(err) => err.code(),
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
    pub fn from_root(root: &Path, lang: &str) -> Self {
        Self {
            config_path: root.join("config").join("build.toml"),
            id_map_path: root.join("ids").join(format!("{lang}.tsv")),
            curated_dir: root.join("curated").join(lang),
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
    /// Path to the pinned `.jsonl.zst` or `.jsonl` extract file.
    pub extract_path: &'a Path,
    /// Directory where release assets (`*.wpk`, `*.sqlite.zst`, `*.jsonl.zst`, `manifest.json`, `report.*`) are written.
    pub output_dir: &'a Path,
    /// Optional previous release `.wpk` bytes for computing [`BuildReport`] diffs.
    pub previous_pack_bytes: Option<&'a [u8]>,
    /// Optional release download URL prefix (defaults to `https://github.com/andskur/wurda-lexicon-data/releases/download/<data_version>`).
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

/// Executes all nine steps of the Wurda Lexicon builder pipeline.
pub fn run_build(req: &BuildRequest<'_>) -> Result<BuildOutput, BuildError> {
    DataVersion::parse(req.data_version).map_err(|reason| {
        BuildError::InvalidRequest(format!(
            "invalid data_version '{}': {reason}",
            req.data_version
        ))
    })?;
    let config = BuildConfig::from_path(&req.repo.config_path)?;
    let lang_cfg = config.language.get(req.language).ok_or_else(|| {
        BuildError::InvalidRequest(format!(
            "config/build.toml missing [language.{}] section",
            req.language
        ))
    })?;

    // Step 1: Verify pinned extract SHA-256.
    verify_extract_for_build(&config, req.extract_path)?;

    let alphabet = req.alphabet.unwrap_or_else(|| Alphabet::builtin());
    let morphology = req.morphology.unwrap_or_else(|| Morphology::builtin());

    // Step 2: Import Wiktextract JSONL records.
    let reader = open_extract_reader(req.extract_path)?;
    let import_report = import_jsonl(
        reader,
        &ImportConfig {
            dump_date: config.source.dump_date.clone(),
            lang_code: req.language.to_owned(),
        },
    )?;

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
    let curated_files: Vec<CuratedFile> = load_curated_dir(&req.repo.curated_dir, req.language)?;

    let mut imported_work = import_report.imported;
    let mut working_id_map = id_map.clone();
    let (mut entries, apply_report) = apply_curated_on_import(
        &curated_files,
        &mut imported_work,
        &mut working_id_map,
        &works,
        &reviewers,
        req.build_date,
        req.mode,
    )?;
    if req.mode == BuildMode::Release {
        id_map = working_id_map.clone();
    }

    let mut report = BuildReport {
        data_version: req.data_version.to_owned(),
        new_ids: apply_report.newly_assigned_ids.clone(),
        unmatched_ids: apply_report
            .unmatched
            .iter()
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
            .map(|r| format!("{} ({})", r.key.page, r.reason))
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

    for item in &report.unsourced_changes {
        report.errors.push(DiagnosticItem {
            code: "unsourced_fact".to_owned(),
            entry_id: item.id.clone(),
            detail: item.detail.clone(),
        });
    }

    let redirects = collect_redirects(&working_id_map);
    let active_ids: BTreeSet<String> = working_id_map
        .entries()
        .values()
        .filter(|e| e.state == IdState::Active)
        .map(|e| e.id.clone())
        .chain(entries.iter().map(|e| e.id.clone()))
        .collect();
    let redirect_map: BTreeMap<String, RedirectTarget> = redirects
        .iter()
        .map(|r| (r.old_id.clone(), r.target.clone()))
        .collect();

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
    generate_and_compare_forms(
        &mut entries,
        morphology,
        &classes_by_id,
        accepted_diffs,
        config.release.fail_on_unexplained_form_differences,
        req.mode,
        &mut report,
    );

    // Step 7: Spell every lemma and form with Alphabet and build rune keys.
    let orthography_majors =
        spell_entries_and_forms(&mut entries, alphabet, &lang_cfg.pairings, &mut report)?;

    // Step 8: Resolve etymology and descendant targets and check dangling explicit IDs.
    resolve_and_validate_targets(&mut entries, &active_ids, &redirect_map, &mut report);

    // Compute diff against previous pack if provided.
    let prev_pack = req
        .previous_pack_bytes
        .map(|bytes| Pack::open(Arc::from(bytes)))
        .transpose()?;
    report.compute_diff(&entries, &redirects, prev_pack.as_ref());

    if req.mode == BuildMode::Release && !report.errors.is_empty() {
        return Err(BuildError::ReleaseBlocked(Box::new(report)));
    }

    // Step 9: Assemble PackInput, write `.wpk`, SQLite, JSONL, diff report, and manifest draft.
    let pack_input = PackInput {
        meta: PackMetaInput {
            data_version: req.data_version.to_owned(),
            languages: vec![req.language.to_owned()],
            sources: vec![PackSource {
                id: format!("enwiktionary-{}", config.source.dump_date),
                name: config.source.name.clone(),
                licence: "CC BY-SA 4.0".to_owned(),
                url: "https://kaikki.org/dictionary/raw-wiktextract-data.jsonl.gz".to_owned(),
                attribution: "English Wiktionary contributors via kaikki.org (wiktextract), CC BY-SA 4.0".to_owned(),
            }],
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: "English Wiktionary contributors via kaikki.org (wiktextract) and Wurda contributors, CC BY-SA 4.0".to_owned(),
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
    let pack_bytes = PackWriter::write(&pack_input)?;
    let opened = Pack::open(Arc::from(pack_bytes.clone()))?;
    opened.verify()?;
    write_atomic(&pack_path, &pack_bytes)?;
    let pack_sha256 = sha256_hex(&pack_bytes);

    let sqlite_path = req.output_dir.join(format!("{stem}.sqlite"));
    let sqlite_zst_path = req.output_dir.join(format!("{stem}.sqlite.zst"));
    write_sqlite_export_file(&sqlite_path, &pack_input)?;
    compress_asset_zst(&sqlite_path, &sqlite_zst_path)?;

    let jsonl_path = req.output_dir.join(format!("{stem}.jsonl"));
    let jsonl_zst_path = req.output_dir.join(format!("{stem}.jsonl.zst"));
    write_jsonl_export_file(&jsonl_path, &pack_input)?;
    compress_asset_zst(&jsonl_path, &jsonl_zst_path)?;

    let report_json_path = req.output_dir.join("report.json");
    let report_md_path = req.output_dir.join("report.md");
    write_atomic(
        &report_json_path,
        &report
            .to_json_vec()
            .map_err(|e| BuildError::InvalidRequest(e.to_string()))?,
    )?;
    write_atomic(&report_md_path, report.to_markdown().as_bytes())?;

    let base_url = req.download_base_url.map(str::to_owned).unwrap_or_else(|| {
        format!(
            "https://github.com/andskur/wurda-lexicon-data/releases/download/{}",
            req.data_version
        )
    });
    let pack_url = format!("{}/{}", base_url.trim_end_matches('/'), pack_filename);
    let manifest = ReleaseManifest::new(
        req.data_version,
        &config.release.min_sdk,
        vec![build_manifest_pack(
            format!("lexicon-{}", req.language),
            req.language,
            pack_url,
            &pack_bytes,
            format!("{pack_filename}.minisig"),
        )],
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

fn verify_extract_for_build(config: &BuildConfig, extract_path: &Path) -> Result<(), ExtractError> {
    let is_zst = extract_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("zst"));
    if is_zst {
        verify_file_sha256(extract_path, &config.source.extract_sha256)?;
    }
    let mut reader = open_extract_reader(extract_path)?;
    let content_sha = sha256_reader(&mut reader)?;
    if content_sha != config.source.extract_content_sha256 {
        return Err(ExtractError::HashMismatch {
            expected: config.source.extract_content_sha256.clone(),
            actual: content_sha,
        });
    }
    Ok(())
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

fn generate_and_compare_forms(
    entries: &mut [EntryInput],
    morphology: &Morphology,
    classes_by_id: &BTreeMap<String, &ClassInfo>,
    accepted: &[AcceptedDifference],
    fail_on_diff: bool,
    mode: BuildMode,
    report: &mut BuildReport,
) {
    for entry in entries {
        let Some(class_fact) = &entry.class else {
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

        let morph_gender = entry.gender.as_ref().map(|g| to_morph_gender(g.value));
        let morph_stems = match build_principal_parts(class_info, entry) {
            Ok(stems) => stems,
            Err(detail) => {
                report.errors.push(DiagnosticItem {
                    code: "form_difference".to_owned(),
                    entry_id: entry.id.clone(),
                    detail,
                });
                continue;
            }
        };
        let morph_overrides = match convert_overrides(&entry.overrides) {
            Ok(ovs) => ovs,
            Err(detail) => {
                report.errors.push(DiagnosticItem {
                    code: "form_difference".to_owned(),
                    entry_id: entry.id.clone(),
                    detail,
                });
                continue;
            }
        };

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
                let mut form_rows = Vec::new();
                for row in &paradigm.rows {
                    let slot = row.slot.to_string();
                    for form in &row.forms {
                        let origin = match form.origin {
                            MorphOrigin::Generated => FormOrigin::Generated,
                            MorphOrigin::Override => FormOrigin::Overridden,
                        };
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
                    class_id,
                    &paradigm.rows,
                    accepted,
                    fail_on_diff,
                    mode,
                    report,
                );
            }
            Err(err) => {
                report.errors.push(DiagnosticItem {
                    code: "form_difference".to_owned(),
                    entry_id: entry.id.clone(),
                    detail: err.to_string(),
                });
            }
        }
    }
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
                out.push(Override::Forms {
                    slot,
                    forms: vec![text],
                });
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
                        origin: MorphOrigin::Override,
                        rules: Vec::new(),
                    });
            }
        }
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

fn compare_with_wiktionary(
    entry: &EntryInput,
    class_id: &str,
    generated_rows: &[MorphRow],
    accepted: &[AcceptedDifference],
    fail_on_diff: bool,
    mode: BuildMode,
    report: &mut BuildReport,
) {
    if entry.wiktionary_forms.is_empty() {
        return;
    }

    let mut wik_by_slot: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for wf in &entry.wiktionary_forms {
        let Some(ud_slot) = map_wiktextract_slot_to_ud(&wf.slot) else {
            continue;
        };
        let norm = wf
            .form
            .trim()
            .trim_start_matches('*')
            .nfc()
            .collect::<String>();
        if !norm.is_empty() {
            wik_by_slot.entry(ud_slot).or_default().insert(norm);
        }
    }

    for row in generated_rows {
        let slot_str = row.slot.to_string();
        let Some(wik_set) = wik_by_slot.get(&slot_str) else {
            continue;
        };
        let wurda_set: BTreeSet<String> = row
            .forms
            .iter()
            .map(|f| f.text.trim().trim_start_matches('*').nfc().collect())
            .collect();
        if wurda_set == *wik_set {
            continue;
        }

        let wurda_vec: Vec<String> = wurda_set.iter().cloned().collect();
        let wik_vec: Vec<String> = wik_set.iter().cloned().collect();
        let is_accepted = accepted.iter().any(|acc| {
            if acc.entry_id != entry.id || acc.slot != row.slot {
                return false;
            }
            let acc_wurda: BTreeSet<&str> = acc.wurda_forms.iter().map(String::as_str).collect();
            let acc_wik: BTreeSet<&str> = acc.wiktionary_forms.iter().map(String::as_str).collect();
            let cur_wurda: BTreeSet<&str> = wurda_set.iter().map(String::as_str).collect();
            let cur_wik: BTreeSet<&str> = wik_set.iter().map(String::as_str).collect();
            acc_wurda == cur_wurda && acc_wik == cur_wik
        });
        if is_accepted {
            report.accepted_form_differences += 1;
            continue;
        }

        report.form_differences.push(FormDiffItem {
            entry_id: entry.id.clone(),
            class: class_id.to_owned(),
            slot: slot_str.clone(),
            wurda_forms: wurda_vec,
            wiktionary_forms: wik_vec,
        });
        if fail_on_diff && mode == BuildMode::Release {
            report.errors.push(DiagnosticItem {
                code: "form_difference".to_owned(),
                entry_id: entry.id.clone(),
                detail: format!("unexplained form difference for {class_id} at {slot_str}"),
            });
        }
    }
}

fn map_wiktextract_slot_to_ud(raw_slot: &str) -> Option<String> {
    if raw_slot == "untagged" {
        return None;
    }
    let mut features = Vec::new();
    let mut has_person = false;
    let mut has_mood = false;
    let mut has_verb_form = false;

    for tag in raw_slot.split('.') {
        match tag {
            "nominative" => features.push((Feature::Case, Value::Nom)),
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
                has_mood = true;
                features.push((Feature::Mood, Value::Sub));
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
            "present" => features.push((Feature::Tense, Value::Pres)),
            "past" => features.push((Feature::Tense, Value::Past)),
            "infinitive" => {
                has_verb_form = true;
                features.push((Feature::VerbForm, Value::Inf));
            }
            "participle" => {
                has_verb_form = true;
                features.push((Feature::VerbForm, Value::Part));
            }
            "active" => features.push((Feature::Voice, Value::Act)),
            "passive" => features.push((Feature::Voice, Value::Pass)),
            _ => return None,
        }
    }

    if (has_person || has_mood) && !has_verb_form {
        features.push((Feature::VerbForm, Value::Fin));
    }
    Slot::new(features).ok().map(|s| s.to_string())
}

fn spell_entries_and_forms(
    entries: &mut [EntryInput],
    alphabet: &Alphabet,
    pairings: &[String],
    report: &mut BuildReport,
) -> Result<BTreeMap<String, u16>, BuildError> {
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

    let mut cache: BTreeMap<(String, String), Result<Vec<String>, String>> = BTreeMap::new();
    let mut cached_keys = |text: &str, pairing_id: &str| -> Result<Vec<String>, String> {
        let key = (text.to_owned(), pairing_id.to_owned());
        if let Some(res) = cache.get(&key) {
            return res.clone();
        }
        let computed = compute_rune_keys(alphabet, text, pairing_id).map_err(|e| e.to_string());
        cache.insert(key, computed.clone());
        computed
    };

    for entry in entries {
        let mut entry_keys = BTreeSet::new();
        for pairing_id in pairings {
            match cached_keys(&entry.lemma, pairing_id) {
                Ok(keys) => entry_keys.extend(keys),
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

        for form in &mut entry.forms {
            let mut form_keys = BTreeSet::new();
            for pairing_id in pairings {
                match cached_keys(&form.form, pairing_id) {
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

    Ok(orthography_majors)
}

fn compute_rune_keys(
    alphabet: &Alphabet,
    text: &str,
    pairing_id: &str,
) -> Result<Vec<String>, AlphabetError> {
    let rendering = alphabet.write(&WriteRequest::new(text, pairing_id))?;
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
    Ok(keys)
}

fn strip_separators(translit: &str) -> String {
    translit
        .chars()
        .filter(|c| !matches!(c, ' ' | ':' | '·' | '᛫' | '᛬' | '᛭'))
        .collect()
}

fn resolve_and_validate_targets(
    entries: &mut [EntryInput],
    active_ids: &BTreeSet<String>,
    redirect_map: &BTreeMap<String, RedirectTarget>,
    report: &mut BuildReport,
) {
    let mut folded_index: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for e in entries.iter() {
        folded_index
            .entry(fold_term(&e.lemma))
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
                let folded = fold_term(term);
                if let Some(matches) = folded_index.get(&folded) {
                    let candidates: Vec<&str> = matches
                        .iter()
                        .map(String::as_str)
                        .filter(|id| *id != self_id)
                        .collect();
                    if candidates.len() == 1 {
                        link.target_id = Some(candidates[0].to_owned());
                    }
                }
            }
            if let Some(target_id) = &mut link.target_id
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
            &folded_index,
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
    folded_index: &BTreeMap<String, Vec<String>>,
    active_ids: &BTreeSet<String>,
    redirect_map: &BTreeMap<String, RedirectTarget>,
    report: &mut BuildReport,
) {
    for node in nodes {
        if node.target_id.is_none() && node.lang == entry_lang {
            let folded = fold_term(&node.term);
            if let Some(matches) = folded_index.get(&folded) {
                let candidates: Vec<&str> = matches
                    .iter()
                    .map(String::as_str)
                    .filter(|id| *id != self_id)
                    .collect();
                if candidates.len() == 1 {
                    node.target_id = Some(candidates[0].to_owned());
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
            folded_index,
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

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), std::io::Error> {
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
