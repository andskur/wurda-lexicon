//! Integration tests for cross-language etymology link resolution and reverse `CrossLinks` (20).

use std::collections::BTreeMap;
use std::sync::Arc;

use wurda_lexicon::{EtymologyRelation, Pack, Pos, ReviewStatus};
use wurda_lexicon_builder::pack_writer::{
    DescendantInput, EntryInput, EtymologyInput, EtymologyLinkInput, GlossInput, PackInput,
    PackMetaInput, PackWriter, ReviewInput, SenseInput, SourceInput,
};
use wurda_lexicon_builder::{resolve_cross_pack_links, resolve_cross_pack_links_with_homographs};

fn mk_entry_with_pos(
    id: &str,
    lang: &str,
    lemma: &str,
    pos: Pos,
    links: Vec<EtymologyLinkInput>,
) -> EntryInput {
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
        lang: lang.to_owned(),
        lemma: lemma.to_owned(),
        pos,
        affix: None,
        gender: None,
        class: None,
        stems: None,
        overrides: vec![],
        senses: vec![SenseInput {
            id: "s1".to_owned(),
            glosses: vec![GlossInput {
                lang: "en".to_owned(),
                text: "gloss".to_owned(),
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
        etymology: EtymologyInput {
            text: None,
            links,
            descendants: vec![],
        },
    }
}

fn mk_entry(id: &str, lang: &str, lemma: &str, links: Vec<EtymologyLinkInput>) -> EntryInput {
    mk_entry_with_pos(id, lang, lemma, Pos::Noun, links)
}

fn build_pgmc_pack() -> Pack {
    let input = PackInput {
        meta: PackMetaInput {
            data_version: "2026.10.01-3".to_owned(),
            languages: vec!["gem-pro".to_owned()],
            sources: vec![],
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: "fixture".to_owned(),
            builder_version: "0.3.0".to_owned(),
            alphabet_rule_pack: None,
            morphology_table_pack: None,
            orthography_majors: BTreeMap::new(),
        },
        entries: vec![
            mk_entry("gem-pro/wulfaz-1", "gem-pro", "wulfaz", vec![]),
            mk_entry("gem-pro/ambig-1", "gem-pro", "ambig", vec![]),
            mk_entry("gem-pro/ambig-2", "gem-pro", "ambig", vec![]),
            mk_entry_with_pos("gem-pro/homo-1", "gem-pro", "homo", Pos::Noun, vec![]),
            mk_entry_with_pos("gem-pro/homo-2", "gem-pro", "homo", Pos::Verb, vec![]),
        ],
        redirects: vec![],
    };
    let bytes = PackWriter::write(&input).expect("write pgmc fixture");
    Pack::open(Arc::from(bytes)).expect("open pgmc fixture")
}

fn mk_link(rel: EtymologyRelation, term: &str, target_id: Option<&str>) -> EtymologyLinkInput {
    EtymologyLinkInput {
        relation: rel,
        lang: "gem-pro".to_owned(),
        term: Some(term.to_owned()),
        gloss: None,
        target_id: target_id.map(str::to_owned),
        source: SourceInput::Wiktionary {
            page: "ulfr".to_owned(),
            url: "https://en.wiktionary.org/wiki/ulfr".to_owned(),
            dump_date: "2026-10-01".to_owned(),
        },
        review: ReviewInput {
            status: ReviewStatus::Imported,
            by: None,
            date: None,
        },
    }
}

#[test]
fn resolves_unique_and_uncertain_skips_ambiguous_and_builds_reverse_index() {
    let pgmc = build_pgmc_pack();
    let mut non_entries = vec![
        mk_entry(
            "non/ulfr-1",
            "non",
            "ulfr",
            vec![mk_link(EtymologyRelation::Inherited, "*wulfaz", None)],
        ),
        mk_entry(
            "non/unc-1",
            "non",
            "unc",
            vec![mk_link(EtymologyRelation::Uncertain, "*wulfaz", None)],
        ),
        mk_entry(
            "non/ambig-1",
            "non",
            "ambig",
            vec![mk_link(EtymologyRelation::Inherited, "*ambig", None)],
        ),
    ];

    let cross = resolve_cross_pack_links(&mut non_entries, &pgmc).expect("resolve cross links");
    assert_eq!(
        non_entries[0].etymology.links[0].target_id.as_deref(),
        Some("gem-pro/wulfaz-1")
    );
    assert_eq!(
        non_entries[1].etymology.links[0].relation,
        EtymologyRelation::Uncertain
    );
    assert_eq!(
        non_entries[1].etymology.links[0].target_id.as_deref(),
        Some("gem-pro/wulfaz-1")
    );
    assert!(
        non_entries[2].etymology.links[0].target_id.is_none(),
        "ambiguous homograph must stay unresolved"
    );

    // PackWriter writes sorted by ID: ambig-1 (0), ulfr-1 (1), unc-1 (2).
    assert_eq!(cross.buckets.len(), 1);
    assert_eq!(cross.buckets[0].target_id, "gem-pro/wulfaz-1");
    assert_eq!(cross.buckets[0].entry_indices, vec![1, 2]);

    let non_input = PackInput {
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
        entries: non_entries,
        redirects: vec![],
    };
    let bytes = PackWriter::write_extended(&non_input, None, None, Some(&cross))
        .expect("write non pack with cross links");
    let non_pack = Pack::open(Arc::from(bytes)).expect("open non pack");
    non_pack.verify().expect("verify non pack");
    let back = non_pack.cross_links_to("gem-pro/wulfaz-1");
    let back_ids: Vec<&str> = back.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(back_ids, vec!["non/ulfr-1", "non/unc-1"]);
}

#[test]
fn dangling_explicit_cross_pack_target_fails_build() {
    let pgmc = build_pgmc_pack();
    let mut non_entries = vec![mk_entry(
        "non/bad-1",
        "non",
        "bad",
        vec![mk_link(
            EtymologyRelation::Inherited,
            "*missing",
            Some("gem-pro/missing-99"),
        )],
    )];
    let err = resolve_cross_pack_links(&mut non_entries, &pgmc)
        .expect_err("dangling explicit cross-pack target must fail");
    assert!(
        err.to_string().contains("gem-pro/missing-99"),
        "unexpected error: {err}"
    );
}

#[test]
fn pos_disambiguates_inherited_homographs_and_prefix_checks_dangling_target() {
    let pgmc = build_pgmc_pack();
    let mut non_entries = vec![
        mk_entry_with_pos(
            "non/homo-inh-1",
            "non",
            "homo",
            Pos::Verb,
            vec![mk_link(EtymologyRelation::Inherited, " *homo ", None)],
        ),
        mk_entry_with_pos(
            "non/homo-der-1",
            "non",
            "homo",
            Pos::Verb,
            vec![mk_link(EtymologyRelation::Derived, "*homo", None)],
        ),
    ];

    let cross = resolve_cross_pack_links(&mut non_entries, &pgmc).expect("resolve cross links");
    assert_eq!(
        non_entries[0].etymology.links[0].target_id.as_deref(),
        Some("gem-pro/homo-2"),
        "Inherited link must disambiguate homograph by POS"
    );
    assert!(
        non_entries[1].etymology.links[0].target_id.is_none(),
        "Derived link must leave homograph unresolved"
    );
    assert_eq!(cross.buckets.len(), 1);
    assert_eq!(cross.buckets[0].target_id, "gem-pro/homo-2");
    assert_eq!(cross.buckets[0].entry_indices, vec![1]);

    // Explicit target_id with target pack language prefix must fail even if link.lang differs.
    let mut other_lang_link = mk_link(
        EtymologyRelation::Borrowed,
        "*missing",
        Some("gem-pro/missing-prefix-1"),
    );
    other_lang_link.lang = "non".to_owned();
    let mut bad = vec![mk_entry(
        "non/bad-prefix-1",
        "non",
        "bad",
        vec![other_lang_link],
    )];
    let err = resolve_cross_pack_links(&mut bad, &pgmc)
        .expect_err("dangling explicit target_id with gem-pro/ prefix must fail");
    assert!(
        err.to_string().contains("non/bad-prefix-1")
            && err.to_string().contains("gem-pro/missing-prefix-1"),
        "unexpected error: {err}"
    );
}

#[test]
#[ignore = "requires WURDA_NON_PACK and WURDA_GEM_PRO_PACK env vars"]
fn real_packs_bidirectional_cross_links() {
    use std::collections::BTreeSet;
    use std::fs;
    use wurda_lexicon::SectionKind;

    let non_path = std::env::var("WURDA_NON_PACK").expect("set WURDA_NON_PACK");
    let pgmc_path = std::env::var("WURDA_GEM_PRO_PACK").expect("set WURDA_GEM_PRO_PACK");
    let non_bytes = fs::read(&non_path).expect("read non pack");
    let pgmc_bytes = fs::read(&pgmc_path).expect("read pgmc pack");

    let non_pack = Pack::open(Arc::from(non_bytes.clone())).expect("open non pack");
    let pgmc_pack = Pack::open(Arc::from(pgmc_bytes)).expect("open pgmc pack");
    non_pack.verify().expect("verify non pack");
    pgmc_pack.verify().expect("verify pgmc pack");

    let section_20_bytes = non_pack
        .sections()
        .iter()
        .find(|s| s.kind == Some(SectionKind::CrossLinks))
        .map(|s| s.length)
        .unwrap_or(0);
    println!(
        "non pack size: {} B, section 20 (CrossLinks) compressed: {} B",
        non_bytes.len(),
        section_20_bytes
    );

    let ulfr_etym = non_pack
        .etymology("non/ulfr-1")
        .expect("non/ulfr-1 etymology must exist");
    let ulfr_links: Vec<_> = ulfr_etym.etymology().links.iter().collect();
    assert!(
        ulfr_links.iter().any(|l| {
            l.target_id.and_then(|id| non_pack.string(id)).as_deref() == Some("gem-pro/wulfaz-1")
        }),
        "non/ulfr-1 must link to gem-pro/wulfaz-1, got: {:?}",
        ulfr_links
            .iter()
            .map(|l| (
                l.relation,
                non_pack.string(l.lang),
                l.term.and_then(|id| non_pack.string(id)),
                l.target_id.and_then(|id| non_pack.string(id)),
            ))
            .collect::<Vec<_>>()
    );
    let back = non_pack.cross_links_to("gem-pro/wulfaz-1");
    assert!(
        back.iter().any(|r| r.id == "non/ulfr-1"),
        "reverse cross_links_to(gem-pro/wulfaz-1) must include non/ulfr-1"
    );

    let mut non_entries_with_link = 0usize;
    let mut total_resolved_links = 0usize;
    let mut uncertain_resolved_links = 0usize;
    let mut unique_pgmc_targets = BTreeSet::new();
    let id_entries = non_pack.id_index_entries().expect("non id index");
    for (entry_id, idx) in id_entries {
        if let Some(etym_view) = non_pack.etymology_by_index(idx) {
            let mut has_pgmc_link = false;
            for link in &etym_view.etymology().links {
                if let Some(tid) = link.target_id.and_then(|id| non_pack.string(id))
                    && tid.starts_with("gem-pro/")
                {
                    assert!(
                        pgmc_pack.entry(&tid).is_some(),
                        "resolved cross-pack link {entry_id} -> {tid} missing in pgmc pack"
                    );
                    has_pgmc_link = true;
                    total_resolved_links += 1;
                    if link.relation == EtymologyRelation::Uncertain {
                        uncertain_resolved_links += 1;
                    }
                    unique_pgmc_targets.insert(tid);
                }
            }
            if has_pgmc_link {
                non_entries_with_link += 1;
            }
        }
    }
    println!(
        "resolved links: total={total_resolved_links}, non_entries={non_entries_with_link}, unique_pgmc_targets={}, uncertain={uncertain_resolved_links}",
        unique_pgmc_targets.len()
    );
    assert!(
        non_entries_with_link >= 1500,
        "expected >= 1500 non entries linking to gem-pro, got {non_entries_with_link}"
    );
}

#[test]
fn homographs_are_told_apart_by_their_descendants_and_then_by_meaning() {
    let word = |id: &str, lemma: &str, gloss: &str, descendant: Option<&str>| {
        let mut entry = mk_entry(id, "gem-pro", lemma, vec![]);
        entry.senses[0].glosses[0].text = gloss.to_owned();
        entry.etymology.descendants = descendant
            .map(|term| DescendantInput {
                lang: "got".to_owned(),
                term: term.to_owned(),
                roman: None,
                target_id: None,
                uncertain: false,
                source: entry.sources[0].clone(),
                review: entry.review.clone(),
                children: vec![],
            })
            .into_iter()
            .collect();
        entry
    };
    let input = PackInput {
        meta: PackMetaInput {
            data_version: "2026.10.01-3".to_owned(),
            languages: vec!["gem-pro".to_owned()],
            sources: vec![],
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: "fixture".to_owned(),
            builder_version: "0.3.0".to_owned(),
            alphabet_rule_pack: None,
            morphology_table_pack: None,
            orthography_majors: BTreeMap::new(),
        },
        entries: vec![
            word("gem-pro/buriz-1", "buriz", "son", Some("𐌱𐌰𐌿𐍂")),
            word("gem-pro/buriz-2", "buriz", "hill", None),
            word("gem-pro/wesana-1", "wesaną", "to be", Some("𐍅𐌹𐍃𐌰𐌽")),
            word(
                "gem-pro/wesana-2",
                "wesaną",
                "to consume, feast",
                Some("𐍅𐌹𐍃𐌰𐌽"),
            ),
        ],
        redirects: vec![],
    };
    let bytes = PackWriter::write(&input).expect("write");
    let target = Pack::open(Arc::from(bytes)).expect("open");
    let gothic = |id: &str, page: &str, term: &str, gloss: Option<&str>| {
        let mut link = mk_link(EtymologyRelation::Inherited, term, None);
        link.gloss = gloss.map(str::to_owned);
        mk_entry(id, "got", page, vec![link])
    };
    let entries = vec![
        gothic("got/baur-1", "𐌱𐌰𐌿𐍂", "*buriz", None),
        gothic("got/other-1", "𐌰", "*buriz", None),
        gothic("got/wisan-1", "𐍅𐌹𐍃𐌰𐌽", "*wesaną", Some("to be")),
        gothic("got/wisan-2", "𐍅𐌹𐍃𐌰𐌽", "*wesaną", Some("to feast")),
        gothic("got/wisan-3", "𐍅𐌹𐍃𐌰𐌽", "*wesaną", None),
    ];
    let targets = |entries: &[EntryInput]| -> Vec<Option<String>> {
        entries
            .iter()
            .map(|e| e.etymology.links[0].target_id.clone())
            .collect()
    };

    let mut linked = entries.clone();
    let cross = resolve_cross_pack_links_with_homographs(&mut linked, &target).expect("resolve");
    let id = |id: &str| Some(format!("gem-pro/{id}"));
    assert_eq!(
        targets(&linked),
        [id("buriz-1"), None, id("wesana-1"), id("wesana-2"), None]
    );
    assert_eq!(cross.buckets.len(), 3);

    let mut plain = entries;
    resolve_cross_pack_links(&mut plain, &target).expect("resolve");
    assert_eq!(targets(&plain), [None, None, None, None, None]);
}
