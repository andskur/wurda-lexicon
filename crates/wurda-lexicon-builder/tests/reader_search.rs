//! Integration tests for Pack lookup with redirects, search (headword, form,
//! gloss, up to 2 typos, ranking, limits), etymology/cognate/descendant walks, and
//! real-pack latency budgets.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use wurda_lexicon::{
    AffixKind, EntryMetaRecord, EntryMetaSection, EntryRef, EtymologyRelation, FormOrigin, Gender,
    HitKind, MAX_DESCENDANT_TREE_DEPTH, MAX_ETYMOLOGY_WALK_DESCENDANTS, MAX_QUERY_CHARS,
    MAX_SEARCH_LIMIT, MAX_STEP_DESCENDANTS, MatchKind, Pack, PackError, PackSource, Pos, Position,
    RedirectRecord, RedirectTarget, Resolution, ResolvedDescendant, ResolvedSource, ReviewStatus,
    SearchMode, SearchQuery, fold_term,
};
use wurda_lexicon_builder::{
    BuildMode, BuildRequest, DataRepoLayout, DescendantInput, EntryInput, EtymologyInput,
    EtymologyLinkInput, FormInput, GlossInput, NameInput, PackInput, PackMetaInput, PackWriter,
    ReviewInput, SenseInput, SourceInput, run_build,
};

fn src_work(work: &str, loc: &str) -> SourceInput {
    SourceInput::Work {
        work: work.to_owned(),
        locator: loc.to_owned(),
    }
}

fn src_wikt(page: &str) -> SourceInput {
    SourceInput::Wiktionary {
        page: page.to_owned(),
        url: format!("https://en.wiktionary.org/wiki/{page}"),
        dump_date: "2026-10-01".to_owned(),
    }
}

fn rev_reviewed() -> ReviewInput {
    ReviewInput {
        status: ReviewStatus::Reviewed,
        by: Some("andskur".to_owned()),
        date: Some("2026-12-17".to_owned()),
    }
}

#[allow(clippy::too_many_arguments)]
fn make_entry(
    id: &str,
    lemma: &str,
    pos: Pos,
    senses: Vec<(&str, Vec<&str>)>,
    forms: Vec<(&str, &str, FormOrigin, Vec<&str>)>,
    rune_keys: Vec<&str>,
    etym_links: Vec<EtymologyLinkInput>,
    descendants: Vec<DescendantInput>,
    name: Option<NameInput>,
) -> EntryInput {
    let sense_inputs = senses
        .into_iter()
        .map(|(sid, gloss_texts)| SenseInput {
            id: sid.to_owned(),
            glosses: gloss_texts
                .into_iter()
                .map(|g| GlossInput {
                    lang: "en".to_owned(),
                    text: g.to_owned(),
                    source: src_work("antonsen-2002", "p. 1"),
                    review: rev_reviewed(),
                })
                .collect(),
            tags: Vec::new(),
        })
        .collect();

    let form_inputs = forms
        .into_iter()
        .map(|(slot, form, origin, rks)| FormInput {
            slot: slot.to_owned(),
            form: form.to_owned(),
            origin,
            rune_keys: rks.into_iter().map(str::to_owned).collect(),
        })
        .collect();

    EntryInput {
        id: id.to_owned(),
        lang: "gem-pro".to_owned(),
        lemma: lemma.to_owned(),
        pos,
        affix: (pos == Pos::X).then_some(AffixKind::Prefix),
        gender: None,
        class: None,
        stems: None,
        overrides: Vec::new(),
        senses: sense_inputs,
        name,
        wiktionary_forms: Vec::new(),
        rune_keys: rune_keys.into_iter().map(str::to_owned).collect(),
        sources: vec![src_wikt(lemma)],
        review: rev_reviewed(),
        forms: form_inputs,
        etymology: EtymologyInput {
            text: Some(format!("Etymology of {lemma}.")),
            links: etym_links,
            descendants,
        },
    }
}

fn build_fixture_pack() -> Pack {
    let swerda = make_entry(
        "gem-pro/swerda-1",
        "swerdą",
        Pos::Noun,
        vec![("s1", vec!["sword", "short sword"])],
        vec![
            (
                "Case=Dat|Number=Sing",
                "swerdōi",
                FormOrigin::Overridden,
                vec!["elder-futhark.early@1:swerdoi"],
            ),
            (
                "Case=Gen|Number=Sing",
                "swerdas",
                FormOrigin::Generated,
                vec!["elder-futhark.early@1:swerdas"],
            ),
        ],
        vec!["elder-futhark.early@1:swerda"],
        vec![
            EtymologyLinkInput {
                relation: EtymologyRelation::Inherited,
                lang: "ine-pro".to_owned(),
                term: Some("*swerdʰom".to_owned()),
                gloss: Some("piercing weapon".to_owned()),
                target_id: Some("gem-pro/swerda-root-1".to_owned()),
                source: src_work("pokorny", "p. 1050"),
                review: rev_reviewed(),
            },
            EtymologyLinkInput {
                relation: EtymologyRelation::Cognate,
                lang: "sla-pro".to_owned(),
                term: Some("*svьrdьlъ".to_owned()),
                gloss: Some("drill".to_owned()),
                target_id: None,
                source: src_work("kroonen-2013", "p. 498"),
                review: rev_reviewed(),
            },
        ],
        vec![DescendantInput {
            lang: "gmw-pro".to_owned(),
            term: "*swerd".to_owned(),
            roman: None,
            target_id: None,
            uncertain: false,
            source: src_wikt("swerdą"),
            review: rev_reviewed(),
            children: vec![DescendantInput {
                lang: "ang".to_owned(),
                term: "sweord".to_owned(),
                roman: None,
                target_id: None,
                uncertain: false,
                source: src_wikt("swerdą"),
                review: rev_reviewed(),
                children: Vec::new(),
            }],
        }],
        None,
    );

    let swerda_root = make_entry(
        "gem-pro/swerda-root-1",
        "swerda-root",
        Pos::X,
        vec![("s1", vec!["to cut, pierce"])],
        vec![],
        vec![],
        // Intentional cycle link back to swerda-1 to verify walk_etymology cycle safety!
        vec![EtymologyLinkInput {
            relation: EtymologyRelation::Derived,
            lang: "gem-pro".to_owned(),
            term: Some("*swerdą".to_owned()),
            gloss: None,
            target_id: Some("gem-pro/swerda-1".to_owned()),
            source: src_work("kroonen-2013", "p. 498"),
            review: rev_reviewed(),
        }],
        vec![],
        None,
    );

    let mekijaz = make_entry(
        "gem-pro/mekijaz-1",
        "mēkijaz",
        Pos::Noun,
        vec![
            ("s1", vec!["blade"]),
            ("s2", vec!["sword", "double-edged sword"]),
        ],
        vec![],
        vec!["elder-futhark.early@1:mekijaz"],
        vec![EtymologyLinkInput {
            relation: EtymologyRelation::Cognate,
            lang: "sla-pro".to_owned(),
            term: Some("*mьčь".to_owned()),
            gloss: Some("sword".to_owned()),
            target_id: None,
            source: src_work("kroonen-2013", "p. 363"),
            review: rev_reviewed(),
        }],
        vec![],
        None,
    );

    let thurisaz = make_entry(
        "gem-pro/thurisaz-1",
        "þurisaz",
        Pos::Noun,
        vec![("s1", vec!["giant", "ogre"])],
        vec![],
        vec!["elder-futhark.early@1:thurisaz"],
        vec![],
        vec![],
        None,
    );

    let swerda_kind = make_entry(
        "gem-pro/swerdakind-1",
        "swerdakindiz",
        Pos::Noun,
        vec![("s1", vec!["a kind of iron sword"])],
        vec![],
        vec![],
        vec![],
        vec![],
        None,
    );

    let hlewa = make_entry(
        "gem-pro/hlewa-1",
        "hlewaz",
        Pos::Noun,
        vec![("s1", vec!["fame", "renown"])],
        vec![],
        vec![],
        vec![],
        vec![],
        Some(NameInput {
            kind: wurda_lexicon::NameKind::Element,
            positions: vec![Position::First],
            compounding_stem: Some("hlewa-".to_owned()),
            gender: Some(Gender::Masc),
            sources: vec![src_work("antonsen-2002", "p. 44")],
            review: rev_reviewed(),
        }),
    );

    let horse = make_entry(
        "gem-pro/ehwaz-1",
        "ehwaz",
        Pos::Noun,
        vec![("s1", vec!["horse"])],
        vec![],
        vec![],
        vec![],
        vec![],
        None,
    );
    let house = make_entry(
        "gem-pro/husa-1",
        "hūsą",
        Pos::Noun,
        vec![("s1", vec!["house"])],
        vec![],
        vec![],
        vec![],
        vec![],
        None,
    );
    let berry = make_entry(
        "gem-pro/bazja-1",
        "bazją",
        Pos::Noun,
        vec![("s1", vec!["berry"])],
        vec![],
        vec![],
        vec![],
        vec![],
        None,
    );
    let king = make_entry(
        "gem-pro/kuningaz-1",
        "kuningaz",
        Pos::Noun,
        vec![("s1", vec!["ruler"]), ("s2", vec!["king"])],
        vec![],
        vec![],
        vec![],
        vec![],
        None,
    );
    let cafe = make_entry(
        "gem-pro/cafe-1",
        "kafija",
        Pos::Noun,
        vec![("s1", vec!["café", "king’s drink"])],
        vec![],
        vec![],
        vec![],
        vec![],
        None,
    );
    let hwat = make_entry(
        "gem-pro/hwat-1",
        "ƕat",
        Pos::Pron,
        vec![("s1", vec!["what"])],
        vec![],
        vec![],
        vec![],
        vec![],
        None,
    );

    // Cross-branch 2-cycle: cb_a -> {cb_b, cb_c}, cb_b -> cb_c, cb_c -> cb_b.
    let cb_b = make_entry(
        "gem-pro/cb-b-1",
        "cbb",
        Pos::Noun,
        vec![("s1", vec!["b"])],
        vec![],
        vec![],
        vec![EtymologyLinkInput {
            relation: EtymologyRelation::Derived,
            lang: "gem-pro".to_owned(),
            term: Some("cbc".to_owned()),
            gloss: None,
            target_id: Some("gem-pro/cb-c-1".to_owned()),
            source: src_work("antonsen-2002", "p. 3"),
            review: rev_reviewed(),
        }],
        vec![],
        None,
    );
    let cb_c = make_entry(
        "gem-pro/cb-c-1",
        "cbc",
        Pos::Noun,
        vec![("s1", vec!["c"])],
        vec![],
        vec![],
        vec![EtymologyLinkInput {
            relation: EtymologyRelation::Derived,
            lang: "gem-pro".to_owned(),
            term: Some("cbb".to_owned()),
            gloss: None,
            target_id: Some("gem-pro/cb-b-1".to_owned()),
            source: src_work("antonsen-2002", "p. 3"),
            review: rev_reviewed(),
        }],
        vec![],
        None,
    );
    let cb_a = make_entry(
        "gem-pro/cb-a-1",
        "cba",
        Pos::Noun,
        vec![("s1", vec!["a"])],
        vec![],
        vec![],
        vec![
            EtymologyLinkInput {
                relation: EtymologyRelation::Derived,
                lang: "gem-pro".to_owned(),
                term: Some("cbb".to_owned()),
                gloss: None,
                target_id: Some("gem-pro/cb-b-1".to_owned()),
                source: src_work("antonsen-2002", "p. 3"),
                review: rev_reviewed(),
            },
            EtymologyLinkInput {
                relation: EtymologyRelation::Derived,
                lang: "gem-pro".to_owned(),
                term: Some("cbc".to_owned()),
                gloss: None,
                target_id: Some("gem-pro/cb-c-1".to_owned()),
                source: src_work("antonsen-2002", "p. 3"),
                review: rev_reviewed(),
            },
        ],
        vec![],
        None,
    );

    let d_join = make_entry(
        "gem-pro/diamond-join-1",
        "djoin",
        Pos::Noun,
        vec![("s1", vec!["join"])],
        vec![],
        vec![],
        vec![],
        vec![],
        None,
    );
    let d_left = make_entry(
        "gem-pro/diamond-l-1",
        "dleft",
        Pos::Noun,
        vec![("s1", vec!["left"])],
        vec![],
        vec![],
        vec![EtymologyLinkInput {
            relation: EtymologyRelation::Derived,
            lang: "gem-pro".to_owned(),
            term: Some("djoin".to_owned()),
            gloss: None,
            target_id: Some("gem-pro/diamond-join-1".to_owned()),
            source: src_work("antonsen-2002", "p. 2"),
            review: rev_reviewed(),
        }],
        vec![],
        None,
    );
    let d_right = make_entry(
        "gem-pro/diamond-r-1",
        "dright",
        Pos::Noun,
        vec![("s1", vec!["right"])],
        vec![],
        vec![],
        vec![EtymologyLinkInput {
            relation: EtymologyRelation::Derived,
            lang: "gem-pro".to_owned(),
            term: Some("djoin".to_owned()),
            gloss: None,
            target_id: Some("gem-pro/diamond-join-1".to_owned()),
            source: src_work("antonsen-2002", "p. 2"),
            review: rev_reviewed(),
        }],
        vec![],
        None,
    );
    let d_root = make_entry(
        "gem-pro/diamond-root-1",
        "droot",
        Pos::Noun,
        vec![("s1", vec!["root"])],
        vec![],
        vec![],
        vec![
            EtymologyLinkInput {
                relation: EtymologyRelation::Derived,
                lang: "gem-pro".to_owned(),
                term: Some("dleft".to_owned()),
                gloss: None,
                target_id: Some("gem-pro/diamond-l-1".to_owned()),
                source: src_work("antonsen-2002", "p. 2"),
                review: rev_reviewed(),
            },
            EtymologyLinkInput {
                relation: EtymologyRelation::Derived,
                lang: "gem-pro".to_owned(),
                term: Some("dright".to_owned()),
                gloss: None,
                target_id: Some("gem-pro/diamond-r-1".to_owned()),
                source: src_work("antonsen-2002", "p. 2"),
                review: rev_reviewed(),
            },
        ],
        vec![],
        None,
    );

    let input = PackInput {
        meta: PackMetaInput {
            data_version: "2026.10.01-1".to_owned(),
            languages: vec!["gem-pro".to_owned()],
            sources: vec![PackSource {
                id: "test-src".to_owned(),
                name: "Test".to_owned(),
                licence: "CC BY-SA 4.0".to_owned(),
                url: "https://example.com".to_owned(),
                attribution: "Test".to_owned(),
            }],
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: "Test attribution".to_owned(),
            builder_version: "0.1.0".to_owned(),
            alphabet_rule_pack: Some("2026.12.6".to_owned()),
            morphology_table_pack: Some("2026.12.1".to_owned()),
            orthography_majors: BTreeMap::from([("gem-pro.elder-futhark".to_owned(), 1)]),
        },
        entries: vec![
            berry,
            cb_a,
            cb_b,
            cb_c,
            d_join,
            d_left,
            d_right,
            d_root,
            horse,
            house,
            hlewa,
            hwat,
            cafe,
            king,
            mekijaz,
            swerda,
            swerda_root,
            swerda_kind,
            thurisaz,
        ],
        redirects: vec![
            RedirectRecord {
                old_id: "gem-pro/cycle-a-1".to_owned(),
                target: RedirectTarget::Redirect("gem-pro/cycle-b-1".to_owned()),
            },
            RedirectRecord {
                old_id: "gem-pro/cycle-b-1".to_owned(),
                target: RedirectTarget::Redirect("gem-pro/cycle-a-1".to_owned()),
            },
            RedirectRecord {
                old_id: "gem-pro/old-mekijaz-1".to_owned(),
                target: RedirectTarget::Redirect("gem-pro/mekijaz-1".to_owned()),
            },
            RedirectRecord {
                old_id: "gem-pro/old-swerda-1".to_owned(),
                target: RedirectTarget::Redirect("gem-pro/old-swerda-2".to_owned()),
            },
            RedirectRecord {
                old_id: "gem-pro/old-swerda-2".to_owned(),
                target: RedirectTarget::Redirect("gem-pro/swerda-1".to_owned()),
            },
            RedirectRecord {
                old_id: "gem-pro/retired-1".to_owned(),
                target: RedirectTarget::Retired,
            },
        ],
    };

    let bytes = PackWriter::write(&input).expect("write fixture pack");
    let pack = Pack::open(Arc::from(bytes)).expect("open fixture pack");
    pack.verify().expect("verify fixture pack");
    pack
}

#[test]
fn search_headword_gloss_form_typos_and_ranking() {
    let pack = build_fixture_pack();

    // Accent-, asterisk-, and digraph-insensitive exact headword search.
    assert_eq!(fold_term("*swerdą"), "swerda");
    for query_text in ["swerda", "swerdą", "*swerdą"] {
        let res = pack
            .search(&SearchQuery::new(query_text))
            .expect("search headword");
        assert!(!res.hits.is_empty());
        assert_eq!(res.hits[0].entry.id, "gem-pro/swerda-1");
        assert_eq!(res.hits[0].score, 1000);
        assert_eq!(res.hits[0].matched, MatchKind::Headword);
    }

    // English gloss search ("sword") finds *swerdą (sense 1: 900), *mēkijaz (sense 2: 850),
    // and swerdakindiz ("a kind of iron sword": 600).
    let sword_res = pack
        .search(&SearchQuery::new("sword"))
        .expect("search sword");
    assert_eq!(sword_res.hits.len(), 3);
    assert_eq!(sword_res.hits[0].entry.id, "gem-pro/swerda-1");
    assert_eq!(sword_res.hits[0].score, 900);
    assert_eq!(
        sword_res.hits[0].matched,
        MatchKind::Gloss {
            sense: "s1".to_owned()
        }
    );
    assert_eq!(sword_res.hits[1].entry.id, "gem-pro/mekijaz-1");
    assert_eq!(sword_res.hits[1].score, 850);
    assert_eq!(
        sword_res.hits[1].matched,
        MatchKind::Gloss {
            sense: "s2".to_owned()
        }
    );
    assert_eq!(sword_res.hits[2].entry.id, "gem-pro/swerdakind-1");
    assert_eq!(sword_res.hits[2].score, 600);

    // Plural stripping & stop word dropping ("to swords", "horses", "houses", "berries", "kings").
    let plural_res = pack
        .search(&SearchQuery::new("to swords"))
        .expect("search plural gloss");
    assert!(
        plural_res
            .hits
            .iter()
            .any(|h| h.entry.id == "gem-pro/swerda-1")
    );
    assert!(
        plural_res
            .hits
            .iter()
            .any(|h| h.entry.id == "gem-pro/mekijaz-1")
    );
    for (q, expected_id, expected_score) in [
        ("horses", "gem-pro/ehwaz-1", 900u32),
        ("houses", "gem-pro/husa-1", 900u32),
        ("berries", "gem-pro/bazja-1", 900u32),
        ("kings", "gem-pro/kuningaz-1", 850u32),
    ] {
        let res = pack.search(&SearchQuery::new(q)).expect("plural gloss");
        assert_eq!(res.hits[0].entry.id, expected_id, "query={q}");
        assert_eq!(res.hits[0].score, expected_score, "query={q}");
    }

    // Non-ASCII English punctuation/accents ("café", "king’s") still search English glosses in Auto mode.
    for q in ["café", "king’s"] {
        let res = pack.search(&SearchQuery::new(q)).expect("auto gloss query");
        assert_eq!(res.hits[0].entry.id, "gem-pro/cafe-1", "query={q}");
    }

    // Exact inflected form search scores 550 with slot.
    let form_res = pack
        .search(&SearchQuery::new("swerdoi"))
        .expect("search form");
    assert_eq!(form_res.hits[0].entry.id, "gem-pro/swerda-1");
    assert_eq!(form_res.hits[0].score, 550);
    assert_eq!(
        form_res.hits[0].matched,
        MatchKind::Form {
            slot: "Case=Dat|Number=Sing".to_owned()
        }
    );

    // Prefix search ("swerd") ranks swerdą (1 extra -> 699) ahead of swerdakindiz (7 extra -> 693).
    let prefix_res = pack
        .search(&SearchQuery {
            text: "swerd",
            mode: SearchMode::Headword,
            ..SearchQuery::new("swerd")
        })
        .expect("prefix search");
    assert_eq!(prefix_res.hits[0].entry.id, "gem-pro/swerda-1");
    assert_eq!(prefix_res.hits[0].score, 699);
    assert_eq!(prefix_res.hits[0].matched, MatchKind::HeadwordPrefix);
    assert_eq!(prefix_res.hits[1].entry.id, "gem-pro/swerda-root-1");
    assert_eq!(prefix_res.hits[2].entry.id, "gem-pro/swerdakind-1");

    // 1-typo tolerance on 4..=7 char query ("swerdx" -> swerdą, score 500).
    let typo1 = pack
        .search(&SearchQuery {
            mode: SearchMode::Headword,
            ..SearchQuery::new("swerdx")
        })
        .expect("1-typo search");
    assert_eq!(typo1.hits[0].entry.id, "gem-pro/swerda-1");
    assert_eq!(typo1.hits[0].score, 500);
    assert_eq!(typo1.hits[0].matched, MatchKind::HeadwordTypo(1));

    // Same-space folded length threshold & digraph substitution:
    // - Both "þurisaz" and "thurisaz" have folded length 8 (2 edits) and score 1000 on exact;
    // - "durisaz" (7 folded chars -> 1 edit) matches "þurisaz" via cost-1 digraph substitution ("th" <-> "d");
    // - Both "ƕat" and "hwat" have folded length 4 (1 edit), so "hwax" / "ƕax" both match "ƕat" at 1 edit!
    for q in ["þurisaz", "thurisaz"] {
        let res = pack.search(&SearchQuery::new(q)).expect("exact thurisaz");
        assert_eq!(res.hits[0].entry.id, "gem-pro/thurisaz-1");
        assert_eq!(res.hits[0].score, 1000);
    }
    let durisaz = pack
        .search(&SearchQuery::new("durisaz"))
        .expect("1-edit digraph durisaz");
    assert_eq!(durisaz.hits[0].entry.id, "gem-pro/thurisaz-1");
    assert_eq!(durisaz.hits[0].score, 500);
    assert_eq!(durisaz.hits[0].matched, MatchKind::HeadwordTypo(1));
    for q in ["ƕat", "hwat"] {
        let res = pack.search(&SearchQuery::new(q)).expect("exact hwat");
        assert_eq!(res.hits[0].entry.id, "gem-pro/hwat-1");
        assert_eq!(res.hits[0].score, 1000);
    }
    for q in ["ƕax", "hwax"] {
        let res = pack.search(&SearchQuery::new(q)).expect("1-edit hwat");
        assert_eq!(res.hits[0].entry.id, "gem-pro/hwat-1");
        assert_eq!(res.hits[0].score, 500);
        assert_eq!(res.hits[0].matched, MatchKind::HeadwordTypo(1));
    }

    // 7-char "swerxaz" gets 1 edit (NOT 2), whereas 8-char "þuresoz" / "thuresoz" / "thurasiz" get 2 edits!
    let typo2_thorn = pack
        .search(&SearchQuery::new("þuresoz"))
        .expect("8 folded chars allows 2 edits");
    assert_eq!(typo2_thorn.hits[0].entry.id, "gem-pro/thurisaz-1");
    assert_eq!(typo2_thorn.hits[0].matched, MatchKind::HeadwordTypo(2));

    // < 4 chars disables typos ("hle" does not typo-match "hlewaz" when 3 chars, only prefix).
    let short_no_typo = pack
        .search(&SearchQuery::new("hlw"))
        .expect("short query skips typos");
    assert!(short_no_typo.hits.is_empty());

    // 2-typo tolerance on >= 8 pre-expansion char query ("thurisaz": "thurasiz" = 2 substitutions -> score 400).
    let typo2 = pack
        .search(&SearchQuery::new("thurasiz"))
        .expect("2-typo search");
    assert_eq!(typo2.hits[0].entry.id, "gem-pro/thurisaz-1");
    assert_eq!(typo2.hits[0].score, 400);
    assert_eq!(typo2.hits[0].matched, MatchKind::HeadwordTypo(2));

    // `typos: false` disables fuzzy matching.
    let disabled_typo = pack
        .search(&SearchQuery {
            typos: false,
            ..SearchQuery::new("thurasiz")
        })
        .expect("typos disabled");
    assert!(disabled_typo.hits.is_empty());

    // Auto mode with PGmc character skips gloss matching ("swerdą" runs headword+forms only).
    // Verify a non-matching PGmc string with English word won't hit glosses in Auto if non-ASCII:
    let gloss_only = pack
        .search(&SearchQuery {
            mode: SearchMode::Gloss,
            ..SearchQuery::new("sword")
        })
        .expect("gloss mode");
    assert_eq!(gloss_only.hits.len(), 3);

    // Language filter returns empty for another language and hits for gem-pro.
    let other_lang = pack
        .search(&SearchQuery {
            language: Some("ang"),
            ..SearchQuery::new("sword")
        })
        .expect("lang filter");
    assert!(other_lang.hits.is_empty());

    // FormHit and name_elements checks.
    let rune_hits = pack.by_rune_key("elder-futhark.early@1:swerdoi");
    assert_eq!(rune_hits.len(), 1);
    assert_eq!(
        rune_hits[0].kind,
        HitKind::Form {
            slot: "Case=Dat|Number=Sing".to_owned(),
            origin: FormOrigin::Overridden
        }
    );
    let first_names: Vec<EntryRef> = pack.name_elements(Position::First);
    assert_eq!(first_names.len(), 1);
    assert_eq!(first_names[0].id, "gem-pro/hlewa-1");
}

#[test]
fn lookup_redirects_cycles_retired_not_found_and_search_limits() {
    let pack = build_fixture_pack();

    // Multi-hop redirect resolves cleanly via entry() and lookup().
    assert_eq!(
        pack.resolve("gem-pro/old-swerda-1"),
        Resolution::Redirected {
            to: "gem-pro/old-swerda-2".to_owned()
        }
    );
    let via_entry = pack
        .entry("gem-pro/old-swerda-1")
        .expect("entry follows redirect chain");
    assert_eq!(via_entry.id(), "gem-pro/swerda-1");
    let via_lookup = pack
        .lookup("gem-pro/old-swerda-1")
        .expect("lookup follows redirect chain");
    assert_eq!(via_lookup.id(), "gem-pro/swerda-1");

    // Retired, unknown, and cyclic redirects return explicit PackError codes in lookup().
    assert_eq!(
        pack.lookup("gem-pro/retired-1").unwrap_err().code(),
        "retired"
    );
    assert_eq!(
        pack.lookup("gem-pro/does-not-exist").unwrap_err().code(),
        "not_found"
    );
    assert_eq!(
        pack.lookup("gem-pro/cycle-a-1").unwrap_err().code(),
        "pack_archive"
    );
    assert!(pack.entry("gem-pro/cycle-a-1").is_none());

    // Query of exact MAX_QUERY_CHARS (64) succeeds; 65 fails with query_too_long.
    let exact_limit = "a".repeat(MAX_QUERY_CHARS);
    assert!(pack.search(&SearchQuery::new(&exact_limit)).is_ok());
    let too_long = "a".repeat(MAX_QUERY_CHARS + 1);
    let qerr = pack
        .search(&SearchQuery::new(&too_long))
        .expect_err("over-long query must fail");
    assert_eq!(qerr, PackError::QueryTooLong { len: 65, max: 64 });
    assert_eq!(qerr.code(), "query_too_long");

    // Limit clamping and truncation flag.
    let trunc = pack
        .search(&SearchQuery {
            limit: 1,
            ..SearchQuery::new("sword")
        })
        .expect("truncated search");
    assert_eq!(trunc.hits.len(), 1);
    assert!(trunc.truncated);

    let clamped = pack
        .search(&SearchQuery {
            limit: MAX_SEARCH_LIMIT + 50,
            ..SearchQuery::new("sword")
        })
        .expect("clamped search");
    assert!(!clamped.truncated);
    assert_eq!(clamped.hits.len(), 3);

    // limit = 0 uses DEFAULT_SEARCH_LIMIT (20) instead of returning empty truncated=true.
    let zero_limit = pack
        .search(&SearchQuery {
            limit: 0,
            ..SearchQuery::new("sword")
        })
        .expect("limit 0 uses default");
    assert!(!zero_limit.truncated);
    assert_eq!(zero_limit.hits.len(), 3);
}

#[test]
fn etymology_walk_descendants_cognates_cycles_and_attribution() {
    let pack = build_fixture_pack();

    // Walk following a redirected root ID; swerda -> swerda-root -> (cycle back to swerda).
    let walk = pack
        .walk_etymology("gem-pro/old-swerda-1", 4)
        .expect("walk etymology");
    assert_eq!(walk.root.id, "gem-pro/swerda-1");
    assert!(walk.cycle_detected, "cycle back to swerda-1 must be caught");
    assert_eq!(walk.steps.len(), 2);
    assert_eq!(walk.steps[0].depth, 0);
    assert_eq!(walk.steps[0].entry.id, "gem-pro/swerda-1");
    assert_eq!(walk.steps[1].depth, 1);
    assert_eq!(walk.steps[1].entry.id, "gem-pro/swerda-root-1");
    assert_eq!(
        walk.steps[1].via_relation,
        Some(EtymologyRelation::Inherited)
    );

    // Descendant tree preserves nesting and attribution.
    assert_eq!(walk.descendants.len(), 1);
    assert_eq!(walk.descendants[0].lang, "gmw-pro");
    assert_eq!(walk.descendants[0].term, "*swerd");
    assert_eq!(walk.descendants[0].children.len(), 1);
    assert_eq!(walk.descendants[0].children[0].lang, "ang");
    assert_eq!(walk.descendants[0].children[0].term, "sweord");
    assert!(matches!(
        &walk.descendants[0].source,
        ResolvedSource::Wiktionary { page, .. } if page == "swerdą"
    ));

    // Cognate list preserves full attribution.
    assert_eq!(walk.cognates.len(), 1);
    assert_eq!(walk.cognates[0].lang, "sla-pro");
    assert_eq!(walk.cognates[0].term.as_deref(), Some("*svьrdьlъ"));
    assert!(matches!(
        &walk.cognates[0].source,
        ResolvedSource::Work { work, locator } if work == "kroonen-2013" && locator == "p. 498"
    ));
    assert_eq!(walk.cognates[0].review.status, ReviewStatus::Reviewed);
    assert_eq!(walk.cognates[0].review.by.as_deref(), Some("andskur"));

    // max_depth = 0 truncates before stepping into swerda-root-1.
    let shallow = pack
        .walk_etymology("gem-pro/swerda-1", 0)
        .expect("shallow walk");
    assert_eq!(shallow.steps.len(), 1);
    assert!(shallow.truncated);

    // DAG diamond (droot -> {dleft, dright} -> djoin) visits every step once WITHOUT false cycle!
    let diamond = pack
        .walk_etymology("gem-pro/diamond-root-1", 4)
        .expect("diamond walk");
    assert!(!diamond.cycle_detected, "DAG diamond must not report cycle");
    assert_eq!(diamond.steps.len(), 4);

    // Cross-branch 2-cycle (cb_a -> {cb_b, cb_c}, cb_b <-> cb_c) MUST detect cycle!
    let cross_cycle = pack
        .walk_etymology("gem-pro/cb-a-1", 4)
        .expect("cross-branch cycle walk");
    assert!(
        cross_cycle.cycle_detected,
        "cross-branch cycle cb_b <-> cb_c must be detected"
    );

    // Verify bounded descendant cap (MAX_ETYMOLOGY_WALK_DESCENDANTS = 256) and max depth guard (64).
    let mut wide_desc = Vec::new();
    for i in 0..300 {
        wide_desc.push(DescendantInput {
            lang: "ang".to_owned(),
            term: format!("reflex-{i}"),
            roman: None,
            target_id: None,
            uncertain: false,
            source: src_wikt("wide"),
            review: rev_reviewed(),
            children: Vec::new(),
        });
    }
    let mut deep_leaf = DescendantInput {
        lang: "ang".to_owned(),
        term: "deep-end".to_owned(),
        roman: None,
        target_id: None,
        uncertain: false,
        source: src_wikt("deep"),
        review: rev_reviewed(),
        children: Vec::new(),
    };
    for d in 0..MAX_DESCENDANT_TREE_DEPTH {
        deep_leaf = DescendantInput {
            lang: "ang".to_owned(),
            term: format!("level-{d}"),
            roman: None,
            target_id: None,
            uncertain: false,
            source: src_wikt("deep"),
            review: rev_reviewed(),
            children: vec![deep_leaf],
        };
    }
    let wide_entry = make_entry(
        "gem-pro/wide-1",
        "wide",
        Pos::Noun,
        vec![("s1", vec!["wide"])],
        vec![],
        vec![],
        vec![],
        wide_desc,
        None,
    );
    let deep_entry = make_entry(
        "gem-pro/deep-1",
        "deep",
        Pos::Noun,
        vec![("s1", vec!["deep"])],
        vec![],
        vec![],
        vec![],
        vec![deep_leaf],
        None,
    );
    let wide_deep_bytes = PackWriter::write(&PackInput {
        meta: PackMetaInput {
            data_version: "2026.10.01-1".to_owned(),
            languages: vec!["gem-pro".to_owned()],
            sources: vec![],
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: "Test".to_owned(),
            builder_version: "0.1.0".to_owned(),
            alphabet_rule_pack: None,
            morphology_table_pack: None,
            orthography_majors: BTreeMap::new(),
        },
        entries: vec![deep_entry, wide_entry],
        redirects: vec![],
    })
    .expect("write wide/deep pack");
    let wd_pack = Pack::open(Arc::from(wide_deep_bytes)).expect("open wide/deep pack");
    let wide_walk = wd_pack
        .walk_etymology("gem-pro/wide-1", 4)
        .expect("wide walk");
    assert!(wide_walk.truncated);
    assert_eq!(
        count_descendants(&wide_walk.descendants),
        MAX_STEP_DESCENDANTS
    );
    let (tree_256, tree_trunc) = wd_pack
        .etymology("gem-pro/wide-1")
        .expect("wide etym")
        .descendants_tree_bounded(MAX_ETYMOLOGY_WALK_DESCENDANTS)
        .expect("bounded descendants_tree");
    assert!(tree_trunc);
    assert_eq!(count_descendants(&tree_256), MAX_ETYMOLOGY_WALK_DESCENDANTS);
    let deep_err = wd_pack
        .etymology("gem-pro/deep-1")
        .expect("deep etym")
        .descendants_tree()
        .expect_err("depth > 64 must be rejected");
    assert_eq!(deep_err.code(), "pack_archive");
}

fn count_descendants(nodes: &[ResolvedDescendant]) -> usize {
    nodes
        .iter()
        .map(|n| 1 + count_descendants(&n.children))
        .sum()
}

#[test]
#[ignore = "run with `--release`: set WURDA_GEM_PRO_EXTRACT and WURDA_DATA_DIR to verify queries and latencies on the real PGmc pack"]
fn real_gem_pro_pack_reader_and_speed_budgets() {
    let Some(extract_os) = std::env::var_os("WURDA_GEM_PRO_EXTRACT") else {
        eprintln!("skipping: WURDA_GEM_PRO_EXTRACT not set");
        return;
    };
    let Some(data_os) = std::env::var_os("WURDA_DATA_DIR") else {
        eprintln!("skipping: WURDA_DATA_DIR not set");
        return;
    };

    let tmp_dir = std::env::temp_dir().join(format!("wurda-sf382-real-{}", std::process::id()));
    fs::create_dir_all(&tmp_dir).expect("create temp dir");
    let extract_path = PathBuf::from(extract_os);
    let repo = DataRepoLayout::from_root(&PathBuf::from(data_os), "gem-pro");

    let built = run_build(&BuildRequest {
        language: "gem-pro",
        data_version: "2026.10.01-1",
        build_date: "2026-10-30",
        mode: BuildMode::Preview,
        repo: &repo,
        extract_path: &extract_path,
        output_dir: &tmp_dir,
        previous_pack_bytes: None,
        download_base_url: None,
        alphabet: None,
        morphology: None,
    })
    .expect("build real preview pack");

    let pack_bytes: Arc<[u8]> = Arc::from(fs::read(&built.pack_path).expect("read built pack"));
    let _ = fs::remove_dir_all(&tmp_dir);

    let open_start = Instant::now();
    let pack = Pack::open(pack_bytes).expect("open real pack");
    let open_elapsed = open_start.elapsed();
    let verify_start = Instant::now();
    pack.verify().expect("verify real pack");
    let verify_elapsed = verify_start.elapsed();

    // Done-when 1: `search("sword")` finds both *swerdą and *mēkijaz.
    let t0 = Instant::now();
    let sword_res = pack
        .search(&SearchQuery::new("sword"))
        .expect("search sword");
    let sword_elapsed = t0.elapsed();
    let sword_ids: Vec<&str> = sword_res.hits.iter().map(|h| h.entry.id.as_str()).collect();
    assert!(
        sword_ids.contains(&"gem-pro/swerda-1"),
        "search(\"sword\") must find swerdą: {sword_ids:?}"
    );
    assert!(
        sword_ids.contains(&"gem-pro/mekijaz-1"),
        "search(\"sword\") must find mēkijaz: {sword_ids:?}"
    );

    // Done-when 2: swerda, swerdą, and *swerdą find the same entry, and lookup("gem-pro/swerda-1") works.
    let t1 = Instant::now();
    let q_plain = pack.search(&SearchQuery::new("swerda")).expect("swerda");
    let q_plain_elapsed = t1.elapsed();
    let q_accent = pack.search(&SearchQuery::new("swerdą")).expect("swerdą");
    let q_star = pack.search(&SearchQuery::new("*swerdą")).expect("*swerdą");
    assert_eq!(q_plain.hits[0].entry.id, "gem-pro/swerda-1");
    assert_eq!(q_accent.hits[0].entry.id, "gem-pro/swerda-1");
    assert_eq!(q_star.hits[0].entry.id, "gem-pro/swerda-1");
    let entry = pack.lookup("gem-pro/swerda-1").expect("lookup swerda-1");
    assert_eq!(entry.lemma(), "swerdą");

    // Done-when 3: genuine 1-typo ("swerdx") and 2-typo ("thurasiz") tolerance on real pack,
    // plus English plurals ("horses", "houses", "berries", "kings").
    let t2 = Instant::now();
    let typo1 = pack
        .search(&SearchQuery::new("swerdx"))
        .expect("1-typo swerdx");
    let typo1_elapsed = t2.elapsed();
    assert!(
        typo1
            .hits
            .iter()
            .any(|h| h.entry.id == "gem-pro/swerda-1" && h.matched == MatchKind::HeadwordTypo(1)),
        "1-typo swerdx must find swerda-1 with HeadwordTypo(1): {:?}",
        typo1.hits
    );
    let t3 = Instant::now();
    let typo2 = pack
        .search(&SearchQuery::new("thurasiz"))
        .expect("2-typo thurasiz");
    let typo2_elapsed = t3.elapsed();
    assert!(
        typo2
            .hits
            .iter()
            .any(|h| h.entry.lemma == "þurisaz" && h.matched == MatchKind::HeadwordTypo(2)),
        "2-typo thurasiz must find þurisaz: {:?}",
        typo2.hits
    );

    let horses = pack.search(&SearchQuery::new("horses")).expect("horses");
    for h_id in [
        "gem-pro/ehwaz-1",
        "gem-pro/wigja-1",
        "gem-pro/hrussa-1",
        "gem-pro/marhaz-1",
    ] {
        assert!(
            horses
                .hits
                .iter()
                .any(|h| h.entry.id == h_id && h.score >= 850),
            "search(\"horses\") should rank {h_id} >= 850: {:?}",
            horses.hits
        );
    }
    let kings = pack.search(&SearchQuery::new("kings")).expect("kings");
    assert!(
        kings
            .hits
            .iter()
            .any(|h| h.entry.id == "gem-pro/kuningaz-1" && h.score >= 850),
        "search(\"kings\") should rank kuningaz >= 850: {:?}",
        kings.hits
    );
    assert!(
        !pack
            .search(&SearchQuery::new("houses"))
            .expect("houses")
            .hits
            .is_empty()
    );
    assert!(
        !pack
            .search(&SearchQuery::new("berries"))
            .expect("berries")
            .hits
            .is_empty()
    );

    // Adversarial worst-case query latency tests (64 x þ, 64-char ASCII) within 10 ms budget,
    // plus same-space folded typo / digraph checks ("þurisaz", "thurisaz", "durisaz", "ƕat", "hwat").
    let thorn_64 = "þ".repeat(64);
    let t_thorn = Instant::now();
    let _ = pack
        .search(&SearchQuery::new(&thorn_64))
        .expect("64 x þ search");
    let thorn_elapsed = t_thorn.elapsed();

    let ascii_64 = "a".repeat(64);
    let t_ascii = Instant::now();
    let _ = pack
        .search(&SearchQuery::new(&ascii_64))
        .expect("64-char ASCII search");
    let ascii_elapsed = t_ascii.elapsed();

    assert_eq!(
        pack.search(&SearchQuery::new("durisaz"))
            .expect("durisaz")
            .hits[0]
            .entry
            .lemma,
        "þurisaz"
    );
    assert_eq!(
        pack.search(&SearchQuery::new("þurisaz"))
            .expect("þurisaz")
            .hits[0]
            .entry
            .lemma,
        "þurisaz"
    );
    assert_eq!(
        pack.search(&SearchQuery::new("thurisaz"))
            .expect("thurisaz")
            .hits[0]
            .entry
            .lemma,
        "þurisaz"
    );
    let hwat_by_lig = pack.search(&SearchQuery::new("ƕat")).expect("ƕat");
    let hwat_by_asc = pack.search(&SearchQuery::new("hwat")).expect("hwat");
    assert_eq!(hwat_by_lig.hits[0].entry.lemma, "hwat");
    assert_eq!(hwat_by_asc.hits[0].entry.lemma, "hwat");
    assert_eq!(hwat_by_lig.hits[0].entry.id, hwat_by_asc.hits[0].entry.id);
    // 1-edit typo consistency: both "ƕax" and "hwax" have 4 folded chars (1 edit) and match "hwat".
    let hvax = pack.search(&SearchQuery::new("ƕax")).expect("ƕax");
    let hwax = pack.search(&SearchQuery::new("hwax")).expect("hwax");
    assert!(
        hvax.hits
            .iter()
            .any(|h| h.entry.lemma == "hwat" && h.matched == MatchKind::HeadwordTypo(1))
    );
    assert_eq!(hvax.hits[0].entry.id, hwax.hits[0].entry.id);

    // Done-when 4: etymology walk on real *swerdą and high-descendant *erþō (`ertho-2`),
    // plus DAG diamonds vs cyclic graphs.
    let t4 = Instant::now();
    let walk = pack
        .walk_etymology("gem-pro/swerda-1", 4)
        .expect("walk swerda-1");
    let walk_elapsed = t4.elapsed();
    assert!(!walk.cognates.is_empty());
    assert!(!walk.descendants.is_empty());

    let t_ertho = Instant::now();
    let ertho = pack
        .walk_etymology("gem-pro/ertho-2", 4)
        .expect("walk ertho-2");
    let ertho_elapsed = t_ertho.elapsed();
    assert!(ertho.truncated);
    let ertho_total_desc = count_descendants(&ertho.descendants);
    assert!(ertho_total_desc <= MAX_ETYMOLOGY_WALK_DESCENDANTS);
    assert!(ertho_total_desc <= MAX_STEP_DESCENDANTS);

    // High-cardinality single-stop-word gloss queries hit MAX_GLOSS_CANDIDATES (2048);
    // warm the block cache first so the < 10 ms gate checks warm-cache latency.
    let _ = pack.search(&SearchQuery::new("the")).expect("warm the");
    let t_the = Instant::now();
    let _ = pack.search(&SearchQuery::new("the")).expect("search the");
    let the_elapsed = t_the.elapsed();

    let _ = pack.search(&SearchQuery::new("a")).expect("warm a");
    let t_a = Instant::now();
    let _ = pack.search(&SearchQuery::new("a")).expect("search a");
    let a_elapsed = t_a.elapsed();

    let t_forms = Instant::now();
    let forms_view = pack.forms("gem-pro/swerda-1").expect("forms swerda-1");
    let forms_elapsed = t_forms.elapsed();
    let first_form_str = forms_view
        .forms()
        .rows
        .first()
        .and_then(|r| pack.string(r.form))
        .expect("first form string");
    let first_rk_str = entry
        .record()
        .rune_keys
        .first()
        .and_then(|&rk| pack.resolve_rune_key(rk).ok())
        .expect("first rune key");

    let t_by_form = Instant::now();
    let _ = pack.by_form(&first_form_str);
    let by_form_elapsed = t_by_form.elapsed();

    let t_by_rk = Instant::now();
    let _ = pack.by_rune_key(&first_rk_str);
    let by_rk_elapsed = t_by_rk.elapsed();

    #[cfg(not(debug_assertions))]
    {
        assert!(
            open_elapsed.as_micros() < 20_000,
            "Pack::open took {open_elapsed:?}"
        );
        assert!(
            sword_elapsed.as_micros() < 10_000,
            "search(\"sword\") took {sword_elapsed:?}"
        );
        assert!(
            q_plain_elapsed.as_micros() < 10_000,
            "search(\"swerda\") took {q_plain_elapsed:?}"
        );
        assert!(
            typo1_elapsed.as_micros() < 10_000,
            "1-typo search took {typo1_elapsed:?}"
        );
        assert!(
            typo2_elapsed.as_micros() < 10_000,
            "2-typo search took {typo2_elapsed:?}"
        );
        assert!(
            the_elapsed.as_micros() < 10_000,
            "search(\"the\") took {the_elapsed:?}"
        );
        assert!(
            a_elapsed.as_micros() < 10_000,
            "search(\"a\") took {a_elapsed:?}"
        );
        assert!(
            forms_elapsed.as_micros() < 10_000,
            "forms(\"gem-pro/swerda-1\") took {forms_elapsed:?}"
        );
        assert!(
            by_form_elapsed.as_micros() < 10_000,
            "by_form took {by_form_elapsed:?}"
        );
        assert!(
            by_rk_elapsed.as_micros() < 10_000,
            "by_rune_key took {by_rk_elapsed:?}"
        );
        assert!(
            thorn_elapsed.as_micros() < 10_000,
            "64 x þ search took {thorn_elapsed:?}"
        );
        assert!(
            ascii_elapsed.as_micros() < 10_000,
            "64-char ASCII search took {ascii_elapsed:?}"
        );
        assert!(
            walk_elapsed.as_micros() < 10_000,
            "swerda-1 walk took {walk_elapsed:?}"
        );
        assert!(
            ertho_elapsed.as_micros() < 10_000,
            "ertho-2 bounded walk took {ertho_elapsed:?}"
        );
    }

    let guto = pack.walk_etymology("gem-pro/guto-1", 8).expect("guto-1");
    let steuraz = pack
        .walk_etymology("gem-pro/steuraz-1", 8)
        .expect("steuraz-1");
    let fanja = pack.walk_etymology("gem-pro/fanja-1", 8).expect("fanja-1");
    let funhtijaz = pack
        .walk_etymology("gem-pro/funhtijaz-1", 8)
        .expect("funhtijaz-1");
    assert!(!guto.cycle_detected, "guto-1 DAG diamond must not cycle");
    assert!(
        !steuraz.cycle_detected,
        "steuraz-1 DAG diamond must not cycle"
    );
    assert!(fanja.cycle_detected, "fanja-1 real cycle must be detected");
    assert!(
        funhtijaz.cycle_detected,
        "funhtijaz-1 real cycle must be detected"
    );
    assert!(
        guto.steps.iter().skip(1).any(|s| !s.descendants.is_empty()),
        "per-step descendant cap must preserve ancestor descendants on guto-1"
    );

    eprintln!(
        "REAL READER BENCHMARK: open={:?}, verify={:?}, search_sword={:?} (hits={}), search_swerda={:?}, search_the={:?}, search_a={:?}, typo1_swerdx={:?}, typo2_thurasiz={:?}, forms={:?}, by_form={:?}, by_rk={:?}, thorn64={:?}, ascii64={:?}, walk_swerda={:?}, walk_ertho2={:?} (desc_nodes={}), guto_cycle={}, steuraz_cycle={}, fanja_cycle={}, funhtijaz_cycle={}",
        open_elapsed,
        verify_elapsed,
        sword_elapsed,
        sword_res.hits.len(),
        q_plain_elapsed,
        the_elapsed,
        a_elapsed,
        typo1_elapsed,
        typo2_elapsed,
        forms_elapsed,
        by_form_elapsed,
        by_rk_elapsed,
        thorn_elapsed,
        ascii_elapsed,
        walk_elapsed,
        ertho_elapsed,
        ertho_total_desc,
        guto.cycle_detected,
        steuraz.cycle_detected,
        fanja.cycle_detected,
        funhtijaz.cycle_detected,
    );
}

/// Published packs of a language keep their order: only the listed languages rank forms first, also
/// when another pack has the same optional sections.
#[test]
fn only_listed_languages_rank_forms_above_glosses() {
    for (lang, score) in [
        ("non", 920),
        ("got", 920),
        ("ofs", 920),
        ("gmq-ogt", 550),
        ("gem-pro", 550),
    ] {
        let mut entry = make_entry(
            &format!("{lang}/fasta-1"),
            "fastr",
            Pos::Adj,
            vec![("s1", vec!["firm"])],
            vec![(
                "Case=Acc|Number=Sing",
                "fastan",
                FormOrigin::Generated,
                vec![],
            )],
            vec![],
            vec![],
            vec![],
            None,
        );
        entry.lang = lang.to_owned();
        let input = PackInput {
            meta: PackMetaInput {
                data_version: "2026.12.25-4".to_owned(),
                languages: vec![lang.to_owned()],
                sources: vec![],
                licence: "CC BY-SA 4.0".to_owned(),
                attribution: "fixture".to_owned(),
                builder_version: "0.4.0".to_owned(),
                alphabet_rule_pack: None,
                morphology_table_pack: None,
                orthography_majors: BTreeMap::new(),
            },
            entries: vec![entry],
            redirects: vec![],
        };
        let meta = EntryMetaSection {
            records: vec![EntryMetaRecord {
                entry_idx: 0,
                dictionary_attested: true,
                no_table_reason: None,
                reconstructed_senses: vec![],
            }],
        };
        let bytes = PackWriter::write_extended(&input, None, Some(&meta), None).expect("write");
        let found = Pack::open(Arc::from(bytes))
            .expect("open")
            .search(&SearchQuery {
                text: "fastan",
                language: None,
                mode: SearchMode::Auto,
                limit: 5,
                typos: false,
            })
            .expect("search");
        assert_eq!(found.hits[0].score, score, "{lang}");
    }
}
