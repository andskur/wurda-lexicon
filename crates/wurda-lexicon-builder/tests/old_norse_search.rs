//! Unit and integration tests for Old Norse ranked gloss ordering and spelling variants.

use std::collections::BTreeMap;
use std::sync::Arc;

use wurda_lexicon::{
    FormOrigin, Gender, HitKind, MatchKind, Pack, Pos, ReviewStatus, SearchMode, SearchQuery,
    TextFormRow, TextFormsRecord, TextFormsSection, TextSource,
};
use wurda_lexicon_builder::{
    EntryInput, EtymologyInput, FactInput, FormInput, GlossInput, PackInput, PackMetaInput,
    PackWriter, ReviewInput, SenseInput, SourceInput,
};

fn wikt(page: &str) -> SourceInput {
    SourceInput::Wiktionary {
        page: page.to_owned(),
        url: format!("https://en.wiktionary.org/wiki/{page}"),
        dump_date: "2026-10-01".to_owned(),
    }
}

fn zoega() -> SourceInput {
    SourceInput::Work {
        work: "zoega-1910".to_owned(),
        locator: "1910".to_owned(),
    }
}

fn review() -> ReviewInput {
    ReviewInput {
        status: ReviewStatus::Imported,
        by: None,
        date: None,
    }
}

type SenseSpec<'a> = (&'a str, Vec<(&'a str, SourceInput)>, Vec<&'a str>);

fn mk_entry(
    id: &str,
    lang: &str,
    lemma: &str,
    pos: Pos,
    senses: Vec<SenseSpec<'_>>,
    forms: Vec<(&str, &str)>,
) -> EntryInput {
    let rev = review();
    let mut entry_sources = Vec::new();
    let built_senses = senses
        .into_iter()
        .map(|(sid, glosses, tags)| {
            let built_glosses = glosses
                .into_iter()
                .map(|(text, src)| {
                    if !entry_sources.contains(&src) {
                        entry_sources.push(src.clone());
                    }
                    GlossInput {
                        lang: "en".to_owned(),
                        text: text.to_owned(),
                        source: src,
                        review: rev.clone(),
                    }
                })
                .collect();
            SenseInput {
                id: sid.to_owned(),
                glosses: built_glosses,
                tags: tags.into_iter().map(str::to_owned).collect(),
            }
        })
        .collect();
    if entry_sources.is_empty() {
        entry_sources.push(wikt(lemma));
    }
    let primary = entry_sources[0].clone();
    EntryInput {
        id: id.to_owned(),
        lang: lang.to_owned(),
        lemma: lemma.to_owned(),
        pos,
        affix: None,
        gender: Some(FactInput {
            value: Gender::Masc,
            source: primary.clone(),
            review: rev.clone(),
        }),
        class: None,
        stems: None,
        overrides: vec![],
        senses: built_senses,
        name: None,
        wiktionary_forms: vec![],
        rune_keys: vec![],
        sources: entry_sources,
        review: rev,
        forms: forms
            .into_iter()
            .map(|(slot, form)| FormInput {
                slot: slot.to_owned(),
                form: form.to_owned(),
                origin: FormOrigin::Wiktionary,
                rune_keys: vec![],
            })
            .collect(),
        etymology: EtymologyInput::default(),
    }
}

fn build_pack(lang: &str, entries: Vec<EntryInput>, text_forms: Option<TextFormsSection>) -> Pack {
    let input = PackInput {
        meta: PackMetaInput {
            data_version: "2026.12.25-4".to_owned(),
            languages: vec![lang.to_owned()],
            sources: vec![],
            licence: "CC-BY-SA-4.0".to_owned(),
            attribution: "test".to_owned(),
            builder_version: "0.4.0".to_owned(),
            alphabet_rule_pack: None,
            morphology_table_pack: None,
            orthography_majors: BTreeMap::new(),
        },
        entries,
        redirects: vec![],
    };
    let bytes = if let Some(tf) = text_forms {
        PackWriter::write_with_text_forms(&input, None, None, None, Some(&tf))
            .expect("write pack with text_forms")
    } else {
        PackWriter::write(&input).expect("write pack")
    };
    Pack::open(Arc::from(bytes)).expect("open pack")
}

#[test]
fn old_norse_gloss_steps_articles_brackets_and_examples() {
    let z = zoega();
    let entries = vec![
        // Step 5: first meaning equals query after ignoring "a " and final "."
        mk_entry(
            "non/konungr-1",
            "non",
            "konungr",
            Pos::Noun,
            vec![
                ("s1", vec![("a king", wikt("konungr"))], vec![]),
                ("s2", vec![("king.", z.clone())], vec!["zoega-1910"]),
            ],
            vec![],
        ),
        // Step 4: second sense exact meaning (non-primary)
        mk_entry(
            "non/reki-1",
            "non",
            "reki",
            Pos::Noun,
            vec![
                ("s1", vec![("ruler, chief", wikt("reki"))], vec![]),
                ("s2", vec![("king", wikt("reki"))], vec!["reconstruction"]),
            ],
            vec![],
        ),
        // Step 3: short meaning containing query
        mk_entry(
            "non/smakonungr-1",
            "non",
            "smákonungr",
            Pos::Noun,
            vec![("s1", vec![("petty king", z.clone())], vec!["zoega-1910"])],
            vec![],
        ),
        // Step 2: longer English clause containing query outside brackets
        mk_entry(
            "non/thral-1",
            "non",
            "þræll",
            Pos::Noun,
            vec![(
                "s1",
                vec![(
                    "servant who carried banners and weapons for the royal king in war",
                    z.clone(),
                )],
                vec!["zoega-1910"],
            )],
            vec![],
        ),
        // Step 1: match only inside Zoega Norse example clause and brackets
        mk_entry(
            "non/tha-1",
            "non",
            "þá",
            Pos::Adv,
            vec![(
                "s1",
                vec![(
                    "when (ferr til Arna, þá konungr er þar); til ok konungr, to the king",
                    z,
                )],
                vec!["zoega-1910"],
            )],
            vec![],
        ),
    ];
    let pack = build_pack("non", entries, None);
    let res = pack
        .search(&SearchQuery {
            text: "king",
            language: Some("non"),
            mode: SearchMode::Gloss,
            limit: 10,
            typos: false,
        })
        .expect("search king");
    let ids: Vec<&str> = res.hits.iter().map(|h| h.entry.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "non/konungr-1",
            "non/reki-1",
            "non/smakonungr-1",
            "non/thral-1",
            "non/tha-1"
        ],
        "unexpected ranking: {:?}",
        res.hits
    );
    // Strict step separation across all five bands.
    assert!(res.hits[0].score >= 840);
    assert!((740..=815).contains(&res.hits[1].score));
    assert!((580..=655).contains(&res.hits[2].score));
    assert!((440..=515).contains(&res.hits[3].score));
    assert!((170..=245).contains(&res.hits[4].score));
}

#[test]
fn old_norse_both_dicts_entry_size_poetic_and_to_stripping() {
    let z = zoega();
    let long_tail = "to slay in battle; ".repeat(20);
    let entries = vec![
        // Single dictionary only (Wiktionary)
        mk_entry(
            "non/marr-1",
            "non",
            "marr",
            Pos::Noun,
            vec![("s1", vec![("sword", wikt("marr"))], vec![])],
            vec![],
        ),
        // Both dicts, poetic tag
        mk_entry(
            "non/hjorr-1",
            "non",
            "hjǫrr",
            Pos::Noun,
            vec![
                ("s1", vec![("sword", wikt("hjǫrr"))], vec!["poetic"]),
                ("s2", vec![("sword.", z.clone())], vec!["zoega-1910"]),
            ],
            vec![],
        ),
        // Both dicts, non-poetic, smaller entry
        mk_entry(
            "non/sverd-small-1",
            "non",
            "brandr",
            Pos::Noun,
            vec![
                ("s1", vec![("sword", wikt("brandr"))], vec![]),
                ("s2", vec![("sword.", z.clone())], vec!["zoega-1910"]),
            ],
            vec![],
        ),
        // Both dicts, non-poetic, larger entry (more senses/text)
        mk_entry(
            "non/sverd-1",
            "non",
            "sverð",
            Pos::Noun,
            vec![
                ("s1", vec![("sword", wikt("sverð"))], vec![]),
                (
                    "s2",
                    vec![(&format!("sword; {long_tail}"), z.clone())],
                    vec!["zoega-1910"],
                ),
            ],
            vec![],
        ),
        // Leading "to " and trailing "something"
        mk_entry(
            "non/gefa-1",
            "non",
            "gefa",
            Pos::Verb,
            vec![("s1", vec![("to give something", wikt("gefa"))], vec![])],
            vec![],
        ),
        // Poetic marked inside Zoega gloss text only
        mk_entry(
            "non/hildr-1",
            "non",
            "hildr",
            Pos::Noun,
            vec![
                ("s1", vec![("battle", wikt("hildr"))], vec![]),
                (
                    "s2",
                    vec![("battle (poet.).", z.clone())],
                    vec!["zoega-1910"],
                ),
            ],
            vec![],
        ),
        // Non-poetic battle entry
        mk_entry(
            "non/orrosta-1",
            "non",
            "orrosta",
            Pos::Noun,
            vec![
                ("s1", vec![("battle", wikt("orrosta"))], vec![]),
                ("s2", vec![("battle.", z)], vec!["zoega-1910"]),
            ],
            vec![],
        ),
    ];
    let pack = build_pack("non", entries, None);

    let sword = pack
        .search(&SearchQuery {
            text: "sword",
            language: Some("non"),
            mode: SearchMode::Gloss,
            limit: 10,
            typos: false,
        })
        .expect("search sword");
    let sword_ids: Vec<&str> = sword.hits.iter().map(|h| h.entry.id.as_str()).collect();
    assert_eq!(
        sword_ids,
        vec![
            "non/sverd-1",
            "non/sverd-small-1",
            "non/hjorr-1",
            "non/marr-1"
        ],
        "sword hits: {:?}",
        sword.hits
    );

    let battle = pack
        .search(&SearchQuery {
            text: "battle",
            language: Some("non"),
            mode: SearchMode::Gloss,
            limit: 10,
            typos: false,
        })
        .expect("search battle");
    assert_eq!(battle.hits[0].entry.id, "non/orrosta-1");
    assert_eq!(battle.hits[1].entry.id, "non/hildr-1");
    assert!(battle.hits[0].score > battle.hits[1].score);

    // "to give" and "give" both match "to give something" at Step 5.
    for q in ["give", "to give"] {
        let res = pack
            .search(&SearchQuery {
                text: q,
                language: Some("non"),
                mode: SearchMode::Gloss,
                limit: 5,
                typos: false,
            })
            .expect("search give");
        assert_eq!(res.hits[0].entry.id, "non/gefa-1");
        assert!(res.hits[0].score >= 840, "query={q}, hit={:?}", res.hits[0]);
    }
}

#[test]
fn companion_pack_ranks_below_primary_in_same_gloss_step() {
    let z = zoega();
    let non_pack = build_pack(
        "non",
        vec![mk_entry(
            "non/konungr-1",
            "non",
            "konungr",
            Pos::Noun,
            vec![
                ("s1", vec![("a king", wikt("konungr"))], vec![]),
                ("s2", vec![("king.", z)], vec!["zoega-1910"]),
            ],
            vec![],
        )],
        None,
    );
    let tf = TextFormsSection {
        related_language: "non".to_owned(),
        language_name: "Old Gutnish".to_owned(),
        place_label: "On Gotland".to_owned(),
        inscription_prefixes: vec![],
        texts: vec![TextSource {
            id: "A".to_owned(),
            name: "Guta lag".to_owned(),
            description: "law text".to_owned(),
            work: "pipping-1905".to_owned(),
        }],
        records: vec![TextFormsRecord {
            entry_idx: 0,
            headword_attested: true,
            uncertain: false,
            printed: None,
            other_headwords: vec![],
            grammar: None,
            places_under: vec![],
            runic_text: None,
            rows: vec![TextFormRow {
                form_row: 0,
                text: 0,
                places: vec!["1:1".to_owned()],
                count: 1,
                note: None,
            }],
        }],
    };
    let ogt_pack = build_pack(
        "gmq-ogt",
        vec![mk_entry(
            "gmq-ogt/cunungr-1",
            "gmq-ogt",
            "cunungr",
            Pos::Noun,
            vec![("s1", vec![("king", wikt("cunungr"))], vec![])],
            vec![("Case=Nom|Number=Sing", "cunungr")],
        )],
        Some(tf),
    );

    let non_hit = &non_pack
        .search(&SearchQuery {
            text: "king",
            language: Some("non"),
            mode: SearchMode::Gloss,
            limit: 5,
            typos: false,
        })
        .expect("non search")
        .hits[0];
    let ogt_hit = &ogt_pack
        .search(&SearchQuery {
            text: "king",
            language: Some("gmq-ogt"),
            mode: SearchMode::Gloss,
            limit: 5,
            typos: false,
        })
        .expect("ogt search")
        .hits[0];
    assert!(
        non_hit.score > ogt_hit.score,
        "expected non ({}) > gmq-ogt ({}) in same step",
        non_hit.score,
        ogt_hit.score
    );
    assert!((820..=839).contains(&ogt_hit.score));
    assert!((840..=915).contains(&non_hit.score));
}

#[test]
fn old_norse_spelling_variants_and_safety() {
    let entries = vec![
        mk_entry(
            "non/ubygd-1",
            "non",
            "úbygð",
            Pos::Noun,
            vec![("s1", vec![("wilderness", wikt("úbygð"))], vec![])],
            vec![],
        ),
        mk_entry(
            "non/ulikr-1",
            "non",
            "úlíkr",
            Pos::Adj,
            vec![("s1", vec![("unlike", wikt("úlíkr"))], vec![])],
            vec![("Case=Dat|Number=Plur", "úlíkum")],
        ),
        mk_entry(
            "non/lopt-1",
            "non",
            "lopt",
            Pos::Noun,
            vec![("s1", vec![("air", wikt("lopt"))], vec![])],
            vec![],
        ),
        mk_entry(
            "non/gipt-1",
            "non",
            "gipt",
            Pos::Noun,
            vec![("s1", vec![("luck", wikt("gipt"))], vec![])],
            vec![],
        ),
        mk_entry(
            "non/kraptr-1",
            "non",
            "kraptr",
            Pos::Noun,
            vec![("s1", vec![("strength", wikt("kraptr"))], vec![])],
            vec![("Case=Acc|Number=Sing", "krapt")],
        ),
        mk_entry(
            "non/skript-1",
            "non",
            "skript",
            Pos::Noun,
            vec![("s1", vec![("writing", wikt("skript"))], vec![])],
            vec![],
        ),
        mk_entry(
            "non/doemi-1",
            "non",
            "dǿmi",
            Pos::Noun,
            vec![("s1", vec![("example", wikt("dǿmi"))], vec![])],
            vec![],
        ),
        mk_entry(
            "non/oft-1",
            "non",
            "oft",
            Pos::Adv,
            vec![("s1", vec![("often", wikt("oft"))], vec![])],
            vec![],
        ),
        mk_entry(
            "non/opt-1",
            "non",
            "opt",
            Pos::Adv,
            vec![("s1", vec![("often", wikt("opt"))], vec![])],
            vec![],
        ),
        mk_entry(
            "non/ovinr-1",
            "non",
            "óvinr",
            Pos::Noun,
            vec![("s1", vec![("enemy", wikt("óvinr"))], vec![])],
            vec![],
        ),
        mk_entry(
            "non/uvinr-1",
            "non",
            "úvinr",
            Pos::Noun,
            vec![("s1", vec![("enemy", wikt("úvinr"))], vec![])],
            vec![],
        ),
        // Non-prefix ó- / u- control: óðr must NOT pull up uðr (lacks ú-).
        mk_entry(
            "non/odr-1",
            "non",
            "óðr",
            Pos::Adj,
            vec![("s1", vec![("mad", wikt("óðr"))], vec![])],
            vec![],
        ),
        mk_entry(
            "non/udr-1",
            "non",
            "uðr",
            Pos::Noun,
            vec![("s1", vec![("wave", wikt("uðr"))], vec![])],
            vec![],
        ),
        // ö stays folded to o (matches ǫ, never ø/ǿ/œ).
        mk_entry(
            "non/kor-ogonek-1",
            "non",
            "kǫr",
            Pos::Noun,
            vec![("s1", vec![("sickbed", wikt("kǫr"))], vec![])],
            vec![],
        ),
        mk_entry(
            "non/kor-slash-1",
            "non",
            "kør",
            Pos::Noun,
            vec![("s1", vec![("choice", wikt("kør"))], vec![])],
            vec![],
        ),
    ];
    let pack = build_pack("non", entries, None);

    // Exact variant matches (--no-typos)
    for (query, expected_id) in [
        ("ólíkr", "non/ulikr-1"),
        ("loft", "non/lopt-1"),
        ("gift", "non/gipt-1"),
        ("skrift", "non/skript-1"),
        ("dœmi", "non/doemi-1"),
        ("doemi", "non/doemi-1"),
    ] {
        let res = pack
            .search(&SearchQuery {
                text: query,
                language: Some("non"),
                mode: SearchMode::Headword,
                limit: 5,
                typos: false,
            })
            .expect("variant search");
        assert_eq!(res.hits[0].entry.id, expected_id, "query={query}");
        assert_eq!(res.hits[0].matched, MatchKind::HeadwordVariant);
        assert_eq!(res.hits[0].score, 950);
    }

    // Variant prefix match: kraft -> kraptr
    let kraft = pack
        .search(&SearchQuery {
            text: "kraft",
            language: Some("non"),
            mode: SearchMode::Auto,
            limit: 5,
            typos: false,
        })
        .expect("search kraft");
    assert_eq!(kraft.hits[0].entry.id, "non/kraptr-1");
    assert_eq!(kraft.hits[0].matched, MatchKind::HeadwordVariant);
    assert_eq!(kraft.hits[0].score, 689);

    // Variant + 1-edit typo fallback: óbyggð -> úbygð
    let obyggd = pack
        .search(&SearchQuery {
            text: "óbyggð",
            language: Some("non"),
            mode: SearchMode::Auto,
            limit: 5,
            typos: true,
        })
        .expect("search óbyggð");
    assert_eq!(obyggd.hits[0].entry.id, "non/ubygd-1");
    assert_eq!(obyggd.hits[0].matched, MatchKind::HeadwordTypo(1));
    assert_eq!(obyggd.hits[0].score, 480);

    // Exact match strictly beats variant match.
    let oft = pack
        .search(&SearchQuery {
            text: "oft",
            language: Some("non"),
            mode: SearchMode::Headword,
            limit: 5,
            typos: false,
        })
        .expect("search oft");
    assert_eq!(oft.hits[0].entry.id, "non/oft-1");
    assert_eq!(oft.hits[0].matched, MatchKind::Headword);
    assert_eq!(oft.hits[0].score, 1000);
    assert_eq!(oft.hits[1].entry.id, "non/opt-1");
    assert_eq!(oft.hits[1].matched, MatchKind::HeadwordVariant);

    let ovinr = pack
        .search(&SearchQuery {
            text: "óvinr",
            language: Some("non"),
            mode: SearchMode::Headword,
            limit: 5,
            typos: false,
        })
        .expect("search óvinr");
    assert_eq!(ovinr.hits[0].entry.id, "non/ovinr-1");
    assert_eq!(ovinr.hits[0].matched, MatchKind::Headword);
    assert_eq!(ovinr.hits[1].entry.id, "non/uvinr-1");
    assert_eq!(ovinr.hits[1].matched, MatchKind::HeadwordVariant);

    // óðr does not match uðr (lacks ú- initial).
    let odr = pack
        .search(&SearchQuery {
            text: "óðr",
            language: Some("non"),
            mode: SearchMode::Headword,
            limit: 5,
            typos: false,
        })
        .expect("search óðr");
    assert!(odr.hits.iter().all(|h| h.entry.id != "non/udr-1"));

    // ö matches ǫ (exact) and does NOT pull up kør (ø).
    let kor = pack
        .search(&SearchQuery {
            text: "kör",
            language: Some("non"),
            mode: SearchMode::Headword,
            limit: 5,
            typos: false,
        })
        .expect("search kör");
    assert_eq!(kor.hits.len(), 1);
    assert_eq!(kor.hits[0].entry.id, "non/kor-ogonek-1");
    assert_eq!(kor.hits[0].matched, MatchKind::Headword);

    // by_lemma_variants & by_form_variants
    assert_eq!(
        pack.by_lemma_variants("ólíkr")
            .into_iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        vec!["non/ulikr-1"]
    );
    assert!(pack.by_lemma_variants("óðr").is_empty());
    let form_vars = pack.by_form_variants("ólíkum");
    assert_eq!(form_vars.len(), 1);
    assert_eq!(form_vars[0].entry.id, "non/ulikr-1");
    assert!(matches!(
        &form_vars[0].kind,
        HitKind::Form { slot, .. } if slot == "Case=Dat|Number=Plur"
    ));
}

#[test]
fn proto_germanic_ignores_old_norse_variants_and_ranking() {
    let entries = vec![
        mk_entry(
            "gem-pro/luftuz-1",
            "gem-pro",
            "luftuz",
            Pos::Noun,
            vec![("s1", vec![("a loft", wikt("luftuz"))], vec![])],
            vec![],
        ),
        mk_entry(
            "gem-pro/luptuz-1",
            "gem-pro",
            "luptuz",
            Pos::Noun,
            vec![("s1", vec![("test", wikt("luptuz"))], vec![])],
            vec![],
        ),
    ];
    let pack = build_pack("gem-pro", entries, None);
    let res = pack
        .search(&SearchQuery {
            text: "luftuz",
            language: Some("gem-pro"),
            mode: SearchMode::Headword,
            limit: 5,
            typos: false,
        })
        .expect("pgmc headword");
    assert_eq!(res.hits.len(), 1);
    assert_eq!(res.hits[0].entry.id, "gem-pro/luftuz-1");
    assert!(pack.by_lemma_variants("luftuz").is_empty());
    assert!(pack.by_form_variants("luftuz").is_empty());

    // In PGmc, "loft" does NOT strip leading "a " so "a loft" scores 600, not >= 840.
    let loft = pack
        .search(&SearchQuery {
            text: "loft",
            language: Some("gem-pro"),
            mode: SearchMode::Gloss,
            limit: 5,
            typos: false,
        })
        .expect("pgmc gloss");
    assert_eq!(loft.hits[0].score, 600);
}
