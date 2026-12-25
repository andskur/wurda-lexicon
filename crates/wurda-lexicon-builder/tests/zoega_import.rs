//! Integration tests for the Zoëga (1910) Old Icelandic importer.

use std::collections::BTreeMap;
use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

use wurda_lexicon::{Gender, Pos, ReviewStatus, sha256_hex};
use wurda_lexicon_builder::pack_writer::{
    EntryInput, EtymologyInput, FactInput, GlossInput, ReviewInput, SenseInput, SourceInput,
};
use wurda_lexicon_builder::{
    IdMap, ZOEGA_WORK_ID, ZoegaSource, is_zoega_only, madr_compound_overrides, merge_zoega,
    merge_zoega_with_pointers, normalize_zoega_word,
};
use wurda_morphology::tags::{Gender as MorphGender, Slot};
use wurda_morphology::{
    Form as MorphForm, GenerateRequest, Morphology, Origin as MorphOrigin, Override,
    Row as MorphRow,
};

fn temp_json_file(name: &str, content: &str) -> (std::path::PathBuf, String) {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let path = std::env::temp_dir().join(format!("wurda_zoega_{name}_{nanos}.json"));
    let mut f = std::fs::File::create(&path).expect("create temp json");
    f.write_all(content.as_bytes()).expect("write temp json");
    let sha = sha256_hex(content.as_bytes());
    (path, sha)
}

fn wikt_entry(id: &str, lemma: &str, pos: Pos, gender: Option<Gender>, gloss: &str) -> EntryInput {
    let src = SourceInput::Wiktionary {
        page: lemma.to_owned(),
        url: format!("https://en.wiktionary.org/wiki/{lemma}"),
        dump_date: "2026-10-01".to_owned(),
    };
    let rev = ReviewInput {
        status: ReviewStatus::Imported,
        by: None,
        date: None,
    };
    EntryInput {
        id: id.to_owned(),
        lang: "non".to_owned(),
        lemma: lemma.to_owned(),
        pos,
        affix: None,
        gender: gender.map(|value| FactInput {
            value,
            source: src.clone(),
            review: rev.clone(),
        }),
        class: None,
        stems: None,
        overrides: Vec::new(),
        senses: vec![SenseInput {
            id: "s1".to_owned(),
            glosses: vec![GlossInput {
                lang: "en".to_owned(),
                text: gloss.to_owned(),
                source: src.clone(),
                review: rev.clone(),
            }],
            tags: Vec::new(),
        }],
        name: None,
        wiktionary_forms: Vec::new(),
        rune_keys: Vec::new(),
        sources: vec![src],
        review: rev,
        forms: Vec::new(),
        etymology: EtymologyInput::default(),
    }
}

#[test]
fn zoega_merges_strictly_normalizes_o_and_applies_ocr_fix() {
    assert_eq!(normalize_zoega_word("lönd"), "lǫnd");
    assert_eq!(normalize_zoega_word("Öx"), "Ǫx");

    let json = r#"[
        {"word":"ulfr","definitions":["(-s, -ar), m. wolf (Zoega gloss)."]},
        {"word":"vatn","definitions":["(gen. vatris or vatz), n. water."]},
        {"word":"lurkr","definitions":["(-s, -ar), m. cudgel."]},
        {"word":"stubbr","definitions":["m. stub, stump."]},
        {"word":"ræna","definitions":["(-ta, -tr), v. to rob, plunder."]},
        {"word":"einhugsa","definitions":["(að), v. to make up one's mind."]},
        {"word":"úlundarmaðr","definitions":["m. ill-tempered man."]},
        {"word":"hentiligr","definitions":["a. befitting."]},
        {"word":"afbrugðning","definitions":["f. deviation."]},
        {"word":"abbast","definitions":["(að), v. refl. to be angry."]},
        {"word":"armr","definitions":["a. wretched."]},
        {"word":"öx","definitions":["from ax, ear of corn."]}
    ]"#;
    let (path, sha) = temp_json_file("rules", json);

    let mut entries = vec![
        wikt_entry("non/ulfr-1", "ulfr", Pos::Noun, Some(Gender::Masc), "wolf"),
        wikt_entry("non/vatn-1", "vatn", Pos::Noun, Some(Gender::Neut), "water"),
        wikt_entry("non/armr-2", "armr", Pos::Noun, Some(Gender::Masc), "arm"),
    ];
    let mut alts = BTreeMap::new();
    alts.insert("non/ulfr-1".to_owned(), vec!["úlfr".to_owned()]);
    let mut id_map = IdMap::new();
    let mut repls = BTreeMap::new();
    repls.insert("ð".to_owned(), "d".to_owned());
    repls.insert("ø".to_owned(), "oe".to_owned());
    repls.insert("œ".to_owned(), "oe".to_owned());
    repls.insert("ǫ".to_owned(), "o".to_owned());
    id_map.set_slug_replacements("non", repls);

    let stats = merge_zoega(
        ZoegaSource {
            path: &path,
            sha256: &sha,
        },
        "non",
        "2026-12-24",
        &mut entries,
        &alts,
        &mut id_map,
    )
    .expect("merge zoega");
    let _ = std::fs::remove_file(&path);

    // Wiktionary leads on strict matches (ulfr, vatn); `öx: from ax` becomes a form pointer.
    assert_eq!(stats.merged_into_wiktionary, 2);
    assert_eq!(stats.form_pointers, 1);
    assert_eq!(stats.zoega_only_added, 9);
    assert_eq!(stats.doubtful_o_diaeresis, vec!["öx".to_owned()]);
    assert_eq!(stats.ocr_fixes.len(), 1);
    assert_eq!(stats.ocr_fixes[0].from, "vatris");
    assert_eq!(stats.ocr_fixes[0].to, "vatns");
    assert_eq!(stats.ocr_fixes[0].source_work, ZOEGA_WORK_ID);

    let ulfr = entries.iter().find(|e| e.id == "non/ulfr-1").expect("ulfr");
    assert_eq!(ulfr.senses.len(), 2);
    assert_eq!(ulfr.senses[0].glosses[0].text, "wolf");
    assert!(ulfr.senses[1].glosses[0].text.contains("Zoega gloss"));
    assert!(matches!(
        &ulfr.senses[1].glosses[0].source,
        SourceInput::Work { work, .. } if work == ZOEGA_WORK_ID
    ));

    let vatn = entries.iter().find(|e| e.id == "non/vatn-1").expect("vatn");
    assert!(vatn.senses[1].glosses[0].text.contains("vatns"));
    assert!(!vatn.senses[1].glosses[0].text.contains("(gen. vatris"));

    // Unsure match: armr (adj) kept separate from Wiktionary armr (noun).
    assert_eq!(stats.unsure_matches.len(), 1);
    assert_eq!(stats.unsure_matches[0].headword, "armr");

    // Zoëga-only rules.
    let by_lemma = |lem: &str| {
        entries
            .iter()
            .find(|e| is_zoega_only(e) && e.lemma == lem)
            .unwrap_or_else(|| panic!("missing zoega-only {lem}"))
    };

    let lurkr = by_lemma("lurkr");
    assert_eq!(
        lurkr.class.as_ref().map(|c| c.value.as_str()),
        Some("noun.a.m")
    );
    assert!(lurkr.forms.is_empty());

    let stubbr = by_lemma("stubbr");
    assert!(stubbr.class.is_none());

    let raena = by_lemma("ræna");
    assert_eq!(
        raena.class.as_ref().map(|c| c.value.as_str()),
        Some("verb.wk.1.long")
    );
    assert_eq!(
        raena.stems.as_ref().map(|s| s.value.as_slice()),
        Some(
            [
                "ræn".to_owned(),
                "rænt".to_owned(),
                "rænt".to_owned(),
                "rænt".to_owned()
            ]
            .as_slice()
        )
    );

    let einhugsa = by_lemma("einhugsa");
    assert_eq!(
        einhugsa.class.as_ref().map(|c| c.value.as_str()),
        Some("verb.wk.2")
    );

    let abbast = by_lemma("abbast");
    assert!(abbast.class.is_none());

    let ulundarmadr = by_lemma("úlundarmaðr");
    assert_eq!(
        ulundarmadr.class.as_ref().map(|c| c.value.as_str()),
        Some("noun.c1.m")
    );
    assert!(ulundarmadr.overrides.is_empty());
    let comp_ovs = madr_compound_overrides("úlundarmaðr").expect("madr overrides");
    assert_eq!(comp_ovs.len(), 18);
    assert!(comp_ovs.iter().any(|(_, form)| form == "úlundarmenn"));
    let mut full_rows: BTreeMap<Slot, Vec<MorphForm>> = BTreeMap::new();
    for (slot_str, form_text) in comp_ovs {
        let slot = Slot::parse(slot_str).expect("parse slot");
        full_rows.entry(slot).or_default().push(MorphForm {
            text: form_text,
            runic_text: None,
            origin: MorphOrigin::Override,
            rules: Vec::new(),
        });
    }
    let morph = Morphology::builtin();
    let paradigm = morph
        .generate(&GenerateRequest {
            language: "non",
            lemma: "úlundarmaðr",
            class: "noun.c1.m",
            gender: Some(MorphGender::Masc),
            stems: None,
            overrides: &[Override::Full {
                rows: full_rows
                    .into_iter()
                    .map(|(slot, forms)| MorphRow { slot, forms })
                    .collect(),
            }],
        })
        .expect("generate compound madr");
    let form_count: usize = paradigm.rows.iter().map(|r| r.forms.len()).sum();
    assert_eq!(form_count, 18);

    let hentiligr = by_lemma("hentiligr");
    assert_eq!(
        hentiligr.class.as_ref().map(|c| c.value.as_str()),
        Some("adj.a")
    );

    let afbrugdning = by_lemma("afbrugðning");
    assert_eq!(
        afbrugdning.class.as_ref().map(|c| c.value.as_str()),
        Some("noun.o-ing.f")
    );
    // Head metadata (`(-s, -ar), m.`) is stripped from the gloss.
    assert_eq!(lurkr.senses[0].glosses[0].text, "cudgel.");
}

#[test]
fn zoega_part_b_splits_homographs_parses_heads_and_merges_verified_spellings() {
    let json = r#"[
        {"word":"eldr","definitions":["I)","(-s, -ar), m. fire;","II)","pp. grown old, worn by age."]},
        {"word":"mál","definitions":["I)","n.","1) speech, faculty of speech;","2) language, tongue;","II)","n. time, meal."]},
        {"word":"á","definitions":["I) prep. A. with dat. on, upon.","II) f. river, creek."]},
        {"word":"átján","definitions":["card. numb. eighteen."]},
        {"word":"átti","definitions":["ord. numb. the eighth."]},
        {"word":"einnhverr","definitions":["indef. pron. someone."]},
        {"word":"afburðar","definitions":["gen. from afburðr, used as an intensive before adjectives."]},
        {"word":"agnar","definitions":["gen. from ögn, chaff."]},
        {"word":"úlfr","definitions":["(-s, -ar), m. wolf."]},
        {"word":"hálfr","definitions":["a. 1) half; 2) partial."]},
        {"word":"háls","definitions":["(gen. háls, pl. hálsar), m. neck."]},
        {"word":"kálfr","definitions":["(-s, -ar), m. calf."]},
        {"word":"hjálmr","definitions":["(-s, -ar), m. helmet."]},
        {"word":"málmr","definitions":["m. 1) ore; 2) metal."]},
        {"word":"skáld","definitions":["n. scald, poet."]},
        {"word":"horr","definitions":["m. starvation, mucus."]},
        {"word":"lim","definitions":["n. foliage, branches."]},
        {"word":"goði","definitions":["m. heathen priest, chief."]},
        {"word":"sala","definitions":["f. sale."]}
    ]"#;
    let (path, sha) = temp_json_file("part_b", json);

    let mut entries = vec![
        wikt_entry("non/eldr-1", "eldr", Pos::Noun, Some(Gender::Masc), "fire"),
        wikt_entry(
            "non/mal-1",
            "mál",
            Pos::Noun,
            Some(Gender::Neut),
            "speech, language",
        ),
        wikt_entry("non/a-1", "á", Pos::Adp, None, "on, upon"),
        wikt_entry("non/a-2", "á", Pos::Noun, Some(Gender::Fem), "river"),
        wikt_entry("non/ulfr-1", "ulfr", Pos::Noun, Some(Gender::Masc), "wolf"),
        wikt_entry("non/halfr-1", "halfr", Pos::Adj, None, "half"),
        wikt_entry("non/hals-1", "hals", Pos::Noun, Some(Gender::Masc), "neck"),
        wikt_entry(
            "non/kalfr-1",
            "kalfr",
            Pos::Noun,
            Some(Gender::Masc),
            "calf",
        ),
        wikt_entry(
            "non/hjalmr-1",
            "hjalmr",
            Pos::Noun,
            Some(Gender::Masc),
            "helmet",
        ),
        wikt_entry(
            "non/malmr-1",
            "malmr",
            Pos::Noun,
            Some(Gender::Masc),
            "ore, metal",
        ),
        wikt_entry(
            "non/skald-1",
            "skald",
            Pos::Noun,
            Some(Gender::Neut),
            "poet, skald",
        ),
        wikt_entry(
            "non/horr-2",
            "hórr",
            Pos::Noun,
            Some(Gender::Masc),
            "adulterer",
        ),
        wikt_entry("non/lim-2", "lím", Pos::Noun, Some(Gender::Neut), "glue"),
        wikt_entry(
            "non/godi-2",
            "góði",
            Pos::Noun,
            Some(Gender::Masc),
            "good-will",
        ),
        wikt_entry("non/sala-2", "sála", Pos::Noun, Some(Gender::Fem), "soul"),
    ];
    let mut alts = BTreeMap::new();
    alts.insert("non/ulfr-1".to_owned(), vec!["úlfr".to_owned()]);
    alts.insert("non/halfr-1".to_owned(), vec!["hálfr".to_owned()]);
    alts.insert("non/skald-1".to_owned(), vec!["skáld".to_owned()]);

    let mut id_map = IdMap::new();
    let (stats, pointers) = wurda_lexicon_builder::merge_zoega_with_pointers(
        ZoegaSource {
            path: &path,
            sha256: &sha,
        },
        "non",
        "2026-12-24",
        &mut entries,
        &alts,
        &mut id_map,
        true,
    )
    .expect("merge zoega part b");
    let _ = std::fs::remove_file(&path);

    // Homographs split properly: eldr (2), mál (2), á (2) => 3 extra records.
    assert_eq!(stats.split_entries, 3);
    assert_eq!(stats.unparsed_pos_count, 0);
    // `agnar` is a pure form pointer to `ǫgn`; `afburðar` stays an Adv entry.
    assert_eq!(stats.form_pointers, 1);
    assert_eq!(pointers[0].form_lemma, "agnar");
    assert_eq!(pointers[0].target_lemma, "ǫgn");
    assert!(
        entries
            .iter()
            .any(|e| e.lemma == "afburðar" && e.pos == Pos::Adv)
    );
    assert!(
        entries
            .iter()
            .any(|e| e.lemma == "átján" && e.pos == Pos::Num)
    );
    assert!(
        entries
            .iter()
            .any(|e| e.lemma == "átti" && e.pos == Pos::Num)
    );
    assert!(
        entries
            .iter()
            .any(|e| e.lemma == "einnhverr" && e.pos == Pos::Pron)
    );

    // All 7 spelling pairs merged into ONE entry with both glosses.
    for id in [
        "non/ulfr-1",
        "non/halfr-1",
        "non/hals-1",
        "non/kalfr-1",
        "non/hjalmr-1",
        "non/malmr-1",
        "non/skald-1",
    ] {
        let e = entries
            .iter()
            .find(|e| e.id == id)
            .unwrap_or_else(|| panic!("missing {id}"));
        assert!(
            e.senses.len() >= 2,
            "{id} should hold both Wiktionary and Zoega senses"
        );
        assert!(
            e.senses
                .iter()
                .any(|s| s.tags.iter().any(|t| t == ZOEGA_WORK_ID)),
            "{id} missing zoega sense"
        );
    }

    // Numbered senses split on `mál` (`1) speech ... 2) language ...`).
    let mal = entries.iter().find(|e| e.id == "non/mal-1").expect("mál");
    assert!(
        mal.senses
            .iter()
            .any(|s| s.glosses[0].text.contains("speech"))
    );
    assert!(
        mal.senses
            .iter()
            .any(|s| s.glosses[0].text.contains("language"))
    );

    // Distinct accent-only pairs MUST stay separate!
    for (zw, wid) in [
        ("horr", "non/horr-2"),
        ("lim", "non/lim-2"),
        ("goði", "non/godi-2"),
        ("sala", "non/sala-2"),
    ] {
        assert!(
            entries.iter().any(|e| is_zoega_only(e) && e.lemma == zw),
            "{zw} must remain a separate Zoega-only entry"
        );
        let we = entries.iter().find(|e| e.id == wid).expect(wid);
        assert_eq!(we.senses.len(), 1, "{wid} must not absorb {zw}");
    }
}

#[test]
fn zoega_split_numbered_senses_preserves_preamble() {
    let json = r#"[
        {"word":"án","definitions":["prep. without; 1) with gen., without; 2) with dat., lacking."]}
    ]"#;
    let (path, sha) = temp_json_file("preamble", json);
    let mut entries = Vec::new();
    let mut id_map = IdMap::new();
    let (stats, _) = wurda_lexicon_builder::merge_zoega_with_pointers(
        ZoegaSource {
            path: &path,
            sha256: &sha,
        },
        "non",
        "2026-12-24",
        &mut entries,
        &BTreeMap::new(),
        &mut id_map,
        true,
    )
    .expect("merge zoega preamble");
    let _ = std::fs::remove_file(&path);
    assert_eq!(stats.zoega_only_added, 1);
    let an = &entries[0];
    assert_eq!(an.pos, Pos::Adp);
    assert_eq!(an.senses.len(), 3);
    assert_eq!(an.senses[0].glosses[0].text, "without");
    assert_eq!(an.senses[1].glosses[0].text, "with gen., without");
    assert_eq!(an.senses[2].glosses[0].text, "with dat., lacking.");
}

#[test]
fn zoega_part_c_compound_tables_and_pack_resolution() {
    use std::sync::Arc;
    use std::time::Instant;
    use wurda_lexicon::{COMPOUND_LAST_PART_MARKER, FormOrigin, Pack};
    use wurda_lexicon_builder::pack_writer::{FormInput, PackInput, PackMetaInput, PackWriter};
    use wurda_lexicon_builder::{
        ZOEGA_DICT_ENDINGS_LOCATOR, assign_zoega_compound_tables, has_compound_last_part_source,
    };

    let json = r#"[
        {"word":"hornkona","definitions":["f. woman at a corner."]},
        {"word":"hátíðisdagr","definitions":["m. feast day, holiday."]},
        {"word":"vinaskipti","definitions":["n. change of friends."]},
        {"word":"niðrfallssótt","definitions":["f. falling sickness."]},
        {"word":"skipleggja","definitions":["v. to lay out a ship."]},
        {"word":"happauðigr","definitions":["a. fortunate, lucky."]},
        {"word":"stubbr","definitions":["m. stub, stump."]},
        {"word":"lurkr","definitions":["(-s, -ar), m. cudgel."]},
        {"word":"miskunnr","definitions":["(-s, -ar), m. mercy."]},
        {"word":"þjófssamr","definitions":["a. thievish."]},
        {"word":"bókari","definitions":["m. book-keeper."]},
        {"word":"átt","definitions":["f. direction."]}
    ]"#;
    let (path, sha) = temp_json_file("part_c", json);

    let mk_form = |slot: &str, form: &str, rk: &str| FormInput {
        slot: slot.to_owned(),
        form: form.to_owned(),
        origin: FormOrigin::Wiktionary,
        rune_keys: vec![rk.to_owned()],
    };
    let mut kona = wikt_entry("non/kona-1", "kona", Pos::Noun, Some(Gender::Fem), "woman");
    kona.class = Some(FactInput {
        value: "noun.on.f".to_owned(),
        source: kona.sources[0].clone(),
        review: kona.review.clone(),
    });
    kona.forms = vec![mk_form(
        "Case=Gen|Definite=Ind|Number=Plur",
        "kvenna",
        "younger-futhark@1:kuina",
    )];

    let mut dagr = wikt_entry("non/dagr-1", "dagr", Pos::Noun, Some(Gender::Masc), "day");
    dagr.class = Some(FactInput {
        value: "noun.a.m".to_owned(),
        source: dagr.sources[0].clone(),
        review: dagr.review.clone(),
    });
    dagr.forms = vec![
        mk_form(
            "Case=Nom|Definite=Ind|Number=Sing",
            "dagr",
            "younger-futhark@1:takʀ",
        ),
        mk_form(
            "Case=Dat|Definite=Ind|Number=Sing",
            "degi",
            "younger-futhark@1:tiki",
        ),
    ];

    let mut skipti = wikt_entry(
        "non/skipti-1",
        "skipti",
        Pos::Noun,
        Some(Gender::Neut),
        "change",
    );
    skipti.class = Some(FactInput {
        value: "noun.ja.n".to_owned(),
        source: skipti.sources[0].clone(),
        review: skipti.review.clone(),
    });
    skipti.forms = vec![mk_form(
        "Case=Nom|Definite=Ind|Number=Sing",
        "skipti",
        "younger-futhark@1:skifti",
    )];

    let mut sott = wikt_entry(
        "non/sott-1",
        "sótt",
        Pos::Noun,
        Some(Gender::Fem),
        "sickness",
    );
    sott.class = Some(FactInput {
        value: "noun.i.f".to_owned(),
        source: sott.sources[0].clone(),
        review: sott.review.clone(),
    });
    sott.forms = vec![mk_form(
        "Case=Nom|Definite=Ind|Number=Sing",
        "sótt",
        "younger-futhark@1:sut",
    )];

    let mut leggja = wikt_entry("non/leggja-1", "leggja", Pos::Verb, None, "to lay");
    leggja.class = Some(FactInput {
        value: "verb.wk.1.short".to_owned(),
        source: leggja.sources[0].clone(),
        review: leggja.review.clone(),
    });
    leggja.forms = vec![mk_form("VerbForm=Inf", "leggja", "younger-futhark@1:likia")];

    // Adjective with Wiktionary forms and `class: None` (mirrors real `auðigr`).
    let mut audigr = wikt_entry("non/audigr-1", "auðigr", Pos::Adj, None, "wealthy");
    audigr.forms = vec![mk_form(
        "Case=Nom|Gender=Masc|Number=Sing|Strength=Strong",
        "auðigr",
        "younger-futhark@1:auþikʀ",
    )];

    // Excluded derivational heads present in Wiktionary.
    let mut samr = wikt_entry("non/samr-1", "samr", Pos::Adj, None, "same");
    samr.forms = vec![mk_form(
        "Case=Nom|Gender=Masc|Number=Sing|Strength=Strong",
        "samr",
        "younger-futhark@1:samʀ",
    )];
    let mut ari = wikt_entry("non/ari-1", "ari", Pos::Noun, Some(Gender::Masc), "eagle");
    ari.forms = vec![mk_form(
        "Case=Nom|Definite=Ind|Number=Sing",
        "ari",
        "younger-futhark@1:ari",
    )];

    // Known first-part stems.
    let mut entries = vec![
        kona,
        dagr,
        skipti,
        sott,
        leggja,
        audigr,
        samr,
        ari,
        wikt_entry("non/horn-1", "horn", Pos::Noun, Some(Gender::Neut), "horn"),
        wikt_entry(
            "non/hatid-1",
            "hátíð",
            Pos::Noun,
            Some(Gender::Fem),
            "feast",
        ),
        wikt_entry("non/vinr-1", "vin", Pos::Noun, Some(Gender::Masc), "friend"),
        wikt_entry(
            "non/nidrfall-1",
            "niðrfall",
            Pos::Noun,
            Some(Gender::Neut),
            "fall",
        ),
        wikt_entry("non/skip-1", "skip", Pos::Noun, Some(Gender::Neut), "ship"),
        wikt_entry("non/happ-1", "happ", Pos::Noun, Some(Gender::Neut), "luck"),
        wikt_entry(
            "non/thjofr-1",
            "þjóf",
            Pos::Noun,
            Some(Gender::Masc),
            "thief",
        ),
        wikt_entry("non/bok-1", "bók", Pos::Noun, Some(Gender::Fem), "book"),
    ];
    let mut id_map = IdMap::new();
    let (mut stats, _) = wurda_lexicon_builder::merge_zoega_with_pointers(
        ZoegaSource {
            path: &path,
            sha256: &sha,
        },
        "non",
        "2026-12-24",
        &mut entries,
        &BTreeMap::new(),
        &mut id_map,
        true,
    )
    .expect("merge zoega part c");
    let _ = std::fs::remove_file(&path);

    assign_zoega_compound_tables(&mut entries, &mut stats);

    let find = |lem: &str| {
        entries
            .iter()
            .find(|e| is_zoega_only(e) && e.lemma == lem)
            .unwrap_or_else(|| panic!("missing zoega-only {lem}"))
    };

    for lem in [
        "hornkona",
        "hátíðisdagr",
        "vinaskipti",
        "niðrfallssótt",
        "skipleggja",
        "happauðigr",
    ] {
        let e = find(lem);
        assert!(
            has_compound_last_part_source(e),
            "{lem} must be linked to a compound last part"
        );
        assert!(
            e.forms.is_empty(),
            "{lem} must not materialize forms in pack"
        );
    }
    assert!(find("happauðigr").class.is_none());
    assert!(find("stubbr").class.is_none());
    assert!(!has_compound_last_part_source(find("stubbr")));
    // `lurkr` keeps dictionary-ending `noun.a.m` unchanged.
    let lurkr = find("lurkr");
    assert_eq!(
        lurkr.class.as_ref().map(|c| c.value.as_str()),
        Some("noun.a.m")
    );
    assert!(matches!(
        lurkr.class.as_ref().map(|c| &c.source),
        Some(SourceInput::Work { work, locator })
            if work == ZOEGA_WORK_ID && locator == ZOEGA_DICT_ENDINGS_LOCATOR
    ));
    // `-ll`/`-nn`/`-ss` are disabled on `m_s_ar`.
    assert!(find("miskunnr").class.is_some()); // ends in `-r`
    // Excluded suffixes are NOT matched as compounds.
    assert!(!has_compound_last_part_source(find("þjófssamr")));
    assert!(!has_compound_last_part_source(find("bókari")));

    // Verify `Pack::compound_base_id` and `Pack::resolve_compound_forms` end-to-end.
    let bytes = PackWriter::write(&PackInput {
        meta: PackMetaInput {
            data_version: "2026.12.24-1".to_owned(),
            languages: vec!["non".to_owned()],
            sources: Vec::new(),
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: "test".to_owned(),
            builder_version: "0.1.0".to_owned(),
            alphabet_rule_pack: None,
            morphology_table_pack: None,
            orthography_majors: BTreeMap::new(),
        },
        entries: entries.clone(),
        redirects: Vec::new(),
    })
    .expect("write test pack");
    let pack = Pack::open(Arc::from(bytes)).expect("open test pack");

    let hk_id = find("hornkona").id.clone();
    let hk = pack.entry(&hk_id).expect("hornkona view");
    assert_eq!(pack.compound_base_id(&hk).as_deref(), Some("non/kona-1"));
    let t0 = Instant::now();
    let hk_rows = pack
        .resolve_compound_forms(&hk)
        .expect("resolve hornkona")
        .expect("compound forms");
    assert!(
        t0.elapsed().as_millis() < 10,
        "compound resolution exceeded 10 ms"
    );
    assert!(hk_rows.iter().any(|r| r.form == "hornkvenna"));
    assert_eq!(hk_rows[0].origin, FormOrigin::Generated);

    let hd_id = find("hátíðisdagr").id.clone();
    let hd = pack.entry(&hd_id).expect("hatidisdagr view");
    assert_eq!(pack.compound_base_id(&hd).as_deref(), Some("non/dagr-1"));
    let hd_rows = pack
        .resolve_compound_forms(&hd)
        .expect("resolve hatidisdagr")
        .expect("compound forms");
    assert!(hd_rows.iter().any(|r| r.form == "hátíðisdegi"));
    assert!(
        hd_rows
            .iter()
            .any(|r| r.form == "hátíðisdagr" && r.base_rune_keys.iter().any(|k| k.ends_with('ʀ')))
    );

    let ha_id = find("happauðigr").id.clone();
    let ha = pack.entry(&ha_id).expect("happaudigr view");
    assert_eq!(pack.compound_base_id(&ha).as_deref(), Some("non/audigr-1"));
    let ha_rows = pack
        .resolve_compound_forms(&ha)
        .expect("resolve happaudigr")
        .expect("compound forms");
    assert_eq!(ha_rows[0].form, "happauðigr");

    // Non-compound marker sanity.
    assert!(COMPOUND_LAST_PART_MARKER.contains("compound last part"));
    let stubbr = pack.entry(&find("stubbr").id).expect("stubbr view");
    assert!(pack.compound_base_id(&stubbr).is_none());
    assert!(
        pack.resolve_compound_forms(&stubbr)
            .expect("resolve stubbr")
            .is_none()
    );
}

#[test]
fn zoega_release_mode_is_gated_until_provenance_confirmed() {
    use std::path::Path;
    use wurda_lexicon_builder::{
        BuildExtraOptions, BuildMode, BuildRequest, DataRepoLayout, MAX_PACK_BYTES,
        PINNED_ZOEGA_SHA256, run_build_with_options,
    };

    let tmp = std::env::temp_dir().join("wurda_zoega_release_gate");
    let repo = DataRepoLayout::from_root(&tmp, "non");
    let err = run_build_with_options(
        &BuildRequest {
            language: "non",
            data_version: "2026.12.24-1",
            build_date: "2026-12-24",
            mode: BuildMode::Release,
            repo: &repo,
            extract_path: Path::new("missing.jsonl.gz"),
            output_dir: &tmp,
            previous_pack_bytes: None,
            download_base_url: None,
            alphabet: None,
            morphology: None,
        },
        MAX_PACK_BYTES,
        &BuildExtraOptions {
            zoega: Some(ZoegaSource {
                path: Path::new("zoega-no-markup.json"),
                sha256: PINNED_ZOEGA_SHA256,
            }),
            cross_pack: None,
        },
    )
    .expect_err("release build with --zoega must remain gated until maintainer confirms");
    assert!(
        err.to_string()
            .contains("gated until the digital text provenance"),
        "unexpected error: {err}"
    );
}

#[test]
fn zoega_scan_verified_headwords_and_vatn_ocr_fixes() {
    let raw = r#"[
        {"word":"frörinn","definitions":["a. frozen."]},
        {"word":"görsemi","definitions":["f. jewel."]},
        {"word":"kör","definitions":["(gen. karar), f. bed."]},
        {"word":"röri","definitions":["v. rowed."]},
        {"word":"þröngð","definitions":["f. throng."]},
        {"word":"öx","definitions":["n. ear of corn."]},
        {"word":"þrywja","definitions":["(þrumda), v. to lie, extend."]},
        {"word":"vatn","definitions":["(gen. vatris or vatz), n. (1) water; (2) fears."]}
    ]"#;
    let (path, sha) = temp_json_file("scan_fixes", raw);
    let mut entries = Vec::new();
    let mut id_map = IdMap::new();
    let (stats, _) = merge_zoega_with_pointers(
        ZoegaSource {
            path: &path,
            sha256: &sha,
        },
        "non",
        "2026-12-25",
        &mut entries,
        &BTreeMap::new(),
        &mut id_map,
        false,
    )
    .expect("merge scan-verified zoega entries");
    let _ = std::fs::remove_file(&path);

    let lemmas: Vec<&str> = entries.iter().map(|e| e.lemma.as_str()).collect();
    for expected in [
        "frørinn",
        "gørsemi",
        "kǫr",
        "røri",
        "þrøngð",
        "ǫx",
        "þrymja",
    ] {
        assert!(
            lemmas.contains(&expected),
            "expected lemma '{expected}' in {lemmas:?}"
        );
    }
    let vatn = entries.iter().find(|e| e.lemma == "vatn").expect("vatn");
    assert!(vatn.senses[0].glosses[0].text.contains("vatns"));
    assert!(vatn.senses[0].glosses[0].text.contains("tears"));
    assert!(!vatn.senses[0].glosses[0].text.contains("(gen. vatris"));
    assert!(!vatn.senses[0].glosses[0].text.contains("(2) fears"));
    assert!(
        stats
            .ocr_fixes
            .iter()
            .any(|f| f.from == "vatris" && f.to == "vatns")
    );
    assert!(
        stats
            .ocr_fixes
            .iter()
            .any(|f| f.from == "fears" && f.to == "tears")
    );
    assert!(
        stats
            .ocr_fixes
            .iter()
            .any(|f| f.from == "þrywja" && f.to == "þrymja")
    );
}

#[test]
fn zoega_two_pass_preview_build_reconciles_ids_and_is_byte_identical() {
    use std::fs;
    use wurda_lexicon_builder::{
        BuildExtraOptions, BuildMode, BuildRequest, DataRepoLayout, ID_MAP_HEADER, MAX_PACK_BYTES,
        run_build_with_options,
    };

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let root = std::env::temp_dir().join(format!("wurda_zoega_twopass_{nanos}"));
    let cfg_dir = root.join("config");
    let ids_dir = root.join("ids");
    let src_dir = root.join("sources");
    let out1 = root.join("out1");
    let out2 = root.join("out2");
    fs::create_dir_all(&cfg_dir).unwrap();
    fs::create_dir_all(&ids_dir).unwrap();
    fs::create_dir_all(&src_dir).unwrap();

    let extract_line = serde_json::json!({
        "lang_code": "non",
        "word": "ulfr",
        "pos": "noun",
        "head_templates": [{"name": "non-noun", "args": {"1": "m"}}],
        "senses": [{"glosses": ["wolf"]}]
    });
    let extract_raw = format!("{extract_line}\n");
    let extract_path = root.join("non-test.jsonl.gz");
    {
        use flate2::Compression;
        use flate2::write::GzEncoder;
        let f = fs::File::create(&extract_path).unwrap();
        let mut gz = GzEncoder::new(f, Compression::default());
        gz.write_all(extract_raw.as_bytes()).unwrap();
        gz.finish().unwrap();
    }
    let gz_sha = sha256_hex(&fs::read(&extract_path).unwrap());
    let content_sha = sha256_hex(extract_raw.as_bytes());

    let zoega_raw = r#"[
        {"word":"ulfr","definitions":["m. wolf (zoega)."]},
        {"word":"skógr","definitions":["m. forest."]}
    ]"#;
    let zoega_path = root.join("zoega.json");
    fs::write(&zoega_path, zoega_raw).unwrap();
    let zoega_sha = sha256_hex(zoega_raw.as_bytes());

    fs::write(
        src_dir.join("works.yaml"),
        "works:\n  zoega-1910:\n    author: Geir T. Zoega\n    title: Concise\n    year: 1910\n    publisher: Clarendon\n    kind: dictionary\n",
    )
    .unwrap();
    fs::write(root.join("reviewers.yaml"), "reviewers: {}\n").unwrap();
    fs::write(
        cfg_dir.join("non.toml"),
        format!(
            "[source]\nname = \"test\"\ndump_date = \"2026-10-01\"\nextracted = \"2026-10-30\"\nwiktextract_commit = \"abc\"\nextract = \"non-test.jsonl.gz\"\nextract_sha256 = \"{gz_sha}\"\nextract_content_sha256 = \"{content_sha}\"\n\n[language.non]\npairings = [\"non.younger-futhark.long-branch\"]\ndictionary_attested = true\n\n[release]\nmin_sdk = \"0.8.0\"\nfail_on_unexplained_form_differences = false\n"
        ),
    )
    .unwrap();

    let repo = DataRepoLayout::from_root(&root, "non");
    let res1 = run_build_with_options(
        &BuildRequest {
            language: "non",
            data_version: "2026.12.25-3",
            build_date: "2026-12-25",
            mode: BuildMode::Preview,
            repo: &repo,
            extract_path: &extract_path,
            output_dir: &out1,
            previous_pack_bytes: None,
            download_base_url: None,
            alphabet: None,
            morphology: None,
        },
        MAX_PACK_BYTES,
        &BuildExtraOptions {
            zoega: Some(ZoegaSource {
                path: &zoega_path,
                sha256: &zoega_sha,
            }),
            cross_pack: None,
        },
    )
    .expect("pass 1 preview build");
    assert!(res1.report.errors.is_empty(), "{:?}", res1.report.errors);

    // Pre-populate ids/non.tsv with both the Wiktionary and zoega:* rows to verify
    // Pass 2 reconciles zoega:* rows out of unmatched_ids with identical bytes.
    let tsv = format!(
        "{ID_MAP_HEADER}\nnon/ulfr-1\tulfr\tnoun\tulfr\t\tactive\t2026-12-25\nnon/skogr-1\tskógr\tnoun\tzoega:skógr\t\tactive\t2026-12-25\n"
    );
    fs::write(&repo.id_map_path, tsv).unwrap();

    let res2 = run_build_with_options(
        &BuildRequest {
            language: "non",
            data_version: "2026.12.25-3",
            build_date: "2026-12-25",
            mode: BuildMode::Preview,
            repo: &repo,
            extract_path: &extract_path,
            output_dir: &out2,
            previous_pack_bytes: None,
            download_base_url: None,
            alphabet: None,
            morphology: None,
        },
        MAX_PACK_BYTES,
        &BuildExtraOptions {
            zoega: Some(ZoegaSource {
                path: &zoega_path,
                sha256: &zoega_sha,
            }),
            cross_pack: None,
        },
    )
    .expect("pass 2 preview build");
    assert!(res2.report.errors.is_empty(), "{:?}", res2.report.errors);
    assert!(res2.report.new_ids.is_empty(), "{:?}", res2.report.new_ids);
    assert!(
        res2.report.unmatched_ids.is_empty(),
        "{:?}",
        res2.report.unmatched_ids
    );
    assert_eq!(res1.pack_sha256, res2.pack_sha256);

    let _ = fs::remove_dir_all(&root);
}
