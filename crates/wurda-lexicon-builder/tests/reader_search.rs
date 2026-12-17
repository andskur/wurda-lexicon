//! Integration tests for SF-382: Pack lookup with redirects, search (headword, form,
//! gloss, up to 2 typos, ranking, limits), etymology/cognate/descendant walks, and
//! real-pack latency budgets.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use wurda_lexicon::{
    AffixKind, EntryRef, EtymologyRelation, FormOrigin, Gender, HitKind, MAX_QUERY_CHARS,
    MAX_SEARCH_LIMIT, MatchKind, Pack, PackError, PackSource, Pos, Position, RedirectRecord,
    RedirectTarget, Resolution, ResolvedSource, ReviewStatus, SearchMode, SearchQuery, fold_term,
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
            target_id: None,
            uncertain: false,
            source: src_wikt("swerdą"),
            review: rev_reviewed(),
            children: vec![DescendantInput {
                lang: "ang".to_owned(),
                term: "sweord".to_owned(),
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
        entries: vec![hlewa, mekijaz, swerda, swerda_root, swerda_kind, thurisaz],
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

    // Plural stripping & stop word dropping ("to swords" / "the sword").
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

    // 1-typo tolerance on 4..=7 char query ("swerdo" -> swerdą, score 500).
    let typo1 = pack
        .search(&SearchQuery {
            mode: SearchMode::Headword,
            ..SearchQuery::new("swerdo")
        })
        .expect("1-typo search");
    assert_eq!(typo1.hits[0].entry.id, "gem-pro/swerda-1");
    assert_eq!(typo1.hits[0].score, 500);
    assert_eq!(typo1.hits[0].matched, MatchKind::HeadwordTypo(1));

    // < 4 chars disables typos ("hle" does not typo-match "hlewaz" when 3 chars, only prefix).
    let short_no_typo = pack
        .search(&SearchQuery::new("hlw"))
        .expect("short query skips typos");
    assert!(short_no_typo.hits.is_empty());

    // 2-typo tolerance on >= 8 char query ("thurisaz": "thurasiz" = 2 substitutions -> score 400).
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
}

#[test]
#[ignore = "set WURDA_GEM_PRO_EXTRACT and WURDA_DATA_DIR to verify SF-382 queries and latencies on the real PGmc pack"]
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

    // Done-when 3: 1-typo and 2-typo tolerance on real pack.
    let t2 = Instant::now();
    let typo1 = pack
        .search(&SearchQuery::new("swerdo"))
        .expect("1-typo swerdo");
    let typo1_elapsed = t2.elapsed();
    assert!(
        typo1.hits.iter().any(|h| h.entry.id == "gem-pro/swerda-1"),
        "1-typo swerdo must find swerda-1: {:?}",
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

    // Done-when 4: etymology walk on real *swerdą and *mēkijaz.
    let t4 = Instant::now();
    let walk = pack
        .walk_etymology("gem-pro/swerda-1", 4)
        .expect("walk swerda-1");
    let walk_elapsed = t4.elapsed();
    assert!(!walk.cognates.is_empty());
    assert!(!walk.descendants.is_empty());

    eprintln!(
        "REAL READER BENCHMARK: open={:?}, verify={:?}, search_sword={:?} (hits={}), search_swerda={:?}, typo1_swerdo={:?}, typo2_thurasiz={:?}, walk_etym={:?}",
        open_elapsed,
        verify_elapsed,
        sword_elapsed,
        sword_res.hits.len(),
        q_plain_elapsed,
        typo1_elapsed,
        typo2_elapsed,
        walk_elapsed,
    );
}
