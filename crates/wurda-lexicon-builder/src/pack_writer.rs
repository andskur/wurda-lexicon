//! Deterministic binary pack writer for Wurda lexicon packs.

use std::collections::{BTreeMap, BTreeSet};

use rkyv::rancor::Error as RkyvError;
use sha2::{Digest, Sha256};
use thiserror::Error;
use wurda_lexicon::format::{
    FORMAT_MAJOR, FORMAT_MINOR, HEADER_SIZE, Posting, SECTION_ENTRY_SIZE, SectionEntry,
    SectionKind, align_up_16, encode_indexed_blobs, encode_postings, encode_string_table,
    fold_term,
};
use wurda_lexicon::{
    AffixKind, DescendantNode, EntryEtymology, EntryForms, EntryRecord, EtymologyLink,
    EtymologyRelation, Fact, FormOrigin, FormOverride, FormRow, Gender, Gloss, InscriptionSource,
    LEMMA_POSTING_SLOT, NameData, NameKind, NamesSection, OverrideKind, PackCounts, PackError,
    PackHeader, PackMeta, PackSource, Pos, Position, RedirectRecord, RedirectsSection,
    ReviewRecord, ReviewStatus, Sense, SourceRef, StringId, WiktionaryForm, WiktionarySource,
    WorkSource,
};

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

    /// Failed to serialize a record with rkyv.
    #[error("rkyv serialization failed: {0}")]
    Rkyv(String),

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
struct StringInterner {
    map: BTreeMap<String, StringId>,
    list: Vec<String>,
}

impl StringInterner {
    fn intern(&mut self, value: &str) -> Result<StringId, WriterError> {
        if let Some(&id) = self.map.get(value) {
            return Ok(id);
        }
        let idx = u32::try_from(self.list.len()).map_err(|_| WriterError::InvalidEntry {
            id: String::new(),
            reason: "string table exceeded u32 capacity".to_owned(),
        })?;
        let id = StringId(idx);
        let owned = value.to_owned();
        self.list.push(owned.clone());
        self.map.insert(owned, id);
        Ok(id)
    }

    fn intern_source(&mut self, src: &SourceInput) -> Result<SourceRef, WriterError> {
        Ok(match src {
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
                    page: page.clone(),
                    url: url.clone(),
                    dump_date: dump_date.clone(),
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
                    work: self.intern(work)?,
                    locator: locator.clone(),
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
                    inscription: self.intern(inscription)?,
                })
            }
        })
    }

    fn intern_review(&mut self, rev: &ReviewInput) -> Result<ReviewRecord, WriterError> {
        Ok(ReviewRecord {
            status: rev.status,
            by: rev.by.as_deref().map(|b| self.intern(b)).transpose()?,
            date: rev.date.clone(),
        })
    }
}

/// Serializes [`PackInput`] into the binary `WURDAPK\0` pack format.
pub struct PackWriter;

impl PackWriter {
    /// Builds a deterministic, 16-byte section-aligned lexicon pack buffer.
    pub fn write(input: &PackInput) -> Result<Vec<u8>, WriterError> {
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

        let mut interner = StringInterner::default();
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

            let record = convert_entry(&mut interner, entry)?;
            entry_blobs.push(serialize_rkyv(&record)?);

            let forms = convert_forms(
                &mut interner,
                entry,
                entry_idx,
                &mut form_postings,
                &mut runekey_postings,
            )?;
            form_blobs.push(serialize_rkyv(&forms)?);

            let etym = convert_etymology(&mut interner, &entry.etymology)?;
            counts.descendants = counts
                .descendants
                .saturating_add(etym.descendants.len() as u32);
            etym_blobs.push(serialize_rkyv(&etym)?);
        }

        let mut postings_bytes = Vec::new();
        let fst_id_bytes = build_fst_map(&id_fst_entries)?;
        let fst_lemma_bytes = build_posting_fst(lemma_postings, &mut postings_bytes)?;
        let fst_form_bytes = build_posting_fst(form_postings, &mut postings_bytes)?;
        let fst_gloss_bytes = build_posting_fst(gloss_postings, &mut postings_bytes)?;
        let fst_runekey_bytes = build_posting_fst(runekey_postings, &mut postings_bytes)?;

        let strings_bytes = encode_string_table(&interner.list)?;
        let entries_bytes = encode_indexed_blobs(&entry_blobs)?;
        let forms_bytes = encode_indexed_blobs(&form_blobs)?;
        let etym_bytes = encode_indexed_blobs(&etym_blobs)?;
        let names_bytes = serialize_rkyv(&NamesSection {
            first_position: first_pos,
            second_position: second_pos,
        })?;
        let redirects_bytes = serialize_rkyv(&RedirectsSection {
            records: sorted_redirects,
        })?;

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

        let sections = [
            (SectionKind::Meta, meta_bytes),
            (SectionKind::Strings, strings_bytes),
            (SectionKind::Entries, entries_bytes),
            (SectionKind::Forms, forms_bytes),
            (SectionKind::Postings, postings_bytes),
            (SectionKind::FstId, fst_id_bytes),
            (SectionKind::FstLemma, fst_lemma_bytes),
            (SectionKind::FstForm, fst_form_bytes),
            (SectionKind::FstGloss, fst_gloss_bytes),
            (SectionKind::FstRunekey, fst_runekey_bytes),
            (SectionKind::Names, names_bytes),
            (SectionKind::Etym, etym_bytes),
            (SectionKind::Redirects, redirects_bytes),
        ];

        assemble_container(&sections)
    }
}

fn assemble_container(sections: &[(SectionKind, Vec<u8>)]) -> Result<Vec<u8>, WriterError> {
    let dir_size = HEADER_SIZE + sections.len() * SECTION_ENTRY_SIZE;
    let mut out = vec![0u8; dir_size];

    let mut entries = Vec::with_capacity(sections.len());
    for (kind, payload) in sections {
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
            flags: 0,
            offset,
            length,
            sha256,
        });
    }

    let header = PackHeader {
        major: FORMAT_MAJOR,
        minor: FORMAT_MINOR,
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
    interner: &mut StringInterner,
    input: &EntryInput,
) -> Result<EntryRecord, WriterError> {
    let lang = interner.intern(&input.lang)?;
    let gender = input
        .gender
        .as_ref()
        .map(|fact| {
            Ok::<Fact<Gender>, WriterError>(Fact {
                value: fact.value,
                source: interner.intern_source(&fact.source)?,
                review: interner.intern_review(&fact.review)?,
            })
        })
        .transpose()?;
    let class = input
        .class
        .as_ref()
        .map(|fact| {
            Ok::<Fact<StringId>, WriterError>(Fact {
                value: interner.intern(&fact.value)?,
                source: interner.intern_source(&fact.source)?,
                review: interner.intern_review(&fact.review)?,
            })
        })
        .transpose()?;
    let stems = input
        .stems
        .as_ref()
        .map(|fact| {
            Ok::<Fact<Vec<String>>, WriterError>(Fact {
                value: fact.value.clone(),
                source: interner.intern_source(&fact.source)?,
                review: interner.intern_review(&fact.review)?,
            })
        })
        .transpose()?;

    let mut overrides = Vec::with_capacity(input.overrides.len());
    for ov in &input.overrides {
        overrides.push(FormOverride {
            kind: ov.kind,
            slot: interner.intern(&ov.slot)?,
            form: ov.form.clone(),
            source: interner.intern_source(&ov.source)?,
            review: interner.intern_review(&ov.review)?,
        });
    }

    let mut senses = Vec::with_capacity(input.senses.len());
    for sense in &input.senses {
        let mut glosses = Vec::with_capacity(sense.glosses.len());
        for g in &sense.glosses {
            glosses.push(Gloss {
                lang: interner.intern(&g.lang)?,
                text: g.text.clone(),
                source: interner.intern_source(&g.source)?,
                review: interner.intern_review(&g.review)?,
            });
        }
        let mut tags = Vec::with_capacity(sense.tags.len());
        for t in &sense.tags {
            tags.push(interner.intern(t)?);
        }
        senses.push(Sense {
            id: sense.id.clone(),
            glosses,
            tags,
        });
    }

    let name = if let Some(n) = &input.name {
        let mut sources = Vec::with_capacity(n.sources.len());
        for s in &n.sources {
            sources.push(interner.intern_source(s)?);
        }
        Some(NameData {
            kind: n.kind,
            positions: n.positions.clone(),
            compounding_stem: n.compounding_stem.clone(),
            gender: n.gender,
            sources,
            review: interner.intern_review(&n.review)?,
        })
    } else {
        None
    };

    let mut wiktionary_forms = Vec::with_capacity(input.wiktionary_forms.len());
    for wf in &input.wiktionary_forms {
        wiktionary_forms.push(WiktionaryForm {
            slot: interner.intern(&wf.slot)?,
            form: wf.form.clone(),
        });
    }

    let mut sources = Vec::with_capacity(input.sources.len());
    for s in &input.sources {
        sources.push(interner.intern_source(s)?);
    }

    let review = interner.intern_review(&input.review)?;

    Ok(EntryRecord {
        id: input.id.clone(),
        lang,
        lemma: input.lemma.clone(),
        pos: input.pos,
        affix: input.affix,
        gender,
        class,
        stems,
        overrides,
        senses,
        name,
        wiktionary_forms,
        rune_keys: input.rune_keys.clone(),
        sources,
        review,
    })
}

fn convert_forms(
    interner: &mut StringInterner,
    input: &EntryInput,
    entry_idx: u32,
    form_postings: &mut BTreeMap<String, Vec<Posting>>,
    runekey_postings: &mut BTreeMap<String, Vec<Posting>>,
) -> Result<EntryForms, WriterError> {
    let mut rows = Vec::with_capacity(input.forms.len());
    for (form_idx, f) in input.forms.iter().enumerate() {
        let slot = interner.intern(&f.slot)?;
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
        }
        rows.push(FormRow {
            slot,
            form: f.form.clone(),
            origin: f.origin,
            rune_keys: f.rune_keys.clone(),
        });
    }
    Ok(EntryForms { rows })
}

fn convert_etymology(
    interner: &mut StringInterner,
    input: &EtymologyInput,
) -> Result<EntryEtymology, WriterError> {
    let mut links = Vec::with_capacity(input.links.len());
    for l in &input.links {
        links.push(EtymologyLink {
            relation: l.relation,
            lang: interner.intern(&l.lang)?,
            term: l.term.clone(),
            gloss: l.gloss.clone(),
            target_id: l.target_id.clone(),
            source: interner.intern_source(&l.source)?,
            review: interner.intern_review(&l.review)?,
        });
    }

    let mut descendants = Vec::new();
    for root in &input.descendants {
        flatten_descendant(interner, root, None, &mut descendants)?;
    }

    Ok(EntryEtymology {
        text: input.text.clone(),
        links,
        descendants,
    })
}

fn flatten_descendant(
    interner: &mut StringInterner,
    node: &DescendantInput,
    parent_index: Option<u32>,
    out: &mut Vec<DescendantNode>,
) -> Result<(), WriterError> {
    let self_index = u32::try_from(out.len()).map_err(|_| WriterError::InvalidEntry {
        id: String::new(),
        reason: "descendant tree exceeded u32 capacity".to_owned(),
    })?;
    out.push(DescendantNode {
        parent_index,
        lang: interner.intern(&node.lang)?,
        term: node.term.clone(),
        target_id: node.target_id.clone(),
        uncertain: node.uncertain,
        source: interner.intern_source(&node.source)?,
        review: interner.intern_review(&node.review)?,
    });
    for child in &node.children {
        flatten_descendant(interner, child, Some(self_index), out)?;
    }
    Ok(())
}

fn serialize_rkyv<T>(value: &T) -> Result<Vec<u8>, WriterError>
where
    T: for<'a> rkyv::Serialize<
            rkyv::api::high::HighSerializer<
                rkyv::util::AlignedVec,
                rkyv::ser::allocator::ArenaHandle<'a>,
                RkyvError,
            >,
        >,
{
    let aligned =
        rkyv::to_bytes::<RkyvError>(value).map_err(|err| WriterError::Rkyv(err.to_string()))?;
    Ok(aligned.to_vec())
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
        encode_postings(&list, postings_buf)?;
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
