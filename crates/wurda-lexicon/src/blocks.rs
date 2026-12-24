//! 32 KiB zstd block-compressed section index, pure-Rust decoder, and bounded LRU cache.

use std::fmt;
use std::io::Read;
use std::ops::Range;
use std::sync::{Arc, Mutex};

use ruzstd::decoding::{BlockDecodingStrategy, FrameDecoder};

use crate::error::PackError;

/// Logical uncompressed block size for block-compressed sections (32 KiB).
pub const BLOCK_SIZE: u32 = 32_768;

/// Maximum supported uncompressed block size for block-compressed sections (128 KiB).
pub const MAX_BLOCK_SIZE: u32 = 131_072;

/// Maximum zstd window size accepted when decompressing a block (128 KiB).
pub const MAX_ZSTD_WINDOW_SIZE: u64 = 128 * 1024;

/// Maximum number of decompressed blocks retained in [`BlockCache`].
pub const BLOCK_CACHE_CAPACITY: usize = 64;

/// Section directory flag bit marking a block-compressed section.
pub const SECTION_FLAG_BLOCK_COMPRESSED: u32 = 0x0000_0001;

/// Parsed index header for a block-compressed section container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockIndex {
    uncompressed_len: u32,
    block_size: u32,
    block_count: u32,
    data_start: usize,
    compressed_offsets: Vec<u32>,
}

impl BlockIndex {
    /// Parses and validates the block-compressed container header and offset table.
    pub fn parse(section: &[u8]) -> Result<Self, PackError> {
        if section.len() < 12 {
            return Err(PackError::Archive(
                "truncated block-compressed section header".to_owned(),
            ));
        }

        let uncompressed_len = read_u32_le(section, 0)?;
        let block_size = read_u32_le(section, 4)?;
        let block_count = read_u32_le(section, 8)?;

        if !matches!(block_size, BLOCK_SIZE | 65_536 | MAX_BLOCK_SIZE) {
            return Err(PackError::Archive(format!(
                "invalid block size {block_size} (expected 32768, 65536, or 131072)"
            )));
        }

        let expected_blocks = uncompressed_len.div_ceil(block_size);
        if block_count != expected_blocks {
            return Err(PackError::Archive(format!(
                "invalid block count {block_count} (expected {expected_blocks})"
            )));
        }

        let offsets_count = (block_count as usize)
            .checked_add(1)
            .ok_or_else(|| PackError::Archive("block offset count overflow".to_owned()))?;
        let offsets_bytes = offsets_count
            .checked_mul(4)
            .ok_or_else(|| PackError::Archive("block offset table size overflow".to_owned()))?;
        let data_start = 12usize
            .checked_add(offsets_bytes)
            .ok_or_else(|| PackError::Archive("block data start overflow".to_owned()))?;
        if data_start > section.len() {
            return Err(PackError::Archive(
                "truncated block offset table".to_owned(),
            ));
        }

        let mut compressed_offsets = Vec::with_capacity(offsets_count);
        for i in 0..offsets_count {
            compressed_offsets.push(read_u32_le(section, 12 + i * 4)?);
        }

        if compressed_offsets[0] != 0 {
            return Err(PackError::Archive(
                "first compressed block offset must be zero".to_owned(),
            ));
        }
        for i in 0..block_count as usize {
            if compressed_offsets[i + 1] <= compressed_offsets[i] {
                return Err(PackError::Archive(
                    "compressed block offsets must be strictly increasing".to_owned(),
                ));
            }
        }
        let data_len = section.len() - data_start;
        if compressed_offsets[block_count as usize] as usize != data_len {
            return Err(PackError::Archive(
                "compressed block offsets do not match section payload length".to_owned(),
            ));
        }

        Ok(Self {
            uncompressed_len,
            block_size,
            block_count,
            data_start,
            compressed_offsets,
        })
    }

    /// Returns the total logical uncompressed byte length of the section.
    pub const fn uncompressed_len(&self) -> u32 {
        self.uncompressed_len
    }

    /// Returns the uncompressed block size used by this section.
    pub const fn block_size(&self) -> u32 {
        self.block_size
    }

    /// Returns the number of compressed blocks in the section.
    pub const fn block_count(&self) -> u32 {
        self.block_count
    }

    /// Returns the exact expected uncompressed length for `block_idx`.
    pub fn expected_block_len(&self, block_idx: u32) -> Result<usize, PackError> {
        if block_idx >= self.block_count {
            return Err(PackError::Archive("block index out of range".to_owned()));
        }
        let start = (block_idx as u64) * u64::from(self.block_size);
        let remaining = u64::from(self.uncompressed_len).saturating_sub(start);
        let expected = remaining.min(u64::from(self.block_size));
        usize::try_from(expected)
            .map_err(|_| PackError::Archive("expected block length exceeds usize".to_owned()))
    }

    /// Returns the byte range of compressed frame `block_idx` relative to the section slice.
    pub fn compressed_range(&self, block_idx: u32) -> Result<Range<usize>, PackError> {
        if block_idx >= self.block_count {
            return Err(PackError::Archive("block index out of range".to_owned()));
        }
        let idx = block_idx as usize;
        let rel_start = self.compressed_offsets[idx] as usize;
        let rel_end = self.compressed_offsets[idx + 1] as usize;
        let start = self
            .data_start
            .checked_add(rel_start)
            .ok_or_else(|| PackError::Archive("compressed block start overflow".to_owned()))?;
        let end = self
            .data_start
            .checked_add(rel_end)
            .ok_or_else(|| PackError::Archive("compressed block end overflow".to_owned()))?;
        Ok(start..end)
    }
}

pub(crate) fn new_bounded_decoder() -> FrameDecoder {
    let mut decoder = FrameDecoder::new();
    decoder.set_max_window_size(MAX_ZSTD_WINDOW_SIZE);
    decoder
}

/// Decompresses a single zstd block using a fresh bounded [`FrameDecoder`].
pub fn decompress_zstd_block(compressed: &[u8], expected_len: usize) -> Result<Vec<u8>, PackError> {
    let mut decoder = new_bounded_decoder();
    decompress_zstd_block_with(&mut decoder, compressed, expected_len)
}

/// Decompresses a single zstd block into an exact `expected_len` buffer using `decoder`.
pub fn decompress_zstd_block_with(
    decoder: &mut FrameDecoder,
    compressed: &[u8],
    expected_len: usize,
) -> Result<Vec<u8>, PackError> {
    if expected_len == 0 || expected_len > MAX_BLOCK_SIZE as usize {
        return Err(PackError::Archive(format!(
            "invalid expected block length {expected_len}"
        )));
    }

    decoder.set_max_window_size(MAX_ZSTD_WINDOW_SIZE);
    let mut input = compressed;
    if let Err(err) = decoder.reset(&mut input) {
        *decoder = new_bounded_decoder();
        return Err(PackError::Archive(format!(
            "invalid zstd block header: {err}"
        )));
    }

    if decoder.content_size() > expected_len as u64 {
        *decoder = new_bounded_decoder();
        return Err(PackError::Archive(
            "zstd block content size exceeds expected block length".to_owned(),
        ));
    }

    let mut out = vec![0u8; expected_len];
    let mut written = 0usize;

    loop {
        if let Err(err) = decoder.decode_blocks(&mut input, BlockDecodingStrategy::UptoBytes(1)) {
            *decoder = new_bounded_decoder();
            return Err(PackError::Archive(format!(
                "zstd block decompression failed: {err}"
            )));
        }

        while decoder.can_collect() > 0 {
            if written == expected_len {
                *decoder = new_bounded_decoder();
                return Err(PackError::Archive(
                    "zstd block decompressed past expected block length".to_owned(),
                ));
            }
            let n = match decoder.read(&mut out[written..]) {
                Ok(n) => n,
                Err(err) => {
                    *decoder = new_bounded_decoder();
                    return Err(PackError::Archive(format!(
                        "zstd block drain failed: {err}"
                    )));
                }
            };
            if n == 0 {
                break;
            }
            written += n;
        }

        if decoder.is_finished() {
            if decoder.can_collect() > 0 {
                *decoder = new_bounded_decoder();
                return Err(PackError::Archive(
                    "zstd block decompressed past expected block length".to_owned(),
                ));
            }
            break;
        }
    }

    if written != expected_len {
        *decoder = new_bounded_decoder();
        return Err(PackError::Archive(format!(
            "zstd block decompressed to {written} bytes (expected {expected_len})"
        )));
    }
    if !input.is_empty() {
        *decoder = new_bounded_decoder();
        return Err(PackError::Archive(
            "trailing bytes after zstd block frame".to_owned(),
        ));
    }

    Ok(out)
}

struct CacheEntry {
    section_kind: u32,
    block_idx: u32,
    data: Arc<[u8]>,
}

/// Bounded LRU cache of decompressed 32 KiB blocks paired with a reusable zstd decoder.
pub struct BlockCache {
    entries: Vec<CacheEntry>,
    decoder: FrameDecoder,
}

impl fmt::Debug for BlockCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BlockCache")
            .field("len", &self.entries.len())
            .field("capacity", &BLOCK_CACHE_CAPACITY)
            .finish()
    }
}

impl Default for BlockCache {
    fn default() -> Self {
        Self::new()
    }
}

impl BlockCache {
    /// Creates an empty cache bounded to [`BLOCK_CACHE_CAPACITY`] blocks.
    pub fn new() -> Self {
        Self {
            entries: Vec::with_capacity(BLOCK_CACHE_CAPACITY),
            decoder: new_bounded_decoder(),
        }
    }

    /// Returns the number of currently cached decompressed blocks.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when the cache holds no blocks.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns `true` when `(section_kind, block_idx)` is currently cached.
    #[doc(hidden)]
    pub fn contains_block(&self, section_kind: u32, block_idx: u32) -> bool {
        self.entries
            .iter()
            .any(|e| e.section_kind == section_kind && e.block_idx == block_idx)
    }

    /// Returns a cached block or decompresses and inserts it, evicting the least recently used entry if full.
    pub fn get_or_load(
        &mut self,
        section_kind: u32,
        block_idx: u32,
        compressed: &[u8],
        expected_len: usize,
    ) -> Result<Arc<[u8]>, PackError> {
        if let Some(pos) = self
            .entries
            .iter()
            .position(|e| e.section_kind == section_kind && e.block_idx == block_idx)
        {
            let entry = self.entries.remove(pos);
            let data = Arc::clone(&entry.data);
            self.entries.push(entry);
            return Ok(data);
        }

        let decoded = decompress_zstd_block_with(&mut self.decoder, compressed, expected_len)?;
        let data: Arc<[u8]> = Arc::from(decoded);
        if self.entries.len() == BLOCK_CACHE_CAPACITY {
            self.entries.remove(0);
        }
        self.entries.push(CacheEntry {
            section_kind,
            block_idx,
            data: Arc::clone(&data),
        });
        Ok(data)
    }
}

/// Backing storage descriptor for a pack section (raw bytes or block-compressed frames).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SectionBacking {
    /// Raw uncompressed slice range within the pack buffer.
    Raw {
        /// Byte range in the pack buffer.
        range: Range<usize>,
    },
    /// Block-compressed container range and parsed block index.
    Compressed {
        /// Byte range of the stored container in the pack buffer.
        range: Range<usize>,
        /// Parsed block index header and offset table.
        index: BlockIndex,
    },
}

impl SectionBacking {
    /// Returns the logical uncompressed byte length of this section.
    pub fn uncompressed_len(&self) -> usize {
        match self {
            Self::Raw { range } => range.len(),
            Self::Compressed { index, .. } => index.uncompressed_len() as usize,
        }
    }
}

/// Random-access and streaming reader over a raw or block-compressed pack section.
pub struct SectionReader<'a> {
    pack_bytes: &'a [u8],
    section_kind: u32,
    backing: &'a SectionBacking,
    cache: &'a Mutex<BlockCache>,
}

impl<'a> SectionReader<'a> {
    /// Creates a section reader backed by `pack_bytes`, `backing`, and a shared `cache`.
    pub const fn new(
        pack_bytes: &'a [u8],
        section_kind: u32,
        backing: &'a SectionBacking,
        cache: &'a Mutex<BlockCache>,
    ) -> Self {
        Self {
            pack_bytes,
            section_kind,
            backing,
            cache,
        }
    }

    /// Returns the logical uncompressed byte length of the section.
    pub fn uncompressed_len(&self) -> usize {
        self.backing.uncompressed_len()
    }

    /// Loads and caches decompressed block `block_idx` from a block-compressed section.
    pub fn load_block(&self, block_idx: u32) -> Result<Arc<[u8]>, PackError> {
        let SectionBacking::Compressed { range, index } = self.backing else {
            return Err(PackError::Archive(
                "load_block called on raw section".to_owned(),
            ));
        };
        let section_slice = self
            .pack_bytes
            .get(range.clone())
            .ok_or_else(|| PackError::Bounds("section range out of bounds".to_owned()))?;
        let expected_len = index.expected_block_len(block_idx)?;
        let comp_range = index.compressed_range(block_idx)?;
        let compressed = section_slice
            .get(comp_range)
            .ok_or_else(|| PackError::Archive("compressed block range out of bounds".to_owned()))?;
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.get_or_load(self.section_kind, block_idx, compressed, expected_len)
    }

    /// Reads logical bytes `start..end`, streaming sequentially across 32 KiB block boundaries.
    pub fn read_range(&self, start: usize, end: usize) -> Result<Vec<u8>, PackError> {
        let total = self.uncompressed_len();
        if start > end || end > total {
            return Err(PackError::Archive(
                "logical section read out of bounds".to_owned(),
            ));
        }
        if start == end {
            return Ok(Vec::new());
        }

        match self.backing {
            SectionBacking::Raw { range } => {
                let slice = self
                    .pack_bytes
                    .get(range.start + start..range.start + end)
                    .ok_or_else(|| {
                        PackError::Bounds("raw section read out of bounds".to_owned())
                    })?;
                Ok(slice.to_vec())
            }
            SectionBacking::Compressed { index, .. } => {
                let block_size = index.block_size() as usize;
                let first_block = start / block_size;
                let last_block = (end - 1) / block_size;
                let mut out = Vec::with_capacity((end - start).min(block_size));
                for block_idx in first_block..=last_block {
                    let block = self.load_block(block_idx as u32)?;
                    let block_start = block_idx * block_size;
                    let copy_start = start.saturating_sub(block_start);
                    let copy_end = (end - block_start).min(block.len());
                    out.extend_from_slice(&block[copy_start..copy_end]);
                }
                Ok(out)
            }
        }
    }

    /// Reads a little-endian `u32` at logical `offset`, using a fast single-block path when possible.
    pub fn read_u32_le(&self, offset: usize) -> Result<u32, PackError> {
        let end = offset
            .checked_add(4)
            .ok_or_else(|| PackError::Archive("u32 offset overflow".to_owned()))?;
        if end > self.uncompressed_len() {
            return Err(PackError::Archive("truncated u32 in section".to_owned()));
        }
        match self.backing {
            SectionBacking::Raw { range } => {
                let slice = self
                    .pack_bytes
                    .get(range.start + offset..range.start + end)
                    .ok_or_else(|| PackError::Bounds("raw u32 read out of bounds".to_owned()))?;
                Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
            }
            SectionBacking::Compressed { index, .. } => {
                let block_size = index.block_size() as usize;
                let block_idx = offset / block_size;
                let in_block = offset % block_size;
                if in_block + 4 <= block_size {
                    let block = self.load_block(block_idx as u32)?;
                    let slice = block
                        .get(in_block..in_block + 4)
                        .ok_or_else(|| PackError::Archive("truncated u32 in block".to_owned()))?;
                    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
                } else {
                    let buf = self.read_range(offset, end)?;
                    Ok(u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]))
                }
            }
        }
    }

    /// Opens a streaming cursor starting at logical byte `offset`.
    pub fn cursor(&self, offset: usize) -> Result<BlockCursor<'a>, PackError> {
        if offset > self.uncompressed_len() {
            return Err(PackError::Archive(
                "cursor offset exceeds section length".to_owned(),
            ));
        }
        Ok(BlockCursor {
            reader: SectionReader::new(
                self.pack_bytes,
                self.section_kind,
                self.backing,
                self.cache,
            ),
            pos: offset,
            total: self.uncompressed_len(),
            cached_block_idx: None,
            cached_block: None,
        })
    }
}

/// Streaming byte and varint cursor across raw or block-compressed sections.
pub struct BlockCursor<'a> {
    reader: SectionReader<'a>,
    pos: usize,
    total: usize,
    cached_block_idx: Option<u32>,
    cached_block: Option<Arc<[u8]>>,
}

impl BlockCursor<'_> {
    /// Returns the current logical byte offset.
    pub const fn position(&self) -> usize {
        self.pos
    }

    /// Returns `true` when the cursor has reached the logical end of the section.
    pub const fn is_eof(&self) -> bool {
        self.pos >= self.total
    }

    /// Reads the next logical byte, loading the next 32 KiB block transparently if needed.
    pub fn read_u8(&mut self) -> Result<u8, PackError> {
        if self.pos >= self.total {
            return Err(PackError::Archive("unexpected end of section".to_owned()));
        }
        match self.reader.backing {
            SectionBacking::Raw { range } => {
                let byte = *self
                    .reader
                    .pack_bytes
                    .get(range.start + self.pos)
                    .ok_or_else(|| PackError::Bounds("raw cursor read out of bounds".to_owned()))?;
                self.pos += 1;
                Ok(byte)
            }
            SectionBacking::Compressed { index, .. } => {
                let block_size = index.block_size() as usize;
                let block_idx = (self.pos / block_size) as u32;
                let in_block = self.pos % block_size;
                if self.cached_block_idx != Some(block_idx) {
                    let block = self.reader.load_block(block_idx)?;
                    self.cached_block_idx = Some(block_idx);
                    self.cached_block = Some(block);
                }
                let block = self
                    .cached_block
                    .as_ref()
                    .ok_or_else(|| PackError::Archive("missing cached block".to_owned()))?;
                let byte = *block
                    .get(in_block)
                    .ok_or_else(|| PackError::Archive("block read out of bounds".to_owned()))?;
                self.pos += 1;
                Ok(byte)
            }
        }
    }

    /// Reads an unsigned LEB128 `u32` varint across block boundaries.
    pub fn read_varint_u32(&mut self) -> Result<u32, PackError> {
        let mut result: u32 = 0;
        let mut shift: u32 = 0;
        for _ in 0..5 {
            let byte = self.read_u8()?;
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

    /// Reads exactly `len` logical bytes, streaming across block boundaries as needed.
    pub fn read_exact(&mut self, len: usize) -> Result<Vec<u8>, PackError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| PackError::Archive("cursor read length overflow".to_owned()))?;
        if end > self.total {
            return Err(PackError::Archive("unexpected end of section".to_owned()));
        }
        let data = self.reader.read_range(self.pos, end)?;
        self.pos = end;
        Ok(data)
    }
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, PackError> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| PackError::Archive("truncated u32 in block index".to_owned()))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}
