//! Deterministic permanent entry ID assignment and persistent ID map (`ids/<lang>.tsv`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;
use wurda_lexicon::{RedirectRecord, RedirectTarget};

use crate::extract::EtymSortKey;
use crate::import::{ImportKey, ImportedEntry};
use crate::pack_writer::EntryInput;

/// Exact TSV header line required at line 1 of an ID map file.
pub const ID_MAP_HEADER: &str = "id\tlemma\tpos\tpage\tetymology_number\tstate\tdate";

const EXPECTED_COLUMNS: usize = 7;

/// Errors returned while loading, validating, modifying, or assigning stable IDs.
#[derive(Debug, Error)]
pub enum IdError {
    /// Filesystem I/O failure while reading or writing an ID map.
    #[error("ID map I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Malformed TSV header, column count, state string, or blank line.
    #[error("invalid ID map TSV at line {line}: {reason}")]
    InvalidTsv {
        /// One-based line number where parsing failed.
        line: usize,
        /// Human-readable validation reason.
        reason: String,
    },

    /// Entry ID does not match `<lang>/<slug>-<n>`.
    #[error("invalid entry ID '{id}': {reason}")]
    InvalidId {
        /// Offending identifier string.
        id: String,
        /// Human-readable format error.
        reason: String,
    },

    /// Language code is invalid for `<lang>/<slug>-<n>`.
    #[error("invalid language code for entry IDs: '{0}'")]
    InvalidLang(String),

    /// Two rows in an ID map share the same entry identifier.
    #[error("duplicate entry ID in ID map: '{0}'")]
    DuplicateId(String),

    /// Attempted to reuse or assign an identifier that was previously retired.
    #[error("cannot reuse retired entry ID: '{0}'")]
    RetiredIdReused(String),

    /// Entry ID referenced by a move, merge, or retirement does not exist.
    #[error("unknown entry ID: '{0}'")]
    UnknownId(String),

    /// Entry ID is not in the `active` state required for an update.
    #[error("entry ID '{id}' is {state}, expected active")]
    NotActive {
        /// Offending identifier.
        id: String,
        /// Current state string.
        state: String,
    },

    /// Entry redirects directly to itself.
    #[error("entry ID '{0}' cannot redirect to itself")]
    SelfRedirect(String),

    /// Redirect points to an identifier missing from the ID map.
    #[error("redirect from '{from}' points to unknown ID '{target}'")]
    UnknownRedirectTarget {
        /// Redirecting ID.
        from: String,
        /// Missing target ID.
        target: String,
    },

    /// Redirect chain resolves to a retired ID instead of an active entry.
    #[error("redirect from '{from}' resolves to retired ID '{target}'")]
    RedirectToRetired {
        /// Redirecting ID.
        from: String,
        /// Retired target ID.
        target: String,
    },

    /// Redirect chain contains a cycle.
    #[error("redirect cycle detected starting at '{0}'")]
    RedirectCycle(String),

    /// Redirect target cannot be retired while other entries redirect to it.
    #[error("cannot retire '{target}' while '{from}' redirects to it")]
    HasIncomingRedirect {
        /// Target ID being retired.
        target: String,
        /// Existing redirecting ID.
        from: String,
    },

    /// TSV field contains a tab, newline, carriage return, or NUL byte.
    #[error("TSV field '{field}' contains forbidden control character: '{value}'")]
    FieldControlChar {
        /// Column name.
        field: &'static str,
        /// Offending cell value.
        value: String,
    },

    /// Date string does not match `YYYY-MM-DD`.
    #[error("invalid ISO-8601 date '{0}', expected YYYY-MM-DD")]
    InvalidDate(String),
}

/// Lifecycle state of an entry identifier in `ids/<lang>.tsv`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum IdState {
    /// Entry is active in the current edition.
    Active,
    /// Historical ID merged or redirected to another permanent ID.
    Redirect(String),
    /// Entry was permanently retired without replacement.
    Retired,
}

impl fmt::Display for IdState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Active => f.write_str("active"),
            Self::Redirect(target) => write!(f, "redirect:{target}"),
            Self::Retired => f.write_str("retired"),
        }
    }
}

/// Single row in a persistent `ids/<lang>.tsv` ID map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdMapEntry {
    /// Permanent entry identifier (`<lang>/<slug>-<n>`).
    pub id: String,
    /// Lemma string recorded when the ID was assigned or last updated.
    pub lemma: String,
    /// Raw Wiktextract part of speech matching `ImportKey::pos`.
    pub pos: String,
    /// Wiktionary page title matching `ImportKey::page`.
    pub page: String,
    /// Etymology number within the Wiktionary page (empty string when absent).
    pub etymology_number: String,
    /// Current lifecycle state (`active`, `redirect:<id>`, or `retired`).
    pub state: IdState,
    /// ISO-8601 date (`YYYY-MM-DD`) of initial assignment or last state change.
    pub date: String,
}

impl IdMapEntry {
    /// Returns the matching `(page, pos, etymology_number)` key for this row.
    pub fn import_key(&self) -> ImportKey {
        ImportKey {
            page: self.page.clone(),
            pos: self.pos.clone(),
            etymology_number: self.etymology_number.clone(),
        }
    }
}

/// Outcome report returned by [`IdMap::assign_ids`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IdAssignmentReport {
    /// Total imported entries that received an ID in `entry.id`.
    pub assigned: usize,
    /// Number of imported entries matched to existing active IDs.
    pub matched: usize,
    /// Sorted list of new entry IDs created during this run.
    pub newly_created: Vec<String>,
    /// Existing active rows in the target language that matched no imported record.
    pub unmatched: Vec<IdMapEntry>,
    /// Keys appearing more than once in the imported batch `(key, count)`.
    pub duplicate_keys: Vec<(ImportKey, usize)>,
    /// Keys whose existing active row count differed from the imported batch count.
    pub ambiguous_keys: Vec<ImportKey>,
}

/// Parsed components of a valid `<lang>/<slug>-<n>` identifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedId<'a> {
    /// Language prefix (for example `"gem-pro"`).
    pub lang: &'a str,
    /// ASCII-safe normalized slug (for example `"hildiz"`).
    pub slug: &'a str,
    /// Positive one-based collision counter (`>= 1`).
    pub number: u32,
}

/// Persistent entry ID map stored at `ids/<lang>.tsv`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IdMap {
    entries: BTreeMap<String, IdMapEntry>,
}

impl IdMap {
    /// Creates an empty ID map.
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses and validates an ID map from TSV text.
    pub fn from_tsv_str(input: &str) -> Result<Self, IdError> {
        let mut lines = input.lines();
        let header = lines.next().ok_or_else(|| IdError::InvalidTsv {
            line: 1,
            reason: format!("missing TSV header line '{ID_MAP_HEADER}'"),
        })?;
        if header.trim_end_matches('\r') != ID_MAP_HEADER {
            return Err(IdError::InvalidTsv {
                line: 1,
                reason: format!("unexpected header '{header}', expected '{ID_MAP_HEADER}'"),
            });
        }

        let mut entries = BTreeMap::new();
        for (idx, raw_line) in lines.enumerate() {
            let line_no = idx + 2;
            let line = raw_line.trim_end_matches('\r');
            if line.is_empty() {
                return Err(IdError::InvalidTsv {
                    line: line_no,
                    reason: "unexpected empty line in TSV".to_owned(),
                });
            }

            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() != EXPECTED_COLUMNS {
                return Err(IdError::InvalidTsv {
                    line: line_no,
                    reason: format!("expected {EXPECTED_COLUMNS} columns, found {}", cols.len()),
                });
            }

            let id = cols[0];
            parse_entry_id(id)?;
            if entries.contains_key(id) {
                return Err(IdError::DuplicateId(id.to_owned()));
            }

            let state = parse_id_state(cols[5], line_no)?;
            validate_iso_date(cols[6])?;

            let entry = IdMapEntry {
                id: id.to_owned(),
                lemma: cols[1].to_owned(),
                pos: cols[2].to_owned(),
                page: cols[3].to_owned(),
                etymology_number: cols[4].to_owned(),
                state,
                date: cols[6].to_owned(),
            };
            validate_row_fields(&entry)?;
            entries.insert(entry.id.clone(), entry);
        }

        let map = Self { entries };
        map.validate_redirects()?;
        Ok(map)
    }

    /// Loads and validates an ID map from disk.
    pub fn from_path(path: &Path) -> Result<Self, IdError> {
        let text = fs::read_to_string(path)?;
        Self::from_tsv_str(&text)
    }

    /// Serializes the ID map deterministically, sorted by `id`.
    pub fn to_tsv_string(&self) -> String {
        let mut out = String::from(ID_MAP_HEADER);
        out.push('\n');
        for row in self.entries.values() {
            out.push_str(&row.id);
            out.push('\t');
            out.push_str(&row.lemma);
            out.push('\t');
            out.push_str(&row.pos);
            out.push('\t');
            out.push_str(&row.page);
            out.push('\t');
            out.push_str(&row.etymology_number);
            out.push('\t');
            out.push_str(&row.state.to_string());
            out.push('\t');
            out.push_str(&row.date);
            out.push('\n');
        }
        out
    }

    /// Atomically writes the TSV ID map to `path` via a sibling temporary file.
    pub fn write_path(&self, path: &Path) -> Result<(), IdError> {
        self.validate_redirects()?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }

        let tmp_path = temp_sibling_path(path);
        let content = self.to_tsv_string();
        if let Err(err) = fs::write(&tmp_path, content.as_bytes()) {
            let _ = fs::remove_file(&tmp_path);
            return Err(IdError::Io(err));
        }
        if let Err(err) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(IdError::Io(err));
        }
        Ok(())
    }

    /// Returns the number of rows in the ID map (active, redirected, and retired).
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when the ID map contains no rows.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Looks up a row by its permanent entry ID.
    pub fn get(&self, id: &str) -> Option<&IdMapEntry> {
        self.entries.get(id)
    }

    /// Returns all rows keyed by permanent entry ID.
    pub fn entries(&self) -> &BTreeMap<String, IdMapEntry> {
        &self.entries
    }

    /// Resolves `id` across redirect chains, returning `None` if retired.
    pub fn resolve_id<'a>(&'a self, id: &'a str) -> Result<Option<&'a str>, IdError> {
        let mut current = id;
        let mut visited = BTreeSet::new();
        loop {
            let row = self
                .entries
                .get(current)
                .ok_or_else(|| IdError::UnknownId(current.to_owned()))?;
            match &row.state {
                IdState::Active => return Ok(Some(row.id.as_str())),
                IdState::Retired => return Ok(None),
                IdState::Redirect(target) => {
                    if !visited.insert(current) {
                        return Err(IdError::RedirectCycle(id.to_owned()));
                    }
                    if target == current {
                        return Err(IdError::SelfRedirect(current.to_owned()));
                    }
                    current = target.as_str();
                }
            }
        }
    }

    /// Exports all redirects and retirements in [`RedirectRecord`] order for pack writing.
    pub fn redirects(&self) -> Vec<RedirectRecord> {
        self.entries
            .values()
            .filter_map(|row| match &row.state {
                IdState::Active => None,
                IdState::Redirect(target) => Some(RedirectRecord {
                    old_id: row.id.clone(),
                    target: RedirectTarget::Redirect(target.clone()),
                }),
                IdState::Retired => Some(RedirectRecord {
                    old_id: row.id.clone(),
                    target: RedirectTarget::Retired,
                }),
            })
            .collect()
    }

    /// Assigns permanent IDs to `imported` entries for `lang`, updating the map in place.
    ///
    /// Existing active rows in `lang` are matched by `(page, pos, etymology_number)`.
    /// New entries are ordered deterministically by `(page, pos, etymology_number)`
    /// regardless of slice order and assigned `<lang>/<slug>-<n>` using one above the
    /// highest `n` ever recorded (including retired and redirected rows).
    pub fn assign_ids(
        &mut self,
        imported: &mut [ImportedEntry],
        lang: &str,
        date: &str,
    ) -> Result<IdAssignmentReport, IdError> {
        validate_lang(lang)?;
        validate_iso_date(date)?;
        self.validate_redirects()?;

        let mut max_n: BTreeMap<String, u32> = BTreeMap::new();
        let mut active_by_key: BTreeMap<ImportKey, Vec<String>> = BTreeMap::new();

        for row in self.entries.values() {
            let parsed = parse_entry_id(&row.id)?;
            if parsed.lang == lang {
                let prefix = format!("{}/{}", parsed.lang, parsed.slug);
                let entry_max = max_n.entry(prefix).or_insert(0);
                if parsed.number > *entry_max {
                    *entry_max = parsed.number;
                }
                if row.state == IdState::Active {
                    active_by_key
                        .entry(row.import_key())
                        .or_default()
                        .push(row.id.clone());
                }
            }
        }

        let mut incoming_by_key: BTreeMap<ImportKey, Vec<usize>> = BTreeMap::new();
        for (idx, item) in imported.iter().enumerate() {
            check_tsv_field("lemma", &item.entry.lemma)?;
            check_tsv_field("pos", &item.key.pos)?;
            check_tsv_field("page", &item.key.page)?;
            check_tsv_field("etymology_number", &item.key.etymology_number)?;
            incoming_by_key
                .entry(item.key.clone())
                .or_default()
                .push(idx);
        }

        let mut report = IdAssignmentReport::default();
        let mut new_indices: Vec<usize> = Vec::new();
        let mut unmatched_ids: BTreeSet<String> =
            active_by_key.values().flatten().cloned().collect();

        for (key, mut idxs) in incoming_by_key {
            if idxs.len() > 1 {
                report.duplicate_keys.push((key.clone(), idxs.len()));
                idxs.sort_by(|&a, &b| compare_tie_entries(&imported[a].entry, &imported[b].entry));
            }

            if let Some(existing_ids) = active_by_key.get(&key) {
                if existing_ids.len() == idxs.len() {
                    for (idx, existing_id) in idxs.into_iter().zip(existing_ids.iter()) {
                        imported[idx].entry.id = existing_id.clone();
                        unmatched_ids.remove(existing_id);
                        report.matched += 1;
                        report.assigned += 1;
                    }
                } else {
                    report.ambiguous_keys.push(key);
                }
            } else {
                new_indices.extend(idxs);
            }
        }

        for id in unmatched_ids {
            if let Some(row) = self.entries.get(&id) {
                report.unmatched.push(row.clone());
            }
        }

        new_indices.sort_by(|&a, &b| compare_new_entries(&imported[a], &imported[b]));

        for idx in new_indices {
            let slug = lemma_slug(&imported[idx].entry.lemma);
            let prefix = format!("{lang}/{slug}");
            let next_n = max_n.get(&prefix).copied().unwrap_or(0) + 1;
            max_n.insert(prefix.clone(), next_n);

            let new_id = format!("{prefix}-{next_n}");
            if let Some(existing) = self.entries.get(&new_id) {
                return Err(match existing.state {
                    IdState::Retired => IdError::RetiredIdReused(new_id),
                    _ => IdError::DuplicateId(new_id),
                });
            }

            let row = IdMapEntry {
                id: new_id.clone(),
                lemma: imported[idx].entry.lemma.clone(),
                pos: imported[idx].key.pos.clone(),
                page: imported[idx].key.page.clone(),
                etymology_number: imported[idx].key.etymology_number.clone(),
                state: IdState::Active,
                date: date.to_owned(),
            };
            self.entries.insert(new_id.clone(), row);
            imported[idx].entry.id = new_id.clone();
            report.newly_created.push(new_id);
            report.assigned += 1;
        }

        Ok(report)
    }

    /// Updates an active entry's Wiktionary page, part of speech, or etymology number
    /// after an upstream rename or split (`entry.move`), preserving its permanent ID.
    pub fn move_entry(
        &mut self,
        id: &str,
        new_page: &str,
        new_pos: Option<&str>,
        new_etymology_number: Option<&str>,
        date: &str,
    ) -> Result<(), IdError> {
        validate_iso_date(date)?;
        check_tsv_field("page", new_page)?;
        if let Some(pos) = new_pos {
            check_tsv_field("pos", pos)?;
        }
        if let Some(etym) = new_etymology_number {
            check_tsv_field("etymology_number", etym)?;
        }

        let row = self
            .entries
            .get_mut(id)
            .ok_or_else(|| IdError::UnknownId(id.to_owned()))?;
        if row.state != IdState::Active {
            return Err(IdError::NotActive {
                id: id.to_owned(),
                state: row.state.to_string(),
            });
        }

        row.page = new_page.to_owned();
        if let Some(pos) = new_pos {
            row.pos = pos.to_owned();
        }
        if let Some(etym) = new_etymology_number {
            row.etymology_number = etym.to_owned();
        }
        row.date = date.to_owned();
        Ok(())
    }

    /// Marks `old_id` as redirected to `target_id` (for Wiktionary page merges),
    /// validating that no cycle or redirect-to-retired is introduced.
    pub fn merge_or_redirect(
        &mut self,
        old_id: &str,
        target_id: &str,
        date: &str,
    ) -> Result<(), IdError> {
        validate_iso_date(date)?;
        parse_entry_id(target_id)?;
        if old_id == target_id {
            return Err(IdError::SelfRedirect(old_id.to_owned()));
        }

        let old_state = self
            .entries
            .get(old_id)
            .ok_or_else(|| IdError::UnknownId(old_id.to_owned()))?
            .state
            .clone();
        if old_state == IdState::Retired {
            return Err(IdError::RetiredIdReused(old_id.to_owned()));
        }
        if !self.entries.contains_key(target_id) {
            return Err(IdError::UnknownRedirectTarget {
                from: old_id.to_owned(),
                target: target_id.to_owned(),
            });
        }

        if let Some(row) = self.entries.get_mut(old_id) {
            row.state = IdState::Redirect(target_id.to_owned());
            row.date = date.to_owned();
        }

        if let Err(err) = self.validate_redirects() {
            if let Some(row) = self.entries.get_mut(old_id) {
                row.state = old_state;
            }
            return Err(err);
        }
        Ok(())
    }

    /// Permanently retires `id` (never to be reused), failing if another entry redirects to it.
    pub fn retire(&mut self, id: &str, date: &str) -> Result<(), IdError> {
        validate_iso_date(date)?;
        if !self.entries.contains_key(id) {
            return Err(IdError::UnknownId(id.to_owned()));
        }

        for row in self.entries.values() {
            if let IdState::Redirect(target) = &row.state
                && target == id
            {
                return Err(IdError::HasIncomingRedirect {
                    target: id.to_owned(),
                    from: row.id.clone(),
                });
            }
        }

        if let Some(row) = self.entries.get_mut(id) {
            row.state = IdState::Retired;
            row.date = date.to_owned();
        }
        Ok(())
    }

    fn validate_redirects(&self) -> Result<(), IdError> {
        for (id, row) in &self.entries {
            if let IdState::Redirect(target) = &row.state {
                if target == id {
                    return Err(IdError::SelfRedirect(id.clone()));
                }
                let mut current = target.as_str();
                let mut visited = BTreeSet::new();
                visited.insert(id.as_str());
                loop {
                    if !visited.insert(current) {
                        return Err(IdError::RedirectCycle(id.clone()));
                    }
                    let next = self.entries.get(current).ok_or_else(|| {
                        IdError::UnknownRedirectTarget {
                            from: id.clone(),
                            target: current.to_owned(),
                        }
                    })?;
                    match &next.state {
                        IdState::Active => break,
                        IdState::Retired => {
                            return Err(IdError::RedirectToRetired {
                                from: id.clone(),
                                target: current.to_owned(),
                            });
                        }
                        IdState::Redirect(hop) => {
                            current = hop.as_str();
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

/// Normalizes a lemma to its ASCII-safe URL slug according to `docs/spec.md`.
///
/// Decomposes via NFD, removes combining marks, transliterates `þ` to `th`, `ƕ` to `hw`,
/// and `æ` to `ae`, lowercases, maps non-`[a-z0-9]` characters to `-`, collapses
/// consecutive hyphens, and trims leading/trailing hyphens.
pub fn lemma_slug(lemma: &str) -> String {
    let mut slug = String::with_capacity(lemma.len());
    let mut pending_hyphen = false;

    for ch in lemma.nfd() {
        if is_combining_mark(ch) {
            continue;
        }
        match ch {
            'þ' | 'Þ' => {
                push_segment(&mut slug, &mut pending_hyphen, "th");
            }
            'ƕ' | 'Ƕ' => {
                push_segment(&mut slug, &mut pending_hyphen, "hw");
            }
            'æ' | 'Æ' => {
                push_segment(&mut slug, &mut pending_hyphen, "ae");
            }
            other => {
                for lower in other.to_lowercase() {
                    if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
                        if pending_hyphen && !slug.is_empty() {
                            slug.push('-');
                        }
                        pending_hyphen = false;
                        slug.push(lower);
                    } else if !slug.is_empty() {
                        pending_hyphen = true;
                    }
                }
            }
        }
    }

    if slug.is_empty() {
        slug.push_str("entry");
    }
    slug
}

fn push_segment(slug: &mut String, pending_hyphen: &mut bool, seg: &str) {
    if *pending_hyphen && !slug.is_empty() {
        slug.push('-');
    }
    *pending_hyphen = false;
    slug.push_str(seg);
}

/// Validates and parses `<lang>/<slug>-<n>`.
pub fn parse_entry_id(id: &str) -> Result<ParsedId<'_>, IdError> {
    let (lang, rest) = id.split_once('/').ok_or_else(|| IdError::InvalidId {
        id: id.to_owned(),
        reason: "missing '/' separator".to_owned(),
    })?;
    if rest.contains('/') {
        return Err(IdError::InvalidId {
            id: id.to_owned(),
            reason: "multiple '/' separators".to_owned(),
        });
    }
    if !is_valid_slug_token(lang) {
        return Err(IdError::InvalidId {
            id: id.to_owned(),
            reason: format!("invalid language segment '{lang}'"),
        });
    }

    let (slug, num_str) = rest.rsplit_once('-').ok_or_else(|| IdError::InvalidId {
        id: id.to_owned(),
        reason: "missing '-<n>' suffix".to_owned(),
    })?;
    if !is_valid_slug_token(slug) {
        return Err(IdError::InvalidId {
            id: id.to_owned(),
            reason: format!("invalid slug segment '{slug}'"),
        });
    }
    if num_str.starts_with('0') || !num_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(IdError::InvalidId {
            id: id.to_owned(),
            reason: format!("invalid positive integer suffix '{num_str}'"),
        });
    }
    let number = num_str.parse::<u32>().map_err(|_| IdError::InvalidId {
        id: id.to_owned(),
        reason: format!("suffix '{num_str}' out of u32 range"),
    })?;
    if number == 0 {
        return Err(IdError::InvalidId {
            id: id.to_owned(),
            reason: "counter must be >= 1".to_owned(),
        });
    }

    Ok(ParsedId { lang, slug, number })
}

fn is_valid_slug_token(token: &str) -> bool {
    !token.is_empty()
        && !token.starts_with('-')
        && !token.ends_with('-')
        && !token.contains("--")
        && token
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn validate_lang(lang: &str) -> Result<(), IdError> {
    if !is_valid_slug_token(lang) {
        return Err(IdError::InvalidLang(lang.to_owned()));
    }
    Ok(())
}

fn parse_id_state(raw: &str, line: usize) -> Result<IdState, IdError> {
    match raw {
        "active" => Ok(IdState::Active),
        "retired" => Ok(IdState::Retired),
        _ => {
            if let Some(target) = raw.strip_prefix("redirect:") {
                parse_entry_id(target).map_err(|err| IdError::InvalidTsv {
                    line,
                    reason: format!("invalid redirect target: {err}"),
                })?;
                Ok(IdState::Redirect(target.to_owned()))
            } else {
                Err(IdError::InvalidTsv {
                    line,
                    reason: format!(
                        "unknown state '{raw}', expected 'active', 'redirect:<id>', or 'retired'"
                    ),
                })
            }
        }
    }
}

fn validate_iso_date(date: &str) -> Result<(), IdError> {
    let bytes = date.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes[..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || !bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return Err(IdError::InvalidDate(date.to_owned()));
    }
    Ok(())
}

fn check_tsv_field(field: &'static str, value: &str) -> Result<(), IdError> {
    if value
        .bytes()
        .any(|b| matches!(b, b'\t' | b'\n' | b'\r' | 0))
    {
        return Err(IdError::FieldControlChar {
            field,
            value: value.to_owned(),
        });
    }
    Ok(())
}

fn validate_row_fields(entry: &IdMapEntry) -> Result<(), IdError> {
    check_tsv_field("id", &entry.id)?;
    check_tsv_field("lemma", &entry.lemma)?;
    check_tsv_field("pos", &entry.pos)?;
    check_tsv_field("page", &entry.page)?;
    check_tsv_field("etymology_number", &entry.etymology_number)?;
    check_tsv_field("date", &entry.date)?;
    Ok(())
}

fn etym_sort_key(raw: &str) -> EtymSortKey {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        EtymSortKey::Absent
    } else if let Ok(num) = trimmed.parse::<u64>() {
        EtymSortKey::Num(num)
    } else {
        EtymSortKey::Text(trimmed.to_owned())
    }
}

fn first_gloss(entry: &EntryInput) -> &str {
    entry
        .senses
        .first()
        .and_then(|s| s.glosses.first())
        .map(|g| g.text.as_str())
        .unwrap_or("")
}

fn compare_tie_entries(a: &EntryInput, b: &EntryInput) -> std::cmp::Ordering {
    (first_gloss(a), a.lemma.as_str()).cmp(&(first_gloss(b), b.lemma.as_str()))
}

fn compare_new_entries(a: &ImportedEntry, b: &ImportedEntry) -> std::cmp::Ordering {
    (
        a.key.page.as_str(),
        a.key.pos.as_str(),
        etym_sort_key(&a.key.etymology_number),
        first_gloss(&a.entry),
        a.entry.lemma.as_str(),
    )
        .cmp(&(
            b.key.page.as_str(),
            b.key.pos.as_str(),
            etym_sort_key(&b.key.etymology_number),
            first_gloss(&b.entry),
            b.entry.lemma.as_str(),
        ))
}

fn temp_sibling_path(target: &Path) -> PathBuf {
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("id_map.tsv");
    let pid = std::process::id();
    target.with_file_name(format!(".{file_name}.tmp.{pid}"))
}
