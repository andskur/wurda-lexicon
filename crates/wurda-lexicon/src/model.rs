//! Entry, form, etymology, redirect, and metadata types for Wurda lexicon packs (format 2.0).

use std::collections::BTreeMap;

use serde::{Deserialize as SerdeDeserialize, Serialize as SerdeSerialize};

/// Index into the deduplicated `STRINGS` section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StringId(
    /// Zero-based index into `STRINGS`.
    pub u32,
);

/// Index into the deduplicated `SOURCES` section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SourceId(
    /// Zero-based index into `SOURCES`.
    pub u32,
);

/// Index into the deduplicated `REVIEWS` section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReviewId(
    /// Zero-based index into `REVIEWS`.
    pub u32,
);

/// Index into the hash-consed `ETYM_NODES` DAG section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EtymNodeId(
    /// Zero-based index into `ETYM_NODES`.
    pub u32,
);

/// Rune key split into shared prefix and body references in `STRINGS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RuneKeyRef {
    /// Prefix up to and including the first `':'` (or `""` if absent).
    pub prefix: StringId,
    /// Remainder of the rune key after the first `':'` (or full key if absent).
    pub body: StringId,
}

/// Universal Dependencies part of speech tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Pos {
    /// Noun (`NOUN`).
    Noun,
    /// Proper noun (`PROPN`).
    Propn,
    /// Verb (`VERB`).
    Verb,
    /// Adjective (`ADJ`).
    Adj,
    /// Adverb (`ADV`).
    Adv,
    /// Pronoun (`PRON`).
    Pron,
    /// Determiner (`DET`).
    Det,
    /// Numeral (`NUM`).
    Num,
    /// Adposition (`ADP`).
    Adp,
    /// Coordinating conjunction (`CCONJ`).
    Cconj,
    /// Particle (`PART`).
    Part,
    /// Interjection (`INTJ`).
    Intj,
    /// Other or affix (`X`).
    X,
}

/// Affix sub-classification when `Pos::X` represents an affix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AffixKind {
    /// Prefix (`Affix=Prefix`).
    Prefix,
    /// Suffix (`Affix=Suffix`).
    Suffix,
}

/// Grammatical gender.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, SerdeSerialize, SerdeDeserialize,
)]
pub enum Gender {
    /// Masculine gender.
    Masc,
    /// Feminine gender.
    Fem,
    /// Neuter gender.
    Neut,
}

/// Review status attached to a fact or entry.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, SerdeSerialize, SerdeDeserialize,
)]
pub enum ReviewStatus {
    /// Imported directly from Wiktionary without manual review.
    Imported,
    /// Curated or checked by a project reviewer.
    Reviewed,
    /// Verified by a domain expert.
    Verified,
}

/// Compact provenance review metadata stored in `REVIEWS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReviewRecord {
    /// Review state of this fact.
    pub status: ReviewStatus,
    /// Optional reviewer identifier in `STRINGS`.
    pub by: Option<StringId>,
    /// Optional ISO-8601 review date string in `STRINGS`.
    pub date: Option<StringId>,
}

/// Citation details for a fact imported from English Wiktionary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WiktionarySource {
    /// Wiktionary page title in `STRINGS`.
    pub page: StringId,
    /// Canonical Wiktionary page URL in `STRINGS` (stored explicitly, never derived).
    pub url: StringId,
    /// Wiktionary dump date string in `STRINGS`.
    pub dump_date: StringId,
}

/// Citation details for a fact from a scholarly work listed in `works.yaml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WorkSource {
    /// Work key in `STRINGS`.
    pub work: StringId,
    /// Page, section, or entry locator inside the work in `STRINGS`.
    pub locator: StringId,
}

/// Citation details for a fact attested in an inscription from the corpus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InscriptionSource {
    /// Inscription identifier in `STRINGS`.
    pub inscription: StringId,
}

/// Compact source citation stored in `SOURCES`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SourceRef {
    /// Fact imported from an English Wiktionary page dump.
    Wiktionary(WiktionarySource),
    /// Fact cited from a scholarly work listed in `works.yaml`.
    Work(WorkSource),
    /// Fact attested in an inscription from the corpus.
    Inscription(InscriptionSource),
}

/// Single fact value paired with source and review table IDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fact<T> {
    /// Underlying fact payload value.
    pub value: T,
    /// Reference into `SOURCES`.
    pub source: SourceId,
    /// Reference into `REVIEWS`.
    pub review: ReviewId,
}

/// Single gloss in one language with source and review references.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gloss {
    /// Language code in `STRINGS` (for example `"en"`).
    pub lang: StringId,
    /// Gloss text in `STRINGS`.
    pub text: StringId,
    /// Reference into `SOURCES`.
    pub source: SourceId,
    /// Reference into `REVIEWS`.
    pub review: ReviewId,
}

/// Ordered sense within a dictionary entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sense {
    /// Stable sense identifier within the entry in `STRINGS` (for example `"s1"`).
    pub id: StringId,
    /// Glosses attached to this sense.
    pub glosses: Vec<Gloss>,
    /// Usage or semantic tags in `STRINGS`.
    pub tags: Vec<StringId>,
}

/// Kind of morphological override applied to an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OverrideKind {
    /// Replaces a generated slot with a specific form.
    Form,
    /// Adds an alternative form to a slot.
    Addition,
    /// Marks a slot as defective (no form exists).
    Defective,
    /// Supplies a full paradigm table override.
    FullTable,
}

/// Morphological override specification stored on an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormOverride {
    /// Override behavior kind.
    pub kind: OverrideKind,
    /// Morphological slot identifier in `STRINGS`.
    pub slot: StringId,
    /// Override form text in `STRINGS`, or `None` for defective slots.
    pub form: Option<StringId>,
    /// Reference into `SOURCES`.
    pub source: SourceId,
    /// Reference into `REVIEWS`.
    pub review: ReviewId,
}

/// Whether a name-related entry is a full name or a compounding name element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NameKind {
    /// Full attested personal name.
    Name,
    /// Compounding name element used in dithematic names.
    Element,
}

/// Position of a name element within a dithematic personal name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Position {
    /// First element (prototheme).
    First,
    /// Second element (deuterotheme).
    Second,
}

/// Name and name-element metadata attached to an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameData {
    /// Whether this entry is a full name or a name element.
    pub kind: NameKind,
    /// Attested positions for name elements.
    pub positions: Vec<Position>,
    /// Compounding stem form in `STRINGS` used when combining elements.
    pub compounding_stem: Option<StringId>,
    /// Grammatical gender imposed by this name element.
    pub gender: Option<Gender>,
    /// Source references in `SOURCES` attesting this name data.
    pub sources: Vec<SourceId>,
    /// Review reference in `REVIEWS`.
    pub review: ReviewId,
}

/// Inflected form imported from Wiktionary for builder comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WiktionaryForm {
    /// Morphological slot identifier in `STRINGS`.
    pub slot: StringId,
    /// Form text from Wiktionary's inflection table in `STRINGS`.
    pub form: StringId,
}

/// Core dictionary entry stored in the `ENTRIES` section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryRecord {
    /// Stable entry identifier in `STRINGS` (for example `"gem-pro/swerda-1"`).
    pub id: StringId,
    /// Language code in `STRINGS` (for example `"gem-pro"`).
    pub lang: StringId,
    /// Headword lemma in Wiktionary notation without leading asterisk, NFC, in `STRINGS`.
    pub lemma: StringId,
    /// Universal Dependencies part of speech.
    pub pos: Pos,
    /// Optional affix kind when `pos` is [`Pos::X`].
    pub affix: Option<AffixKind>,
    /// Optional grammatical gender fact.
    pub gender: Option<Fact<Gender>>,
    /// Optional Morphology inflection class ID fact in `STRINGS`.
    pub class: Option<Fact<StringId>>,
    /// Optional principal-part stems fact in `STRINGS`.
    pub stems: Option<Fact<Vec<StringId>>>,
    /// Per-slot morphological overrides.
    pub overrides: Vec<FormOverride>,
    /// Ordered senses for this entry.
    pub senses: Vec<Sense>,
    /// Optional name or name-element metadata.
    pub name: Option<NameData>,
    /// Wiktionary table forms retained for builder comparison.
    pub wiktionary_forms: Vec<WiktionaryForm>,
    /// Rune keys spelling the entry lemma across configured script pairings.
    pub rune_keys: Vec<RuneKeyRef>,
    /// Entry-level source references (must be non-empty).
    pub sources: Vec<SourceId>,
    /// Entry-level review reference.
    pub review: ReviewId,
}

/// Origin of a packed inflected form row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FormOrigin {
    /// Generated deterministically by the Morphology engine.
    Generated,
    /// Produced by applying a curated morphological override.
    Overridden,
    /// Taken from Wiktionary's inflection table.
    Wiktionary,
    /// Supplied directly by a curated change.
    Curated,
}

/// Single inflected form row stored in the `FORMS` section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormRow {
    /// Morphological slot identifier in `STRINGS`.
    pub slot: StringId,
    /// Inflected form text in `STRINGS`.
    pub form: StringId,
    /// Provenance of this form row.
    pub origin: FormOrigin,
    /// Rune keys spelling this form across configured script pairings.
    pub rune_keys: Vec<RuneKeyRef>,
}

/// All packed forms for a single entry, indexed by entry number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryForms {
    /// Ordered form rows for the entry.
    pub rows: Vec<FormRow>,
}

/// Relation type for an etymology link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EtymologyRelation {
    /// Inherited directly from an ancestor language.
    Inherited,
    /// Derived within the language or from another formation.
    Derived,
    /// Borrowed from a donor language.
    Borrowed,
    /// Cognate in a related language.
    Cognate,
    /// Uncertain etymological connection.
    Uncertain,
}

/// Etymology edge from an entry to an ancestor, source, or cognate term.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EtymologyLink {
    /// Etymological relationship kind.
    pub relation: EtymologyRelation,
    /// Language code in `STRINGS`.
    pub lang: StringId,
    /// Optional term in `STRINGS` (`None` for bare or descriptive uncertainty markers).
    pub term: Option<StringId>,
    /// Optional gloss in `STRINGS`.
    pub gloss: Option<StringId>,
    /// Optional target Wurda entry ID in `STRINGS`.
    pub target_id: Option<StringId>,
    /// Source reference in `SOURCES`.
    pub source: SourceId,
    /// Review reference in `REVIEWS`.
    pub review: ReviewId,
}

/// Hash-consed shared descendant DAG node stored in `ETYM_NODES`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DescendantNode {
    /// Daughter language code in `STRINGS`.
    pub lang: StringId,
    /// Reflex term in the descendant language in `STRINGS`.
    pub term: StringId,
    /// Optional target Wurda entry ID in `STRINGS`.
    pub target_id: Option<StringId>,
    /// Whether this descendant link is marked uncertain.
    pub uncertain: bool,
    /// Own source if different from owning entry's `sources[0]`, else inherits `sources[0]`.
    pub own_source: Option<SourceId>,
    /// Review reference in `REVIEWS`.
    pub review: ReviewId,
    /// Ordered child node IDs (each strictly less than this node's ID).
    pub children: Vec<EtymNodeId>,
}

/// Etymology prose, ancestor/cognate links, and root descendant DAG nodes for an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryEtymology {
    /// Optional prose etymology summary in `STRINGS`.
    pub text: Option<StringId>,
    /// Ancestor, donor, and cognate etymology links.
    pub links: Vec<EtymologyLink>,
    /// Root descendant DAG node IDs in `ETYM_NODES`.
    pub root_nodes: Vec<EtymNodeId>,
}

/// Index of name element entry numbers grouped by compounding position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamesSection {
    /// Entry indices attested in first compounding position (strictly increasing).
    pub first_position: Vec<u32>,
    /// Entry indices attested in second compounding position (strictly increasing).
    pub second_position: Vec<u32>,
}

/// Target state of a historical ID redirect entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RedirectTarget {
    /// Redirects to a newer stable entry identifier.
    Redirect(String),
    /// Entry was retired with no replacement.
    Retired,
}

/// Single redirect or retirement mapping stored in `REDIRECTS`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedirectRecord {
    /// Retired or moved historical entry identifier.
    pub old_id: String,
    /// Target redirect ID or retirement marker.
    pub target: RedirectTarget,
}

/// Sorted list of ID redirects and retirements in the `REDIRECTS` section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedirectsSection {
    /// Records sorted lexicographically by `old_id`.
    pub records: Vec<RedirectRecord>,
}

/// Source description carried in `META`.
#[derive(SerdeSerialize, SerdeDeserialize, Debug, Clone, PartialEq, Eq)]
pub struct PackSource {
    /// Stable source identifier.
    pub id: String,
    /// Human-readable source name.
    pub name: String,
    /// SPDX or standard licence identifier.
    pub licence: String,
    /// Canonical source URL.
    pub url: String,
    /// Required attribution notice for this source.
    pub attribution: String,
}

/// Summary counts stored in `META`.
#[derive(SerdeSerialize, SerdeDeserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PackCounts {
    /// Number of active entries in `ENTRIES`.
    pub entries: u32,
    /// Total senses across all active entries.
    pub senses: u32,
    /// Total packed form rows across all active entries.
    pub forms: u32,
    /// Total entries carrying name or name-element metadata.
    pub names: u32,
    /// Number of entries in `REDIRECTS`.
    pub redirects: u32,
    /// Total etymology links across all active entries.
    pub etymology_links: u32,
    /// Total expanded descendant tree nodes across all active entries.
    pub descendants: u32,
}

/// Metadata stored in the `META` section encoded with postcard.
#[derive(SerdeSerialize, SerdeDeserialize, Debug, Clone, PartialEq, Eq)]
pub struct PackMeta {
    /// Release data version string (for example `"2027.01.15-1"`).
    pub data_version: String,
    /// Language codes included in this pack.
    pub languages: Vec<String>,
    /// Upstream and curated sources carried by this pack.
    pub sources: Vec<PackSource>,
    /// Combined data licence string (for example `"CC BY-SA 4.0"`).
    pub licence: String,
    /// Combined attribution text shipped with the pack.
    pub attribution: String,
    /// Builder crate version string used to produce the pack.
    pub builder_version: String,
    /// Optional Alphabet rule pack identifier/version used for rune keys.
    pub alphabet_rule_pack: Option<String>,
    /// Optional Morphology table pack identifier/version used for forms.
    pub morphology_table_pack: Option<String>,
    /// Orthography major versions used to build rune keys, keyed by pairing ID.
    pub orthography_majors: BTreeMap<String, u16>,
    /// Summary record counts.
    pub counts: PackCounts,
}

/// Result of resolving an entry identifier against active IDs and redirects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    /// Active entry found at the given entry number.
    Found {
        /// Zero-based entry index in `ENTRIES`.
        entry_index: u32,
    },
    /// Old identifier redirects to another identifier.
    Redirected {
        /// Target entry identifier.
        to: String,
    },
    /// Identifier has been retired without replacement.
    Retired,
    /// Identifier is unknown to this pack.
    NotFound,
}

/// Lightweight entry reference returned by index lookups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryRef {
    /// Stable entry identifier.
    pub id: String,
    /// Language code.
    pub lang: String,
    /// Entry headword lemma.
    pub lemma: String,
    /// Part of speech.
    pub pos: Pos,
}

/// Kind of match returned by [`Pack::by_form`](crate::Pack::by_form) or [`Pack::by_rune_key`](crate::Pack::by_rune_key).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HitKind {
    /// Matched the entry's headword lemma directly.
    Lemma,
    /// Matched an inflected form row.
    Form {
        /// Morphological slot identifier.
        slot: String,
        /// Provenance of the matched form row.
        origin: FormOrigin,
    },
}

/// Matched inflected form or rune-key hit returned by index lookups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormHit {
    /// Entry summary for the hit.
    pub entry: EntryRef,
    /// Matched lemma or inflected form text.
    pub form: String,
    /// Distinguishes a lemma match from an inflected form match.
    pub kind: HitKind,
}
