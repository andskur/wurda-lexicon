//! Binary container layout, section headers, varint postings, and term folding.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::error::PackError;

/// Eight-byte magic prefix for every Wurda lexicon pack (`WURDAPK\0`).
pub const PACK_MAGIC: [u8; 8] = *b"WURDAPK\0";

/// Current pack format major version supported by this crate.
pub const FORMAT_MAJOR: u16 = 2;

/// Current pack format minor version written by this version of the crate.
pub const FORMAT_MINOR: u16 = 0;

/// Fixed size of the binary pack header in bytes.
pub const HEADER_SIZE: usize = 32;

/// Fixed size of each entry in the section directory in bytes.
pub const SECTION_ENTRY_SIZE: usize = 56;

/// Required byte alignment for every section payload offset.
pub const SECTION_ALIGNMENT: usize = 16;

/// Maximum allowed search query length in Unicode scalar values.
pub const MAX_QUERY_CHARS: usize = 64;

/// Known section kinds in format major version 2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u32)]
pub enum SectionKind {
    /// Postcard-encoded pack metadata (`PackMeta`).
    Meta = 1,
    /// Deduplicated UTF-8 string table, chunked with stride 32 (`STRINGS`).
    Strings = 2,
    /// Offset-indexed LEB128 varint entry records (`ENTRIES`).
    Entries = 3,
    /// Offset-indexed LEB128 varint form lists (`FORMS`).
    Forms = 4,
    /// Shared delta-encoded LEB128 varint posting lists (`POSTINGS`).
    Postings = 5,
    /// FST map from stable entry ID to zero-based entry number (`FST_ID`).
    FstId = 6,
    /// FST map from folded lemma to uncompressed posting offset (`FST_LEMMA`).
    FstLemma = 7,
    /// FST map from folded form to uncompressed posting offset (`FST_FORM`).
    FstForm = 8,
    /// FST map from lowercased gloss word to uncompressed posting offset (`FST_GLOSS`).
    FstGloss = 9,
    /// FST map from rune key to uncompressed posting offset (`FST_RUNEKEY`).
    FstRunekey = 10,
    /// Delta-encoded index of name element entry numbers by compounding position (`NAMES`).
    Names = 11,
    /// Offset-indexed LEB128 varint etymology records (`ETYM`).
    Etym = 12,
    /// Sorted inline UTF-8 table of redirected and retired entry IDs (`REDIRECTS`).
    Redirects = 13,
    /// Hash-consed shared descendant DAG nodes, chunked with stride 32 (`ETYM_NODES`).
    EtymNodes = 14,
    /// Offset-indexed deduplicated source citation records (`SOURCES`).
    Sources = 15,
    /// Deduplicated LEB128 varint review records table (`REVIEWS`).
    Reviews = 16,
    /// Optional postcard-encoded name-elements dataset (`NAME_ELEMENTS`, format minor 1).
    NameElements = 17,
    /// Optional sparse `(EtymNodeId, StringId)` table of Wiktionary `roman` spellings (`DESCENDANT_ROMANS`, format minor 2).
    DescendantRomans = 18,
    /// Optional sparse per-entry metadata (`ENTRY_META`, format minor 3): dictionary attestation,
    /// `no_table_reason`, and reconstructed sense indices.
    EntryMeta = 19,
    /// Optional reverse cross-language link index (`CROSS_LINKS`, format minor 3): sorted target
    /// entry IDs mapped to local entry indices.
    CrossLinks = 20,
    /// Optional Wiktionary runic spellings folded onto their target headwords
    /// (`RUNIC_SPELLINGS`, format minor 4).
    RunicSpellings = 21,
    /// Optional word forms with their places in texts (`TEXT_FORMS`, format minor 4).
    TextForms = 22,
    /// Optional search spellings and text attestations (`ENTRY_EXTRAS`, format minor 5): other
    /// spellings of a word, and the verses where a form occurs.
    EntryExtras = 23,
}

impl SectionKind {
    /// Required section kinds present in every Format 2.x pack (`1..=16`).
    pub const REQUIRED: [Self; 16] = [
        Self::Meta,
        Self::Strings,
        Self::Entries,
        Self::Forms,
        Self::Postings,
        Self::FstId,
        Self::FstLemma,
        Self::FstForm,
        Self::FstGloss,
        Self::FstRunekey,
        Self::Names,
        Self::Etym,
        Self::Redirects,
        Self::EtymNodes,
        Self::Sources,
        Self::Reviews,
    ];

    /// All known section kinds in canonical directory order.
    pub const ALL: [Self; 23] = [
        Self::Meta,
        Self::Strings,
        Self::Entries,
        Self::Forms,
        Self::Postings,
        Self::FstId,
        Self::FstLemma,
        Self::FstForm,
        Self::FstGloss,
        Self::FstRunekey,
        Self::Names,
        Self::Etym,
        Self::Redirects,
        Self::EtymNodes,
        Self::Sources,
        Self::Reviews,
        Self::NameElements,
        Self::DescendantRomans,
        Self::EntryMeta,
        Self::CrossLinks,
        Self::RunicSpellings,
        Self::TextForms,
        Self::EntryExtras,
    ];

    /// Converts a raw `u32` section kind into a known [`SectionKind`], if recognized.
    pub const fn from_u32(raw: u32) -> Option<Self> {
        match raw {
            1 => Some(Self::Meta),
            2 => Some(Self::Strings),
            3 => Some(Self::Entries),
            4 => Some(Self::Forms),
            5 => Some(Self::Postings),
            6 => Some(Self::FstId),
            7 => Some(Self::FstLemma),
            8 => Some(Self::FstForm),
            9 => Some(Self::FstGloss),
            10 => Some(Self::FstRunekey),
            11 => Some(Self::Names),
            12 => Some(Self::Etym),
            13 => Some(Self::Redirects),
            14 => Some(Self::EtymNodes),
            15 => Some(Self::Sources),
            16 => Some(Self::Reviews),
            17 => Some(Self::NameElements),
            18 => Some(Self::DescendantRomans),
            19 => Some(Self::EntryMeta),
            20 => Some(Self::CrossLinks),
            21 => Some(Self::RunicSpellings),
            22 => Some(Self::TextForms),
            23 => Some(Self::EntryExtras),
            _ => None,
        }
    }

    /// Returns `true` when this section kind may carry [`crate::blocks::SECTION_FLAG_BLOCK_COMPRESSED`].
    pub const fn allows_block_compression(self) -> bool {
        matches!(
            self,
            Self::Strings
                | Self::Entries
                | Self::Forms
                | Self::Postings
                | Self::FstId
                | Self::FstLemma
                | Self::FstForm
                | Self::FstGloss
                | Self::FstRunekey
                | Self::Etym
                | Self::EtymNodes
                | Self::Sources
                | Self::EntryMeta
                | Self::CrossLinks
                | Self::RunicSpellings
                | Self::TextForms
                | Self::EntryExtras
        )
    }

    /// Returns the raw `u32` section kind identifier.
    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

/// Decoded 32-byte pack file header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackHeader {
    /// Pack format major version.
    pub major: u16,
    /// Pack format minor version.
    pub minor: u16,
    /// Header flags (must be zero in format major 2).
    pub flags: u32,
    /// Number of 56-byte entries in the section directory.
    pub section_count: u32,
}

impl PackHeader {
    /// Serializes the 32-byte little-endian pack header.
    pub fn encode(&self) -> [u8; HEADER_SIZE] {
        let mut buf = [0u8; HEADER_SIZE];
        buf[0..8].copy_from_slice(&PACK_MAGIC);
        buf[8..10].copy_from_slice(&self.major.to_le_bytes());
        buf[10..12].copy_from_slice(&self.minor.to_le_bytes());
        buf[12..16].copy_from_slice(&self.flags.to_le_bytes());
        buf[16..20].copy_from_slice(&self.section_count.to_le_bytes());
        buf
    }

    /// Decodes and validates the pack header from the start of a pack buffer.
    pub fn decode(bytes: &[u8]) -> Result<Self, PackError> {
        if bytes.len() < PACK_MAGIC.len() || bytes[..PACK_MAGIC.len()] != PACK_MAGIC {
            return Err(PackError::Magic);
        }
        if bytes.len() < HEADER_SIZE {
            return Err(PackError::Bounds("truncated pack header".to_owned()));
        }

        let major = u16::from_le_bytes([bytes[8], bytes[9]]);
        if major != FORMAT_MAJOR {
            return Err(PackError::UnsupportedMajor {
                found: major,
                supported: FORMAT_MAJOR,
            });
        }
        let minor = u16::from_le_bytes([bytes[10], bytes[11]]);
        let flags = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        if flags != 0 {
            return Err(PackError::Bounds(
                "non-zero header flags in format major 2".to_owned(),
            ));
        }
        let section_count = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        if bytes[20..32].iter().any(|&b| b != 0) {
            return Err(PackError::Bounds(
                "non-zero reserved header bytes in format major 2".to_owned(),
            ));
        }

        let table_bytes = (section_count as u64)
            .checked_mul(SECTION_ENTRY_SIZE as u64)
            .ok_or_else(|| PackError::Bounds("section count overflow".to_owned()))?;
        let table_end = (HEADER_SIZE as u64)
            .checked_add(table_bytes)
            .ok_or_else(|| PackError::Bounds("section directory end overflow".to_owned()))?;
        if table_end > bytes.len() as u64 {
            return Err(PackError::Bounds(
                "section directory extends past end of pack".to_owned(),
            ));
        }

        Ok(Self {
            major,
            minor,
            flags,
            section_count,
        })
    }
}

/// Decoded 56-byte entry in the pack section directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SectionEntry {
    /// Raw 32-bit section kind identifier.
    pub kind_raw: u32,
    /// Parsed known section kind, or `None` for minor-version extensions.
    pub kind: Option<SectionKind>,
    /// Section flags (bit 0 marks block-compressed sections; bits 1..=31 must be zero on known sections).
    pub flags: u32,
    /// Byte offset of the section payload from the start of the pack.
    pub offset: u64,
    /// Length of the section payload in bytes.
    pub length: u64,
    /// SHA-256 digest of the section payload bytes.
    pub sha256: [u8; 32],
}

impl SectionEntry {
    /// Serializes a 56-byte little-endian section directory entry.
    pub fn encode(&self) -> [u8; SECTION_ENTRY_SIZE] {
        let mut buf = [0u8; SECTION_ENTRY_SIZE];
        buf[0..4].copy_from_slice(&self.kind_raw.to_le_bytes());
        buf[4..8].copy_from_slice(&self.flags.to_le_bytes());
        buf[8..16].copy_from_slice(&self.offset.to_le_bytes());
        buf[16..24].copy_from_slice(&self.length.to_le_bytes());
        buf[24..56].copy_from_slice(&self.sha256);
        buf
    }

    /// Decodes a section directory entry and validates its flags, alignment, and bounds.
    pub fn decode(bytes: &[u8], table_end: usize, total_len: usize) -> Result<Self, PackError> {
        if bytes.len() < SECTION_ENTRY_SIZE {
            return Err(PackError::Bounds(
                "truncated section directory entry".to_owned(),
            ));
        }

        let kind_raw = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let kind = SectionKind::from_u32(kind_raw);
        let flags = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        if let Some(known) = kind {
            if flags & !crate::blocks::SECTION_FLAG_BLOCK_COMPRESSED != 0 {
                return Err(PackError::Bounds(format!(
                    "reserved flags set on section {kind_raw} in format major 2"
                )));
            }
            if !known.allows_block_compression() && flags != 0 {
                return Err(PackError::Bounds(format!(
                    "block compression flag not allowed on raw section {kind_raw}"
                )));
            }
        }
        let offset = u64::from_le_bytes([
            bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15],
        ]);
        let length = u64::from_le_bytes([
            bytes[16], bytes[17], bytes[18], bytes[19], bytes[20], bytes[21], bytes[22], bytes[23],
        ]);
        let mut sha256 = [0u8; 32];
        sha256.copy_from_slice(&bytes[24..56]);

        if !offset.is_multiple_of(SECTION_ALIGNMENT as u64) {
            return Err(PackError::Bounds(format!(
                "section {kind_raw} offset {offset} is not 16-byte aligned"
            )));
        }
        if offset < table_end as u64 {
            return Err(PackError::Bounds(format!(
                "section {kind_raw} overlaps header or section directory"
            )));
        }
        let end = offset
            .checked_add(length)
            .ok_or_else(|| PackError::Bounds("section length overflow".to_owned()))?;
        if end > total_len as u64 {
            return Err(PackError::Bounds(format!(
                "section {kind_raw} extends past end of pack"
            )));
        }

        Ok(Self {
            kind_raw,
            kind,
            flags,
            offset,
            length,
            sha256,
        })
    }

    /// Returns the byte range of this section within the pack buffer.
    pub fn byte_range(&self) -> Result<std::ops::Range<usize>, PackError> {
        let start = usize::try_from(self.offset)
            .map_err(|_| PackError::Bounds("section offset exceeds usize".to_owned()))?;
        let len = usize::try_from(self.length)
            .map_err(|_| PackError::Bounds("section length exceeds usize".to_owned()))?;
        let end = start
            .checked_add(len)
            .ok_or_else(|| PackError::Bounds("section end exceeds usize".to_owned()))?;
        Ok(start..end)
    }
}

/// Single inverted-index posting stored as three varints in `POSTINGS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Posting {
    /// Zero-based entry index into `ENTRIES`.
    pub entry_idx: u32,
    /// Secondary index (form row index for forms/runes, sense index for glosses, or `LEMMA_POSTING_SLOT`).
    pub secondary: u32,
    /// Index-specific posting flags (bit 0 indicates first sense for gloss postings; origin code for form/rune postings).
    pub flags: u32,
}

/// Encodes a `u32` using unsigned LEB128 varint encoding.
pub fn encode_varint_u32(mut value: u32, out: &mut Vec<u8>) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
}

/// Decodes an unsigned LEB128 `u32` varint starting at `*cursor`.
pub fn decode_varint_u32(bytes: &[u8], cursor: &mut usize) -> Result<u32, PackError> {
    let mut result: u32 = 0;
    let mut shift: u32 = 0;
    for _ in 0..5 {
        let byte = *bytes
            .get(*cursor)
            .ok_or_else(|| PackError::Archive("unexpected end of postings varint".to_owned()))?;
        *cursor += 1;
        let low = u32::from(byte & 0x7f);
        if shift == 28 && (byte & 0x7f) > 0x0f {
            return Err(PackError::Archive("varint u32 overflow".to_owned()));
        }
        if shift > 0 && byte == 0 {
            return Err(PackError::Archive(
                "non-canonical overlong varint".to_owned(),
            ));
        }
        result |= low << shift;
        if byte & 0x80 == 0 {
            return Ok(result);
        }
        shift += 7;
    }
    Err(PackError::Archive("varint exceeded 5 bytes".to_owned()))
}

/// Encodes an offset-indexed array of byte blobs (`count`, `offsets[count + 1]`, `data`).
pub fn encode_indexed_blobs(blobs: &[Vec<u8>]) -> Result<Vec<u8>, PackError> {
    let count = u32::try_from(blobs.len())
        .map_err(|_| PackError::Bounds("indexed blob count exceeds u32".to_owned()))?;
    let total_data: usize = blobs.iter().map(Vec::len).sum();
    let header_len = 4 + (blobs.len() + 1) * 4;
    let mut out = Vec::with_capacity(header_len + total_data);
    out.extend_from_slice(&count.to_le_bytes());

    let mut offset: u32 = 0;
    out.extend_from_slice(&offset.to_le_bytes());
    for blob in blobs {
        let len = u32::try_from(blob.len())
            .map_err(|_| PackError::Bounds("blob length exceeds u32".to_owned()))?;
        offset = offset
            .checked_add(len)
            .ok_or_else(|| PackError::Bounds("indexed blob section exceeds u32".to_owned()))?;
        out.extend_from_slice(&offset.to_le_bytes());
    }
    for blob in blobs {
        out.extend_from_slice(blob);
    }
    Ok(out)
}

/// Pads `len` up to the next multiple of [`SECTION_ALIGNMENT`] (16 bytes).
pub const fn align_up_16(len: usize) -> usize {
    (len + (SECTION_ALIGNMENT - 1)) & !(SECTION_ALIGNMENT - 1)
}

/// Folds a headword or inflected form for accent-, asterisk-, and digraph-tolerant matching.
///
/// Follows the Lexicon specification: NFD decomposition, removal of combining
/// marks, subscript digits, `*` and `-`, lowercasing, and mapping `þ -> th`,
/// `ð -> d`, `ƕ -> hw`, `æ -> ae`, `ǫ -> o`.
pub fn fold_term(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.nfd() {
        if is_combining_mark(ch) || matches!(ch, '₀'..='₉' | '*' | '-') {
            continue;
        }
        for lower in ch.to_lowercase() {
            match lower {
                'þ' => out.push_str("th"),
                'ð' => out.push('d'),
                'ƕ' => out.push_str("hw"),
                'æ' => out.push_str("ae"),
                'ǫ' => out.push('o'),
                other => out.push(other),
            }
        }
    }
    out
}
