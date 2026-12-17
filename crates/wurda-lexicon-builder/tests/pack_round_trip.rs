//! Integration tests for round-trip pack writing, reading, versioning, and error handling.

use std::collections::BTreeMap;
use std::sync::Arc;

use sha2::{Digest, Sha256};
use wurda_lexicon::{
    AffixKind, EtymologyRelation, FormOrigin, Gender, HEADER_SIZE, NameKind, OverrideKind, Pack,
    PackError, PackHeader, PackSource, Pos, Position, RedirectRecord, RedirectTarget, Resolution,
    ReviewStatus, SECTION_ENTRY_SIZE, SectionEntry, SectionKind,
};
use wurda_lexicon_builder::{
    DescendantInput, EntryInput, EtymologyInput, EtymologyLinkInput, FormInput, FormOverrideInput,
    GlossInput, NameInput, PackInput, PackMetaInput, PackWriter, ReviewInput, SenseInput,
    SourceInput, WiktionaryFormInput, WriterError,
};

fn wiktionary_source(page: &str) -> SourceInput {
    SourceInput::Wiktionary {
        page: page.to_owned(),
        url: format!("https://en.wiktionary.org/wiki/Reconstruction:Proto-Germanic/{page}"),
        dump_date: "2026-10-01".to_owned(),
    }
}

fn sample_pack_input() -> PackInput {
    let mut orthography_majors = BTreeMap::new();
    orthography_majors.insert("gem-pro.elder-futhark".to_owned(), 1);

    PackInput {
        meta: PackMetaInput {
            data_version: "2027.01.15-1".to_owned(),
            languages: vec!["gem-pro".to_owned()],
            sources: vec![PackSource {
                id: "wiktionary-2026-10-01".to_owned(),
                name: "English Wiktionary via kaikki.org".to_owned(),
                licence: "CC BY-SA 4.0".to_owned(),
                url: "https://kaikki.org".to_owned(),
                attribution: "Wiktionary contributors (CC BY-SA 4.0)".to_owned(),
            }],
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: "Wurda Lexicon contributors and Wiktionary (CC BY-SA 4.0)".to_owned(),
            builder_version: "0.1.0".to_owned(),
            alphabet_rule_pack: Some("elder-futhark-1.0".to_owned()),
            morphology_table_pack: Some("gem-pro-1.0".to_owned()),
            orthography_majors,
        },
        entries: vec![
            EntryInput {
                id: "gem-pro/swerda-1".to_owned(),
                lang: "gem-pro".to_owned(),
                lemma: "swerdą".to_owned(),
                pos: Pos::Noun,
                affix: None,
                gender: Some(Gender::Neut),
                class: Some("a-stem".to_owned()),
                stems: vec![],
                overrides: vec![],
                senses: vec![
                    SenseInput {
                        id: "s1".to_owned(),
                        glosses: vec![GlossInput {
                            lang: "en".to_owned(),
                            text: "sword".to_owned(),
                            source: wiktionary_source("swerdą"),
                            review: ReviewInput {
                                status: ReviewStatus::Verified,
                                by: Some("expert-1".to_owned()),
                                date: Some("2027-01-12".to_owned()),
                            },
                        }],
                        tags: vec!["weapon".to_owned()],
                    },
                    SenseInput {
                        id: "s2".to_owned(),
                        glosses: vec![GlossInput {
                            lang: "en".to_owned(),
                            text: "blade".to_owned(),
                            source: SourceInput::Work {
                                work: "kroonen-2013".to_owned(),
                                locator: "p. 499".to_owned(),
                            },
                            review: ReviewInput {
                                status: ReviewStatus::Reviewed,
                                by: Some("andskur".to_owned()),
                                date: Some("2027-01-10".to_owned()),
                            },
                        }],
                        tags: vec!["figurative".to_owned()],
                    },
                ],
                name: None,
                wiktionary_forms: vec![WiktionaryFormInput {
                    slot: "Nom.Sg".to_owned(),
                    form: "swerdą".to_owned(),
                }],
                rune_keys: vec!["elder.s.w.e.r.d.a".to_owned()],
                sources: vec![wiktionary_source("swerdą")],
                review: ReviewInput {
                    status: ReviewStatus::Verified,
                    by: Some("expert-1".to_owned()),
                    date: Some("2027-01-12".to_owned()),
                },
                forms: vec![
                    FormInput {
                        slot: "Nom.Sg".to_owned(),
                        form: "swerdą".to_owned(),
                        origin: FormOrigin::Generated,
                        rune_keys: vec!["elder.s.w.e.r.d.a".to_owned()],
                    },
                    FormInput {
                        slot: "Dat.Pl".to_owned(),
                        form: "swerdamaz".to_owned(),
                        origin: FormOrigin::Overridden,
                        rune_keys: vec!["elder.s.w.e.r.d.a.m.a.z".to_owned()],
                    },
                ],
                etymology: EtymologyInput {
                    text: Some("From PIE *swerdhom.".to_owned()),
                    links: vec![EtymologyLinkInput {
                        relation: EtymologyRelation::Inherited,
                        lang: "ine-pro".to_owned(),
                        term: "*swerdhom".to_owned(),
                        gloss: Some("cutting tool".to_owned()),
                        target_id: None,
                        source: Some(wiktionary_source("swerdą")),
                        review: None,
                    }],
                    descendants: vec![DescendantInput {
                        lang: "non".to_owned(),
                        term: "sverð".to_owned(),
                        target_id: None,
                        uncertain: false,
                        source: None,
                        review: None,
                    }],
                },
            },
            EntryInput {
                id: "gem-pro/hildiz-1".to_owned(),
                lang: "gem-pro".to_owned(),
                lemma: "hildiz".to_owned(),
                pos: Pos::Noun,
                affix: None,
                gender: Some(Gender::Fem),
                class: Some("i-stem".to_owned()),
                stems: vec![],
                overrides: vec![],
                senses: vec![SenseInput {
                    id: "s1".to_owned(),
                    glosses: vec![GlossInput {
                        lang: "en".to_owned(),
                        text: "battle".to_owned(),
                        source: wiktionary_source("hildiz"),
                        review: ReviewInput {
                            status: ReviewStatus::Imported,
                            by: None,
                            date: None,
                        },
                    }],
                    tags: vec![],
                }],
                name: Some(NameInput {
                    kind: NameKind::Element,
                    positions: vec![Position::First, Position::Second],
                    compounding_stem: Some("hildi".to_owned()),
                    gender: Some(Gender::Fem),
                    sources: vec![SourceInput::Inscription {
                        inscription: "gallehus-horn".to_owned(),
                    }],
                }),
                wiktionary_forms: vec![],
                rune_keys: vec!["elder.h.i.l.d.i.z".to_owned()],
                sources: vec![wiktionary_source("hildiz")],
                review: ReviewInput {
                    status: ReviewStatus::Reviewed,
                    by: Some("andskur".to_owned()),
                    date: Some("2027-01-10".to_owned()),
                },
                forms: vec![FormInput {
                    slot: "Nom.Sg".to_owned(),
                    form: "hildiz".to_owned(),
                    origin: FormOrigin::Generated,
                    rune_keys: vec!["elder.h.i.l.d.i.z".to_owned()],
                }],
                etymology: EtymologyInput::default(),
            },
            EntryInput {
                id: "gem-pro/gastiz-1".to_owned(),
                lang: "gem-pro".to_owned(),
                lemma: "gastiz".to_owned(),
                pos: Pos::Noun,
                affix: None,
                gender: Some(Gender::Masc),
                class: Some("i-stem".to_owned()),
                stems: vec![],
                overrides: vec![],
                senses: vec![SenseInput {
                    id: "s1".to_owned(),
                    glosses: vec![GlossInput {
                        lang: "en".to_owned(),
                        text: "guest".to_owned(),
                        source: wiktionary_source("gastiz"),
                        review: ReviewInput {
                            status: ReviewStatus::Imported,
                            by: None,
                            date: None,
                        },
                    }],
                    tags: vec![],
                }],
                name: Some(NameInput {
                    kind: NameKind::Element,
                    positions: vec![Position::Second],
                    compounding_stem: Some("gasti".to_owned()),
                    gender: Some(Gender::Masc),
                    sources: vec![SourceInput::Inscription {
                        inscription: "gallehus-horn".to_owned(),
                    }],
                }),
                wiktionary_forms: vec![],
                rune_keys: vec![],
                sources: vec![wiktionary_source("gastiz")],
                review: ReviewInput {
                    status: ReviewStatus::Reviewed,
                    by: Some("andskur".to_owned()),
                    date: Some("2027-01-10".to_owned()),
                },
                forms: vec![],
                etymology: EtymologyInput::default(),
            },
            EntryInput {
                id: "gem-pro/berana-1".to_owned(),
                lang: "gem-pro".to_owned(),
                lemma: "beraną".to_owned(),
                pos: Pos::Verb,
                affix: Some(AffixKind::Infix),
                gender: None,
                class: Some("strong-4".to_owned()),
                stems: vec![
                    "ber".to_owned(),
                    "bar".to_owned(),
                    "bēr".to_owned(),
                    "bur".to_owned(),
                ],
                overrides: vec![FormOverrideInput {
                    kind: OverrideKind::Form,
                    slot: "Pres.Ind.1Sg".to_owned(),
                    form: Some("berō".to_owned()),
                }],
                senses: vec![],
                name: None,
                wiktionary_forms: vec![],
                rune_keys: vec![],
                sources: vec![wiktionary_source("beraną")],
                review: ReviewInput {
                    status: ReviewStatus::Imported,
                    by: None,
                    date: None,
                },
                forms: vec![FormInput {
                    slot: "Pres.Ind.1Sg".to_owned(),
                    form: "berō".to_owned(),
                    origin: FormOrigin::Overridden,
                    rune_keys: vec!["elder.b.e.r.o".to_owned()],
                }],
                etymology: EtymologyInput::default(),
            },
        ],
        redirects: vec![
            RedirectRecord {
                old_id: "gem-pro/swerdam-1".to_owned(),
                target: RedirectTarget::Redirect("gem-pro/swerda-1".to_owned()),
            },
            RedirectRecord {
                old_id: "gem-pro/old-1".to_owned(),
                target: RedirectTarget::Retired,
            },
        ],
    }
}

#[test]
fn round_trip_pack_is_deterministic_and_complete() {
    let input = sample_pack_input();
    let bytes1 = PackWriter::write(&input).expect("pack write should succeed");
    let bytes2 = PackWriter::write(&input).expect("second pack write should succeed");
    assert_eq!(bytes1, bytes2, "pack writer must be byte-identical");

    let pack = Pack::open(Arc::from(bytes1)).expect("pack open should succeed");
    pack.verify().expect("section hashes should verify");

    assert_eq!(pack.header().major, 1);
    assert_eq!(pack.header().minor, 0);
    assert_eq!(pack.header().section_count, 13);
    assert_eq!(pack.entry_count(), 4);
    for section in pack.sections() {
        assert_eq!(section.offset % 16, 0, "section must be 16-byte aligned");
    }

    let meta = pack.meta();
    assert_eq!(meta.data_version, "2027.01.15-1");
    assert_eq!(meta.licence, "CC BY-SA 4.0");
    assert_eq!(meta.counts.entries, 4);
    assert_eq!(meta.counts.senses, 4);
    assert_eq!(meta.counts.forms, 4);
    assert_eq!(meta.counts.names, 2);
    assert_eq!(meta.counts.redirects, 2);
    assert_eq!(meta.counts.etymology_links, 1);
    assert_eq!(meta.counts.descendants, 1);

    let swerda = pack.entry("gem-pro/swerda-1").expect("swerda must exist");
    assert_eq!(swerda.id(), "gem-pro/swerda-1");
    assert_eq!(swerda.lemma(), "swerdą");
    assert_eq!(swerda.lang(), Some("gem-pro"));
    assert_eq!(swerda.class(), Some("a-stem"));
    let owned = swerda.to_owned().expect("entry deserialize should succeed");
    assert_eq!(owned.senses.len(), 2);
    assert_eq!(owned.senses[0].glosses[0].text, "sword");
    assert_eq!(pack.string(owned.senses[0].tags[0]), Some("weapon"));
    assert_eq!(owned.rune_keys, vec!["elder.s.w.e.r.d.a"]);

    let forms = pack
        .forms("gem-pro/swerda-1")
        .expect("forms view must exist")
        .to_owned()
        .expect("forms deserialize should succeed");
    assert_eq!(forms.rows.len(), 2);
    assert_eq!(forms.rows[0].form, "swerdą");
    assert_eq!(forms.rows[1].form, "swerdamaz");
    assert_eq!(forms.rows[1].origin, FormOrigin::Overridden);

    let etym = pack
        .etymology("gem-pro/swerda-1")
        .expect("etymology view must exist")
        .to_owned()
        .expect("etymology deserialize should succeed");
    assert_eq!(etym.text.as_deref(), Some("From PIE *swerdhom."));
    assert_eq!(etym.links.len(), 1);
    assert_eq!(etym.links[0].term, "*swerdhom");
    assert_eq!(etym.descendants.len(), 1);
    assert_eq!(etym.descendants[0].term, "sverð");

    // Redirects and retired IDs.
    assert!(matches!(
        pack.resolve("gem-pro/swerda-1"),
        Resolution::Found { .. }
    ));
    assert_eq!(
        pack.resolve("gem-pro/swerdam-1"),
        Resolution::Redirected {
            to: "gem-pro/swerda-1".to_owned()
        }
    );
    assert_eq!(
        pack.entry("gem-pro/swerdam-1").map(|e| e.id().to_owned()),
        Some("gem-pro/swerda-1".to_owned())
    );
    assert_eq!(pack.resolve("gem-pro/old-1"), Resolution::Retired);
    assert!(pack.entry("gem-pro/old-1").is_none());
    assert_eq!(pack.resolve("gem-pro/missing-1"), Resolution::NotFound);

    // Name elements by position.
    let first = pack.name_elements(Position::First);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].id, "gem-pro/hildiz-1");
    let second = pack.name_elements(Position::Second);
    assert_eq!(second.len(), 2);
    assert_eq!(second[0].id, "gem-pro/gastiz-1");
    assert_eq!(second[1].id, "gem-pro/hildiz-1");

    // Lemma, form, rune key, and gloss indexes.
    for query in ["swerda", "swerdą", "*swerdą"] {
        let hits = pack.by_lemma(query);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "gem-pro/swerda-1");
    }

    let form_hits = pack.by_form("swerdamaz");
    assert_eq!(form_hits.len(), 1);
    assert_eq!(form_hits[0].entry.id, "gem-pro/swerda-1");
    assert_eq!(form_hits[0].slot, "Dat.Pl");
    assert_eq!(form_hits[0].origin, FormOrigin::Overridden);

    let rune_hits = pack.by_rune_key("elder.b.e.r.o");
    assert_eq!(rune_hits.len(), 1);
    assert_eq!(rune_hits[0].entry.id, "gem-pro/berana-1");
    assert_eq!(rune_hits[0].slot, "Pres.Ind.1Sg");

    let gloss_hits = pack.gloss_postings("sword");
    assert_eq!(gloss_hits.len(), 1);
    assert_eq!(gloss_hits[0].flags, 1);
}

#[test]
fn rejects_unsupported_major_version() {
    let bytes = PackWriter::write(&sample_pack_input()).expect("write should succeed");
    for unsupported in [0u16, 2u16, 99u16] {
        let mut mutated = bytes.clone();
        mutated[8..10].copy_from_slice(&unsupported.to_le_bytes());
        let err = Pack::open(Arc::from(mutated)).expect_err("must reject unsupported major");
        assert_eq!(err.code(), "pack_major");
        assert!(matches!(
            err,
            PackError::UnsupportedMajor {
                found,
                supported: 1
            } if found == unsupported
        ));
    }
}

#[test]
fn accepts_newer_minor_with_unknown_optional_section() {
    let orig = PackWriter::write(&sample_pack_input()).expect("write should succeed");
    let orig_header = PackHeader::decode(&orig).expect("header valid");
    assert_eq!(orig_header.section_count, 13);

    // Rebuild with one extra unknown section kind (99) and minor = 1.
    let extra_payload = b"future-optional-section";
    let new_count = orig_header.section_count + 1;
    let old_table_end = HEADER_SIZE + (orig_header.section_count as usize) * SECTION_ENTRY_SIZE;
    let new_table_end = HEADER_SIZE + (new_count as usize) * SECTION_ENTRY_SIZE;
    // Pad difference between old and new section tables so section offsets stay 16-byte aligned.
    let old_first_section_start = wurda_lexicon::format::align_up_16(old_table_end);
    let new_first_section_start = wurda_lexicon::format::align_up_16(new_table_end);
    let shift = new_first_section_start - old_first_section_start;

    let mut rebuilt = vec![0u8; new_first_section_start];
    rebuilt.extend_from_slice(&orig[old_first_section_start..]);
    rebuilt.resize(wurda_lexicon::format::align_up_16(rebuilt.len()), 0);
    let extra_offset = rebuilt.len() as u64;
    rebuilt.extend_from_slice(extra_payload);

    let new_header = PackHeader {
        major: 1,
        minor: 1,
        flags: 0,
        section_count: new_count,
    };
    rebuilt[0..HEADER_SIZE].copy_from_slice(&new_header.encode());

    for idx in 0..orig_header.section_count as usize {
        let old_off = HEADER_SIZE + idx * SECTION_ENTRY_SIZE;
        let mut entry = SectionEntry::decode(
            &orig[old_off..old_off + SECTION_ENTRY_SIZE],
            old_table_end,
            orig.len(),
        )
        .expect("old entry valid");
        entry.offset += shift as u64;
        let new_off = HEADER_SIZE + idx * SECTION_ENTRY_SIZE;
        rebuilt[new_off..new_off + SECTION_ENTRY_SIZE].copy_from_slice(&entry.encode());
    }

    let extra_hash: [u8; 32] = Sha256::digest(extra_payload).into();
    let extra_entry = SectionEntry {
        kind_raw: 99,
        kind: SectionKind::from_u32(99),
        flags: 0,
        offset: extra_offset,
        length: extra_payload.len() as u64,
        sha256: extra_hash,
    };
    let extra_dir_off = HEADER_SIZE + (orig_header.section_count as usize) * SECTION_ENTRY_SIZE;
    rebuilt[extra_dir_off..extra_dir_off + SECTION_ENTRY_SIZE]
        .copy_from_slice(&extra_entry.encode());

    let pack = Pack::open(Arc::from(rebuilt)).expect("newer minor with unknown section must open");
    assert_eq!(pack.header().minor, 1);
    pack.verify()
        .expect("verify must check unknown sections too");
    assert_eq!(
        pack.entry("gem-pro/swerda-1").map(|e| e.lemma().to_owned()),
        Some("swerdą".to_owned())
    );
}

#[test]
fn rejects_corrupt_truncated_misaligned_and_tampered_packs() {
    let bytes = PackWriter::write(&sample_pack_input()).expect("write should succeed");

    // 1. Bad magic.
    let mut bad_magic = bytes.clone();
    bad_magic[0] = b'X';
    let err = Pack::open(Arc::from(bad_magic)).expect_err("bad magic must fail");
    assert_eq!(err.code(), "pack_magic");

    // 2. Truncated pack.
    let truncated = bytes[..bytes.len() / 2].to_vec();
    let err = Pack::open(Arc::from(truncated)).expect_err("truncated pack must fail");
    assert_eq!(err.code(), "pack_bounds");

    // 3. Misaligned section offset.
    let mut misaligned = bytes.clone();
    let off_pos = HEADER_SIZE + 8;
    let orig_offset = u64::from_le_bytes(misaligned[off_pos..off_pos + 8].try_into().unwrap());
    misaligned[off_pos..off_pos + 8].copy_from_slice(&(orig_offset + 1).to_le_bytes());
    let err = Pack::open(Arc::from(misaligned)).expect_err("misaligned section must fail");
    assert_eq!(err.code(), "pack_bounds");

    // 4. Hash mismatch caught by verify.
    let mut bad_hash = bytes.clone();
    let hash_pos = HEADER_SIZE + 24;
    bad_hash[hash_pos] ^= 0xff;
    let pack = Pack::open(Arc::from(bad_hash)).expect("open does not check section sha256");
    let err = pack.verify().expect_err("verify must catch hash mismatch");
    assert_eq!(err.code(), "pack_hash");

    // 5. Corrupt archive payload caught on open.
    let mut bad_archive = bytes;
    let table_end = HEADER_SIZE + 13 * SECTION_ENTRY_SIZE;
    let entries_dir = HEADER_SIZE + 2 * SECTION_ENTRY_SIZE;
    let entries_entry = SectionEntry::decode(
        &bad_archive[entries_dir..entries_dir + SECTION_ENTRY_SIZE],
        table_end,
        bad_archive.len(),
    )
    .expect("entries dir valid");
    let corrupt_idx = entries_entry.offset as usize + 4;
    bad_archive[corrupt_idx] ^= 0xff;
    let err = Pack::open(Arc::from(bad_archive)).expect_err("corrupt rkyv archive must fail");
    assert_eq!(err.code(), "pack_archive");
}

#[test]
fn writer_rejects_duplicate_ids_and_conflicting_redirects() {
    let mut dup_input = sample_pack_input();
    let cloned = dup_input.entries[0].clone();
    dup_input.entries.push(cloned);
    let err = PackWriter::write(&dup_input).expect_err("duplicate ID must fail");
    assert!(matches!(err, WriterError::DuplicateId(_)));

    let mut conflict_input = sample_pack_input();
    conflict_input.redirects.push(RedirectRecord {
        old_id: "gem-pro/swerda-1".to_owned(),
        target: RedirectTarget::Retired,
    });
    let err = PackWriter::write(&conflict_input)
        .expect_err("redirect conflicting with active ID must fail");
    assert!(matches!(err, WriterError::ConflictingRedirect(_)));
}
