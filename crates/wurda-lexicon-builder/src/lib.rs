#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! Wurda Lexicon builder, importer, validator, and pack writer crate.

pub mod curated;
pub mod extract;
pub mod ids;
pub mod import;
pub mod pack_writer;
pub mod signing;

pub use curated::{
    ApplyReport, BuildMode, CuratedAffixKind, CuratedChange, CuratedChangeRecord, CuratedError,
    CuratedEtymologyRelation, CuratedFile, CuratedGender, CuratedGloss, CuratedInscriptionSource,
    CuratedNameKind, CuratedOverride, CuratedOverrideKind, CuratedPos, CuratedPosition,
    CuratedReview, CuratedReviewStatus, CuratedSense, CuratedSource, CuratedWorkSource,
    MAX_CURATED_YAML_BYTES, ReviewExpect, ReviewerEntry, ReviewersFile, WorkEntry, WorksFile,
    apply_curated, apply_curated_on_import, load_curated_dir,
};

pub use extract::{
    BuildConfig, CompressedExtractSummary, ExtractError, ExtractSummary, LanguageConfig,
    MAX_JSONL_LINE_BYTES, ReleaseConfig, SourceConfig, ZSTD_COMPRESSION_LEVEL, extract_gz_to_zst,
    extract_gz_to_zst_streams, extract_language, extract_language_with_cap, open_extract_reader,
    sha256_file, verify_file_sha256,
};
pub use ids::{
    AssignMode, ID_MAP_HEADER, IdAssignmentReport, IdError, IdMap, IdMapEntry, IdState, ParsedId,
    UnassignedRecord, lemma_slug, parse_entry_id,
};
pub use import::{
    ImportConfig, ImportError, ImportKey, ImportReport, ImportedEntry, UnmappedRecord, import_jsonl,
};
pub use pack_writer::{
    DescendantInput, EntryInput, EtymologyInput, EtymologyLinkInput, FactInput, FormInput,
    FormOverrideInput, GlossInput, NameInput, PackInput, PackMetaInput, PackWriter, ReviewInput,
    SenseInput, SourceInput, WiktionaryFormInput, WriterError,
};
pub use signing::{MinisignKeyPair, SigningError, build_manifest_pack, sign_manifest};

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
