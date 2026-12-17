//! Entry, form, etymology, redirect, and metadata types for Wurda lexicon packs.

use std::collections::BTreeMap;

use rkyv::{Archive, Deserialize, Serialize};
use serde::{Deserialize as SerdeDeserialize, Serialize as SerdeSerialize};

/// Index into the deduplicated `STRINGS` section.
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct StringId(
    /// Zero-based index into the `STRINGS` offset table.
    pub u32,
);

/// Universal Dependencies part of speech tag.
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[rkyv(derive(Debug, PartialEq, Eq))]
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
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub enum AffixKind {
    /// Prefix (`Affix=Prefix`).
    Prefix,
    /// Suffix (`Affix=Suffix`).
    Suffix,
}

/// Grammatical gender.
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[rkyv(derive(Debug, PartialEq, Eq))]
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
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub enum ReviewStatus {
    /// Imported directly from Wiktionary without manual review.
    Imported,
    /// Curated or checked by a project reviewer.
    Reviewed,
    /// Verified by a domain expert.
    Verified,
}

/// Provenance review metadata for a fact or entry.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct ReviewRecord {
    /// Review state of this fact.
    pub status: ReviewStatus,
    /// Optional reviewer identifier in `STRINGS`.
    pub by: Option<StringId>,
    /// Optional ISO-8601 review date string.
    pub date: Option<String>,
}

/// Citation details for a fact imported from English Wiktionary.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct WiktionarySource {
    /// Wiktionary page title.
    pub page: String,
    /// Canonical Wiktionary page URL.
    pub url: String,
    /// Wiktionary dump date string.
    pub dump_date: String,
}

/// Citation details for a fact from a scholarly work listed in `works.yaml`.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct WorkSource {
    /// Work key in `STRINGS`.
    pub work: StringId,
    /// Page, section, or entry locator inside the work.
    pub locator: String,
}

/// Citation details for a fact attested in an inscription from the corpus.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct InscriptionSource {
    /// Inscription identifier in `STRINGS`.
    pub inscription: StringId,
}

/// Source citation for an imported or curated fact.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub enum SourceRef {
    /// Fact imported from an English Wiktionary page dump.
    Wiktionary(WiktionarySource),
    /// Fact cited from a scholarly work listed in `works.yaml`.
    Work(WorkSource),
    /// Fact attested in an inscription from the corpus.
    Inscription(InscriptionSource),
}

/// Single fact value paired with its mandatory source citation and review metadata.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Fact<T> {
    /// Underlying fact payload value.
    pub value: T,
    /// Source citation justifying this fact.
    pub source: SourceRef,
    /// Review state of this fact.
    pub review: ReviewRecord,
}

impl<T> std::fmt::Debug for ArchivedFact<T>
where
    T: Archive,
    T::Archived: std::fmt::Debug,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArchivedFact")
            .field("value", &self.value)
            .field("source", &self.source)
            .field("review", &self.review)
            .finish()
    }
}

impl<T> PartialEq for ArchivedFact<T>
where
    T: Archive,
    T::Archived: PartialEq,
{
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value && self.source == other.source && self.review == other.review
    }
}

impl<T> Eq for ArchivedFact<T>
where
    T: Archive,
    T::Archived: Eq,
{
}

/// Single gloss in one language with its source and review state.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct Gloss {
    /// Language code in `STRINGS` (for example `"en"`).
    pub lang: StringId,
    /// Gloss text in that language.
    pub text: String,
    /// Source citation for this gloss.
    pub source: SourceRef,
    /// Review state of this gloss.
    pub review: ReviewRecord,
}

/// Ordered sense within a dictionary entry.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct Sense {
    /// Stable sense identifier within the entry (for example `"s1"`).
    pub id: String,
    /// Glosses attached to this sense.
    pub glosses: Vec<Gloss>,
    /// Usage or semantic tags in `STRINGS`.
    pub tags: Vec<StringId>,
}

/// Kind of morphological override applied to an entry.
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[rkyv(derive(Debug, PartialEq, Eq))]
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
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct FormOverride {
    /// Override behavior kind.
    pub kind: OverrideKind,
    /// Morphological slot identifier in `STRINGS`.
    pub slot: StringId,
    /// Override form text, or `None` for defective slots.
    pub form: Option<String>,
    /// Source citation justifying this override.
    pub source: SourceRef,
    /// Review state of this override.
    pub review: ReviewRecord,
}

/// Whether a name-related entry is a full name or a compounding name element.
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub enum NameKind {
    /// Full attested personal name.
    Name,
    /// Compounding name element used in dithematic names.
    Element,
}

/// Position of a name element within a dithematic personal name.
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub enum Position {
    /// First element (prototheme).
    First,
    /// Second element (deuterotheme).
    Second,
}

/// Name and name-element metadata attached to an entry.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct NameData {
    /// Whether this entry is a full name or a name element.
    pub kind: NameKind,
    /// Attested positions for name elements.
    pub positions: Vec<Position>,
    /// Compounding stem form used when combining elements.
    pub compounding_stem: Option<String>,
    /// Grammatical gender imposed by this name element.
    pub gender: Option<Gender>,
    /// Sources attesting this name data.
    pub sources: Vec<SourceRef>,
    /// Review state of this name metadata.
    pub review: ReviewRecord,
}

/// Inflected form imported from Wiktionary for builder comparison.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct WiktionaryForm {
    /// Morphological slot identifier in `STRINGS`.
    pub slot: StringId,
    /// Form text from Wiktionary's inflection table.
    pub form: String,
}

/// Core dictionary entry stored in the `ENTRIES` section.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct EntryRecord {
    /// Stable entry identifier (for example `"gem-pro/swerda-1"`).
    pub id: String,
    /// Language code in `STRINGS` (for example `"gem-pro"`).
    pub lang: StringId,
    /// Headword lemma in Wiktionary notation without the leading asterisk, NFC.
    pub lemma: String,
    /// Universal Dependencies part of speech.
    pub pos: Pos,
    /// Optional affix kind when `pos` is [`Pos::X`].
    pub affix: Option<AffixKind>,
    /// Optional grammatical gender fact with source and review metadata.
    pub gender: Option<Fact<Gender>>,
    /// Optional Morphology inflection class ID fact in `STRINGS`.
    pub class: Option<Fact<StringId>>,
    /// Optional principal-part stems fact for strong and preterite-present verbs.
    pub stems: Option<Fact<Vec<String>>>,
    /// Per-slot morphological overrides with source and review metadata.
    pub overrides: Vec<FormOverride>,
    /// Ordered senses for this entry.
    pub senses: Vec<Sense>,
    /// Optional name or name-element metadata.
    pub name: Option<NameData>,
    /// Wiktionary table forms retained for builder comparison.
    pub wiktionary_forms: Vec<WiktionaryForm>,
    /// Rune keys spelling the entry lemma across configured script pairings.
    pub rune_keys: Vec<String>,
    /// Entry-level source citations.
    pub sources: Vec<SourceRef>,
    /// Entry-level review state.
    pub review: ReviewRecord,
}

/// Origin of a packed inflected form row.
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[rkyv(derive(Debug, PartialEq, Eq))]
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
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct FormRow {
    /// Morphological slot identifier in `STRINGS`.
    pub slot: StringId,
    /// Inflected form text.
    pub form: String,
    /// Provenance of this form row.
    pub origin: FormOrigin,
    /// Rune keys spelling this form across configured script pairings.
    pub rune_keys: Vec<String>,
}

/// All packed forms for a single entry, indexed by entry number.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct EntryForms {
    /// Ordered form rows for the entry.
    pub rows: Vec<FormRow>,
}

/// Relation type for an etymology link.
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[rkyv(derive(Debug, PartialEq, Eq))]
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
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct EtymologyLink {
    /// Etymological relationship kind.
    pub relation: EtymologyRelation,
    /// Language code in `STRINGS`.
    pub lang: StringId,
    /// Term in that language (`None` for bare or descriptive uncertainty markers).
    pub term: Option<String>,
    /// Optional gloss of the linked term.
    pub gloss: Option<String>,
    /// Target Wurda entry ID when present in the pack.
    pub target_id: Option<String>,
    /// Source citation for this link.
    pub source: SourceRef,
    /// Review metadata for this link.
    pub review: ReviewRecord,
}

/// Node in a pre-order encoded descendant tree from an entry to daughter-language reflexes.
///
/// Stored as a pre-order flat vector where `parent_index` (when `Some`) strictly
/// precedes the node's own index (`parent_index < index`), preserving arbitrary
/// tree depth without recursive `rkyv` types.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct DescendantNode {
    /// Index of the parent node in `EntryEtymology::descendants`, or `None` for root descendants.
    pub parent_index: Option<u32>,
    /// Language code in `STRINGS`.
    pub lang: StringId,
    /// Reflex term in the descendant language.
    pub term: String,
    /// Target Wurda entry ID when present in the pack.
    pub target_id: Option<String>,
    /// Whether this descendant link is marked uncertain.
    pub uncertain: bool,
    /// Source citation for this descendant node.
    pub source: SourceRef,
    /// Review metadata for this descendant node.
    pub review: ReviewRecord,
}

/// Etymology prose, ancestor/cognate links, and descendant tree for an entry.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct EntryEtymology {
    /// Optional prose etymology summary.
    pub text: Option<String>,
    /// Ancestor, donor, and cognate etymology links.
    pub links: Vec<EtymologyLink>,
    /// Pre-order descendant tree nodes (`parent_index < self_index` when present).
    pub descendants: Vec<DescendantNode>,
}

/// Index of name element entry numbers grouped by compounding position.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct NamesSection {
    /// Entry indices attested in first compounding position.
    pub first_position: Vec<u32>,
    /// Entry indices attested in second compounding position.
    pub second_position: Vec<u32>,
}

/// Target state of a historical ID redirect entry.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub enum RedirectTarget {
    /// Redirects to a newer stable entry identifier.
    Redirect(String),
    /// Entry was retired with no replacement.
    Retired,
}

/// Single redirect or retirement mapping stored in `REDIRECTS`.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct RedirectRecord {
    /// Retired or moved historical entry identifier.
    pub old_id: String,
    /// Target redirect ID or retirement marker.
    pub target: RedirectTarget,
}

/// Sorted list of ID redirects and retirements in the `REDIRECTS` section.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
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
    /// Total descendant tree nodes across all active entries.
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
///
/// Note: replaces the flat `(slot, origin)` shape in the draft spec so lemma
/// rune-key hits stay distinct from form hits; final search ergonomics are
/// owned by SF-382.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormHit {
    /// Entry summary for the hit.
    pub entry: EntryRef,
    /// Matched lemma or inflected form text.
    pub form: String,
    /// Distinguishes a lemma match from an inflected form match.
    pub kind: HitKind,
}
