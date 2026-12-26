//! Deterministic single-threaded 32 KiB zstd block compression for pack sections.

use std::io::Write;

use wurda_lexicon::PackError;
use wurda_lexicon::blocks::BLOCK_SIZE;

/// Fixed single-threaded zstd compression level used for pack sections.
pub const PACK_ZSTD_LEVEL: i32 = 15;

/// Compresses `uncompressed` into the Format 2.0 32 KiB block-compressed container.
///
/// Layout:
/// `[uncompressed_len: u32 LE][block_size: u32 LE][block_count: u32 LE]`
/// `[compressed_offsets: [u32 LE; block_count + 1]][zstd frames...]`
///
/// Each block is encoded single-threaded at [`PACK_ZSTD_LEVEL`] with
/// `content_size_flag = true` and `checksum_flag = false` for deterministic output.
pub fn compress_block_section(uncompressed: &[u8]) -> Result<Vec<u8>, PackError> {
    compress_block_section_with(uncompressed, BLOCK_SIZE, PACK_ZSTD_LEVEL)
}

/// Compresses `uncompressed` using an explicit supported block size (`32768`, `65536`, or
/// `131072`) and zstd compression level.
pub fn compress_block_section_with(
    uncompressed: &[u8],
    block_size: u32,
    level: i32,
) -> Result<Vec<u8>, PackError> {
    let uncompressed_len = u32::try_from(uncompressed.len())
        .map_err(|_| PackError::Bounds("section uncompressed length exceeds u32".to_owned()))?;
    let block_count = uncompressed_len.div_ceil(block_size);

    let mut offsets: Vec<u32> = Vec::with_capacity(block_count as usize + 1);
    offsets.push(0);
    let mut frames = Vec::new();

    for chunk in uncompressed.chunks(block_size as usize) {
        let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), level)
            .map_err(|err| PackError::Archive(format!("failed to create zstd encoder: {err}")))?;
        encoder
            .include_checksum(false)
            .map_err(|err| PackError::Archive(format!("failed to disable zstd checksum: {err}")))?;
        encoder
            .set_pledged_src_size(Some(chunk.len() as u64))
            .map_err(|err| PackError::Archive(format!("failed to set zstd pledged size: {err}")))?;
        encoder
            .write_all(chunk)
            .map_err(|err| PackError::Archive(format!("zstd block compression failed: {err}")))?;
        let frame = encoder
            .finish()
            .map_err(|err| PackError::Archive(format!("zstd block finish failed: {err}")))?;
        frames.extend_from_slice(&frame);
        let rel_end = u32::try_from(frames.len()).map_err(|_| {
            PackError::Bounds("compressed section frame data exceeds u32".to_owned())
        })?;
        offsets.push(rel_end);
    }

    let header_len = 12 + offsets.len() * 4;
    let mut out = Vec::with_capacity(header_len + frames.len());
    out.extend_from_slice(&uncompressed_len.to_le_bytes());
    out.extend_from_slice(&block_size.to_le_bytes());
    out.extend_from_slice(&block_count.to_le_bytes());
    for off in offsets {
        out.extend_from_slice(&off.to_le_bytes());
    }
    out.extend_from_slice(&frames);
    Ok(out)
}
