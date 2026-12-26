//! Pinned Kaikki extract filtering, gzip/zstd streaming, config parsing, and SHA-256 checks.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;

use flate2::read::MultiGzDecoder;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Maximum permitted content byte length for a single JSONL record line (16 MiB).
pub const MAX_JSONL_LINE_BYTES: usize = 16 * 1024 * 1024;

/// Pinned zstd compression level used by [`extract_gz_to_zst_streams`].
pub const ZSTD_COMPRESSION_LEVEL: i32 = 3;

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

    /// Extract file SHA-256 digest does not match `extract_sha256` or `extract_content_sha256`.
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
#[serde(deny_unknown_fields)]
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
    /// Expected 64-char lowercase hex SHA-256 digest of the pinned compressed extract file.
    pub extract_sha256: String,
    /// Expected 64-char lowercase hex SHA-256 digest of the uncompressed sorted JSONL stream.
    pub extract_content_sha256: String,
}

/// `[language.<lang>.text]` section: a text whose verses attest word forms.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextConfig {
    /// Display name, for example `Gothic Bible`.
    pub name: String,
    /// Edition the spellings come from.
    pub edition: String,
    /// Address of the digital text.
    pub url: String,
    /// Terms of the digital text, written into the pack as they stand here.
    pub licence: String,
    /// Credit line for the digital text.
    pub attribution: String,
    /// Expected lowercase hex SHA-256 digest of the TEI file.
    pub sha256: String,
    /// Names of the books to read, in the order of the file.
    pub books: Vec<String>,
    /// Number of verses stored for each spelling.
    pub max_verses: usize,
    /// `true` once the holders of the digital text have agreed to its use. A release build stops
    /// without it.
    pub cleared_for_release: bool,
}

/// `[language.<lang>]` section from `config/build.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LanguageConfig {
    /// Alphabet pairing IDs used to generate rune keys for this language.
    pub pairings: Vec<String>,
    /// Optional conditional `(sibling_ending, abbreviated_suffix)` pairs used to expand
    /// `-suffix` Wiktionary forms against sibling full forms in the same inflection cell.
    #[serde(default)]
    pub sibling_suffix_pairs: Vec<[String; 2]>,
    /// Optional sibling full-form endings stripped before appending an abbreviated `-suffix`
    /// Wiktionary form in the same inflection cell.
    #[serde(default)]
    pub sibling_suffix_endings: Vec<String>,
    /// When `true`, assign deterministic 1-based `etymology_number` ordinals to records
    /// sharing the same `(page, pos, "")` key in file order before ID assignment.
    #[serde(default)]
    pub disambiguate_duplicate_keys: bool,
    /// When `true`, records that share even their etymology number get a suffix (`1-2`) in file
    /// order. Without it such records are reported as ambiguous and left out.
    #[serde(default)]
    pub disambiguate_shared_numbers: bool,
    /// When `true`, skip Wiktionary records whose senses are all tagged `"form-of"`.
    #[serde(default)]
    pub skip_form_of: bool,
    /// When `true`, treat entries as attested by their dictionary source.
    #[serde(default)]
    pub dictionary_attested: bool,
    /// When `true`, Wiktionary inflection tables lead over generated Morphology forms (stored with
    /// `FormOrigin::Wiktionary`, with generated forms filling empty slots only when all other
    /// cells agree). Defaults to `dictionary_attested` when omitted so `gem-pro` stays unchanged.
    #[serde(default)]
    pub wiktionary_forms_lead: Option<bool>,
    /// Optional shared rune key family prefix (for example `"younger-futhark"`).
    /// When set, one shared rune key is stored per spelling instead of one per variant.
    #[serde(default)]
    pub shared_rune_key_family: Option<String>,
    /// When `true`, only the default rune spelling of a word or form becomes a rune key, and its
    /// alternative spellings are left to the Alphabet engine at lookup time.
    #[serde(default)]
    pub default_rune_keys_only: bool,
    /// Optional character-to-ASCII replacements for deterministic lemma slugs
    /// (for example `{ "ð" = "d", "ø" = "oe", "œ" = "oe", "ǫ" = "o" }`).
    #[serde(default)]
    pub slug_replacements: BTreeMap<String, String>,
    /// Optional list of Wiktionary head template names carrying noun gender in arg `1`.
    #[serde(default)]
    pub head_templates: Vec<String>,
    /// Optional map from Wiktionary inflection template name to Morphology class ID.
    #[serde(default)]
    pub template_classes: BTreeMap<String, String>,
    /// Optional map from inflection template name to the Morphology classes its tables can have,
    /// in order of preference. An entry gets the first class that generates its whole table, and
    /// none if no class does. `{class}` in a name stands for the template argument `class`.
    #[serde(default)]
    pub table_classes: BTreeMap<String, Vec<String>>,
    /// Optional text whose verses attest word forms.
    #[serde(default)]
    pub text: Option<TextConfig>,
    /// Reader that turns this language's Wiktionary inflection templates and tables into
    /// Morphology classes, overrides, and form rows.
    #[serde(default)]
    pub table_reader: TableReader,
    /// When `true`, the generic `{{head}}` template supplies noun gender in arg `g`.
    #[serde(default)]
    pub head_gender: bool,
    /// When `true`, the `{{inh+}}` and `{{der+}}` etymology templates create links like
    /// `{{inh}}` and `{{der}}`.
    #[serde(default)]
    pub plus_etymology_templates: bool,
    /// When `true`, the `{{etymon}}` template creates links for what a word is inherited, derived
    /// or borrowed from.
    #[serde(default)]
    pub etymon_templates: bool,
    /// When `true`, a link to a word of the related pack that has homographs goes to the homograph
    /// that names this word among its descendants, or else to the one with the meaning that the
    /// link gives.
    #[serde(default)]
    pub link_homographs: bool,
    /// Single-character replacements applied before a lemma or form is spelled by Alphabet
    /// (for example `{ "ā" = "á" }`). Stored text is never changed.
    #[serde(default)]
    pub spelling_replacements: BTreeMap<char, String>,
    /// When `true`, the alternative forms that Wiktionary lists are stored as further spellings
    /// of the headword and found by search.
    #[serde(default)]
    pub wiktionary_spellings: bool,
    /// Word lists in this repository that add words and meanings to the Wiktionary extract.
    #[serde(default)]
    pub word_lists: Vec<ExtraWordList>,
    /// Where the headword of a record comes from.
    #[serde(default)]
    pub headword: HeadwordSource,
    /// When `true`, alternative spellings find their word in a search. A record that is only an
    /// alternative spelling and has no inflection table is then no entry of its own.
    #[serde(default)]
    pub search_spellings: bool,
    /// Optional repo-root-relative path to a source-cited resolutions TOML file.
    #[serde(default)]
    pub resolutions_file: Option<String>,
}

/// One word list from `[[language.<lang>.word_lists]]`, see [`crate::extra_words`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtraWordList {
    /// Path of the JSON Lines file, relative to the root of the data repository.
    pub file: String,
    /// Key of the work in `sources/works.yaml`, for lists transcribed from a book.
    #[serde(default)]
    pub work: Option<String>,
    /// Licence of the work, shown in the pack's source list.
    #[serde(default)]
    pub licence: Option<String>,
}

/// Source of the headword selected by `headword` in `config/<lang>.toml`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HeadwordSource {
    /// The page title.
    #[default]
    Page,
    /// The Latin transliteration, for languages whose page titles are in another script.
    Romanization,
    /// The headword line, which can have length marks that the page title leaves out.
    Canonical,
}

/// Wiktionary table reader selected by `table_reader` in `config/<lang>.toml`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TableReader {
    /// Reads Proto-Germanic (`gem-*`) templates and tables by their Wiktextract tags.
    #[default]
    ProtoGermanic,
    /// Reads Old Norse (`non-*`) templates and tables.
    OldNorse,
    /// Reads Old Frisian (`ofs-*`) templates and tables, verb tables by cell position.
    OldFrisian,
    /// Reads Gothic (`got-*`) templates and tables by their position.
    Gothic,
    /// Reads Old English (`ang-*`) templates and tables.
    OldEnglish,
}

/// `[release]` section from `config/build.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseConfig {
    /// Minimum SDK version compatible with packs produced from this config.
    pub min_sdk: String,
    /// Whether unexplained form differences fail release builds.
    pub fail_on_unexplained_form_differences: bool,
    /// Largest allowed pack size in bytes for this language, when it differs from
    /// [`crate::build::MAX_PACK_BYTES`].
    #[serde(default)]
    pub max_pack_bytes: Option<usize>,
}

/// Top-level `config/build.toml` schema.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildConfig {
    /// Pinned extract source metadata and checksums.
    pub source: SourceConfig,
    /// Per-language configuration keyed by language code.
    pub language: BTreeMap<String, LanguageConfig>,
    /// Release gate configuration.
    pub release: ReleaseConfig,
}

impl BuildConfig {
    /// Parses and validates a `config/build.toml` document from a TOML string.
    pub fn from_toml_str(toml_str: &str) -> Result<Self, ExtractError> {
        let cfg: Self =
            toml::from_str(toml_str).map_err(|err| ExtractError::InvalidConfig(err.to_string()))?;
        validate_lower_hex_sha256("source.extract_sha256", &cfg.source.extract_sha256)?;
        validate_lower_hex_sha256(
            "source.extract_content_sha256",
            &cfg.source.extract_content_sha256,
        )?;
        for (lang, lang_cfg) in &cfg.language {
            validate_language_tag(lang).map_err(ExtractError::InvalidConfig)?;
            if lang_cfg.pairings.is_empty() {
                return Err(ExtractError::InvalidConfig(format!(
                    "language.{lang}.pairings must not be empty"
                )));
            }
            for pair in &lang_cfg.sibling_suffix_pairs {
                if pair[0].is_empty() || pair[1].is_empty() {
                    return Err(ExtractError::InvalidConfig(format!(
                        "language.{lang}.sibling_suffix_pairs entries must be non-empty"
                    )));
                }
            }
            for ending in &lang_cfg.sibling_suffix_endings {
                if ending.is_empty() {
                    return Err(ExtractError::InvalidConfig(format!(
                        "language.{lang}.sibling_suffix_endings entries must be non-empty"
                    )));
                }
            }
        }
        Ok(cfg)
    }

    /// Reads, parses, and validates `config/build.toml` from disk.
    pub fn from_path(path: &Path) -> Result<Self, ExtractError> {
        let content = std::fs::read_to_string(path)?;
        Self::from_toml_str(&content)
    }

    /// Verifies both the transport file SHA-256 (`extract_sha256`) and the
    /// uncompressed JSONL content SHA-256 (`extract_content_sha256`) of `extract_path`.
    pub fn verify_pinned_extract(&self, extract_path: &Path) -> Result<(), ExtractError> {
        verify_file_sha256(extract_path, &self.source.extract_sha256)?;
        let mut reader = open_extract_reader(extract_path)?;
        let content_sha = sha256_reader(&mut reader)?;
        if content_sha != self.source.extract_content_sha256 {
            return Err(ExtractError::HashMismatch {
                expected: self.source.extract_content_sha256.clone(),
                actual: content_sha,
            });
        }
        Ok(())
    }
}

/// Validates a BCP-47-style language tag safe for filesystem path segments (no `/`, `\`, or `..`).
pub fn validate_language_tag(lang: &str) -> Result<(), String> {
    let mut parts = lang.split('-');
    let Some(primary) = parts.next() else {
        return Err("language tag must not be empty".to_owned());
    };
    if !(2..=3).contains(&primary.len()) || !primary.bytes().all(|b| b.is_ascii_lowercase()) {
        return Err(format!(
            "invalid primary language subtag in '{lang}': expected 2-3 lowercase ASCII letters"
        ));
    }
    for subtag in parts {
        if !(2..=8).contains(&subtag.len()) || !subtag.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(format!(
                "invalid subtag '{subtag}' in language tag '{lang}'"
            ));
        }
    }
    Ok(())
}

fn validate_lower_hex_sha256(field: &str, value: &str) -> Result<(), ExtractError> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(ExtractError::InvalidConfig(format!(
            "{field} must be 64 lowercase hex characters"
        )));
    }
    Ok(())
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
    /// Lowercase hex SHA-256 digest of the written `.jsonl.zst` stream.
    pub compressed_sha256_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum EtymSortKey {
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
    let mut saw_any = false;
    let mut hit_newline = false;
    let mut oversized = false;

    loop {
        let available = reader.fill_buf().map_err(LineReadError::Io)?;
        if available.is_empty() {
            break;
        }
        saw_any = true;
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            if !oversized {
                let slice = &available[..pos];
                let content = slice.strip_suffix(b"\r").unwrap_or(slice);
                if buf.len() + content.len() > max_bytes {
                    oversized = true;
                } else {
                    buf.extend_from_slice(content);
                }
            }
            reader.consume(pos + 1);
            hit_newline = true;
            break;
        }

        if !oversized {
            if buf.len() + available.len() > max_bytes + 1 {
                oversized = true;
            } else {
                buf.extend_from_slice(available);
            }
        }
        let len = available.len();
        reader.consume(len);
    }

    if !saw_any {
        return Ok(None);
    }
    if !oversized && hit_newline && buf.ends_with(b"\r") {
        buf.pop();
    }
    if oversized || buf.len() > max_bytes {
        return Err(LineReadError::TooLong);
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
    reader: R,
    writer: W,
    target_lang_code: &str,
) -> Result<ExtractSummary, ExtractError> {
    extract_language_with_cap(reader, writer, target_lang_code, MAX_JSONL_LINE_BYTES)
}

/// Same as [`extract_language`] with an explicit line-length cap (exposed for testing).
#[doc(hidden)]
pub fn extract_language_with_cap<R: BufRead, W: Write>(
    mut reader: R,
    mut writer: W,
    target_lang_code: &str,
    max_line_bytes: usize,
) -> Result<ExtractSummary, ExtractError> {
    let mut total_read = 0usize;
    let mut line_no = 0usize;
    let mut buf = Vec::with_capacity(4096);
    let mut kept: Vec<((String, String, EtymSortKey), String)> = Vec::new();

    loop {
        line_no += 1;
        let line = match read_bounded_line(&mut reader, &mut buf, max_line_bytes) {
            Ok(Some(s)) => s,
            Ok(None) => break,
            Err(LineReadError::Io(err)) => return Err(ExtractError::Io(err)),
            Err(LineReadError::TooLong) => {
                return Err(ExtractError::LineTooLong {
                    line: line_no,
                    max_bytes: max_line_bytes,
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

/// Streams a gzip-compressed raw wiktextract dump stream (`gz_reader`), extracts and sorts
/// records matching `target_lang_code`, and writes zstd-compressed output (`zst_writer`) at
/// [`ZSTD_COMPRESSION_LEVEL`], returning both uncompressed and compressed SHA-256 digests.
pub fn extract_gz_to_zst_streams<R: BufRead, W: Write>(
    gz_reader: R,
    zst_writer: W,
    target_lang_code: &str,
) -> Result<CompressedExtractSummary, ExtractError> {
    let decoder = MultiGzDecoder::new(gz_reader);
    let reader = BufReader::new(decoder);

    let hashing = HashingWriter {
        inner: zst_writer,
        hasher: Sha256::new(),
    };
    let mut encoder = zstd::stream::write::Encoder::new(hashing, ZSTD_COMPRESSION_LEVEL)?;
    let extract = extract_language(reader, &mut encoder, target_lang_code)?;
    let mut hashing = encoder.finish()?;
    hashing.flush()?;

    Ok(CompressedExtractSummary {
        extract,
        compressed_sha256_hex: hex_lower(&hashing.hasher.finalize()),
    })
}

/// Streams a gzip-compressed raw wiktextract dump file (`gz_path`) into a sibling temporary
/// file, atomically renaming to `zst_path` on success and removing the temporary file on error.
pub fn extract_gz_to_zst(
    gz_path: &Path,
    zst_path: &Path,
    target_lang_code: &str,
) -> Result<CompressedExtractSummary, ExtractError> {
    let gz_file = File::open(gz_path)?;
    let gz_reader = BufReader::new(gz_file);

    let file_name = zst_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("extract.jsonl.zst");
    let tmp_path = zst_path.with_file_name(format!(".{file_name}.tmp.{}", std::process::id()));

    let res = (|| {
        let out_file = File::create(&tmp_path)?;
        let summary = extract_gz_to_zst_streams(gz_reader, out_file, target_lang_code)?;
        std::fs::rename(&tmp_path, zst_path)?;
        Ok(summary)
    })();

    if res.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    res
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
    sha256_reader(&mut reader)
}

pub(crate) fn sha256_reader<R: Read>(reader: &mut R) -> Result<String, ExtractError> {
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
