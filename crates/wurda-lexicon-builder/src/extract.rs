//! Pinned Kaikki extract filtering, gzip/zstd streaming, config parsing, and SHA-256 checks.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;

use flate2::read::MultiGzDecoder;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Maximum permitted byte length for a single JSONL record line (16 MiB).
pub const MAX_JSONL_LINE_BYTES: usize = 16 * 1024 * 1024;

/// Errors returned during extract filtering, config loading, or checksum verification.
#[derive(Debug, Error)]
pub enum ExtractError {
    /// Underlying filesystem I/O failure.
    #[error("extract I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// A JSONL input line exceeded [`MAX_JSONL_LINE_BYTES`].
    #[error("JSONL line {line} exceeds maximum size of {max_bytes} bytes")]
    LineTooLong {
        /// One-based line number in the input stream.
        line: usize,
        /// Configured line cap in bytes.
        max_bytes: usize,
    },

    /// A JSONL input line contained invalid UTF-8 bytes.
    #[error("invalid UTF-8 on JSONL line {line}")]
    InvalidUtf8 {
        /// One-based line number in the input stream.
        line: usize,
    },

    /// Malformed JSON line in the source dump.
    #[error("invalid JSONL record on line {line}: {reason}")]
    InvalidJson {
        /// One-based line number in the input stream.
        line: usize,
        /// Deserialization failure detail.
        reason: String,
    },

    /// Invalid TOML builder configuration.
    #[error("invalid build config TOML: {0}")]
    InvalidConfig(String),

    /// Extract file SHA-256 digest does not match the pinned configuration (`extract_hash`).
    #[error("extract SHA-256 mismatch: expected {expected}, got {actual}")]
    HashMismatch {
        /// Expected lowercase hex SHA-256 digest from config.
        expected: String,
        /// Actual computed lowercase hex SHA-256 digest.
        actual: String,
    },
}

/// `[source]` section from `config/build.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SourceConfig {
    /// Human-readable upstream source name.
    pub name: String,
    /// Wiktionary dump date (`YYYY-MM-DD`).
    pub dump_date: String,
    /// Date the extract was produced (`YYYY-MM-DD`).
    pub extracted: String,
    /// Wiktextract git commit hash.
    pub wiktextract_commit: String,
    /// Extract filename (for example `"gem-pro-2026-10-01.jsonl.zst"`).
    pub extract: String,
    /// Expected lowercase hex SHA-256 digest of the pinned extract file.
    pub extract_sha256: String,
}

/// `[language.<lang>]` section from `config/build.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LanguageConfig {
    /// Alphabet pairing IDs used to generate rune keys for this language.
    pub pairings: Vec<String>,
}

/// `[release]` section from `config/build.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ReleaseConfig {
    /// Minimum SDK version compatible with packs produced from this config.
    pub min_sdk: String,
    /// Whether unexplained form differences fail release builds.
    pub fail_on_unexplained_form_differences: bool,
}

/// Top-level `config/build.toml` schema.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BuildConfig {
    /// Pinned extract source metadata and checksum.
    pub source: SourceConfig,
    /// Per-language configuration keyed by language code.
    pub language: BTreeMap<String, LanguageConfig>,
    /// Release gate configuration.
    pub release: ReleaseConfig,
}

impl BuildConfig {
    /// Parses a `config/build.toml` document from a TOML string.
    pub fn from_toml_str(toml_str: &str) -> Result<Self, ExtractError> {
        toml::from_str(toml_str).map_err(|err| ExtractError::InvalidConfig(err.to_string()))
    }

    /// Reads and parses `config/build.toml` from disk.
    pub fn from_path(path: &Path) -> Result<Self, ExtractError> {
        let content = std::fs::read_to_string(path)?;
        Self::from_toml_str(&content)
    }
}

/// Summary of an extract operation over a raw wiktextract JSONL stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractSummary {
    /// Total non-empty lines read from the raw dump stream.
    pub total_read: usize,
    /// Number of records matching the target `lang_code`.
    pub matched_records: usize,
    /// Lowercase hex SHA-256 digest of the sorted uncompressed JSONL bytes.
    pub sha256_hex: String,
}

/// Output summary when streaming `.jsonl.gz` to a compressed `.jsonl.zst` extract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressedExtractSummary {
    /// Uncompressed JSONL line counts and SHA-256 digest.
    pub extract: ExtractSummary,
    /// Lowercase hex SHA-256 digest of the written `.jsonl.zst` file.
    pub compressed_sha256_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum EtymSortKey {
    Absent,
    Num(u64),
    Text(String),
}

#[derive(Deserialize)]
struct ExtractSortFields {
    #[serde(default)]
    lang_code: Option<String>,
    #[serde(default)]
    word: Option<String>,
    #[serde(default)]
    pos: Option<String>,
    #[serde(default)]
    original_title: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_etym_sort_key")]
    etymology_number: Option<EtymSortKey>,
}

fn deserialize_opt_etym_sort_key<'de, D>(deserializer: D) -> Result<Option<EtymSortKey>, D::Error>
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
        StrOrNum::Num(n) => EtymSortKey::Num(n),
        StrOrNum::Str(s) => {
            let trimmed = s.trim();
            if let Ok(n) = trimmed.parse::<u64>() {
                EtymSortKey::Num(n)
            } else {
                EtymSortKey::Text(trimmed.to_owned())
            }
        }
    }))
}

pub(crate) enum LineReadError {
    Io(std::io::Error),
    TooLong,
    InvalidUtf8,
}

pub(crate) fn read_bounded_line<'a, R: BufRead>(
    reader: &mut R,
    buf: &'a mut Vec<u8>,
    max_bytes: usize,
) -> Result<Option<&'a str>, LineReadError> {
    buf.clear();
    let n = reader
        .take((max_bytes + 1) as u64)
        .read_until(b'\n', buf)
        .map_err(LineReadError::Io)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > max_bytes {
        // Drain remainder of oversized line up to newline so caller can continue if desired.
        if !buf.ends_with(b"\n") {
            let mut discard = Vec::new();
            let _ = reader.read_until(b'\n', &mut discard);
        }
        return Err(LineReadError::TooLong);
    }
    if buf.ends_with(b"\n") {
        buf.pop();
    }
    if buf.ends_with(b"\r") {
        buf.pop();
    }
    std::str::from_utf8(buf)
        .map(Some)
        .map_err(|_| LineReadError::InvalidUtf8)
}

/// Filters a raw wiktextract JSONL stream to `target_lang_code`, sorts records
/// deterministically by `(page_title, pos, etymology_number, raw_line)`, writes
/// the resulting JSONL lines to `writer`, and returns counts plus the SHA-256 hex digest.
///
/// Non-entry lines (such as `{"title":...,"redirect":...}` or pages lacking `lang_code`)
/// are skipped cleanly; malformed non-JSON, non-UTF-8, or oversized lines fail with
/// a line-numbered [`ExtractError`].
pub fn extract_language<R: BufRead, W: Write>(
    mut reader: R,
    mut writer: W,
    target_lang_code: &str,
) -> Result<ExtractSummary, ExtractError> {
    let mut total_read = 0usize;
    let mut line_no = 0usize;
    let mut buf = Vec::with_capacity(4096);
    let mut kept: Vec<((String, String, EtymSortKey), String)> = Vec::new();

    loop {
        line_no += 1;
        let line = match read_bounded_line(&mut reader, &mut buf, MAX_JSONL_LINE_BYTES) {
            Ok(Some(s)) => s,
            Ok(None) => break,
            Err(LineReadError::Io(err)) => return Err(ExtractError::Io(err)),
            Err(LineReadError::TooLong) => {
                return Err(ExtractError::LineTooLong {
                    line: line_no,
                    max_bytes: MAX_JSONL_LINE_BYTES,
                });
            }
            Err(LineReadError::InvalidUtf8) => {
                return Err(ExtractError::InvalidUtf8 { line: line_no });
            }
        };

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        total_read += 1;

        let fields: ExtractSortFields =
            serde_json::from_str(trimmed).map_err(|err| ExtractError::InvalidJson {
                line: line_no,
                reason: err.to_string(),
            })?;
        if fields.lang_code.as_deref() != Some(target_lang_code) {
            continue;
        }

        let page = fields
            .original_title
            .filter(|s| !s.is_empty())
            .or(fields.word)
            .unwrap_or_default();
        let pos = fields.pos.unwrap_or_default();
        let etym_key = fields.etymology_number.unwrap_or(EtymSortKey::Absent);
        kept.push(((page, pos, etym_key), trimmed.to_owned()));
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

struct HashingWriter<W> {
    inner: W,
    hasher: Sha256,
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Streams a gzip-compressed raw wiktextract dump (`gz_path`), extracts and sorts
/// records matching `target_lang_code`, and writes a zstd-compressed extract (`zst_path`),
/// returning both uncompressed and compressed SHA-256 digests.
pub fn extract_gz_to_zst(
    gz_path: &Path,
    zst_path: &Path,
    target_lang_code: &str,
) -> Result<CompressedExtractSummary, ExtractError> {
    let gz_file = File::open(gz_path)?;
    let decoder = MultiGzDecoder::new(BufReader::new(gz_file));
    let reader = BufReader::new(decoder);

    let out_file = File::create(zst_path)?;
    let hashing = HashingWriter {
        inner: out_file,
        hasher: Sha256::new(),
    };
    let mut encoder = zstd::stream::write::Encoder::new(hashing, 3)?;
    let extract = extract_language(reader, &mut encoder, target_lang_code)?;
    let mut hashing = encoder.finish()?;
    hashing.flush()?;

    Ok(CompressedExtractSummary {
        extract,
        compressed_sha256_hex: hex_lower(&hashing.hasher.finalize()),
    })
}

/// Opens a pinned `.jsonl` or `.jsonl.zst` extract file as a buffered reader.
pub fn open_extract_reader(path: &Path) -> Result<Box<dyn BufRead>, ExtractError> {
    let file = File::open(path)?;
    if path.extension().and_then(|e| e.to_str()) == Some("zst") {
        let decoder = zstd::stream::read::Decoder::new(BufReader::new(file))?;
        Ok(Box::new(BufReader::new(decoder)))
    } else {
        Ok(Box::new(BufReader::new(file)))
    }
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
