//! Error types for reading and validating Wurda lexicon packs.

use thiserror::Error;

/// Errors returned when opening, verifying, or querying a lexicon pack.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PackError {
    /// Input does not begin with the `WURDAPK\0` magic header.
    #[error("not a Wurda lexicon pack")]
    Magic,

    /// Pack format major version is not supported by this reader.
    #[error("unsupported pack format major version {found} (supported: {supported})")]
    UnsupportedMajor {
        /// Format major version found in the pack header.
        found: u16,
        /// Format major version supported by this reader.
        supported: u16,
    },

    /// Pack header, section directory, or section payload is truncated,
    /// misaligned, or out of bounds.
    #[error("pack bounds or alignment error: {0}")]
    Bounds(String),

    /// A section's SHA-256 digest does not match its directory entry.
    #[error("section {section_kind} SHA-256 digest mismatch")]
    HashMismatch {
        /// Raw section kind identifier from the section directory.
        section_kind: u32,
    },

    /// An archived section failed structural or bytecheck validation.
    #[error("pack archive validation failed: {0}")]
    Archive(String),

    /// No entry exists for the requested identifier.
    #[error("entry not found")]
    NotFound,

    /// The requested entry identifier has been retired.
    #[error("entry is retired")]
    Retired,

    /// Search query exceeds the maximum character limit.
    #[error("query length {len} exceeds maximum of {max} characters")]
    QueryTooLong {
        /// Character count of the supplied query.
        len: usize,
        /// Maximum allowed query length in characters.
        max: usize,
    },
}

impl PackError {
    /// Returns the canonical error code string defined by the Lexicon spec.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Magic => "pack_magic",
            Self::UnsupportedMajor { .. } => "pack_major",
            Self::Bounds(_) => "pack_bounds",
            Self::HashMismatch { .. } => "pack_hash",
            Self::Archive(_) => "pack_archive",
            Self::NotFound => "not_found",
            Self::Retired => "retired",
            Self::QueryTooLong { .. } => "query_too_long",
        }
    }
}
