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

    /// Target `(page, pos, etymology_number)` key already belongs to another active row.
    #[error(
        "target key ({}/{}/{}) already belongs to active ID '{existing_id}'",
        key.page,
        key.pos,
        key.etymology_number
    )]
    ConflictingActiveKey {
        /// Colliding composite key.
        key: ImportKey,
        /// Existing active identifier holding that key.
        existing_id: String,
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

    /// Date string does not represent a valid `YYYY-MM-DD` calendar date.
    #[error("invalid ISO-8601 calendar date '{0}', expected valid YYYY-MM-DD")]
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
    /// ISO-8601 calendar date (`YYYY-MM-DD`) of initial assignment or last state change.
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

/// Policy controlling whether new incoming keys may mint IDs during a run
/// that leaves existing active entries unmatched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AssignMode {
    /// Hold unmatched new incoming records in `pending_new` whenever any
    /// existing active row goes unmatched, preventing split-minting on renames.
    #[default]
    HoldNewWhenUnmatched,
    /// Mint new IDs for unambiguous new incoming keys even when existing active
    /// rows remain unmatched.
    AllowNewWithUnmatched,
}

/// Descriptor for an imported entry held without a minted ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnassignedRecord {
    /// Composite matching key `(page, pos, etymology_number)`.
    pub key: ImportKey,
    /// Headword lemma from the imported entry.
    pub lemma: String,
    /// Human-readable reason explaining why no ID was minted or matched.
    pub reason: String,
}

/// Outcome report returned by [`IdMap::assign_ids`] and [`IdMap::assign_ids_with_mode`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IdAssignmentReport {
    /// Total imported entries that received an ID in `entry.id`.
    pub assigned: usize,
    /// Number of imported entries matched to existing active IDs.
    pub matched: usize,
    /// Sorted list of new entry IDs created during this run.
    pub newly_created: Vec<String>,
    /// Existing active rows in the target language that were not unambiguously matched.
    pub unmatched: Vec<IdMapEntry>,
    /// New incoming records held pending curation because existing active rows were unmatched.
    pub pending_new: Vec<UnassignedRecord>,
    /// Records whose `(page, pos, etymology_number)` key occurred multiple times and must be curated.
    pub ambiguous_records: Vec<UnassignedRecord>,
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
    slug_replacements: BTreeMap<String, BTreeMap<String, String>>,
}

impl IdMap {
    /// Creates an empty ID map.
    pub fn new() -> Self {
        Self::default()
    }

    /// Reserves an already-assigned entry ID in memory so subsequent minting cannot collide
    /// (used in `Preview` mode when `apply_curated_on_import` does not mutate the caller's map).
    pub(crate) fn ensure_reserved_id(&mut self, id: &str, lemma: &str, pos: &str, date: &str) {
        if self.entries.contains_key(id) {
            return;
        }
        self.entries.insert(
            id.to_owned(),
            IdMapEntry {
                id: id.to_owned(),
                lemma: lemma.to_owned(),
                pos: pos.to_owned(),
                page: String::new(),
                etymology_number: String::new(),
                state: IdState::Active,
                date: date.to_owned(),
            },
        );
    }

    /// Reserves a redirect ID (such as a Zoëga form cross-reference pointer) in the map so its
    /// permanent identifier is never reused for another entry. Existing matching redirects are
    /// accepted idempotently; active/retired collisions or conflicting targets return an error.
    pub fn reserve_redirect(
        &mut self,
        old_id: &str,
        lemma: &str,
        pos: &str,
        target_id: &str,
        date: &str,
    ) -> Result<bool, IdError> {
        parse_entry_id(old_id)?;
        parse_entry_id(target_id)?;
        validate_iso_date(date)?;
        check_tsv_field("lemma", lemma)?;
        check_tsv_field("pos", pos)?;
        if old_id == target_id {
            return Err(IdError::SelfRedirect(old_id.to_owned()));
        }
        if let Some(existing) = self.entries.get(old_id) {
            return match &existing.state {
                IdState::Redirect(cur) if cur == target_id => Ok(false),
                IdState::Redirect(cur) => Err(IdError::InvalidTsv {
                    line: 0,
                    reason: format!(
                        "redirect '{old_id}' already targets '{cur}', cannot change to '{target_id}'"
                    ),
                }),
                IdState::Active => Ok(false),
                IdState::Retired => Err(IdError::RetiredIdReused(old_id.to_owned())),
            };
        }
        self.entries.insert(
            old_id.to_owned(),
            IdMapEntry {
                id: old_id.to_owned(),
                lemma: lemma.to_owned(),
                pos: pos.to_owned(),
                page: String::new(),
                etymology_number: String::new(),
                state: IdState::Redirect(target_id.to_owned()),
                date: date.to_owned(),
            },
        );
        Ok(true)
    }

    /// Configures per-language character-to-ASCII slug replacements used when minting new IDs.
    pub fn set_slug_replacements(&mut self, lang: &str, replacements: BTreeMap<String, String>) {
        if replacements.is_empty() {
            self.slug_replacements.remove(lang);
        } else {
            self.slug_replacements.insert(lang.to_owned(), replacements);
        }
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

        validate_redirects_map(&entries)?;
        Ok(Self {
            entries,
            slug_replacements: BTreeMap::new(),
        })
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
        validate_redirects_map(&self.entries)?;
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

    /// Assigns permanent IDs to `imported` entries using [`AssignMode::HoldNewWhenUnmatched`].
    pub fn assign_ids(
        &mut self,
        imported: &mut [ImportedEntry],
        lang: &str,
        date: &str,
    ) -> Result<IdAssignmentReport, IdError> {
        self.assign_ids_with_mode(imported, lang, date, AssignMode::HoldNewWhenUnmatched)
    }

    /// Assigns permanent IDs to `imported` entries under `mode`, committing atomically on success.
    ///
    /// Existing active rows in `lang` match uniquely on `(page, pos, etymology_number)`.
    /// Keys occurring more than once in either the import batch or active map are never
    /// auto-matched or auto-minted and instead go to `ambiguous_records` for curation.
    pub fn assign_ids_with_mode(
        &mut self,
        imported: &mut [ImportedEntry],
        lang: &str,
        date: &str,
        mode: AssignMode,
    ) -> Result<IdAssignmentReport, IdError> {
        validate_lang(lang)?;
        validate_iso_date(date)?;
        validate_redirects_map(&self.entries)?;

        let mut next_entries = self.entries.clone();
        let mut assigned_ids: Vec<Option<String>> = vec![None; imported.len()];

        let mut max_n: BTreeMap<String, u32> = BTreeMap::new();
        let mut active_by_key: BTreeMap<ImportKey, Vec<String>> = BTreeMap::new();

        for row in next_entries.values() {
            let parsed = parse_entry_id(&row.id)?;
            if parsed.lang == lang {
                let prefix = format!("{}/{}", parsed.lang, parsed.slug);
                let entry_max = max_n.entry(prefix).or_insert(0);
                if parsed.number > *entry_max {
                    *entry_max = parsed.number;
                }
                if row.state == IdState::Active && !row.page.is_empty() {
                    active_by_key
                        .entry(row.import_key())
                        .or_default()
                        .push(row.id.clone());
                }
            }
        }
        for ids in active_by_key.values_mut() {
            ids.sort_by(|a, b| compare_ids_numeric(a, b));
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

        for (key, idxs) in incoming_by_key {
            let existing_ids = active_by_key.get(&key);
            let existing_len = existing_ids.map_or(0, Vec::len);

            if idxs.len() > 1 || existing_len > 1 {
                for idx in idxs {
                    report.ambiguous_records.push(UnassignedRecord {
                        key: key.clone(),
                        lemma: imported[idx].entry.lemma.clone(),
                        reason: format!(
                            "duplicate key in extract ({}) or active map ({existing_len}) requires manual curation",
                            existing_len.max(2)
                        ),
                    });
                }
                continue;
            }

            if let Some(existing_id) = existing_ids.and_then(|ids| ids.first()) {
                let idx = idxs[0];
                assigned_ids[idx] = Some(existing_id.clone());
                unmatched_ids.remove(existing_id);
                report.matched += 1;
                report.assigned += 1;
            } else {
                new_indices.push(idxs[0]);
            }
        }

        for id in unmatched_ids {
            if let Some(row) = next_entries.get(&id) {
                report.unmatched.push(row.clone());
            }
        }
        report
            .unmatched
            .sort_by(|a, b| compare_ids_numeric(&a.id, &b.id));
        report.ambiguous_records.sort_by(compare_unassigned);

        new_indices.sort_by(|&a, &b| compare_new_entries(&imported[a], &imported[b]));

        if mode == AssignMode::HoldNewWhenUnmatched && !report.unmatched.is_empty() {
            for idx in new_indices {
                report.pending_new.push(UnassignedRecord {
                    key: imported[idx].key.clone(),
                    lemma: imported[idx].entry.lemma.clone(),
                    reason: format!(
                        "held while {} existing active ID(s) are unmatched",
                        report.unmatched.len()
                    ),
                });
            }
        } else {
            for idx in new_indices {
                let slug = if let Some(repls) = self.slug_replacements.get(lang) {
                    lemma_slug_with_replacements(&imported[idx].entry.lemma, repls)
                } else {
                    lemma_slug_for_lang(lang, &imported[idx].entry.lemma)
                };
                let prefix = format!("{lang}/{slug}");
                let next_n = max_n.get(&prefix).copied().unwrap_or(0) + 1;
                max_n.insert(prefix.clone(), next_n);

                let new_id = format!("{prefix}-{next_n}");
                if let Some(existing) = next_entries.get(&new_id) {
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
                next_entries.insert(new_id.clone(), row);
                assigned_ids[idx] = Some(new_id.clone());
                report.newly_created.push(new_id);
                report.assigned += 1;
            }
        }

        // Commit both map mutations and entry IDs together only after all validation passes.
        self.entries = next_entries;
        for (item, maybe_id) in imported.iter_mut().zip(assigned_ids) {
            if let Some(id) = maybe_id {
                item.entry.id = id;
            }
        }
        Ok(report)
    }

    /// Updates an active entry's Wiktionary page and optional lemma, part of speech,
    /// or etymology number after an upstream rename or split (`entry.move`), preserving
    /// its permanent ID. Rejects moves onto a key already held by another active entry.
    pub fn move_entry(
        &mut self,
        id: &str,
        new_page: &str,
        new_lemma: Option<&str>,
        new_pos: Option<&str>,
        new_etymology_number: Option<&str>,
        date: &str,
    ) -> Result<(), IdError> {
        validate_iso_date(date)?;
        check_tsv_field("page", new_page)?;
        if let Some(lemma) = new_lemma {
            check_tsv_field("lemma", lemma)?;
        }
        if let Some(pos) = new_pos {
            check_tsv_field("pos", pos)?;
        }
        if let Some(etym) = new_etymology_number {
            check_tsv_field("etymology_number", etym)?;
        }

        let current = self
            .entries
            .get(id)
            .ok_or_else(|| IdError::UnknownId(id.to_owned()))?;
        if current.state != IdState::Active {
            return Err(IdError::NotActive {
                id: id.to_owned(),
                state: current.state.to_string(),
            });
        }

        let id_lang = parse_entry_id(id)?.lang;
        let target_key = ImportKey {
            page: new_page.to_owned(),
            pos: new_pos.unwrap_or(&current.pos).to_owned(),
            etymology_number: new_etymology_number
                .unwrap_or(&current.etymology_number)
                .to_owned(),
        };

        for other in self.entries.values() {
            if other.id != id
                && other.state == IdState::Active
                && parse_entry_id(&other.id)?.lang == id_lang
                && other.import_key() == target_key
            {
                return Err(IdError::ConflictingActiveKey {
                    key: target_key,
                    existing_id: other.id.clone(),
                });
            }
        }

        if let Some(row) = self.entries.get_mut(id) {
            row.page = target_key.page;
            if let Some(lemma) = new_lemma {
                row.lemma = lemma.to_owned();
            }
            row.pos = target_key.pos;
            row.etymology_number = target_key.etymology_number;
            row.date = date.to_owned();
        }
        Ok(())
    }

    /// Marks `old_id` as redirected to `target_id` (for Wiktionary page merges),
    /// validating atomically so failed calls do not alter state or date.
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

        let mut next_entries = self.entries.clone();
        let old_row = next_entries
            .get_mut(old_id)
            .ok_or_else(|| IdError::UnknownId(old_id.to_owned()))?;
        if old_row.state == IdState::Retired {
            return Err(IdError::RetiredIdReused(old_id.to_owned()));
        }
        if !self.entries.contains_key(target_id) {
            return Err(IdError::UnknownRedirectTarget {
                from: old_id.to_owned(),
                target: target_id.to_owned(),
            });
        }

        old_row.state = IdState::Redirect(target_id.to_owned());
        old_row.date = date.to_owned();
        validate_redirects_map(&next_entries)?;
        self.entries = next_entries;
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

    /// Registers a curated-only `entry.add` identifier so future imports never reuse its number.
    ///
    /// Idempotent when `id` is already an active curated-only row (`page.is_empty()`).
    pub(crate) fn register_curated(
        &mut self,
        id: &str,
        lemma: &str,
        pos: &str,
        date: &str,
    ) -> Result<(), IdError> {
        parse_entry_id(id)?;
        validate_iso_date(date)?;
        check_tsv_field("lemma", lemma)?;
        check_tsv_field("pos", pos)?;

        if let Some(existing) = self.entries.get(id) {
            return match existing.state {
                IdState::Retired => Err(IdError::RetiredIdReused(id.to_owned())),
                IdState::Redirect(_) => Err(IdError::NotActive {
                    id: id.to_owned(),
                    state: existing.state.to_string(),
                }),
                IdState::Active if existing.page.is_empty() => Ok(()),
                IdState::Active => Err(IdError::DuplicateId(id.to_owned())),
            };
        }

        self.entries.insert(
            id.to_owned(),
            IdMapEntry {
                id: id.to_owned(),
                lemma: lemma.to_owned(),
                pos: pos.to_owned(),
                page: String::new(),
                etymology_number: String::new(),
                state: IdState::Active,
                date: date.to_owned(),
            },
        );
        Ok(())
    }
}

fn validate_redirects_map(entries: &BTreeMap<String, IdMapEntry>) -> Result<(), IdError> {
    for (id, row) in entries {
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
                let next = entries
                    .get(current)
                    .ok_or_else(|| IdError::UnknownRedirectTarget {
                        from: id.clone(),
                        target: current.to_owned(),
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

/// Normalizes a lemma to its ASCII-safe URL slug according to `docs/spec.md`.
///
/// Decomposes via NFD, removes combining marks, transliterates `þ` to `th`, `ƕ` to `hw`,
/// and `æ` to `ae`, lowercases, maps non-`[a-z0-9]` characters to `-`, collapses
/// consecutive hyphens, and trims leading/trailing hyphens (falling back to `"entry"` if empty).
pub fn lemma_slug(lemma: &str) -> String {
    lemma_slug_for_lang("gem-pro", lemma)
}

/// Normalizes a lemma to its ASCII-safe URL slug using language-specific transliteration.
///
/// For `gem-pro`, maps `þ -> th`, `ƕ -> hw`, `æ -> ae`.
/// For `non`, also maps `ð -> d`, `ø -> oe`, `œ -> oe`, `ǫ -> o` (and strips accents via NFD).
pub fn lemma_slug_for_lang(lang: &str, lemma: &str) -> String {
    let mut repls = BTreeMap::new();
    if lang == "non" {
        repls.insert("ð".to_owned(), "d".to_owned());
        repls.insert("ø".to_owned(), "oe".to_owned());
        repls.insert("œ".to_owned(), "oe".to_owned());
        repls.insert("ǫ".to_owned(), "o".to_owned());
    }
    lemma_slug_with_replacements(lemma, &repls)
}

/// Normalizes a lemma to its ASCII-safe URL slug using caller-supplied character replacements.
///
/// Always applies `þ -> th`, `ƕ -> hw`, and `æ -> ae`, strips combining marks via NFD,
/// lowercases, and applies `extra_replacements` keyed by lowercased base scalar string.
pub fn lemma_slug_with_replacements(
    lemma: &str,
    extra_replacements: &BTreeMap<String, String>,
) -> String {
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
                    let key = lower.to_string();
                    if let Some(rep) = extra_replacements.get(&key) {
                        push_segment(&mut slug, &mut pending_hyphen, rep);
                    } else if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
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

fn compare_ids_numeric(a: &str, b: &str) -> std::cmp::Ordering {
    match (parse_entry_id(a), parse_entry_id(b)) {
        (Ok(pa), Ok(pb)) => (pa.lang, pa.slug, pa.number).cmp(&(pb.lang, pb.slug, pb.number)),
        _ => a.cmp(b),
    }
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

pub(crate) fn validate_iso_date(date: &str) -> Result<(), IdError> {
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
    let year: u16 = date[0..4]
        .parse()
        .map_err(|_| IdError::InvalidDate(date.to_owned()))?;
    let month: u8 = date[5..7]
        .parse()
        .map_err(|_| IdError::InvalidDate(date.to_owned()))?;
    let day: u8 = date[8..10]
        .parse()
        .map_err(|_| IdError::InvalidDate(date.to_owned()))?;

    let is_leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap => 29,
        2 => 28,
        _ => return Err(IdError::InvalidDate(date.to_owned())),
    };
    if day == 0 || day > max_day {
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

fn compare_new_entries(a: &ImportedEntry, b: &ImportedEntry) -> std::cmp::Ordering {
    (
        a.key.page.as_str(),
        a.key.pos.as_str(),
        etym_sort_key(&a.key.etymology_number),
        a.entry.lemma.as_str(),
    )
        .cmp(&(
            b.key.page.as_str(),
            b.key.pos.as_str(),
            etym_sort_key(&b.key.etymology_number),
            b.entry.lemma.as_str(),
        ))
}

fn compare_unassigned(a: &UnassignedRecord, b: &UnassignedRecord) -> std::cmp::Ordering {
    (
        a.key.page.as_str(),
        a.key.pos.as_str(),
        etym_sort_key(&a.key.etymology_number),
        a.lemma.as_str(),
    )
        .cmp(&(
            b.key.page.as_str(),
            b.key.pos.as_str(),
            etym_sort_key(&b.key.etymology_number),
            b.lemma.as_str(),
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
