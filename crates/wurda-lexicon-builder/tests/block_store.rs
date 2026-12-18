//! Integration tests for 32 KiB zstd block compression, caching, streaming, and corruption handling.

use std::io::Write;
use std::sync::Mutex;

use wurda_lexicon::PackError;
use wurda_lexicon::blocks::{
    BLOCK_CACHE_CAPACITY, BLOCK_SIZE, BlockCache, BlockIndex, SectionBacking, SectionReader,
    decompress_zstd_block,
};
use wurda_lexicon::format::encode_varint_u32;
use wurda_lexicon_builder::block_writer::compress_block_section;

fn pattern_bytes(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| ((i.wrapping_mul(31) ^ (i >> 7)) & 0xff) as u8)
        .collect()
}

fn reader_for<'a>(
    compressed: &'a [u8],
    backing: &'a SectionBacking,
    cache: &'a Mutex<BlockCache>,
) -> SectionReader<'a> {
    SectionReader::new(compressed, 2, backing, cache)
}

#[test]
fn round_trip_boundaries_and_determinism() {
    let bs = BLOCK_SIZE as usize;
    for len in [0usize, 1, bs, bs + 1, bs * 10] {
        let data = pattern_bytes(len);
        let c1 = compress_block_section(&data).expect("compress");
        let c2 = compress_block_section(&data).expect("compress again");
        assert_eq!(c1, c2, "compression must be deterministic for len={len}");

        let index = BlockIndex::parse(&c1).expect("parse block index");
        assert_eq!(index.uncompressed_len() as usize, len);
        assert_eq!(index.block_count() as usize, len.div_ceil(bs));

        let backing = SectionBacking::Compressed {
            range: 0..c1.len(),
            index,
        };
        let cache = Mutex::new(BlockCache::new());
        let reader = reader_for(&c1, &backing, &cache);

        let full = reader.read_range(0, len).expect("read full section");
        assert_eq!(full, data);
        assert!(cache.lock().unwrap().len() <= BLOCK_CACHE_CAPACITY);

        if len >= bs + 16 {
            let cross = reader
                .read_range(bs - 8, bs + 8)
                .expect("read across block boundary");
            assert_eq!(cross, data[bs - 8..bs + 8]);
            let val = reader.read_u32_le(bs - 2).expect("u32 across boundary");
            assert_eq!(
                val,
                u32::from_le_bytes(data[bs - 2..bs + 2].try_into().unwrap())
            );
        }
    }
}

#[test]
fn block_cursor_streams_varints_across_boundaries() {
    let bs = BLOCK_SIZE as usize;
    let mut data = vec![0u8; bs - 3];
    let expected = [0u32, 127, 128, 16_384, 1_000_000, u32::MAX];
    for &v in &expected {
        encode_varint_u32(v, &mut data);
    }
    let compressed = compress_block_section(&data).expect("compress");
    let index = BlockIndex::parse(&compressed).expect("parse");
    let backing = SectionBacking::Compressed {
        range: 0..compressed.len(),
        index,
    };
    let cache = Mutex::new(BlockCache::new());
    let reader = reader_for(&compressed, &backing, &cache);
    let mut cursor = reader.cursor(bs - 3).expect("cursor");
    for &exp in &expected {
        assert_eq!(cursor.read_varint_u32().expect("varint"), exp);
    }
    assert!(cursor.is_eof());
}

#[test]
fn rejects_bad_block_indexes() {
    let sample = compress_block_section(&pattern_bytes(100)).expect("compress");

    // Truncated header
    assert!(matches!(
        BlockIndex::parse(&sample[..8]),
        Err(PackError::Archive(_))
    ));
    // Wrong block size
    let mut bad = sample.clone();
    bad[4..8].copy_from_slice(&16_384u32.to_le_bytes());
    assert!(matches!(
        BlockIndex::parse(&bad),
        Err(PackError::Archive(_))
    ));
    // Wrong block count
    let mut bad = sample.clone();
    bad[8..12].copy_from_slice(&2u32.to_le_bytes());
    assert!(matches!(
        BlockIndex::parse(&bad),
        Err(PackError::Archive(_))
    ));
    // Non-zero first offset
    let mut bad = sample.clone();
    bad[12..16].copy_from_slice(&1u32.to_le_bytes());
    assert!(matches!(
        BlockIndex::parse(&bad),
        Err(PackError::Archive(_))
    ));
    // Non-monotonic offsets
    let mut two = compress_block_section(&pattern_bytes(BLOCK_SIZE as usize + 10)).expect("c");
    let first_end = u32::from_le_bytes(two[16..20].try_into().unwrap());
    two[20..24].copy_from_slice(&first_end.to_le_bytes());
    assert!(matches!(
        BlockIndex::parse(&two),
        Err(PackError::Archive(_))
    ));
    // Trailing byte
    let mut bad = sample.clone();
    bad.push(0);
    assert!(matches!(
        BlockIndex::parse(&bad),
        Err(PackError::Archive(_))
    ));
}

#[test]
fn rejects_corrupt_truncated_oversized_and_large_window_frames() {
    let bs = BLOCK_SIZE as usize;
    let payload = pattern_bytes(100);
    let frame = zstd::encode_all(payload.as_slice(), 3).expect("encode");

    // Corrupt frame
    let mut corrupt = frame.clone();
    corrupt[0] ^= 0xff;
    assert!(matches!(
        decompress_zstd_block(&corrupt, 100),
        Err(PackError::Archive(_))
    ));

    // Truncated frame
    assert!(matches!(
        decompress_zstd_block(&frame[..frame.len() - 1], 100),
        Err(PackError::Archive(_))
    ));

    // Oversized final block (100 bytes where 50 expected)
    assert!(matches!(
        decompress_zstd_block(&frame, 50),
        Err(PackError::Archive(_))
    ));

    // Block decompressing past 32 KiB (32,769 bytes where 32,768 expected)
    let over_32k = zstd::encode_all(pattern_bytes(bs + 1).as_slice(), 3).expect("encode over");
    assert!(matches!(
        decompress_zstd_block(&over_32k, bs),
        Err(PackError::Archive(_))
    ));

    // Trailing byte after valid frame
    let mut trailing = frame.clone();
    trailing.push(0);
    assert!(matches!(
        decompress_zstd_block(&trailing, 100),
        Err(PackError::Archive(_))
    ));

    // Window size > 128 KiB (window_log = 18 -> 256 KiB)
    let mut enc = zstd::stream::write::Encoder::new(Vec::new(), 3).expect("encoder");
    enc.window_log(18).expect("window_log");
    enc.write_all(&payload).expect("write");
    let big_win_frame = enc.finish().expect("finish");
    assert!(matches!(
        decompress_zstd_block(&big_win_frame, 100),
        Err(PackError::Archive(_))
    ));
}
