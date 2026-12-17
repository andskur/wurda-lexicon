//! Pure-Rust, zero-copy lexicon pack reader.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use rkyv::Portable;
use rkyv::api::high::{HighDeserializer, HighValidator};
use rkyv::bytecheck::CheckBytes;
use rkyv::rancor::Error as RkyvError;
use sha2::{Digest, Sha256};

use crate::error::PackError;
use crate::format::{
    PackHeader, Posting, SectionEntry, SectionKind, decode_postings, fold_term, indexed_blob_slice,
    string_table_get, validate_indexed_blobs, validate_postings_section, validate_string_table,
};
use crate::model::{
    ArchivedEntryEtymology, ArchivedEntryForms, ArchivedEntryRecord, ArchivedNamesSection,
    ArchivedPos, ArchivedRedirectTarget, ArchivedRedirectsSection, EntryEtymology, EntryForms,
    EntryRecord, EntryRef, FormHit, FormOrigin, PackMeta, Pos, Position, Resolution, StringId,
};

/// Sentinel `secondary` posting value indicating a lemma-level rune key.
pub const LEMMA_POSTING_SLOT: u32 = u32::MAX;

const MAX_REDIRECT_HOPS: usize = 8;

#[derive(Debug, Clone)]
struct ArcSpan {
    bytes: Arc<[u8]>,
    start: usize,
    end: usize,
}

impl ArcSpan {
    fn from_range(bytes: Arc<[u8]>, range: Range<usize>) -> Self {
        Self {
            bytes,
            start: range.start,
            end: range.end,
        }
    }
}

impl AsRef<[u8]> for ArcSpan {
    fn as_ref(&self) -> &[u8] {
        &self.bytes[self.start..self.end]
    }
}

/// Read-only, memory-mappable Wurda lexicon pack backed by shared bytes.
#[derive(Debug, Clone)]
pub struct Pack {
    bytes: Arc<[u8]>,
    header: PackHeader,
    sections: Vec<SectionEntry>,
    meta_range: Range<usize>,
    strings_range: Range<usize>,
    entries_range: Range<usize>,
    forms_range: Range<usize>,
    postings_range: Range<usize>,
    names_range: Range<usize>,
    etym_range: Range<usize>,
    redirects_range: Range<usize>,
    meta: PackMeta,
    entry_count: u32,
    fst_id: fst::Map<ArcSpan>,
    fst_lemma: fst::Map<ArcSpan>,
    fst_form: fst::Map<ArcSpan>,
    fst_gloss: fst::Map<ArcSpan>,
    fst_runekey: fst::Map<ArcSpan>,
}

impl Pack {
    /// Opens and validates a lexicon pack from an immutable shared byte buffer.
    ///
    /// Validates header magic, format major version, section alignment and
    /// bounds, metadata, string table, archived records, and FST headers.
    /// Unknown section kinds are preserved for [`Pack::verify`] and otherwise
    /// ignored so minor format additions stay backwards-compatible.
    pub fn open(bytes: Arc<[u8]>) -> Result<Self, PackError> {
        let header = PackHeader::decode(&bytes)?;
        let table_end = crate::format::HEADER_SIZE
            + (header.section_count as usize) * crate::format::SECTION_ENTRY_SIZE;

        let mut sections = Vec::with_capacity(header.section_count as usize);
        let mut known_ranges: [Option<Range<usize>>; 13] = Default::default();

        for i in 0..header.section_count as usize {
            let off = crate::format::HEADER_SIZE + i * crate::format::SECTION_ENTRY_SIZE;
            let entry = SectionEntry::decode(
                &bytes[off..off + crate::format::SECTION_ENTRY_SIZE],
                table_end,
                bytes.len(),
            )?;
            if let Some(kind) = entry.kind {
                let slot = (kind.as_u32() as usize) - 1;
                if known_ranges[slot].is_some() {
                    return Err(PackError::Bounds(format!(
                        "duplicate section kind {}",
                        entry.kind_raw
                    )));
                }
                known_ranges[slot] = Some(entry.byte_range()?);
            }
            sections.push(entry);
        }

        check_non_overlapping(&sections)?;

        let take_range = |kind: SectionKind| -> Result<Range<usize>, PackError> {
            known_ranges[(kind.as_u32() as usize) - 1]
                .clone()
                .ok_or_else(|| {
                    PackError::Bounds(format!("missing required section {}", kind.as_u32()))
                })
        };

        let meta_range = take_range(SectionKind::Meta)?;
        let strings_range = take_range(SectionKind::Strings)?;
        let entries_range = take_range(SectionKind::Entries)?;
        let forms_range = take_range(SectionKind::Forms)?;
        let postings_range = take_range(SectionKind::Postings)?;
        let fst_id_range = take_range(SectionKind::FstId)?;
        let fst_lemma_range = take_range(SectionKind::FstLemma)?;
        let fst_form_range = take_range(SectionKind::FstForm)?;
        let fst_gloss_range = take_range(SectionKind::FstGloss)?;
        let fst_runekey_range = take_range(SectionKind::FstRunekey)?;
        let names_range = take_range(SectionKind::Names)?;
        let etym_range = take_range(SectionKind::Etym)?;
        let redirects_range = take_range(SectionKind::Redirects)?;

        let meta: PackMeta = postcard::from_bytes(&bytes[meta_range.clone()])
            .map_err(|err| PackError::Archive(format!("META decode failed: {err}")))?;

        let _string_count = validate_string_table(&bytes[strings_range.clone()])?;

        let entry_count = validate_indexed_blobs(&bytes[entries_range.clone()], |slice| {
            access_archived::<ArchivedEntryRecord>(slice).map(|_| ())
        })?;
        let forms_count = validate_indexed_blobs(&bytes[forms_range.clone()], |slice| {
            access_archived::<ArchivedEntryForms>(slice).map(|_| ())
        })?;
        let etym_count = validate_indexed_blobs(&bytes[etym_range.clone()], |slice| {
            access_archived::<ArchivedEntryEtymology>(slice).map(|_| ())
        })?;
        if forms_count != entry_count || etym_count != entry_count {
            return Err(PackError::Archive(
                "ENTRIES, FORMS, and ETYM counts do not match".to_owned(),
            ));
        }

        let names = access_archived::<ArchivedNamesSection>(&bytes[names_range.clone()])?;
        for idx in names
            .first_position
            .iter()
            .chain(names.second_position.iter())
        {
            if idx.to_native() >= entry_count {
                return Err(PackError::Archive(
                    "NAMES section contains out-of-range entry index".to_owned(),
                ));
            }
        }

        let _redirects =
            access_archived::<ArchivedRedirectsSection>(&bytes[redirects_range.clone()])?;
        validate_postings_section(&bytes[postings_range.clone()])?;

        let open_fst = |range: Range<usize>| -> Result<fst::Map<ArcSpan>, PackError> {
            fst::Map::new(ArcSpan::from_range(Arc::clone(&bytes), range))
                .map_err(|err| PackError::Archive(format!("invalid FST section: {err}")))
        };

        let fst_id = open_fst(fst_id_range)?;
        let fst_lemma = open_fst(fst_lemma_range)?;
        let fst_form = open_fst(fst_form_range)?;
        let fst_gloss = open_fst(fst_gloss_range)?;
        let fst_runekey = open_fst(fst_runekey_range)?;

        Ok(Self {
            bytes,
            header,
            sections,
            meta_range,
            strings_range,
            entries_range,
            forms_range,
            postings_range,
            names_range,
            etym_range,
            redirects_range,
            meta,
            entry_count,
            fst_id,
            fst_lemma,
            fst_form,
            fst_gloss,
            fst_runekey,
        })
    }

    /// Verifies the SHA-256 digest of every section in the section directory.
    pub fn verify(&self) -> Result<(), PackError> {
        let mut meta_digest = [0u8; 32];
        let _ = &self.meta_range;
        for section in &self.sections {
            let range = section.byte_range()?;
            let digest = Sha256::digest(&self.bytes[range]);
            meta_digest.copy_from_slice(&digest);
            if meta_digest != section.sha256 {
                return Err(PackError::HashMismatch {
                    section_kind: section.kind_raw,
                });
            }
        }
        Ok(())
    }

    /// Returns the decoded 32-byte pack file header.
    pub const fn header(&self) -> &PackHeader {
        &self.header
    }

    /// Returns the metadata decoded from the `META` section.
    pub const fn meta(&self) -> &PackMeta {
        &self.meta
    }

    /// Returns all section directory entries (including unknown minor sections).
    pub fn sections(&self) -> &[SectionEntry] {
        &self.sections
    }

    /// Returns the total number of active entries in `ENTRIES`.
    pub const fn entry_count(&self) -> u32 {
        self.entry_count
    }

    /// Resolves a [`StringId`] against the `STRINGS` section.
    pub fn string(&self, id: StringId) -> Option<&str> {
        string_table_get(&self.bytes[self.strings_range.clone()], id.0).ok()
    }

    /// Resolves an entry ID against active IDs and historical redirects.
    pub fn resolve(&self, id: &str) -> Resolution {
        if let Some(idx) = self.fst_id.get(id)
            && let Ok(entry_index) = u32::try_from(idx)
            && entry_index < self.entry_count
        {
            return Resolution::Found { entry_index };
        }

        if let Ok(redirects) =
            access_archived::<ArchivedRedirectsSection>(&self.bytes[self.redirects_range.clone()])
            && let Ok(pos) = redirects
                .records
                .binary_search_by(|rec| rec.old_id.as_str().cmp(id))
        {
            return match &redirects.records[pos].target {
                ArchivedRedirectTarget::Redirect(to) => Resolution::Redirected {
                    to: to.as_str().to_owned(),
                },
                ArchivedRedirectTarget::Retired => Resolution::Retired,
            };
        }

        Resolution::NotFound
    }

    /// Looks up an entry by ID, following redirects up to a fixed hop limit.
    pub fn entry(&self, id: &str) -> Option<EntryView<'_>> {
        let index = self.resolve_final_index(id)?;
        self.entry_by_index(index)
    }

    /// Looks up an entry directly by its zero-based entry number.
    pub fn entry_by_index(&self, index: u32) -> Option<EntryView<'_>> {
        let slice = indexed_blob_slice(&self.bytes[self.entries_range.clone()], index).ok()?;
        let record = access_archived::<ArchivedEntryRecord>(slice).ok()?;
        Some(EntryView { pack: self, record })
    }

    /// Looks up the packed forms for an entry ID (following redirects).
    pub fn forms(&self, id: &str) -> Option<FormsView<'_>> {
        let index = self.resolve_final_index(id)?;
        self.forms_by_index(index)
    }

    /// Looks up the packed forms for an entry by its zero-based entry number.
    pub fn forms_by_index(&self, index: u32) -> Option<FormsView<'_>> {
        let slice = indexed_blob_slice(&self.bytes[self.forms_range.clone()], index).ok()?;
        let forms = access_archived::<ArchivedEntryForms>(slice).ok()?;
        Some(FormsView { pack: self, forms })
    }

    /// Looks up etymology and descendant edges for an entry ID (following redirects).
    pub fn etymology(&self, id: &str) -> Option<EtymologyView<'_>> {
        let index = self.resolve_final_index(id)?;
        self.etymology_by_index(index)
    }

    /// Looks up etymology and descendant edges by entry number.
    pub fn etymology_by_index(&self, index: u32) -> Option<EtymologyView<'_>> {
        let slice = indexed_blob_slice(&self.bytes[self.etym_range.clone()], index).ok()?;
        let etym = access_archived::<ArchivedEntryEtymology>(slice).ok()?;
        Some(EtymologyView { pack: self, etym })
    }

    /// Lists all name element entries attested for the given compounding position.
    pub fn name_elements(&self, position: Position) -> Vec<EntryRef> {
        let Ok(names) =
            access_archived::<ArchivedNamesSection>(&self.bytes[self.names_range.clone()])
        else {
            return Vec::new();
        };
        let indices = match position {
            Position::First => &names.first_position,
            Position::Second => &names.second_position,
        };
        let mut out = Vec::with_capacity(indices.len());
        for idx in indices.iter() {
            if let Some(view) = self.entry_by_index(idx.to_native()) {
                out.push(view.to_ref());
            }
        }
        out
    }

    /// Finds entries whose folded lemma matches `lemma` deterministically.
    pub fn by_lemma(&self, lemma: &str) -> Vec<EntryRef> {
        let folded = fold_term(lemma);
        let Some(offset) = self.fst_lemma.get(&folded) else {
            return Vec::new();
        };
        let postings = self.read_postings(offset);
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for p in postings {
            if seen.insert(p.entry_idx)
                && let Some(view) = self.entry_by_index(p.entry_idx)
            {
                out.push(view.to_ref());
            }
        }
        out.sort_by(|a, b| {
            a.lemma
                .len()
                .cmp(&b.lemma.len())
                .then_with(|| a.id.cmp(&b.id))
        });
        out
    }

    /// Finds entries that inflect to `form` (matched after folding).
    pub fn by_form(&self, form: &str) -> Vec<FormHit> {
        let folded = fold_term(form);
        let Some(offset) = self.fst_form.get(&folded) else {
            return Vec::new();
        };
        self.resolve_form_postings(&self.read_postings(offset))
    }

    /// Finds entries or inflected forms matching the exact `key` in `FST_RUNEKEY`.
    pub fn by_rune_key(&self, key: &str) -> Vec<FormHit> {
        let Some(offset) = self.fst_runekey.get(key) else {
            return Vec::new();
        };
        self.resolve_form_postings(&self.read_postings(offset))
    }

    /// Returns raw postings for a lowercased English gloss word from `FST_GLOSS`.
    pub fn gloss_postings(&self, word: &str) -> Vec<Posting> {
        let lowered = word.to_lowercase();
        let Some(offset) = self.fst_gloss.get(&lowered) else {
            return Vec::new();
        };
        self.read_postings(offset)
    }

    fn resolve_final_index(&self, id: &str) -> Option<u32> {
        let mut current = id.to_owned();
        for _ in 0..MAX_REDIRECT_HOPS {
            match self.resolve(&current) {
                Resolution::Found { entry_index } => return Some(entry_index),
                Resolution::Redirected { to } => current = to,
                Resolution::Retired | Resolution::NotFound => return None,
            }
        }
        None
    }

    fn read_postings(&self, offset: u64) -> Vec<Posting> {
        let Ok(off) = usize::try_from(offset) else {
            return Vec::new();
        };
        decode_postings(&self.bytes[self.postings_range.clone()], off).unwrap_or_default()
    }

    fn resolve_form_postings(&self, postings: &[Posting]) -> Vec<FormHit> {
        let mut out = Vec::new();
        for p in postings {
            let Some(entry_view) = self.entry_by_index(p.entry_idx) else {
                continue;
            };
            let entry_ref = entry_view.to_ref();
            if p.secondary == LEMMA_POSTING_SLOT {
                out.push(FormHit {
                    form: entry_ref.lemma.clone(),
                    slot: "lemma".to_owned(),
                    origin: FormOrigin::Generated,
                    entry: entry_ref,
                });
                continue;
            }
            let Some(forms_view) = self.forms_by_index(p.entry_idx) else {
                continue;
            };
            let Some(row) = forms_view.archived().rows.get(p.secondary as usize) else {
                continue;
            };
            let slot = self
                .string(StringId(row.slot.0.to_native()))
                .unwrap_or_default()
                .to_owned();
            let origin =
                deserialize_archived::<FormOrigin>(&row.origin).unwrap_or(FormOrigin::Generated);
            out.push(FormHit {
                entry: entry_ref,
                form: row.form.as_str().to_owned(),
                slot,
                origin,
            });
        }
        out.sort_by(|a, b| {
            a.entry
                .id
                .cmp(&b.entry.id)
                .then_with(|| a.slot.cmp(&b.slot))
                .then_with(|| a.form.cmp(&b.form))
        });
        out
    }
}

/// Borrowed zero-copy view over an archived entry inside a [`Pack`].
#[derive(Debug, Clone, Copy)]
pub struct EntryView<'a> {
    pack: &'a Pack,
    record: &'a ArchivedEntryRecord,
}

impl<'a> EntryView<'a> {
    /// Returns the underlying archived entry record.
    pub const fn archived(&self) -> &'a ArchivedEntryRecord {
        self.record
    }

    /// Returns the owning pack reference for resolving [`StringId`] values.
    pub const fn pack(&self) -> &'a Pack {
        self.pack
    }

    /// Returns the stable entry identifier.
    pub fn id(&self) -> &'a str {
        self.record.id.as_str()
    }

    /// Returns the entry lemma string.
    pub fn lemma(&self) -> &'a str {
        self.record.lemma.as_str()
    }

    /// Returns the resolved language code from `STRINGS`.
    pub fn lang(&self) -> Option<&'a str> {
        self.pack.string(StringId(self.record.lang.0.to_native()))
    }

    /// Returns the resolved inflection class identifier from `STRINGS`, if set.
    pub fn class(&self) -> Option<&'a str> {
        self.record
            .class
            .as_ref()
            .and_then(|id| self.pack.string(StringId(id.0.to_native())))
    }

    /// Deserializes this entry view into an owned [`EntryRecord`].
    pub fn to_owned(&self) -> Result<EntryRecord, PackError> {
        deserialize_archived::<EntryRecord>(self.record)
    }

    /// Builds a lightweight [`EntryRef`] summary from this view.
    pub fn to_ref(&self) -> EntryRef {
        EntryRef {
            id: self.id().to_owned(),
            lang: self.lang().unwrap_or_default().to_owned(),
            lemma: self.lemma().to_owned(),
            pos: pos_from_archived(&self.record.pos),
        }
    }
}

/// Borrowed zero-copy view over an entry's packed forms.
#[derive(Debug, Clone, Copy)]
pub struct FormsView<'a> {
    pack: &'a Pack,
    forms: &'a ArchivedEntryForms,
}

impl<'a> FormsView<'a> {
    /// Returns the underlying archived forms container.
    pub const fn archived(&self) -> &'a ArchivedEntryForms {
        self.forms
    }

    /// Returns the owning pack reference for resolving [`StringId`] values.
    pub const fn pack(&self) -> &'a Pack {
        self.pack
    }

    /// Deserializes this forms view into an owned [`EntryForms`].
    pub fn to_owned(&self) -> Result<EntryForms, PackError> {
        deserialize_archived::<EntryForms>(self.forms)
    }
}

/// Borrowed zero-copy view over an entry's etymology and descendants.
#[derive(Debug, Clone, Copy)]
pub struct EtymologyView<'a> {
    pack: &'a Pack,
    etym: &'a ArchivedEntryEtymology,
}

impl<'a> EtymologyView<'a> {
    /// Returns the underlying archived etymology record.
    pub const fn archived(&self) -> &'a ArchivedEntryEtymology {
        self.etym
    }

    /// Returns the owning pack reference for resolving [`StringId`] values.
    pub const fn pack(&self) -> &'a Pack {
        self.pack
    }

    /// Deserializes this etymology view into an owned [`EntryEtymology`].
    pub fn to_owned(&self) -> Result<EntryEtymology, PackError> {
        deserialize_archived::<EntryEtymology>(self.etym)
    }
}

fn check_non_overlapping(sections: &[SectionEntry]) -> Result<(), PackError> {
    let mut ranges: Vec<(u64, u64)> = sections
        .iter()
        .filter(|s| s.length > 0)
        .map(|s| (s.offset, s.offset + s.length))
        .collect();
    ranges.sort_unstable();
    for pair in ranges.windows(2) {
        if pair[1].0 < pair[0].1 {
            return Err(PackError::Bounds("overlapping sections in pack".to_owned()));
        }
    }
    Ok(())
}

fn access_archived<A>(bytes: &[u8]) -> Result<&A, PackError>
where
    A: Portable + for<'a> CheckBytes<HighValidator<'a, RkyvError>>,
{
    rkyv::access::<A, RkyvError>(bytes).map_err(|err| PackError::Archive(err.to_string()))
}

fn deserialize_archived<T>(archived: &T::Archived) -> Result<T, PackError>
where
    T: rkyv::Archive,
    T::Archived: rkyv::Deserialize<T, HighDeserializer<RkyvError>>,
{
    rkyv::deserialize::<T, RkyvError>(archived).map_err(|err| PackError::Archive(err.to_string()))
}

const fn pos_from_archived(pos: &ArchivedPos) -> Pos {
    match pos {
        ArchivedPos::Noun => Pos::Noun,
        ArchivedPos::Propn => Pos::Propn,
        ArchivedPos::Verb => Pos::Verb,
        ArchivedPos::Adj => Pos::Adj,
        ArchivedPos::Adv => Pos::Adv,
        ArchivedPos::Pron => Pos::Pron,
        ArchivedPos::Det => Pos::Det,
        ArchivedPos::Num => Pos::Num,
        ArchivedPos::Adp => Pos::Adp,
        ArchivedPos::Cconj => Pos::Cconj,
        ArchivedPos::Sconj => Pos::Sconj,
        ArchivedPos::Part => Pos::Part,
        ArchivedPos::Intj => Pos::Intj,
        ArchivedPos::X => Pos::X,
    }
}
