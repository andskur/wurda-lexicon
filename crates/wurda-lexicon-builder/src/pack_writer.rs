//! Deterministic Format 2.0 binary pack writer for Wurda lexicon packs.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use sha2::{Digest, Sha256};
use thiserror::Error;
use wurda_lexicon::blocks::SECTION_FLAG_BLOCK_COMPRESSED;
use wurda_lexicon::codec::{
    ETYM_NODE_CHUNK_STRIDE, STRING_CHUNK_STRIDE, encode_chunked_blobs, encode_delta_postings,
    encode_descendant_romans_section, encode_names_section, encode_redirects_section,
    encode_reviews_section, encode_source_record, split_rune_key,
};
use wurda_lexicon::extensions::{
    encode_cross_links_section, encode_entry_extras_section, encode_entry_meta_section,
    encode_runic_spellings_section,
};
use wurda_lexicon::format::{
    FORMAT_MAJOR, FORMAT_MINOR, HEADER_SIZE, Posting, SECTION_ENTRY_SIZE, SectionEntry,
    SectionKind, align_up_16, encode_indexed_blobs, fold_term,
};
use wurda_lexicon::names::encode_name_elements_section;
use wurda_lexicon::record_codec::{
    encode_entry_record, encode_etym_node, encode_etym_record, encode_forms_record,
};
use wurda_lexicon::text_forms::encode_text_forms_section;
use wurda_lexicon::{
    AffixKind, CrossLinksSection, DescendantNode, EntryEtymology, EntryExtrasSection, EntryForms,
    EntryMetaSection, EntryRecord, EtymNodeId, EtymologyLink, EtymologyRelation, Fact, FormOrigin,
    FormOverride, FormRow, Gender, Gloss, InscriptionSource, LEMMA_POSTING_SLOT, NameData,
    NameElementsData, NameKind, NamesSection, OverrideKind, PackCounts, PackError, PackHeader,
    PackMeta, PackSource, Pos, Position, RedirectRecord, ReviewId, ReviewRecord, ReviewStatus,
    RuneKeyRef, RunicSpellingEntry, RunicSpellingRecord, RunicSpellingsSection, Sense, SourceId,
    SourceRef, StringId, TextFormsSection, WiktionaryForm, WiktionarySource, WorkSource,
};

use crate::block_writer::{compress_block_section, compress_block_section_with};

/// Errors produced when validating and writing a lexicon pack.
#[derive(Debug, Error)]
pub enum WriterError {
    /// Duplicate active entry identifier in input.
    #[error("duplicate entry ID: {0}")]
    DuplicateId(String),

    /// Redirect identifier collides with an active entry or another redirect.
    #[error("conflicting redirect ID: {0}")]
    ConflictingRedirect(String),

    /// Empty entry identifier or lemma where a non-empty value is required.
    #[error("invalid entry {id}: {reason}")]
    InvalidEntry {
        /// Identifier of the offending entry, or empty if pack-level.
        id: String,
        /// Human-readable validation failure reason.
        reason: String,
    },

    /// Failed to serialize metadata with postcard.
    #[error("postcard serialization failed: {0}")]
    Postcard(String),

    /// Failed to construct an FST index.
    #[error("FST build failed: {0}")]
    Fst(String),

    /// Pack encoding limit or format constraint exceeded.
    #[error("pack format error: {0}")]
    Pack(#[from] PackError),
}

/// High-level source citation input using plain strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceInput {
    /// Fact imported from an English Wiktionary page dump.
    Wiktionary {
        /// Wiktionary page title.
        page: String,
        /// Canonical Wiktionary page URL.
        url: String,
        /// Wiktionary dump date string.
        dump_date: String,
    },
    /// Fact cited from a scholarly work listed in `works.yaml`.
    Work {
        /// Work key to intern into `STRINGS`.
        work: String,
        /// Page, section, or entry locator inside the work.
        locator: String,
    },
    /// Fact attested in an inscription from the corpus.
    Inscription {
        /// Inscription identifier to intern into `STRINGS`.
        inscription: String,
    },
}

/// High-level review metadata input using plain strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewInput {
    /// Review status of the fact or entry.
    pub status: ReviewStatus,
    /// Optional reviewer key to intern into `STRINGS`.
    pub by: Option<String>,
    /// Optional ISO-8601 review date string.
    pub date: Option<String>,
}

/// High-level fact input pairing a value with its source and review state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FactInput<T> {
    /// Underlying fact value.
    pub value: T,
    /// Source citation justifying this fact.
    pub source: SourceInput,
    /// Review metadata for this fact.
    pub review: ReviewInput,
}

/// High-level gloss input using plain strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlossInput {
    /// Language code to intern into `STRINGS`.
    pub lang: String,
    /// Gloss text in that language.
    pub text: String,
    /// Source citation for this gloss.
    pub source: SourceInput,
    /// Review metadata for this gloss.
    pub review: ReviewInput,
}

/// High-level sense input using plain strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SenseInput {
    /// Stable sense identifier within the entry.
    pub id: String,
    /// Ordered glosses attached to this sense.
    pub glosses: Vec<GlossInput>,
    /// Usage or semantic tags to intern into `STRINGS`.
    pub tags: Vec<String>,
}

/// High-level morphological override input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormOverrideInput {
    /// Override behavior kind.
    pub kind: OverrideKind,
    /// Morphological slot identifier to intern into `STRINGS`.
    pub slot: String,
    /// Override form text, or `None` for defective slots.
    pub form: Option<String>,
    /// Source citation justifying this override.
    pub source: SourceInput,
    /// Review metadata for this override.
    pub review: ReviewInput,
}

/// High-level name and name-element input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameInput {
    /// Whether this entry is a full name or a name element.
    pub kind: NameKind,
    /// Attested compounding positions for name elements.
    pub positions: Vec<Position>,
    /// Compounding stem form used when combining elements.
    pub compounding_stem: Option<String>,
    /// Grammatical gender imposed by this name element.
    pub gender: Option<Gender>,
    /// Source citations attesting this name data.
    pub sources: Vec<SourceInput>,
    /// Review metadata for this name data.
    pub review: ReviewInput,
}

/// High-level Wiktionary form input kept for builder comparisons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WiktionaryFormInput {
    /// Morphological slot identifier to intern into `STRINGS`.
    pub slot: String,
    /// Inflected form text from Wiktionary.
    pub form: String,
}

/// High-level inflected form row input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormInput {
    /// Morphological slot identifier to intern into `STRINGS`.
    pub slot: String,
    /// Inflected form text.
    pub form: String,
    /// Provenance of this form row.
    pub origin: FormOrigin,
    /// Rune keys spelling this form across configured pairings.
    pub rune_keys: Vec<String>,
}

/// High-level etymology link input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EtymologyLinkInput {
    /// Etymological relationship kind.
    pub relation: EtymologyRelation,
    /// Language code to intern into `STRINGS`.
    pub lang: String,
    /// Linked term text (`None` for bare or descriptive uncertainty markers).
    pub term: Option<String>,
    /// Optional gloss of the linked term.
    pub gloss: Option<String>,
    /// Target Wurda entry ID when present in the pack.
    pub target_id: Option<String>,
    /// Source citation for this link.
    pub source: SourceInput,
    /// Review metadata for this link.
    pub review: ReviewInput,
}

/// High-level tree node for descendant reflexes of an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DescendantInput {
    /// Language code to intern into `STRINGS`.
    pub lang: String,
    /// Reflex term in the descendant language.
    pub term: String,
    /// Optional Latin-script spelling preserved verbatim from Wiktionary's `roman` field.
    pub roman: Option<String>,
    /// Target Wurda entry ID when present in the pack.
    pub target_id: Option<String>,
    /// Whether this descendant link is marked uncertain.
    pub uncertain: bool,
    /// Source citation for this descendant node.
    pub source: SourceInput,
    /// Review metadata for this descendant node.
    pub review: ReviewInput,
    /// Nested child reflexes derived from this descendant node.
    pub children: Vec<DescendantInput>,
}

/// High-level etymology section input for one entry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EtymologyInput {
    /// Optional prose etymology summary.
    pub text: Option<String>,
    /// Ancestor, donor, and cognate etymology links.
    pub links: Vec<EtymologyLinkInput>,
    /// Root nodes of the descendant tree.
    pub descendants: Vec<DescendantInput>,
}

/// Full entry payload supplied to [`PackWriter::write`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryInput {
    /// Stable entry identifier.
    pub id: String,
    /// Language code to intern into `STRINGS`.
    pub lang: String,
    /// Headword lemma in Wiktionary notation without the leading asterisk, NFC.
    pub lemma: String,
    /// Universal Dependencies part of speech.
    pub pos: Pos,
    /// Optional affix kind when `pos` is [`Pos::X`].
    pub affix: Option<AffixKind>,
    /// Optional grammatical gender fact.
    pub gender: Option<FactInput<Gender>>,
    /// Optional Morphology inflection class ID fact.
    pub class: Option<FactInput<String>>,
    /// Optional principal-part stems fact.
    pub stems: Option<FactInput<Vec<String>>>,
    /// Per-slot morphological overrides.
    pub overrides: Vec<FormOverrideInput>,
    /// Ordered senses for this entry.
    pub senses: Vec<SenseInput>,
    /// Optional name or name-element metadata.
    pub name: Option<NameInput>,
    /// Wiktionary table forms retained for builder comparison.
    pub wiktionary_forms: Vec<WiktionaryFormInput>,
    /// Rune keys spelling the entry lemma across configured script pairings.
    pub rune_keys: Vec<String>,
    /// Entry-level source citations.
    pub sources: Vec<SourceInput>,
    /// Entry-level review state.
    pub review: ReviewInput,
    /// Packed inflected form rows.
    pub forms: Vec<FormInput>,
    /// Entry etymology prose, links, and descendant tree.
    pub etymology: EtymologyInput,
}

/// Metadata input supplied to [`PackWriter::write`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackMetaInput {
    /// Release data version string (for example `"2027.01.15-1"`).
    pub data_version: String,
    /// Language codes included in this pack.
    pub languages: Vec<String>,
    /// Upstream and curated sources carried by this pack.
    pub sources: Vec<PackSource>,
    /// Combined data licence string.
    pub licence: String,
    /// Combined attribution text shipped with the pack.
    pub attribution: String,
    /// Builder crate version string used to produce the pack.
    pub builder_version: String,
    /// Optional Alphabet rule pack identifier/version.
    pub alphabet_rule_pack: Option<String>,
    /// Optional Morphology table pack identifier/version.
    pub morphology_table_pack: Option<String>,
    /// Orthography major versions used to build rune keys, keyed by pairing ID.
    pub orthography_majors: BTreeMap<String, u16>,
}

/// High-level Wiktionary runic spelling attached to a headword entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunicSpellingInput {
    /// Target active entry ID receiving this runic spelling.
    pub entry_id: String,
    /// Runic headword text as printed in the source dictionary.
    pub runes: String,
    /// Source citation justifying this runic spelling.
    pub source: SourceInput,
}

/// Complete input needed to build a deterministic `.wpk` lexicon pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackInput {
    /// Pack metadata (counts are computed automatically by [`PackWriter::write`]).
    pub meta: PackMetaInput,
    /// Active entries to pack (sorted deterministically by `id`).
    pub entries: Vec<EntryInput>,
    /// Historical ID redirects and retirements (sorted deterministically by `old_id`).
    pub redirects: Vec<RedirectRecord>,
}

#[derive(Default)]
struct Interners {
    str_map: HashMap<String, StringId>,
    strings: Vec<Vec<u8>>,
    src_map: HashMap<SourceRef, SourceId>,
    sources: Vec<SourceRef>,
    rev_map: HashMap<ReviewRecord, ReviewId>,
    reviews: Vec<ReviewRecord>,
    node_map: HashMap<(DescendantNode, Option<StringId>), EtymNodeId>,
    nodes: Vec<DescendantNode>,
    node_romans: Vec<(u32, StringId)>,
}

impl Interners {
    fn intern_str(&mut self, value: &str) -> Result<StringId, WriterError> {
        if let Some(&id) = self.str_map.get(value) {
            return Ok(id);
        }
        let idx = u32::try_from(self.strings.len()).map_err(|_| WriterError::InvalidEntry {
            id: String::new(),
            reason: "string table exceeded u32 capacity".to_owned(),
        })?;
        let id = StringId(idx);
        self.strings.push(value.as_bytes().to_vec());
        self.str_map.insert(value.to_owned(), id);
        Ok(id)
    }

    fn intern_rune_key(&mut self, key: &str) -> Result<RuneKeyRef, WriterError> {
        let (prefix, body) = split_rune_key(key);
        Ok(RuneKeyRef {
            prefix: self.intern_str(prefix)?,
            body: self.intern_str(body)?,
        })
    }

    fn intern_source(&mut self, src: &SourceInput) -> Result<SourceId, WriterError> {
        let compact = match src {
            SourceInput::Wiktionary {
                page,
                url,
                dump_date,
            } => {
                if page.is_empty() || url.is_empty() || dump_date.is_empty() {
                    return Err(WriterError::InvalidEntry {
                        id: String::new(),
                        reason: "wiktionary source fields must be non-empty".to_owned(),
                    });
                }
                SourceRef::Wiktionary(WiktionarySource {
                    page: self.intern_str(page)?,
                    url: self.intern_str(url)?,
                    dump_date: self.intern_str(dump_date)?,
                })
            }
            SourceInput::Work { work, locator } => {
                if work.is_empty() || locator.is_empty() {
                    return Err(WriterError::InvalidEntry {
                        id: String::new(),
                        reason: "work source fields must be non-empty".to_owned(),
                    });
                }
                SourceRef::Work(WorkSource {
                    work: self.intern_str(work)?,
                    locator: self.intern_str(locator)?,
                })
            }
            SourceInput::Inscription { inscription } => {
                if inscription.is_empty() {
                    return Err(WriterError::InvalidEntry {
                        id: String::new(),
                        reason: "inscription source must be non-empty".to_owned(),
                    });
                }
                SourceRef::Inscription(InscriptionSource {
                    inscription: self.intern_str(inscription)?,
                })
            }
        };
        if let Some(&id) = self.src_map.get(&compact) {
            return Ok(id);
        }
        let idx = u32::try_from(self.sources.len()).map_err(|_| WriterError::InvalidEntry {
            id: String::new(),
            reason: "sources table exceeded u32 capacity".to_owned(),
        })?;
        let id = SourceId(idx);
        self.sources.push(compact);
        self.src_map.insert(compact, id);
        Ok(id)
    }

    fn intern_review(&mut self, rev: &ReviewInput) -> Result<ReviewId, WriterError> {
        let compact = ReviewRecord {
            status: rev.status,
            by: rev.by.as_deref().map(|b| self.intern_str(b)).transpose()?,
            date: rev
                .date
                .as_deref()
                .map(|d| self.intern_str(d))
                .transpose()?,
        };
        if let Some(&id) = self.rev_map.get(&compact) {
            return Ok(id);
        }
        let idx = u32::try_from(self.reviews.len()).map_err(|_| WriterError::InvalidEntry {
            id: String::new(),
            reason: "reviews table exceeded u32 capacity".to_owned(),
        })?;
        let id = ReviewId(idx);
        self.reviews.push(compact);
        self.rev_map.insert(compact, id);
        Ok(id)
    }

    /// Interns a descendant subtree deterministically in post-order (children before parents).
    /// Returns `(node_id, total_expanded_nodes_in_subtree)`.
    fn intern_descendant_postorder(
        &mut self,
        root: &DescendantInput,
        entry_first_source: SourceId,
    ) -> Result<(EtymNodeId, u32), WriterError> {
        enum Frame<'a> {
            Enter(&'a DescendantInput),
            Exit(&'a DescendantInput, usize),
        }

        let mut stack: Vec<Frame<'_>> = vec![Frame::Enter(root)];
        let mut child_ids: Vec<EtymNodeId> = Vec::new();
        let mut expanded = 0u32;

        while let Some(frame) = stack.pop() {
            match frame {
                Frame::Enter(node) => {
                    let base = child_ids.len();
                    stack.push(Frame::Exit(node, base));
                    for child in node.children.iter().rev() {
                        stack.push(Frame::Enter(child));
                    }
                }
                Frame::Exit(node, base) => {
                    let children = child_ids.split_off(base);
                    let node_src = self.intern_source(&node.source)?;
                    let own_source = if node_src == entry_first_source {
                        None
                    } else {
                        Some(node_src)
                    };
                    let compact = DescendantNode {
                        lang: self.intern_str(&node.lang)?,
                        term: self.intern_str(&node.term)?,
                        target_id: node
                            .target_id
                            .as_deref()
                            .map(|t| self.intern_str(t))
                            .transpose()?,
                        uncertain: node.uncertain,
                        own_source,
                        review: self.intern_review(&node.review)?,
                        children,
                    };
                    let roman_sid = node
                        .roman
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|r| self.intern_str(r))
                        .transpose()?;
                    let key = (compact.clone(), roman_sid);
                    let id = if let Some(&existing) = self.node_map.get(&key) {
                        existing
                    } else {
                        let idx = u32::try_from(self.nodes.len()).map_err(|_| {
                            WriterError::InvalidEntry {
                                id: String::new(),
                                reason: "ETYM_NODES exceeded u32 capacity".to_owned(),
                            }
                        })?;
                        let nid = EtymNodeId(idx);
                        self.nodes.push(compact);
                        self.node_map.insert(key, nid);
                        if let Some(rsid) = roman_sid {
                            self.node_romans.push((idx, rsid));
                        }
                        nid
                    };
                    child_ids.push(id);
                    expanded = expanded.saturating_add(1);
                }
            }
        }

        let root_id = child_ids.pop().ok_or_else(|| WriterError::InvalidEntry {
            id: String::new(),
            reason: "post-order descendant interning produced no root node".to_owned(),
        })?;
        Ok((root_id, expanded))
    }
}

/// Optional sections of a pack. Empty ones are left out of the file.
#[derive(Debug, Clone, Copy, Default)]
pub struct OptionalSections<'a> {
    /// Section 17 (`NAME_ELEMENTS`).
    pub name_elements: Option<&'a NameElementsData>,
    /// Section 19 (`ENTRY_META`).
    pub entry_meta: Option<&'a EntryMetaSection>,
    /// Section 20 (`CROSS_LINKS`).
    pub cross_links: Option<&'a CrossLinksSection>,
    /// Section 21 (`RUNIC_SPELLINGS`).
    pub runic_spellings: &'a [RunicSpellingInput],
    /// Section 22 (`TEXT_FORMS`). Records refer to entries by their index after sorting by `id`.
    pub text_forms: Option<&'a TextFormsSection>,
    /// Section 23 (`ENTRY_EXTRAS`). Its spellings also go into the lemma index.
    pub entry_extras: Option<&'a EntryExtrasSection>,
}

/// Serializes [`PackInput`] into the deterministic Format 2.0 or 2.1 `WURDAPK\0` pack format.
pub struct PackWriter;

impl PackWriter {
    /// Builds a deterministic, 16-byte section-aligned Format 2.0 lexicon pack buffer.
    pub fn write(input: &PackInput) -> Result<Vec<u8>, WriterError> {
        Self::write_with_name_elements(input, None)
    }

    /// Builds a deterministic, 16-byte section-aligned lexicon pack buffer, optionally
    /// embedding section 17 (`NAME_ELEMENTS`) with format minor version `1`.
    pub fn write_with_name_elements(
        input: &PackInput,
        name_elements: Option<&NameElementsData>,
    ) -> Result<Vec<u8>, WriterError> {
        Self::write_extended(input, name_elements, None, None)
    }

    /// Builds a deterministic, 16-byte section-aligned lexicon pack buffer with optional
    /// section 17 (`NAME_ELEMENTS`), section 19 (`ENTRY_META`), and section 20 (`CROSS_LINKS`).
    /// Omits empty optional sections so packs without them keep format minor `<= 2`.
    pub fn write_extended(
        input: &PackInput,
        name_elements: Option<&NameElementsData>,
        entry_meta: Option<&EntryMetaSection>,
        cross_links: Option<&CrossLinksSection>,
    ) -> Result<Vec<u8>, WriterError> {
        Self::write_with_sections(
            input,
            OptionalSections {
                name_elements,
                entry_meta,
                cross_links,
                ..OptionalSections::default()
            },
        )
    }

    /// Like [`PackWriter::write_extended`], with optional section 21 (`RUNIC_SPELLINGS`, format
    /// minor `4`).
    pub fn write_extended_with_runic(
        input: &PackInput,
        name_elements: Option<&NameElementsData>,
        entry_meta: Option<&EntryMetaSection>,
        cross_links: Option<&CrossLinksSection>,
        runic_spellings: &[RunicSpellingInput],
    ) -> Result<Vec<u8>, WriterError> {
        Self::write_with_sections(
            input,
            OptionalSections {
                name_elements,
                entry_meta,
                cross_links,
                runic_spellings,
                ..OptionalSections::default()
            },
        )
    }

    /// Like [`PackWriter::write_extended`], with optional section 22 (`TEXT_FORMS`, format
    /// minor `4`). Records refer to entries by their index after sorting by `id`.
    pub fn write_with_text_forms(
        input: &PackInput,
        name_elements: Option<&NameElementsData>,
        entry_meta: Option<&EntryMetaSection>,
        cross_links: Option<&CrossLinksSection>,
        text_forms: Option<&TextFormsSection>,
    ) -> Result<Vec<u8>, WriterError> {
        Self::write_with_sections(
            input,
            OptionalSections {
                name_elements,
                entry_meta,
                cross_links,
                text_forms,
                ..OptionalSections::default()
            },
        )
    }

    /// Builds a deterministic, 16-byte section-aligned lexicon pack buffer with the given
    /// optional sections. Empty sections are left out, so packs without sections 19 to 23
    /// keep format minor `<= 2`.
    pub fn write_with_sections(
        input: &PackInput,
        optional: OptionalSections<'_>,
    ) -> Result<Vec<u8>, WriterError> {
        let OptionalSections {
            name_elements,
            entry_meta,
            cross_links,
            runic_spellings,
            text_forms,
            entry_extras,
        } = optional;
        let entry_extras = entry_extras.filter(|x| !x.spellings.is_empty() || x.text.is_some());
        let mut sorted_entries: Vec<&EntryInput> = input.entries.iter().collect();
        sorted_entries.sort_by(|a, b| a.id.cmp(&b.id));

        let mut active_ids = BTreeSet::new();
        for entry in &sorted_entries {
            if entry.id.is_empty() || entry.lemma.is_empty() {
                return Err(WriterError::InvalidEntry {
                    id: entry.id.clone(),
                    reason: "id and lemma must be non-empty".to_owned(),
                });
            }
            if let Err(err) = crate::ids::parse_entry_id(&entry.id) {
                return Err(WriterError::InvalidEntry {
                    id: entry.id.clone(),
                    reason: format!("invalid stable entry ID: {err}"),
                });
            }
            if entry.affix.is_some() && entry.pos != Pos::X {
                return Err(WriterError::InvalidEntry {
                    id: entry.id.clone(),
                    reason: "affix is only valid when pos is Pos::X".to_owned(),
                });
            }
            if entry.sources.is_empty() {
                return Err(WriterError::InvalidEntry {
                    id: entry.id.clone(),
                    reason: "entry must carry at least one source".to_owned(),
                });
            }
            if !active_ids.insert(entry.id.as_str()) {
                return Err(WriterError::DuplicateId(entry.id.clone()));
            }
        }

        let mut sorted_redirects = input.redirects.clone();
        sorted_redirects.sort_by(|a, b| a.old_id.cmp(&b.old_id));
        let mut redirect_ids = BTreeSet::new();
        for rec in &sorted_redirects {
            if active_ids.contains(rec.old_id.as_str()) || !redirect_ids.insert(rec.old_id.clone())
            {
                return Err(WriterError::ConflictingRedirect(rec.old_id.clone()));
            }
        }

        let mut interners = Interners::default();

        // Pass 1 (locality): intern hot search and index fields first in entry ID order
        // so common lookups hit a small set of cached STRINGS blocks.
        for entry in &sorted_entries {
            let _ = interners.intern_str(&entry.lang)?;
            let _ = interners.intern_str(&entry.id)?;
            let _ = interners.intern_str(&entry.lemma)?;
            if let Some(c) = &entry.class {
                let _ = interners.intern_str(&c.value)?;
            }
            for s in &entry.senses {
                let _ = interners.intern_str(&s.id)?;
                for g in &s.glosses {
                    let _ = interners.intern_str(&g.lang)?;
                    let _ = interners.intern_str(&g.text)?;
                }
                for t in &s.tags {
                    let _ = interners.intern_str(t)?;
                }
            }
            for rk in &entry.rune_keys {
                let (prefix, _) = split_rune_key(rk);
                let _ = interners.intern_str(prefix)?;
            }
            for f in &entry.forms {
                let _ = interners.intern_str(&f.slot)?;
                for rk in &f.rune_keys {
                    let (prefix, _) = split_rune_key(rk);
                    let _ = interners.intern_str(prefix)?;
                }
            }
        }

        let mut entry_blobs = Vec::with_capacity(sorted_entries.len());
        let mut form_blobs = Vec::with_capacity(sorted_entries.len());
        let mut etym_blobs = Vec::with_capacity(sorted_entries.len());

        let mut id_fst_entries: Vec<(String, u64)> = Vec::with_capacity(sorted_entries.len());
        let mut lemma_postings: BTreeMap<String, Vec<Posting>> = BTreeMap::new();
        let mut form_postings: BTreeMap<String, Vec<Posting>> = BTreeMap::new();
        let mut gloss_postings: BTreeMap<String, Vec<Posting>> = BTreeMap::new();
        let mut runekey_postings: BTreeMap<String, Vec<Posting>> = BTreeMap::new();

        let mut first_pos = Vec::new();
        let mut second_pos = Vec::new();
        let mut counts = PackCounts {
            entries: u32::try_from(sorted_entries.len()).map_err(|_| {
                WriterError::InvalidEntry {
                    id: String::new(),
                    reason: "entry count exceeds u32".to_owned(),
                }
            })?,
            redirects: u32::try_from(sorted_redirects.len()).map_err(|_| {
                WriterError::InvalidEntry {
                    id: String::new(),
                    reason: "redirect count exceeds u32".to_owned(),
                }
            })?,
            ..PackCounts::default()
        };

        let mut runic_by_entry: HashMap<&str, Vec<&RunicSpellingInput>> = HashMap::new();
        for sp in runic_spellings {
            if !sp.runes.is_empty() {
                runic_by_entry
                    .entry(sp.entry_id.as_str())
                    .or_default()
                    .push(sp);
            }
        }
        let mut runic_records: Vec<RunicSpellingRecord> = Vec::new();

        // Pass 2: convert records, intern remaining strings/sources/reviews/nodes, build postings.
        for (idx, entry) in sorted_entries.iter().enumerate() {
            let entry_idx = idx as u32;
            id_fst_entries.push((entry.id.clone(), u64::from(entry_idx)));

            let folded_lemma = fold_term(&entry.lemma);
            if !folded_lemma.is_empty() {
                lemma_postings
                    .entry(folded_lemma)
                    .or_default()
                    .push(Posting {
                        entry_idx,
                        secondary: 0,
                        flags: 0,
                    });
            }

            if let Some(attached) = runic_by_entry.get(entry.id.as_str()) {
                let mut sp_entries: Vec<RunicSpellingEntry> = Vec::new();
                let mut seen_sp = BTreeSet::new();
                for sp in attached {
                    let folded_runes = fold_term(&sp.runes);
                    if !folded_runes.is_empty() {
                        lemma_postings
                            .entry(folded_runes)
                            .or_default()
                            .push(Posting {
                                entry_idx,
                                secondary: 0,
                                flags: 0,
                            });
                    }
                    let source = interners.intern_source(&sp.source)?;
                    if seen_sp.insert((sp.runes.clone(), source.0)) {
                        sp_entries.push(RunicSpellingEntry {
                            runes: sp.runes.clone(),
                            source,
                        });
                    }
                }
                if !sp_entries.is_empty() {
                    sp_entries
                        .sort_by(|a, b| a.runes.cmp(&b.runes).then(a.source.0.cmp(&b.source.0)));
                    runic_records.push(RunicSpellingRecord {
                        entry_idx,
                        spellings: sp_entries,
                    });
                }
            }

            for rk in &entry.rune_keys {
                if !rk.is_empty() {
                    runekey_postings
                        .entry(rk.clone())
                        .or_default()
                        .push(Posting {
                            entry_idx,
                            secondary: LEMMA_POSTING_SLOT,
                            flags: 0,
                        });
                }
            }

            counts.senses = counts.senses.saturating_add(entry.senses.len() as u32);
            counts.forms = counts.forms.saturating_add(entry.forms.len() as u32);
            counts.etymology_links = counts
                .etymology_links
                .saturating_add(entry.etymology.links.len() as u32);

            for (sense_idx, sense) in entry.senses.iter().enumerate() {
                let first_sense_flag = u32::from(sense_idx == 0);
                for gloss in &sense.glosses {
                    for word in gloss_words(&gloss.text) {
                        gloss_postings.entry(word).or_default().push(Posting {
                            entry_idx,
                            secondary: sense_idx as u32,
                            flags: first_sense_flag,
                        });
                    }
                }
            }

            if let Some(name) = &entry.name {
                counts.names = counts.names.saturating_add(1);
                if name.positions.contains(&Position::First) {
                    first_pos.push(entry_idx);
                }
                if name.positions.contains(&Position::Second) {
                    second_pos.push(entry_idx);
                }
            }

            let record = convert_entry(&mut interners, entry)?;
            let entry_first_source = record.sources[0];
            entry_blobs.push(encode_entry_record(&record)?);

            let forms = convert_forms(
                &mut interners,
                entry,
                entry_idx,
                &mut form_postings,
                &mut runekey_postings,
            )?;
            form_blobs.push(encode_forms_record(&forms)?);

            let (etym, expanded_desc) =
                convert_etymology(&mut interners, &entry.etymology, entry_first_source)?;
            counts.descendants = counts.descendants.saturating_add(expanded_desc);
            etym_blobs.push(encode_etym_record(&etym)?);
        }

        let spelling_secondary = u32::from(input.meta.languages.iter().any(|lang| lang == "ofs"));
        for rec in entry_extras.iter().flat_map(|x| &x.spellings) {
            // Search ranks a match with a non-zero `secondary` below the headword itself (Old Frisian only).
            let spellings = rec.spellings.iter().map(|s| (s, spelling_secondary));
            for (spelling, secondary) in spellings.chain(rec.forms.iter().map(|f| (f, 0))) {
                let folded = fold_term(spelling);
                let postings = lemma_postings.entry(folded).or_default();
                if !postings.iter().any(|p| p.entry_idx == rec.entry_idx) {
                    postings.push(Posting {
                        entry_idx: rec.entry_idx,
                        secondary,
                        flags: 0,
                    });
                }
            }
        }
        lemma_postings.remove("");

        let mut postings_raw = Vec::new();
        let fst_id_bytes = build_fst_map(&id_fst_entries)?;
        let fst_lemma_bytes = build_posting_fst(lemma_postings, &mut postings_raw)?;
        let fst_form_bytes = build_posting_fst(form_postings, &mut postings_raw)?;
        let fst_gloss_bytes = build_posting_fst(gloss_postings, &mut postings_raw)?;
        let fst_runekey_bytes = build_posting_fst(runekey_postings, &mut postings_raw)?;

        let strings_raw = encode_chunked_blobs(&interners.strings, STRING_CHUNK_STRIDE)?;
        let entries_raw = encode_indexed_blobs(&entry_blobs)?;
        let forms_raw = encode_indexed_blobs(&form_blobs)?;
        let etym_raw = encode_indexed_blobs(&etym_blobs)?;

        let mut node_blobs = Vec::with_capacity(interners.nodes.len());
        for node in &interners.nodes {
            node_blobs.push(encode_etym_node(node)?);
        }
        let etym_nodes_raw = encode_chunked_blobs(&node_blobs, ETYM_NODE_CHUNK_STRIDE)?;

        let source_blobs: Vec<Vec<u8>> =
            interners.sources.iter().map(encode_source_record).collect();
        let sources_raw = encode_indexed_blobs(&source_blobs)?;

        let reviews_bytes = encode_reviews_section(&interners.reviews)?;
        let names_bytes = encode_names_section(&NamesSection {
            first_position: first_pos,
            second_position: second_pos,
        })?;
        let redirects_bytes = encode_redirects_section(&sorted_redirects)?;

        let has_extensions = entry_meta.is_some_and(|m| !m.records.is_empty())
            || cross_links.is_some_and(|l| !l.buckets.is_empty())
            || !runic_records.is_empty()
            || text_forms.is_some_and(|t| !t.records.is_empty())
            || entry_extras.is_some();
        let compress = |raw: &[u8]| -> Result<Vec<u8>, PackError> {
            if has_extensions {
                compress_block_section_with(raw, wurda_lexicon::blocks::MAX_BLOCK_SIZE, 19)
            } else {
                compress_block_section(raw)
            }
        };

        let strings_bytes = compress(&strings_raw)?;
        let entries_bytes = compress(&entries_raw)?;
        let forms_bytes = compress(&forms_raw)?;
        let postings_bytes = compress(&postings_raw)?;
        let etym_bytes = compress(&etym_raw)?;
        let etym_nodes_bytes = compress(&etym_nodes_raw)?;
        let sources_bytes = compress(&sources_raw)?;

        let meta = PackMeta {
            data_version: input.meta.data_version.clone(),
            languages: input.meta.languages.clone(),
            sources: input.meta.sources.clone(),
            licence: input.meta.licence.clone(),
            attribution: input.meta.attribution.clone(),
            builder_version: input.meta.builder_version.clone(),
            alphabet_rule_pack: input.meta.alphabet_rule_pack.clone(),
            morphology_table_pack: input.meta.morphology_table_pack.clone(),
            orthography_majors: input.meta.orthography_majors.clone(),
            counts,
        };
        let meta_bytes =
            postcard::to_stdvec(&meta).map_err(|err| WriterError::Postcard(err.to_string()))?;

        let (
            fst_flags,
            fst_id_bytes,
            fst_lemma_bytes,
            fst_form_bytes,
            fst_gloss_bytes,
            fst_runekey_bytes,
        ) = if has_extensions {
            (
                SECTION_FLAG_BLOCK_COMPRESSED,
                compress(&fst_id_bytes)?,
                compress(&fst_lemma_bytes)?,
                compress(&fst_form_bytes)?,
                compress(&fst_gloss_bytes)?,
                compress(&fst_runekey_bytes)?,
            )
        } else {
            (
                0,
                fst_id_bytes,
                fst_lemma_bytes,
                fst_form_bytes,
                fst_gloss_bytes,
                fst_runekey_bytes,
            )
        };

        let mut sections = vec![
            (SectionKind::Meta, 0u32, meta_bytes),
            (
                SectionKind::Strings,
                SECTION_FLAG_BLOCK_COMPRESSED,
                strings_bytes,
            ),
            (
                SectionKind::Entries,
                SECTION_FLAG_BLOCK_COMPRESSED,
                entries_bytes,
            ),
            (
                SectionKind::Forms,
                SECTION_FLAG_BLOCK_COMPRESSED,
                forms_bytes,
            ),
            (
                SectionKind::Postings,
                SECTION_FLAG_BLOCK_COMPRESSED,
                postings_bytes,
            ),
            (SectionKind::FstId, fst_flags, fst_id_bytes),
            (SectionKind::FstLemma, fst_flags, fst_lemma_bytes),
            (SectionKind::FstForm, fst_flags, fst_form_bytes),
            (SectionKind::FstGloss, fst_flags, fst_gloss_bytes),
            (SectionKind::FstRunekey, fst_flags, fst_runekey_bytes),
            (SectionKind::Names, 0, names_bytes),
            (SectionKind::Etym, SECTION_FLAG_BLOCK_COMPRESSED, etym_bytes),
            (SectionKind::Redirects, 0, redirects_bytes),
            (
                SectionKind::EtymNodes,
                SECTION_FLAG_BLOCK_COMPRESSED,
                etym_nodes_bytes,
            ),
            (
                SectionKind::Sources,
                SECTION_FLAG_BLOCK_COMPRESSED,
                sources_bytes,
            ),
            (SectionKind::Reviews, 0, reviews_bytes),
        ];

        let mut minor = FORMAT_MINOR;
        if let Some(data) = name_elements {
            sections.push((
                SectionKind::NameElements,
                0,
                encode_name_elements_section(data)?,
            ));
            minor = minor.max(1);
        }
        if !interners.node_romans.is_empty() {
            sections.push((
                SectionKind::DescendantRomans,
                0,
                encode_descendant_romans_section(&interners.node_romans)?,
            ));
            minor = minor.max(2);
        }
        if let Some(meta) = entry_meta
            && !meta.records.is_empty()
        {
            sections.push((
                SectionKind::EntryMeta,
                SECTION_FLAG_BLOCK_COMPRESSED,
                compress(&encode_entry_meta_section(meta)?)?,
            ));
            minor = minor.max(3);
        }
        if let Some(links) = cross_links
            && !links.buckets.is_empty()
        {
            sections.push((
                SectionKind::CrossLinks,
                SECTION_FLAG_BLOCK_COMPRESSED,
                compress(&encode_cross_links_section(links)?)?,
            ));
            minor = minor.max(3);
        }
        if !runic_records.is_empty() {
            let section = RunicSpellingsSection {
                records: runic_records,
            };
            sections.push((
                SectionKind::RunicSpellings,
                SECTION_FLAG_BLOCK_COMPRESSED,
                compress(&encode_runic_spellings_section(&section)?)?,
            ));
            minor = minor.max(4);
        }
        if let Some(texts) = text_forms
            && !texts.records.is_empty()
        {
            sections.push((
                SectionKind::TextForms,
                SECTION_FLAG_BLOCK_COMPRESSED,
                compress(&encode_text_forms_section(texts)?)?,
            ));
            minor = minor.max(4);
        }
        if let Some(extras) = entry_extras {
            sections.push((
                SectionKind::EntryExtras,
                SECTION_FLAG_BLOCK_COMPRESSED,
                compress(&encode_entry_extras_section(extras)?)?,
            ));
            minor = minor.max(5);
        }

        assemble_container(&sections, minor)
    }
}

fn assemble_container(
    sections: &[(SectionKind, u32, Vec<u8>)],
    minor: u16,
) -> Result<Vec<u8>, WriterError> {
    let dir_size = HEADER_SIZE + sections.len() * SECTION_ENTRY_SIZE;
    let mut out = vec![0u8; dir_size];

    let mut entries = Vec::with_capacity(sections.len());
    for (kind, flags, payload) in sections {
        let aligned = align_up_16(out.len());
        out.resize(aligned, 0);
        let offset = out.len() as u64;
        let length = payload.len() as u64;
        let digest = Sha256::digest(payload);
        let mut sha256 = [0u8; 32];
        sha256.copy_from_slice(&digest);
        out.extend_from_slice(payload);

        entries.push(SectionEntry {
            kind_raw: kind.as_u32(),
            kind: Some(*kind),
            flags: *flags,
            offset,
            length,
            sha256,
        });
    }

    let header = PackHeader {
        major: FORMAT_MAJOR,
        minor,
        flags: 0,
        section_count: u32::try_from(entries.len()).map_err(|_| WriterError::InvalidEntry {
            id: String::new(),
            reason: "section count exceeds u32".to_owned(),
        })?,
    };
    out[0..HEADER_SIZE].copy_from_slice(&header.encode());
    for (idx, entry) in entries.iter().enumerate() {
        let start = HEADER_SIZE + idx * SECTION_ENTRY_SIZE;
        out[start..start + SECTION_ENTRY_SIZE].copy_from_slice(&entry.encode());
    }

    Ok(out)
}

fn convert_entry(
    interners: &mut Interners,
    input: &EntryInput,
) -> Result<EntryRecord, WriterError> {
    let id = interners.intern_str(&input.id)?;
    let lang = interners.intern_str(&input.lang)?;
    let lemma = interners.intern_str(&input.lemma)?;
    let gender = input
        .gender
        .as_ref()
        .map(|fact| {
            Ok::<Fact<Gender>, WriterError>(Fact {
                value: fact.value,
                source: interners.intern_source(&fact.source)?,
                review: interners.intern_review(&fact.review)?,
            })
        })
        .transpose()?;
    let class = input
        .class
        .as_ref()
        .map(|fact| {
            Ok::<Fact<StringId>, WriterError>(Fact {
                value: interners.intern_str(&fact.value)?,
                source: interners.intern_source(&fact.source)?,
                review: interners.intern_review(&fact.review)?,
            })
        })
        .transpose()?;
    let stems = input
        .stems
        .as_ref()
        .map(|fact| {
            let mut vals = Vec::with_capacity(fact.value.len());
            for s in &fact.value {
                vals.push(interners.intern_str(s)?);
            }
            Ok::<Fact<Vec<StringId>>, WriterError>(Fact {
                value: vals,
                source: interners.intern_source(&fact.source)?,
                review: interners.intern_review(&fact.review)?,
            })
        })
        .transpose()?;

    let mut overrides = Vec::with_capacity(input.overrides.len());
    for ov in &input.overrides {
        overrides.push(FormOverride {
            kind: ov.kind,
            slot: interners.intern_str(&ov.slot)?,
            form: ov
                .form
                .as_deref()
                .map(|f| interners.intern_str(f))
                .transpose()?,
            source: interners.intern_source(&ov.source)?,
            review: interners.intern_review(&ov.review)?,
        });
    }

    let mut senses = Vec::with_capacity(input.senses.len());
    for sense in &input.senses {
        let mut glosses = Vec::with_capacity(sense.glosses.len());
        for g in &sense.glosses {
            glosses.push(Gloss {
                lang: interners.intern_str(&g.lang)?,
                text: interners.intern_str(&g.text)?,
                source: interners.intern_source(&g.source)?,
                review: interners.intern_review(&g.review)?,
            });
        }
        let mut tags = Vec::with_capacity(sense.tags.len());
        for t in &sense.tags {
            tags.push(interners.intern_str(t)?);
        }
        senses.push(Sense {
            id: interners.intern_str(&sense.id)?,
            glosses,
            tags,
        });
    }

    let name = if let Some(n) = &input.name {
        let mut sources = Vec::with_capacity(n.sources.len());
        for s in &n.sources {
            sources.push(interners.intern_source(s)?);
        }
        Some(NameData {
            kind: n.kind,
            positions: n.positions.clone(),
            compounding_stem: n
                .compounding_stem
                .as_deref()
                .map(|s| interners.intern_str(s))
                .transpose()?,
            gender: n.gender,
            sources,
            review: interners.intern_review(&n.review)?,
        })
    } else {
        None
    };

    let mut wiktionary_forms = Vec::with_capacity(input.wiktionary_forms.len());
    for wf in &input.wiktionary_forms {
        wiktionary_forms.push(WiktionaryForm {
            slot: interners.intern_str(&wf.slot)?,
            form: interners.intern_str(&wf.form)?,
        });
    }

    let mut rune_keys = Vec::with_capacity(input.rune_keys.len());
    for rk in &input.rune_keys {
        rune_keys.push(interners.intern_rune_key(rk)?);
    }

    let mut sources = Vec::with_capacity(input.sources.len());
    for s in &input.sources {
        sources.push(interners.intern_source(s)?);
    }

    let review = interners.intern_review(&input.review)?;

    Ok(EntryRecord {
        id,
        lang,
        lemma,
        pos: input.pos,
        affix: input.affix,
        gender,
        class,
        stems,
        overrides,
        senses,
        name,
        wiktionary_forms,
        rune_keys,
        sources,
        review,
    })
}

fn convert_forms(
    interners: &mut Interners,
    input: &EntryInput,
    entry_idx: u32,
    form_postings: &mut BTreeMap<String, Vec<Posting>>,
    runekey_postings: &mut BTreeMap<String, Vec<Posting>>,
) -> Result<EntryForms, WriterError> {
    let mut rows = Vec::with_capacity(input.forms.len());
    for (form_idx, f) in input.forms.iter().enumerate() {
        let slot = interners.intern_str(&f.slot)?;
        let form = interners.intern_str(&f.form)?;
        let origin_flag = match f.origin {
            FormOrigin::Generated => 0,
            FormOrigin::Overridden => 1,
            FormOrigin::Wiktionary => 2,
            FormOrigin::Curated => 3,
        };
        let folded = fold_term(&f.form);
        if !folded.is_empty() {
            form_postings.entry(folded).or_default().push(Posting {
                entry_idx,
                secondary: form_idx as u32,
                flags: origin_flag,
            });
        }
        let mut rune_keys = Vec::with_capacity(f.rune_keys.len());
        for rk in &f.rune_keys {
            if !rk.is_empty() {
                runekey_postings
                    .entry(rk.clone())
                    .or_default()
                    .push(Posting {
                        entry_idx,
                        secondary: form_idx as u32,
                        flags: origin_flag,
                    });
            }
            rune_keys.push(interners.intern_rune_key(rk)?);
        }
        rows.push(FormRow {
            slot,
            form,
            origin: f.origin,
            rune_keys,
        });
    }
    Ok(EntryForms { rows })
}

fn convert_etymology(
    interners: &mut Interners,
    input: &EtymologyInput,
    entry_first_source: SourceId,
) -> Result<(EntryEtymology, u32), WriterError> {
    let mut links = Vec::with_capacity(input.links.len());
    for l in &input.links {
        links.push(EtymologyLink {
            relation: l.relation,
            lang: interners.intern_str(&l.lang)?,
            term: l
                .term
                .as_deref()
                .map(|t| interners.intern_str(t))
                .transpose()?,
            gloss: l
                .gloss
                .as_deref()
                .map(|g| interners.intern_str(g))
                .transpose()?,
            target_id: l
                .target_id
                .as_deref()
                .map(|t| interners.intern_str(t))
                .transpose()?,
            source: interners.intern_source(&l.source)?,
            review: interners.intern_review(&l.review)?,
        });
    }

    let mut root_nodes = Vec::with_capacity(input.descendants.len());
    let mut total_expanded = 0u32;
    for root in &input.descendants {
        let (nid, expanded) = interners.intern_descendant_postorder(root, entry_first_source)?;
        root_nodes.push(nid);
        total_expanded = total_expanded.saturating_add(expanded);
    }

    let text = input
        .text
        .as_deref()
        .map(|t| interners.intern_str(t))
        .transpose()?;
    Ok((
        EntryEtymology {
            text,
            links,
            root_nodes,
        },
        total_expanded,
    ))
}

fn build_fst_map(entries: &[(String, u64)]) -> Result<Vec<u8>, WriterError> {
    let mut builder = fst::MapBuilder::memory();
    for (key, val) in entries {
        builder
            .insert(key.as_bytes(), *val)
            .map_err(|err| WriterError::Fst(err.to_string()))?;
    }
    builder
        .into_inner()
        .map_err(|err| WriterError::Fst(err.to_string()))
}

fn build_posting_fst(
    postings_map: BTreeMap<String, Vec<Posting>>,
    postings_buf: &mut Vec<u8>,
) -> Result<Vec<u8>, WriterError> {
    let mut fst_entries = Vec::with_capacity(postings_map.len());
    for (key, mut list) in postings_map {
        list.sort_unstable();
        list.dedup();
        let offset = postings_buf.len() as u64;
        encode_delta_postings(&list, postings_buf)?;
        fst_entries.push((key, offset));
    }
    build_fst_map(&fst_entries)
}

fn gloss_words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect()
}
