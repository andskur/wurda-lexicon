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
    AffixKind, DescendantLink, EntryEtymology, EntryForms, EntryRecord, EtymologyLink,
    EtymologyRelation, FormOrigin, FormOverride, FormRow, Gender, Gloss, LEMMA_POSTING_SLOT,
    NameData, NameKind, NamesSection, OverrideKind, PackCounts, PackError, PackHeader, PackMeta,
    PackSource, Pos, Position, RedirectRecord, RedirectsSection, ReviewRecord, ReviewStatus, Sense,
    SourceRef, StringId, WiktionaryForm,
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
    InvalidEntry { id: String, reason: String },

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
    Wiktionary {
        page: String,
        url: String,
        dump_date: String,
    },
    Work {
        work: String,
        locator: String,
    },
    Inscription {
        inscription: String,
    },
}

/// High-level review metadata input using plain strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewInput {
    pub status: ReviewStatus,
    pub by: Option<String>,
    pub date: Option<String>,
}

/// High-level gloss input using plain strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlossInput {
    pub lang: String,
    pub text: String,
    pub source: SourceInput,
    pub review: ReviewInput,
}

/// High-level sense input using plain strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SenseInput {
    pub id: String,
    pub glosses: Vec<GlossInput>,
    pub tags: Vec<String>,
}

/// High-level morphological override input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormOverrideInput {
    pub kind: OverrideKind,
    pub slot: String,
    pub form: Option<String>,
}

/// High-level name and name-element input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameInput {
    pub kind: NameKind,
    pub positions: Vec<Position>,
    pub compounding_stem: Option<String>,
    pub gender: Option<Gender>,
    pub sources: Vec<SourceInput>,
}

/// High-level Wiktionary form input kept for builder comparisons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WiktionaryFormInput {
    pub slot: String,
    pub form: String,
}

/// High-level inflected form row input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormInput {
    pub slot: String,
    pub form: String,
    pub origin: FormOrigin,
    pub rune_keys: Vec<String>,
}

/// High-level etymology link input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EtymologyLinkInput {
    pub relation: EtymologyRelation,
    pub lang: String,
    pub term: String,
    pub gloss: Option<String>,
    pub target_id: Option<String>,
    pub source: Option<SourceInput>,
    pub review: Option<ReviewInput>,
}

/// High-level descendant link input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DescendantInput {
    pub lang: String,
    pub term: String,
    pub target_id: Option<String>,
    pub uncertain: bool,
    pub source: Option<SourceInput>,
    pub review: Option<ReviewInput>,
}

/// High-level etymology section input for one entry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EtymologyInput {
    pub text: Option<String>,
    pub links: Vec<EtymologyLinkInput>,
    pub descendants: Vec<DescendantInput>,
}

/// Full entry payload supplied to [`PackWriter::write`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryInput {
    pub id: String,
    pub lang: String,
    pub lemma: String,
    pub pos: Pos,
    pub affix: Option<AffixKind>,
    pub gender: Option<Gender>,
    pub class: Option<String>,
    pub stems: Vec<String>,
    pub overrides: Vec<FormOverrideInput>,
    pub senses: Vec<SenseInput>,
    pub name: Option<NameInput>,
    pub wiktionary_forms: Vec<WiktionaryFormInput>,
    pub rune_keys: Vec<String>,
    pub sources: Vec<SourceInput>,
    pub review: ReviewInput,
    pub forms: Vec<FormInput>,
    pub etymology: EtymologyInput,
}

/// Metadata input supplied to [`PackWriter::write`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackMetaInput {
    pub data_version: String,
    pub languages: Vec<String>,
    pub sources: Vec<PackSource>,
    pub licence: String,
    pub attribution: String,
    pub builder_version: String,
    pub alphabet_rule_pack: Option<String>,
    pub morphology_table_pack: Option<String>,
    pub orthography_majors: BTreeMap<String, u16>,
}

/// Complete input needed to build a deterministic `.wpk` lexicon pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackInput {
    pub meta: PackMetaInput,
    pub entries: Vec<EntryInput>,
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
            } => SourceRef::Wiktionary {
                page: page.clone(),
                url: url.clone(),
                dump_date: dump_date.clone(),
            },
            SourceInput::Work { work, locator } => SourceRef::Work {
                work: self.intern(work)?,
                locator: locator.clone(),
            },
            SourceInput::Inscription { inscription } => SourceRef::Inscription {
                inscription: self.intern(inscription)?,
            },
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
            counts.descendants = counts
                .descendants
                .saturating_add(entry.etymology.descendants.len() as u32);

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
    let class = input
        .class
        .as_deref()
        .map(|c| interner.intern(c))
        .transpose()?;

    let mut overrides = Vec::with_capacity(input.overrides.len());
    for ov in &input.overrides {
        overrides.push(FormOverride {
            kind: ov.kind,
            slot: interner.intern(&ov.slot)?,
            form: ov.form.clone(),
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
        gender: input.gender,
        class,
        stems: input.stems.clone(),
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
            source: l
                .source
                .as_ref()
                .map(|s| interner.intern_source(s))
                .transpose()?,
            review: l
                .review
                .as_ref()
                .map(|r| interner.intern_review(r))
                .transpose()?,
        });
    }

    let mut descendants = Vec::with_capacity(input.descendants.len());
    for d in &input.descendants {
        descendants.push(DescendantLink {
            lang: interner.intern(&d.lang)?,
            term: d.term.clone(),
            target_id: d.target_id.clone(),
            uncertain: d.uncertain,
            source: d
                .source
                .as_ref()
                .map(|s| interner.intern_source(s))
                .transpose()?,
            review: d
                .review
                .as_ref()
                .map(|r| interner.intern_review(r))
                .transpose()?,
        });
    }

    Ok(EntryEtymology {
        text: input.text.clone(),
        links,
        descendants,
    })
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
