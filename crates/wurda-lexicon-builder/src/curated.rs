//! Curated layer YAML schema, strict validation, and deterministic `apply` step.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_saphyr::options::{DuplicateKeyPolicy, MergeKeyPolicy};
use thiserror::Error;
use wurda_lexicon::{
    AffixKind, EtymologyRelation, Gender, NameKind, OverrideKind, Pos, Position, ReviewStatus,
};

use crate::ids::{IdError, IdMap, IdState, parse_entry_id, validate_iso_date};
use crate::pack_writer::{
    DescendantInput, EntryInput, EtymologyInput, EtymologyLinkInput, FactInput, FormOverrideInput,
    GlossInput, NameInput, ReviewInput, SenseInput, SourceInput,
};

/// Build strictness controlling whether `imported` curated changes are accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildMode {
    /// Applies all structurally valid curated changes and records unreviewed ones in `ApplyReport`.
    Preview,
    /// Rejects any curated change whose review status is still `imported`.
    Release,
}

/// Errors returned while loading, validating, or applying curated YAML files.
#[derive(Debug, Error)]
pub enum CuratedError {
    /// Filesystem I/O failure.
    #[error("curated layer I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// YAML syntax, tag, anchor, duplicate key, or schema failure.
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

    /// Linguistic fact added or replaced without a source citation.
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
    /// Parses `sources/works.yaml` with strict schema, tag, and anchor checks.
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

    /// Loads `sources/works.yaml` from disk.
    pub fn from_path(path: &Path) -> Result<Self, CuratedError> {
        let raw = fs::read_to_string(path)?;
        Self::from_yaml_str(&raw, &path.display().to_string())
    }
}

/// Entry in `reviewers.yaml` describing an authorized reviewer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewerEntry {
    /// Display name (or handle with consent).
    pub name: String,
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
    /// Parses `reviewers.yaml` with strict schema, tag, and anchor checks.
    pub fn from_yaml_str(input: &str, label: &str) -> Result<Self, CuratedError> {
        let parsed: Self = parse_yaml_strict(input, label)?;
        for (key, rev) in &parsed.reviewers {
            if key.trim().is_empty() || rev.name.trim().is_empty() {
                return Err(CuratedError::Yaml {
                    path: label.to_owned(),
                    reason: format!("empty key or name for reviewer '{key}'"),
                });
            }
        }
        Ok(parsed)
    }

    /// Loads `reviewers.yaml` from disk.
    pub fn from_path(path: &Path) -> Result<Self, CuratedError> {
        let raw = fs::read_to_string(path)?;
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
    /// Reviewer key listed in `reviewers.yaml` (required for `reviewed`/`verified`).
    #[serde(default)]
    pub by: Option<String>,
    /// ISO-8601 `YYYY-MM-DD` date (required for `reviewed`/`verified`).
    #[serde(default)]
    pub date: Option<String>,
}

/// Wiktionary source block inside YAML.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CuratedWiktionarySource {
    /// Wiktionary page title.
    pub page: String,
    /// Canonical page URL.
    pub url: String,
    /// Dump date string.
    pub dump_date: String,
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
    pub inscription: String,
}

/// Wiktionary source wrapper (`{ wiktionary: { ... } }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CuratedWiktionaryWrapper {
    /// Wiktionary citation details.
    pub wiktionary: CuratedWiktionarySource,
}

/// Polymorphic curated source block matching `docs/spec.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CuratedSource {
    /// Scholarly work citation referencing `sources/works.yaml`.
    Work(CuratedWorkSource),
    /// Runic inscription citation.
    Inscription(CuratedInscriptionSource),
    /// Wiktionary page citation.
    Wiktionary(CuratedWiktionaryWrapper),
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

/// Grammatical gender enum for curated YAML (`Masc`/`Fem`/`Neut`, matching `docs/spec.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[allow(missing_docs)]
pub enum CuratedGender {
    #[serde(alias = "masc")]
    Masc,
    #[serde(alias = "fem")]
    Fem,
    #[serde(alias = "neut")]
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

/// Name kind enum for curated YAML (`name`/`full` / `element`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(missing_docs)]
pub enum CuratedNameKind {
    #[serde(alias = "full")]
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

/// Compounding position enum for curated YAML (`first` / `second`).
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

/// Override kind enum for curated YAML (`form`/`replace`, `addition`/`add`, `defective`, `full_table`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(missing_docs)]
pub enum CuratedOverrideKind {
    #[serde(alias = "replace")]
    Form,
    #[serde(alias = "add")]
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

/// Etymology relation enum for curated YAML.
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
    /// Override behavior (`replace`, `add`, or `defective`).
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
        /// Source citations justifying the new entry.
        #[serde(default)]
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
    /// Redirects a merged entry ID to a surviving entry ID.
    #[serde(rename = "entry.merge")]
    EntryMerge {
        /// Surviving permanent target entry ID.
        target: String,
        /// Non-empty rationale.
        reason: String,
        /// Review metadata.
        review: CuratedReview,
    },
    /// Permanently retires an entry ID (optionally recording a redirect target).
    #[serde(rename = "entry.retire")]
    EntryRetire {
        /// Optional replacement entry ID.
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
    /// Replaces an existing gloss (detected stale if target `sense` or `expect` is absent).
    #[serde(rename = "gloss.replace")]
    GlossReplace {
        /// Target sense identifier.
        sense: String,
        /// Target language code (defaults to `"en"`).
        #[serde(default = "default_en")]
        lang: String,
        /// Expected upstream gloss text being replaced (for stale detection).
        #[serde(default)]
        expect: Option<String>,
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
    /// Sets or replaces per-slot Morphology overrides (`forms.set` / `overrides.set`).
    #[serde(rename = "overrides.set", alias = "forms.set")]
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
    /// Removes a matching etymology link (detected stale if absent).
    #[serde(rename = "etymology.remove")]
    EtymologyRemove {
        /// Relationship kind to match.
        relation: CuratedEtymologyRelation,
        /// Language code to match.
        lang: String,
        /// Optional term to match.
        #[serde(default)]
        term: Option<String>,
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
    /// Marks an existing fact as reviewed or verified without changing its value.
    #[serde(rename = "review.set")]
    ReviewSet {
        /// Target selector (for example `"entry"`, `"gender"`, `"class"`, `"stems"`, `"name"`, or `"senses.s1.glosses.en"`).
        target: String,
        /// Review metadata (must be `reviewed` or `verified`).
        review: CuratedReview,
    },
}

impl CuratedChange {
    fn op_name(&self) -> &'static str {
        match self {
            Self::EntryAdd { .. } => "entry.add",
            Self::EntryMove { .. } => "entry.move",
            Self::EntryMerge { .. } => "entry.merge",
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
            | Self::EntryMerge { review, .. }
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
    /// Parses a curated YAML file using strict schema, tag, and anchor checks.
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

/// Record summarizing a stale or unreviewed curated change in [`ApplyReport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CuratedChangeRecord {
    /// Target entry ID.
    pub id: String,
    /// Operation name.
    pub op: String,
    /// Diagnostic explanation.
    pub detail: String,
}

/// Structured summary returned by [`apply_curated`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ApplyReport {
    /// Count of curated changes successfully applied (or idempotently confirmed).
    pub applied: usize,
    /// Curated changes whose upstream target no longer matched (not applied).
    pub stale: Vec<CuratedChangeRecord>,
    /// Curated changes marked `imported` applied during a preview build.
    pub unreviewed: Vec<CuratedChangeRecord>,
    /// Entry IDs added via `entry.add`.
    pub added_entries: Vec<String>,
    /// Entry IDs updated via `entry.move`.
    pub moved_entries: Vec<String>,
    /// Entry IDs retired or merged via `entry.retire` or `entry.merge`.
    pub retired_or_merged: Vec<String>,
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
        let raw = fs::read_to_string(&path)?;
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

/// Validates and applies `files` in file order, then change order, transactionally.
///
/// Neither `entries` nor `id_map` is modified if any validation error occurs.
pub fn apply_curated(
    files: &[CuratedFile],
    entries: &mut Vec<EntryInput>,
    id_map: &mut IdMap,
    works: &WorksFile,
    reviewers: &ReviewersFile,
    mode: BuildMode,
) -> Result<ApplyReport, CuratedError> {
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

    let mut next_entries = entries.clone();
    let mut next_id_map = id_map.clone();
    let mut report = ApplyReport::default();

    for file in files {
        for change in &file.changes {
            apply_single_change(
                &file.id,
                change,
                &mut next_entries,
                &mut next_id_map,
                works,
                reviewers,
                mode,
                &mut report,
            )?;
        }
    }

    next_entries.sort_by(|a, b| a.id.cmp(&b.id));
    *entries = next_entries;
    *id_map = next_id_map;
    Ok(report)
}

#[allow(clippy::too_many_arguments)]
fn apply_single_change(
    id: &str,
    change: &CuratedChange,
    entries: &mut Vec<EntryInput>,
    id_map: &mut IdMap,
    works: &WorksFile,
    reviewers: &ReviewersFile,
    mode: BuildMode,
    report: &mut ApplyReport,
) -> Result<(), CuratedError> {
    let op = change.op_name();
    let rev = convert_review(id, op, change.review(), reviewers, mode, report)?;

    match change {
        CuratedChange::EntryAdd {
            lemma,
            pos,
            affix,
            gender,
            class,
            stems,
            senses,
            sources,
            ..
        } => {
            if lemma.trim().is_empty() {
                return Err(CuratedError::InvalidOperation {
                    id: id.to_owned(),
                    op: op.to_owned(),
                    reason: "lemma must be non-empty".to_owned(),
                });
            }
            if sources.is_empty() {
                return Err(CuratedError::MissingSource {
                    id: id.to_owned(),
                    op: op.to_owned(),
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
            let pos_str = serde_json::to_string(&pos)
                .map(|s| s.trim_matches('"').to_owned())
                .unwrap_or_else(|_| "x".to_owned());
            let add_date = rev.date.as_deref().unwrap_or("1970-01-01");
            validate_iso_date(add_date)?;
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
            id_map.register_curated(id, lemma, &pos_str, add_date)?;
            let conv_sources = sources
                .iter()
                .map(|s| convert_source(id, op, s, works))
                .collect::<Result<Vec<_>, _>>()?;
            let primary_src = conv_sources[0].clone();
            let parsed_id = parse_entry_id(id)?;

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
                    glosses.push(GlossInput {
                        lang: g.lang.clone(),
                        text: g.text.clone(),
                        source: convert_source(id, op, &g.source, works)?,
                        review: convert_review(id, op, &g.review, reviewers, mode, report)?,
                    });
                }
                conv_senses.push(SenseInput {
                    id: s.id.clone(),
                    glosses,
                    tags: s.tags.clone(),
                });
            }

            let entry = EntryInput {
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
                    source: primary_src.clone(),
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
            };
            entries.push(entry);
            report.added_entries.push(id.to_owned());
            report.applied += 1;
            return Ok(());
        }
        CuratedChange::EntryMove {
            new_page,
            new_lemma,
            new_pos,
            new_etymology_number,
            reason,
            review,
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
            let date = review.date.as_deref().unwrap_or(&row.date).to_owned();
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
                    &date,
                )?;
            }
            report.moved_entries.push(id.to_owned());
            report.applied += 1;
            return Ok(());
        }
        CuratedChange::EntryMerge {
            target,
            reason,
            review,
        } => {
            require_reason(id, op, reason)?;
            let row = id_map
                .get(id)
                .ok_or_else(|| CuratedError::UnknownEntryId(id.to_owned()))?
                .clone();
            let date = review.date.as_deref().unwrap_or(&row.date).to_owned();
            if row.state != IdState::Redirect(target.clone()) {
                id_map.merge_or_redirect(id, target, &date)?;
            }
            entries.retain(|e| e.id != id);
            report.retired_or_merged.push(id.to_owned());
            report.applied += 1;
            return Ok(());
        }
        CuratedChange::EntryRetire {
            redirect_to,
            reason,
            review,
        } => {
            require_reason(id, op, reason)?;
            let row = id_map
                .get(id)
                .ok_or_else(|| CuratedError::UnknownEntryId(id.to_owned()))?
                .clone();
            let date = review.date.as_deref().unwrap_or(&row.date).to_owned();
            if let Some(target) = redirect_to {
                if row.state != IdState::Redirect(target.clone()) {
                    id_map.merge_or_redirect(id, target, &date)?;
                }
            } else if row.state != IdState::Retired {
                id_map.retire(id, &date)?;
            }
            entries.retain(|e| e.id != id);
            report.retired_or_merged.push(id.to_owned());
            report.applied += 1;
            return Ok(());
        }
        _ => {}
    }

    // All remaining field-level changes require an active known entry in `entries`.
    if let Some(row) = id_map.get(id)
        && row.state != IdState::Active
    {
        return Err(CuratedError::EntryNotActive {
            id: id.to_owned(),
            state: row.state.to_string(),
        });
    }
    let Some(entry) = entries.iter_mut().find(|e| e.id == id) else {
        return Err(CuratedError::UnknownEntryId(id.to_owned()));
    };

    apply_field_change(entry, id, op, change, works, reviewers, rev, report)
}

#[allow(clippy::too_many_arguments)]
fn apply_field_change(
    entry: &mut EntryInput,
    id: &str,
    op: &str,
    change: &CuratedChange,
    works: &WorksFile,
    reviewers: &ReviewersFile,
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
            let src = convert_source(id, op, source, works)?;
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
            if text.trim().is_empty() {
                return Err(CuratedError::InvalidOperation {
                    id: id.to_owned(),
                    op: op.to_owned(),
                    reason: "replacement gloss text must be non-empty".to_owned(),
                });
            }
            let src = convert_source(id, op, source, works)?;
            let Some(s) = entry.senses.iter_mut().find(|s| s.id == *sense) else {
                record_stale(report, id, op, format!("sense '{sense}' missing"));
                return Ok(());
            };
            let pos = if let Some(exp) = expect {
                s.glosses
                    .iter()
                    .position(|g| g.lang == *lang && g.text == *exp)
            } else {
                s.glosses.iter().position(|g| g.lang == *lang)
            };
            if let Some(idx) = pos {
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
                    format!("target gloss in '{sense}' not found"),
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
            entry.class = Some(FactInput {
                value: class.clone(),
                source: convert_source(id, op, source, works)?,
                review: rev,
            });
            report.applied += 1;
        }
        CuratedChange::GenderSet { gender, source, .. } => {
            entry.gender = Some(FactInput {
                value: Gender::from(*gender),
                source: convert_source(id, op, source, works)?,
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
            entry.stems = Some(FactInput {
                value: stems.clone(),
                source: convert_source(id, op, source, works)?,
                review: rev,
            });
            report.applied += 1;
        }
        CuratedChange::OverridesSet { overrides, review } => {
            if overrides.is_empty() {
                return Err(CuratedError::MissingSource {
                    id: id.to_owned(),
                    op: op.to_owned(),
                });
            }
            for ov in overrides {
                if ov.slot.trim().is_empty() {
                    return Err(CuratedError::InvalidOperation {
                        id: id.to_owned(),
                        op: op.to_owned(),
                        reason: "override slot must be non-empty".to_owned(),
                    });
                }
                let src = convert_source(id, op, &ov.source, works)?;
                let ov_rev = match &ov.review {
                    Some(r) => convert_review_no_report(id, op, r, reviewers)?,
                    None => rev.clone(),
                };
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
                let _ = review;
                entry.overrides.retain(|existing| existing.slot != ov.slot);
                entry.overrides.push(FormOverrideInput {
                    kind: OverrideKind::from(ov.kind),
                    slot: ov.slot.clone(),
                    form: ov.form.clone(),
                    source: src,
                    review: ov_rev,
                });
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
            let link = EtymologyLinkInput {
                relation: EtymologyRelation::from(*relation),
                lang: lang.clone(),
                term: term.clone(),
                gloss: gloss.clone(),
                target_id: target_id.clone(),
                source: convert_source(id, op, source, works)?,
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
            let rel = EtymologyRelation::from(*relation);
            let before = entry.etymology.links.len();
            entry.etymology.links.retain(|l| {
                !(l.relation == rel && l.lang == *lang && (term.is_none() || l.term == *term))
            });
            if entry.etymology.links.len() == before {
                record_stale(
                    report,
                    id,
                    op,
                    format!("matching etymology link ({lang}) absent"),
                );
            } else {
                report.applied += 1;
            }
        }
        CuratedChange::DescendantAdd {
            lang,
            term,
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
            let desc = DescendantInput {
                lang: lang.clone(),
                term: term.clone(),
                target_id: target_id.clone(),
                uncertain: *uncertain,
                source: convert_source(id, op, source, works)?,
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
            let mut combined = Vec::new();
            if let Some(s) = source {
                combined.push(convert_source(id, op, s, works)?);
            }
            for s in sources {
                combined.push(convert_source(id, op, s, works)?);
            }
            if combined.is_empty() {
                return Err(CuratedError::MissingSource {
                    id: id.to_owned(),
                    op: op.to_owned(),
                });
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
        CuratedChange::ReviewSet { target, .. } => {
            if rev.status == ReviewStatus::Imported {
                return Err(CuratedError::InvalidReview {
                    id: id.to_owned(),
                    reason: "review.set must set status to reviewed or verified".to_owned(),
                });
            }
            if !apply_review_target(entry, target, rev) {
                record_stale(report, id, op, format!("review target '{target}' missing"));
            } else {
                report.applied += 1;
            }
        }
        CuratedChange::EntryAdd { .. }
        | CuratedChange::EntryMove { .. }
        | CuratedChange::EntryMerge { .. }
        | CuratedChange::EntryRetire { .. } => unreachable!(),
    }
    Ok(())
}

fn apply_review_target(entry: &mut EntryInput, target: &str, rev: ReviewInput) -> bool {
    match target {
        "entry" => {
            entry.review = rev;
            true
        }
        "gender" => entry.gender.as_mut().map(|g| g.review = rev).is_some(),
        "class" => entry.class.as_mut().map(|c| c.review = rev).is_some(),
        "stems" => entry.stems.as_mut().map(|s| s.review = rev).is_some(),
        "name" => entry.name.as_mut().map(|n| n.review = rev).is_some(),
        _ => {
            if let Some(slot) = target.strip_prefix("overrides.") {
                let mut matched = false;
                for ov in &mut entry.overrides {
                    if ov.slot == slot {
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
                let mut matched = false;
                for g in &mut sense.glosses {
                    if g.lang == tail {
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

fn convert_source(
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
        CuratedSource::Wiktionary(w) => {
            if w.wiktionary.page.trim().is_empty()
                || w.wiktionary.url.trim().is_empty()
                || w.wiktionary.dump_date.trim().is_empty()
            {
                return Err(CuratedError::MissingSource {
                    id: id.to_owned(),
                    op: op.to_owned(),
                });
            }
            Ok(SourceInput::Wiktionary {
                page: w.wiktionary.page.clone(),
                url: w.wiktionary.url.clone(),
                dump_date: w.wiktionary.dump_date.clone(),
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
    let out = convert_review_no_report(id, op, rev, reviewers)?;
    if out.status == ReviewStatus::Imported {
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
                    detail: "review status is imported".to_owned(),
                });
            }
        }
    }
    Ok(out)
}

fn convert_review_no_report(
    id: &str,
    _op: &str,
    rev: &CuratedReview,
    reviewers: &ReviewersFile,
) -> Result<ReviewInput, CuratedError> {
    let status = ReviewStatus::from(rev.status);
    if status != ReviewStatus::Imported {
        let Some(by) = rev.by.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            return Err(CuratedError::InvalidReview {
                id: id.to_owned(),
                reason: "reviewed/verified status requires non-empty 'by' reviewer key".to_owned(),
            });
        };
        if !reviewers.reviewers.contains_key(by) {
            return Err(CuratedError::InvalidReview {
                id: id.to_owned(),
                reason: format!("unknown reviewer key '{by}' not found in reviewers.yaml"),
            });
        }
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

    Ok(ReviewInput {
        status,
        by: rev.by.clone(),
        date: rev.date.clone(),
    })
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
        detail,
    });
}

fn default_en() -> String {
    "en".to_owned()
}

fn parse_yaml_strict<T: serde::de::DeserializeOwned>(
    input: &str,
    label: &str,
) -> Result<T, CuratedError> {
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
