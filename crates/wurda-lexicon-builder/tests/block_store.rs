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

#[test]
fn lru_eviction_section_isolation_and_multithreaded_reads() {
    let bs = BLOCK_SIZE as usize;
    let total_blocks = BLOCK_CACHE_CAPACITY + 1;
    let data_a = pattern_bytes(bs * total_blocks);
    let data_b = pattern_bytes(bs * 2)
        .into_iter()
        .map(|b| b ^ 0x55)
        .collect::<Vec<u8>>();
    let comp_a = compress_block_section(&data_a).expect("compress a");
    let comp_b = compress_block_section(&data_b).expect("compress b");
    let backing_a = SectionBacking::Compressed {
        range: 0..comp_a.len(),
        index: BlockIndex::parse(&comp_a).expect("index a"),
    };
    let backing_b = SectionBacking::Compressed {
        range: 0..comp_b.len(),
        index: BlockIndex::parse(&comp_b).expect("index b"),
    };
    let cache = Mutex::new(BlockCache::new());
    let reader_a = SectionReader::new(&comp_a, 2, &backing_a, &cache);
    let reader_b = SectionReader::new(&comp_b, 3, &backing_b, &cache);

    // Fill cache with blocks 0..BLOCK_CACHE_CAPACITY of section 2, refresh block 0,
    // load block BLOCK_CACHE_CAPACITY -> block 1 evicted.
    let overflow_block = BLOCK_CACHE_CAPACITY as u32;
    for b in 0..overflow_block {
        reader_a.load_block(b).expect("load");
    }
    reader_a.load_block(0).expect("refresh block 0");
    reader_a
        .load_block(overflow_block)
        .expect("load overflow block");
    {
        let guard = cache.lock().unwrap();
        assert_eq!(guard.len(), BLOCK_CACHE_CAPACITY);
        assert!(guard.contains_block(2, 0), "block 0 must stay cached");
        assert!(!guard.contains_block(2, 1), "LRU block 1 must be evicted");
        assert!(
            guard.contains_block(2, overflow_block),
            "overflow block must be cached"
        );
    }

    // Same block_idx across distinct section kinds must not collide.
    let blk_a0 = reader_a.load_block(0).expect("a0");
    let blk_b0 = reader_b.load_block(0).expect("b0");
    assert_eq!(&blk_a0[..], &data_a[..bs]);
    assert_eq!(&blk_b0[..], &data_b[..bs]);

    // Concurrent reads through a single shared Mutex<BlockCache>.
    std::thread::scope(|s| {
        for t in 0..4usize {
            let r_a = SectionReader::new(&comp_a, 2, &backing_a, &cache);
            let expected = &data_a;
            s.spawn(move || {
                for step in 0..16usize {
                    let b = (t + step) % total_blocks;
                    let start = b * bs + 123;
                    let slice = r_a.read_range(start, start + 64).expect("concurrent read");
                    assert_eq!(slice, expected[start..start + 64]);
                }
            });
        }
    });
    assert!(cache.lock().unwrap().len() <= BLOCK_CACHE_CAPACITY);
}

#[test]
fn raw_section_reader_and_huge_length_guards() {
    let mut raw = vec![0xaa, 0xbb, 0xcc, 0xdd];
    encode_varint_u32(42_000, &mut raw);
    encode_varint_u32(7, &mut raw);
    let backing = SectionBacking::Raw {
        range: 0..raw.len(),
    };
    let cache = Mutex::new(BlockCache::new());
    let reader = SectionReader::new(&raw, 16, &backing, &cache);
    assert_eq!(reader.read_range(0, 4).expect("raw range"), &raw[0..4]);
    assert_eq!(
        reader.read_u32_le(0).expect("raw u32"),
        u32::from_le_bytes([0xaa, 0xbb, 0xcc, 0xdd])
    );
    let mut cursor = reader.cursor(4).expect("raw cursor");
    assert_eq!(cursor.read_varint_u32().expect("varint 1"), 42_000);
    assert_eq!(cursor.read_varint_u32().expect("varint 2"), 7);
    assert!(cursor.is_eof());
    assert!(matches!(
        cursor.read_exact(usize::MAX / 2),
        Err(PackError::Archive(_))
    ));

    // Crafted compressed section claiming multi-block uncompressed_len with corrupt frames:
    // read_range must cap upfront allocation and return PackError::Archive cleanly.
    let bs = BLOCK_SIZE as usize;
    let fake_blocks = 128u32;
    let mut crafted = Vec::new();
    crafted.extend_from_slice(&(fake_blocks * BLOCK_SIZE).to_le_bytes());
    crafted.extend_from_slice(&BLOCK_SIZE.to_le_bytes());
    crafted.extend_from_slice(&fake_blocks.to_le_bytes());
    for i in 0..=fake_blocks {
        crafted.extend_from_slice(&i.to_le_bytes());
    }
    crafted.extend(std::iter::repeat_n(0xffu8, fake_blocks as usize));
    let c_backing = SectionBacking::Compressed {
        range: 0..crafted.len(),
        index: BlockIndex::parse(&crafted).expect("crafted index parses"),
    };
    let c_reader = SectionReader::new(&crafted, 2, &c_backing, &cache);
    assert!(matches!(
        c_reader.read_range(0, bs * fake_blocks as usize),
        Err(PackError::Archive(_))
    ));
}

#[test]
fn codecs_round_trip_over_compressed_backing() {
    use wurda_lexicon::codec::{
        STRING_CHUNK_STRIDE, decode_delta_postings_at, encode_chunked_blobs, encode_delta_postings,
        read_chunked_item, read_indexed_item, validate_delta_postings_section,
    };
    use wurda_lexicon::format::{Posting, encode_indexed_blobs};

    let cache = Mutex::new(BlockCache::new());
    let items: Vec<Vec<u8>> = (0..40).map(|i| format!("str-{i}").into_bytes()).collect();

    let chunked = compress_block_section(
        &encode_chunked_blobs(&items, STRING_CHUNK_STRIDE).expect("encode chunked"),
    )
    .expect("compress chunked");
    let ch_backing = SectionBacking::Compressed {
        range: 0..chunked.len(),
        index: BlockIndex::parse(&chunked).expect("index"),
    };
    let ch_reader = SectionReader::new(&chunked, 2, &ch_backing, &cache);
    assert_eq!(
        read_chunked_item(&ch_reader, 32, 35).expect("ch 35"),
        b"str-35"
    );

    let indexed =
        compress_block_section(&encode_indexed_blobs(&items).expect("encode indexed")).expect("c");
    let ix_backing = SectionBacking::Compressed {
        range: 0..indexed.len(),
        index: BlockIndex::parse(&indexed).expect("index"),
    };
    let ix_reader = SectionReader::new(&indexed, 3, &ix_backing, &cache);
    assert_eq!(read_indexed_item(&ix_reader, 12).expect("ix 12"), b"str-12");

    let postings = vec![
        Posting {
            entry_idx: 3,
            secondary: 0,
            flags: 0,
        },
        Posting {
            entry_idx: 3,
            secondary: 2,
            flags: 1,
        },
        Posting {
            entry_idx: 11,
            secondary: u32::MAX,
            flags: 0,
        },
    ];
    let mut pb = Vec::new();
    encode_delta_postings(&postings, &mut pb).expect("encode postings");
    let comp_p = compress_block_section(&pb).expect("compress postings");
    let p_backing = SectionBacking::Compressed {
        range: 0..comp_p.len(),
        index: BlockIndex::parse(&comp_p).expect("index"),
    };
    let p_reader = SectionReader::new(&comp_p, 5, &p_backing, &cache);
    assert_eq!(
        decode_delta_postings_at(&p_reader, 0, 20).expect("postings"),
        postings
    );
    validate_delta_postings_section(&p_reader, 20).expect("validate postings");
}
