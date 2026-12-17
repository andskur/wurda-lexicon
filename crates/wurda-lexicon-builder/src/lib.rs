#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! Wurda Lexicon builder, importer, validator, and pack writer crate.

pub mod extract;
pub mod import;
pub mod pack_writer;

pub use extract::{
    ExtractError, ExtractSummary, extract_language, sha256_file, verify_file_sha256,
};
pub use import::{
    ImportConfig, ImportError, ImportKey, ImportReport, ImportedEntry, UnmappedRecord, import_jsonl,
};
pub use pack_writer::{
    DescendantInput, EntryInput, EtymologyInput, EtymologyLinkInput, FactInput, FormInput,
    FormOverrideInput, GlossInput, NameInput, PackInput, PackMetaInput, PackWriter, ReviewInput,
    SenseInput, SourceInput, WiktionaryFormInput, WriterError,
};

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
