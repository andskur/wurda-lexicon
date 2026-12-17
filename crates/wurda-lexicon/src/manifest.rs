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

    /// Requested pack name is missing from the manifest `packs` list.
    #[error("pack '{0}' not found in manifest")]
    PackNotFound(String),

    /// Binary `.wpk` pack validation failed.
    #[error("pack verification failed: {0}")]
    PackFormat(#[from] PackError),
}

impl ManifestError {
    /// Returns a stable error code string suitable for SDK and CLI diagnostics.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::UnsupportedSchemaVersion { .. } | Self::UnsupportedPackFormat { .. } => {
                "pack_major"
            }
            Self::Sha256Mismatch { .. } | Self::SizeMismatch { .. } => "pack_hash",
            Self::IncompatibleSdk { .. } => "sdk_incompatible",
            Self::InvalidSignatureEncoding(_)
            | Self::UnexpectedKeyId
            | Self::UnsupportedSignatureAlgorithm
            | Self::SignatureVerificationFailed => "signature_invalid",
            Self::PackNotFound(_) => "not_found",
            Self::PackFormat(err) => err.code(),
            Self::TooLarge { .. }
            | Self::Json(_)
            | Self::InvalidField { .. }
            | Self::InvalidPublicKey(_) => "manifest_invalid",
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

        // Minisign Ed25519 public keys encode the `b"Ed"` 2-byte algorithm prefix, which always
        // starts with `"RW"` in standard base64 (unlike `"SL"` SLH-DSA keys).
        if !b64.starts_with("RW") {
            return Err(ManifestError::InvalidPublicKey(
                "only Ed25519 ('Ed') minisign public keys are supported".to_owned(),
            ));
        }

        let inner = PublicKey::from_base64(b64)
            .map_err(|err| ManifestError::InvalidPublicKey(err.to_string()))?;
        Ok(Self {
            encoded_base64: b64.to_owned(),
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

/// Release manifest describing all signed packs in a data release (`manifest.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseManifest {
    /// Manifest schema version (must equal [`MANIFEST_FORMAT_VERSION`]).
    pub manifest_format: u16,
    /// Release data version tag (for example `"2027.01.15-1"`).
    pub data_version: String,
    /// Minimum compatible SDK semver string (for example `"0.1.0"`).
    pub min_sdk: String,
    /// Packs published in this release.
    pub packs: Vec<ManifestPack>,
    /// Optional upcoming Ed25519 minisign public key for key rotation.
    #[serde(default)]
    pub next_key: Option<String>,
}

impl ReleaseManifest {
    /// Returns the manifest schema version (`manifest_format`).
    pub const fn schema_version(&self) -> u16 {
        self.manifest_format
    }

    /// Parses and validates `manifest.json` bytes without verifying a signature.
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, ManifestError> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(ManifestError::TooLarge {
                kind: "manifest",
                len: bytes.len(),
                max: MAX_MANIFEST_BYTES,
            });
        }
        let manifest: Self =
            serde_json::from_slice(bytes).map_err(|err| ManifestError::Json(err.to_string()))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Validates all fields, semver syntax, pack formats, SHA-256 strings, and `next_key`.
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.manifest_format != MANIFEST_FORMAT_VERSION {
            return Err(ManifestError::UnsupportedSchemaVersion {
                found: self.manifest_format,
                supported: MANIFEST_FORMAT_VERSION,
            });
        }
        if self.data_version.trim().is_empty() {
            return Err(ManifestError::InvalidField {
                field: "data_version",
                reason: "must be non-empty".to_owned(),
            });
        }
        parse_semver(&self.min_sdk).map_err(|reason| ManifestError::InvalidField {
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
                || pack.url.trim().is_empty()
                || pack.signature.trim().is_empty()
            {
                return Err(ManifestError::InvalidField {
                    field: "packs",
                    reason: format!("pack '{}' has an empty required field", pack.name),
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
            let (major, _minor) = parse_major_minor(&pack.format).ok_or_else(|| {
                ManifestError::UnsupportedPackFormat {
                    pack: pack.name.clone(),
                    format: pack.format.clone(),
                }
            })?;
            if major != FORMAT_MAJOR {
                return Err(ManifestError::UnsupportedPackFormat {
                    pack: pack.name.clone(),
                    format: pack.format.clone(),
                });
            }
        }

        if let Some(next_key) = &self.next_key {
            ReleasePublicKey::parse(next_key)?;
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
    pub fn check_sdk_compatibility(&self, current_sdk: &str) -> Result<(), ManifestError> {
        let required =
            parse_semver(&self.min_sdk).map_err(|reason| ManifestError::InvalidField {
                field: "min_sdk",
                reason,
            })?;
        let current = parse_semver(current_sdk).map_err(|reason| ManifestError::InvalidField {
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

    /// Verifies `manifest_bytes` against `signature_str` and `key` BEFORE parsing JSON,
    /// then validates the schema and enforces `current_sdk >= min_sdk`.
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
        let manifest = Self::from_json_bytes(manifest_bytes)?;
        manifest.check_sdk_compatibility(current_sdk)?;
        Ok(manifest)
    }

    /// Looks up a pack entry by `name`.
    pub fn pack(&self, name: &str) -> Option<&ManifestPack> {
        self.packs.iter().find(|p| p.name == name)
    }

    /// Verifies pack size, SHA-256 digest, detached minisign signature, binary section hashes,
    /// and opens the verified [`Pack`] ready for queries.
    pub fn verify_pack(
        &self,
        pack_name: &str,
        pack_bytes: &[u8],
        signature_str: &str,
        key: &ReleasePublicKey,
    ) -> Result<Pack, ManifestError> {
        let entry = self
            .pack(pack_name)
            .ok_or_else(|| ManifestError::PackNotFound(pack_name.to_owned()))?;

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

        key.verify_bytes(pack_bytes, signature_str)?;
        Pack::verify_bytes(pack_bytes)?;
        let pack = Pack::open(Arc::from(pack_bytes))?;
        pack.verify()?;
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

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn parse_major_minor(s: &str) -> Option<(u16, u16)> {
    let (maj, min) = s.split_once('.')?;
    if maj.is_empty()
        || min.is_empty()
        || (maj.len() > 1 && maj.starts_with('0'))
        || (min.len() > 1 && min.starts_with('0'))
    {
        return None;
    }
    Some((maj.parse().ok()?, min.parse().ok()?))
}

fn parse_semver(s: &str) -> Result<(u64, u64, u64), String> {
    let mut parts = s.split('.');
    let (Some(a), Some(b), Some(c), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(format!("expected MAJOR.MINOR.PATCH semver, got '{s}'"));
    };
    let parse_part = |part: &str| -> Result<u64, String> {
        if part.is_empty()
            || !part.bytes().all(|ch| ch.is_ascii_digit())
            || (part.len() > 1 && part.starts_with('0'))
        {
            return Err(format!("invalid numeric semver segment '{part}'"));
        }
        part.parse::<u64>()
            .map_err(|_| format!("semver segment '{part}' out of range"))
    };
    Ok((parse_part(a)?, parse_part(b)?, parse_part(c)?))
}
