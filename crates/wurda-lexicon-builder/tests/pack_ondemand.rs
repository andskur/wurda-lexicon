//! Tests for compact Format 2.3 compatibility, on-demand Zoëga morphology generation,
//! inflected-form search, and real-pack latency budget (`<= 10 ms/call`).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use wurda_lexicon::blocks::SECTION_FLAG_BLOCK_COMPRESSED;
use wurda_lexicon::{
    EntryMetaRecord, EntryMetaSection, EntryRef, Gender, Pack, Pos, Resolution, ReviewStatus,
    SectionKind, fold_term, madr_compound_lemma_candidates, madr_compound_overrides,
};
use wurda_lexicon_builder::pack_writer::{
    EntryInput, EtymologyInput, FactInput, GlossInput, PackInput, PackMetaInput, PackWriter,
    ReviewInput, SenseInput, SourceInput,
};
use wurda_morphology::tags::{Gender as MorphGender, Slot};
use wurda_morphology::{
    AnalyseRequest, Form as MorphForm, GenerateRequest, Morphology, Origin as MorphOrigin,
    Override, PrincipalParts, Row as MorphRow,
};

fn generate_entry_forms(pack: &Pack, morph: &Morphology, entry_ref: &EntryRef) -> Vec<String> {
    let view = pack.entry(&entry_ref.id).expect("entry view");
    let class = match view.class() {
        Some(c) => c,
        None => return Vec::new(),
    };
    let rec = view.record();
    let gender = rec.gender.as_ref().map(|g| match g.value {
        wurda_lexicon::Gender::Masc => MorphGender::Masc,
        wurda_lexicon::Gender::Fem => MorphGender::Fem,
        wurda_lexicon::Gender::Neut => MorphGender::Neut,
    });
    let stems = rec.stems.as_ref().and_then(|s| {
        let vals: Vec<String> = s.value.iter().filter_map(|sid| pack.string(*sid)).collect();
        if vals.len() == 4 {
            Some(PrincipalParts {
                present: vals[0].clone(),
                past_sing: vals[1].clone(),
                past_plur: vals[2].clone(),
                past_participle: vals[3].clone(),
            })
        } else {
            None
        }
    });
    let mut ovs = Vec::new();
    if class == "noun.c1.m"
        && let Some(comp) = madr_compound_overrides(view.lemma())
    {
        let mut full_rows: BTreeMap<Slot, Vec<MorphForm>> = BTreeMap::new();
        for (slot_str, form_text) in comp {
            let slot = Slot::parse(slot_str).expect("slot");
            full_rows.entry(slot).or_default().push(MorphForm {
                text: form_text,
                runic_text: None,
                origin: MorphOrigin::Override,
                rules: Vec::new(),
            });
        }
        ovs.push(Override::Full {
            rows: full_rows
                .into_iter()
                .map(|(slot, forms)| MorphRow { slot, forms })
                .collect(),
        });
    }
    morph
        .generate(&GenerateRequest {
            language: view.lang().unwrap_or("non"),
            lemma: view.lemma(),
            class: &class,
            gender,
            stems: stems.as_ref(),
            overrides: &ovs,
        })
        .map(|p| {
            p.rows
                .into_iter()
                .flat_map(|r| r.forms.into_iter().map(|f| f.text))
                .collect()
        })
        .unwrap_or_default()
}

fn search_ondemand(pack: &Pack, morph: &Morphology, query: &str) -> Vec<String> {
    let q_fold = fold_term(query);
    let mut candidates = Vec::new();
    for hit in morph
        .analyse(&AnalyseRequest {
            language: "non",
            form: query,
            max: 16,
        })
        .unwrap_or_default()
    {
        if !candidates.contains(&hit.lemma) {
            candidates.push(hit.lemma);
        }
    }
    for cand in madr_compound_lemma_candidates(query) {
        if !candidates.contains(&cand) {
            candidates.push(cand);
        }
    }
    let mut matched_ids = Vec::new();
    for cand in candidates {
        for entry_ref in pack.by_lemma(&cand) {
            if matched_ids.contains(&entry_ref.id) {
                continue;
            }
            let forms = generate_entry_forms(pack, morph, &entry_ref);
            if forms.iter().any(|f| fold_term(f) == q_fold) {
                matched_ids.push(entry_ref.id);
            }
        }
    }
    matched_ids
}

#[test]
fn gem_pro_pack_without_extensions_keeps_minor_le_2_and_raw_fsts() {
    let src = SourceInput::Wiktionary {
        page: "*wulfaz".to_owned(),
        url: "https://en.wiktionary.org/wiki/Reconstruction:Proto-Germanic/wulfaz".to_owned(),
        dump_date: "2026-10-01".to_owned(),
    };
    let rev = ReviewInput {
        status: ReviewStatus::Imported,
        by: None,
        date: None,
    };
    let input = PackInput {
        meta: PackMetaInput {
            data_version: "2026.10.01-3".to_owned(),
            languages: vec!["gem-pro".to_owned()],
            sources: vec![],
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: "test".to_owned(),
            builder_version: "0.3.0".to_owned(),
            alphabet_rule_pack: None,
            morphology_table_pack: None,
            orthography_majors: BTreeMap::new(),
        },
        entries: vec![EntryInput {
            id: "gem-pro/wulfaz-1".to_owned(),
            lang: "gem-pro".to_owned(),
            lemma: "wulfaz".to_owned(),
            pos: Pos::Noun,
            affix: None,
            gender: None,
            class: None,
            stems: None,
            overrides: vec![],
            senses: vec![SenseInput {
                id: "s1".to_owned(),
                glosses: vec![GlossInput {
                    lang: "en".to_owned(),
                    text: "wolf".to_owned(),
                    source: src.clone(),
                    review: rev.clone(),
                }],
                tags: vec![],
            }],
            name: None,
            wiktionary_forms: vec![],
            rune_keys: vec![],
            sources: vec![src],
            review: rev,
            forms: vec![],
            etymology: EtymologyInput::default(),
        }],
        redirects: vec![],
    };
    let bytes = PackWriter::write(&input).expect("write gem-pro");
    let pack = Pack::open(Arc::from(bytes)).expect("open gem-pro");
    assert!(pack.header().minor <= 2);
    for sec in pack.sections() {
        if matches!(
            sec.kind,
            Some(
                SectionKind::FstId
                    | SectionKind::FstLemma
                    | SectionKind::FstForm
                    | SectionKind::FstGloss
                    | SectionKind::FstRunekey
            )
        ) {
            assert_eq!(sec.flags, 0, "gem-pro FST {:?} must remain raw", sec.kind);
        }
    }
}

#[test]
fn compact_non_fixture_pack_exercises_compressed_fsts_and_ondemand() {
    let src = SourceInput::Work {
        work: "zoega-1910".to_owned(),
        locator: "1910".to_owned(),
    };
    let rev = ReviewInput {
        status: ReviewStatus::Imported,
        by: None,
        date: None,
    };
    let mk = |id: &str,
              lemma: &str,
              pos: Pos,
              gender: Option<Gender>,
              class: Option<&str>,
              stems: Option<Vec<&str>>| EntryInput {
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
        class: class.map(|value| FactInput {
            value: value.to_owned(),
            source: src.clone(),
            review: rev.clone(),
        }),
        stems: stems.map(|vals| FactInput {
            value: vals.into_iter().map(str::to_owned).collect(),
            source: src.clone(),
            review: rev.clone(),
        }),
        overrides: vec![],
        senses: vec![SenseInput {
            id: "s1".to_owned(),
            glosses: vec![GlossInput {
                lang: "en".to_owned(),
                text: "fixture gloss".to_owned(),
                source: src.clone(),
                review: rev.clone(),
            }],
            tags: vec![],
        }],
        name: None,
        wiktionary_forms: vec![],
        rune_keys: vec![],
        sources: vec![src.clone()],
        review: rev.clone(),
        forms: vec![],
        etymology: EtymologyInput::default(),
    };
    let entries = vec![
        mk(
            "non/einhugsa-1",
            "einhugsa",
            Pos::Verb,
            None,
            Some("verb.wk.2"),
            None,
        ),
        mk(
            "non/hentiligr-1",
            "hentiligr",
            Pos::Adj,
            None,
            Some("adj.a"),
            None,
        ),
        mk(
            "non/lurkr-1",
            "lurkr",
            Pos::Noun,
            Some(Gender::Masc),
            Some("noun.a.m"),
            None,
        ),
        mk(
            "non/raena-1",
            "ræna",
            Pos::Verb,
            None,
            Some("verb.wk.1.long"),
            Some(vec!["ræn", "rænt", "rænt", "rænt"]),
        ),
        mk(
            "non/stubbr-1",
            "stubbr",
            Pos::Noun,
            Some(Gender::Masc),
            None,
            None,
        ),
        mk(
            "non/ulundarmadr-1",
            "úlundarmaðr",
            Pos::Noun,
            Some(Gender::Masc),
            Some("noun.c1.m"),
            None,
        ),
    ];
    let entry_meta = EntryMetaSection {
        records: (0..entries.len())
            .map(|idx| EntryMetaRecord {
                entry_idx: idx as u32,
                dictionary_attested: true,
                no_table_reason: if entries[idx].id == "non/stubbr-1" {
                    Some("no safe inflection class identified".to_owned())
                } else {
                    None
                },
                reconstructed_senses: vec![],
            })
            .collect(),
    };
    let input = PackInput {
        meta: PackMetaInput {
            data_version: "2026.12.24-1".to_owned(),
            languages: vec!["non".to_owned()],
            sources: vec![],
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: "fixture".to_owned(),
            builder_version: "0.3.0".to_owned(),
            alphabet_rule_pack: None,
            morphology_table_pack: None,
            orthography_majors: BTreeMap::new(),
        },
        entries,
        redirects: vec![],
    };
    let bytes = PackWriter::write_extended(&input, None, Some(&entry_meta), None)
        .expect("write compact non fixture");
    let pack = Pack::open(Arc::from(bytes)).expect("open compact non fixture");
    pack.verify().expect("verify compact non fixture");
    assert_eq!(pack.header().minor, 3);
    for sec in pack.sections() {
        if matches!(
            sec.kind,
            Some(
                SectionKind::FstId
                    | SectionKind::FstLemma
                    | SectionKind::FstForm
                    | SectionKind::FstGloss
                    | SectionKind::FstRunekey
                    | SectionKind::EntryMeta
            )
        ) {
            assert_eq!(
                sec.flags, SECTION_FLAG_BLOCK_COMPRESSED,
                "format 2.3 section {:?} must be block-compressed",
                sec.kind
            );
        }
    }

    let morph = Morphology::builtin();
    for (lemma, expected_form) in [
        ("lurkr", "lurkar"),
        ("úlundarmaðr", "úlundarmenn"),
        ("ræna", "rænta"),
        ("einhugsa", "einhugsaði"),
        ("hentiligr", "hentiligt"),
    ] {
        let refs = pack.by_lemma(lemma);
        assert!(!refs.is_empty(), "missing {lemma}");
        let forms = generate_entry_forms(&pack, morph, &refs[0]);
        assert!(
            forms.iter().any(|f| f == expected_form),
            "{lemma} expected {expected_form}"
        );
    }
    let stubbr_idx = match pack.resolve("non/stubbr-1") {
        Resolution::Found { entry_index } => entry_index,
        other => panic!("expected found stubbr, got {other:?}"),
    };
    assert_eq!(
        pack.entry_meta(stubbr_idx)
            .and_then(|m| m.no_table_reason.as_deref()),
        Some("no safe inflection class identified")
    );
    for (query, expected_lemma) in [
        ("lurkar", "lurkr"),
        ("lurkum", "lurkr"),
        ("lurkinn", "lurkr"),
        ("úlundarmenn", "úlundarmaðr"),
    ] {
        let ids = search_ondemand(&pack, morph, query);
        assert!(
            ids.iter()
                .any(|id| { pack.entry(id).is_some_and(|e| e.lemma() == expected_lemma) }),
            "query {query} failed to find {expected_lemma}: {ids:?}"
        );
    }
}

#[test]
#[ignore = "set WURDA_NON_PACK to test the real compact Old Norse pack"]
fn real_compact_old_norse_pack_ondemand_and_latency_budget() {
    let Ok(raw_path) = std::env::var("WURDA_NON_PACK") else {
        eprintln!("skipping: WURDA_NON_PACK is not set");
        return;
    };
    let pack_path = Path::new(&raw_path);
    let bytes = std::fs::read(pack_path).expect("read compact non pack");
    assert!(
        bytes.len() <= 5_000_000,
        "pack exceeded 5 MB budget: {}",
        bytes.len()
    );
    let pack = Pack::open(Arc::from(bytes)).expect("open compact non pack");
    pack.verify().expect("verify compact non pack");
    assert_eq!(pack.entry_count(), 32_190);
    let morph = Morphology::builtin();

    // Zoëga-only words with safe tables generate forms on demand.
    for (lemma, expected_form) in [
        ("lurkr", "lurkar"),
        ("úlundarmaðr", "úlundarmenn"),
        ("ræna", "rænta"),
        ("einhugsa", "einhugsaði"),
        ("hentiligr", "hentiligt"),
    ] {
        let refs = pack.by_lemma(lemma);
        assert!(!refs.is_empty(), "missing {lemma}");
        let forms = generate_entry_forms(&pack, morph, &refs[0]);
        assert!(
            forms.iter().any(|f| f == expected_form),
            "{lemma} expected {expected_form}, got {:?}",
            &forms[..forms.len().min(8)]
        );
    }

    // stubbr stays searchable without a table and exposes EntryMeta reason.
    let stubbr_refs = pack.by_lemma("stubbr");
    assert!(!stubbr_refs.is_empty());
    let stubbr_idx = match pack.resolve(&stubbr_refs[0].id) {
        Resolution::Found { entry_index } => entry_index,
        other => panic!("expected found stubbr, got {other:?}"),
    };
    let stubbr_meta = pack.entry_meta(stubbr_idx).expect("stubbr meta");
    assert!(stubbr_meta.dictionary_attested);
    assert_eq!(
        stubbr_meta.no_table_reason.as_deref(),
        Some("no safe inflection class identified")
    );

    // Inflected-form search finds Zoëga-only words.
    for (query, expected_lemma) in [
        ("lurkar", "lurkr"),
        ("lurkum", "lurkr"),
        ("lurkinn", "lurkr"),
        ("úlundarmenn", "úlundarmaðr"),
    ] {
        let ids = search_ondemand(&pack, morph, query);
        assert!(
            ids.iter()
                .any(|id| { pack.entry(id).is_some_and(|e| e.lemma() == expected_lemma) }),
            "query {query} failed to find {expected_lemma}: {ids:?}"
        );
    }

    // Latency budget check: <= 10 ms per call across 100 lookups.
    let queries = ["lurkar", "lurkum", "lurkinn", "úlundarmenn"];
    let start = Instant::now();
    for i in 0..100 {
        let _ = search_ondemand(&pack, morph, queries[i % queries.len()]);
    }
    let avg_ms = start.elapsed().as_secs_f64() * 1000.0 / 100.0;
    eprintln!("on-demand search avg = {avg_ms:.3} ms/call");
    assert!(
        avg_ms <= 10.0,
        "on-demand search exceeded 10 ms budget: {avg_ms:.3} ms/call"
    );
}
