//! Minisign Ed25519 release signing helpers and manifest assembly for `wurda-lexicon-builder`.
//!
//! No production private keys are ever stored in this crate. Release signing uses
//! Andrew's local private key (`wurda sign` in SF-388); automated tests use ephemeral
//! throwaway keys created at runtime inside the test.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use blake2::{Blake2b512, Digest as _};
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use thiserror::Error;
use wurda_lexicon::{
    FORMAT_MAJOR, FORMAT_MINOR, ManifestError, ManifestPack, ReleaseManifest, ReleasePublicKey,
    sha256_hex,
};

const MINISIGN_PUB_ALG: [u8; 2] = *b"Ed";
const MINISIGN_PREHASHED_SIG_ALG: [u8; 2] = *b"ED";

/// Errors returned during release manifest assembly or minisign signing.
#[derive(Debug, Error)]
pub enum SigningError {
    /// Invalid key material or malformed comment line.
    #[error("invalid signing input: {0}")]
    InvalidInput(String),

    /// Underlying manifest validation or encoding error.
    #[error("manifest error: {0}")]
    Manifest(#[from] ManifestError),
}

/// Ephemeral or local Minisign Ed25519 signing keypair (`b"Ed"` / pre-hashed `b"ED"`).
pub struct MinisignKeyPair {
    key_id: [u8; 8],
    signing_key: SigningKey,
}

impl MinisignKeyPair {
    /// Constructs a signing keypair from raw 32-byte Ed25519 seed and 8-byte key ID.
    pub fn from_seed(seed: [u8; 32], key_id: [u8; 8]) -> Self {
        let signing_key = SigningKey::from_bytes(&seed);
        Self {
            key_id,
            signing_key,
        }
    }

    /// Returns the 8-byte Minisign key identifier.
    pub const fn key_id(&self) -> [u8; 8] {
        self.key_id
    }

    /// Returns the 32-byte Ed25519 verifying key.
    pub fn verifying_key(&self) -> VerifyingKey {
        self.signing_key.verifying_key()
    }

    /// Encodes the Minisign public key (`b"Ed" || key_id || pubkey`) as single-line base64.
    pub fn public_key_base64(&self) -> String {
        let mut raw = [0u8; 42];
        raw[0..2].copy_from_slice(&MINISIGN_PUB_ALG);
        raw[2..10].copy_from_slice(&self.key_id);
        raw[10..42].copy_from_slice(self.verifying_key().as_bytes());
        STANDARD.encode(raw)
    }

    /// Formats a full two-line `minisign.pub` public key file string.
    pub fn public_key_file_string(&self, untrusted_comment: &str) -> Result<String, SigningError> {
        check_single_line("untrusted_comment", untrusted_comment)?;
        Ok(format!(
            "untrusted comment: {untrusted_comment}\n{}\n",
            self.public_key_base64()
        ))
    }

    /// Parses this keypair's public key into a [`ReleasePublicKey`] verifier.
    pub fn release_public_key(&self) -> Result<ReleasePublicKey, SigningError> {
        Ok(ReleasePublicKey::parse(&self.public_key_base64())?)
    }

    /// Signs `bytes` using pre-hashed Ed25519 (`ED`) Minisign format (`trusted comment:` + global sig).
    pub fn sign_bytes(
        &self,
        bytes: &[u8],
        untrusted_comment: &str,
        trusted_comment: &str,
    ) -> Result<String, SigningError> {
        check_single_line("untrusted_comment", untrusted_comment)?;
        check_single_line("trusted_comment", trusted_comment)?;

        let mut hasher = Blake2b512::new();
        hasher.update(bytes);
        let prehash = hasher.finalize();

        let sig = self.signing_key.sign(&prehash);
        let sig_bytes = sig.to_bytes();

        let mut bin1 = [0u8; 74];
        bin1[0..2].copy_from_slice(&MINISIGN_PREHASHED_SIG_ALG);
        bin1[2..10].copy_from_slice(&self.key_id);
        bin1[10..74].copy_from_slice(&sig_bytes);

        let mut global_msg = Vec::with_capacity(64 + trusted_comment.len());
        global_msg.extend_from_slice(&sig_bytes);
        global_msg.extend_from_slice(trusted_comment.as_bytes());
        let global_sig = self.signing_key.sign(&global_msg);

        Ok(format!(
            "untrusted comment: {untrusted_comment}\n{}\ntrusted comment: {trusted_comment}\n{}\n",
            STANDARD.encode(bin1),
            STANDARD.encode(global_sig.to_bytes()),
        ))
    }
}

/// Builds a [`ManifestPack`] entry by measuring `pack_bytes` size and SHA-256 digest.
pub fn build_manifest_pack(
    name: impl Into<String>,
    language: impl Into<String>,
    url: impl Into<String>,
    pack_bytes: &[u8],
    signature_ref: impl Into<String>,
) -> ManifestPack {
    ManifestPack {
        name: name.into(),
        kind: "lexicon".to_owned(),
        language: language.into(),
        format: format!("{FORMAT_MAJOR}.{FORMAT_MINOR}"),
        url: url.into(),
        size: pack_bytes.len() as u64,
        sha256: sha256_hex(pack_bytes),
        signature: signature_ref.into(),
    }
}

/// Validates and serializes `manifest` to canonical JSON bytes and signs it with `keypair`.
pub fn sign_manifest(
    manifest: &ReleaseManifest,
    keypair: &MinisignKeyPair,
    untrusted_comment: &str,
    trusted_comment: &str,
) -> Result<(Vec<u8>, String), SigningError> {
    let json_bytes = manifest.to_json_vec()?;
    let sig = keypair.sign_bytes(&json_bytes, untrusted_comment, trusted_comment)?;
    Ok((json_bytes, sig))
}

fn check_single_line(field: &str, value: &str) -> Result<(), SigningError> {
    if value.trim().is_empty() || value.bytes().any(|b| matches!(b, b'\n' | b'\r' | 0)) {
        return Err(SigningError::InvalidInput(format!(
            "{field} must be a non-empty single-line string without newlines or NUL bytes"
        )));
    }
    Ok(())
}
