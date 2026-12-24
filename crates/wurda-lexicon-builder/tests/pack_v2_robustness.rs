//! Format 2.0 fuzz-style robustness, corruption, DAG-safety, and shared-node inheritance tests.

use std::collections::BTreeMap;
use std::io::Write;
use std::sync::Arc;

use sha2::{Digest, Sha256};
use wurda_lexicon::blocks::BLOCK_SIZE;
use wurda_lexicon::codec::{
    ETYM_NODE_CHUNK_STRIDE, encode_chunked_blobs, encode_reviews_section, encode_source_record,
};
use wurda_lexicon::format::align_up_16;
use wurda_lexicon::record_codec::{
    encode_entry_record, encode_etym_node, encode_etym_record, encode_forms_record,
};
use wurda_lexicon::{
    DescendantNode, EtymNodeId, EtymologyRelation, FormOrigin, Gender, HEADER_SIZE, NameKind, Pack,
    PackHeader, PackSource, Pos, Position, RedirectRecord, RedirectTarget, ResolvedDescendant,
    ResolvedSource, ReviewId, ReviewRecord, ReviewStatus, SECTION_ENTRY_SIZE, SectionEntry,
    SectionKind, SourceId, SourceRef, StringId, WorkSource,
};
use wurda_lexicon_builder::block_writer::compress_block_section;
use wurda_lexicon_builder::{
    DescendantInput, EntryInput, EtymologyInput, EtymologyLinkInput, FactInput, FormInput,
    GlossInput, NameInput, PackInput, PackMetaInput, PackWriter, ReviewInput, SenseInput,
    SourceInput,
};

fn wikt(page: &str) -> SourceInput {
    SourceInput::Wiktionary {
        page: page.to_owned(),
        url: format!("https://en.wiktionary.org/wiki/Reconstruction:Proto-Germanic/{page}"),
        dump_date: "2026-10-01".to_owned(),
    }
}

fn imported() -> ReviewInput {
    ReviewInput {
        status: ReviewStatus::Imported,
        by: None,
        date: None,
    }
}

fn leaf(lang: &str, term: &str, source: SourceInput) -> DescendantInput {
    DescendantInput {
        lang: lang.to_owned(),
        term: term.to_owned(),
        roman: None,
        target_id: None,
        uncertain: false,
        source,
        review: imported(),
        children: Vec::new(),
    }
}

fn sample_input() -> PackInput {
    let mut orthography_majors = BTreeMap::new();
    orthography_majors.insert("gem-pro.elder-futhark".to_owned(), 1);
    let src_swerda = wikt("swerda");
    let src_ertho = wikt("ertho");
    let rev = imported();

    let shared_leaf = leaf("enm", "swerd", src_swerda.clone());
    let alpha = EntryInput {
        id: "gem-pro/swerda-1".to_owned(),
        lang: "gem-pro".to_owned(),
        lemma: "swerdą".to_owned(),
        pos: Pos::Noun,
        affix: None,
        gender: Some(FactInput {
            value: Gender::Neut,
            source: src_swerda.clone(),
            review: rev.clone(),
        }),
        class: None,
        stems: None,
        overrides: Vec::new(),
        senses: vec![SenseInput {
            id: "s1".to_owned(),
            glosses: vec![GlossInput {
                lang: "en".to_owned(),
                text: "sword".to_owned(),
                source: src_swerda.clone(),
                review: rev.clone(),
            }],
            tags: Vec::new(),
        }],
        name: Some(NameInput {
            kind: NameKind::Element,
            positions: vec![Position::First],
            compounding_stem: None,
            gender: Some(Gender::Neut),
            sources: vec![src_swerda.clone()],
            review: rev.clone(),
        }),
        wiktionary_forms: Vec::new(),
        rune_keys: vec!["elder-futhark.early@1:swerda".to_owned()],
        sources: vec![src_swerda.clone()],
        review: rev.clone(),
        forms: vec![FormInput {
            slot: "nom.sg".to_owned(),
            form: "swerdą".to_owned(),
            origin: FormOrigin::Generated,
            rune_keys: vec!["elder-futhark.early@1:swerda".to_owned()],
        }],
        etymology: EtymologyInput {
            text: Some("inherited".to_owned()),
            links: vec![EtymologyLinkInput {
                relation: EtymologyRelation::Cognate,
                lang: "ang".to_owned(),
                term: Some("sweord".to_owned()),
                gloss: Some("sword".to_owned()),
                target_id: None,
                source: src_swerda.clone(),
                review: rev.clone(),
            }],
            descendants: vec![DescendantInput {
                lang: "ang".to_owned(),
                term: "sweord".to_owned(),
                roman: None,
                target_id: Some("gem-pro/ertho-1".to_owned()),
                uncertain: false,
                source: src_swerda.clone(),
                review: rev.clone(),
                children: vec![shared_leaf],
            }],
        },
    };
    let beta = EntryInput {
        id: "gem-pro/ertho-1".to_owned(),
        lang: "gem-pro".to_owned(),
        lemma: "erþō".to_owned(),
        pos: Pos::Noun,
        affix: None,
        gender: None,
        class: None,
        stems: None,
        overrides: Vec::new(),
        senses: vec![SenseInput {
            id: "s1".to_owned(),
            glosses: vec![GlossInput {
                lang: "en".to_owned(),
                text: "earth".to_owned(),
                source: src_ertho.clone(),
                review: rev.clone(),
            }],
            tags: Vec::new(),
        }],
        name: None,
        wiktionary_forms: Vec::new(),
        rune_keys: vec!["elder-futhark.early@1:erþō".to_owned()],
        sources: vec![src_ertho.clone()],
        review: rev.clone(),
        forms: vec![FormInput {
            slot: "nom.sg".to_owned(),
            form: "erþō".to_owned(),
            origin: FormOrigin::Generated,
            rune_keys: vec!["elder-futhark.early@1:erþō".to_owned()],
        }],
        etymology: EtymologyInput {
            text: None,
            links: Vec::new(),
            descendants: vec![leaf("ang", "eorþe", src_ertho)],
        },
    };

    PackInput {
        meta: PackMetaInput {
            data_version: "2026.10.01-1".to_owned(),
            languages: vec!["gem-pro".to_owned()],
            sources: vec![PackSource {
                id: "enwiktionary".to_owned(),
                name: "English Wiktionary".to_owned(),
                licence: "CC BY-SA 4.0".to_owned(),
                url: "https://en.wiktionary.org".to_owned(),
                attribution: "Wiktionary contributors".to_owned(),
            }],
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: "Wiktionary contributors".to_owned(),
            builder_version: "robustness-test".to_owned(),
            alphabet_rule_pack: Some("1".to_owned()),
            morphology_table_pack: Some("1".to_owned()),
            orthography_majors,
        },
        entries: vec![alpha, beta],
        redirects: vec![RedirectRecord {
            old_id: "gem-pro/old-swerda-1".to_owned(),
            target: RedirectTarget::Redirect("gem-pro/swerda-1".to_owned()),
        }],
    }
}

fn read_section_bytes(pack_bytes: &[u8], kind: SectionKind) -> Vec<u8> {
    let header = PackHeader::decode(pack_bytes).expect("header");
    let count = header.section_count as usize;
    let table_end = HEADER_SIZE + count * SECTION_ENTRY_SIZE;
    for i in 0..count {
        let dir_off = HEADER_SIZE + i * SECTION_ENTRY_SIZE;
        let entry = SectionEntry::decode(
            &pack_bytes[dir_off..dir_off + SECTION_ENTRY_SIZE],
            table_end,
            pack_bytes.len(),
        )
        .expect("section entry");
        if entry.kind == Some(kind) {
            return pack_bytes[entry.byte_range().expect("range")].to_vec();
        }
    }
    panic!("missing section {kind:?}");
}

fn rewrite_section(pack_bytes: &[u8], kind: SectionKind, new_payload: &[u8]) -> Vec<u8> {
    let header = PackHeader::decode(pack_bytes).expect("header");
    let count = header.section_count as usize;
    let table_end = HEADER_SIZE + count * SECTION_ENTRY_SIZE;
    let mut entries = Vec::with_capacity(count);
    let mut payloads = Vec::with_capacity(count);
    for i in 0..count {
        let dir_off = HEADER_SIZE + i * SECTION_ENTRY_SIZE;
        let entry = SectionEntry::decode(
            &pack_bytes[dir_off..dir_off + SECTION_ENTRY_SIZE],
            table_end,
            pack_bytes.len(),
        )
        .expect("section entry");
        let data = if entry.kind == Some(kind) {
            new_payload.to_vec()
        } else {
            pack_bytes[entry.byte_range().expect("range")].to_vec()
        };
        entries.push(entry);
        payloads.push(data);
    }

    let mut out = pack_bytes[..table_end].to_vec();
    for (i, (mut entry, data)) in entries.into_iter().zip(payloads).enumerate() {
        let aligned = align_up_16(out.len());
        out.resize(aligned, 0);
        entry.offset = out.len() as u64;
        entry.length = data.len() as u64;
        entry.sha256 = Sha256::digest(&data).into();
        out.extend_from_slice(&data);
        let dir_off = HEADER_SIZE + i * SECTION_ENTRY_SIZE;
        out[dir_off..dir_off + SECTION_ENTRY_SIZE].copy_from_slice(&entry.encode());
    }
    out
}

fn encode_indexed_blobs(blobs: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(blobs.len() as u32).to_le_bytes());
    let mut off = 0u32;
    out.extend_from_slice(&off.to_le_bytes());
    for b in blobs {
        off += b.len() as u32;
        out.extend_from_slice(&off.to_le_bytes());
    }
    for b in blobs {
        out.extend_from_slice(b);
    }
    out
}

fn single_frame_container(uncompressed_len: u32, frame: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&uncompressed_len.to_le_bytes());
    out.extend_from_slice(&BLOCK_SIZE.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(frame.len() as u32).to_le_bytes());
    out.extend_from_slice(frame);
    out
}

fn assert_archive_err<T: std::fmt::Debug>(res: Result<T, wurda_lexicon::PackError>, ctx: &str) {
    let err = res.expect_err(ctx);
    assert_eq!(err.code(), "pack_archive", "{ctx}: got {err:?}");
}

#[test]
fn rejects_corrupt_truncated_oversized_and_large_window_section_blocks() {
    let base = PackWriter::write(&sample_input()).expect("write base");

    // 1. Corrupt byte inside every compressed section payload (with valid outer SHA-256).
    let compressed_kinds = [
        SectionKind::Strings,
        SectionKind::Entries,
        SectionKind::Forms,
        SectionKind::Etym,
        SectionKind::EtymNodes,
        SectionKind::Sources,
        SectionKind::Postings,
    ];
    for kind in compressed_kinds {
        let mut payload = read_section_bytes(&base, kind);
        let block_count = u32::from_le_bytes(payload[8..12].try_into().unwrap()) as usize;
        let frame_start = 12 + (block_count + 1) * 4;
        payload[frame_start] ^= 0xff;
        let mutated = rewrite_section(&base, kind, &payload);
        Pack::verify_bytes(&mutated).expect("rewritten SHA-256 must match");
        match Pack::open(Arc::from(mutated)) {
            Err(err) => assert_eq!(err.code(), "pack_archive", "{kind:?} open"),
            Ok(pack) => {
                assert_archive_err(pack.verify(), &format!("{kind:?} verify"));
                match kind {
                    SectionKind::Strings => {
                        assert_archive_err(pack.string_result(StringId(0)), "string_result");
                    }
                    SectionKind::Entries => {
                        assert_archive_err(pack.lookup("gem-pro/ertho-1"), "lookup");
                    }
                    SectionKind::Forms => {
                        assert_archive_err(pack.lookup_forms("gem-pro/ertho-1"), "lookup_forms");
                    }
                    SectionKind::Etym => {
                        assert_archive_err(
                            pack.lookup_etymology("gem-pro/ertho-1"),
                            "lookup_etymology",
                        );
                    }
                    SectionKind::EtymNodes => {
                        assert_archive_err(pack.etym_node(EtymNodeId(0)), "etym_node");
                    }
                    SectionKind::Sources => {
                        assert_archive_err(pack.resolve_source_id(SourceId(0)), "source");
                    }
                    SectionKind::Postings => {
                        assert_archive_err(
                            pack.search(&wurda_lexicon::SearchQuery::new("sword")),
                            "search",
                        );
                    }
                    _ => unreachable!(),
                }
            }
        }
    }

    // 2. Truncated compressed frame inside ENTRIES and STRINGS.
    for kind in [SectionKind::Entries, SectionKind::Strings] {
        let mut payload = read_section_bytes(&base, kind);
        payload.pop();
        let mutated = rewrite_section(&base, kind, &payload);
        assert_archive_err(Pack::open(Arc::from(mutated)), &format!("{kind:?} trunc"));
    }

    // 3. Bad block index cases on ENTRIES.
    let entries_payload = read_section_bytes(&base, SectionKind::Entries);
    let mut bad_bs = entries_payload.clone();
    bad_bs[4..8].copy_from_slice(&16_384u32.to_le_bytes());
    assert_archive_err(
        Pack::open(Arc::from(rewrite_section(
            &base,
            SectionKind::Entries,
            &bad_bs,
        ))),
        "bad block_size",
    );
    let mut bad_bc = entries_payload.clone();
    bad_bc[8..12].copy_from_slice(&2u32.to_le_bytes());
    assert_archive_err(
        Pack::open(Arc::from(rewrite_section(
            &base,
            SectionKind::Entries,
            &bad_bc,
        ))),
        "bad block_count",
    );
    let mut bad_first_off = entries_payload.clone();
    bad_first_off[12..16].copy_from_slice(&1u32.to_le_bytes());
    assert_archive_err(
        Pack::open(Arc::from(rewrite_section(
            &base,
            SectionKind::Entries,
            &bad_first_off,
        ))),
        "non-zero compressed_offsets[0]",
    );
    let mut bad_mono = entries_payload.clone();
    bad_mono[16..20].copy_from_slice(&0u32.to_le_bytes());
    assert_archive_err(
        Pack::open(Arc::from(rewrite_section(
            &base,
            SectionKind::Entries,
            &bad_mono,
        ))),
        "non-increasing compressed_offsets",
    );
    assert_archive_err(
        Pack::open(Arc::from(rewrite_section(
            &base,
            SectionKind::Entries,
            &entries_payload[..8],
        ))),
        "truncated block index header",
    );

    // 4. Block decompressing past 32 KiB (32,769 bytes) inside ENTRIES.
    let over_32k_frame =
        zstd::encode_all(vec![0x42u8; BLOCK_SIZE as usize + 1].as_slice(), 3).expect("over 32k");
    let over_32k_section = single_frame_container(BLOCK_SIZE, &over_32k_frame);
    assert_archive_err(
        Pack::open(Arc::from(rewrite_section(
            &base,
            SectionKind::Entries,
            &over_32k_section,
        ))),
        "block > 32 KiB",
    );

    // 5. Valid zstd frame with windowLog = 18 (256 KiB > MAX_ZSTD_WINDOW_SIZE = 128 KiB).
    let mut enc = zstd::stream::write::Encoder::new(Vec::new(), 3).expect("encoder");
    enc.window_log(18).expect("window_log");
    enc.write_all(&[0u8; 64]).expect("write");
    let big_win_frame = enc.finish().expect("finish");
    let big_win_section = single_frame_container(64, &big_win_frame);
    assert_archive_err(
        Pack::open(Arc::from(rewrite_section(
            &base,
            SectionKind::Entries,
            &big_win_section,
        ))),
        "window > 128 KiB",
    );

    // 6. Format major 1 rejected with pack_major.
    let mut v1 = base;
    v1[8..10].copy_from_slice(&1u16.to_le_bytes());
    let err = Pack::open(Arc::from(v1)).expect_err("major 1 rejected");
    assert_eq!(err.code(), "pack_major");
}

fn node_with_children(children: Vec<EtymNodeId>) -> DescendantNode {
    DescendantNode {
        lang: StringId(0),
        term: StringId(0),
        target_id: None,
        uncertain: false,
        own_source: None,
        review: ReviewId(0),
        children,
    }
}

fn rewrite_etym_nodes(base: &[u8], nodes: &[DescendantNode]) -> Vec<u8> {
    let blobs: Vec<Vec<u8>> = nodes
        .iter()
        .map(|n| encode_etym_node(n).expect("encode node"))
        .collect();
    let raw = encode_chunked_blobs(&blobs, ETYM_NODE_CHUNK_STRIDE).expect("chunked nodes");
    let comp = compress_block_section(&raw).expect("compress nodes");
    rewrite_section(base, SectionKind::EtymNodes, &comp)
}

fn rewrite_entry0_etym_root(base: &[u8], root_id: EtymNodeId) -> Vec<u8> {
    let pack = Pack::open(Arc::from(base.to_vec())).expect("open base");
    let n = pack.meta().counts.entries;
    let mut blobs = Vec::with_capacity(n as usize);
    for idx in 0..n {
        let mut rec = pack
            .etymology_by_index_result(idx)
            .expect("etym view")
            .etymology()
            .clone();
        if idx == 0 {
            rec.root_nodes = vec![root_id];
        }
        blobs.push(encode_etym_record(&rec).expect("encode etym"));
    }
    let comp = compress_block_section(&encode_indexed_blobs(&blobs)).expect("compress etym");
    rewrite_section(base, SectionKind::Etym, &comp)
}

#[test]
fn rejects_etym_node_cycles_forward_edges_out_of_range_and_exponential_dag() {
    let base = PackWriter::write(&sample_input()).expect("write base");
    let cases: [(&str, Vec<DescendantNode>); 4] = [
        ("self cycle", vec![node_with_children(vec![EtymNodeId(0)])]),
        (
            "forward edge",
            vec![
                node_with_children(vec![EtymNodeId(1)]),
                node_with_children(vec![]),
            ],
        ),
        (
            "mutual cycle",
            vec![
                node_with_children(vec![EtymNodeId(1)]),
                node_with_children(vec![EtymNodeId(0)]),
            ],
        ),
        (
            "out of range child",
            vec![node_with_children(vec![EtymNodeId(99)])],
        ),
    ];

    for (label, nodes) in cases {
        let bytes = rewrite_etym_nodes(&base, &nodes);
        let pack = Pack::open(Arc::from(bytes)).expect("open crafted nodes");
        assert_archive_err(pack.verify(), &format!("{label}: verify"));
        assert_archive_err(
            pack.etym_node(EtymNodeId(0)),
            &format!("{label}: etym_node"),
        );
        assert_archive_err(
            pack.walk_etymology("gem-pro/swerda-1", 4),
            &format!("{label}: walk_etymology"),
        );
    }

    // Out-of-range root node ID in ETYM (entry index 0 is "gem-pro/ertho-1").
    let bad_root_bytes = rewrite_entry0_etym_root(&base, EtymNodeId(99));
    let bad_root_pack = Pack::open(Arc::from(bad_root_bytes)).expect("open bad root");
    assert_archive_err(bad_root_pack.verify(), "bad root verify");
    let etym_view = bad_root_pack
        .lookup_etymology("gem-pro/ertho-1")
        .expect("lookup_etymology");
    assert_archive_err(
        etym_view.descendants_tree_bounded(64),
        "bad root descendants_tree_bounded",
    );

    // Exponential DAG bomb: 26 nodes, node i -> [i-1, i-1] => 2^25 expanded descendants.
    let mut dag_nodes = Vec::with_capacity(26);
    dag_nodes.push(node_with_children(vec![]));
    for i in 1..=25u32 {
        dag_nodes.push(node_with_children(vec![
            EtymNodeId(i - 1),
            EtymNodeId(i - 1),
        ]));
    }
    let with_dag = rewrite_etym_nodes(&base, &dag_nodes);
    let with_dag_root = rewrite_entry0_etym_root(&with_dag, EtymNodeId(25));
    let dag_pack = Pack::open(Arc::from(with_dag_root)).expect("open exponential dag");
    let etym_view = dag_pack.lookup_etymology("gem-pro/ertho-1").expect("etym");
    let (tree, truncated) = etym_view
        .descendants_tree_bounded(64)
        .expect("bounded expansion");
    assert!(truncated, "exponential DAG expansion must truncate");
    assert_eq!(count_descendants(&tree), 64);
    assert_archive_err(dag_pack.verify(), "exponential dag verify");
}

#[test]
fn rejects_out_of_range_string_source_and_review_ids() {
    let base = PackWriter::write(&sample_input()).expect("write base");
    let pack = Pack::open(Arc::from(base.clone())).expect("open base");
    let entry0 = pack.entry_by_index_result(0).expect("entry0");
    let entry1 = pack.entry_by_index_result(1).expect("entry1");
    let forms0 = pack.forms_by_index_result(0).expect("forms0");
    let forms1 = pack.forms_by_index_result(1).expect("forms1");

    // Helper to patch ENTRIES[0].
    let patch_entry0 = |rec: wurda_lexicon::EntryRecord| -> Vec<u8> {
        let blobs = vec![
            encode_entry_record(&rec).expect("e0"),
            encode_entry_record(entry1.record()).expect("e1"),
        ];
        let comp = compress_block_section(&encode_indexed_blobs(&blobs)).expect("compress");
        rewrite_section(&base, SectionKind::Entries, &comp)
    };

    // ENTRIES[0] ("gem-pro/ertho-1"): out-of-range lemma StringId, sources[0] SourceId, review ReviewId.
    let mut bad_lemma = entry0.record().clone();
    bad_lemma.lemma = StringId(999_999);
    let p = Pack::open(Arc::from(patch_entry0(bad_lemma))).expect("open bad lemma");
    assert_archive_err(p.verify(), "entry bad lemma verify");
    assert_archive_err(p.lookup("gem-pro/ertho-1"), "entry bad lemma lookup");
    assert!(p.entry("gem-pro/ertho-1").is_none());

    let mut bad_src = entry0.record().clone();
    bad_src.sources[0] = SourceId(999_999);
    let p = Pack::open(Arc::from(patch_entry0(bad_src))).expect("open bad source");
    assert_archive_err(p.verify(), "entry bad source verify");

    let mut bad_rev = entry0.record().clone();
    bad_rev.review = ReviewId(999_999);
    let p = Pack::open(Arc::from(patch_entry0(bad_rev))).expect("open bad review");
    assert_archive_err(p.verify(), "entry bad review verify");

    // SOURCES: out-of-range page StringId.
    let bad_source_rec = SourceRef::Work(WorkSource {
        work: StringId(999_999),
        locator: StringId(0),
    });
    let mut src_blobs = vec![encode_source_record(&bad_source_rec)];
    for i in 1..pack.source_count() {
        src_blobs.push(encode_source_record(&pack.source(SourceId(i)).unwrap()));
    }
    let src_bytes = rewrite_section(
        &base,
        SectionKind::Sources,
        &compress_block_section(&encode_indexed_blobs(&src_blobs)).expect("compress"),
    );
    let p = Pack::open(Arc::from(src_bytes)).expect("open bad sources");
    assert_archive_err(p.verify(), "sources bad sid verify");
    assert_archive_err(p.resolve_source_id(SourceId(0)), "resolve bad source");

    // FORMS: out-of-range slot StringId.
    let mut bad_forms0 = forms0.forms().clone();
    bad_forms0.rows[0].slot = StringId(999_999);
    let form_blobs = vec![
        encode_forms_record(&bad_forms0).expect("f0"),
        encode_forms_record(forms1.forms()).expect("f1"),
    ];
    let forms_bytes = rewrite_section(
        &base,
        SectionKind::Forms,
        &compress_block_section(&encode_indexed_blobs(&form_blobs)).expect("compress"),
    );
    let p = Pack::open(Arc::from(forms_bytes)).expect("open bad forms");
    assert_archive_err(p.verify(), "forms bad sid verify");

    // ETYM_NODES: out-of-range term StringId, own_source SourceId, review ReviewId.
    let mut bad_term = node_with_children(vec![]);
    bad_term.term = StringId(999_999);
    let p = Pack::open(Arc::from(rewrite_etym_nodes(&base, &[bad_term]))).expect("open bad term");
    assert_archive_err(p.verify(), "etym_node bad term verify");

    let mut bad_own_src = node_with_children(vec![]);
    bad_own_src.own_source = Some(SourceId(999_999));
    let p = Pack::open(Arc::from(rewrite_etym_nodes(&base, &[bad_own_src]))).expect("open");
    assert_archive_err(p.verify(), "etym_node bad own_source verify");

    let mut bad_node_rev = node_with_children(vec![]);
    bad_node_rev.review = ReviewId(999_999);
    let p = Pack::open(Arc::from(rewrite_etym_nodes(&base, &[bad_node_rev]))).expect("open");
    assert_archive_err(p.verify(), "etym_node bad review verify");

    // REVIEWS: out-of-range by StringId (rejected eagerly at Pack::open).
    let bad_rev_section = encode_reviews_section(&[ReviewRecord {
        status: ReviewStatus::Reviewed,
        by: Some(StringId(999_999)),
        date: None,
    }])
    .expect("encode reviews");
    let bad_rev_bytes = rewrite_section(&base, SectionKind::Reviews, &bad_rev_section);
    assert_archive_err(Pack::open(Arc::from(bad_rev_bytes)), "reviews bad by open");

    // Infallible string accessor returns None out of range.
    assert!(pack.string(StringId(999_999)).is_none());
}

#[test]
fn cross_entry_shared_sourceless_nodes_inherit_owning_entry_source_and_preserve_order() {
    let src_alpha = wikt("alpha");
    let src_beta = wikt("beta");
    let src_work = SourceInput::Work {
        work: "pokorny".to_owned(),
        locator: "p. 100".to_owned(),
    };
    let rev = imported();

    let make_subtree = |entry_src: &SourceInput| -> Vec<DescendantInput> {
        let leaf_a = leaf("enm", "dup", entry_src.clone());
        let leaf_b = leaf("non", "other", entry_src.clone());
        let work_child = leaf("got", "explicit", src_work.clone());
        vec![DescendantInput {
            lang: "ang".to_owned(),
            term: "shared-root".to_owned(),
            roman: None,
            target_id: None,
            uncertain: false,
            source: entry_src.clone(),
            review: rev.clone(),
            // Preserve order and exact repeated child reflexes.
            children: vec![leaf_a.clone(), leaf_b, leaf_a, work_child],
        }]
    };

    let make_entry = |id: &str, lemma: &str, src: &SourceInput| EntryInput {
        id: id.to_owned(),
        lang: "gem-pro".to_owned(),
        lemma: lemma.to_owned(),
        pos: Pos::Noun,
        affix: None,
        gender: None,
        class: None,
        stems: None,
        overrides: Vec::new(),
        senses: Vec::new(),
        name: None,
        wiktionary_forms: Vec::new(),
        rune_keys: Vec::new(),
        sources: vec![src.clone()],
        review: rev.clone(),
        forms: Vec::new(),
        etymology: EtymologyInput {
            text: None,
            links: Vec::new(),
            descendants: make_subtree(src),
        },
    };

    let input = PackInput {
        meta: PackMetaInput {
            data_version: "2026.10.01-1".to_owned(),
            languages: vec!["gem-pro".to_owned()],
            sources: Vec::new(),
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: "Test".to_owned(),
            builder_version: "robustness-test".to_owned(),
            alphabet_rule_pack: None,
            morphology_table_pack: None,
            orthography_majors: BTreeMap::new(),
        },
        entries: vec![
            make_entry("gem-pro/alpha-1", "alpha", &src_alpha),
            make_entry("gem-pro/beta-1", "beta", &src_beta),
        ],
        redirects: Vec::new(),
    };

    let bytes = PackWriter::write(&input).expect("write shared pack");
    let pack = Pack::open(Arc::from(bytes)).expect("open shared pack");
    pack.verify().expect("verify shared pack");

    // 4 distinct nodes (leaf_a, leaf_b, work_child, shared-root) for 10 expanded nodes.
    assert_eq!(pack.etym_node_count(), 4);
    assert_eq!(pack.meta().counts.descendants, 10);

    let alpha_etym = pack.lookup_etymology("gem-pro/alpha-1").expect("alpha");
    let beta_etym = pack.lookup_etymology("gem-pro/beta-1").expect("beta");
    assert_eq!(
        alpha_etym.etymology().root_nodes,
        beta_etym.etymology().root_nodes
    );

    let (alpha_tree, alpha_trunc) = alpha_etym.descendants_tree_bounded(64).expect("alpha tree");
    let (beta_tree, beta_trunc) = beta_etym.descendants_tree_bounded(64).expect("beta tree");
    assert!(!alpha_trunc && !beta_trunc);

    let check_tree = |tree: &[ResolvedDescendant], expected_page: &str| {
        assert_eq!(tree.len(), 1);
        let root = &tree[0];
        assert_eq!(root.term, "shared-root");
        assert!(matches!(
            &root.source,
            ResolvedSource::Wiktionary { page, .. } if page == expected_page
        ));
        let terms: Vec<&str> = root.children.iter().map(|c| c.term.as_str()).collect();
        assert_eq!(terms, vec!["dup", "other", "dup", "explicit"]);
        for c in &root.children[..3] {
            assert!(matches!(
                &c.source,
                ResolvedSource::Wiktionary { page, .. } if page == expected_page
            ));
        }
        assert!(matches!(
            &root.children[3].source,
            ResolvedSource::Work { work, locator } if work == "pokorny" && locator == "p. 100"
        ));
    };

    check_tree(&alpha_tree, "alpha");
    check_tree(&beta_tree, "beta");
}

struct XorShift64(u64);

impl XorShift64 {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn range(&mut self, upper: usize) -> usize {
        if upper == 0 {
            0
        } else {
            (self.next() as usize) % upper
        }
    }
}

fn count_descendants(nodes: &[ResolvedDescendant]) -> usize {
    let mut total = 0usize;
    for n in nodes {
        total += 1 + count_descendants(&n.children);
    }
    total
}

#[test]
fn deterministic_mutation_fuzz_never_panics() {
    let base = PackWriter::write(&sample_input()).expect("write base");
    let header = PackHeader::decode(&base).expect("header");
    let count = header.section_count as usize;
    let table_end = HEADER_SIZE + count * SECTION_ENTRY_SIZE;
    let section_ranges: Vec<(SectionKind, usize, std::ops::Range<usize>)> = (0..count)
        .filter_map(|i| {
            let dir_off = HEADER_SIZE + i * SECTION_ENTRY_SIZE;
            let entry = SectionEntry::decode(
                &base[dir_off..dir_off + SECTION_ENTRY_SIZE],
                table_end,
                base.len(),
            )
            .ok()?;
            let kind = entry.kind?;
            Some((kind, dir_off, entry.byte_range().ok()?))
        })
        .collect();

    let mut rng = XorShift64(0x5755_5244_4156_3230);
    for iter in 0..500usize {
        let mut mutated = base.clone();
        let mode = iter % 4;
        if mode == 0 {
            // Single-byte flip anywhere in pack.
            let pos = rng.range(mutated.len());
            mutated[pos] ^= (rng.next() as u8).max(1);
        } else if mode == 1 {
            // Multi-byte overwrite anywhere in pack.
            let start = rng.range(mutated.len());
            let len = (rng.range(16) + 1).min(mutated.len() - start);
            for b in &mut mutated[start..start + len] {
                *b = rng.next() as u8;
            }
        } else if mode == 2 {
            // Truncation.
            let new_len = rng.range(mutated.len());
            mutated.truncate(new_len);
        } else {
            // Section payload mutation with recalculated SHA-256 so deep decoders run.
            let (_, dir_off, range) = &section_ranges[rng.range(section_ranges.len())];
            if !range.is_empty() {
                let rel = rng.range(range.len());
                mutated[range.start + rel] ^= (rng.next() as u8).max(1);
                let digest: [u8; 32] = Sha256::digest(&mutated[range.clone()]).into();
                mutated[dir_off + 24..dir_off + 56].copy_from_slice(&digest);
            }
        }

        let _ = Pack::verify_bytes(&mutated);
        if let Ok(pack) = Pack::open(Arc::from(mutated)) {
            let _ = pack.verify();
            let _ = pack.entry("gem-pro/swerda-1");
            let _ = pack.lookup("gem-pro/swerda-1");
            let _ = pack.lookup("gem-pro/old-swerda-1");
            let _ = pack.forms("gem-pro/swerda-1");
            let _ = pack.lookup_forms("gem-pro/swerda-1");
            let _ = pack.etymology("gem-pro/swerda-1");
            if let Ok(etym) = pack.lookup_etymology("gem-pro/swerda-1") {
                let _ = etym.descendants_tree_bounded(64);
            }
            let _ = pack.search(&wurda_lexicon::SearchQuery::new("sword"));
            let _ = pack.search(&wurda_lexicon::SearchQuery::new("swerda"));
            let _ = pack.by_lemma("swerdą");
            let _ = pack.by_form("swerdą");
            let _ = pack.by_rune_key("elder-futhark.early@1:swerda");
            let _ = pack.name_elements(Position::First);
            let _ = pack.walk_etymology("gem-pro/swerda-1", 4);
        }
    }
}
