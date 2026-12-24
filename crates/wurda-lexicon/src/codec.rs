//! Format 2.0 compact LEB128 varint table codecs, chunked tables, and delta postings.

use crate::blocks::SectionReader;
use crate::error::PackError;
use crate::format::{Posting, decode_varint_u32, encode_varint_u32};
pub use crate::model::{EtymNodeId, ReviewId, RuneKeyRef, SourceId};
use crate::model::{
    InscriptionSource, NamesSection, RedirectRecord, RedirectTarget, ReviewRecord, ReviewStatus,
    SourceRef, StringId, WiktionarySource, WorkSource,
};

/// Number of items grouped in each chunk of `STRINGS`.
pub const STRING_CHUNK_STRIDE: u32 = 32;

/// Number of items grouped in each chunk of `ETYM_NODES`.
pub const ETYM_NODE_CHUNK_STRIDE: u32 = 32;

/// Splits a rune key at the first `':'` inclusive for lossless prefix sharing.
pub fn split_rune_key(key: &str) -> (&str, &str) {
    match key.find(':') {
        Some(idx) => (&key[..=idx], &key[idx + 1..]),
        None => ("", key),
    }
}

pub(crate) fn arch_err(msg: impl Into<String>) -> PackError {
    PackError::Archive(msg.into())
}

pub(crate) fn cap_vec<T>(count: u32, rem: usize) -> Vec<T> {
    Vec::with_capacity((count as usize).min(rem))
}

pub(crate) fn push_count(len: usize, out: &mut Vec<u8>) -> Result<(), PackError> {
    let n = u32::try_from(len).map_err(|_| arch_err("list count exceeds u32"))?;
    encode_varint_u32(n, out);
    Ok(())
}

pub(crate) struct SliceReader<'a> {
    pub(crate) bytes: &'a [u8],
    pub(crate) pos: usize,
}

impl<'a> SliceReader<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }
    pub(crate) fn rem(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }
    pub(crate) fn u8(&mut self) -> Result<u8, PackError> {
        let b = *self
            .bytes
            .get(self.pos)
            .ok_or_else(|| arch_err("unexpected end of record"))?;
        self.pos += 1;
        Ok(b)
    }
    pub(crate) fn vu32(&mut self) -> Result<u32, PackError> {
        decode_varint_u32(self.bytes, &mut self.pos)
    }
    pub(crate) fn sid(&mut self) -> Result<StringId, PackError> {
        Ok(StringId(self.vu32()?))
    }
    pub(crate) fn opt_sid(&mut self, present: bool) -> Result<Option<StringId>, PackError> {
        if present {
            Ok(Some(self.sid()?))
        } else {
            Ok(None)
        }
    }
    pub(crate) fn str_utf8(&mut self) -> Result<String, PackError> {
        let len = self.vu32()? as usize;
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| arch_err("string length overflow"))?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or_else(|| arch_err("truncated UTF-8 string"))?;
        let s = std::str::from_utf8(slice).map_err(|_| arch_err("invalid UTF-8 string"))?;
        self.pos = end;
        Ok(s.to_owned())
    }
    pub(crate) fn finish(self) -> Result<(), PackError> {
        if self.pos != self.bytes.len() {
            return Err(arch_err("trailing bytes in record"));
        }
        Ok(())
    }
}

fn status_to_u8(s: ReviewStatus) -> u8 {
    match s {
        ReviewStatus::Imported => 0,
        ReviewStatus::Reviewed => 1,
        ReviewStatus::Verified => 2,
    }
}

fn status_from_u8(v: u8) -> Result<ReviewStatus, PackError> {
    match v {
        0 => Ok(ReviewStatus::Imported),
        1 => Ok(ReviewStatus::Reviewed),
        2 => Ok(ReviewStatus::Verified),
        _ => Err(arch_err("invalid ReviewStatus discriminant")),
    }
}

/// Encodes a chunked blob section (`STRINGS` or `ETYM_NODES`).
pub fn encode_chunked_blobs(items: &[Vec<u8>], stride: u32) -> Result<Vec<u8>, PackError> {
    if stride != STRING_CHUNK_STRIDE {
        return Err(arch_err("chunk stride must equal 32"));
    }
    let count = u32::try_from(items.len())
        .map_err(|_| PackError::Bounds("chunk item count overflow".into()))?;
    let chunk_count = count.div_ceil(stride);
    let mut offsets: Vec<u32> = Vec::with_capacity(chunk_count as usize + 1);
    offsets.push(0);
    let mut data = Vec::new();
    for chunk in items.chunks(stride as usize) {
        for item in chunk {
            push_count(item.len(), &mut data)?;
            data.extend_from_slice(item);
        }
        let end = u32::try_from(data.len())
            .map_err(|_| PackError::Bounds("chunked section exceeds u32".into()))?;
        offsets.push(end);
    }
    let mut out = Vec::with_capacity(8 + offsets.len() * 4 + data.len());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&stride.to_le_bytes());
    for off in offsets {
        out.extend_from_slice(&off.to_le_bytes());
    }
    out.extend_from_slice(&data);
    Ok(out)
}

fn chunk_header(
    reader: &SectionReader<'_>,
    expected_stride: u32,
) -> Result<(u32, usize), PackError> {
    if reader.uncompressed_len() < 12 {
        return Err(arch_err("truncated chunked section header"));
    }
    let count = reader.read_u32_le(0)?;
    let stride = reader.read_u32_le(4)?;
    if stride != expected_stride || stride == 0 {
        return Err(arch_err("invalid chunk stride"));
    }
    let chunk_count = count.div_ceil(stride) as usize;
    let offsets_bytes = chunk_count
        .checked_add(1)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| arch_err("chunk offset table overflow"))?;
    let data_start = 8usize
        .checked_add(offsets_bytes)
        .ok_or_else(|| arch_err("chunk data start overflow"))?;
    if data_start > reader.uncompressed_len() {
        return Err(arch_err("truncated chunk offset table"));
    }
    if reader.read_u32_le(8)? != 0 {
        return Err(arch_err("first chunk offset must be zero"));
    }
    let last_off = reader.read_u32_le(8 + chunk_count * 4)? as usize;
    if last_off != reader.uncompressed_len() - data_start {
        return Err(arch_err("trailing bytes in chunked section"));
    }
    Ok((count, data_start))
}

/// Reads and validates a chunked section header and offset table into memory.
pub fn read_chunked_offsets(
    reader: &SectionReader<'_>,
    expected_stride: u32,
    max_bytes: usize,
) -> Result<(u32, usize, Vec<u32>), PackError> {
    if reader.uncompressed_len() < 12 {
        return Err(arch_err("truncated chunked section header"));
    }
    let count = reader.read_u32_le(0)?;
    let stride = reader.read_u32_le(4)?;
    if stride != expected_stride || stride == 0 {
        return Err(arch_err("invalid chunk stride"));
    }
    if count as usize > max_bytes {
        return Err(arch_err("chunked item count exceeds pack size"));
    }
    let chunk_count = count.div_ceil(stride) as usize;
    let offsets_count = chunk_count
        .checked_add(1)
        .ok_or_else(|| arch_err("chunk offset table overflow"))?;
    let offsets_bytes = offsets_count
        .checked_mul(4)
        .ok_or_else(|| arch_err("chunk offset table overflow"))?;
    if offsets_bytes > max_bytes {
        return Err(arch_err("chunk offset table exceeds pack size"));
    }
    let data_start = 8usize
        .checked_add(offsets_bytes)
        .ok_or_else(|| arch_err("chunk data start overflow"))?;
    if data_start > reader.uncompressed_len() {
        return Err(arch_err("truncated chunk offset table"));
    }
    let data_len = reader.uncompressed_len() - data_start;
    if data_len < count as usize {
        return Err(arch_err("chunked section payload shorter than item count"));
    }
    let raw = reader.read_range(8, data_start)?;
    let mut offsets = Vec::with_capacity(offsets_count);
    for chunk in raw.as_chunks::<4>().0 {
        offsets.push(u32::from_le_bytes(*chunk));
    }
    if offsets[0] != 0 {
        return Err(arch_err("first chunk offset must be zero"));
    }
    for pair in offsets.windows(2) {
        if pair[1] < pair[0] {
            return Err(arch_err("chunk offsets must be monotonic"));
        }
    }
    if offsets[chunk_count] as usize != data_len {
        return Err(arch_err("trailing bytes in chunked section"));
    }
    Ok((count, data_start, offsets))
}

/// Reads a single item payload from a chunked section using pre-loaded offsets.
pub fn read_chunked_item_with_offsets(
    reader: &SectionReader<'_>,
    count: u32,
    expected_stride: u32,
    data_start: usize,
    offsets: &[u32],
    index: u32,
) -> Result<Vec<u8>, PackError> {
    if index >= count {
        return Err(arch_err("chunked item index out of range"));
    }
    let chunk_idx = (index / expected_stride) as usize;
    let in_chunk = (index % expected_stride) as usize;
    let rel_start = *offsets
        .get(chunk_idx)
        .ok_or_else(|| arch_err("chunk offset index out of range"))? as usize;
    let rel_end = *offsets
        .get(chunk_idx + 1)
        .ok_or_else(|| arch_err("chunk offset index out of range"))? as usize;
    let chunk_start = data_start
        .checked_add(rel_start)
        .ok_or_else(|| arch_err("chunk start overflow"))?;
    let chunk_end = data_start
        .checked_add(rel_end)
        .ok_or_else(|| arch_err("chunk end overflow"))?;
    if rel_end < rel_start || chunk_end > reader.uncompressed_len() {
        return Err(arch_err("invalid chunk offset range"));
    }
    let chunk = reader.read_range(chunk_start, chunk_end)?;
    let mut r = SliceReader::new(&chunk);
    let expected_items = (count - chunk_idx as u32 * expected_stride).min(expected_stride) as usize;
    let mut found = None;
    for i in 0..expected_items {
        let len = r.vu32()? as usize;
        let end = r
            .pos
            .checked_add(len)
            .ok_or_else(|| arch_err("chunk item length overflow"))?;
        let slice = r
            .bytes
            .get(r.pos..end)
            .ok_or_else(|| arch_err("truncated chunk item"))?;
        r.pos = end;
        if i == in_chunk {
            found = Some(slice.to_vec());
        }
    }
    r.finish()?;
    found.ok_or_else(|| arch_err("missing item inside chunk"))
}

/// Validates and parses the header of a chunked section, returning `(count, data_start)`.
pub fn read_chunked_header(
    reader: &SectionReader<'_>,
    expected_stride: u32,
) -> Result<(u32, usize), PackError> {
    chunk_header(reader, expected_stride)
}

/// Reads the item count from a chunked section header.
pub fn read_chunked_count(
    reader: &SectionReader<'_>,
    expected_stride: u32,
) -> Result<u32, PackError> {
    Ok(chunk_header(reader, expected_stride)?.0)
}

/// Reads a single item payload from a chunked section using a pre-validated header.
pub fn read_chunked_item_with_header(
    reader: &SectionReader<'_>,
    count: u32,
    expected_stride: u32,
    data_start: usize,
    index: u32,
) -> Result<Vec<u8>, PackError> {
    if index >= count {
        return Err(arch_err("chunked item index out of range"));
    }
    let chunk_idx = (index / expected_stride) as usize;
    let in_chunk = (index % expected_stride) as usize;
    let rel_start = reader.read_u32_le(8 + chunk_idx * 4)? as usize;
    let rel_end = reader.read_u32_le(8 + (chunk_idx + 1) * 4)? as usize;
    let chunk_start = data_start
        .checked_add(rel_start)
        .ok_or_else(|| arch_err("chunk start overflow"))?;
    let chunk_end = data_start
        .checked_add(rel_end)
        .ok_or_else(|| arch_err("chunk end overflow"))?;
    if rel_end < rel_start || chunk_end > reader.uncompressed_len() {
        return Err(arch_err("invalid chunk offset range"));
    }
    let chunk = reader.read_range(chunk_start, chunk_end)?;
    let mut r = SliceReader::new(&chunk);
    let expected_items = (count - chunk_idx as u32 * expected_stride).min(expected_stride) as usize;
    let mut found = None;
    for i in 0..expected_items {
        let len = r.vu32()? as usize;
        let end = r
            .pos
            .checked_add(len)
            .ok_or_else(|| arch_err("chunk item length overflow"))?;
        let slice = r
            .bytes
            .get(r.pos..end)
            .ok_or_else(|| arch_err("truncated chunk item"))?;
        r.pos = end;
        if i == in_chunk {
            found = Some(slice.to_vec());
        }
    }
    r.finish()?;
    found.ok_or_else(|| arch_err("missing item inside chunk"))
}

/// Reads a single item payload from a chunked section.
pub fn read_chunked_item(
    reader: &SectionReader<'_>,
    expected_stride: u32,
    index: u32,
) -> Result<Vec<u8>, PackError> {
    let (count, data_start) = chunk_header(reader, expected_stride)?;
    read_chunked_item_with_header(reader, count, expected_stride, data_start, index)
}

/// Validates every chunk and item inside a chunked section.
pub fn validate_chunked_section(
    reader: &SectionReader<'_>,
    expected_stride: u32,
    mut validate_item: impl FnMut(u32, &[u8]) -> Result<(), PackError>,
) -> Result<u32, PackError> {
    let (count, data_start) = chunk_header(reader, expected_stride)?;
    let data_len = reader.uncompressed_len() - data_start;
    let chunk_count = count.div_ceil(expected_stride) as usize;
    let mut prev = reader.read_u32_le(8)? as usize;
    if prev != 0 {
        return Err(arch_err("first chunk offset must be zero"));
    }
    let mut item_id = 0u32;
    for c in 0..chunk_count {
        let next = reader.read_u32_le(8 + (c + 1) * 4)? as usize;
        if next < prev || next > data_len {
            return Err(arch_err("invalid chunk offset"));
        }
        let chunk = reader.read_range(data_start + prev, data_start + next)?;
        let mut r = SliceReader::new(&chunk);
        let n = (count - item_id).min(expected_stride);
        for _ in 0..n {
            let len = r.vu32()? as usize;
            let end = r
                .pos
                .checked_add(len)
                .ok_or_else(|| arch_err("chunk item length overflow"))?;
            let slice = r
                .bytes
                .get(r.pos..end)
                .ok_or_else(|| arch_err("truncated chunk item"))?;
            r.pos = end;
            validate_item(item_id, slice)?;
            item_id += 1;
        }
        r.finish()?;
        prev = next;
    }
    if prev != data_len {
        return Err(arch_err("trailing bytes in chunked section"));
    }
    Ok(count)
}

fn indexed_header(reader: &SectionReader<'_>) -> Result<(u32, usize), PackError> {
    if reader.uncompressed_len() < 8 {
        return Err(arch_err("truncated indexed section header"));
    }
    let count = reader.read_u32_le(0)?;
    let offsets_bytes = (count as usize)
        .checked_add(1)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| arch_err("indexed offset table overflow"))?;
    let data_start = 4usize
        .checked_add(offsets_bytes)
        .ok_or_else(|| arch_err("indexed data start overflow"))?;
    if data_start > reader.uncompressed_len() {
        return Err(arch_err("truncated indexed offset table"));
    }
    if reader.read_u32_le(4)? != 0 {
        return Err(arch_err("first indexed offset must be zero"));
    }
    let last_off = reader.read_u32_le(4 + count as usize * 4)? as usize;
    if last_off != reader.uncompressed_len() - data_start {
        return Err(arch_err("trailing bytes in indexed section"));
    }
    Ok((count, data_start))
}

/// Reads and validates an offset-indexed section header and offset table into memory.
pub fn read_indexed_offsets(
    reader: &SectionReader<'_>,
    max_bytes: usize,
) -> Result<(u32, usize, Vec<u32>), PackError> {
    if reader.uncompressed_len() < 8 {
        return Err(arch_err("truncated indexed section header"));
    }
    let count = reader.read_u32_le(0)?;
    if count as usize > max_bytes {
        return Err(arch_err("indexed item count exceeds pack size"));
    }
    let offsets_count = (count as usize)
        .checked_add(1)
        .ok_or_else(|| arch_err("indexed offset table overflow"))?;
    let offsets_bytes = offsets_count
        .checked_mul(4)
        .ok_or_else(|| arch_err("indexed offset table overflow"))?;
    if offsets_bytes > max_bytes {
        return Err(arch_err("indexed offset table exceeds pack size"));
    }
    let data_start = 4usize
        .checked_add(offsets_bytes)
        .ok_or_else(|| arch_err("indexed data start overflow"))?;
    if data_start > reader.uncompressed_len() {
        return Err(arch_err("truncated indexed offset table"));
    }
    let data_len = reader.uncompressed_len() - data_start;
    if data_len < count as usize {
        return Err(arch_err("indexed section payload shorter than item count"));
    }
    let raw = reader.read_range(4, data_start)?;
    let mut offsets = Vec::with_capacity(offsets_count);
    for chunk in raw.as_chunks::<4>().0 {
        offsets.push(u32::from_le_bytes(*chunk));
    }
    if offsets[0] != 0 {
        return Err(arch_err("first indexed offset must be zero"));
    }
    for pair in offsets.windows(2) {
        if pair[1] < pair[0] {
            return Err(arch_err("indexed offsets must be monotonic"));
        }
    }
    if offsets[count as usize] as usize != data_len {
        return Err(arch_err("trailing bytes in indexed section"));
    }
    Ok((count, data_start, offsets))
}

/// Reads a single blob from an offset-indexed section using pre-loaded offsets.
pub fn read_indexed_item_with_offsets(
    reader: &SectionReader<'_>,
    count: u32,
    data_start: usize,
    offsets: &[u32],
    index: u32,
) -> Result<Vec<u8>, PackError> {
    if index >= count {
        return Err(arch_err("indexed item index out of range"));
    }
    let rel_start = *offsets
        .get(index as usize)
        .ok_or_else(|| arch_err("indexed offset out of range"))? as usize;
    let rel_end = *offsets
        .get(index as usize + 1)
        .ok_or_else(|| arch_err("indexed offset out of range"))? as usize;
    let start = data_start
        .checked_add(rel_start)
        .ok_or_else(|| arch_err("indexed item start overflow"))?;
    let end = data_start
        .checked_add(rel_end)
        .ok_or_else(|| arch_err("indexed item end overflow"))?;
    if rel_end < rel_start || end > reader.uncompressed_len() {
        return Err(arch_err("invalid indexed item offset"));
    }
    reader.read_range(start, end)
}

/// Validates and parses an offset-indexed section header, returning `(count, data_start)`.
pub fn read_indexed_header(reader: &SectionReader<'_>) -> Result<(u32, usize), PackError> {
    indexed_header(reader)
}

/// Reads the item count from an offset-indexed section header.
pub fn read_indexed_count(reader: &SectionReader<'_>) -> Result<u32, PackError> {
    Ok(indexed_header(reader)?.0)
}

/// Reads a single blob from an offset-indexed section using a pre-validated header.
pub fn read_indexed_item_with_header(
    reader: &SectionReader<'_>,
    count: u32,
    data_start: usize,
    index: u32,
) -> Result<Vec<u8>, PackError> {
    if index >= count {
        return Err(arch_err("indexed item index out of range"));
    }
    let rel_start = reader.read_u32_le(4 + index as usize * 4)? as usize;
    let rel_end = reader.read_u32_le(4 + (index as usize + 1) * 4)? as usize;
    let start = data_start
        .checked_add(rel_start)
        .ok_or_else(|| arch_err("indexed item start overflow"))?;
    let end = data_start
        .checked_add(rel_end)
        .ok_or_else(|| arch_err("indexed item end overflow"))?;
    if rel_end < rel_start || end > reader.uncompressed_len() {
        return Err(arch_err("invalid indexed item offset"));
    }
    reader.read_range(start, end)
}

/// Reads a single blob from an offset-indexed section.
pub fn read_indexed_item(reader: &SectionReader<'_>, index: u32) -> Result<Vec<u8>, PackError> {
    let (count, data_start) = indexed_header(reader)?;
    read_indexed_item_with_header(reader, count, data_start, index)
}

/// Validates every offset and blob inside an offset-indexed section.
pub fn validate_indexed_section(
    reader: &SectionReader<'_>,
    mut validate_item: impl FnMut(u32, &[u8]) -> Result<(), PackError>,
) -> Result<u32, PackError> {
    let (count, data_start) = indexed_header(reader)?;
    let data_len = reader.uncompressed_len() - data_start;
    let mut prev = reader.read_u32_le(4)? as usize;
    if prev != 0 {
        return Err(arch_err("first indexed offset must be zero"));
    }
    for i in 0..count {
        let next = reader.read_u32_le(4 + (i as usize + 1) * 4)? as usize;
        if next < prev || next > data_len {
            return Err(arch_err("invalid offset in indexed section"));
        }
        let blob = reader.read_range(data_start + prev, data_start + next)?;
        validate_item(i, &blob)?;
        prev = next;
    }
    if prev != data_len {
        return Err(arch_err("trailing bytes in indexed section"));
    }
    Ok(count)
}

/// Encodes the raw `REVIEWS` section.
pub fn encode_reviews_section(reviews: &[ReviewRecord]) -> Result<Vec<u8>, PackError> {
    let mut out = Vec::new();
    push_count(reviews.len(), &mut out)?;
    for r in reviews {
        let flags = status_to_u8(r.status)
            | (u8::from(r.by.is_some()) << 2)
            | (u8::from(r.date.is_some()) << 3);
        out.push(flags);
        if let Some(by) = r.by {
            encode_varint_u32(by.0, &mut out);
        }
        if let Some(date) = r.date {
            encode_varint_u32(date.0, &mut out);
        }
    }
    Ok(out)
}

/// Decodes and validates the raw `REVIEWS` section.
pub fn decode_reviews_section(bytes: &[u8]) -> Result<Vec<ReviewRecord>, PackError> {
    let mut r = SliceReader::new(bytes);
    let count = r.vu32()?;
    let mut out = cap_vec(count, r.rem());
    for _ in 0..count {
        let flags = r.u8()?;
        if flags & 0xf0 != 0 {
            return Err(arch_err("reserved flag bits set in REVIEWS record"));
        }
        out.push(ReviewRecord {
            status: status_from_u8(flags & 0x03)?,
            by: r.opt_sid(flags & 0x04 != 0)?,
            date: r.opt_sid(flags & 0x08 != 0)?,
        });
    }
    r.finish()?;
    Ok(out)
}

/// Encodes a single `SOURCES` record.
pub fn encode_source_record(src: &SourceRef) -> Vec<u8> {
    let mut out = Vec::new();
    match *src {
        SourceRef::Wiktionary(w) => {
            out.push(0);
            encode_varint_u32(w.page.0, &mut out);
            encode_varint_u32(w.url.0, &mut out);
            encode_varint_u32(w.dump_date.0, &mut out);
        }
        SourceRef::Work(w) => {
            out.push(1);
            encode_varint_u32(w.work.0, &mut out);
            encode_varint_u32(w.locator.0, &mut out);
        }
        SourceRef::Inscription(i) => {
            out.push(2);
            encode_varint_u32(i.inscription.0, &mut out);
        }
    }
    out
}

/// Decodes a single `SOURCES` record.
pub fn decode_source_record(bytes: &[u8]) -> Result<SourceRef, PackError> {
    let mut r = SliceReader::new(bytes);
    let src = match r.u8()? {
        0 => SourceRef::Wiktionary(WiktionarySource {
            page: r.sid()?,
            url: r.sid()?,
            dump_date: r.sid()?,
        }),
        1 => SourceRef::Work(WorkSource {
            work: r.sid()?,
            locator: r.sid()?,
        }),
        2 => SourceRef::Inscription(InscriptionSource {
            inscription: r.sid()?,
        }),
        _ => return Err(arch_err("invalid source kind discriminant")),
    };
    r.finish()?;
    Ok(src)
}

/// Appends a delta-encoded posting list (sorted by `entry_idx`) to `out`.
pub fn encode_delta_postings(postings: &[Posting], out: &mut Vec<u8>) -> Result<(), PackError> {
    push_count(postings.len(), out)?;
    let mut prev = 0u32;
    for (i, p) in postings.iter().enumerate() {
        let delta = if i == 0 {
            p.entry_idx
        } else {
            p.entry_idx
                .checked_sub(prev)
                .ok_or_else(|| arch_err("posting list entry indices must be non-decreasing"))?
        };
        encode_varint_u32(delta, out);
        encode_varint_u32(p.secondary, out);
        encode_varint_u32(p.flags, out);
        prev = p.entry_idx;
    }
    Ok(())
}

/// Decodes one delta-encoded posting list starting at logical `offset` in `POSTINGS`.
pub fn decode_delta_postings_at(
    reader: &SectionReader<'_>,
    offset: usize,
    entry_count: u32,
) -> Result<Vec<Posting>, PackError> {
    let mut cursor = reader.cursor(offset)?;
    let count = cursor.read_varint_u32()?;
    let rem = reader.uncompressed_len().saturating_sub(cursor.position());
    let mut out = cap_vec(count, rem / 3);
    let mut acc = 0u32;
    for i in 0..count {
        let delta = cursor.read_varint_u32()?;
        let entry_idx = if i == 0 {
            delta
        } else {
            acc.checked_add(delta)
                .ok_or_else(|| arch_err("posting entry_idx delta overflow"))?
        };
        if entry_idx >= entry_count {
            return Err(arch_err("posting entry_idx out of range"));
        }
        let secondary = cursor.read_varint_u32()?;
        let flags = cursor.read_varint_u32()?;
        out.push(Posting {
            entry_idx,
            secondary,
            flags,
        });
        acc = entry_idx;
    }
    Ok(out)
}

/// Validates the entire `POSTINGS` section as consecutive delta-encoded posting lists.
pub fn validate_delta_postings_section(
    reader: &SectionReader<'_>,
    entry_count: u32,
) -> Result<(), PackError> {
    let mut cursor = reader.cursor(0)?;
    while !cursor.is_eof() {
        let count = cursor.read_varint_u32()?;
        let mut acc = 0u32;
        for i in 0..count {
            let delta = cursor.read_varint_u32()?;
            let entry_idx = if i == 0 {
                delta
            } else {
                acc.checked_add(delta)
                    .ok_or_else(|| arch_err("posting entry_idx delta overflow"))?
            };
            if entry_idx >= entry_count {
                return Err(arch_err("posting entry_idx out of range"));
            }
            let _ = cursor.read_varint_u32()?;
            let _ = cursor.read_varint_u32()?;
            acc = entry_idx;
        }
    }
    Ok(())
}

fn encode_delta_u32_list(vals: &[u32], out: &mut Vec<u8>) -> Result<(), PackError> {
    push_count(vals.len(), out)?;
    let mut prev = 0u32;
    for (i, &v) in vals.iter().enumerate() {
        let d = if i == 0 {
            v
        } else {
            if v <= prev {
                return Err(arch_err("NAMES delta list must be strictly increasing"));
            }
            v - prev
        };
        encode_varint_u32(d, out);
        prev = v;
    }
    Ok(())
}

fn decode_delta_u32_list(r: &mut SliceReader<'_>, limit: u32) -> Result<Vec<u32>, PackError> {
    let count = r.vu32()?;
    let mut out = cap_vec(count, r.rem());
    let mut acc = 0u32;
    for i in 0..count {
        let d = r.vu32()?;
        let v = if i == 0 {
            d
        } else {
            if d == 0 {
                return Err(arch_err("NAMES delta list must not contain duplicates"));
            }
            acc.checked_add(d)
                .ok_or_else(|| arch_err("delta list overflow"))?
        };
        if v >= limit {
            return Err(arch_err("NAMES entry index out of range"));
        }
        out.push(v);
        acc = v;
    }
    Ok(out)
}

/// Encodes the raw `NAMES` section with delta-encoded entry index lists.
pub fn encode_names_section(names: &NamesSection) -> Result<Vec<u8>, PackError> {
    let mut out = Vec::new();
    encode_delta_u32_list(&names.first_position, &mut out)?;
    encode_delta_u32_list(&names.second_position, &mut out)?;
    Ok(out)
}

/// Decodes and validates the raw `NAMES` section.
pub fn decode_names_section(bytes: &[u8], entry_count: u32) -> Result<NamesSection, PackError> {
    let mut r = SliceReader::new(bytes);
    let first_position = decode_delta_u32_list(&mut r, entry_count)?;
    let second_position = decode_delta_u32_list(&mut r, entry_count)?;
    r.finish()?;
    Ok(NamesSection {
        first_position,
        second_position,
    })
}

/// Encodes the raw sorted `REDIRECTS` section with inline UTF-8 IDs.
pub fn encode_redirects_section(records: &[RedirectRecord]) -> Result<Vec<u8>, PackError> {
    let mut out = Vec::new();
    push_count(records.len(), &mut out)?;
    for (i, rec) in records.iter().enumerate() {
        if i > 0 && records[i - 1].old_id >= rec.old_id {
            return Err(arch_err("REDIRECTS must be strictly sorted by old_id"));
        }
        push_count(rec.old_id.len(), &mut out)?;
        out.extend_from_slice(rec.old_id.as_bytes());
        match &rec.target {
            RedirectTarget::Retired => out.push(0),
            RedirectTarget::Redirect(to) => {
                out.push(1);
                push_count(to.len(), &mut out)?;
                out.extend_from_slice(to.as_bytes());
            }
        }
    }
    Ok(out)
}

/// Decodes and validates the raw sorted `REDIRECTS` section.
pub fn decode_redirects_section(bytes: &[u8]) -> Result<Vec<RedirectRecord>, PackError> {
    let mut r = SliceReader::new(bytes);
    let count = r.vu32()?;
    let mut out = cap_vec(count, r.rem() / 2);
    let mut prev: Option<String> = None;
    for _ in 0..count {
        let old_id = r.str_utf8()?;
        if let Some(p) = &prev
            && p >= &old_id
        {
            return Err(arch_err("REDIRECTS section is not strictly sorted"));
        }
        let target = match r.u8()? {
            0 => RedirectTarget::Retired,
            1 => RedirectTarget::Redirect(r.str_utf8()?),
            _ => return Err(arch_err("invalid redirect target tag")),
        };
        prev = Some(old_id.clone());
        out.push(RedirectRecord { old_id, target });
    }
    r.finish()?;
    Ok(out)
}

/// Encodes the sparse optional `DESCENDANT_ROMANS` section (section 18).
///
/// Entries must be sorted strictly ascending by `EtymNodeId`.
pub fn encode_descendant_romans_section(entries: &[(u32, StringId)]) -> Result<Vec<u8>, PackError> {
    let mut out = Vec::new();
    push_count(entries.len(), &mut out)?;
    let mut prev: Option<u32> = None;
    for &(node_id, sid) in entries {
        let delta = match prev {
            None => node_id,
            Some(p) => {
                if node_id <= p {
                    return Err(arch_err(
                        "DESCENDANT_ROMANS node IDs must be strictly ascending",
                    ));
                }
                node_id - p - 1
            }
        };
        encode_varint_u32(delta, &mut out);
        encode_varint_u32(sid.0, &mut out);
        prev = Some(node_id);
    }
    Ok(out)
}

/// Decodes and validates the sparse optional `DESCENDANT_ROMANS` section (section 18).
pub fn decode_descendant_romans_section(
    bytes: &[u8],
    node_count: u32,
    string_count: u32,
) -> Result<Vec<(u32, StringId)>, PackError> {
    let mut r = SliceReader::new(bytes);
    let count = r.vu32()?;
    let mut out = cap_vec(count, r.rem() / 2);
    let mut prev: Option<u32> = None;
    for _ in 0..count {
        let delta = r.vu32()?;
        let node_id = match prev {
            None => delta,
            Some(p) => p
                .checked_add(1)
                .and_then(|v| v.checked_add(delta))
                .ok_or_else(|| arch_err("DESCENDANT_ROMANS node ID overflow"))?,
        };
        if node_id >= node_count {
            return Err(arch_err(format!(
                "DESCENDANT_ROMANS node ID {node_id} out of range ({node_count})"
            )));
        }
        let sid = r.sid()?;
        if sid.0 >= string_count {
            return Err(arch_err(format!(
                "DESCENDANT_ROMANS string ID {} out of range ({string_count})",
                sid.0
            )));
        }
        out.push((node_id, sid));
        prev = Some(node_id);
    }
    r.finish()?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::blocks::{BlockCache, SectionBacking};

    #[test]
    fn split_rune_key_handles_zero_one_and_multiple_colons() {
        assert_eq!(split_rune_key("abc"), ("", "abc"));
        assert_eq!(
            split_rune_key("elder-futhark.early@1:swerd"),
            ("elder-futhark.early@1:", "swerd")
        );
        assert_eq!(split_rune_key("a:b:c"), ("a:", "b:c"));
    }

    #[test]
    fn chunked_stride_32_round_trips_and_validates() {
        let cache = Mutex::new(BlockCache::new());
        for count in [0usize, 1, 31, 32, 33, 65] {
            let items: Vec<Vec<u8>> = (0..count).map(|i| format!("s{i}").into_bytes()).collect();
            let raw = encode_chunked_blobs(&items, STRING_CHUNK_STRIDE).unwrap();
            let backing = SectionBacking::Raw {
                range: 0..raw.len(),
            };
            let reader = SectionReader::new(&raw, 2, &backing, &cache);
            assert_eq!(read_chunked_count(&reader, 32).unwrap() as usize, count);
            for (i, item) in items.iter().enumerate() {
                assert_eq!(read_chunked_item(&reader, 32, i as u32).unwrap(), *item);
            }
            let mut seen = 0u32;
            let got = validate_chunked_section(&reader, 32, |id, bytes| {
                assert_eq!(id, seen);
                assert_eq!(bytes, items[id as usize].as_slice());
                seen += 1;
                Ok(())
            })
            .unwrap();
            assert_eq!(got as usize, count);
        }
    }

    #[test]
    fn reviews_and_sources_round_trip_and_reject_invalid() {
        let revs = vec![
            ReviewRecord {
                status: ReviewStatus::Imported,
                by: None,
                date: None,
            },
            ReviewRecord {
                status: ReviewStatus::Verified,
                by: Some(StringId(1)),
                date: Some(StringId(2)),
            },
        ];
        let rev_bytes = encode_reviews_section(&revs).unwrap();
        assert_eq!(decode_reviews_section(&rev_bytes).unwrap(), revs);
        let mut bad = rev_bytes.clone();
        bad[1] |= 0x80;
        assert!(matches!(
            decode_reviews_section(&bad),
            Err(PackError::Archive(_))
        ));
        // Status 3, overlong varint, and byte-5 varint overflow.
        assert!(matches!(
            decode_reviews_section(&[1, 3]),
            Err(PackError::Archive(_))
        ));
        assert!(matches!(
            decode_reviews_section(&[0x81, 0x00, 0x00]),
            Err(PackError::Archive(_))
        ));
        assert!(matches!(
            decode_reviews_section(&[0x80, 0x80, 0x80, 0x80, 0x10]),
            Err(PackError::Archive(_))
        ));

        for src in [
            SourceRef::Wiktionary(WiktionarySource {
                page: StringId(1),
                url: StringId(2),
                dump_date: StringId(3),
            }),
            SourceRef::Work(WorkSource {
                work: StringId(4),
                locator: StringId(5),
            }),
            SourceRef::Inscription(InscriptionSource {
                inscription: StringId(6),
            }),
        ] {
            let encoded = encode_source_record(&src);
            assert_eq!(decode_source_record(&encoded).unwrap(), src);
            assert!(matches!(
                decode_source_record(&encoded[..encoded.len() - 1]),
                Err(PackError::Archive(_))
            ));
            let mut tr = encoded;
            tr.push(0);
            assert!(matches!(
                decode_source_record(&tr),
                Err(PackError::Archive(_))
            ));
        }
        assert!(matches!(
            decode_source_record(&[2, 0x85, 0x80, 0x00]),
            Err(PackError::Archive(_))
        ));
        assert!(matches!(
            decode_source_record(&[9]),
            Err(PackError::Archive(_))
        ));
    }

    #[test]
    fn postings_names_and_redirects_round_trip_and_reject_invalid() {
        let postings = vec![
            Posting {
                entry_idx: 2,
                secondary: 0,
                flags: 0,
            },
            Posting {
                entry_idx: 2,
                secondary: 1,
                flags: 1,
            },
            Posting {
                entry_idx: 9,
                secondary: u32::MAX,
                flags: 0,
            },
        ];
        let mut pb = Vec::new();
        encode_delta_postings(&postings, &mut pb).unwrap();
        let cache = Mutex::new(BlockCache::new());
        let backing = SectionBacking::Raw { range: 0..pb.len() };
        let reader = SectionReader::new(&pb, 5, &backing, &cache);
        assert_eq!(decode_delta_postings_at(&reader, 0, 10).unwrap(), postings);
        validate_delta_postings_section(&reader, 10).unwrap();
        assert!(matches!(
            decode_delta_postings_at(&reader, 0, 9),
            Err(PackError::Archive(_))
        ));

        let names = NamesSection {
            first_position: vec![1, 4, 9],
            second_position: vec![0, 5],
        };
        let nb = encode_names_section(&names).unwrap();
        assert_eq!(decode_names_section(&nb, 10).unwrap(), names);
        assert!(matches!(
            decode_names_section(&nb, 5),
            Err(PackError::Archive(_))
        ));

        let redirs = vec![
            RedirectRecord {
                old_id: "gem-pro/a-1".into(),
                target: RedirectTarget::Retired,
            },
            RedirectRecord {
                old_id: "gem-pro/b-1".into(),
                target: RedirectTarget::Redirect("gem-pro/c-1".into()),
            },
        ];
        let rb = encode_redirects_section(&redirs).unwrap();
        assert_eq!(decode_redirects_section(&rb).unwrap(), redirs);
        let unsorted = vec![redirs[1].clone(), redirs[0].clone()];
        assert!(matches!(
            encode_redirects_section(&unsorted),
            Err(PackError::Archive(_))
        ));

        // Raw invalid redirect encodings: unsorted, invalid tag, invalid UTF-8, trailing byte.
        let mut raw_unsorted = Vec::new();
        encode_varint_u32(2, &mut raw_unsorted);
        encode_varint_u32(1, &mut raw_unsorted);
        raw_unsorted.extend_from_slice(b"b");
        raw_unsorted.push(0);
        encode_varint_u32(1, &mut raw_unsorted);
        raw_unsorted.extend_from_slice(b"a");
        raw_unsorted.push(0);
        assert!(matches!(
            decode_redirects_section(&raw_unsorted),
            Err(PackError::Archive(_))
        ));
        let mut bad_tag = rb.clone();
        bad_tag[1 + 1 + "gem-pro/a-1".len()] = 9;
        assert!(matches!(
            decode_redirects_section(&bad_tag),
            Err(PackError::Archive(_))
        ));
        let mut bad_utf8 = vec![1, 2, 0xff, 0xfe, 0];
        assert!(matches!(
            decode_redirects_section(&bad_utf8),
            Err(PackError::Archive(_))
        ));
        bad_utf8 = rb;
        bad_utf8.push(0);
        assert!(matches!(
            decode_redirects_section(&bad_utf8),
            Err(PackError::Archive(_))
        ));

        // Delta overflows in POSTINGS and NAMES, plus trailing bytes in NAMES.
        let mut ov_post = Vec::new();
        for v in [2u32, 1, 0, 0, u32::MAX, 0, 0] {
            encode_varint_u32(v, &mut ov_post);
        }
        let ov_backing = SectionBacking::Raw {
            range: 0..ov_post.len(),
        };
        let ov_reader = SectionReader::new(&ov_post, 5, &ov_backing, &cache);
        assert!(matches!(
            decode_delta_postings_at(&ov_reader, 0, u32::MAX),
            Err(PackError::Archive(_))
        ));
        let mut ov_names = Vec::new();
        for v in [2u32, 1, u32::MAX, 0] {
            encode_varint_u32(v, &mut ov_names);
        }
        assert!(matches!(
            decode_names_section(&ov_names, u32::MAX),
            Err(PackError::Archive(_))
        ));
        let mut trail_names = nb;
        trail_names.push(0);
        assert!(matches!(
            decode_names_section(&trail_names, 10),
            Err(PackError::Archive(_))
        ));
        // Duplicate entry index in NAMES rejected on both encode and decode.
        assert!(matches!(
            encode_names_section(&NamesSection {
                first_position: vec![5, 5],
                second_position: vec![],
            }),
            Err(PackError::Archive(_))
        ));
        assert!(matches!(
            decode_names_section(&[2, 5, 0, 0], 10),
            Err(PackError::Archive(_))
        ));
    }

    #[test]
    fn indexed_and_chunked_reject_malformed_headers_and_offsets() {
        let cache = Mutex::new(BlockCache::new());
        let blobs = vec![b"alpha".to_vec(), b"beta".to_vec()];
        let idx_raw = crate::format::encode_indexed_blobs(&blobs).unwrap();
        let idx_backing = SectionBacking::Raw {
            range: 0..idx_raw.len(),
        };
        let idx_reader = SectionReader::new(&idx_raw, 3, &idx_backing, &cache);
        assert_eq!(read_indexed_count(&idx_reader).unwrap(), 2);
        assert_eq!(read_indexed_item(&idx_reader, 0).unwrap(), b"alpha");
        assert_eq!(read_indexed_item(&idx_reader, 1).unwrap(), b"beta");
        let mut seen = 0u32;
        assert_eq!(
            validate_indexed_section(&idx_reader, |i, b| {
                assert_eq!(i, seen);
                assert_eq!(b, blobs[i as usize].as_slice());
                seen += 1;
                Ok(())
            })
            .unwrap(),
            2
        );

        for bad in [
            {
                let mut b = idx_raw.clone();
                b[4..8].copy_from_slice(&1u32.to_le_bytes());
                b
            },
            {
                let mut b = idx_raw.clone();
                b[12..16].copy_from_slice(&2u32.to_le_bytes());
                b
            },
            {
                let mut b = idx_raw.clone();
                b.push(0);
                b
            },
        ] {
            let bk = SectionBacking::Raw {
                range: 0..bad.len(),
            };
            let rd = SectionReader::new(&bad, 3, &bk, &cache);
            assert!(matches!(
                validate_indexed_section(&rd, |_, _| Ok(())),
                Err(PackError::Archive(_))
            ));
        }
        // Negative lazy read_indexed_item paths: non-zero offset[0], index >= count, rel_end < rel_start, past end.
        let mut bad_first = idx_raw.clone();
        bad_first[4..8].copy_from_slice(&1u32.to_le_bytes());
        let bf_bk = SectionBacking::Raw {
            range: 0..bad_first.len(),
        };
        assert!(matches!(
            read_indexed_item(&SectionReader::new(&bad_first, 3, &bf_bk, &cache), 0),
            Err(PackError::Archive(_))
        ));
        assert!(matches!(
            read_indexed_item(&idx_reader, 2),
            Err(PackError::Archive(_))
        ));
        let mut bad_rev = idx_raw.clone();
        bad_rev[8..12].copy_from_slice(&4u32.to_le_bytes());
        bad_rev[12..16].copy_from_slice(&2u32.to_le_bytes());
        let br_bk = SectionBacking::Raw {
            range: 0..bad_rev.len(),
        };
        assert!(matches!(
            read_indexed_item(&SectionReader::new(&bad_rev, 3, &br_bk, &cache), 1),
            Err(PackError::Archive(_))
        ));
        let mut bad_past = idx_raw.clone();
        bad_past[12..16].copy_from_slice(&999u32.to_le_bytes());
        let bp_bk = SectionBacking::Raw {
            range: 0..bad_past.len(),
        };
        assert!(matches!(
            read_indexed_item(&SectionReader::new(&bad_past, 3, &bp_bk, &cache), 1),
            Err(PackError::Archive(_))
        ));

        assert!(matches!(
            encode_chunked_blobs(&blobs, 16),
            Err(PackError::Archive(_))
        ));
        let ch_raw = encode_chunked_blobs(&blobs, 32).unwrap();
        let ch_bk = SectionBacking::Raw {
            range: 0..ch_raw.len(),
        };
        let ch_rd = SectionReader::new(&ch_raw, 2, &ch_bk, &cache);
        assert!(matches!(
            read_chunked_item(&ch_rd, 32, 2),
            Err(PackError::Archive(_))
        ));
        // Extra item inside chunk beyond min(32, remaining).
        let mut extra_item = ch_raw.clone();
        extra_item.extend_from_slice(&[1, b'z']);
        let new_end = (extra_item.len() - 16) as u32;
        extra_item[12..16].copy_from_slice(&new_end.to_le_bytes());
        let ex_bk = SectionBacking::Raw {
            range: 0..extra_item.len(),
        };
        assert!(matches!(
            validate_chunked_section(
                &SectionReader::new(&extra_item, 2, &ex_bk, &cache),
                32,
                |_, _| Ok(())
            ),
            Err(PackError::Archive(_))
        ));
        for bad in [
            {
                let mut b = ch_raw.clone();
                b[4..8].copy_from_slice(&16u32.to_le_bytes());
                b
            },
            {
                let mut b = ch_raw.clone();
                b[8..12].copy_from_slice(&1u32.to_le_bytes());
                b
            },
            {
                let mut b = ch_raw.clone();
                b.push(0);
                b
            },
        ] {
            let bk = SectionBacking::Raw {
                range: 0..bad.len(),
            };
            let rd = SectionReader::new(&bad, 2, &bk, &cache);
            assert!(matches!(
                validate_chunked_section(&rd, 32, |_, _| Ok(())),
                Err(PackError::Archive(_))
            ));
            assert!(matches!(
                read_chunked_item(&rd, 32, 0),
                Err(PackError::Archive(_))
            ));
        }
    }
}
