#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! Wurda Lexicon pack format, entry model, and pure Rust reader.

#[doc(hidden)]
pub mod blocks;
#[doc(hidden)]
pub mod codec;
pub mod error;
pub mod etymology;
pub mod extensions;
pub mod format;
pub mod manifest;
pub mod model;
pub mod names;
pub mod pack;
#[doc(hidden)]
pub mod record_codec;
pub mod search;
pub mod text_forms;

pub use blocks::SECTION_FLAG_BLOCK_COMPRESSED;
pub use error::PackError;
pub use etymology::{
    EtymologyStep, EtymologyWalk, MAX_DESCENDANT_TREE_DEPTH, MAX_ETYMOLOGY_WALK_DEPTH,
    MAX_ETYMOLOGY_WALK_DESCENDANTS, MAX_ETYMOLOGY_WALK_NODES, MAX_STEP_DESCENDANTS,
    ResolvedDescendant, ResolvedEtymologyLink, ResolvedReview, ResolvedSource,
};
pub use extensions::{
    CrossLinkBucket, CrossLinksSection, EntryExtrasSection, EntryMetaRecord, EntryMetaSection,
    EntrySpellings, FormVerses, RunicSpellingEntry, RunicSpellingRecord, RunicSpellingsSection,
    TextAttestation, VerseRef, decode_cross_links_section, decode_entry_extras_section,
    decode_entry_meta_section, decode_runic_spellings_section, encode_cross_links_section,
    encode_entry_extras_section, encode_entry_meta_section, encode_runic_spellings_section,
    madr_compound_lemma_candidates, madr_compound_overrides, text_form_key,
};
pub use format::{
    FORMAT_MAJOR, FORMAT_MINOR, HEADER_SIZE, MAX_QUERY_CHARS, PACK_MAGIC, PackHeader, Posting,
    SECTION_ALIGNMENT, SECTION_ENTRY_SIZE, SectionEntry, SectionKind, fold_term,
};
pub use manifest::{
    DataVersion, MANIFEST_FORMAT_VERSION, MAX_MANIFEST_BYTES, MAX_SIGNATURE_BYTES, ManifestError,
    ManifestPack, ReleaseManifest, ReleasePublicKey, VerifiedManifest, sha256_hex,
};
pub use model::{
    AffixKind, DescendantNode, EntryEtymology, EntryForms, EntryRecord, EntryRef, EtymNodeId,
    EtymologyLink, EtymologyRelation, Fact, FormHit, FormOrigin, FormOverride, FormRow, Gender,
    Gloss, HitKind, InscriptionSource, NameData, NameKind, NamesSection, OverrideKind, PackCounts,
    PackMeta, PackSource, Pos, Position, RedirectRecord, RedirectTarget, RedirectsSection,
    Resolution, ReviewId, ReviewRecord, ReviewStatus, RuneKeyRef, Sense, SourceId, SourceRef,
    StringId, WiktionaryForm, WiktionarySource, WorkSource,
};
pub use names::{
    AttestedNameRecord, FemaleNameEnding, FemaleRuleMeta, FirstElementForm, FirstNameElement,
    FirstPartRuleMeta, NameElementsData, NameEvidence, NameLemmaAlias, NameReview, NameSource,
    SecondNameElement, decode_name_elements_section, encode_name_elements_section,
};
pub use pack::{
    COMPOUND_LAST_PART_MARKER, CompoundFormRow, EntryView, EtymologyView, FormsView,
    LEMMA_POSTING_SLOT, Pack,
};
pub use search::{
    DEFAULT_SEARCH_LIMIT, MAX_SEARCH_LIMIT, MatchKind, SearchHit, SearchMode, SearchQuery,
    SearchResults,
};
pub use text_forms::{
    TextFormRow, TextFormsRecord, TextFormsSection, TextSource, decode_text_forms_section,
    encode_text_forms_section,
};

/// Returns the crate version string.
pub const fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::{fold_term, version};

    #[test]
    fn version_is_non_empty() {
        assert!(!version().is_empty());
    }

    #[test]
    fn fold_term_normalizes_proto_germanic() {
        assert_eq!(fold_term("*swerdǫ̂"), "swerdo");
        assert_eq!(fold_term("þurisaz"), "thurisaz");
        assert_eq!(fold_term("Þurisaz"), "thurisaz");
        assert_eq!(fold_term("ƕaz"), "hwaz");
        assert_eq!(fold_term("ǣr"), "aer");
        assert_eq!(fold_term("hlewaz-1₂"), "hlewaz1");
        assert_eq!(fold_term("úlfr"), "ulfr");
        assert_eq!(fold_term("sverð"), "sverd");
        assert_eq!(fold_term("lǫnd"), "lond");
        assert_eq!(fold_term("lönd"), "lond");
    }
}
