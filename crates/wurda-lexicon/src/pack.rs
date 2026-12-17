//! Pure-Rust, zero-copy lexicon pack reader.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use fst::Streamer;
use rkyv::Portable;
use rkyv::api::high::{HighDeserializer, HighValidator};
use rkyv::bytecheck::CheckBytes;
use rkyv::rancor::Error as RkyvError;
use sha2::{Digest, Sha256};

use crate::error::PackError;
use crate::format::{
    HEADER_SIZE, PackHeader, Posting, SECTION_ENTRY_SIZE, SectionEntry, SectionKind,
    decode_postings, fold_term, indexed_blob_slice, string_table_get, validate_indexed_blobs,
    validate_postings_section, validate_string_table,
};
use crate::model::{
    ArchivedEntryEtymology, ArchivedEntryForms, ArchivedEntryRecord, ArchivedNamesSection,
    ArchivedPos, ArchivedRedirectsSection, EntryEtymology, EntryForms, EntryRecord, EntryRef,
    FormHit, FormOrigin, HitKind, NamesSection, PackMeta, Pos, Position, RedirectRecord,
    RedirectTarget, RedirectsSection, Resolution, StringId,
};

/// Sentinel `secondary` posting value indicating a lemma-level rune key.
pub const LEMMA_POSTING_SLOT: u32 = u32::MAX;

const MAX_REDIRECT_HOPS: usize = 8;

#[derive(Debug, Clone)]
pub(crate) enum RedirectLookupError {
    NotFound,
    Retired,
    Cycle(String),
    DepthExceeded,
}

#[derive(Debug, Clone)]
pub(crate) struct ArcSpan {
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
    strings_range: Range<usize>,
    entries_range: Range<usize>,
    forms_range: Range<usize>,
    postings_range: Range<usize>,
    etym_range: Range<usize>,
    meta: PackMeta,
    entry_count: u32,
    names_first: Vec<u32>,
    names_second: Vec<u32>,
    redirects: Vec<RedirectRecord>,
    fst_id: fst::Map<ArcSpan>,
    fst_lemma: fst::Map<ArcSpan>,
    fst_form: fst::Map<ArcSpan>,
    fst_gloss: fst::Map<ArcSpan>,
    fst_runekey: fst::Map<ArcSpan>,
}

impl Pack {
    /// Opens and validates a lexicon pack from an immutable shared byte buffer.
    ///
    /// # Trust and safety boundary
    ///
    /// Callers MUST verify the release signature and whole-pack hash (or call
    /// [`Pack::verify_bytes`] for section SHA-256 checks) BEFORE passing
    /// untrusted bytes to `Pack::open`. `fst::Map` checksums use CRC32C, so a
    /// crafted FST with a recomputed CRC32C could still trigger panics inside
    /// `fst` traversal if unauthenticated bytes are opened directly.
    ///
    /// On open, this validates header magic, format major version, header and
    /// known section flags, reserved header bytes, section alignment and bounds,
    /// `META`, `STRINGS`, `ENTRIES`/`FORMS`/`ETYM` via `bytecheck` (plus affix
    /// and descendant pre-order invariants), `NAMES`, `REDIRECTS`, `POSTINGS`,
    /// and all five FST headers/CRC32C checksums (`as_fst().verify()`). Deep
    /// FST key-stream and section SHA-256 checks run in [`Pack::verify`].
    /// Unknown section kinds from newer minor versions are preserved for
    /// [`Pack::verify`] and otherwise ignored.
    pub fn open(bytes: Arc<[u8]>) -> Result<Self, PackError> {
        let dir = parse_and_validate_directory(&bytes)?;
        let header = dir.header;
        let sections = dir.sections;
        let known_ranges = dir.known_ranges;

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

        let meta: PackMeta = postcard::from_bytes(&bytes[meta_range])
            .map_err(|_| PackError::Archive("META postcard decode failed".to_owned()))?;

        validate_string_table(&bytes[strings_range.clone()])?;

        let entry_count = validate_indexed_blobs(&bytes[entries_range.clone()], |slice| {
            let record = access_archived::<ArchivedEntryRecord>(slice)?;
            if record.affix.is_some() && !matches!(record.pos, ArchivedPos::X) {
                return Err(PackError::Archive(
                    "affix is only valid when pos is Pos::X".to_owned(),
                ));
            }
            Ok(())
        })?;
        let forms_count = validate_indexed_blobs(&bytes[forms_range.clone()], |slice| {
            access_archived::<ArchivedEntryForms>(slice).map(|_| ())
        })?;
        let etym_count = validate_indexed_blobs(&bytes[etym_range.clone()], |slice| {
            let etym = access_archived::<ArchivedEntryEtymology>(slice)?;
            for (idx, node) in etym.descendants.iter().enumerate() {
                if let Some(parent) = node.parent_index.as_ref()
                    && parent.to_native() >= idx as u32
                {
                    return Err(PackError::Archive(
                        "ETYM descendant parent_index is not strictly pre-order".to_owned(),
                    ));
                }
            }
            Ok(())
        })?;
        if forms_count != entry_count || etym_count != entry_count {
            return Err(PackError::Archive(
                "ENTRIES, FORMS, and ETYM counts do not match".to_owned(),
            ));
        }

        let archived_names = access_archived::<ArchivedNamesSection>(&bytes[names_range])?;
        let names: NamesSection = deserialize_archived::<NamesSection>(archived_names)?;
        for &idx in names
            .first_position
            .iter()
            .chain(names.second_position.iter())
        {
            if idx >= entry_count {
                return Err(PackError::Archive(
                    "NAMES section contains out-of-range entry index".to_owned(),
                ));
            }
        }

        let archived_redirects =
            access_archived::<ArchivedRedirectsSection>(&bytes[redirects_range])?;
        let redirects_section: RedirectsSection =
            deserialize_archived::<RedirectsSection>(archived_redirects)?;
        for pair in redirects_section.records.windows(2) {
            if pair[0].old_id >= pair[1].old_id {
                return Err(PackError::Archive(
                    "REDIRECTS section is not strictly sorted".to_owned(),
                ));
            }
        }

        let postings_slice = &bytes[postings_range.clone()];
        validate_postings_section(postings_slice, entry_count)?;

        let open_fst = |range: Range<usize>| -> Result<fst::Map<ArcSpan>, PackError> {
            let map = fst::Map::new(ArcSpan::from_range(Arc::clone(&bytes), range))
                .map_err(|_| PackError::Archive("invalid FST header or footer".to_owned()))?;
            map.as_fst()
                .verify()
                .map_err(|_| PackError::Archive("FST checksum verification failed".to_owned()))?;
            Ok(map)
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
            strings_range,
            entries_range,
            forms_range,
            postings_range,
            etym_range,
            meta,
            entry_count,
            names_first: names.first_position,
            names_second: names.second_position,
            redirects: redirects_section.records,
            fst_id,
            fst_lemma,
            fst_form,
            fst_gloss,
            fst_runekey,
        })
    }

    /// Verifies the header, section bounds, and SHA-256 digest of every section
    /// directly from raw pack bytes without parsing FST or rkyv payloads.
    pub fn verify_bytes(bytes: &[u8]) -> Result<(), PackError> {
        let dir = parse_and_validate_directory(bytes)?;
        for section in &dir.sections {
            let range = section.byte_range()?;
            let digest = Sha256::digest(&bytes[range]);
            if digest.as_slice() != section.sha256 {
                return Err(PackError::HashMismatch {
                    section_kind: section.kind_raw,
                });
            }
        }
        Ok(())
    }

    /// Verifies the SHA-256 digest of every section in the directory and validates
    /// all FST key streams and posting offsets.
    pub fn verify(&self) -> Result<(), PackError> {
        Self::verify_bytes(&self.bytes)?;
        validate_fst_id(&self.fst_id, self.entry_count)?;
        let postings_slice = &self.bytes[self.postings_range.clone()];
        for fst_map in [
            &self.fst_lemma,
            &self.fst_form,
            &self.fst_gloss,
            &self.fst_runekey,
        ] {
            validate_posting_fst(fst_map, postings_slice)?;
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

        if let Ok(pos) = self
            .redirects
            .binary_search_by(|rec| rec.old_id.as_str().cmp(id))
        {
            return match &self.redirects[pos].target {
                RedirectTarget::Redirect(to) => Resolution::Redirected { to: to.clone() },
                RedirectTarget::Retired => Resolution::Retired,
            };
        }

        Resolution::NotFound
    }

    /// Looks up an entry by ID, following redirects and returning explicit
    /// [`PackError::NotFound`], [`PackError::Retired`], or [`PackError::Archive`]
    /// (on redirect cycles or depth overflow).
    pub fn lookup(&self, id: &str) -> Result<EntryView<'_>, PackError> {
        let index = self.resolve_lookup_index(id)?;
        self.entry_by_index(index)
            .ok_or_else(|| PackError::Archive("entry index out of range".to_owned()))
    }

    /// Searches headwords, inflected forms, and English glosses deterministically.
    pub fn search(
        &self,
        q: &crate::search::SearchQuery<'_>,
    ) -> Result<crate::search::SearchResults, PackError> {
        crate::search::execute_search(self, q)
    }

    /// Looks up an entry by ID, following redirects up to a fixed hop limit.
    pub fn entry(&self, id: &str) -> Option<EntryView<'_>> {
        let index = self.resolve_lookup_index(id).ok()?;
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
        let index = self.resolve_lookup_index(id).ok()?;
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
        let index = self.resolve_lookup_index(id).ok()?;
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
        let indices = match position {
            Position::First => &self.names_first,
            Position::Second => &self.names_second,
        };
        let mut out = Vec::with_capacity(indices.len());
        for &idx in indices {
            if let Some(view) = self.entry_by_index(idx) {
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
                .chars()
                .count()
                .cmp(&b.lemma.chars().count())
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

    /// Returns all `(id, entry_index)` pairs stored in `FST_ID` in sorted key order.
    ///
    /// Test-support helper pending full public search API finalization in SF-382.
    #[doc(hidden)]
    pub fn id_index_entries(&self) -> Result<Vec<(String, u32)>, PackError> {
        let mut out = Vec::new();
        let mut stream = self.fst_id.stream();
        while let Some((key, val)) = stream.next() {
            let key_str = std::str::from_utf8(key)
                .map_err(|_| PackError::Archive("invalid UTF-8 key in FST_ID".to_owned()))?;
            let idx = u32::try_from(val)
                .map_err(|_| PackError::Archive("FST_ID entry index exceeds u32".to_owned()))?;
            out.push((key_str.to_owned(), idx));
        }
        Ok(out)
    }

    /// Returns all `(key, postings)` entries stored in a posting-backed FST section.
    ///
    /// Test-support helper pending full public search API finalization in SF-382.
    #[doc(hidden)]
    pub fn index_postings(
        &self,
        kind: SectionKind,
    ) -> Result<Vec<(String, Vec<Posting>)>, PackError> {
        let fst_map = match kind {
            SectionKind::FstLemma => &self.fst_lemma,
            SectionKind::FstForm => &self.fst_form,
            SectionKind::FstGloss => &self.fst_gloss,
            SectionKind::FstRunekey => &self.fst_runekey,
            _ => {
                return Err(PackError::Bounds(format!(
                    "section {} is not a posting-backed FST",
                    kind.as_u32()
                )));
            }
        };
        let mut out = Vec::new();
        let mut stream = fst_map.stream();
        while let Some((key, offset)) = stream.next() {
            let key_str = std::str::from_utf8(key)
                .map_err(|_| PackError::Archive("invalid UTF-8 key in FST".to_owned()))?;
            let off = usize::try_from(offset)
                .map_err(|_| PackError::Archive("posting offset exceeds usize".to_owned()))?;
            let postings = decode_postings(&self.bytes[self.postings_range.clone()], off)?;
            out.push((key_str.to_owned(), postings));
        }
        Ok(out)
    }

    pub(crate) fn resolve_lookup_outcome(&self, id: &str) -> Result<u32, RedirectLookupError> {
        let mut current = id.to_owned();
        let mut visited: BTreeSet<String> = BTreeSet::new();
        for _ in 0..MAX_REDIRECT_HOPS {
            if !visited.insert(current.clone()) {
                return Err(RedirectLookupError::Cycle(current));
            }
            match self.resolve(&current) {
                Resolution::Found { entry_index } => return Ok(entry_index),
                Resolution::Redirected { to } => {
                    if visited.contains(&to) {
                        return Err(RedirectLookupError::Cycle(to));
                    }
                    current = to;
                }
                Resolution::Retired => return Err(RedirectLookupError::Retired),
                Resolution::NotFound => return Err(RedirectLookupError::NotFound),
            }
        }
        Err(RedirectLookupError::DepthExceeded)
    }

    pub(crate) fn resolve_lookup_index(&self, id: &str) -> Result<u32, PackError> {
        self.resolve_lookup_outcome(id).map_err(|err| match err {
            RedirectLookupError::NotFound => PackError::NotFound,
            RedirectLookupError::Retired => PackError::Retired,
            RedirectLookupError::Cycle(at) => {
                PackError::Archive(format!("redirect cycle detected at '{at}'"))
            }
            RedirectLookupError::DepthExceeded => {
                PackError::Archive("redirect chain exceeded maximum hop depth".to_owned())
            }
        })
    }

    pub(crate) const fn fst_lemma(&self) -> &fst::Map<ArcSpan> {
        &self.fst_lemma
    }

    pub(crate) const fn fst_form(&self) -> &fst::Map<ArcSpan> {
        &self.fst_form
    }

    pub(crate) const fn fst_gloss(&self) -> &fst::Map<ArcSpan> {
        &self.fst_gloss
    }

    pub(crate) fn bytes_slice_postings(&self) -> &[u8] {
        &self.bytes[self.postings_range.clone()]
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
                let lemma = entry_ref.lemma.clone();
                out.push(FormHit {
                    entry: entry_ref,
                    form: lemma,
                    kind: HitKind::Lemma,
                });
                continue;
            }
            let Some(forms_view) = self.forms_by_index(p.entry_idx) else {
                continue;
            };
            let Some(row) = forms_view.archived().rows.get(p.secondary as usize) else {
                continue;
            };
            let Some(slot) = self.string(StringId(row.slot.0.to_native())) else {
                continue;
            };
            let Ok(origin) = deserialize_archived::<FormOrigin>(&row.origin) else {
                continue;
            };
            out.push(FormHit {
                entry: entry_ref,
                form: row.form.as_str().to_owned(),
                kind: HitKind::Form {
                    slot: slot.to_owned(),
                    origin,
                },
            });
        }
        out.sort_by(|a, b| {
            a.entry
                .id
                .cmp(&b.entry.id)
                .then_with(|| hit_kind_key(&a.kind).cmp(&hit_kind_key(&b.kind)))
                .then_with(|| a.form.cmp(&b.form))
        });
        out
    }
}

fn hit_kind_key(kind: &HitKind) -> (u8, &str) {
    match kind {
        HitKind::Lemma => (0, ""),
        HitKind::Form { slot, .. } => (1, slot.as_str()),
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
            .and_then(|fact| self.pack.string(StringId(fact.value.0.to_native())))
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

struct ParsedDirectory {
    header: PackHeader,
    sections: Vec<SectionEntry>,
    known_ranges: [Option<Range<usize>>; 13],
}

fn parse_and_validate_directory(bytes: &[u8]) -> Result<ParsedDirectory, PackError> {
    let header = PackHeader::decode(bytes)?;
    let table_end = HEADER_SIZE + (header.section_count as usize) * SECTION_ENTRY_SIZE;

    let mut sections = Vec::with_capacity(header.section_count as usize);
    let mut known_ranges: [Option<Range<usize>>; 13] = Default::default();

    for i in 0..header.section_count as usize {
        let off = HEADER_SIZE + i * SECTION_ENTRY_SIZE;
        let entry = SectionEntry::decode(
            &bytes[off..off + SECTION_ENTRY_SIZE],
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
    for kind in SectionKind::ALL {
        if known_ranges[(kind.as_u32() as usize) - 1].is_none() {
            return Err(PackError::Bounds(format!(
                "missing required section {}",
                kind.as_u32()
            )));
        }
    }

    Ok(ParsedDirectory {
        header,
        sections,
        known_ranges,
    })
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

fn validate_fst_id(fst_id: &fst::Map<ArcSpan>, entry_count: u32) -> Result<(), PackError> {
    let mut stream = fst_id.stream();
    while let Some((key, val)) = stream.next() {
        if std::str::from_utf8(key).is_err() {
            return Err(PackError::Archive("invalid UTF-8 key in FST_ID".to_owned()));
        }
        let Ok(idx) = u32::try_from(val) else {
            return Err(PackError::Archive(
                "FST_ID entry index exceeds u32".to_owned(),
            ));
        };
        if idx >= entry_count {
            return Err(PackError::Archive(
                "FST_ID entry index out of range".to_owned(),
            ));
        }
    }
    Ok(())
}

fn validate_posting_fst(fst_map: &fst::Map<ArcSpan>, postings: &[u8]) -> Result<(), PackError> {
    let mut stream = fst_map.stream();
    while let Some((key, offset)) = stream.next() {
        if std::str::from_utf8(key).is_err() {
            return Err(PackError::Archive("invalid UTF-8 key in FST".to_owned()));
        }
        let Ok(off) = usize::try_from(offset) else {
            return Err(PackError::Archive(
                "posting offset exceeds usize".to_owned(),
            ));
        };
        if off >= postings.len() {
            return Err(PackError::Archive(
                "FST posting offset out of range".to_owned(),
            ));
        }
        let _ = decode_postings(postings, off)?;
    }
    Ok(())
}

fn access_archived<A>(bytes: &[u8]) -> Result<&A, PackError>
where
    A: Portable + for<'a> CheckBytes<HighValidator<'a, RkyvError>>,
{
    rkyv::access::<A, RkyvError>(bytes)
        .map_err(|_| PackError::Archive("rkyv archive failed validation".to_owned()))
}

pub(crate) fn deserialize_archived<T>(archived: &T::Archived) -> Result<T, PackError>
where
    T: rkyv::Archive,
    T::Archived: rkyv::Deserialize<T, HighDeserializer<RkyvError>>,
{
    rkyv::deserialize::<T, RkyvError>(archived)
        .map_err(|_| PackError::Archive("rkyv archive deserialization failed".to_owned()))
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
        ArchivedPos::Part => Pos::Part,
        ArchivedPos::Intj => Pos::Intj,
        ArchivedPos::X => Pos::X,
    }
}
