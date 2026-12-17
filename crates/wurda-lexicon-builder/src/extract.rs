//! Pinned Kaikki JSONL extract filtering, deterministic sorting, and SHA-256 verification.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;

use serde::Deserialize;
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Errors returned during extract filtering or checksum verification.
#[derive(Debug, Error)]
pub enum ExtractError {
    /// Underlying filesystem I/O failure.
    #[error("extract I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Malformed JSON line in the source dump.
    #[error("invalid JSONL record on line {line}: {reason}")]
    InvalidJson {
        /// One-based line number in the input stream.
        line: usize,
        /// Deserialization failure detail.
        reason: String,
    },

    /// Extract file SHA-256 digest does not match the pinned configuration (`extract_hash`).
    #[error("extract SHA-256 mismatch: expected {expected}, got {actual}")]
    HashMismatch {
        /// Expected lowercase hex SHA-256 digest from config.
        expected: String,
        /// Actual computed lowercase hex SHA-256 digest.
        actual: String,
    },
}

/// Summary of an extract operation over a raw wiktextract JSONL stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractSummary {
    /// Total non-empty lines read from the raw dump stream.
    pub total_read: usize,
    /// Number of records matching the target `lang_code`.
    pub matched_records: usize,
    /// Lowercase hex SHA-256 digest of the sorted extract bytes written.
    pub sha256_hex: String,
}

#[derive(Deserialize)]
struct ExtractSortFields {
    lang_code: String,
    word: String,
    pos: String,
    original_title: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_string_or_u64")]
    etymology_number: Option<String>,
}

fn deserialize_opt_string_or_u64<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StrOrNum {
        Str(String),
        Num(u64),
    }

    let opt = Option::<StrOrNum>::deserialize(deserializer)?;
    Ok(opt.map(|v| match v {
        StrOrNum::Str(s) => s,
        StrOrNum::Num(n) => n.to_string(),
    }))
}

/// Filters a raw wiktextract JSONL stream to `target_lang_code`, sorts records
/// deterministically by `(page_title, pos, etymology_number)`, writes the
/// resulting JSONL lines to `writer`, and returns counts plus the SHA-256 hex digest.
pub fn extract_language<R: BufRead, W: Write>(
    reader: R,
    mut writer: W,
    target_lang_code: &str,
) -> Result<ExtractSummary, ExtractError> {
    let mut total_read = 0usize;
    let mut kept: Vec<((String, String, String), String)> = Vec::new();

    for (idx, line_res) in reader.lines().enumerate() {
        let raw = line_res?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        total_read += 1;

        let fields: ExtractSortFields =
            serde_json::from_str(trimmed).map_err(|err| ExtractError::InvalidJson {
                line: idx + 1,
                reason: err.to_string(),
            })?;
        if fields.lang_code != target_lang_code {
            continue;
        }
        let page = fields.original_title.unwrap_or(fields.word);
        let etym_num = fields.etymology_number.unwrap_or_default();
        kept.push(((page, fields.pos, etym_num), trimmed.to_owned()));
    }

    kept.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let mut hasher = Sha256::new();
    for (_, line) in &kept {
        writer.write_all(line.as_bytes())?;
        writer.write_all(b"\n")?;
        hasher.update(line.as_bytes());
        hasher.update(b"\n");
    }
    writer.flush()?;

    Ok(ExtractSummary {
        total_read,
        matched_records: kept.len(),
        sha256_hex: hex_lower(&hasher.finalize()),
    })
}

/// Computes the lowercase hex SHA-256 digest of a file on disk.
pub fn sha256_file(path: &Path) -> Result<String, ExtractError> {
    let file = File::open(path)?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

/// Verifies that `path` matches `expected_hex` (case-insensitive SHA-256 hex digest).
pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<String, ExtractError> {
    let actual = sha256_file(path)?;
    if !actual.eq_ignore_ascii_case(expected_hex.trim()) {
        return Err(ExtractError::HashMismatch {
            expected: expected_hex.trim().to_ascii_lowercase(),
            actual,
        });
    }
    Ok(actual)
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}
