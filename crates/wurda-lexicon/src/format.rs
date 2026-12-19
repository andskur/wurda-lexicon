//! Binary container layout, section headers, varint postings, and term folding.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::error::PackError;

/// Eight-byte magic prefix for every Wurda lexicon pack (`WURDAPK\0`).
pub const PACK_MAGIC: [u8; 8] = *b"WURDAPK\0";

/// Current pack format major version supported by this crate.
pub const FORMAT_MAJOR: u16 = 1;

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

/// Known section kinds in format major version 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u32)]
pub enum SectionKind {
    /// Postcard-encoded pack metadata (`PackMeta`).
    Meta = 1,
    /// Deduplicated UTF-8 string table (`STRINGS`).
    Strings = 2,
    /// Offset-indexed `rkyv` entry records (`ENTRIES`).
    Entries = 3,
    /// Offset-indexed `rkyv` form lists (`FORMS`).
    Forms = 4,
    /// Shared LEB128 varint posting lists (`POSTINGS`).
    Postings = 5,
    /// FST map from stable entry ID to zero-based entry number (`FST_ID`).
    FstId = 6,
    /// FST map from folded lemma to posting offset (`FST_LEMMA`).
    FstLemma = 7,
    /// FST map from folded form to posting offset (`FST_FORM`).
    FstForm = 8,
    /// FST map from lowercased gloss word to posting offset (`FST_GLOSS`).
    FstGloss = 9,
    /// FST map from rune key to posting offset (`FST_RUNEKEY`).
    FstRunekey = 10,
    /// `rkyv` index of name element entry numbers by compounding position (`NAMES`).
    Names = 11,
    /// Offset-indexed `rkyv` etymology and descendant trees (`ETYM`).
    Etym = 12,
    /// `rkyv` sorted table of redirected and retired entry IDs (`REDIRECTS`).
    Redirects = 13,
}

impl SectionKind {
    /// All known section kinds in canonical directory order.
    pub const ALL: [Self; 13] = [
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
            _ => None,
        }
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
    /// Header flags (must be zero in format major 1).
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
                "non-zero header flags in format major 1".to_owned(),
            ));
        }
        let section_count = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        if bytes[20..32].iter().any(|&b| b != 0) {
            return Err(PackError::Bounds(
                "non-zero reserved header bytes in format major 1".to_owned(),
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
    /// Section flags (must be zero in format major 1).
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
        if kind.is_some() && flags != 0 {
            return Err(PackError::Bounds(format!(
                "non-zero flags on section {kind_raw} in format major 1"
            )));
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

/// Appends a posting list (`count`, followed by `(entry_idx, secondary, flags)` triples) to `out`.
pub fn encode_postings(postings: &[Posting], out: &mut Vec<u8>) -> Result<(), PackError> {
    let count = u32::try_from(postings.len())
        .map_err(|_| PackError::Bounds("posting list length exceeds u32".to_owned()))?;
    encode_varint_u32(count, out);
    for p in postings {
        encode_varint_u32(p.entry_idx, out);
        encode_varint_u32(p.secondary, out);
        encode_varint_u32(p.flags, out);
    }
    Ok(())
}

/// Decodes a single posting list from `POSTINGS` starting at `offset`.
pub fn decode_postings(bytes: &[u8], offset: usize) -> Result<Vec<Posting>, PackError> {
    let mut cursor = offset;
    let count = decode_varint_u32(bytes, &mut cursor)? as usize;
    let remaining = bytes.len().saturating_sub(cursor);
    if count.saturating_mul(3) > remaining {
        return Err(PackError::Archive(
            "posting list count exceeds remaining section bytes".to_owned(),
        ));
    }
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let entry_idx = decode_varint_u32(bytes, &mut cursor)?;
        let secondary = decode_varint_u32(bytes, &mut cursor)?;
        let flags = decode_varint_u32(bytes, &mut cursor)?;
        out.push(Posting {
            entry_idx,
            secondary,
            flags,
        });
    }
    Ok(out)
}

/// Validates that the entire `POSTINGS` section is a well-formed sequence of varint lists.
pub fn validate_postings_section(bytes: &[u8], entry_count: u32) -> Result<(), PackError> {
    let mut cursor = 0;
    while cursor < bytes.len() {
        let count = decode_varint_u32(bytes, &mut cursor)? as usize;
        for _ in 0..count {
            let entry_idx = decode_varint_u32(bytes, &mut cursor)?;
            if entry_idx >= entry_count {
                return Err(PackError::Archive(
                    "posting entry index out of range".to_owned(),
                ));
            }
            let _ = decode_varint_u32(bytes, &mut cursor)?;
            let _ = decode_varint_u32(bytes, &mut cursor)?;
        }
    }
    Ok(())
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

fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, PackError> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| PackError::Archive("truncated u32 in indexed section".to_owned()))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Validates an offset-indexed blob section and runs `validate_item` on each entry slice.
pub fn validate_indexed_blobs(
    section: &[u8],
    validate_item: impl Fn(&[u8]) -> Result<(), PackError>,
) -> Result<u32, PackError> {
    let (count, data) = split_indexed_section(section)?;
    let mut prev = 0u32;
    for idx in 0..count {
        let next = read_u32_le(section, 4 + (idx as usize + 1) * 4)?;
        if next < prev || next as usize > data.len() {
            return Err(PackError::Archive(
                "invalid offset in indexed section".to_owned(),
            ));
        }
        validate_item(&data[prev as usize..next as usize])?;
        prev = next;
    }
    if prev as usize != data.len() {
        return Err(PackError::Archive(
            "indexed section trailing bytes after final offset".to_owned(),
        ));
    }
    Ok(count)
}

/// Returns the slice for `index` in an already-validated offset-indexed section.
pub fn indexed_blob_slice(section: &[u8], index: u32) -> Result<&[u8], PackError> {
    let (count, data) = split_indexed_section(section)?;
    if index >= count {
        return Err(PackError::Bounds(
            "indexed blob index out of range".to_owned(),
        ));
    }
    let start = read_u32_le(section, 4 + (index as usize) * 4)? as usize;
    let end = read_u32_le(section, 4 + (index as usize + 1) * 4)? as usize;
    data.get(start..end)
        .ok_or_else(|| PackError::Archive("invalid slice range in indexed section".to_owned()))
}

fn split_indexed_section(section: &[u8]) -> Result<(u32, &[u8]), PackError> {
    let count = read_u32_le(section, 0)?;
    let offsets_count = (count as usize)
        .checked_add(1)
        .ok_or_else(|| PackError::Archive("offset table count overflow".to_owned()))?;
    let offsets_bytes = offsets_count
        .checked_mul(4)
        .ok_or_else(|| PackError::Archive("offset table byte size overflow".to_owned()))?;
    let data_start = 4usize
        .checked_add(offsets_bytes)
        .ok_or_else(|| PackError::Archive("data start overflow".to_owned()))?;
    let data = section
        .get(data_start..)
        .ok_or_else(|| PackError::Archive("truncated indexed section offset table".to_owned()))?;
    let first = read_u32_le(section, 4)?;
    if first != 0 {
        return Err(PackError::Archive(
            "first offset in indexed section must be zero".to_owned(),
        ));
    }
    Ok((count, data))
}

/// Encodes the deduplicated UTF-8 `STRINGS` section.
pub fn encode_string_table(strings: &[String]) -> Result<Vec<u8>, PackError> {
    let blobs: Vec<Vec<u8>> = strings.iter().map(|s| s.as_bytes().to_vec()).collect();
    encode_indexed_blobs(&blobs)
}

/// Validates the `STRINGS` section offsets and UTF-8 boundaries.
pub fn validate_string_table(section: &[u8]) -> Result<u32, PackError> {
    let (count, data) = split_indexed_section(section)?;
    let text = std::str::from_utf8(data)
        .map_err(|_| PackError::Archive("invalid UTF-8 in STRINGS".to_owned()))?;
    let mut prev = 0u32;
    for idx in 0..count {
        let next = read_u32_le(section, 4 + (idx as usize + 1) * 4)?;
        if next < prev || next as usize > text.len() || !text.is_char_boundary(next as usize) {
            return Err(PackError::Archive(
                "invalid UTF-8 boundary in STRINGS offset table".to_owned(),
            ));
        }
        prev = next;
    }
    if prev as usize != text.len() {
        return Err(PackError::Archive(
            "STRINGS section trailing bytes after final offset".to_owned(),
        ));
    }
    Ok(count)
}

/// Looks up a UTF-8 string by index in a validated `STRINGS` section.
pub fn string_table_get(section: &[u8], id: u32) -> Result<&str, PackError> {
    let slice = indexed_blob_slice(section, id)?;
    std::str::from_utf8(slice)
        .map_err(|_| PackError::Archive("invalid UTF-8 in STRINGS entry".to_owned()))
}

/// Pads `len` up to the next multiple of [`SECTION_ALIGNMENT`] (16 bytes).
pub const fn align_up_16(len: usize) -> usize {
    (len + (SECTION_ALIGNMENT - 1)) & !(SECTION_ALIGNMENT - 1)
}

/// Folds a headword or inflected form for accent-, asterisk-, and digraph-tolerant matching.
///
/// Follows the Lexicon specification: NFD decomposition, removal of combining
/// marks, subscript digits, `*` and `-`, lowercasing, and mapping `þ -> th`,
/// `ƕ -> hw`, `æ -> ae`, `ǫ -> o`.
pub fn fold_term(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.nfd() {
        if is_combining_mark(ch) || matches!(ch, '₀'..='₉' | '*' | '-') {
            continue;
        }
        for lower in ch.to_lowercase() {
            match lower {
                'þ' => out.push_str("th"),
                'ƕ' => out.push_str("hw"),
                'æ' => out.push_str("ae"),
                'ǫ' => out.push('o'),
                other => out.push(other),
            }
        }
    }
    out
}
