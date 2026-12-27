//! Pure-Rust Format 2.0 lexicon pack reader with bounded block-decompression cache.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::{Arc, Mutex};

use fst::Streamer;
use sha2::{Digest, Sha256};

use crate::blocks::{
    BLOCK_SIZE, BlockCache, BlockIndex, SECTION_FLAG_BLOCK_COMPRESSED, SectionBacking,
    SectionReader, decompress_zstd_block_with, new_bounded_decoder,
};
use crate::codec::{
    ETYM_NODE_CHUNK_STRIDE, STRING_CHUNK_STRIDE, decode_delta_postings_at,
    decode_descendant_romans_section, decode_names_section, decode_redirects_section,
    decode_reviews_section, decode_source_record, read_chunked_item_with_offsets,
    read_chunked_offsets, read_indexed_item_with_offsets, read_indexed_offsets,
    validate_chunked_section, validate_delta_postings_section, validate_indexed_section,
};
use crate::error::PackError;
use crate::extensions::{
    CrossLinksSection, EntryExtrasSection, EntryMetaRecord, EntryMetaSection, FormVerses,
    RunicSpellingEntry, RunicSpellingsSection, TextAttestation, decode_cross_links_section,
    decode_entry_extras_section, decode_entry_meta_section, decode_runic_spellings_section,
    text_form_key,
};
use crate::format::{
    HEADER_SIZE, PackHeader, Posting, SECTION_ENTRY_SIZE, SectionEntry, SectionKind, fold_term,
};
use crate::model::{
    DescendantNode, EntryEtymology, EntryForms, EntryRecord, EntryRef, EtymNodeId, FormHit,
    HitKind, PackMeta, Position, RedirectRecord, RedirectTarget, Resolution, ReviewId,
    ReviewRecord, RuneKeyRef, SourceId, SourceRef, StringId,
};
use crate::names::{NameElementsData, decode_name_elements_section};
use crate::record_codec::{
    decode_entry_record, decode_etym_node, decode_etym_record, decode_forms_record,
};
use crate::text_forms::{TextFormsRecord, TextFormsSection, decode_text_forms_section};

/// Sentinel `secondary` posting value indicating a lemma-level rune key.
pub const LEMMA_POSTING_SLOT: u32 = u32::MAX;

/// Marker embedded in a `Work` source locator when an entry inherits its table from a compound head.
pub const COMPOUND_LAST_PART_MARKER: &str = "compound last part: ";

/// Inflected form resolved on demand by prefixing the stored table of a compound's last part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompoundFormRow {
    /// Universal Dependencies morphological slot string.
    pub slot: String,
    /// Full prefixed compound form string.
    pub form: String,
    /// Origin of this inferred compound form (`FormOrigin::Generated`).
    pub origin: crate::model::FormOrigin,
    /// Resolved rune keys from the base entry's form row (used to preserve final `ʀ` vs `r`).
    pub base_rune_keys: Vec<String>,
}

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

#[derive(Debug)]
struct TableBacking {
    kind: u32,
    backing: SectionBacking,
    count: u32,
    data_start: usize,
    offsets: Vec<u32>,
}

#[derive(Debug)]
struct PackInner {
    bytes: Arc<[u8]>,
    header: PackHeader,
    sections: Vec<SectionEntry>,
    strings: TableBacking,
    entries: TableBacking,
    forms: TableBacking,
    etym: TableBacking,
    etym_nodes: TableBacking,
    sources: TableBacking,
    postings: SectionBacking,
    cache: Mutex<BlockCache>,
    meta: PackMeta,
    names_first: Vec<u32>,
    names_second: Vec<u32>,
    name_elements_data: Option<NameElementsData>,
    descendant_romans: Vec<(u32, StringId)>,
    entry_meta: EntryMetaSection,
    cross_links: CrossLinksSection,
    runic_spellings: RunicSpellingsSection,
    text_forms: TextFormsSection,
    entry_extras: EntryExtrasSection,
    redirects: Vec<RedirectRecord>,
    reviews: Vec<ReviewRecord>,
    fst_id: fst::Map<ArcSpan>,
    fst_lemma: fst::Map<ArcSpan>,
    fst_form: fst::Map<ArcSpan>,
    fst_gloss: fst::Map<ArcSpan>,
    fst_runekey: fst::Map<ArcSpan>,
}

/// Read-only, `Send + Sync` Format 2.0 Wurda lexicon pack backed by shared bytes.
#[derive(Debug, Clone)]
pub struct Pack {
    inner: Arc<PackInner>,
}

impl Pack {
    /// Opens and validates a Format 2.0 lexicon pack from an immutable shared byte buffer.
    ///
    /// # Trust and safety boundary
    ///
    /// Callers MUST verify the release signature and whole-pack hash (or call
    /// [`Pack::verify_bytes`] for section SHA-256 checks) BEFORE passing
    /// untrusted bytes to `Pack::open`. `fst::Map` checksums use CRC32C, so a
    /// crafted FST with a recomputed CRC32C could still trigger panics inside
    /// `fst` traversal if unauthenticated bytes are opened directly.
    ///
    /// On open, this validates header magic, format major `2`, header and known
    /// section flags, reserved header bytes, alignment and bounds, raw `META`,
    /// `NAMES`, `REDIRECTS`, `REVIEWS`, all five FST headers/CRC32C checksums,
    /// and the block index headers (plus item counts from block 0) of all
    /// block-compressed sections without decompressing all blocks. Full deep
    /// validation runs in [`Pack::verify`].
    pub fn open(bytes: Arc<[u8]>) -> Result<Self, PackError> {
        let dir = parse_and_validate_directory(&bytes)?;
        let header = dir.header;
        let sections = dir.sections;
        let known = dir.known;

        let take = |kind: SectionKind| -> Result<(Range<usize>, u32), PackError> {
            known[(kind.as_u32() as usize) - 1].clone().ok_or_else(|| {
                PackError::Bounds(format!("missing required section {}", kind.as_u32()))
            })
        };

        let (meta_range, _) = take(SectionKind::Meta)?;
        let meta: PackMeta = postcard::from_bytes(&bytes[meta_range])
            .map_err(|_| PackError::Archive("META postcard decode failed".to_owned()))?;

        let cache = Mutex::new(BlockCache::new());

        let build_backing = |kind: SectionKind| -> Result<SectionBacking, PackError> {
            let (range, flags) = take(kind)?;
            if flags & SECTION_FLAG_BLOCK_COMPRESSED != 0 {
                let index = BlockIndex::parse(&bytes[range.clone()])?;
                Ok(SectionBacking::Compressed { range, index })
            } else {
                Ok(SectionBacking::Raw { range })
            }
        };

        let open_chunked = |kind: SectionKind, stride: u32| -> Result<TableBacking, PackError> {
            let backing = build_backing(kind)?;
            let reader = SectionReader::new(&bytes, kind.as_u32(), &backing, &cache);
            let (count, data_start, offsets) = read_chunked_offsets(&reader, stride, bytes.len())?;
            Ok(TableBacking {
                kind: kind.as_u32(),
                backing,
                count,
                data_start,
                offsets,
            })
        };

        let open_indexed = |kind: SectionKind| -> Result<TableBacking, PackError> {
            let backing = build_backing(kind)?;
            let reader = SectionReader::new(&bytes, kind.as_u32(), &backing, &cache);
            let (count, data_start, offsets) = read_indexed_offsets(&reader, bytes.len())?;
            Ok(TableBacking {
                kind: kind.as_u32(),
                backing,
                count,
                data_start,
                offsets,
            })
        };

        let strings = open_chunked(SectionKind::Strings, STRING_CHUNK_STRIDE)?;
        let entries = open_indexed(SectionKind::Entries)?;
        let forms = open_indexed(SectionKind::Forms)?;
        let etym = open_indexed(SectionKind::Etym)?;
        let etym_nodes = open_chunked(SectionKind::EtymNodes, ETYM_NODE_CHUNK_STRIDE)?;
        let sources = open_indexed(SectionKind::Sources)?;
        let postings = build_backing(SectionKind::Postings)?;

        if forms.count != entries.count || etym.count != entries.count {
            return Err(PackError::Archive(
                "ENTRIES, FORMS, and ETYM counts do not match".to_owned(),
            ));
        }

        let (names_range, _) = take(SectionKind::Names)?;
        let names = decode_names_section(&bytes[names_range], entries.count)?;

        let (redirects_range, _) = take(SectionKind::Redirects)?;
        let redirects = decode_redirects_section(&bytes[redirects_range])?;

        let (reviews_range, _) = take(SectionKind::Reviews)?;
        let reviews = decode_reviews_section(&bytes[reviews_range])?;
        for rev in &reviews {
            check_opt_sid(rev.by, strings.count, "REVIEWS.by")?;
            check_opt_sid(rev.date, strings.count, "REVIEWS.date")?;
        }

        let name_elements_data = known[(SectionKind::NameElements.as_u32() as usize) - 1]
            .as_ref()
            .map(|(range, _)| decode_name_elements_section(&bytes[range.clone()]))
            .transpose()?;

        let descendant_romans = known[(SectionKind::DescendantRomans.as_u32() as usize) - 1]
            .as_ref()
            .map(|(range, _)| {
                decode_descendant_romans_section(
                    &bytes[range.clone()],
                    etym_nodes.count,
                    strings.count,
                )
            })
            .transpose()?
            .unwrap_or_default();

        let read_section_span =
            |range: Range<usize>, flags: u32, kind: u32| -> Result<ArcSpan, PackError> {
                if flags & SECTION_FLAG_BLOCK_COMPRESSED == 0 {
                    return Ok(ArcSpan::from_range(Arc::clone(&bytes), range));
                }
                let index = BlockIndex::parse(&bytes[range.clone()])?;
                let backing = SectionBacking::Compressed { range, index };
                let reader = SectionReader::new(&bytes, kind, &backing, &cache);
                let buf = reader.read_range(0, reader.uncompressed_len())?;
                let len = buf.len();
                Ok(ArcSpan::from_range(Arc::from(buf), 0..len))
            };

        let entry_meta = known[(SectionKind::EntryMeta.as_u32() as usize) - 1]
            .as_ref()
            .map(|(range, flags)| {
                let span =
                    read_section_span(range.clone(), *flags, SectionKind::EntryMeta.as_u32())?;
                decode_entry_meta_section(span.as_ref(), entries.count)
            })
            .transpose()?
            .unwrap_or_default();

        let cross_links = known[(SectionKind::CrossLinks.as_u32() as usize) - 1]
            .as_ref()
            .map(|(range, flags)| {
                let span =
                    read_section_span(range.clone(), *flags, SectionKind::CrossLinks.as_u32())?;
                decode_cross_links_section(span.as_ref(), entries.count)
            })
            .transpose()?
            .unwrap_or_default();

        let runic_spellings = known[(SectionKind::RunicSpellings.as_u32() as usize) - 1]
            .as_ref()
            .map(|(range, flags)| {
                let span =
                    read_section_span(range.clone(), *flags, SectionKind::RunicSpellings.as_u32())?;
                decode_runic_spellings_section(span.as_ref(), entries.count, sources.count)
            })
            .transpose()?
            .unwrap_or_default();

        let text_forms = known[(SectionKind::TextForms.as_u32() as usize) - 1]
            .as_ref()
            .map(|(range, flags)| {
                let span =
                    read_section_span(range.clone(), *flags, SectionKind::TextForms.as_u32())?;
                decode_text_forms_section(span.as_ref(), entries.count)
            })
            .transpose()?
            .unwrap_or_default();

        let entry_extras = known[(SectionKind::EntryExtras.as_u32() as usize) - 1]
            .as_ref()
            .map(|(range, flags)| {
                let span =
                    read_section_span(range.clone(), *flags, SectionKind::EntryExtras.as_u32())?;
                decode_entry_extras_section(span.as_ref(), entries.count)
            })
            .transpose()?
            .unwrap_or_default();

        let open_fst = |kind: SectionKind| -> Result<fst::Map<ArcSpan>, PackError> {
            let (range, flags) = take(kind)?;
            let span = read_section_span(range, flags, kind.as_u32())?;
            let map = fst::Map::new(span)
                .map_err(|_| PackError::Archive("invalid FST header or footer".to_owned()))?;
            map.as_fst()
                .verify()
                .map_err(|_| PackError::Archive("FST checksum verification failed".to_owned()))?;
            Ok(map)
        };

        let fst_id = open_fst(SectionKind::FstId)?;
        let fst_lemma = open_fst(SectionKind::FstLemma)?;
        let fst_form = open_fst(SectionKind::FstForm)?;
        let fst_gloss = open_fst(SectionKind::FstGloss)?;
        let fst_runekey = open_fst(SectionKind::FstRunekey)?;

        Ok(Self {
            inner: Arc::new(PackInner {
                bytes,
                header,
                sections,
                strings,
                entries,
                forms,
                etym,
                etym_nodes,
                sources,
                postings,
                cache,
                meta,
                names_first: names.first_position,
                names_second: names.second_position,
                name_elements_data,
                descendant_romans,
                entry_meta,
                cross_links,
                runic_spellings,
                text_forms,
                entry_extras,
                redirects,
                reviews,
                fst_id,
                fst_lemma,
                fst_form,
                fst_gloss,
                fst_runekey,
            }),
        })
    }

    /// Verifies the header, section bounds, and SHA-256 digest of every section's
    /// stored bytes directly without decompressing or parsing payloads.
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

    /// Verifies all stored section SHA-256 digests, decompresses and validates every
    /// block and record in all compressed sections, checks all table bounds and DAG
    /// acyclicity (`child < parent`), and validates all five FST streams.
    pub fn verify(&self) -> Result<(), PackError> {
        let inner = &self.inner;
        Self::verify_bytes(&inner.bytes)?;

        let dummy_cache = Mutex::new(BlockCache::new());
        let with_flat = |backing: &SectionBacking,
                         kind: u32,
                         f: &mut dyn FnMut(&SectionReader<'_>) -> Result<(), PackError>|
         -> Result<(), PackError> {
            match backing {
                SectionBacking::Raw { range } => {
                    let reader = SectionReader::new(&inner.bytes, kind, backing, &dummy_cache);
                    let _ = range;
                    f(&reader)
                }
                SectionBacking::Compressed { range, index } => {
                    let flat = decompress_all_blocks(&inner.bytes[range.clone()], index)?;
                    let raw = SectionBacking::Raw {
                        range: 0..flat.len(),
                    };
                    let reader = SectionReader::new(&flat, kind, &raw, &dummy_cache);
                    f(&reader)
                }
            }
        };

        let mut string_count = 0u32;
        with_flat(&inner.strings.backing, inner.strings.kind, &mut |reader| {
            string_count = validate_chunked_section(reader, STRING_CHUNK_STRIDE, |_id, slice| {
                std::str::from_utf8(slice)
                    .map(|_| ())
                    .map_err(|_| PackError::Archive("invalid UTF-8 in STRINGS item".to_owned()))
            })?;
            Ok(())
        })?;

        for rev in &inner.reviews {
            check_opt_sid(rev.by, string_count, "REVIEWS.by")?;
            check_opt_sid(rev.date, string_count, "REVIEWS.date")?;
        }
        let review_count = u32::try_from(inner.reviews.len())
            .map_err(|_| PackError::Archive("review count exceeds u32".to_owned()))?;

        let mut source_count = 0u32;
        with_flat(&inner.sources.backing, inner.sources.kind, &mut |reader| {
            source_count = validate_indexed_section(reader, |_id, slice| {
                let src = decode_source_record(slice)?;
                validate_source_bounds(&src, string_count)
            })?;
            Ok(())
        })?;

        let mut etym_node_count = 0u32;
        let prealloc = (inner.etym_nodes.count as usize).min(4096);
        let mut subtree_size: Vec<u64> = Vec::with_capacity(prealloc);
        let mut subtree_height: Vec<u32> = Vec::with_capacity(prealloc);
        with_flat(
            &inner.etym_nodes.backing,
            inner.etym_nodes.kind,
            &mut |reader| {
                etym_node_count =
                    validate_chunked_section(reader, ETYM_NODE_CHUNK_STRIDE, |node_id, slice| {
                        let node = decode_etym_node(slice, node_id)?;
                        validate_node_bounds(&node, string_count, source_count, review_count)?;
                        let mut size = 1u64;
                        let mut max_child_height = 0u32;
                        for &child in &node.children {
                            let cidx = child.0 as usize;
                            size = size.saturating_add(subtree_size[cidx]);
                            max_child_height = max_child_height.max(subtree_height[cidx]);
                        }
                        let height = max_child_height.saturating_add(1);
                        if height as usize > crate::etymology::MAX_DESCENDANT_TREE_DEPTH {
                            return Err(PackError::Archive(format!(
                                "ETYM_NODES subtree depth {height} exceeds maximum of {}",
                                crate::etymology::MAX_DESCENDANT_TREE_DEPTH
                            )));
                        }
                        subtree_size.push(size);
                        subtree_height.push(height);
                        Ok(())
                    })?;
                Ok(())
            },
        )?;

        let mut entry_count = 0u32;
        with_flat(&inner.entries.backing, inner.entries.kind, &mut |reader| {
            entry_count = validate_indexed_section(reader, |_id, slice| {
                let rec = decode_entry_record(slice)?;
                validate_entry_bounds(&rec, string_count, source_count, review_count)
            })?;
            Ok(())
        })?;

        with_flat(&inner.forms.backing, inner.forms.kind, &mut |reader| {
            let forms_count = validate_indexed_section(reader, |id, slice| {
                let forms = decode_forms_record(slice)?;
                validate_forms_bounds(&forms, string_count)?;
                inner.text_forms.check_form_rows(id, forms.rows.len())
            })?;
            if forms_count != entry_count {
                return Err(PackError::Archive(
                    "FORMS count does not match ENTRIES".to_owned(),
                ));
            }
            Ok(())
        })?;

        let expected_descendants = u64::from(inner.meta.counts.descendants);
        let mut total_descendants = 0u64;
        with_flat(&inner.etym.backing, inner.etym.kind, &mut |reader| {
            let etym_count = validate_indexed_section(reader, |_id, slice| {
                let etym = decode_etym_record(slice)?;
                validate_etym_bounds(
                    &etym,
                    string_count,
                    source_count,
                    review_count,
                    etym_node_count,
                )?;
                for &nid in &etym.root_nodes {
                    total_descendants =
                        total_descendants.saturating_add(subtree_size[nid.0 as usize]);
                    if total_descendants > expected_descendants {
                        return Err(PackError::Archive(
                            "expanded descendant count exceeds META counts.descendants".to_owned(),
                        ));
                    }
                }
                Ok(())
            })?;
            if etym_count != entry_count {
                return Err(PackError::Archive(
                    "ETYM count does not match ENTRIES".to_owned(),
                ));
            }
            if total_descendants != expected_descendants {
                return Err(PackError::Archive(
                    "expanded descendant count does not match META counts.descendants".to_owned(),
                ));
            }
            Ok(())
        })?;

        validate_fst_id(&inner.fst_id, entry_count)?;

        for &(node_id, sid) in &inner.descendant_romans {
            if node_id >= etym_node_count {
                return Err(PackError::Archive(format!(
                    "DESCENDANT_ROMANS node ID {node_id} out of range ({etym_node_count})"
                )));
            }
            check_sid(sid, string_count, "DESCENDANT_ROMANS.roman")?;
        }

        with_flat(
            &inner.postings,
            SectionKind::Postings.as_u32(),
            &mut |reader| {
                validate_delta_postings_section(reader, entry_count)?;
                for fst_map in [
                    &inner.fst_lemma,
                    &inner.fst_form,
                    &inner.fst_gloss,
                    &inner.fst_runekey,
                ] {
                    validate_posting_fst(fst_map, reader, entry_count)?;
                }
                Ok(())
            },
        )?;

        Ok(())
    }

    /// Returns the decoded 32-byte pack file header.
    pub fn header(&self) -> &PackHeader {
        &self.inner.header
    }

    /// Returns the metadata decoded from the `META` section.
    pub fn meta(&self) -> &PackMeta {
        &self.inner.meta
    }

    /// Returns all section directory entries (including unknown minor sections).
    pub fn sections(&self) -> &[SectionEntry] {
        &self.inner.sections
    }

    /// Returns all historical redirect and retirement records in sorted `old_id` order.
    pub fn redirects(&self) -> &[RedirectRecord] {
        &self.inner.redirects
    }

    /// Returns the total number of active entries in `ENTRIES`.
    pub fn entry_count(&self) -> u32 {
        self.inner.entries.count
    }

    /// Returns the total number of deduplicated strings in `STRINGS`.
    pub fn string_count(&self) -> u32 {
        self.inner.strings.count
    }

    /// Returns the total number of deduplicated sources in `SOURCES`.
    pub fn source_count(&self) -> u32 {
        self.inner.sources.count
    }

    /// Returns the total number of deduplicated review records in `REVIEWS`.
    pub fn review_count(&self) -> u32 {
        self.inner.reviews.len() as u32
    }

    /// Returns the total number of hash-consed nodes in `ETYM_NODES`.
    pub fn etym_node_count(&self) -> u32 {
        self.inner.etym_nodes.count
    }

    /// Resolves a [`StringId`] against `STRINGS`, surfacing block or bounds errors.
    pub fn string_result(&self, id: StringId) -> Result<String, PackError> {
        let t = &self.inner.strings;
        let reader = SectionReader::new(&self.inner.bytes, t.kind, &t.backing, &self.inner.cache);
        let bytes = read_chunked_item_with_offsets(
            &reader,
            t.count,
            STRING_CHUNK_STRIDE,
            t.data_start,
            &t.offsets,
            id.0,
        )?;
        String::from_utf8(bytes)
            .map_err(|_| PackError::Archive("invalid UTF-8 in STRINGS item".to_owned()))
    }

    /// Resolves a [`StringId`] against `STRINGS`, returning `None` on error.
    pub fn string(&self, id: StringId) -> Option<String> {
        self.string_result(id).ok()
    }

    /// Resolves a [`RuneKeyRef`] into its lossless full string `prefix + body`.
    pub fn resolve_rune_key(&self, rk: RuneKeyRef) -> Result<String, PackError> {
        let prefix = self.string_result(rk.prefix)?;
        let body = self.string_result(rk.body)?;
        let mut out = String::with_capacity(prefix.len() + body.len());
        out.push_str(&prefix);
        out.push_str(&body);
        Ok(out)
    }

    /// Fetches a compact [`SourceRef`] from `SOURCES` by [`SourceId`].
    pub fn source(&self, id: SourceId) -> Result<SourceRef, PackError> {
        let t = &self.inner.sources;
        let reader = SectionReader::new(&self.inner.bytes, t.kind, &t.backing, &self.inner.cache);
        let bytes =
            read_indexed_item_with_offsets(&reader, t.count, t.data_start, &t.offsets, id.0)?;
        decode_source_record(&bytes)
    }

    /// Fetches a compact [`ReviewRecord`] from the eagerly decoded `REVIEWS` table.
    pub fn review(&self, id: ReviewId) -> Result<ReviewRecord, PackError> {
        self.inner
            .reviews
            .get(id.0 as usize)
            .copied()
            .ok_or_else(|| PackError::Archive("review ID out of range".to_owned()))
    }

    /// Fetches a hash-consed [`DescendantNode`] from `ETYM_NODES` by [`EtymNodeId`].
    pub fn etym_node(&self, id: EtymNodeId) -> Result<DescendantNode, PackError> {
        let t = &self.inner.etym_nodes;
        let reader = SectionReader::new(&self.inner.bytes, t.kind, &t.backing, &self.inner.cache);
        let bytes = read_chunked_item_with_offsets(
            &reader,
            t.count,
            ETYM_NODE_CHUNK_STRIDE,
            t.data_start,
            &t.offsets,
            id.0,
        )?;
        decode_etym_node(&bytes, id.0)
    }

    /// Resolves an entry ID against active IDs and historical redirects.
    pub fn resolve(&self, id: &str) -> Resolution {
        if let Some(idx) = self.inner.fst_id.get(id)
            && let Ok(entry_index) = u32::try_from(idx)
            && entry_index < self.inner.entries.count
        {
            return Resolution::Found { entry_index };
        }

        if let Ok(pos) = self
            .inner
            .redirects
            .binary_search_by(|rec| rec.old_id.as_str().cmp(id))
        {
            return match &self.inner.redirects[pos].target {
                RedirectTarget::Redirect(to) => Resolution::Redirected { to: to.clone() },
                RedirectTarget::Retired => Resolution::Retired,
            };
        }

        Resolution::NotFound
    }

    /// Looks up an entry by ID, following redirects and returning explicit errors.
    pub fn lookup(&self, id: &str) -> Result<EntryView, PackError> {
        let index = self.resolve_lookup_index(id)?;
        self.entry_by_index_result(index)
    }

    /// Looks up an entry's forms by ID, following redirects and returning explicit errors.
    pub fn lookup_forms(&self, id: &str) -> Result<FormsView, PackError> {
        let index = self.resolve_lookup_index(id)?;
        self.forms_by_index_result(index)
    }

    /// Looks up an entry's etymology by ID, following redirects and returning explicit errors.
    pub fn lookup_etymology(&self, id: &str) -> Result<EtymologyView, PackError> {
        let index = self.resolve_lookup_index(id)?;
        self.etymology_by_index_result(index)
    }

    /// Searches headwords, inflected forms, and English glosses deterministically.
    pub fn search(
        &self,
        q: &crate::search::SearchQuery<'_>,
    ) -> Result<crate::search::SearchResults, PackError> {
        crate::search::execute_search(self, q)
    }

    /// Looks up an entry by ID, following redirects up to a fixed hop limit.
    pub fn entry(&self, id: &str) -> Option<EntryView> {
        let index = self.resolve_lookup_index(id).ok()?;
        self.entry_by_index(index)
    }

    pub(crate) fn entry_record_by_index_result(
        &self,
        index: u32,
    ) -> Result<EntryRecord, PackError> {
        let t = &self.inner.entries;
        let reader = SectionReader::new(&self.inner.bytes, t.kind, &t.backing, &self.inner.cache);
        let bytes =
            read_indexed_item_with_offsets(&reader, t.count, t.data_start, &t.offsets, index)?;
        decode_entry_record(&bytes)
    }

    /// Looks up an entry directly by its zero-based entry number, surfacing decode errors.
    pub fn entry_by_index_result(&self, index: u32) -> Result<EntryView, PackError> {
        let record = self.entry_record_by_index_result(index)?;
        let id = self.string_result(record.id)?;
        let lemma = self.string_result(record.lemma)?;
        let lang = self.string_result(record.lang)?;
        Ok(EntryView {
            pack: self.clone(),
            record,
            id,
            lemma,
            lang,
        })
    }

    /// Looks up an entry directly by its zero-based entry number, returning `None` on error.
    pub fn entry_by_index(&self, index: u32) -> Option<EntryView> {
        self.entry_by_index_result(index).ok()
    }

    /// Returns the base entry ID when `entry` inherits its inflection table from a compound head.
    ///
    /// Checks the `class` fact's source locator first and then entry-level `Work` sources for
    /// [`COMPOUND_LAST_PART_MARKER`].
    pub fn compound_base_id(&self, entry: &EntryView) -> Option<String> {
        let extract = |source_id: SourceId| -> Option<String> {
            let src = self.source(source_id).ok()?;
            let SourceRef::Work(w) = src else {
                return None;
            };
            let locator = self.string(w.locator)?;
            let start = locator.find(COMPOUND_LAST_PART_MARKER)?;
            let after = &locator[start + COMPOUND_LAST_PART_MARKER.len()..];
            let trimmed = after.trim_end_matches(')').trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            }
        };

        if let Some(cls) = entry.record().class.as_ref()
            && let Some(id) = extract(cls.source)
        {
            return Some(id);
        }
        for &src_id in &entry.record().sources {
            if let Some(id) = extract(src_id) {
                return Some(id);
            }
        }
        None
    }

    /// Resolves inflected forms for a compound entry by prefixing the stored table of its last
    /// part in exact row order, returning `Ok(None)` when `entry` is not linked to a base table
    /// or the base entry has no stored forms.
    pub fn resolve_compound_forms(
        &self,
        entry: &EntryView,
    ) -> Result<Option<Vec<CompoundFormRow>>, PackError> {
        let Some(base_id) = self.compound_base_id(entry) else {
            return Ok(None);
        };
        let Some(base) = self.entry(&base_id) else {
            return Ok(None);
        };
        let Some(prefix) = entry.lemma().strip_suffix(base.lemma()) else {
            return Ok(None);
        };
        if prefix.is_empty() {
            return Ok(None);
        }
        let Some(base_forms) = self.forms(base.id()) else {
            return Ok(None);
        };
        if base_forms.forms().rows.is_empty() {
            return Ok(None);
        }

        // Old English: the participle prefix `ġe-` of a simple verb (`ġebacen`) does not stand
        // after another prefix (`ābacen`).
        let participle_prefix = "ġe";
        let base_has_prefix = base.lemma().starts_with(participle_prefix);
        let mut rows: Vec<CompoundFormRow> = Vec::with_capacity(base_forms.forms().rows.len());
        for row in &base_forms.forms().rows {
            let slot = self.string_result(row.slot)?;
            let stored = self.string_result(row.form)?;
            let mut base_form: &str = &stored;
            if !base_has_prefix
                && slot.contains("VerbForm=Part")
                && let Some(short) = stored.strip_prefix(participle_prefix)
            {
                base_form = short;
                let taken = |r: &CompoundFormRow| {
                    r.slot == slot && r.form.strip_prefix(prefix) == Some(short)
                };
                if rows.iter().any(taken) {
                    continue;
                }
            }
            let mut form = String::with_capacity(prefix.len() + base_form.len());
            form.push_str(prefix);
            form.push_str(base_form);
            let base_rune_keys = row
                .rune_keys
                .iter()
                .map(|&rk| self.resolve_rune_key(rk))
                .collect::<Result<Vec<_>, _>>()?;
            rows.push(CompoundFormRow {
                slot,
                form,
                origin: crate::model::FormOrigin::Generated,
                base_rune_keys,
            });
        }
        Ok(Some(rows))
    }

    /// Looks up the packed forms for an entry ID (following redirects).
    pub fn forms(&self, id: &str) -> Option<FormsView> {
        let index = self.resolve_lookup_index(id).ok()?;
        self.forms_by_index(index)
    }

    /// Looks up the packed forms by entry number, surfacing decode errors.
    pub fn forms_by_index_result(&self, index: u32) -> Result<FormsView, PackError> {
        let t = &self.inner.forms;
        let reader = SectionReader::new(&self.inner.bytes, t.kind, &t.backing, &self.inner.cache);
        let bytes =
            read_indexed_item_with_offsets(&reader, t.count, t.data_start, &t.offsets, index)?;
        let forms = decode_forms_record(&bytes)?;
        Ok(FormsView {
            pack: self.clone(),
            forms,
        })
    }

    /// Looks up the packed forms by entry number, returning `None` on error.
    pub fn forms_by_index(&self, index: u32) -> Option<FormsView> {
        self.forms_by_index_result(index).ok()
    }

    /// Looks up etymology and descendant edges for an entry ID (following redirects).
    pub fn etymology(&self, id: &str) -> Option<EtymologyView> {
        let index = self.resolve_lookup_index(id).ok()?;
        self.etymology_by_index(index)
    }

    /// Looks up etymology and descendant edges by entry number, surfacing decode errors.
    pub fn etymology_by_index_result(&self, index: u32) -> Result<EtymologyView, PackError> {
        let t = &self.inner.etym;
        let reader = SectionReader::new(&self.inner.bytes, t.kind, &t.backing, &self.inner.cache);
        let bytes =
            read_indexed_item_with_offsets(&reader, t.count, t.data_start, &t.offsets, index)?;
        let etym = decode_etym_record(&bytes)?;
        Ok(EtymologyView {
            pack: self.clone(),
            entry_index: index,
            etym,
        })
    }

    /// Looks up etymology and descendant edges by entry number, returning `None` on error.
    pub fn etymology_by_index(&self, index: u32) -> Option<EtymologyView> {
        self.etymology_by_index_result(index).ok()
    }

    /// Lists all name element entries attested for the given compounding position.
    pub fn name_elements(&self, position: Position) -> Vec<EntryRef> {
        let indices = match position {
            Position::First => &self.inner.names_first,
            Position::Second => &self.inner.names_second,
        };
        let mut out = Vec::with_capacity(indices.len());
        for &idx in indices {
            if let Some(view) = self.entry_by_index(idx) {
                out.push(view.to_ref());
            }
        }
        out
    }

    /// Returns the optional curated name-elements dataset from section `17`, if present.
    pub fn name_elements_data(&self) -> Option<&NameElementsData> {
        self.inner.name_elements_data.as_ref()
    }

    /// Returns the optional Wiktionary `roman` spelling string ID for `node_id` from section `18`.
    pub fn descendant_roman(&self, node_id: EtymNodeId) -> Option<StringId> {
        self.inner
            .descendant_romans
            .binary_search_by_key(&node_id.0, |&(id, _)| id)
            .ok()
            .map(|idx| self.inner.descendant_romans[idx].1)
    }

    /// Returns the optional sparse entry metadata record for `entry_idx` from section `19`.
    pub fn entry_meta(&self, entry_idx: u32) -> Option<&EntryMetaRecord> {
        let recs = &self.inner.entry_meta.records;
        recs.binary_search_by_key(&entry_idx, |r| r.entry_idx)
            .ok()
            .map(|i| &recs[i])
    }

    /// Returns local entry indices linking to external `target_id` from section `20`.
    pub fn cross_links_to(&self, target_id: &str) -> Vec<EntryRef> {
        let buckets = &self.inner.cross_links.buckets;
        let Ok(idx) = buckets.binary_search_by(|b| b.target_id.as_str().cmp(target_id)) else {
            return Vec::new();
        };
        buckets[idx]
            .entry_indices
            .iter()
            .filter_map(|&i| self.entry_by_index(i).map(|v| v.to_ref()))
            .collect()
    }

    /// Returns Wiktionary runic spellings attached to `entry_idx` from section `21`.
    pub fn runic_spellings(&self, entry_idx: u32) -> &[RunicSpellingEntry] {
        let recs = &self.inner.runic_spellings.records;
        recs.binary_search_by_key(&entry_idx, |r| r.entry_idx)
            .ok()
            .map(|i| recs[i].spellings.as_slice())
            .unwrap_or(&[])
    }

    /// Returns Wiktionary runic spellings attached to entry ID `id` (following redirects).
    pub fn runic_spellings_for_id(&self, id: &str) -> &[RunicSpellingEntry] {
        match self.resolve_lookup_index(id) {
            Ok(idx) => self.runic_spellings(idx),
            Err(_) => &[],
        }
    }

    /// Returns the optional word forms with their places in texts from section `22`.
    pub fn text_forms(&self) -> Option<&TextFormsSection> {
        (!self.inner.text_forms.records.is_empty()).then_some(&self.inner.text_forms)
    }

    /// Returns the text evidence of the entry `id` from section `22`, if present.
    pub fn text_forms_for(&self, id: &str) -> Option<&TextFormsRecord> {
        let recs = &self.inner.text_forms.records;
        if recs.is_empty() {
            return None;
        }
        let entry_idx = self.resolve_lookup_index(id).ok()?;
        recs.binary_search_by_key(&entry_idx, |r| r.entry_idx)
            .ok()
            .map(|i| &recs[i])
    }

    /// Returns the other spellings of entry `entry_idx` that find it in a search (section `23`).
    pub fn other_spellings(&self, entry_idx: u32) -> &[String] {
        let recs = &self.inner.entry_extras.spellings;
        recs.binary_search_by_key(&entry_idx, |r| r.entry_idx)
            .map_or(&[], |i| recs[i].spellings.as_slice())
    }

    /// Returns inflected forms of entry `entry_idx` that its table does not have (section `23`).
    pub fn listed_forms(&self, entry_idx: u32) -> &[String] {
        let recs = &self.inner.entry_extras.spellings;
        recs.binary_search_by_key(&entry_idx, |r| r.entry_idx)
            .map_or(&[], |i| recs[i].forms.as_slice())
    }

    /// Returns the text whose verses attest forms in this pack, if it carries one (section `23`).
    pub fn text_attestation(&self) -> Option<&TextAttestation> {
        self.inner.entry_extras.text.as_ref()
    }

    /// Returns the verses where a word spelled like `form` occurs. Vowel length and capitals are
    /// ignored, because the text does not write them.
    pub fn verses_of_form(&self, form: &str) -> Option<&FormVerses> {
        let text = self.inner.entry_extras.text.as_ref()?;
        let key = text_form_key(form);
        text.forms
            .binary_search_by(|f| f.key.as_str().cmp(&key))
            .ok()
            .map(|i| &text.forms[i])
    }

    /// Finds entries whose folded lemma matches `lemma` deterministically.
    pub fn by_lemma(&self, lemma: &str) -> Vec<EntryRef> {
        let folded = fold_term(lemma);
        let Some(offset) = self.inner.fst_lemma.get(&folded) else {
            return Vec::new();
        };
        let Ok(postings) = self.read_postings_result(offset) else {
            return Vec::new();
        };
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

    /// Finds entries whose folded lemma matches an Old Norse spelling variant of `lemma`
    /// (excluding exact folded matches). Returns empty for other languages.
    pub fn by_lemma_variants(&self, lemma: &str) -> Vec<EntryRef> {
        if !crate::search::uses_old_norse_spelling_variants(self) {
            return Vec::new();
        }
        let folded = fold_term(lemma);
        let variants = crate::search::old_norse_spelling_variants(lemma);
        if variants.is_empty() {
            return Vec::new();
        }
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for (variant, req_initial) in variants {
            let Some(offset) = self.inner.fst_lemma.get(&variant) else {
                continue;
            };
            let Ok(postings) = self.read_postings_result(offset) else {
                continue;
            };
            for p in postings {
                if !seen.insert(p.entry_idx) {
                    continue;
                }
                let Some(view) = self.entry_by_index(p.entry_idx) else {
                    continue;
                };
                if fold_term(view.lemma()) == folded {
                    continue;
                }
                if !crate::search::matches_required_initial(view.lemma(), req_initial) {
                    continue;
                }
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
        let Some(offset) = self.inner.fst_form.get(&folded) else {
            return Vec::new();
        };
        let Ok(postings) = self.read_postings_result(offset) else {
            return Vec::new();
        };
        self.resolve_form_postings(&postings)
    }

    /// Finds entries that inflect to an Old Norse spelling variant of `form`
    /// (excluding exact folded matches). Returns empty for other languages.
    pub fn by_form_variants(&self, form: &str) -> Vec<FormHit> {
        if !crate::search::uses_old_norse_spelling_variants(self) {
            return Vec::new();
        }
        let folded = fold_term(form);
        let variants = crate::search::old_norse_spelling_variants(form);
        if variants.is_empty() {
            return Vec::new();
        }
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for (variant, req_initial) in variants {
            let Some(offset) = self.inner.fst_form.get(&variant) else {
                continue;
            };
            let Ok(postings) = self.read_postings_result(offset) else {
                continue;
            };
            for hit in self.resolve_form_postings(&postings) {
                if fold_term(&hit.form) == folded {
                    continue;
                }
                if !crate::search::matches_required_initial(&hit.form, req_initial) {
                    continue;
                }
                let key = (
                    hit.entry.id.clone(),
                    hit_kind_key(&hit.kind).0,
                    hit_kind_key(&hit.kind).1.to_owned(),
                    hit.form.clone(),
                );
                if seen.insert(key) {
                    out.push(hit);
                }
            }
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

    /// Finds compound entries whose linked base table inflects to `form` (matched after folding).
    ///
    /// Splits the folded query at each char boundary (`prefix >= 2` chars, `suffix >= 2` chars),
    /// looks up `suffix` in `FST_FORM`, probes `prefix + base.lemma()` in `FST_LEMMA`, and
    /// verifies `compound_base_id(compound) == Some(base.id())` so every hit matches a real
    /// generated compound form in O(L) FST lookups.
    pub fn by_compound_form(&self, form: &str) -> Vec<FormHit> {
        let folded = fold_term(form);
        if folded.chars().count() < 4 {
            return Vec::new();
        }
        let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
        let mut out = Vec::new();
        let char_indices: Vec<usize> = folded.char_indices().map(|(i, _)| i).collect();
        let char_len = char_indices.len();
        if char_len < 4 {
            return Vec::new();
        }

        // Prefix >= 2 chars, suffix >= 2 chars.
        for &byte_idx in &char_indices[2..=char_len - 2] {
            let prefix = &folded[..byte_idx];
            let suffix = &folded[byte_idx..];
            let Some(offset) = self.inner.fst_form.get(suffix) else {
                continue;
            };
            let Ok(postings) = self.read_postings_result(offset) else {
                continue;
            };
            type CachedBaseForms = Option<(String, String, Vec<(String, String)>)>;
            let mut base_cache: std::collections::BTreeMap<u32, CachedBaseForms> =
                std::collections::BTreeMap::new();
            for p in postings {
                let entry_ref = if let Some(cached) = base_cache.get(&p.entry_idx) {
                    cached.as_ref()
                } else {
                    let info = (|| {
                        let base_view = self.entry_by_index(p.entry_idx)?;
                        let base_forms = self.forms_by_index(p.entry_idx)?;
                        let rows = base_forms
                            .forms()
                            .rows
                            .iter()
                            .filter_map(|r| Some((self.string(r.slot)?, self.string(r.form)?)))
                            .collect::<Vec<_>>();
                        Some((
                            base_view.id().to_owned(),
                            base_view.lemma().to_owned(),
                            rows,
                        ))
                    })();
                    base_cache.insert(p.entry_idx, info);
                    base_cache.get(&p.entry_idx).and_then(Option::as_ref)
                };
                let Some((base_id, base_lemma, base_rows)) = entry_ref else {
                    continue;
                };
                let Some((slot, base_form)) = base_rows.get(p.secondary as usize) else {
                    continue;
                };
                let mut cand_lemma = String::with_capacity(prefix.len() + base_lemma.len());
                cand_lemma.push_str(prefix);
                cand_lemma.push_str(base_lemma);
                let cand_folded = fold_term(&cand_lemma);
                let Some(lemma_offset) = self.inner.fst_lemma.get(&cand_folded) else {
                    continue;
                };
                let Ok(lemma_postings) = self.read_postings_result(lemma_offset) else {
                    continue;
                };
                for lp in lemma_postings {
                    let Some(comp_view) = self.entry_by_index(lp.entry_idx) else {
                        continue;
                    };
                    if self.compound_base_id(&comp_view).as_deref() != Some(base_id.as_str()) {
                        continue;
                    }
                    let Some(comp_prefix) = comp_view.lemma().strip_suffix(base_lemma.as_str())
                    else {
                        continue;
                    };
                    if comp_prefix.is_empty() {
                        continue;
                    }
                    let mut actual_form =
                        String::with_capacity(comp_prefix.len() + base_form.len());
                    actual_form.push_str(comp_prefix);
                    actual_form.push_str(base_form);
                    if fold_term(&actual_form) != folded {
                        continue;
                    }
                    let comp_id = comp_view.id().to_owned();
                    if seen.insert((comp_id, slot.clone())) {
                        out.push(FormHit {
                            entry: comp_view.to_ref(),
                            form: actual_form,
                            kind: HitKind::Form {
                                slot: slot.clone(),
                                origin: crate::model::FormOrigin::Generated,
                            },
                        });
                    }
                }
            }
        }
        out.sort_by(|a, b| {
            a.entry
                .lemma
                .chars()
                .count()
                .cmp(&b.entry.lemma.chars().count())
                .then_with(|| a.entry.id.cmp(&b.entry.id))
                .then_with(|| hit_kind_key(&a.kind).cmp(&hit_kind_key(&b.kind)))
        });
        out
    }

    /// Finds entries or inflected forms matching the exact `key` in `FST_RUNEKEY`.
    pub fn by_rune_key(&self, key: &str) -> Vec<FormHit> {
        let Some(offset) = self.inner.fst_runekey.get(key) else {
            return Vec::new();
        };
        let Ok(postings) = self.read_postings_result(offset) else {
            return Vec::new();
        };
        self.resolve_form_postings(&postings)
    }

    /// Returns raw postings for a lowercased English gloss word from `FST_GLOSS`.
    pub fn gloss_postings(&self, word: &str) -> Vec<Posting> {
        let lowered = word.to_lowercase();
        let Some(offset) = self.inner.fst_gloss.get(&lowered) else {
            return Vec::new();
        };
        self.read_postings_result(offset).unwrap_or_default()
    }

    /// Returns all `(id, entry_index)` pairs stored in `FST_ID` in sorted key order.
    ///
    /// Test-support helper for inspecting FST entries.
    #[doc(hidden)]
    pub fn id_index_entries(&self) -> Result<Vec<(String, u32)>, PackError> {
        let mut out = Vec::new();
        let mut stream = self.inner.fst_id.stream();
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
    /// Test-support helper for inspecting FST entries.
    #[doc(hidden)]
    pub fn index_postings(
        &self,
        kind: SectionKind,
    ) -> Result<Vec<(String, Vec<Posting>)>, PackError> {
        let fst_map = match kind {
            SectionKind::FstLemma => &self.inner.fst_lemma,
            SectionKind::FstForm => &self.inner.fst_form,
            SectionKind::FstGloss => &self.inner.fst_gloss,
            SectionKind::FstRunekey => &self.inner.fst_runekey,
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
            let postings = self.read_postings_result(offset)?;
            out.push((key_str.to_owned(), postings));
        }
        Ok(out)
    }

    pub(crate) fn read_postings_result(&self, offset: u64) -> Result<Vec<Posting>, PackError> {
        let off = usize::try_from(offset)
            .map_err(|_| PackError::Archive("posting offset exceeds usize".to_owned()))?;
        let reader = SectionReader::new(
            &self.inner.bytes,
            SectionKind::Postings.as_u32(),
            &self.inner.postings,
            &self.inner.cache,
        );
        decode_delta_postings_at(&reader, off, self.inner.entries.count)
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

    pub(crate) fn fst_lemma(&self) -> &fst::Map<ArcSpan> {
        &self.inner.fst_lemma
    }

    pub(crate) fn fst_form(&self) -> &fst::Map<ArcSpan> {
        &self.inner.fst_form
    }

    pub(crate) fn fst_gloss(&self) -> &fst::Map<ArcSpan> {
        &self.inner.fst_gloss
    }

    /// O(1) encoded entry size signal from already-loaded section offset tables
    /// (`ENTRIES` + `FORMS` + `ETYM` byte lengths). Requires no decompression or I/O.
    pub(crate) fn entry_size_signal(&self, entry_idx: u32) -> u32 {
        fn span_len(offsets: &[u32], idx: usize) -> u32 {
            match (offsets.get(idx), offsets.get(idx + 1)) {
                (Some(&start), Some(&end)) => end.saturating_sub(start),
                _ => 0,
            }
        }
        let i = entry_idx as usize;
        span_len(&self.inner.entries.offsets, i)
            .saturating_add(span_len(&self.inner.forms.offsets, i))
            .saturating_add(span_len(&self.inner.etym.offsets, i))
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
            let Some(row) = forms_view.forms().rows.get(p.secondary as usize) else {
                continue;
            };
            let Some(slot) = self.string(row.slot) else {
                continue;
            };
            let Some(form) = self.string(row.form) else {
                continue;
            };
            out.push(FormHit {
                entry: entry_ref,
                form,
                kind: HitKind::Form {
                    slot,
                    origin: row.origin,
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

/// Owned view over a decoded Format 2.0 dictionary entry inside a [`Pack`].
#[derive(Debug, Clone)]
pub struct EntryView {
    pack: Pack,
    record: EntryRecord,
    id: String,
    lemma: String,
    lang: String,
}

impl EntryView {
    /// Returns the decoded compact entry record.
    pub fn record(&self) -> &EntryRecord {
        &self.record
    }

    /// Returns the owning pack handle for resolving table IDs.
    pub fn pack(&self) -> &Pack {
        &self.pack
    }

    /// Returns the pre-resolved stable entry identifier.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Returns the pre-resolved entry lemma string.
    pub fn lemma(&self) -> &str {
        &self.lemma
    }

    /// Returns the pre-resolved language code.
    pub fn lang(&self) -> Option<&str> {
        Some(&self.lang)
    }

    /// Returns the resolved inflection class identifier from `STRINGS`, if set.
    pub fn class(&self) -> Option<String> {
        self.record
            .class
            .as_ref()
            .and_then(|fact| self.pack.string(fact.value))
    }

    /// First English meaning of the entry, or else its first meaning with the name of its language
    /// (`German: haus`).
    pub fn gloss_preview(&self) -> Result<String, PackError> {
        let mut first = None;
        for gloss in self.record.senses.iter().flat_map(|s| &s.glosses) {
            let lang = self.pack.string_result(gloss.lang)?;
            if lang == "en" {
                return self.pack.string_result(gloss.text);
            }
            if first.is_none() {
                let text = self.pack.string_result(gloss.text)?;
                first = Some(crate::search::gloss_in_language(&lang, &text));
            }
        }
        Ok(first.unwrap_or_default())
    }

    /// Returns a cloned owned [`EntryRecord`].
    pub fn to_owned(&self) -> Result<EntryRecord, PackError> {
        Ok(self.record.clone())
    }

    /// Builds a lightweight [`EntryRef`] summary from this view.
    pub fn to_ref(&self) -> EntryRef {
        EntryRef {
            id: self.id.clone(),
            lang: self.lang.clone(),
            lemma: self.lemma.clone(),
            pos: self.record.pos,
        }
    }
}

/// Owned view over an entry's decoded packed forms.
#[derive(Debug, Clone)]
pub struct FormsView {
    pack: Pack,
    forms: EntryForms,
}

impl FormsView {
    /// Returns the decoded compact forms record.
    pub fn forms(&self) -> &EntryForms {
        &self.forms
    }

    /// Returns the owning pack handle for resolving table IDs.
    pub fn pack(&self) -> &Pack {
        &self.pack
    }

    /// Returns a cloned owned [`EntryForms`].
    pub fn to_owned(&self) -> Result<EntryForms, PackError> {
        Ok(self.forms.clone())
    }
}

/// Owned view over an entry's decoded etymology and root descendant DAG node IDs.
#[derive(Debug, Clone)]
pub struct EtymologyView {
    pub(crate) pack: Pack,
    pub(crate) entry_index: u32,
    pub(crate) etym: EntryEtymology,
}

impl EtymologyView {
    /// Returns the decoded compact etymology record.
    pub fn etymology(&self) -> &EntryEtymology {
        &self.etym
    }

    /// Returns the owning pack handle for resolving table IDs.
    pub fn pack(&self) -> &Pack {
        &self.pack
    }

    /// Returns a cloned owned [`EntryEtymology`].
    pub fn to_owned(&self) -> Result<EntryEtymology, PackError> {
        Ok(self.etym.clone())
    }
}

/// Highest known section kind number, used to index sections by kind.
const KNOWN_SECTION_SLOTS: usize = SectionKind::ALL.len();

struct ParsedDirectory {
    header: PackHeader,
    sections: Vec<SectionEntry>,
    known: [Option<(Range<usize>, u32)>; KNOWN_SECTION_SLOTS],
}

fn parse_and_validate_directory(bytes: &[u8]) -> Result<ParsedDirectory, PackError> {
    let header = PackHeader::decode(bytes)?;
    let table_end = HEADER_SIZE + (header.section_count as usize) * SECTION_ENTRY_SIZE;

    let mut sections = Vec::with_capacity(header.section_count as usize);
    let mut known: [Option<(Range<usize>, u32)>; KNOWN_SECTION_SLOTS] = Default::default();

    for i in 0..header.section_count as usize {
        let off = HEADER_SIZE + i * SECTION_ENTRY_SIZE;
        let entry = SectionEntry::decode(
            &bytes[off..off + SECTION_ENTRY_SIZE],
            table_end,
            bytes.len(),
        )?;
        if let Some(kind) = entry.kind {
            let slot = (kind.as_u32() as usize) - 1;
            if known[slot].is_some() {
                return Err(PackError::Bounds(format!(
                    "duplicate section kind {}",
                    entry.kind_raw
                )));
            }
            known[slot] = Some((entry.byte_range()?, entry.flags));
        }
        sections.push(entry);
    }

    check_non_overlapping(&sections)?;
    for kind in SectionKind::REQUIRED {
        if known[(kind.as_u32() as usize) - 1].is_none() {
            return Err(PackError::Bounds(format!(
                "missing required section {}",
                kind.as_u32()
            )));
        }
    }

    Ok(ParsedDirectory {
        header,
        sections,
        known,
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

fn decompress_all_blocks(section: &[u8], index: &BlockIndex) -> Result<Vec<u8>, PackError> {
    let total = index.uncompressed_len() as usize;
    let mut out = Vec::with_capacity(total.min(BLOCK_SIZE as usize));
    let mut decoder = new_bounded_decoder();
    for block_idx in 0..index.block_count() {
        let expected_len = index.expected_block_len(block_idx)?;
        let comp_range = index.compressed_range(block_idx)?;
        let compressed = section
            .get(comp_range)
            .ok_or_else(|| PackError::Archive("compressed block range out of bounds".to_owned()))?;
        let block = decompress_zstd_block_with(&mut decoder, compressed, expected_len)?;
        out.extend_from_slice(&block);
    }
    if out.len() != total {
        return Err(PackError::Archive(
            "decompressed section length mismatch".to_owned(),
        ));
    }
    Ok(out)
}

fn check_sid(id: StringId, string_count: u32, field: &str) -> Result<(), PackError> {
    if id.0 >= string_count {
        return Err(PackError::Archive(format!(
            "{field} string ID {} out of range ({string_count})",
            id.0
        )));
    }
    Ok(())
}

fn check_opt_sid(id: Option<StringId>, string_count: u32, field: &str) -> Result<(), PackError> {
    if let Some(s) = id {
        check_sid(s, string_count, field)?;
    }
    Ok(())
}

fn check_src(id: SourceId, source_count: u32, field: &str) -> Result<(), PackError> {
    if id.0 >= source_count {
        return Err(PackError::Archive(format!(
            "{field} source ID {} out of range ({source_count})",
            id.0
        )));
    }
    Ok(())
}

fn check_rev(id: ReviewId, review_count: u32, field: &str) -> Result<(), PackError> {
    if id.0 >= review_count {
        return Err(PackError::Archive(format!(
            "{field} review ID {} out of range ({review_count})",
            id.0
        )));
    }
    Ok(())
}

fn check_rk(rk: RuneKeyRef, string_count: u32, field: &str) -> Result<(), PackError> {
    check_sid(rk.prefix, string_count, field)?;
    check_sid(rk.body, string_count, field)
}

fn validate_source_bounds(src: &SourceRef, string_count: u32) -> Result<(), PackError> {
    match src {
        SourceRef::Wiktionary(w) => {
            check_sid(w.page, string_count, "source.page")?;
            check_sid(w.url, string_count, "source.url")?;
            check_sid(w.dump_date, string_count, "source.dump_date")
        }
        SourceRef::Work(w) => {
            check_sid(w.work, string_count, "source.work")?;
            check_sid(w.locator, string_count, "source.locator")
        }
        SourceRef::Inscription(i) => check_sid(i.inscription, string_count, "source.inscription"),
    }
}

fn validate_node_bounds(
    node: &DescendantNode,
    string_count: u32,
    source_count: u32,
    review_count: u32,
) -> Result<(), PackError> {
    check_sid(node.lang, string_count, "node.lang")?;
    check_sid(node.term, string_count, "node.term")?;
    check_opt_sid(node.target_id, string_count, "node.target_id")?;
    if let Some(s) = node.own_source {
        check_src(s, source_count, "node.own_source")?;
    }
    check_rev(node.review, review_count, "node.review")
}

fn validate_entry_bounds(
    rec: &EntryRecord,
    string_count: u32,
    source_count: u32,
    review_count: u32,
) -> Result<(), PackError> {
    check_sid(rec.id, string_count, "entry.id")?;
    check_sid(rec.lang, string_count, "entry.lang")?;
    check_sid(rec.lemma, string_count, "entry.lemma")?;
    if let Some(g) = &rec.gender {
        check_src(g.source, source_count, "entry.gender.source")?;
        check_rev(g.review, review_count, "entry.gender.review")?;
    }
    if let Some(c) = &rec.class {
        check_sid(c.value, string_count, "entry.class.value")?;
        check_src(c.source, source_count, "entry.class.source")?;
        check_rev(c.review, review_count, "entry.class.review")?;
    }
    if let Some(st) = &rec.stems {
        for &s in &st.value {
            check_sid(s, string_count, "entry.stems")?;
        }
        check_src(st.source, source_count, "entry.stems.source")?;
        check_rev(st.review, review_count, "entry.stems.review")?;
    }
    for ov in &rec.overrides {
        check_sid(ov.slot, string_count, "override.slot")?;
        check_opt_sid(ov.form, string_count, "override.form")?;
        check_src(ov.source, source_count, "override.source")?;
        check_rev(ov.review, review_count, "override.review")?;
    }
    for sense in &rec.senses {
        check_sid(sense.id, string_count, "sense.id")?;
        for g in &sense.glosses {
            check_sid(g.lang, string_count, "gloss.lang")?;
            check_sid(g.text, string_count, "gloss.text")?;
            check_src(g.source, source_count, "gloss.source")?;
            check_rev(g.review, review_count, "gloss.review")?;
        }
        for &t in &sense.tags {
            check_sid(t, string_count, "sense.tag")?;
        }
    }
    if let Some(n) = &rec.name {
        check_opt_sid(n.compounding_stem, string_count, "name.compounding_stem")?;
        for &s in &n.sources {
            check_src(s, source_count, "name.source")?;
        }
        check_rev(n.review, review_count, "name.review")?;
    }
    for wf in &rec.wiktionary_forms {
        check_sid(wf.slot, string_count, "wiktionary_form.slot")?;
        check_sid(wf.form, string_count, "wiktionary_form.form")?;
    }
    for &rk in &rec.rune_keys {
        check_rk(rk, string_count, "entry.rune_key")?;
    }
    for &s in &rec.sources {
        check_src(s, source_count, "entry.source")?;
    }
    check_rev(rec.review, review_count, "entry.review")
}

fn validate_forms_bounds(forms: &EntryForms, string_count: u32) -> Result<(), PackError> {
    for row in &forms.rows {
        check_sid(row.slot, string_count, "form.slot")?;
        check_sid(row.form, string_count, "form.form")?;
        for &rk in &row.rune_keys {
            check_rk(rk, string_count, "form.rune_key")?;
        }
    }
    Ok(())
}

fn validate_etym_bounds(
    etym: &EntryEtymology,
    string_count: u32,
    source_count: u32,
    review_count: u32,
    etym_node_count: u32,
) -> Result<(), PackError> {
    check_opt_sid(etym.text, string_count, "etym.text")?;
    for link in &etym.links {
        check_sid(link.lang, string_count, "etym.link.lang")?;
        check_opt_sid(link.term, string_count, "etym.link.term")?;
        check_opt_sid(link.gloss, string_count, "etym.link.gloss")?;
        check_opt_sid(link.target_id, string_count, "etym.link.target_id")?;
        check_src(link.source, source_count, "etym.link.source")?;
        check_rev(link.review, review_count, "etym.link.review")?;
    }
    for &nid in &etym.root_nodes {
        if nid.0 >= etym_node_count {
            return Err(PackError::Archive(format!(
                "etym.root_node {} out of range ({etym_node_count})",
                nid.0
            )));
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

fn validate_posting_fst(
    fst_map: &fst::Map<ArcSpan>,
    postings: &SectionReader<'_>,
    entry_count: u32,
) -> Result<(), PackError> {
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
        if off >= postings.uncompressed_len() {
            return Err(PackError::Archive(
                "FST posting offset out of range".to_owned(),
            ));
        }
        let _ = decode_delta_postings_at(postings, off, entry_count)?;
    }
    Ok(())
}
