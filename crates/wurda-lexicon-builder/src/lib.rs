#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! Wurda Lexicon builder, importer, validator, and pack writer crate.

pub mod block_writer;
pub mod build;
pub mod clark_hall;
pub mod curated;
pub mod export;
pub mod extra_words;
pub mod extract;
mod gothic;
pub mod ids;
pub mod import;
pub mod name_elements;
mod old_english;
mod old_frisian;
pub mod pack_writer;
pub mod report;
pub mod resolutions;
pub mod runic_spellings;
#[cfg(feature = "test-signing")]
pub mod signing;
pub mod text_source;
pub mod word_list;
pub mod zoega;

pub use build::{
    BuildError, BuildExtraOptions, BuildOutput, BuildRequest, DataRepoLayout, MAX_PACK_BYTES,
    resolve_cross_pack_links, resolve_cross_pack_links_with_homographs, run_build,
    run_build_with_max_pack_bytes, run_build_with_options,
};
pub use export::{
    ExportError, compress_asset_zst, reconstruct_pack_input_from_pack, verify_pack_matches_jsonl,
    write_jsonl_export, write_jsonl_export_file, write_sqlite_export_file,
};
pub use report::{
    BuildReport, CuratedDiffRecord, DiagnosticItem, DiffCounts, EntryFieldChange,
    EntrySpellingInfo, FormDiffItem, SpellingChangeItem,
};
pub use resolutions::{
    AppliedResolutions, ClearClassResolution, GenderResolution, LinkAction, LinkKind,
    LinkResolution, OmitEntryResolution, ResolutionError, ResolutionsFile, RunicSpellingAction,
    RunicSpellingOverrides, RunicSpellingResolution,
};

pub use curated::{
    ApplyReport, BuildMode, CuratedAffixKind, CuratedChange, CuratedChangeRecord, CuratedError,
    CuratedEtymologyRelation, CuratedFile, CuratedGender, CuratedGloss, CuratedInscriptionSource,
    CuratedNameKind, CuratedOverride, CuratedOverrideKind, CuratedPos, CuratedPosition,
    CuratedReview, CuratedReviewStatus, CuratedSense, CuratedSource, CuratedWorkSource,
    MAX_CURATED_YAML_BYTES, ReviewExpect, ReviewerEntry, ReviewersFile, WorkEntry, WorksFile,
    apply_curated, apply_curated_on_import, load_curated_dir,
};

pub use clark_hall::{
    CLARK_HALL_ENDING_LOCATOR, CLARK_HALL_WORK_ID, ClarkHallError, ClarkHallSource, ClarkHallStats,
    PINNED_CLARK_HALL_SHA256, merge_clark_hall,
};
pub use extract::{
    BuildConfig, CompressedExtractSummary, ExtraWordList, ExtractError, ExtractSummary,
    LanguageConfig, MAX_JSONL_LINE_BYTES, ReleaseConfig, SourceConfig, TableReader,
    ZSTD_COMPRESSION_LEVEL, extract_gz_to_zst, extract_gz_to_zst_streams, extract_language,
    extract_language_with_cap, open_extract_reader, sha256_file, validate_language_tag,
    verify_file_sha256,
};
pub use ids::{
    AssignMode, ID_MAP_HEADER, IdAssignmentReport, IdError, IdMap, IdMapEntry, IdState, ParsedId,
    UnassignedRecord, lemma_slug, lemma_slug_with_replacements, parse_entry_id,
};
pub use import::{
    ImportConfig, ImportError, ImportKey, ImportOptions, ImportReport, ImportedEntry,
    RunicFormOfRecord, UnmappedRecord, import_jsonl, import_jsonl_with_options,
};
pub use name_elements::{load_name_elements_file, validate_name_elements};
pub use pack_writer::{
    DescendantInput, EntryInput, EtymologyInput, EtymologyLinkInput, FactInput, FormInput,
    FormOverrideInput, GlossInput, NameInput, OptionalSections, PackInput, PackMetaInput,
    PackWriter, ReviewInput, RunicSpellingInput, SenseInput, SourceInput, WiktionaryFormInput,
    WriterError,
};
pub use runic_spellings::{
    RunicSpellingAuditEntry, RunicSpellingReport, attach_runic_form_of_records, contains_runic,
    extract_runic_spelling_targets, fold_runic_spelling_entries, is_rune_or_sign_lemma,
};
#[cfg(feature = "test-signing")]
pub use signing::{MinisignKeyPair, SigningError, sign_manifest};
pub use word_list::{
    WordListConfig, WordListError, WordListOutput, WordListReport, WordListRequest,
    build_word_list_pack, read_word_list_config,
};
pub use zoega::{
    CLEASBY_WORK_ID, DOUBTFUL_O_DIAERESIS_HEADWORDS, PINNED_ZOEGA_SHA256,
    ZOEGA_DICT_ENDINGS_LOCATOR, ZOEGA_WORK_ID, ZoegaError, ZoegaFormPointer, ZoegaOcrFix,
    ZoegaSource, ZoegaStats, ZoegaUnsureMatch, assign_zoega_compound_tables,
    has_compound_last_part_source, is_dictionary_only, is_zoega_only, madr_compound_overrides,
    merge_zoega, merge_zoega_with_pointers, normalize_zoega_word,
};

/// Builds a [`wurda_lexicon::ManifestPack`] entry by measuring `pack_bytes` size and SHA-256 digest.
pub fn build_manifest_pack(
    name: impl Into<String>,
    language: impl Into<String>,
    url: impl Into<String>,
    pack_bytes: &[u8],
    signature_ref: impl Into<String>,
) -> wurda_lexicon::ManifestPack {
    wurda_lexicon::ManifestPack {
        name: name.into(),
        kind: "lexicon".to_owned(),
        language: language.into(),
        format: format!(
            "{}.{}",
            wurda_lexicon::FORMAT_MAJOR,
            wurda_lexicon::FORMAT_MINOR
        ),
        url: url.into(),
        size: pack_bytes.len() as u64,
        sha256: wurda_lexicon::sha256_hex(pack_bytes),
        signature: signature_ref.into(),
    }
}

/// Returns the crate version string.
pub fn version() -> &'static str {
    wurda_lexicon::version()
}

#[cfg(test)]
mod tests {
    use super::version;

    #[test]
    fn version_matches_lexicon() {
        assert_eq!(version(), wurda_lexicon::version());
    }
}
