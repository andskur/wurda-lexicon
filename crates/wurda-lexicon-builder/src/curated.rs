//! Curated layer YAML schema, strict validation, and deterministic `apply` step.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::Path;

use granit_parser::{Event, Parser};
use serde::{Deserialize, Serialize};
use serde_saphyr::options::{DuplicateKeyPolicy, MergeKeyPolicy};
use thiserror::Error;
use wurda_lexicon::{
    AffixKind, EtymologyRelation, Gender, NameKind, OverrideKind, Pos, Position, ReviewStatus,
};

use crate::ids::{
    IdError, IdMap, IdMapEntry, IdState, UnassignedRecord, parse_entry_id, validate_iso_date,
};
use crate::import::{ImportKey, ImportedEntry};
use crate::pack_writer::{
    DescendantInput, EntryInput, EtymologyInput, EtymologyLinkInput, FactInput, FormOverrideInput,
    GlossInput, NameInput, ReviewInput, SenseInput, SourceInput,
};

/// Maximum curated or catalog YAML file size in bytes (1 MiB).
pub const MAX_CURATED_YAML_BYTES: usize = 1024 * 1024;

/// Build strictness controlling validation and `IdMap` persistence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildMode {
    /// Applies valid curated changes, records unreviewed/unsourced/stale items in `ApplyReport`,
    /// and never mutates the caller's `IdMap` (preview maps must never be persisted).
    Preview,
    /// Stops on any unsourced or unreviewed curated change and commits lifecycle `IdMap` updates.
    Release,
}

/// Errors returned while loading, validating, or applying curated YAML files.
#[derive(Debug, Error)]
pub enum CuratedError {
    /// Filesystem I/O failure.
    #[error("curated layer I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// YAML syntax, size cap, tag, anchor, duplicate key, or schema failure.
    #[error("invalid curated YAML in '{path}': {reason}")]
    Yaml {
        /// File or logical source label.
        path: String,
        /// Human-readable parse error.
        reason: String,
    },

    /// Underlying stable ID validation or lifecycle failure.
    #[error("ID map error in curated layer: {0}")]
    Id(#[from] IdError),

    /// Two curated files target the same entry ID.
    #[error("duplicate curated file targeting entry ID '{0}'")]
    DuplicateTargetId(String),

    /// Curated YAML filename does not match its declared `id`.
    #[error("curated file '{path}' declares mismatched entry ID '{id}'")]
    PathIdMismatch {
        /// Path of the YAML file.
        path: String,
        /// Declared `id` field inside the YAML file.
        id: String,
    },

    /// Curated file targets an entry ID absent from both active imports and `IdMap`.
    #[error("curated change references unknown entry ID '{0}'")]
    UnknownEntryId(String),

    /// Curated edit targets an entry that is retired or already redirected.
    #[error("curated change targets non-active entry ID '{id}' ({state})")]
    EntryNotActive {
        /// Target entry identifier.
        id: String,
        /// Current lifecycle state.
        state: String,
    },

    /// Linguistic fact added or replaced without a valid source citation.
    #[error("unsourced curated change '{op}' on '{id}'")]
    MissingSource {
        /// Target entry identifier.
        id: String,
        /// Operation name.
        op: String,
    },

    /// Work citation references a key missing from `sources/works.yaml`.
    #[error("curated change on '{id}' cites unknown work '{work}'")]
    UnknownWork {
        /// Target entry identifier.
        id: String,
        /// Unknown work key.
        work: String,
    },

    /// Removal or ID transition operation omits its rationale.
    #[error("curated change '{op}' on '{id}' requires a non-empty reason")]
    MissingReason {
        /// Target entry identifier.
        id: String,
        /// Operation name.
        op: String,
    },

    /// Invalid or incomplete review metadata.
    #[error("invalid review on '{id}': {reason}")]
    InvalidReview {
        /// Target entry identifier.
        id: String,
        /// Validation failure detail.
        reason: String,
    },

    /// Release build encountered a curated change still marked `imported`.
    #[error("release build forbids unreviewed curated change '{op}' on '{id}'")]
    UnreviewedChangeInRelease {
        /// Target entry identifier.
        id: String,
        /// Operation name.
        op: String,
    },

    /// Invalid semantic payload for a curated operation.
    #[error("invalid curated operation '{op}' on '{id}': {reason}")]
    InvalidOperation {
        /// Target entry identifier.
        id: String,
        /// Operation name.
        op: String,
        /// Human-readable error detail.
        reason: String,
    },
}

impl CuratedError {
    /// Maps this error to its canonical `docs/spec.md` report error code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::MissingSource { .. } | Self::UnknownWork { .. } => "unsourced_fact",
            Self::UnreviewedChangeInRelease { .. } => "unreviewed_change",
            Self::UnknownEntryId(_) | Self::EntryNotActive { .. } => "unmatched_id",
            Self::Io(_)
            | Self::Yaml { .. }
            | Self::Id(_)
            | Self::DuplicateTargetId(_)
            | Self::PathIdMismatch { .. }
            | Self::MissingReason { .. }
            | Self::InvalidReview { .. }
            | Self::InvalidOperation { .. } => "curated_invalid",
        }
    }
}

/// Entry in `sources/works.yaml` describing a scholarly work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkEntry {
    /// Author or editor name(s).
    pub author: String,
    /// Full title of the work.
    pub title: String,
    /// Publication year.
    pub year: u16,
    /// Publisher or journal name.
    pub publisher: String,
    /// Classification (for example `dictionary`, `monograph`, or `article`).
    pub kind: String,
    /// Optional canonical reference URL.
    #[serde(default)]
    pub url: Option<String>,
}

/// Typed representation of `sources/works.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorksFile {
    /// Map of short citation key to bibliographic metadata.
    pub works: BTreeMap<String, WorkEntry>,
}

impl WorksFile {
    /// Parses `sources/works.yaml` with strict schema, size, tag, and anchor checks.
    pub fn from_yaml_str(input: &str, label: &str) -> Result<Self, CuratedError> {
        let parsed: Self = parse_yaml_strict(input, label)?;
        for (key, work) in &parsed.works {
            if key.trim().is_empty()
                || work.author.trim().is_empty()
                || work.title.trim().is_empty()
                || work.publisher.trim().is_empty()
                || work.kind.trim().is_empty()
                || work.year == 0
            {
                return Err(CuratedError::Yaml {
                    path: label.to_owned(),
                    reason: format!("incomplete bibliography fields for work '{key}'"),
                });
            }
        }
        Ok(parsed)
    }

    /// Loads `sources/works.yaml` from disk (capped at [`MAX_CURATED_YAML_BYTES`]).
    pub fn from_path(path: &Path) -> Result<Self, CuratedError> {
        let raw = read_yaml_bounded(path)?;
        Self::from_yaml_str(&raw, &path.display().to_string())
    }
}

/// Entry in `reviewers.yaml` describing an authorized reviewer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewerEntry {
    /// Optional display name or pseudonym (omitted when a verifier prefers key-only).
    #[serde(default)]
    pub name: Option<String>,
    /// Optional role note (for example `maintainer` or `linguist`).
    #[serde(default)]
    pub role: Option<String>,
    /// Optional additional notes.
    #[serde(default)]
    pub notes: Option<String>,
}

/// Typed representation of `reviewers.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewersFile {
    /// Map of reviewer key to reviewer metadata.
    pub reviewers: BTreeMap<String, ReviewerEntry>,
}

impl ReviewersFile {
    /// Parses `reviewers.yaml` with strict schema, size, tag, and anchor checks.
    pub fn from_yaml_str(input: &str, label: &str) -> Result<Self, CuratedError> {
        let parsed: Self = parse_yaml_strict(input, label)?;
        for (key, rev) in &parsed.reviewers {
            if key.trim().is_empty() || rev.name.as_deref().is_some_and(|n| n.trim().is_empty()) {
                return Err(CuratedError::Yaml {
                    path: label.to_owned(),
                    reason: format!("empty reviewer key or name for '{key}'"),
                });
            }
        }
        Ok(parsed)
    }

    /// Loads `reviewers.yaml` from disk (capped at [`MAX_CURATED_YAML_BYTES`]).
    pub fn from_path(path: &Path) -> Result<Self, CuratedError> {
        let raw = read_yaml_bounded(path)?;
        Self::from_yaml_str(&raw, &path.display().to_string())
    }
}

/// Review status spelling used in curated YAML files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CuratedReviewStatus {
    /// Imported or drafted without manual review sign-off.
    Imported,
    /// Reviewed by a maintainer or contributor.
    Reviewed,
    /// Verified by a domain expert.
    Verified,
}

impl From<CuratedReviewStatus> for ReviewStatus {
    fn from(value: CuratedReviewStatus) -> Self {
        match value {
            CuratedReviewStatus::Imported => Self::Imported,
            CuratedReviewStatus::Reviewed => Self::Reviewed,
            CuratedReviewStatus::Verified => Self::Verified,
        }
    }
}

/// Review block attached to every curated operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CuratedReview {
    /// Review level (`imported`, `reviewed`, or `verified`).
    pub status: CuratedReviewStatus,
    /// Reviewer key listed in `reviewers.yaml` (required for `reviewed`/`verified`; checked if present).
    #[serde(default)]
    pub by: Option<String>,
    /// ISO-8601 `YYYY-MM-DD` date (required for `reviewed`/`verified`).
    #[serde(default)]
    pub date: Option<String>,
}

/// Work source citation (`{ work: <key>, locator: <loc> }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CuratedWorkSource {
    /// Key present in `sources/works.yaml`.
    pub work: String,
    /// Page, section, or entry locator inside the work.
    pub locator: String,
}

/// Inscription source citation (`{ inscription: <id> }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CuratedInscriptionSource {
    /// Corpus inscription identifier.
    // TODO(MS2): verify inscription IDs against wurda-inscriptions once MS2 corpus lands.
    pub inscription: String,
}

/// Curated source citation (`work` + `locator`, or corpus `inscription`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CuratedSource {
    /// Scholarly work citation referencing `sources/works.yaml`.
    Work(CuratedWorkSource),
    /// Runic inscription citation.
    // TODO(MS2): verify inscription IDs against wurda-inscriptions once MS2 corpus lands.
    Inscription(CuratedInscriptionSource),
}

/// Lowercase UD part-of-speech enum for curated YAML.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[allow(missing_docs)]
pub enum CuratedPos {
    Noun,
    Propn,
    Verb,
    Adj,
    Adv,
    Pron,
    Det,
    Num,
    Adp,
    Cconj,
    Part,
    Intj,
    X,
}

impl From<CuratedPos> for Pos {
    fn from(value: CuratedPos) -> Self {
        match value {
            CuratedPos::Noun => Self::Noun,
            CuratedPos::Propn => Self::Propn,
            CuratedPos::Verb => Self::Verb,
            CuratedPos::Adj => Self::Adj,
            CuratedPos::Adv => Self::Adv,
            CuratedPos::Pron => Self::Pron,
            CuratedPos::Det => Self::Det,
            CuratedPos::Num => Self::Num,
            CuratedPos::Adp => Self::Adp,
            CuratedPos::Cconj => Self::Cconj,
            CuratedPos::Part => Self::Part,
            CuratedPos::Intj => Self::Intj,
            CuratedPos::X => Self::X,
        }
    }
}

/// Affix kind enum for curated YAML.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(missing_docs)]
pub enum CuratedAffixKind {
    Prefix,
    Suffix,
}

impl From<CuratedAffixKind> for AffixKind {
    fn from(value: CuratedAffixKind) -> Self {
        match value {
            CuratedAffixKind::Prefix => Self::Prefix,
            CuratedAffixKind::Suffix => Self::Suffix,
        }
    }
}

/// Canonical grammatical gender enum for curated YAML (`Masc`, `Fem`, `Neut`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[allow(missing_docs)]
pub enum CuratedGender {
    Masc,
    Fem,
    Neut,
}

impl From<CuratedGender> for Gender {
    fn from(value: CuratedGender) -> Self {
        match value {
            CuratedGender::Masc => Self::Masc,
            CuratedGender::Fem => Self::Fem,
            CuratedGender::Neut => Self::Neut,
        }
    }
}

/// Canonical name kind enum for curated YAML (`name`, `element`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(missing_docs)]
pub enum CuratedNameKind {
    Name,
    Element,
}

impl From<CuratedNameKind> for NameKind {
    fn from(value: CuratedNameKind) -> Self {
        match value {
            CuratedNameKind::Name => Self::Name,
            CuratedNameKind::Element => Self::Element,
        }
    }
}

/// Canonical compounding position enum for curated YAML (`first`, `second`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(missing_docs)]
pub enum CuratedPosition {
    First,
    Second,
}

impl From<CuratedPosition> for Position {
    fn from(value: CuratedPosition) -> Self {
        match value {
            CuratedPosition::First => Self::First,
            CuratedPosition::Second => Self::Second,
        }
    }
}

/// Canonical override kind enum for curated YAML (`form`, `addition`, `defective`, `full_table`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(missing_docs)]
pub enum CuratedOverrideKind {
    Form,
    Addition,
    Defective,
    FullTable,
}

impl From<CuratedOverrideKind> for OverrideKind {
    fn from(value: CuratedOverrideKind) -> Self {
        match value {
            CuratedOverrideKind::Form => Self::Form,
            CuratedOverrideKind::Addition => Self::Addition,
            CuratedOverrideKind::Defective => Self::Defective,
            CuratedOverrideKind::FullTable => Self::FullTable,
        }
    }
}

/// Canonical etymology relation enum for curated YAML.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(missing_docs)]
pub enum CuratedEtymologyRelation {
    Inherited,
    Derived,
    Borrowed,
    Cognate,
    Uncertain,
}

impl From<CuratedEtymologyRelation> for EtymologyRelation {
    fn from(value: CuratedEtymologyRelation) -> Self {
        match value {
            CuratedEtymologyRelation::Inherited => Self::Inherited,
            CuratedEtymologyRelation::Derived => Self::Derived,
            CuratedEtymologyRelation::Borrowed => Self::Borrowed,
            CuratedEtymologyRelation::Cognate => Self::Cognate,
            CuratedEtymologyRelation::Uncertain => Self::Uncertain,
        }
    }
}

/// Expected upstream value pinned by `review.set` so silent upstream changes go stale.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ReviewExpect {
    /// Single string expectation (lemma, gender, class, gloss text, name kind, or override form).
    Text(String),
    /// Ordered stem list expectation when `target == "stems"`.
    List(Vec<String>),
}

/// Gloss entry inside a curated `entry.add` sense.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CuratedGloss {
    /// Gloss language code (defaults to `"en"`).
    #[serde(default = "default_en")]
    pub lang: String,
    /// Gloss text in Wurda's own wording.
    pub text: String,
    /// Source citation for this gloss.
    pub source: CuratedSource,
    /// Review metadata for this gloss.
    pub review: CuratedReview,
}

/// Sense entry inside a curated `entry.add`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CuratedSense {
    /// Stable sense ID within the entry (for example `"s1"`).
    pub id: String,
    /// Glosses in this sense.
    pub glosses: Vec<CuratedGloss>,
    /// Semantic/usage tags.
    #[serde(default)]
    pub tags: Vec<String>,
}

/// Per-slot morphological override entry inside `overrides.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CuratedOverride {
    /// Override behavior (`form`, `addition`, `defective`, or `full_table`).
    pub kind: CuratedOverrideKind,
    /// Target morphological slot key.
    pub slot: String,
    /// Replacement or added form (`None` when `defective`).
    #[serde(default)]
    pub form: Option<String>,
    /// Source citation for this override.
    pub source: CuratedSource,
    /// Optional per-override review (falls back to change-level review when omitted).
    #[serde(default)]
    pub review: Option<CuratedReview>,
}

/// Single curated operation belonging to an entry YAML file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", deny_unknown_fields)]
pub enum CuratedChange {
    /// Adds a complete curated entry not present in the upstream import.
    #[serde(rename = "entry.add")]
    EntryAdd {
        /// Headword lemma without leading asterisk.
        lemma: String,
        /// UD part of speech.
        pos: CuratedPos,
        /// Optional affix classification when `pos == x`.
        #[serde(default)]
        affix: Option<CuratedAffixKind>,
        /// Optional grammatical gender.
        #[serde(default)]
        gender: Option<CuratedGender>,
        /// Optional Morphology inflection class ID.
        #[serde(default)]
        class: Option<String>,
        /// Optional principal-part stems.
        #[serde(default)]
        stems: Option<Vec<String>>,
        /// Initial senses for the added entry.
        #[serde(default)]
        senses: Vec<CuratedSense>,
        /// Source citations justifying the new entry (required key, must be non-empty).
        sources: Vec<CuratedSource>,
        /// Review metadata for this entry.
        review: CuratedReview,
    },
    /// Remaps an active entry ID to a moved upstream Wiktionary page/key.
    #[serde(rename = "entry.move")]
    EntryMove {
        /// New Wiktionary page title.
        new_page: String,
        /// Optional updated lemma.
        #[serde(default)]
        new_lemma: Option<String>,
        /// Optional updated raw Wiktextract POS.
        #[serde(default)]
        new_pos: Option<String>,
        /// Optional updated etymology number.
        #[serde(default)]
        new_etymology_number: Option<String>,
        /// Non-empty rationale.
        reason: String,
        /// Review metadata.
        review: CuratedReview,
    },
    /// Permanently retires an entry ID (with optional redirect target for merges).
    #[serde(rename = "entry.retire")]
    EntryRetire {
        /// Optional replacement entry ID (used when merging entries).
        #[serde(default)]
        redirect_to: Option<String>,
        /// Non-empty rationale.
        reason: String,
        /// Review metadata.
        review: CuratedReview,
    },
    /// Adds a gloss to an existing sense (or creates one if `new_sense: true`).
    #[serde(rename = "gloss.add")]
    GlossAdd {
        /// Target sense identifier (for example `"s1"`).
        sense: String,
        /// Gloss language code (defaults to `"en"`).
        #[serde(default = "default_en")]
        lang: String,
        /// Gloss text.
        text: String,
        /// Optional tags when creating a new sense.
        #[serde(default)]
        tags: Vec<String>,
        /// Creates the sense if absent when `true`; otherwise absent sense is stale.
        #[serde(default)]
        new_sense: bool,
        /// Source citation.
        source: CuratedSource,
        /// Review metadata.
        review: CuratedReview,
    },
    /// Replaces an existing gloss matching `expect` (stale if `sense` or `expect` is absent).
    #[serde(rename = "gloss.replace")]
    GlossReplace {
        /// Target sense identifier.
        sense: String,
        /// Target language code (defaults to `"en"`).
        #[serde(default = "default_en")]
        lang: String,
        /// Expected upstream gloss text being replaced (required for stale detection).
        expect: String,
        /// Replacement gloss text.
        text: String,
        /// Source citation.
        source: CuratedSource,
        /// Review metadata.
        review: CuratedReview,
    },
    /// Removes an existing gloss (detected stale if target `sense` or `expect` is absent).
    #[serde(rename = "gloss.remove")]
    GlossRemove {
        /// Target sense identifier.
        sense: String,
        /// Target language code (defaults to `"en"`).
        #[serde(default = "default_en")]
        lang: String,
        /// Expected upstream gloss text to remove.
        expect: String,
        /// Non-empty rationale.
        reason: String,
        /// Review metadata.
        review: CuratedReview,
    },
    /// Sets the Morphology inflection class.
    #[serde(rename = "class.set")]
    ClassSet {
        /// Morphology inflection class ID.
        class: String,
        /// Source citation.
        source: CuratedSource,
        /// Review metadata.
        review: CuratedReview,
    },
    /// Sets grammatical gender.
    #[serde(rename = "gender.set")]
    GenderSet {
        /// Grammatical gender.
        gender: CuratedGender,
        /// Source citation.
        source: CuratedSource,
        /// Review metadata.
        review: CuratedReview,
    },
    /// Sets principal-part stems.
    #[serde(rename = "stems.set")]
    StemsSet {
        /// Principal-part stem list.
        stems: Vec<String>,
        /// Source citation.
        source: CuratedSource,
        /// Review metadata.
        review: CuratedReview,
    },
    /// Sets or replaces per-slot Morphology overrides.
    #[serde(rename = "overrides.set")]
    OverridesSet {
        /// Slot overrides with per-override sources.
        overrides: Vec<CuratedOverride>,
        /// Review metadata.
        review: CuratedReview,
    },
    /// Adds an etymology link.
    #[serde(rename = "etymology.add")]
    EtymologyAdd {
        /// Relationship kind.
        relation: CuratedEtymologyRelation,
        /// Language code of the linked term.
        lang: String,
        /// Linked term string (`None` for uncertain markers).
        #[serde(default)]
        term: Option<String>,
        /// Optional gloss or note.
        #[serde(default)]
        gloss: Option<String>,
        /// Optional Wurda target entry ID.
        #[serde(default)]
        target_id: Option<String>,
        /// Source citation.
        source: CuratedSource,
        /// Review metadata.
        review: CuratedReview,
    },
    /// Removes an exact matching etymology link (detected stale if absent).
    #[serde(rename = "etymology.remove")]
    EtymologyRemove {
        /// Relationship kind to match.
        relation: CuratedEtymologyRelation,
        /// Language code to match.
        lang: String,
        /// Exact term string to match (required; no wildcard wipe).
        term: String,
        /// Non-empty rationale.
        reason: String,
        /// Review metadata.
        review: CuratedReview,
    },
    /// Adds a root descendant node.
    #[serde(rename = "descendant.add")]
    DescendantAdd {
        /// Language code of the descendant reflex.
        lang: String,
        /// Descendant term text.
        term: String,
        /// Optional Latin-script spelling preserved verbatim from Wiktionary's `roman` field.
        #[serde(default)]
        roman: Option<String>,
        /// Optional Wurda target entry ID.
        #[serde(default)]
        target_id: Option<String>,
        /// Whether attestation is uncertain.
        #[serde(default)]
        uncertain: bool,
        /// Source citation.
        source: CuratedSource,
        /// Review metadata.
        review: CuratedReview,
    },
    /// Sets name or name-element metadata.
    #[serde(rename = "name.set")]
    NameSet {
        /// Full name vs name element.
        kind: CuratedNameKind,
        /// Attested compounding positions.
        #[serde(default)]
        positions: Vec<CuratedPosition>,
        /// Optional compounding stem.
        #[serde(default)]
        compounding_stem: Option<String>,
        /// Optional grammatical gender imposed by the element.
        #[serde(default)]
        gender: Option<CuratedGender>,
        /// Single source citation (per `docs/spec.md` example).
        #[serde(default)]
        source: Option<CuratedSource>,
        /// Multiple source citations.
        #[serde(default)]
        sources: Vec<CuratedSource>,
        /// Review metadata.
        review: CuratedReview,
    },
    /// Marks an existing fact reviewed or verified when its current value matches `expect`.
    #[serde(rename = "review.set")]
    ReviewSet {
        /// Target selector (`entry`, `gender`, `class`, `stems`, `name`, `overrides.<slot>`, or `senses.<id>.glosses.<lang>`).
        target: String,
        /// Expected current fact value (required so upstream value edits mark this change stale).
        expect: ReviewExpect,
        /// Review metadata (must be `reviewed` or `verified`).
        review: CuratedReview,
    },
}

impl CuratedChange {
    fn op_name(&self) -> &'static str {
        match self {
            Self::EntryAdd { .. } => "entry.add",
            Self::EntryMove { .. } => "entry.move",
            Self::EntryRetire { .. } => "entry.retire",
            Self::GlossAdd { .. } => "gloss.add",
            Self::GlossReplace { .. } => "gloss.replace",
            Self::GlossRemove { .. } => "gloss.remove",
            Self::ClassSet { .. } => "class.set",
            Self::GenderSet { .. } => "gender.set",
            Self::StemsSet { .. } => "stems.set",
            Self::OverridesSet { .. } => "overrides.set",
            Self::EtymologyAdd { .. } => "etymology.add",
            Self::EtymologyRemove { .. } => "etymology.remove",
            Self::DescendantAdd { .. } => "descendant.add",
            Self::NameSet { .. } => "name.set",
            Self::ReviewSet { .. } => "review.set",
        }
    }

    fn review(&self) -> &CuratedReview {
        match self {
            Self::EntryAdd { review, .. }
            | Self::EntryMove { review, .. }
            | Self::EntryRetire { review, .. }
            | Self::GlossAdd { review, .. }
            | Self::GlossReplace { review, .. }
            | Self::GlossRemove { review, .. }
            | Self::ClassSet { review, .. }
            | Self::GenderSet { review, .. }
            | Self::StemsSet { review, .. }
            | Self::OverridesSet { review, .. }
            | Self::EtymologyAdd { review, .. }
            | Self::EtymologyRemove { review, .. }
            | Self::DescendantAdd { review, .. }
            | Self::NameSet { review, .. }
            | Self::ReviewSet { review, .. } => review,
        }
    }
}

/// Curated YAML file for a single entry (`curated/<lang>/<slug>-<n>.yaml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CuratedFile {
    /// Target permanent entry ID (`<lang>/<slug>-<n>`).
    pub id: String,
    /// Ordered list of curated changes for this entry.
    pub changes: Vec<CuratedChange>,
}

impl CuratedFile {
    /// Parses a curated YAML file using strict schema, size, tag, and anchor checks.
    pub fn from_yaml_str(input: &str, label: &str) -> Result<Self, CuratedError> {
        let file: Self = parse_yaml_strict(input, label)?;
        parse_entry_id(&file.id)?;
        if file.changes.is_empty() {
            return Err(CuratedError::Yaml {
                path: label.to_owned(),
                reason: "curated file must contain at least one change".to_owned(),
            });
        }
        Ok(file)
    }
}

/// Record summarizing a stale, unreviewed, or unsourced curated change in [`ApplyReport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CuratedChangeRecord {
    /// Target entry ID.
    pub id: String,
    /// Operation name.
    pub op: String,
    /// Spec report error code (`"stale_change"`, `"unreviewed_change"`, or `"unsourced_fact"`).
    pub code: String,
    /// Diagnostic explanation.
    pub detail: String,
}

/// Structured summary returned by [`apply_curated`] and [`apply_curated_on_import`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ApplyReport {
    /// Count of curated changes successfully applied (or idempotently confirmed).
    pub applied: usize,
    /// Curated changes whose upstream target no longer matched (`code == "stale_change"`).
    pub stale: Vec<CuratedChangeRecord>,
    /// Curated changes marked `imported` applied during a preview build (`code == "unreviewed_change"`).
    pub unreviewed: Vec<CuratedChangeRecord>,
    /// Curated changes rejected for missing/unknown sources during a preview build (`code == "unsourced_fact"`).
    pub unsourced: Vec<CuratedChangeRecord>,
    /// Entry IDs added via `entry.add`.
    pub added_entries: Vec<String>,
    /// Entry IDs updated via `entry.move`.
    pub moved_entries: Vec<String>,
    /// Entry IDs retired or redirected via `entry.retire`.
    pub retired_entries: Vec<String>,
    /// New IDs assigned after resolving lifecycle changes during `apply_curated_on_import`.
    pub newly_assigned_ids: Vec<String>,
    /// Existing active rows left unmatched after lifecycle changes during `apply_curated_on_import`.
    pub unmatched: Vec<IdMapEntry>,
    /// Incoming records still held in `pending_new` because unmatched active rows remained.
    pub pending_new: Vec<UnassignedRecord>,
    /// Incoming records held for curation due to ambiguous duplicate keys.
    pub ambiguous_records: Vec<UnassignedRecord>,
}

/// Loads all `*.yaml` curated files from `lang_dir` in deterministic filename order.
pub fn load_curated_dir(lang_dir: &Path, lang: &str) -> Result<Vec<CuratedFile>, CuratedError> {
    if !lang_dir.exists() {
        return Ok(Vec::new());
    }
    let mut paths = Vec::new();
    for entry in fs::read_dir(lang_dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.file_name().and_then(|n| n.to_str()) == Some(".gitkeep") {
            continue;
        }
        if path.is_dir() {
            return Err(CuratedError::Yaml {
                path: path.display().to_string(),
                reason: "unexpected subdirectory inside curated language folder".to_owned(),
            });
        }
        if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
            return Err(CuratedError::Yaml {
                path: path.display().to_string(),
                reason: "curated files must use the .yaml extension".to_owned(),
            });
        }
        paths.push(path);
    }
    paths.sort();

    let mut files = Vec::with_capacity(paths.len());
    let mut seen_ids = BTreeSet::new();
    for path in paths {
        let label = path.display().to_string();
        let raw = read_yaml_bounded(&path)?;
        let parsed = CuratedFile::from_yaml_str(&raw, &label)?;
        let parsed_id = parse_entry_id(&parsed.id)?;
        let expected_stem = format!("{}-{}", parsed_id.slug, parsed_id.number);
        let actual_stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if parsed_id.lang != lang || actual_stem != expected_stem {
            return Err(CuratedError::PathIdMismatch {
                path: label,
                id: parsed.id,
            });
        }
        if !seen_ids.insert(parsed.id.clone()) {
            return Err(CuratedError::DuplicateTargetId(parsed.id));
        }
        files.push(parsed);
    }
    Ok(files)
}

/// Applies curated files in two phases directly over raw `imported` entries:
///
/// 1. Applies `entry.move` and `entry.retire` to a working `IdMap` and resolves any pending
///    (renamed) `ImportedEntry` records whose `(page, pos, etymology_number)` now matches.
/// 2. Builds active `EntryInput`s and applies `entry.add` and all field-level changes.
///
/// In [`BuildMode::Preview`], the caller's `id_map` and `imported` IDs are **never mutated**
/// (a preview map must never be persisted to `ids/<lang>.tsv`). In [`BuildMode::Release`],
/// both `id_map` and `imported` are updated atomically after all validation succeeds.
pub fn apply_curated_on_import(
    files: &[CuratedFile],
    imported: &mut [ImportedEntry],
    id_map: &mut IdMap,
    works: &WorksFile,
    reviewers: &ReviewersFile,
    build_date: &str,
    mode: BuildMode,
) -> Result<(Vec<EntryInput>, ApplyReport), CuratedError> {
    apply_curated_on_import_with_scratch(
        files,
        imported,
        id_map,
        works,
        reviewers,
        build_date,
        mode,
        mode == BuildMode::Release,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_curated_on_import_with_scratch(
    files: &[CuratedFile],
    imported: &mut [ImportedEntry],
    id_map: &mut IdMap,
    works: &WorksFile,
    reviewers: &ReviewersFile,
    build_date: &str,
    mode: BuildMode,
    write_back_map: bool,
) -> Result<(Vec<EntryInput>, ApplyReport), CuratedError> {
    validate_iso_date(build_date)?;
    validate_files_list(files)?;

    let mut working_map = id_map.clone();
    let mut working_imported = imported.to_vec();
    let mut report = ApplyReport::default();

    // Phase 1: ID lifecycle transitions (`entry.move`, `entry.retire`).
    let mut lemma_overrides: BTreeMap<&str, &str> = BTreeMap::new();
    for file in files {
        for change in &file.changes {
            if matches!(
                change,
                CuratedChange::EntryMove { .. } | CuratedChange::EntryRetire { .. }
            ) {
                apply_lifecycle_change(
                    &file.id,
                    change,
                    &mut working_map,
                    reviewers,
                    build_date,
                    mode,
                    &mut report,
                )?;
                if let CuratedChange::EntryMove {
                    new_lemma: Some(new_lemma),
                    ..
                } = change
                {
                    lemma_overrides.insert(file.id.as_str(), new_lemma.as_str());
                }
            }
        }
    }

    // Reconcile pre-assigned IDs with Phase 1 lifecycle updates (`entry.move`, `entry.retire`).
    let incoming_keys: BTreeSet<ImportKey> =
        working_imported.iter().map(|i| i.key.clone()).collect();

    for item in &mut working_imported {
        if item.entry.id.is_empty() {
            continue;
        }
        match working_map.get(&item.entry.id) {
            Some(row) if row.state == IdState::Active => {
                let moved_key = row.import_key();
                if moved_key != item.key {
                    if incoming_keys.contains(&moved_key) {
                        return Err(CuratedError::InvalidOperation {
                            id: row.id.clone(),
                            op: "entry.move".to_owned(),
                            reason: "split collision: upstream still contains a record at the pre-move key alongside the moved page".to_owned(),
                        });
                    }
                    item.entry.id.clear();
                }
            }
            _ => {
                item.entry.id.clear();
            }
        }
    }

    // Re-run ID assignment after lifecycle updates so moved entries resolve and any
    // newly unblocked or still-held pending records are reflected accurately in ApplyReport.
    let mut langs: BTreeSet<String> = BTreeSet::new();
    for item in &working_imported {
        langs.insert(item.entry.lang.clone());
    }
    for lang in langs {
        let mut lang_items: Vec<ImportedEntry> = working_imported
            .iter()
            .filter(|item| item.entry.lang == lang)
            .cloned()
            .collect();
        let assign_report = working_map.assign_ids(&mut lang_items, &lang, build_date)?;
        report
            .newly_assigned_ids
            .extend(assign_report.newly_created);
        report.unmatched.extend(assign_report.unmatched);
        report.pending_new.extend(assign_report.pending_new);
        report
            .ambiguous_records
            .extend(assign_report.ambiguous_records);

        let mut iter = lang_items.into_iter();
        for item in &mut working_imported {
            if item.entry.lang == lang
                && let Some(updated) = iter.next()
            {
                *item = updated;
            }
        }
    }

    let mut working_entries: Vec<EntryInput> = Vec::new();
    let mut seen_entry_ids: BTreeSet<String> = BTreeSet::new();
    for item in &working_imported {
        if !item.entry.id.is_empty()
            && working_map
                .get(&item.entry.id)
                .is_some_and(|r| r.state == IdState::Active)
        {
            if !seen_entry_ids.insert(item.entry.id.clone()) {
                return Err(CuratedError::DuplicateTargetId(item.entry.id.clone()));
            }
            let mut entry = item.entry.clone();
            if let Some(new_lemma) = lemma_overrides.get(entry.id.as_str()) {
                entry.lemma = (*new_lemma).to_owned();
            }
            working_entries.push(entry);
        }
    }

    // Phase 2: `entry.add` and all field-level changes.
    apply_non_lifecycle_files(
        files,
        &mut working_entries,
        &mut working_map,
        works,
        reviewers,
        build_date,
        mode,
        &mut report,
    )?;

    working_entries.sort_by(|a, b| a.id.cmp(&b.id));
    if write_back_map {
        *id_map = working_map;
        imported.clone_from_slice(&working_imported);
    }
    Ok((working_entries, report))
}

/// Validates and applies `files` in file order, then change order, transactionally.
///
/// In [`BuildMode::Preview`], the caller's `id_map` is **never mutated** (lifecycle changes run
/// only on a scratch preview copy that must never be persisted). Neither `entries` nor
/// `id_map` is modified if any validation error occurs.
pub fn apply_curated(
    files: &[CuratedFile],
    entries: &mut Vec<EntryInput>,
    id_map: &mut IdMap,
    works: &WorksFile,
    reviewers: &ReviewersFile,
    build_date: &str,
    mode: BuildMode,
) -> Result<ApplyReport, CuratedError> {
    validate_iso_date(build_date)?;
    validate_files_list(files)?;

    let mut working_entries = entries.clone();
    let mut working_map = id_map.clone();
    let mut report = ApplyReport::default();

    for file in files {
        for change in &file.changes {
            if matches!(
                change,
                CuratedChange::EntryMove { .. } | CuratedChange::EntryRetire { .. }
            ) {
                apply_lifecycle_change(
                    &file.id,
                    change,
                    &mut working_map,
                    reviewers,
                    build_date,
                    mode,
                    &mut report,
                )?;
                if matches!(change, CuratedChange::EntryRetire { .. }) {
                    working_entries.retain(|e| e.id != file.id);
                }
            }
        }
    }

    apply_non_lifecycle_files(
        files,
        &mut working_entries,
        &mut working_map,
        works,
        reviewers,
        build_date,
        mode,
        &mut report,
    )?;

    working_entries.sort_by(|a, b| a.id.cmp(&b.id));
    *entries = working_entries;
    if mode == BuildMode::Release {
        *id_map = working_map;
    }
    Ok(report)
}

fn validate_files_list(files: &[CuratedFile]) -> Result<(), CuratedError> {
    let mut seen_file_ids = BTreeSet::new();
    for file in files {
        parse_entry_id(&file.id)?;
        if file.changes.is_empty() {
            return Err(CuratedError::InvalidOperation {
                id: file.id.clone(),
                op: "file".to_owned(),
                reason: "curated file must contain at least one change".to_owned(),
            });
        }
        if !seen_file_ids.insert(file.id.as_str()) {
            return Err(CuratedError::DuplicateTargetId(file.id.clone()));
        }
    }
    Ok(())
}

fn apply_lifecycle_change(
    id: &str,
    change: &CuratedChange,
    id_map: &mut IdMap,
    reviewers: &ReviewersFile,
    build_date: &str,
    mode: BuildMode,
    report: &mut ApplyReport,
) -> Result<(), CuratedError> {
    let op = change.op_name();
    let rev = convert_review(id, op, change.review(), reviewers, mode, report)?;
    let eff_date = rev.date.as_deref().unwrap_or(build_date);
    match change {
        CuratedChange::EntryMove {
            new_page,
            new_lemma,
            new_pos,
            new_etymology_number,
            reason,
            ..
        } => {
            require_reason(id, op, reason)?;
            let row = id_map
                .get(id)
                .ok_or_else(|| CuratedError::UnknownEntryId(id.to_owned()))?
                .clone();
            if row.state != IdState::Active {
                return Err(CuratedError::EntryNotActive {
                    id: id.to_owned(),
                    state: row.state.to_string(),
                });
            }
            let already_moved = row.page == *new_page
                && new_lemma.as_deref().is_none_or(|l| l == row.lemma)
                && new_pos.as_deref().is_none_or(|p| p == row.pos)
                && new_etymology_number
                    .as_deref()
                    .is_none_or(|e| e == row.etymology_number);
            if !already_moved {
                id_map.move_entry(
                    id,
                    new_page,
                    new_lemma.as_deref(),
                    new_pos.as_deref(),
                    new_etymology_number.as_deref(),
                    eff_date,
                )?;
            }
            report.moved_entries.push(id.to_owned());
            report.applied += 1;
            Ok(())
        }
        CuratedChange::EntryRetire {
            redirect_to,
            reason,
            ..
        } => {
            require_reason(id, op, reason)?;
            let row = id_map
                .get(id)
                .ok_or_else(|| CuratedError::UnknownEntryId(id.to_owned()))?
                .clone();
            if let Some(target) = redirect_to {
                if row.state != IdState::Redirect(target.clone()) {
                    id_map.merge_or_redirect(id, target, eff_date)?;
                }
            } else if row.state != IdState::Retired {
                id_map.retire(id, eff_date)?;
            }
            report.retired_entries.push(id.to_owned());
            report.applied += 1;
            Ok(())
        }
        other => Err(CuratedError::InvalidOperation {
            id: id.to_owned(),
            op: other.op_name().to_owned(),
            reason: "internal lifecycle dispatch mismatch".to_owned(),
        }),
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_non_lifecycle_files(
    files: &[CuratedFile],
    entries: &mut Vec<EntryInput>,
    id_map: &mut IdMap,
    works: &WorksFile,
    reviewers: &ReviewersFile,
    build_date: &str,
    mode: BuildMode,
    report: &mut ApplyReport,
) -> Result<(), CuratedError> {
    for file in files {
        for change in &file.changes {
            match change {
                CuratedChange::EntryMove { .. } | CuratedChange::EntryRetire { .. } => {}
                CuratedChange::EntryAdd { .. } => {
                    apply_entry_add(
                        &file.id, change, entries, id_map, works, reviewers, build_date, mode,
                        report,
                    )?;
                }
                _ => {
                    let op = change.op_name();
                    let rev =
                        convert_review(&file.id, op, change.review(), reviewers, mode, report)?;
                    if let Some(row) = id_map.get(&file.id)
                        && row.state != IdState::Active
                    {
                        return Err(CuratedError::EntryNotActive {
                            id: file.id.clone(),
                            state: row.state.to_string(),
                        });
                    }
                    let Some(entry) = entries.iter_mut().find(|e| e.id == file.id) else {
                        return Err(CuratedError::UnknownEntryId(file.id.clone()));
                    };
                    apply_field_change(
                        entry, &file.id, op, change, works, reviewers, mode, rev, report,
                    )?;
                }
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn apply_entry_add(
    id: &str,
    change: &CuratedChange,
    entries: &mut Vec<EntryInput>,
    id_map: &mut IdMap,
    works: &WorksFile,
    reviewers: &ReviewersFile,
    build_date: &str,
    mode: BuildMode,
    report: &mut ApplyReport,
) -> Result<(), CuratedError> {
    let op = change.op_name();
    let CuratedChange::EntryAdd {
        lemma,
        pos,
        affix,
        gender,
        class,
        stems,
        senses,
        sources,
        review,
    } = change
    else {
        return Err(CuratedError::InvalidOperation {
            id: id.to_owned(),
            op: op.to_owned(),
            reason: "expected entry.add".to_owned(),
        });
    };

    let rev = convert_review(id, op, review, reviewers, mode, report)?;
    if lemma.trim().is_empty() {
        return Err(CuratedError::InvalidOperation {
            id: id.to_owned(),
            op: op.to_owned(),
            reason: "lemma must be non-empty".to_owned(),
        });
    }
    let pos_val = Pos::from(*pos);
    let affix_val = affix.map(AffixKind::from);
    if affix_val.is_some() && pos_val != Pos::X {
        return Err(CuratedError::InvalidOperation {
            id: id.to_owned(),
            op: op.to_owned(),
            reason: "affix is only valid when pos is x".to_owned(),
        });
    }
    if let Some(row) = id_map.get(id) {
        match row.state {
            IdState::Retired => return Err(IdError::RetiredIdReused(id.to_owned()).into()),
            IdState::Redirect(_) => {
                return Err(CuratedError::EntryNotActive {
                    id: id.to_owned(),
                    state: row.state.to_string(),
                });
            }
            IdState::Active if !row.page.is_empty() => {
                return Err(CuratedError::DuplicateTargetId(id.to_owned()));
            }
            IdState::Active => {}
        }
    }
    if entries.iter().any(|e| e.id == id) {
        return Err(CuratedError::DuplicateTargetId(id.to_owned()));
    }

    if sources.is_empty() {
        return handle_source_failure(
            CuratedError::MissingSource {
                id: id.to_owned(),
                op: op.to_owned(),
            },
            id,
            op,
            mode,
            report,
        );
    }

    let mut conv_sources = Vec::with_capacity(sources.len());
    for s in sources {
        match resolve_source(id, op, s, works, mode, report)? {
            Some(src) => conv_sources.push(src),
            None => return Ok(()),
        }
    }

    let mut conv_senses = Vec::with_capacity(senses.len());
    for s in senses {
        let mut glosses = Vec::with_capacity(s.glosses.len());
        for g in &s.glosses {
            if g.text.trim().is_empty() || g.lang.trim().is_empty() {
                return Err(CuratedError::InvalidOperation {
                    id: id.to_owned(),
                    op: op.to_owned(),
                    reason: "gloss lang and text must be non-empty".to_owned(),
                });
            }
            let Some(g_src) = resolve_source(id, op, &g.source, works, mode, report)? else {
                return Ok(());
            };
            glosses.push(GlossInput {
                lang: g.lang.clone(),
                text: g.text.clone(),
                source: g_src,
                review: convert_review(id, op, &g.review, reviewers, mode, report)?,
            });
        }
        conv_senses.push(SenseInput {
            id: s.id.clone(),
            glosses,
            tags: s.tags.clone(),
        });
    }

    let eff_date = rev.date.as_deref().unwrap_or(build_date);
    id_map.register_curated(id, lemma, pos_to_wiktextract(pos_val, affix_val), eff_date)?;

    let primary_src = conv_sources[0].clone();
    let parsed_id = parse_entry_id(id)?;
    entries.push(EntryInput {
        id: id.to_owned(),
        lang: parsed_id.lang.to_owned(),
        lemma: lemma.clone(),
        pos: pos_val,
        affix: affix_val,
        gender: gender.map(|g| FactInput {
            value: Gender::from(g),
            source: primary_src.clone(),
            review: rev.clone(),
        }),
        class: class.as_ref().map(|c| FactInput {
            value: c.clone(),
            source: primary_src.clone(),
            review: rev.clone(),
        }),
        stems: stems.as_ref().map(|st| FactInput {
            value: st.clone(),
            source: primary_src,
            review: rev.clone(),
        }),
        overrides: Vec::new(),
        senses: conv_senses,
        name: None,
        wiktionary_forms: Vec::new(),
        rune_keys: Vec::new(),
        sources: conv_sources,
        review: rev,
        forms: Vec::new(),
        etymology: EtymologyInput::default(),
    });
    report.added_entries.push(id.to_owned());
    report.applied += 1;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn apply_field_change(
    entry: &mut EntryInput,
    id: &str,
    op: &str,
    change: &CuratedChange,
    works: &WorksFile,
    reviewers: &ReviewersFile,
    mode: BuildMode,
    rev: ReviewInput,
    report: &mut ApplyReport,
) -> Result<(), CuratedError> {
    match change {
        CuratedChange::GlossAdd {
            sense,
            lang,
            text,
            tags,
            new_sense,
            source,
            ..
        } => {
            if text.trim().is_empty() || lang.trim().is_empty() {
                return Err(CuratedError::InvalidOperation {
                    id: id.to_owned(),
                    op: op.to_owned(),
                    reason: "gloss text and lang must be non-empty".to_owned(),
                });
            }
            let Some(src) = resolve_source(id, op, source, works, mode, report)? else {
                return Ok(());
            };
            if let Some(s) = entry.senses.iter_mut().find(|s| s.id == *sense) {
                if !s.glosses.iter().any(|g| g.lang == *lang && g.text == *text) {
                    s.glosses.push(GlossInput {
                        lang: lang.clone(),
                        text: text.clone(),
                        source: src,
                        review: rev,
                    });
                }
                report.applied += 1;
            } else if *new_sense {
                entry.senses.push(SenseInput {
                    id: sense.clone(),
                    glosses: vec![GlossInput {
                        lang: lang.clone(),
                        text: text.clone(),
                        source: src,
                        review: rev,
                    }],
                    tags: tags.clone(),
                });
                report.applied += 1;
            } else {
                record_stale(report, id, op, format!("target sense '{sense}' missing"));
            }
        }
        CuratedChange::GlossReplace {
            sense,
            lang,
            expect,
            text,
            source,
            ..
        } => {
            if text.trim().is_empty() || expect.trim().is_empty() {
                return Err(CuratedError::InvalidOperation {
                    id: id.to_owned(),
                    op: op.to_owned(),
                    reason: "expect and replacement gloss text must be non-empty".to_owned(),
                });
            }
            let Some(src) = resolve_source(id, op, source, works, mode, report)? else {
                return Ok(());
            };
            let Some(s) = entry.senses.iter_mut().find(|s| s.id == *sense) else {
                record_stale(report, id, op, format!("sense '{sense}' missing"));
                return Ok(());
            };
            if let Some(idx) = s
                .glosses
                .iter()
                .position(|g| g.lang == *lang && g.text == *expect)
            {
                s.glosses[idx] = GlossInput {
                    lang: lang.clone(),
                    text: text.clone(),
                    source: src,
                    review: rev,
                };
                report.applied += 1;
            } else {
                record_stale(
                    report,
                    id,
                    op,
                    format!("expected gloss '{expect}' in '{sense}' not found"),
                );
            }
        }
        CuratedChange::GlossRemove {
            sense,
            lang,
            expect,
            reason,
            ..
        } => {
            require_reason(id, op, reason)?;
            let Some(s_idx) = entry.senses.iter().position(|s| s.id == *sense) else {
                record_stale(report, id, op, format!("sense '{sense}' missing"));
                return Ok(());
            };
            let before = entry.senses[s_idx].glosses.len();
            entry.senses[s_idx]
                .glosses
                .retain(|g| !(g.lang == *lang && g.text == *expect));
            if entry.senses[s_idx].glosses.len() == before {
                record_stale(
                    report,
                    id,
                    op,
                    format!("gloss '{expect}' not found in '{sense}'"),
                );
            } else {
                if entry.senses[s_idx].glosses.is_empty() {
                    entry.senses.remove(s_idx);
                }
                report.applied += 1;
            }
        }
        CuratedChange::ClassSet { class, source, .. } => {
            if class.trim().is_empty() {
                return Err(CuratedError::InvalidOperation {
                    id: id.to_owned(),
                    op: op.to_owned(),
                    reason: "class ID must be non-empty".to_owned(),
                });
            }
            let Some(src) = resolve_source(id, op, source, works, mode, report)? else {
                return Ok(());
            };
            entry.class = Some(FactInput {
                value: class.clone(),
                source: src,
                review: rev,
            });
            report.applied += 1;
        }
        CuratedChange::GenderSet { gender, source, .. } => {
            let Some(src) = resolve_source(id, op, source, works, mode, report)? else {
                return Ok(());
            };
            entry.gender = Some(FactInput {
                value: Gender::from(*gender),
                source: src,
                review: rev,
            });
            report.applied += 1;
        }
        CuratedChange::StemsSet { stems, source, .. } => {
            if stems.is_empty() || stems.iter().any(|s| s.trim().is_empty()) {
                return Err(CuratedError::InvalidOperation {
                    id: id.to_owned(),
                    op: op.to_owned(),
                    reason: "stems must be non-empty strings".to_owned(),
                });
            }
            let Some(src) = resolve_source(id, op, source, works, mode, report)? else {
                return Ok(());
            };
            entry.stems = Some(FactInput {
                value: stems.clone(),
                source: src,
                review: rev,
            });
            report.applied += 1;
        }
        CuratedChange::OverridesSet { overrides, .. } => {
            if overrides.is_empty() {
                return handle_source_failure(
                    CuratedError::MissingSource {
                        id: id.to_owned(),
                        op: op.to_owned(),
                    },
                    id,
                    op,
                    mode,
                    report,
                );
            }
            let mut staged = Vec::with_capacity(overrides.len());
            for ov in overrides {
                if ov.slot.trim().is_empty() {
                    return Err(CuratedError::InvalidOperation {
                        id: id.to_owned(),
                        op: op.to_owned(),
                        reason: "override slot must be non-empty".to_owned(),
                    });
                }
                if matches!(ov.kind, CuratedOverrideKind::Defective) && ov.form.is_some() {
                    return Err(CuratedError::InvalidOperation {
                        id: id.to_owned(),
                        op: op.to_owned(),
                        reason: "defective override must not carry a form string".to_owned(),
                    });
                }
                if !matches!(ov.kind, CuratedOverrideKind::Defective)
                    && ov.form.as_deref().is_none_or(|f| f.trim().is_empty())
                {
                    return Err(CuratedError::InvalidOperation {
                        id: id.to_owned(),
                        op: op.to_owned(),
                        reason: format!("override on slot '{}' requires a form", ov.slot),
                    });
                }
                let ov_rev = match &ov.review {
                    Some(r) => convert_review(id, op, r, reviewers, mode, report)?,
                    None => rev.clone(),
                };
                let Some(src) = resolve_source(id, op, &ov.source, works, mode, report)? else {
                    return Ok(());
                };
                staged.push(FormOverrideInput {
                    kind: OverrideKind::from(ov.kind),
                    slot: ov.slot.clone(),
                    form: ov.form.clone(),
                    source: src,
                    review: ov_rev,
                });
            }
            for ov in staged {
                entry.overrides.retain(|existing| existing.slot != ov.slot);
                entry.overrides.push(ov);
            }
            entry.overrides.sort_by(|a, b| a.slot.cmp(&b.slot));
            report.applied += 1;
        }
        CuratedChange::EtymologyAdd {
            relation,
            lang,
            term,
            gloss,
            target_id,
            source,
            ..
        } => {
            if lang.trim().is_empty() {
                return Err(CuratedError::InvalidOperation {
                    id: id.to_owned(),
                    op: op.to_owned(),
                    reason: "etymology link lang must be non-empty".to_owned(),
                });
            }
            let Some(src) = resolve_source(id, op, source, works, mode, report)? else {
                return Ok(());
            };
            let link = EtymologyLinkInput {
                relation: EtymologyRelation::from(*relation),
                lang: lang.clone(),
                term: term.clone(),
                gloss: gloss.clone(),
                target_id: target_id.clone(),
                source: src,
                review: rev,
            };
            if !entry.etymology.links.contains(&link) {
                entry.etymology.links.push(link);
            }
            report.applied += 1;
        }
        CuratedChange::EtymologyRemove {
            relation,
            lang,
            term,
            reason,
            ..
        } => {
            require_reason(id, op, reason)?;
            if term.trim().is_empty() {
                return Err(CuratedError::InvalidOperation {
                    id: id.to_owned(),
                    op: op.to_owned(),
                    reason: "etymology.remove requires non-empty term".to_owned(),
                });
            }
            let rel = EtymologyRelation::from(*relation);
            let before = entry.etymology.links.len();
            entry.etymology.links.retain(|l| {
                !(l.relation == rel && l.lang == *lang && l.term.as_deref() == Some(term.as_str()))
            });
            if entry.etymology.links.len() == before {
                record_stale(
                    report,
                    id,
                    op,
                    format!("matching etymology link ({lang} '{term}') absent"),
                );
            } else {
                report.applied += 1;
            }
        }
        CuratedChange::DescendantAdd {
            lang,
            term,
            roman,
            target_id,
            uncertain,
            source,
            ..
        } => {
            if lang.trim().is_empty() || term.trim().is_empty() {
                return Err(CuratedError::InvalidOperation {
                    id: id.to_owned(),
                    op: op.to_owned(),
                    reason: "descendant lang and term must be non-empty".to_owned(),
                });
            }
            let Some(src) = resolve_source(id, op, source, works, mode, report)? else {
                return Ok(());
            };
            let desc = DescendantInput {
                lang: lang.clone(),
                term: term.clone(),
                roman: roman
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                target_id: target_id.clone(),
                uncertain: *uncertain,
                source: src,
                review: rev,
                children: Vec::new(),
            };
            if !entry.etymology.descendants.contains(&desc) {
                entry.etymology.descendants.push(desc);
            }
            report.applied += 1;
        }
        CuratedChange::NameSet {
            kind,
            positions,
            compounding_stem,
            gender,
            source,
            sources,
            ..
        } => {
            let total_sources = usize::from(source.is_some()) + sources.len();
            if total_sources == 0 {
                return handle_source_failure(
                    CuratedError::MissingSource {
                        id: id.to_owned(),
                        op: op.to_owned(),
                    },
                    id,
                    op,
                    mode,
                    report,
                );
            }
            let mut combined = Vec::with_capacity(total_sources);
            if let Some(s) = source {
                let Some(src) = resolve_source(id, op, s, works, mode, report)? else {
                    return Ok(());
                };
                combined.push(src);
            }
            for s in sources {
                let Some(src) = resolve_source(id, op, s, works, mode, report)? else {
                    return Ok(());
                };
                combined.push(src);
            }
            entry.name = Some(NameInput {
                kind: NameKind::from(*kind),
                positions: positions.iter().copied().map(Position::from).collect(),
                compounding_stem: compounding_stem.clone(),
                gender: gender.map(Gender::from),
                sources: combined,
                review: rev,
            });
            report.applied += 1;
        }
        CuratedChange::ReviewSet { target, expect, .. } => {
            if rev.status == ReviewStatus::Imported {
                return Err(CuratedError::InvalidReview {
                    id: id.to_owned(),
                    reason: "review.set must set status to reviewed or verified".to_owned(),
                });
            }
            if apply_review_target(entry, target, expect, rev) {
                report.applied += 1;
            } else {
                record_stale(
                    report,
                    id,
                    op,
                    format!("review target '{target}' missing or value does not match expect"),
                );
            }
        }
        other => {
            return Err(CuratedError::InvalidOperation {
                id: id.to_owned(),
                op: other.op_name().to_owned(),
                reason: "unexpected non-field operation".to_owned(),
            });
        }
    }
    Ok(())
}

fn apply_review_target(
    entry: &mut EntryInput,
    target: &str,
    expect: &ReviewExpect,
    rev: ReviewInput,
) -> bool {
    match target {
        "entry" => {
            if matches!(expect, ReviewExpect::Text(t) if t == &entry.lemma) {
                entry.review = rev;
                true
            } else {
                false
            }
        }
        "gender" => {
            let Some(fact) = entry.gender.as_mut() else {
                return false;
            };
            let label = match fact.value {
                Gender::Masc => "Masc",
                Gender::Fem => "Fem",
                Gender::Neut => "Neut",
            };
            if matches!(expect, ReviewExpect::Text(t) if t == label) {
                fact.review = rev;
                true
            } else {
                false
            }
        }
        "class" => {
            let Some(fact) = entry.class.as_mut() else {
                return false;
            };
            if matches!(expect, ReviewExpect::Text(t) if t == &fact.value) {
                fact.review = rev;
                true
            } else {
                false
            }
        }
        "stems" => {
            let Some(fact) = entry.stems.as_mut() else {
                return false;
            };
            let matches_expect = match expect {
                ReviewExpect::List(list) => list == &fact.value,
                ReviewExpect::Text(t) => t == &fact.value.join(","),
            };
            if matches_expect {
                fact.review = rev;
                true
            } else {
                false
            }
        }
        "name" => {
            let Some(name) = entry.name.as_mut() else {
                return false;
            };
            let label = match name.kind {
                NameKind::Name => "name",
                NameKind::Element => "element",
            };
            if matches!(expect, ReviewExpect::Text(t) if t == label) {
                name.review = rev;
                true
            } else {
                false
            }
        }
        _ => {
            if let Some(slot) = target.strip_prefix("overrides.") {
                let ReviewExpect::Text(exp) = expect else {
                    return false;
                };
                let mut matched = false;
                for ov in &mut entry.overrides {
                    let current = ov.form.as_deref().unwrap_or("defective");
                    if ov.slot == slot && current == exp {
                        ov.review = rev.clone();
                        matched = true;
                    }
                }
                return matched;
            }
            if let Some(rest) = target.strip_prefix("senses.")
                && let Some((sense_id, tail)) = rest.split_once(".glosses.")
                && let Some(sense) = entry.senses.iter_mut().find(|s| s.id == sense_id)
            {
                let ReviewExpect::Text(exp) = expect else {
                    return false;
                };
                let mut matched = false;
                for g in &mut sense.glosses {
                    if g.lang == tail && g.text == *exp {
                        g.review = rev.clone();
                        matched = true;
                    }
                }
                return matched;
            }
            false
        }
    }
}

fn resolve_source(
    id: &str,
    op: &str,
    src: &CuratedSource,
    works: &WorksFile,
    mode: BuildMode,
    report: &mut ApplyReport,
) -> Result<Option<SourceInput>, CuratedError> {
    match convert_source_checked(id, op, src, works) {
        Ok(source) => Ok(Some(source)),
        Err(err) => {
            handle_source_failure(err, id, op, mode, report)?;
            Ok(None)
        }
    }
}

fn handle_source_failure(
    err: CuratedError,
    id: &str,
    op: &str,
    mode: BuildMode,
    report: &mut ApplyReport,
) -> Result<(), CuratedError> {
    match mode {
        BuildMode::Release => Err(err),
        BuildMode::Preview => {
            report.unsourced.push(CuratedChangeRecord {
                id: id.to_owned(),
                op: op.to_owned(),
                code: err.code().to_owned(),
                detail: err.to_string(),
            });
            Ok(())
        }
    }
}

fn convert_source_checked(
    id: &str,
    op: &str,
    src: &CuratedSource,
    works: &WorksFile,
) -> Result<SourceInput, CuratedError> {
    match src {
        CuratedSource::Work(w) => {
            if w.work.trim().is_empty() || w.locator.trim().is_empty() {
                return Err(CuratedError::MissingSource {
                    id: id.to_owned(),
                    op: op.to_owned(),
                });
            }
            if !works.works.contains_key(&w.work) {
                return Err(CuratedError::UnknownWork {
                    id: id.to_owned(),
                    work: w.work.clone(),
                });
            }
            Ok(SourceInput::Work {
                work: w.work.clone(),
                locator: w.locator.clone(),
            })
        }
        CuratedSource::Inscription(ins) => {
            if ins.inscription.trim().is_empty() {
                return Err(CuratedError::MissingSource {
                    id: id.to_owned(),
                    op: op.to_owned(),
                });
            }
            Ok(SourceInput::Inscription {
                inscription: ins.inscription.clone(),
            })
        }
    }
}

fn convert_review(
    id: &str,
    op: &str,
    rev: &CuratedReview,
    reviewers: &ReviewersFile,
    mode: BuildMode,
    report: &mut ApplyReport,
) -> Result<ReviewInput, CuratedError> {
    let status = ReviewStatus::from(rev.status);

    if let Some(raw_by) = rev.by.as_deref() {
        let by = raw_by.trim();
        if by.is_empty() || !reviewers.reviewers.contains_key(by) {
            return Err(CuratedError::InvalidReview {
                id: id.to_owned(),
                reason: format!(
                    "unknown or empty reviewer key '{raw_by}' not found in reviewers.yaml"
                ),
            });
        }
    }

    if status != ReviewStatus::Imported {
        let Some(by) = rev.by.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            return Err(CuratedError::InvalidReview {
                id: id.to_owned(),
                reason: "reviewed/verified status requires non-empty 'by' reviewer key".to_owned(),
            });
        };
        let _ = by;
        let Some(date) = rev.date.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            return Err(CuratedError::InvalidReview {
                id: id.to_owned(),
                reason: "reviewed/verified status requires 'date'".to_owned(),
            });
        };
        validate_iso_date(date)?;
    } else if let Some(date) = rev.date.as_deref() {
        validate_iso_date(date)?;
    }

    if status == ReviewStatus::Imported {
        match mode {
            BuildMode::Release => {
                return Err(CuratedError::UnreviewedChangeInRelease {
                    id: id.to_owned(),
                    op: op.to_owned(),
                });
            }
            BuildMode::Preview => {
                report.unreviewed.push(CuratedChangeRecord {
                    id: id.to_owned(),
                    op: op.to_owned(),
                    code: "unreviewed_change".to_owned(),
                    detail: "review status is imported".to_owned(),
                });
            }
        }
    }

    Ok(ReviewInput {
        status,
        by: rev.by.clone(),
        date: rev.date.clone(),
    })
}

fn pos_to_wiktextract(pos: Pos, affix: Option<AffixKind>) -> &'static str {
    match (pos, affix) {
        (Pos::Noun, _) => "noun",
        (Pos::Propn, _) => "name",
        (Pos::Verb, _) => "verb",
        (Pos::Adj, _) => "adj",
        (Pos::Adv, _) => "adv",
        (Pos::Pron, _) => "pron",
        (Pos::Det, _) => "det",
        (Pos::Num, _) => "num",
        (Pos::Adp, _) => "prep",
        (Pos::Cconj, _) => "conj",
        (Pos::Part, _) => "particle",
        (Pos::Intj, _) => "intj",
        (Pos::X, Some(AffixKind::Prefix)) => "prefix",
        (Pos::X, Some(AffixKind::Suffix)) => "suffix",
        (Pos::X, None) => "affix",
    }
}

fn require_reason(id: &str, op: &str, reason: &str) -> Result<(), CuratedError> {
    if reason.trim().is_empty() {
        return Err(CuratedError::MissingReason {
            id: id.to_owned(),
            op: op.to_owned(),
        });
    }
    Ok(())
}

fn record_stale(report: &mut ApplyReport, id: &str, op: &str, detail: String) {
    report.stale.push(CuratedChangeRecord {
        id: id.to_owned(),
        op: op.to_owned(),
        code: "stale_change".to_owned(),
        detail,
    });
}

fn default_en() -> String {
    "en".to_owned()
}

pub(crate) fn read_yaml_bounded(path: &Path) -> Result<String, CuratedError> {
    let label = path.display().to_string();
    let meta = fs::metadata(path)?;
    if meta.len() > MAX_CURATED_YAML_BYTES as u64 {
        return Err(CuratedError::Yaml {
            path: label,
            reason: format!("file exceeds {MAX_CURATED_YAML_BYTES} byte limit"),
        });
    }
    let file = fs::File::open(path)?;
    let mut buf = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_CURATED_YAML_BYTES as u64 + 1)
        .read_to_end(&mut buf)?;
    if buf.len() > MAX_CURATED_YAML_BYTES {
        return Err(CuratedError::Yaml {
            path: label,
            reason: format!("file exceeds {MAX_CURATED_YAML_BYTES} byte limit"),
        });
    }
    String::from_utf8(buf).map_err(|err| CuratedError::Yaml {
        path: label,
        reason: format!("invalid UTF-8: {err}"),
    })
}

pub(crate) fn parse_yaml_strict<T: serde::de::DeserializeOwned>(
    input: &str,
    label: &str,
) -> Result<T, CuratedError> {
    if input.len() > MAX_CURATED_YAML_BYTES {
        return Err(CuratedError::Yaml {
            path: label.to_owned(),
            reason: format!("YAML input exceeds {MAX_CURATED_YAML_BYTES} byte limit"),
        });
    }

    // Pre-scan parser events so every tag (including core tags like `!!str`),
    // anchor, and alias is rejected without false positives on quoted strings.
    let mut parser = Parser::new_from_str(input);
    for item in parser.by_ref() {
        let (event, _span) = item.map_err(|err| CuratedError::Yaml {
            path: label.to_owned(),
            reason: err.to_string(),
        })?;
        match event {
            Event::Scalar { tag, anchor_id, .. }
            | Event::SequenceStart { tag, anchor_id, .. }
            | Event::MappingStart { tag, anchor_id, .. } => {
                if tag.is_some() {
                    return Err(CuratedError::Yaml {
                        path: label.to_owned(),
                        reason: "YAML tags are forbidden in curated files".to_owned(),
                    });
                }
                if anchor_id != 0 {
                    return Err(CuratedError::Yaml {
                        path: label.to_owned(),
                        reason: "YAML anchors are forbidden in curated files".to_owned(),
                    });
                }
            }
            Event::Alias { .. } | Event::UnresolvedAlias { .. } => {
                return Err(CuratedError::Yaml {
                    path: label.to_owned(),
                    reason: "YAML aliases are forbidden in curated files".to_owned(),
                });
            }
            _ => {}
        }
    }

    let options = serde_saphyr::options! {
        duplicate_keys: DuplicateKeyPolicy::Error,
        merge_keys: MergeKeyPolicy::Error,
        reject_unsupported_tags: true,
        reject_tagged_field_names: true,
        no_schema: true,
        budget: serde_saphyr::budget! {
            max_anchors: 0,
            max_aliases: 0,
            max_documents: 1,
            max_merge_keys: 0,
        },
    };
    serde_saphyr::from_str_with_options(input, options).map_err(|err| CuratedError::Yaml {
        path: label.to_owned(),
        reason: err.to_string(),
    })
}
