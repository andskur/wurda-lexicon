//! Entry, form, etymology, redirect, and metadata types for Wurda lexicon packs.

use std::collections::BTreeMap;

use rkyv::{Archive, Deserialize, Serialize};
use serde::{Deserialize as SerdeDeserialize, Serialize as SerdeSerialize};

/// Index into the deduplicated `STRINGS` section.
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct StringId(pub u32);

/// Universal Dependencies part of speech tag.
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub enum Pos {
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
    Sconj,
    Part,
    Intj,
    X,
}

/// Affix sub-classification when `Pos::X` represents an affix.
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub enum AffixKind {
    Prefix,
    Suffix,
    Infix,
    Circumfix,
}

/// Grammatical gender.
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub enum Gender {
    Masc,
    Fem,
    Neut,
}

/// Review status attached to a fact or entry.
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub enum ReviewStatus {
    Imported,
    Reviewed,
    Verified,
}

/// Provenance review metadata for a fact or entry.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct ReviewRecord {
    pub status: ReviewStatus,
    pub by: Option<StringId>,
    pub date: Option<String>,
}

/// Source citation for an imported or curated fact.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub enum SourceRef {
    Wiktionary {
        page: String,
        url: String,
        dump_date: String,
    },
    Work {
        work: StringId,
        locator: String,
    },
    Inscription {
        inscription: StringId,
    },
}

/// Single gloss in one language with its source and review state.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct Gloss {
    pub lang: StringId,
    pub text: String,
    pub source: SourceRef,
    pub review: ReviewRecord,
}

/// Ordered sense within a dictionary entry.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct Sense {
    pub id: String,
    pub glosses: Vec<Gloss>,
    pub tags: Vec<StringId>,
}

/// Kind of morphological override applied to an entry.
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub enum OverrideKind {
    Form,
    Addition,
    Defective,
    FullTable,
}

/// Morphological override specification stored on an entry.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct FormOverride {
    pub kind: OverrideKind,
    pub slot: StringId,
    pub form: Option<String>,
}

/// Whether a name-related entry is a full name or a compounding name element.
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub enum NameKind {
    Name,
    Element,
}

/// Position of a name element within a dithematic personal name.
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub enum Position {
    First,
    Second,
}

/// Name and name-element metadata attached to an entry.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct NameData {
    pub kind: NameKind,
    pub positions: Vec<Position>,
    pub compounding_stem: Option<String>,
    pub gender: Option<Gender>,
    pub sources: Vec<SourceRef>,
}

/// Inflected form imported from Wiktionary for builder comparison.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct WiktionaryForm {
    pub slot: StringId,
    pub form: String,
}

/// Core dictionary entry stored in the `ENTRIES` section.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct EntryRecord {
    pub id: String,
    pub lang: StringId,
    pub lemma: String,
    pub pos: Pos,
    pub affix: Option<AffixKind>,
    pub gender: Option<Gender>,
    pub class: Option<StringId>,
    pub stems: Vec<String>,
    pub overrides: Vec<FormOverride>,
    pub senses: Vec<Sense>,
    pub name: Option<NameData>,
    pub wiktionary_forms: Vec<WiktionaryForm>,
    pub rune_keys: Vec<String>,
    pub sources: Vec<SourceRef>,
    pub review: ReviewRecord,
}

/// Origin of a packed inflected form row.
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub enum FormOrigin {
    Generated,
    Overridden,
    Wiktionary,
    Curated,
}

/// Single inflected form row stored in the `FORMS` section.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct FormRow {
    pub slot: StringId,
    pub form: String,
    pub origin: FormOrigin,
    pub rune_keys: Vec<String>,
}

/// All packed forms for a single entry, indexed by entry number.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct EntryForms {
    pub rows: Vec<FormRow>,
}

/// Relation type for an etymology link.
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub enum EtymologyRelation {
    Inherited,
    Derived,
    Borrowed,
    Cognate,
    Uncertain,
}

/// Etymology edge from an entry to an ancestor, source, or cognate term.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct EtymologyLink {
    pub relation: EtymologyRelation,
    pub lang: StringId,
    pub term: String,
    pub gloss: Option<String>,
    pub target_id: Option<String>,
    pub source: Option<SourceRef>,
    pub review: Option<ReviewRecord>,
}

/// Descendant edge from an entry to a daughter-language reflex.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct DescendantLink {
    pub lang: StringId,
    pub term: String,
    pub target_id: Option<String>,
    pub uncertain: bool,
    pub source: Option<SourceRef>,
    pub review: Option<ReviewRecord>,
}

/// Etymology prose, ancestor/cognate links, and descendants for an entry.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct EntryEtymology {
    pub text: Option<String>,
    pub links: Vec<EtymologyLink>,
    pub descendants: Vec<DescendantLink>,
}

/// Index of name element entry numbers grouped by compounding position.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct NamesSection {
    pub first_position: Vec<u32>,
    pub second_position: Vec<u32>,
}

/// Target state of a historical ID redirect entry.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub enum RedirectTarget {
    Redirect(String),
    Retired,
}

/// Single redirect or retirement mapping stored in `REDIRECTS`.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct RedirectRecord {
    pub old_id: String,
    pub target: RedirectTarget,
}

/// Sorted list of ID redirects and retirements in the `REDIRECTS` section.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[rkyv(derive(Debug, PartialEq, Eq))]
pub struct RedirectsSection {
    pub records: Vec<RedirectRecord>,
}

/// Source description carried in `META`.
#[derive(SerdeSerialize, SerdeDeserialize, Debug, Clone, PartialEq, Eq)]
pub struct PackSource {
    pub id: String,
    pub name: String,
    pub licence: String,
    pub url: String,
    pub attribution: String,
}

/// Summary counts stored in `META`.
#[derive(SerdeSerialize, SerdeDeserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PackCounts {
    pub entries: u32,
    pub senses: u32,
    pub forms: u32,
    pub names: u32,
    pub redirects: u32,
    pub etymology_links: u32,
    pub descendants: u32,
}

/// Metadata stored in the `META` section encoded with postcard.
#[derive(SerdeSerialize, SerdeDeserialize, Debug, Clone, PartialEq, Eq)]
pub struct PackMeta {
    pub data_version: String,
    pub languages: Vec<String>,
    pub sources: Vec<PackSource>,
    pub licence: String,
    pub attribution: String,
    pub builder_version: String,
    pub alphabet_rule_pack: Option<String>,
    pub morphology_table_pack: Option<String>,
    pub orthography_majors: BTreeMap<String, u16>,
    pub counts: PackCounts,
}

/// Result of resolving an entry identifier against active IDs and redirects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    /// Active entry found at the given entry number.
    Found { entry_index: u32 },
    /// Old identifier redirects to another identifier.
    Redirected { to: String },
    /// Identifier has been retired without replacement.
    Retired,
    /// Identifier is unknown to this pack.
    NotFound,
}

/// Lightweight entry reference returned by index lookups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryRef {
    pub id: String,
    pub lang: String,
    pub lemma: String,
    pub pos: Pos,
}

/// Matched inflected form or rune-key hit returned by index lookups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormHit {
    pub entry: EntryRef,
    pub form: String,
    pub slot: String,
    pub origin: FormOrigin,
}
