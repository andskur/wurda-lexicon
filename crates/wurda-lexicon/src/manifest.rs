//! Signed release manifest model and pure-Rust minisign Ed25519 verification.

use std::fmt;
use std::sync::Arc;

use minisign_verify::{Error as VerifyError, PublicKey, Signature};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::error::PackError;
use crate::format::FORMAT_MAJOR;
use crate::pack::Pack;

/// Supported release manifest schema version (`manifest_format`).
pub const MANIFEST_FORMAT_VERSION: u16 = 1;

/// Maximum serialized `manifest.json` size accepted for verification (256 KiB).
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;

/// Maximum detached `.minisig` signature text size accepted (8 KiB).
pub const MAX_SIGNATURE_BYTES: usize = 8 * 1024;

/// Ordered release data version (`YYYY.MM.DD-N`) used for rollback protection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DataVersion {
    /// Four-digit calendar year.
    pub year: u16,
    /// Calendar month (`1..=12`).
    pub month: u8,
    /// Calendar day (`1..=31`).
    pub day: u8,
    /// Positive release counter on that date (`>= 1`).
    pub counter: u32,
}

impl DataVersion {
    /// Parses and validates a `YYYY.MM.DD-N` release data version string.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let (date_part, counter_part) = raw
            .split_once('-')
            .ok_or_else(|| format!("expected YYYY.MM.DD-N data_version, got '{raw}'"))?;
        let mut parts = date_part.split('.');
        let (Some(y_str), Some(m_str), Some(d_str), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(format!(
                "expected YYYY.MM.DD date prefix in data_version '{raw}'"
            ));
        };
        if y_str.len() != 4
            || m_str.len() != 2
            || d_str.len() != 2
            || !y_str.bytes().all(|b| b.is_ascii_digit())
            || !m_str.bytes().all(|b| b.is_ascii_digit())
            || !d_str.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(format!("invalid date digits in data_version '{raw}'"));
        }
        let year: u16 = y_str
            .parse()
            .map_err(|_| format!("invalid year in '{raw}'"))?;
        if year == 0 {
            return Err(format!("year must be >= 1 in data_version '{raw}'"));
        }
        let month: u8 = m_str
            .parse()
            .map_err(|_| format!("invalid month in '{raw}'"))?;
        let day: u8 = d_str
            .parse()
            .map_err(|_| format!("invalid day in '{raw}'"))?;

        let is_leap =
            (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
        let max_day = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if is_leap => 29,
            2 => 28,
            _ => return Err(format!("invalid month {month} in data_version '{raw}'")),
        };
        if day == 0 || day > max_day {
            return Err(format!("invalid day {day} in data_version '{raw}'"));
        }

        if counter_part.is_empty()
            || counter_part.starts_with('0')
            || !counter_part.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(format!(
                "invalid positive integer counter '{counter_part}' in data_version '{raw}'"
            ));
        }
        let counter: u32 = counter_part
            .parse()
            .map_err(|_| format!("counter out of u32 range in '{raw}'"))?;
        if counter == 0 {
            return Err(format!("counter must be >= 1 in data_version '{raw}'"));
        }
        Ok(Self {
            year,
            month,
            day,
            counter,
        })
    }
}

impl fmt::Display for DataVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:04}.{:02}.{:02}-{}",
            self.year, self.month, self.day, self.counter
        )
    }
}

/// Errors returned while parsing, validating, or verifying release manifests and packs.
#[derive(Debug, Error)]
pub enum ManifestError {
    /// Input manifest or signature exceeds the safety byte limit.
    #[error("{kind} exceeds maximum allowed size ({len} > {max} bytes)")]
    TooLarge {
        /// Kind of payload (`manifest` or `signature`).
        kind: &'static str,
        /// Actual byte length.
        len: usize,
        /// Configured upper bound in bytes.
        max: usize,
    },

    /// Malformed or unknown-field JSON in `manifest.json`.
    #[error("invalid manifest JSON: {0}")]
    Json(String),

    /// `manifest_format` does not match [`MANIFEST_FORMAT_VERSION`].
    #[error("unsupported manifest format version {found} (supported: {supported})")]
    UnsupportedSchemaVersion {
        /// Version declared by the manifest.
        found: u16,
        /// Version supported by this reader.
        supported: u16,
    },

    /// Running SDK version is older than the manifest's `min_sdk`.
    #[error("SDK version {current} is older than manifest minimum {required}")]
    IncompatibleSdk {
        /// Running SDK semver string.
        current: String,
        /// Required `min_sdk` semver string.
        required: String,
    },

    /// Pack entry's `format` major version is incompatible with this reader.
    #[error("pack '{pack}' uses unsupported format '{format}'")]
    UnsupportedPackFormat {
        /// Pack name in manifest.
        pack: String,
        /// Declared `"MAJOR.MINOR"` format string.
        format: String,
    },

    /// Semantically invalid or empty field inside the manifest.
    #[error("invalid manifest field '{field}': {reason}")]
    InvalidField {
        /// Field name.
        field: &'static str,
        /// Human-readable validation detail.
        reason: String,
    },

    /// Invalid or non-Ed25519 minisign public key string.
    #[error("invalid minisign public key: {0}")]
    InvalidPublicKey(String),

    /// Detached minisign signature is malformed or corrupt.
    #[error("invalid minisign signature encoding: {0}")]
    InvalidSignatureEncoding(String),

    /// Signature key ID does not match the provided release public key.
    #[error("signature key ID does not match trusted public key")]
    UnexpectedKeyId,

    /// Signature uses a disallowed legacy or unsupported algorithm.
    #[error("unsupported or disallowed legacy minisign signature algorithm")]
    UnsupportedSignatureAlgorithm,

    /// Cryptographic Ed25519 verification failed (tampered payload or wrong key).
    #[error("minisign signature verification failed")]
    SignatureVerificationFailed,

    /// Downloaded pack byte length differs from manifest `size`.
    #[error("pack '{pack}' size mismatch: expected {expected} bytes, got {actual}")]
    SizeMismatch {
        /// Pack name.
        pack: String,
        /// Declared byte size.
        expected: u64,
        /// Observed byte length.
        actual: u64,
    },

    /// Downloaded pack SHA-256 digest differs from manifest `sha256`.
    #[error("pack '{pack}' SHA-256 mismatch: expected {expected}, got {actual}")]
    Sha256Mismatch {
        /// Pack name.
        pack: String,
        /// Expected 64-char hex digest.
        expected: String,
        /// Computed 64-char hex digest.
        actual: String,
    },

    /// Verified `.wpk` metadata (`data_version` or `languages`) does not match the manifest entry.
    #[error("pack '{pack}' metadata mismatch: {reason}")]
    PackMetaMismatch {
        /// Pack name.
        pack: String,
        /// Metadata mismatch detail.
        reason: String,
    },

    /// Requested pack name is missing from the manifest `packs` list.
    #[error("pack '{0}' not found in manifest")]
    PackNotFound(String),

    /// Binary `.wpk` pack validation failed.
    #[error("pack verification failed: {0}")]
    PackFormat(#[from] PackError),
}

impl ManifestError {
    /// Returns the `wurda` pack-update / Lexicon specification error code string.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::UnsupportedSchemaVersion { .. } | Self::IncompatibleSdk { .. } => "incompatible",
            Self::UnsupportedPackFormat { .. } => "pack_major",
            Self::Sha256Mismatch { .. } | Self::SizeMismatch { .. } => "pack_hash",
            Self::InvalidSignatureEncoding(_)
            | Self::UnexpectedKeyId
            | Self::UnsupportedSignatureAlgorithm
            | Self::SignatureVerificationFailed => "signature",
            Self::PackFormat(err) => err.code(),
            Self::TooLarge { .. }
            | Self::Json(_)
            | Self::InvalidField { .. }
            | Self::InvalidPublicKey(_)
            | Self::PackMetaMismatch { .. }
            | Self::PackNotFound(_) => "manifest",
        }
    }
}

/// Trusted Ed25519 minisign public key used to verify release manifests and packs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleasePublicKey {
    encoded_base64: String,
    inner: PublicKey,
}

impl ReleasePublicKey {
    /// Parses a minisign Ed25519 public key from either a single base64 line (`RW...`)
    /// or a two-line `minisign.pub` string (`untrusted comment: ...\nRW...`).
    pub fn parse(raw: &str) -> Result<Self, ManifestError> {
        let trimmed = raw.trim();
        let b64 = if trimmed.contains('\n') {
            let mut lines = trimmed.lines().map(str::trim);
            let comment = lines.next().unwrap_or("");
            if !comment.starts_with("untrusted comment:") {
                return Err(ManifestError::InvalidPublicKey(
                    "expected 'untrusted comment:' header on first line".to_owned(),
                ));
            }
            let key_line = lines.next().ok_or_else(|| {
                ManifestError::InvalidPublicKey("missing base64 key line".to_owned())
            })?;
            if lines.any(|l| !l.is_empty()) {
                return Err(ManifestError::InvalidPublicKey(
                    "unexpected trailing lines in public key".to_owned(),
                ));
            }
            key_line
        } else {
            trimmed
        };
        Self::parse_single_line(b64)
    }

    /// Parses a single-line base64 minisign Ed25519 public key (`RW...`), rejecting comments/newlines.
    pub fn parse_single_line(b64: &str) -> Result<Self, ManifestError> {
        let trimmed = b64.trim();
        if b64 != trimmed || trimmed.contains('\n') || trimmed.contains('\r') {
            return Err(ManifestError::InvalidPublicKey(
                "public key must be a single base64 line without whitespace or comments".to_owned(),
            ));
        }
        // Minisign Ed25519 public keys encode the `b"Ed"` 2-byte algorithm prefix, which always
        // starts with `"RW"` in standard base64 (unlike `"SL"` SLH-DSA keys).
        if !trimmed.starts_with("RW") {
            return Err(ManifestError::InvalidPublicKey(
                "only Ed25519 ('Ed') minisign public keys are supported".to_owned(),
            ));
        }

        let inner = PublicKey::from_base64(trimmed)
            .map_err(|err| ManifestError::InvalidPublicKey(err.to_string()))?;
        Ok(Self {
            encoded_base64: trimmed.to_owned(),
            inner,
        })
    }

    /// Returns the canonical single-line base64 representation of this public key.
    pub fn as_base64(&self) -> &str {
        &self.encoded_base64
    }

    /// Verifies a detached `.minisig` signature over `bytes`, returning the trusted comment.
    ///
    /// Rejects legacy (unhashed) and non-Ed25519 signature algorithms.
    pub fn verify_bytes(&self, bytes: &[u8], signature_str: &str) -> Result<String, ManifestError> {
        if signature_str.len() > MAX_SIGNATURE_BYTES {
            return Err(ManifestError::TooLarge {
                kind: "signature",
                len: signature_str.len(),
                max: MAX_SIGNATURE_BYTES,
            });
        }
        let signature = Signature::decode(signature_str).map_err(|err| match err {
            VerifyError::UnsupportedAlgorithm => ManifestError::UnsupportedSignatureAlgorithm,
            other => ManifestError::InvalidSignatureEncoding(other.to_string()),
        })?;
        self.inner
            .verify(bytes, &signature, false)
            .map_err(map_verify_error)?;
        Ok(signature.trusted_comment().to_owned())
    }
}

fn map_verify_error(err: VerifyError) -> ManifestError {
    match err {
        VerifyError::InvalidEncoding => {
            ManifestError::InvalidSignatureEncoding("invalid minisign encoding".to_owned())
        }
        VerifyError::InvalidSignature => ManifestError::SignatureVerificationFailed,
        VerifyError::UnexpectedKeyId => ManifestError::UnexpectedKeyId,
        VerifyError::UnexpectedAlgorithm
        | VerifyError::UnsupportedAlgorithm
        | VerifyError::UnsupportedLegacyMode => ManifestError::UnsupportedSignatureAlgorithm,
        VerifyError::IoError(e) => ManifestError::InvalidSignatureEncoding(e.to_string()),
    }
}

/// Single downloadable pack entry inside [`ReleaseManifest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestPack {
    /// Logical pack name (for example `"lexicon-gem-pro"`).
    pub name: String,
    /// Asset kind (for example `"lexicon"`).
    pub kind: String,
    /// Target language code (for example `"gem-pro"`).
    pub language: String,
    /// Pack binary format `"MAJOR.MINOR"` (for example `"1.0"`).
    pub format: String,
    /// HTTPS download URL for the `.wpk` artifact.
    pub url: String,
    /// Exact byte length of the `.wpk` file.
    pub size: u64,
    /// Lowercase 64-character SHA-256 hex digest of the `.wpk` file.
    pub sha256: String,
    /// Detached minisign signature filename or relative reference.
    pub signature: String,
}

#[derive(Deserialize)]
struct ManifestFormatProbe {
    manifest_format: u16,
}

/// Release manifest structure (`manifest.json`) prior to verification.
///
/// Key rotation (`next_key`) and pack verification (`verify_pack`) are only exposed on
/// [`VerifiedManifest`], ensuring callers cannot trust unverified manifest data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseManifest {
    /// Manifest schema version (must equal [`MANIFEST_FORMAT_VERSION`]).
    pub manifest_format: u16,
    /// Release data version tag (`YYYY.MM.DD-N`, for example `"2027.01.15-1"`).
    pub data_version: String,
    /// Minimum compatible SDK semver string (for example `"0.1.0"`).
    pub min_sdk: String,
    /// Packs published in this release.
    pub packs: Vec<ManifestPack>,
    /// Optional upcoming single-line Ed25519 minisign public key (`RW...`) for key rotation.
    /// Kept private on [`ReleaseManifest`] so only [`VerifiedManifest::next_key`] exposes it.
    #[serde(default)]
    next_key: Option<String>,
}

impl ReleaseManifest {
    /// Constructs a new manifest with `manifest_format = MANIFEST_FORMAT_VERSION`.
    pub fn new(
        data_version: impl Into<String>,
        min_sdk: impl Into<String>,
        packs: Vec<ManifestPack>,
    ) -> Self {
        Self {
            manifest_format: MANIFEST_FORMAT_VERSION,
            data_version: data_version.into(),
            min_sdk: min_sdk.into(),
            packs,
            next_key: None,
        }
    }

    /// Sets the optional upcoming single-line `RW...` Ed25519 rotation key.
    pub fn with_next_key(mut self, next_key: Option<String>) -> Self {
        self.next_key = next_key;
        self
    }

    /// Returns the manifest schema version (`manifest_format`).
    pub const fn schema_version(&self) -> u16 {
        self.manifest_format
    }

    /// Parses and validates the ordered [`DataVersion`] (`YYYY.MM.DD-N`).
    pub fn parsed_data_version(&self) -> Result<DataVersion, ManifestError> {
        DataVersion::parse(&self.data_version).map_err(|reason| ManifestError::InvalidField {
            field: "data_version",
            reason,
        })
    }

    pub(crate) fn parse_unverified(bytes: &[u8]) -> Result<Self, ManifestError> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(ManifestError::TooLarge {
                kind: "manifest",
                len: bytes.len(),
                max: MAX_MANIFEST_BYTES,
            });
        }
        // Check `manifest_format` before strict `deny_unknown_fields` deserialization so a
        // future-schema manifest with new fields reports `UnsupportedSchemaVersion` ("incompatible").
        if let Ok(probe) = serde_json::from_slice::<ManifestFormatProbe>(bytes)
            && probe.manifest_format != MANIFEST_FORMAT_VERSION
        {
            return Err(ManifestError::UnsupportedSchemaVersion {
                found: probe.manifest_format,
                supported: MANIFEST_FORMAT_VERSION,
            });
        }
        let manifest: Self =
            serde_json::from_slice(bytes).map_err(|err| ManifestError::Json(err.to_string()))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Validates schema version, `data_version`, `min_sdk`, pack metadata, `https://` URLs,
    /// SHA-256 hex strings, and single-line `next_key`.
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.manifest_format != MANIFEST_FORMAT_VERSION {
            return Err(ManifestError::UnsupportedSchemaVersion {
                found: self.manifest_format,
                supported: MANIFEST_FORMAT_VERSION,
            });
        }
        self.parsed_data_version()?;
        parse_strict_semver(&self.min_sdk).map_err(|reason| ManifestError::InvalidField {
            field: "min_sdk",
            reason,
        })?;
        if self.packs.is_empty() {
            return Err(ManifestError::InvalidField {
                field: "packs",
                reason: "must contain at least one pack entry".to_owned(),
            });
        }

        let mut seen_names: Vec<&str> = Vec::with_capacity(self.packs.len());
        for pack in &self.packs {
            if pack.name.trim().is_empty()
                || pack.kind.trim().is_empty()
                || pack.language.trim().is_empty()
                || pack.signature.trim().is_empty()
            {
                return Err(ManifestError::InvalidField {
                    field: "packs",
                    reason: format!("pack '{}' has an empty required field", pack.name),
                });
            }
            if !is_valid_https_url(&pack.url) {
                return Err(ManifestError::InvalidField {
                    field: "url",
                    reason: format!(
                        "pack '{}' URL must be a valid https:// URL, got '{}'",
                        pack.name, pack.url
                    ),
                });
            }
            if seen_names.contains(&pack.name.as_str()) {
                return Err(ManifestError::InvalidField {
                    field: "packs",
                    reason: format!("duplicate pack name '{}'", pack.name),
                });
            }
            seen_names.push(pack.name.as_str());

            if pack.size == 0 {
                return Err(ManifestError::InvalidField {
                    field: "size",
                    reason: format!("pack '{}' size must be > 0", pack.name),
                });
            }
            if !is_valid_sha256_hex(&pack.sha256) {
                return Err(ManifestError::InvalidField {
                    field: "sha256",
                    reason: format!("pack '{}' sha256 must be 64 lowercase hex chars", pack.name),
                });
            }
            parse_major_minor(&pack.format).map_err(|reason| ManifestError::InvalidField {
                field: "format",
                reason: format!(
                    "pack '{}' has invalid format '{}': {reason}",
                    pack.name, pack.format
                ),
            })?;
        }

        if let Some(next_key) = &self.next_key {
            ReleasePublicKey::parse_single_line(next_key)?;
        }
        Ok(())
    }

    /// Serializes this manifest deterministically as pretty-printed JSON with trailing newline.
    pub fn to_json_vec(&self) -> Result<Vec<u8>, ManifestError> {
        self.validate()?;
        let mut bytes =
            serde_json::to_vec_pretty(self).map_err(|err| ManifestError::Json(err.to_string()))?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    /// Checks whether `current_sdk` meets `self.min_sdk`.
    ///
    /// Pre-release (`-alpha.1`) and build (`+build`) suffixes on `current_sdk` are parsed and
    /// validated, while core `MAJOR.MINOR.PATCH` precedence is checked against `min_sdk` so
    /// pre-release dev builds of the minimum SDK remain compatible.
    pub fn check_sdk_compatibility(&self, current_sdk: &str) -> Result<(), ManifestError> {
        let required =
            parse_strict_semver(&self.min_sdk).map_err(|reason| ManifestError::InvalidField {
                field: "min_sdk",
                reason,
            })?;
        let current =
            parse_sdk_semver(current_sdk).map_err(|reason| ManifestError::InvalidField {
                field: "current_sdk",
                reason,
            })?;
        if current < required {
            return Err(ManifestError::IncompatibleSdk {
                current: current_sdk.to_owned(),
                required: self.min_sdk.clone(),
            });
        }
        Ok(())
    }
}

/// Cryptographically verified and SDK-compatible release manifest.
///
/// Can only be constructed via [`VerifiedManifest::verify_and_parse`].
///
/// ```compile_fail
/// use wurda_lexicon::ReleaseManifest;
/// let m = ReleaseManifest::new("2027.01.15-1", "0.1.0", Vec::new());
/// let _ = m.next_key();
/// ```
///
/// ```compile_fail
/// use wurda_lexicon::ReleaseManifest;
/// let m = ReleaseManifest::new("2027.01.15-1", "0.1.0", Vec::new());
/// let _ = m.verify_pack("lexicon-gem-pro", &[], "");
/// ```
///
/// ```compile_fail
/// use wurda_lexicon::{DataVersion, ReleaseManifest, VerifiedManifest};
/// let m = ReleaseManifest::new("2027.01.15-1", "0.1.0", Vec::new());
/// let _ = VerifiedManifest {
///     inner: m,
///     data_version: DataVersion::parse("2027.01.15-1").unwrap(),
/// };
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedManifest {
    inner: ReleaseManifest,
    data_version: DataVersion,
    verifying_key: ReleasePublicKey,
}

impl VerifiedManifest {
    /// Verifies `manifest_bytes` against `signature_str` and `key` BEFORE trusting JSON,
    /// validates the schema (`manifest_format == 1`), and enforces `current_sdk >= min_sdk`.
    pub fn verify_and_parse(
        manifest_bytes: &[u8],
        signature_str: &str,
        key: &ReleasePublicKey,
        current_sdk: &str,
    ) -> Result<Self, ManifestError> {
        if manifest_bytes.len() > MAX_MANIFEST_BYTES {
            return Err(ManifestError::TooLarge {
                kind: "manifest",
                len: manifest_bytes.len(),
                max: MAX_MANIFEST_BYTES,
            });
        }
        key.verify_bytes(manifest_bytes, signature_str)?;
        let inner = ReleaseManifest::parse_unverified(manifest_bytes)?;
        inner.check_sdk_compatibility(current_sdk)?;
        let data_version = inner.parsed_data_version()?;
        Ok(Self {
            inner,
            data_version,
            verifying_key: key.clone(),
        })
    }

    /// Returns the verified underlying [`ReleaseManifest`].
    pub const fn manifest(&self) -> &ReleaseManifest {
        &self.inner
    }

    /// Returns the ordered parsed [`DataVersion`] for rollback protection.
    pub const fn data_version(&self) -> DataVersion {
        self.data_version
    }

    /// Returns the trusted [`ReleasePublicKey`] that verified this manifest.
    pub const fn verifying_key(&self) -> &ReleasePublicKey {
        &self.verifying_key
    }

    /// Returns the optional verified single-line Ed25519 rotation key (`next_key`).
    pub fn next_key(&self) -> Option<&str> {
        self.inner.next_key.as_deref()
    }

    /// Looks up a pack entry by `name`.
    pub fn pack(&self, name: &str) -> Option<&ManifestPack> {
        self.inner.packs.iter().find(|p| p.name == name)
    }

    /// Iterates over pack entries whose binary `format` major matches [`FORMAT_MAJOR`].
    pub fn supported_packs(&self) -> impl Iterator<Item = &ManifestPack> {
        self.inner
            .packs
            .iter()
            .filter(|p| parse_major_minor(&p.format).is_ok_and(|(maj, _)| maj == FORMAT_MAJOR))
    }

    /// Verifies pack format major, size, SHA-256 digest, detached minisign signature using the
    /// manifest's verifying key, binary section hashes, and embedded `META` (`data_version` and
    /// `language`), returning the verified [`Pack`].
    pub fn verify_pack(
        &self,
        pack_name: &str,
        pack_bytes: &[u8],
        signature_str: &str,
    ) -> Result<Pack, ManifestError> {
        let entry = self
            .pack(pack_name)
            .ok_or_else(|| ManifestError::PackNotFound(pack_name.to_owned()))?;

        let (major, _minor) =
            parse_major_minor(&entry.format).map_err(|reason| ManifestError::InvalidField {
                field: "format",
                reason: format!(
                    "pack '{}' has invalid format '{}': {reason}",
                    entry.name, entry.format
                ),
            })?;
        if major != FORMAT_MAJOR {
            return Err(ManifestError::UnsupportedPackFormat {
                pack: entry.name.clone(),
                format: entry.format.clone(),
            });
        }

        let actual_len = pack_bytes.len() as u64;
        if actual_len != entry.size {
            return Err(ManifestError::SizeMismatch {
                pack: entry.name.clone(),
                expected: entry.size,
                actual: actual_len,
            });
        }

        let actual_sha = sha256_hex(pack_bytes);
        if actual_sha != entry.sha256 {
            return Err(ManifestError::Sha256Mismatch {
                pack: entry.name.clone(),
                expected: entry.sha256.clone(),
                actual: actual_sha,
            });
        }

        self.verifying_key.verify_bytes(pack_bytes, signature_str)?;
        let pack = Pack::open(Arc::from(pack_bytes))?;
        pack.verify()?;

        if pack.meta().data_version != self.inner.data_version {
            return Err(ManifestError::PackMetaMismatch {
                pack: entry.name.clone(),
                reason: format!(
                    "pack meta data_version '{}' does not match manifest '{}'",
                    pack.meta().data_version,
                    self.inner.data_version
                ),
            });
        }
        if !pack
            .meta()
            .languages
            .iter()
            .any(|lang| lang == &entry.language)
        {
            return Err(ManifestError::PackMetaMismatch {
                pack: entry.name.clone(),
                reason: format!(
                    "pack meta languages {:?} do not include manifest language '{}'",
                    pack.meta().languages,
                    entry.language
                ),
            });
        }
        Ok(pack)
    }
}

/// Computes lowercase hex SHA-256 over `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for b in digest {
        let _ = fmt::write(&mut hex, format_args!("{b:02x}"));
    }
    hex
}

/// Returns `true` when `url` is a syntactically valid `https://` URL with a
/// non-empty authority, no userinfo (`@`), and no whitespace or control characters.
pub fn is_valid_https_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    !authority.is_empty()
        && !authority.contains('@')
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn parse_major_minor(s: &str) -> Result<(u16, u16), String> {
    let Some((maj, min)) = s.split_once('.') else {
        return Err("expected MAJOR.MINOR format version".to_owned());
    };
    if maj.is_empty()
        || min.is_empty()
        || !maj.bytes().all(|b| b.is_ascii_digit())
        || !min.bytes().all(|b| b.is_ascii_digit())
        || (maj.len() > 1 && maj.starts_with('0'))
        || (min.len() > 1 && min.starts_with('0'))
    {
        return Err("expected unsigned non-padded MAJOR.MINOR digits".to_owned());
    }
    let major = maj
        .parse()
        .map_err(|_| "major version out of u16 range".to_owned())?;
    let minor = min
        .parse()
        .map_err(|_| "minor version out of u16 range".to_owned())?;
    Ok((major, minor))
}

fn parse_strict_semver(s: &str) -> Result<(u64, u64, u64), String> {
    let mut parts = s.split('.');
    let (Some(a), Some(b), Some(c), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(format!("expected MAJOR.MINOR.PATCH semver, got '{s}'"));
    };
    Ok((
        parse_semver_num(a)?,
        parse_semver_num(b)?,
        parse_semver_num(c)?,
    ))
}

fn parse_sdk_semver(s: &str) -> Result<(u64, u64, u64), String> {
    let without_build = match s.split_once('+') {
        Some((before, build)) => {
            if build.is_empty() || !is_valid_semver_meta(build) {
                return Err(format!("invalid semver build metadata in '{s}'"));
            }
            before
        }
        None => s,
    };
    let core = match without_build.split_once('-') {
        Some((before, pre)) => {
            if pre.is_empty() || !is_valid_semver_meta(pre) {
                return Err(format!("invalid semver pre-release metadata in '{s}'"));
            }
            before
        }
        None => without_build,
    };
    parse_strict_semver(core)
}

fn is_valid_semver_meta(meta: &str) -> bool {
    meta.split('.')
        .all(|seg| !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

fn parse_semver_num(part: &str) -> Result<u64, String> {
    if part.is_empty()
        || !part.bytes().all(|ch| ch.is_ascii_digit())
        || (part.len() > 1 && part.starts_with('0'))
    {
        return Err(format!("invalid numeric semver segment '{part}'"));
    }
    part.parse::<u64>()
        .map_err(|_| format!("semver segment '{part}' out of range"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn future_manifest_schema_with_unknown_fields_returns_incompatible() {
        let json = br#"{"manifest_format":2,"future_field":{"nested":true}}"#;
        let err = ReleaseManifest::parse_unverified(json).expect_err("future schema must fail");
        assert!(matches!(
            err,
            ManifestError::UnsupportedSchemaVersion {
                found: 2,
                supported: 1
            }
        ));
        assert_eq!(err.code(), "incompatible");
    }

    #[test]
    fn pre_release_and_build_metadata_sdk_versions_validate() {
        let m = ReleaseManifest::new("2027.01.15-1", "0.1.0", Vec::new());
        m.check_sdk_compatibility("0.1.0-alpha.1")
            .expect("pre-release on matching core version accepted");
        m.check_sdk_compatibility("0.1.0+build.42")
            .expect("build metadata accepted");
        m.check_sdk_compatibility("0.2.0-rc.1")
            .expect("newer pre-release accepted");
        let old = m
            .check_sdk_compatibility("0.0.9-alpha.1")
            .expect_err("older pre-release rejected");
        assert_eq!(old.code(), "incompatible");
        let bad = m
            .check_sdk_compatibility("0.1.0-")
            .expect_err("empty pre-release rejected");
        assert_eq!(bad.code(), "manifest");
    }

    #[test]
    fn rejects_year_zero_malformed_pack_format_and_unsafe_https_urls() {
        let year_zero = DataVersion::parse("0000.01.01-1").expect_err("year 0000 rejected");
        assert!(year_zero.contains("year must be >= 1"));
        let zero_err = ReleaseManifest::new("0000.01.01-1", "0.1.0", Vec::new())
            .parsed_data_version()
            .expect_err("year 0000 returns InvalidField");
        assert_eq!(zero_err.code(), "manifest");

        for bad_fmt in ["abc", "1", "01.0", "+1.0", "1."] {
            let m = ReleaseManifest::new(
                "2027.01.15-1",
                "0.1.0",
                vec![ManifestPack {
                    name: "lexicon-gem-pro".to_owned(),
                    kind: "lexicon".to_owned(),
                    language: "gem-pro".to_owned(),
                    format: bad_fmt.to_owned(),
                    url: "https://example.invalid/pack.wpk".to_owned(),
                    size: 128,
                    sha256: "a".repeat(64),
                    signature: "pack.wpk.minisig".to_owned(),
                }],
            );
            let err = m.validate().expect_err("malformed format rejected");
            assert!(
                matches!(
                    err,
                    ManifestError::InvalidField {
                        field: "format",
                        ..
                    }
                ),
                "expected InvalidField for {bad_fmt}, got {err:?}"
            );
            assert_eq!(err.code(), "manifest");
        }

        for bad_url in [
            "https://h\0/p",
            "https://h\n/p",
            "https://user@evil/p",
            "https://user:pass@evil.example/p",
            "https:///missing-host",
        ] {
            assert!(
                !is_valid_https_url(bad_url),
                "expected unsafe URL '{bad_url:?}' to be rejected"
            );
        }
        assert!(is_valid_https_url(
            "https://github.com/andskur/wurda-lexicon-data/releases/download/2027.01.15-1/pack.wpk"
        ));
    }
}
