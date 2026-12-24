//! Integration tests for round-trip pack writing, reading, versioning, and error handling.

use std::collections::BTreeMap;
use std::sync::Arc;

use sha2::{Digest, Sha256};
use wurda_lexicon::format::{Posting, align_up_16, fold_term};
use wurda_lexicon::{
    AffixKind, EntryRecord, EtymologyRelation, EtymologyView, FormOrigin, Gender, HEADER_SIZE,
    HitKind, LEMMA_POSTING_SLOT, NameKind, OverrideKind, Pack, PackCounts, PackError, PackHeader,
    PackMeta, PackSource, Pos, Position, RedirectRecord, RedirectTarget, Resolution, ReviewId,
    ReviewStatus, SECTION_ENTRY_SIZE, SECTION_FLAG_BLOCK_COMPRESSED, SectionEntry, SectionKind,
    SourceId,
};
use wurda_lexicon_builder::{
    DescendantInput, EntryInput, EtymologyInput, EtymologyLinkInput, FactInput, FormInput,
    FormOverrideInput, GlossInput, NameInput, PackInput, PackMetaInput, PackWriter, ReviewInput,
    SenseInput, SourceInput, WiktionaryFormInput, WriterError,
};

fn wiktionary_source(page: &str) -> SourceInput {
    SourceInput::Wiktionary {
        page: page.to_owned(),
        url: format!("https://en.wiktionary.org/wiki/Reconstruction:Proto-Germanic/{page}"),
        dump_date: "2026-10-01".to_owned(),
    }
}

fn imported_review() -> ReviewInput {
    ReviewInput {
        status: ReviewStatus::Imported,
        by: None,
        date: None,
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
                gender: Some(FactInput {
                    value: Gender::Neut,
                    source: wiktionary_source("swerdą"),
                    review: ReviewInput {
                        status: ReviewStatus::Verified,
                        by: Some("expert-1".to_owned()),
                        date: Some("2027-01-12".to_owned()),
                    },
                }),
                class: Some(FactInput {
                    value: "a-stem".to_owned(),
                    source: wiktionary_source("swerdą"),
                    review: imported_review(),
                }),
                stems: None,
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
                            text: "cutting blade".to_owned(),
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
                    links: vec![
                        EtymologyLinkInput {
                            relation: EtymologyRelation::Inherited,
                            lang: "ine-pro".to_owned(),
                            term: Some("*swerdhom".to_owned()),
                            gloss: Some("cutting tool".to_owned()),
                            target_id: None,
                            source: wiktionary_source("swerdą"),
                            review: imported_review(),
                        },
                        EtymologyLinkInput {
                            relation: EtymologyRelation::Uncertain,
                            lang: "gem-pro".to_owned(),
                            term: None,
                            gloss: Some("disputed".to_owned()),
                            target_id: None,
                            source: wiktionary_source("swerdą"),
                            review: imported_review(),
                        },
                    ],
                    descendants: vec![DescendantInput {
                        lang: "non".to_owned(),
                        term: "sverð".to_owned(),
                        roman: None,
                        target_id: None,
                        uncertain: false,
                        source: wiktionary_source("swerdą"),
                        review: imported_review(),
                        children: vec![DescendantInput {
                            lang: "is".to_owned(),
                            term: "sverð".to_owned(),
                            roman: None,
                            target_id: None,
                            uncertain: false,
                            source: wiktionary_source("swerdą"),
                            review: imported_review(),
                            children: vec![],
                        }],
                    }],
                },
            },
            EntryInput {
                id: "gem-pro/hildiz-1".to_owned(),
                lang: "gem-pro".to_owned(),
                lemma: "hildiz".to_owned(),
                pos: Pos::Noun,
                affix: None,
                gender: Some(FactInput {
                    value: Gender::Fem,
                    source: wiktionary_source("hildiz"),
                    review: imported_review(),
                }),
                class: Some(FactInput {
                    value: "i-stem".to_owned(),
                    source: wiktionary_source("hildiz"),
                    review: imported_review(),
                }),
                stems: None,
                overrides: vec![],
                senses: vec![SenseInput {
                    id: "s1".to_owned(),
                    glosses: vec![GlossInput {
                        lang: "en".to_owned(),
                        text: "battle".to_owned(),
                        source: wiktionary_source("hildiz"),
                        review: imported_review(),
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
                    review: ReviewInput {
                        status: ReviewStatus::Reviewed,
                        by: Some("andskur".to_owned()),
                        date: Some("2027-01-10".to_owned()),
                    },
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
                gender: Some(FactInput {
                    value: Gender::Masc,
                    source: wiktionary_source("gastiz"),
                    review: imported_review(),
                }),
                class: Some(FactInput {
                    value: "i-stem".to_owned(),
                    source: wiktionary_source("gastiz"),
                    review: imported_review(),
                }),
                stems: None,
                overrides: vec![],
                senses: vec![SenseInput {
                    id: "s1".to_owned(),
                    glosses: vec![GlossInput {
                        lang: "en".to_owned(),
                        text: "guest".to_owned(),
                        source: wiktionary_source("gastiz"),
                        review: imported_review(),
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
                    review: ReviewInput {
                        status: ReviewStatus::Reviewed,
                        by: Some("andskur".to_owned()),
                        date: Some("2027-01-10".to_owned()),
                    },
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
                affix: None,
                gender: None,
                class: Some(FactInput {
                    value: "strong-4".to_owned(),
                    source: wiktionary_source("beraną"),
                    review: imported_review(),
                }),
                stems: Some(FactInput {
                    value: vec![
                        "ber".to_owned(),
                        "bar".to_owned(),
                        "bēr".to_owned(),
                        "bur".to_owned(),
                    ],
                    source: wiktionary_source("beraną"),
                    review: imported_review(),
                }),
                overrides: vec![FormOverrideInput {
                    kind: OverrideKind::Form,
                    slot: "Pres.Ind.1Sg".to_owned(),
                    form: Some("berō".to_owned()),
                    source: SourceInput::Work {
                        work: "ringe-2006".to_owned(),
                        locator: "p. 241".to_owned(),
                    },
                    review: ReviewInput {
                        status: ReviewStatus::Reviewed,
                        by: Some("andskur".to_owned()),
                        date: Some("2027-01-11".to_owned()),
                    },
                }],
                senses: vec![],
                name: None,
                wiktionary_forms: vec![],
                rune_keys: vec![],
                sources: vec![wiktionary_source("beraną")],
                review: imported_review(),
                forms: vec![FormInput {
                    slot: "Pres.Ind.1Sg".to_owned(),
                    form: "berō".to_owned(),
                    origin: FormOrigin::Overridden,
                    rune_keys: vec!["elder.b.e.r.o".to_owned()],
                }],
                etymology: EtymologyInput::default(),
            },
            EntryInput {
                id: "gem-pro/ga-1".to_owned(),
                lang: "gem-pro".to_owned(),
                lemma: "ga-".to_owned(),
                pos: Pos::X,
                affix: Some(AffixKind::Prefix),
                gender: None,
                class: None,
                stems: None,
                overrides: vec![],
                senses: vec![],
                name: None,
                wiktionary_forms: vec![],
                rune_keys: vec![],
                sources: vec![wiktionary_source("ga-")],
                review: imported_review(),
                forms: vec![],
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

#[derive(Debug, PartialEq, Eq)]
enum ResolvedSource {
    Wiktionary {
        page: String,
        url: String,
        dump_date: String,
    },
    Work {
        work: String,
        locator: String,
    },
    Inscription {
        inscription: String,
    },
}

#[derive(Debug, PartialEq, Eq)]
struct ResolvedReview {
    status: ReviewStatus,
    by: Option<String>,
    date: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
struct ResolvedSense {
    id: String,
    glosses: Vec<(String, String, ResolvedSource, ResolvedReview)>,
    tags: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
struct ResolvedName {
    kind: NameKind,
    positions: Vec<Position>,
    compounding_stem: Option<String>,
    gender: Option<Gender>,
    sources: Vec<ResolvedSource>,
    review: ResolvedReview,
}

#[derive(Debug, PartialEq, Eq)]
struct ResolvedEntry {
    id: String,
    lang: String,
    lemma: String,
    pos: Pos,
    affix: Option<AffixKind>,
    gender: Option<(Gender, ResolvedSource, ResolvedReview)>,
    class: Option<(String, ResolvedSource, ResolvedReview)>,
    stems: Option<(Vec<String>, ResolvedSource, ResolvedReview)>,
    overrides: Vec<(
        OverrideKind,
        String,
        Option<String>,
        ResolvedSource,
        ResolvedReview,
    )>,
    senses: Vec<ResolvedSense>,
    name: Option<ResolvedName>,
    wiktionary_forms: Vec<(String, String)>,
    rune_keys: Vec<String>,
    sources: Vec<ResolvedSource>,
    review: ResolvedReview,
}

#[derive(Debug, PartialEq, Eq)]
struct ResolvedEtymologyLink {
    relation: EtymologyRelation,
    lang: String,
    term: Option<String>,
    gloss: Option<String>,
    target_id: Option<String>,
    source: ResolvedSource,
    review: ResolvedReview,
}

#[derive(Debug, PartialEq, Eq)]
struct ResolvedDescendant {
    parent_index: Option<u32>,
    lang: String,
    term: String,
    target_id: Option<String>,
    uncertain: bool,
    source: ResolvedSource,
    review: ResolvedReview,
}

#[derive(Debug, PartialEq, Eq)]
struct ResolvedEtymology {
    text: Option<String>,
    links: Vec<ResolvedEtymologyLink>,
    descendants: Vec<ResolvedDescendant>,
}

fn resolve_src_from_input(src: &SourceInput) -> ResolvedSource {
    match src {
        SourceInput::Wiktionary {
            page,
            url,
            dump_date,
        } => ResolvedSource::Wiktionary {
            page: page.clone(),
            url: url.clone(),
            dump_date: dump_date.clone(),
        },
        SourceInput::Work { work, locator } => ResolvedSource::Work {
            work: work.clone(),
            locator: locator.clone(),
        },
        SourceInput::Inscription { inscription } => ResolvedSource::Inscription {
            inscription: inscription.clone(),
        },
    }
}

fn resolve_rev_from_input(rev: &ReviewInput) -> ResolvedReview {
    ResolvedReview {
        status: rev.status,
        by: rev.by.clone(),
        date: rev.date.clone(),
    }
}

fn resolve_src_from_pack(pack: &Pack, src: SourceId) -> ResolvedSource {
    match pack.resolve_source_id(src).unwrap() {
        wurda_lexicon::ResolvedSource::Wiktionary {
            page,
            url,
            dump_date,
        } => ResolvedSource::Wiktionary {
            page,
            url,
            dump_date,
        },
        wurda_lexicon::ResolvedSource::Work { work, locator } => {
            ResolvedSource::Work { work, locator }
        }
        wurda_lexicon::ResolvedSource::Inscription { inscription } => {
            ResolvedSource::Inscription { inscription }
        }
    }
}

fn resolve_rev_from_pack(pack: &Pack, rev: ReviewId) -> ResolvedReview {
    let r = pack.resolve_review_id(rev).unwrap();
    ResolvedReview {
        status: r.status,
        by: r.by,
        date: r.date,
    }
}

fn expected_entry(input: &EntryInput) -> ResolvedEntry {
    ResolvedEntry {
        id: input.id.clone(),
        lang: input.lang.clone(),
        lemma: input.lemma.clone(),
        pos: input.pos,
        affix: input.affix,
        gender: input.gender.as_ref().map(|f| {
            (
                f.value,
                resolve_src_from_input(&f.source),
                resolve_rev_from_input(&f.review),
            )
        }),
        class: input.class.as_ref().map(|f| {
            (
                f.value.clone(),
                resolve_src_from_input(&f.source),
                resolve_rev_from_input(&f.review),
            )
        }),
        stems: input.stems.as_ref().map(|f| {
            (
                f.value.clone(),
                resolve_src_from_input(&f.source),
                resolve_rev_from_input(&f.review),
            )
        }),
        overrides: input
            .overrides
            .iter()
            .map(|o| {
                (
                    o.kind,
                    o.slot.clone(),
                    o.form.clone(),
                    resolve_src_from_input(&o.source),
                    resolve_rev_from_input(&o.review),
                )
            })
            .collect(),
        senses: input
            .senses
            .iter()
            .map(|s| ResolvedSense {
                id: s.id.clone(),
                glosses: s
                    .glosses
                    .iter()
                    .map(|g| {
                        (
                            g.lang.clone(),
                            g.text.clone(),
                            resolve_src_from_input(&g.source),
                            resolve_rev_from_input(&g.review),
                        )
                    })
                    .collect(),
                tags: s.tags.clone(),
            })
            .collect(),
        name: input.name.as_ref().map(|n| ResolvedName {
            kind: n.kind,
            positions: n.positions.clone(),
            compounding_stem: n.compounding_stem.clone(),
            gender: n.gender,
            sources: n.sources.iter().map(resolve_src_from_input).collect(),
            review: resolve_rev_from_input(&n.review),
        }),
        wiktionary_forms: input
            .wiktionary_forms
            .iter()
            .map(|w| (w.slot.clone(), w.form.clone()))
            .collect(),
        rune_keys: input.rune_keys.clone(),
        sources: input.sources.iter().map(resolve_src_from_input).collect(),
        review: resolve_rev_from_input(&input.review),
    }
}

fn actual_entry(pack: &Pack, rec: &EntryRecord) -> ResolvedEntry {
    ResolvedEntry {
        id: pack.string(rec.id).unwrap(),
        lang: pack.string(rec.lang).unwrap(),
        lemma: pack.string(rec.lemma).unwrap(),
        pos: rec.pos,
        affix: rec.affix,
        gender: rec.gender.as_ref().map(|f| {
            (
                f.value,
                resolve_src_from_pack(pack, f.source),
                resolve_rev_from_pack(pack, f.review),
            )
        }),
        class: rec.class.as_ref().map(|f| {
            (
                pack.string(f.value).unwrap(),
                resolve_src_from_pack(pack, f.source),
                resolve_rev_from_pack(pack, f.review),
            )
        }),
        stems: rec.stems.as_ref().map(|f| {
            (
                f.value.iter().map(|&s| pack.string(s).unwrap()).collect(),
                resolve_src_from_pack(pack, f.source),
                resolve_rev_from_pack(pack, f.review),
            )
        }),
        overrides: rec
            .overrides
            .iter()
            .map(|o| {
                (
                    o.kind,
                    pack.string(o.slot).unwrap(),
                    o.form.map(|s| pack.string(s).unwrap()),
                    resolve_src_from_pack(pack, o.source),
                    resolve_rev_from_pack(pack, o.review),
                )
            })
            .collect(),
        senses: rec
            .senses
            .iter()
            .map(|s| ResolvedSense {
                id: pack.string(s.id).unwrap(),
                glosses: s
                    .glosses
                    .iter()
                    .map(|g| {
                        (
                            pack.string(g.lang).unwrap(),
                            pack.string(g.text).unwrap(),
                            resolve_src_from_pack(pack, g.source),
                            resolve_rev_from_pack(pack, g.review),
                        )
                    })
                    .collect(),
                tags: s.tags.iter().map(|&t| pack.string(t).unwrap()).collect(),
            })
            .collect(),
        name: rec.name.as_ref().map(|n| ResolvedName {
            kind: n.kind,
            positions: n.positions.clone(),
            compounding_stem: n.compounding_stem.map(|s| pack.string(s).unwrap()),
            gender: n.gender,
            sources: n
                .sources
                .iter()
                .map(|&s| resolve_src_from_pack(pack, s))
                .collect(),
            review: resolve_rev_from_pack(pack, n.review),
        }),
        wiktionary_forms: rec
            .wiktionary_forms
            .iter()
            .map(|w| (pack.string(w.slot).unwrap(), pack.string(w.form).unwrap()))
            .collect(),
        rune_keys: rec
            .rune_keys
            .iter()
            .map(|&rk| pack.resolve_rune_key(rk).unwrap())
            .collect(),
        sources: rec
            .sources
            .iter()
            .map(|&s| resolve_src_from_pack(pack, s))
            .collect(),
        review: resolve_rev_from_pack(pack, rec.review),
    }
}

fn flatten_expected_descendants(
    node: &DescendantInput,
    parent_index: Option<u32>,
    out: &mut Vec<ResolvedDescendant>,
) {
    let idx = out.len() as u32;
    out.push(ResolvedDescendant {
        parent_index,
        lang: node.lang.clone(),
        term: node.term.clone(),
        target_id: node.target_id.clone(),
        uncertain: node.uncertain,
        source: resolve_src_from_input(&node.source),
        review: resolve_rev_from_input(&node.review),
    });
    for child in &node.children {
        flatten_expected_descendants(child, Some(idx), out);
    }
}

fn expected_etymology(input: &EtymologyInput) -> ResolvedEtymology {
    let mut descendants = Vec::new();
    for root in &input.descendants {
        flatten_expected_descendants(root, None, &mut descendants);
    }
    ResolvedEtymology {
        text: input.text.clone(),
        links: input
            .links
            .iter()
            .map(|l| ResolvedEtymologyLink {
                relation: l.relation,
                lang: l.lang.clone(),
                term: l.term.clone(),
                gloss: l.gloss.clone(),
                target_id: l.target_id.clone(),
                source: resolve_src_from_input(&l.source),
                review: resolve_rev_from_input(&l.review),
            })
            .collect(),
        descendants,
    }
}

fn flatten_resolved_descendants(
    nodes: &[wurda_lexicon::ResolvedDescendant],
    parent_index: Option<u32>,
    out: &mut Vec<ResolvedDescendant>,
) {
    for node in nodes {
        let idx = out.len() as u32;
        let source = match &node.source {
            wurda_lexicon::ResolvedSource::Wiktionary {
                page,
                url,
                dump_date,
            } => ResolvedSource::Wiktionary {
                page: page.clone(),
                url: url.clone(),
                dump_date: dump_date.clone(),
            },
            wurda_lexicon::ResolvedSource::Work { work, locator } => ResolvedSource::Work {
                work: work.clone(),
                locator: locator.clone(),
            },
            wurda_lexicon::ResolvedSource::Inscription { inscription } => {
                ResolvedSource::Inscription {
                    inscription: inscription.clone(),
                }
            }
        };
        out.push(ResolvedDescendant {
            parent_index,
            lang: node.lang.clone(),
            term: node.term.clone(),
            target_id: node.target_id.clone(),
            uncertain: node.uncertain,
            source,
            review: ResolvedReview {
                status: node.review.status,
                by: node.review.by.clone(),
                date: node.review.date.clone(),
            },
        });
        flatten_resolved_descendants(&node.children, Some(idx), out);
    }
}

fn actual_etymology(pack: &Pack, etym_view: &EtymologyView) -> ResolvedEtymology {
    let etym = etym_view.etymology();
    let (tree, truncated) = etym_view.descendants_tree_bounded(usize::MAX).unwrap();
    assert!(!truncated);
    let mut descendants = Vec::new();
    flatten_resolved_descendants(&tree, None, &mut descendants);
    ResolvedEtymology {
        text: etym.text.map(|s| pack.string(s).unwrap()),
        links: etym
            .links
            .iter()
            .map(|l| ResolvedEtymologyLink {
                relation: l.relation,
                lang: pack.string(l.lang).unwrap(),
                term: l.term.map(|s| pack.string(s).unwrap()),
                gloss: l.gloss.map(|s| pack.string(s).unwrap()),
                target_id: l.target_id.map(|s| pack.string(s).unwrap()),
                source: resolve_src_from_pack(pack, l.source),
                review: resolve_rev_from_pack(pack, l.review),
            })
            .collect(),
        descendants,
    }
}

#[test]
fn round_trip_pack_is_deterministic_and_complete() {
    let input = sample_pack_input();
    let bytes1 = PackWriter::write(&input).expect("pack write should succeed");

    // Shuffled entry and redirect order must produce byte-identical pack output.
    let mut shuffled = input.clone();
    shuffled.entries.reverse();
    shuffled.redirects.reverse();
    let bytes2 = PackWriter::write(&shuffled).expect("shuffled pack write should succeed");
    assert_eq!(bytes1, bytes2, "pack writer must be deterministic");

    Pack::verify_bytes(&bytes1).expect("verify_bytes must accept valid pack");
    let pack = Pack::open(Arc::from(bytes1)).expect("pack open should succeed");
    pack.verify().expect("section hashes should verify");

    assert_eq!(pack.header().major, 2);
    assert_eq!(pack.header().minor, 0);
    assert_eq!(pack.header().flags, 0);
    assert_eq!(pack.header().section_count, 16);
    assert_eq!(pack.entry_count(), 5);
    for section in pack.sections() {
        assert_eq!(section.offset % 16, 0, "section must be 16-byte aligned");
        let expected_flags = if matches!(
            section.kind,
            Some(
                SectionKind::Strings
                    | SectionKind::Entries
                    | SectionKind::Forms
                    | SectionKind::Postings
                    | SectionKind::Etym
                    | SectionKind::EtymNodes
                    | SectionKind::Sources
            )
        ) {
            SECTION_FLAG_BLOCK_COMPRESSED
        } else {
            0
        };
        assert_eq!(
            section.flags, expected_flags,
            "unexpected flags for section {:?}",
            section.kind
        );
    }

    let expected_meta = PackMeta {
        data_version: input.meta.data_version.clone(),
        languages: input.meta.languages.clone(),
        sources: input.meta.sources.clone(),
        licence: input.meta.licence.clone(),
        attribution: input.meta.attribution.clone(),
        builder_version: input.meta.builder_version.clone(),
        alphabet_rule_pack: input.meta.alphabet_rule_pack.clone(),
        morphology_table_pack: input.meta.morphology_table_pack.clone(),
        orthography_majors: input.meta.orthography_majors.clone(),
        counts: PackCounts {
            entries: 5,
            senses: 4,
            forms: 4,
            names: 2,
            redirects: 2,
            etymology_links: 2,
            descendants: 2,
        },
    };
    assert_eq!(pack.meta(), &expected_meta);

    // Exhaustive round-trip check across EVERY entry, form, and etymology node.
    let mut sorted_inputs = input.entries.clone();
    sorted_inputs.sort_by(|a, b| a.id.cmp(&b.id));

    let mut expected_id_map: BTreeMap<String, u32> = BTreeMap::new();
    let mut expected_lemma_map: BTreeMap<String, Vec<Posting>> = BTreeMap::new();
    let mut expected_form_map: BTreeMap<String, Vec<Posting>> = BTreeMap::new();
    let mut expected_gloss_map: BTreeMap<String, Vec<Posting>> = BTreeMap::new();
    let mut expected_runekey_map: BTreeMap<String, Vec<Posting>> = BTreeMap::new();

    for (entry_idx, entry_in) in sorted_inputs.iter().enumerate() {
        let entry_idx_u32 = entry_idx as u32;
        expected_id_map.insert(entry_in.id.clone(), entry_idx_u32);

        let view = pack
            .entry(&entry_in.id)
            .expect("every input entry must exist");
        let owned = view.to_owned().expect("entry deserialize should succeed");
        assert_eq!(
            actual_entry(&pack, &owned),
            expected_entry(entry_in),
            "entry {} mismatch",
            entry_in.id
        );

        let forms = pack
            .forms(&entry_in.id)
            .expect("forms view must exist")
            .to_owned()
            .expect("forms deserialize should succeed");
        let actual_forms: Vec<(String, String, FormOrigin, Vec<String>)> = forms
            .rows
            .iter()
            .map(|r| {
                (
                    pack.string(r.slot).unwrap(),
                    pack.string(r.form).unwrap(),
                    r.origin,
                    r.rune_keys
                        .iter()
                        .map(|&rk| pack.resolve_rune_key(rk).unwrap())
                        .collect(),
                )
            })
            .collect();
        let expected_forms: Vec<(String, String, FormOrigin, Vec<String>)> = entry_in
            .forms
            .iter()
            .map(|f| {
                (
                    f.slot.clone(),
                    f.form.clone(),
                    f.origin,
                    f.rune_keys.clone(),
                )
            })
            .collect();
        assert_eq!(
            actual_forms, expected_forms,
            "forms mismatch for {}",
            entry_in.id
        );

        let etym_view = pack
            .etymology(&entry_in.id)
            .expect("etymology view must exist");
        assert_eq!(
            actual_etymology(&pack, &etym_view),
            expected_etymology(&entry_in.etymology),
            "etymology mismatch for {}",
            entry_in.id
        );

        expected_lemma_map
            .entry(fold_term(&entry_in.lemma))
            .or_default()
            .push(Posting {
                entry_idx: entry_idx_u32,
                secondary: 0,
                flags: 0,
            });
        for rk in &entry_in.rune_keys {
            expected_runekey_map
                .entry(rk.clone())
                .or_default()
                .push(Posting {
                    entry_idx: entry_idx_u32,
                    secondary: LEMMA_POSTING_SLOT,
                    flags: 0,
                });
        }
        for (sense_idx, sense) in entry_in.senses.iter().enumerate() {
            let first = u32::from(sense_idx == 0);
            for gloss in &sense.glosses {
                for word in gloss
                    .text
                    .split(|c: char| !c.is_alphanumeric())
                    .filter(|s| !s.is_empty())
                    .map(str::to_lowercase)
                {
                    expected_gloss_map.entry(word).or_default().push(Posting {
                        entry_idx: entry_idx_u32,
                        secondary: sense_idx as u32,
                        flags: first,
                    });
                }
            }
        }
        for (form_idx, f) in entry_in.forms.iter().enumerate() {
            let origin_flag = match f.origin {
                FormOrigin::Generated => 0,
                FormOrigin::Overridden => 1,
                FormOrigin::Wiktionary => 2,
                FormOrigin::Curated => 3,
            };
            expected_form_map
                .entry(fold_term(&f.form))
                .or_default()
                .push(Posting {
                    entry_idx: entry_idx_u32,
                    secondary: form_idx as u32,
                    flags: origin_flag,
                });
            for rk in &f.rune_keys {
                expected_runekey_map
                    .entry(rk.clone())
                    .or_default()
                    .push(Posting {
                        entry_idx: entry_idx_u32,
                        secondary: form_idx as u32,
                        flags: origin_flag,
                    });
            }
        }
    }

    // Verify every single FST key and posting list matches expected.
    let actual_id_entries: BTreeMap<String, u32> = pack
        .id_index_entries()
        .expect("FST_ID stream")
        .into_iter()
        .collect();
    assert_eq!(actual_id_entries, expected_id_map);

    for (kind, expected_raw) in [
        (SectionKind::FstLemma, expected_lemma_map),
        (SectionKind::FstForm, expected_form_map),
        (SectionKind::FstGloss, expected_gloss_map),
        (SectionKind::FstRunekey, expected_runekey_map),
    ] {
        let mut normalized_expected = BTreeMap::new();
        for (k, mut list) in expected_raw {
            list.sort_unstable();
            list.dedup();
            normalized_expected.insert(k, list);
        }
        let actual: BTreeMap<String, Vec<Posting>> = pack
            .index_postings(kind)
            .expect("index postings")
            .into_iter()
            .collect();
        assert_eq!(actual, normalized_expected, "FST {kind:?} mismatch");
    }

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

    // Lemma, form, and rune-key hits (distinguishing lemma vs form hits).
    for query in ["swerda", "swerdą", "*swerdą"] {
        let hits = pack.by_lemma(query);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "gem-pro/swerda-1");
    }
    let form_hits = pack.by_form("swerdamaz");
    assert_eq!(form_hits.len(), 1);
    assert_eq!(
        form_hits[0].kind,
        HitKind::Form {
            slot: "Dat.Pl".to_owned(),
            origin: FormOrigin::Overridden
        }
    );
    let rune_hits = pack.by_rune_key("elder.s.w.e.r.d.a");
    assert_eq!(rune_hits.len(), 2);
    assert_eq!(rune_hits[0].kind, HitKind::Lemma);
    assert_eq!(
        rune_hits[1].kind,
        HitKind::Form {
            slot: "Nom.Sg".to_owned(),
            origin: FormOrigin::Generated
        }
    );
}

#[test]
fn rejects_unsupported_major_version() {
    let bytes = PackWriter::write(&sample_pack_input()).expect("write should succeed");
    for unsupported in [0u16, 1u16, 3u16, 99u16] {
        let mut mutated = bytes.clone();
        mutated[8..10].copy_from_slice(&unsupported.to_le_bytes());
        let err = Pack::open(Arc::from(mutated)).expect_err("must reject unsupported major");
        assert_eq!(err.code(), "pack_major");
        assert!(matches!(
            err,
            PackError::UnsupportedMajor {
                found,
                supported: 2
            } if found == unsupported
        ));
    }
}

fn build_pack_with_extra_section(
    minor: u16,
    extra_kind: u32,
    extra_flags: u32,
    extra_payload: &[u8],
) -> Vec<u8> {
    let orig = PackWriter::write(&sample_pack_input()).expect("write should succeed");
    let orig_header = PackHeader::decode(&orig).expect("header valid");
    let new_count = orig_header.section_count + 1;
    let old_table_end = HEADER_SIZE + (orig_header.section_count as usize) * SECTION_ENTRY_SIZE;
    let new_table_end = HEADER_SIZE + (new_count as usize) * SECTION_ENTRY_SIZE;
    let old_first_section_start = align_up_16(old_table_end);
    let new_first_section_start = align_up_16(new_table_end);
    let shift = new_first_section_start - old_first_section_start;

    let mut rebuilt = vec![0u8; new_first_section_start];
    rebuilt.extend_from_slice(&orig[old_first_section_start..]);
    rebuilt.resize(align_up_16(rebuilt.len()), 0);
    let extra_offset = rebuilt.len() as u64;
    rebuilt.extend_from_slice(extra_payload);

    let new_header = PackHeader {
        major: 2,
        minor,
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
        kind_raw: extra_kind,
        kind: SectionKind::from_u32(extra_kind),
        flags: extra_flags,
        offset: extra_offset,
        length: extra_payload.len() as u64,
        sha256: extra_hash,
    };
    let extra_dir_off = HEADER_SIZE + (orig_header.section_count as usize) * SECTION_ENTRY_SIZE;
    rebuilt[extra_dir_off..extra_dir_off + SECTION_ENTRY_SIZE]
        .copy_from_slice(&extra_entry.encode());
    rebuilt
}

#[test]
fn accepts_newer_minor_with_unknown_flagged_optional_section() {
    let rebuilt = build_pack_with_extra_section(1, 99, 1, b"future-optional-section");
    Pack::verify_bytes(&rebuilt).expect("verify_bytes must accept unknown flagged minor section");
    let pack = Pack::open(Arc::from(rebuilt)).expect("newer minor with unknown section must open");
    assert_eq!(pack.header().minor, 1);
    pack.verify()
        .expect("verify must check unknown sections too");
    assert_eq!(
        pack.entry("gem-pro/swerda-1").map(|e| e.lemma().to_owned()),
        Some("swerdą".to_owned())
    );
}

fn assert_bounds_msg(err: PackError, expected_substr: &str) {
    assert_eq!(err.code(), "pack_bounds");
    match err {
        PackError::Bounds(msg) => assert!(
            msg.contains(expected_substr),
            "expected bounds message containing {expected_substr:?}, got {msg:?}"
        ),
        other => panic!("expected PackError::Bounds, got {other:?}"),
    }
}

#[test]
fn rejects_corrupt_header_bounds_flags_archive_fst_and_tampered_payload() {
    let bytes = PackWriter::write(&sample_pack_input()).expect("write should succeed");
    let table_end = HEADER_SIZE + 16 * SECTION_ENTRY_SIZE;

    // 1. Bad magic.
    let mut bad_magic = bytes.clone();
    bad_magic[0] = b'X';
    assert_eq!(
        Pack::open(Arc::from(bad_magic)).unwrap_err().code(),
        "pack_magic"
    );

    // 2. Header shorter than 32 bytes (with valid magic).
    assert_bounds_msg(
        Pack::open(Arc::from(bytes[..16].to_vec())).unwrap_err(),
        "truncated pack header",
    );

    // 3. Non-zero header flags.
    let mut nonzero_hdr_flags = bytes.clone();
    nonzero_hdr_flags[12..16].copy_from_slice(&1u32.to_le_bytes());
    assert_bounds_msg(
        Pack::open(Arc::from(nonzero_hdr_flags)).unwrap_err(),
        "non-zero header flags",
    );

    // 4. Non-zero reserved header bytes (bytes 20..32).
    let mut nonzero_reserved = bytes.clone();
    nonzero_reserved[25] = 1;
    assert_bounds_msg(
        Pack::open(Arc::from(nonzero_reserved)).unwrap_err(),
        "non-zero reserved header bytes",
    );

    // 5. Invalid section flags: compression bit on raw META, reserved bit on STRINGS.
    let mut nonzero_sec_flags = bytes.clone();
    nonzero_sec_flags[HEADER_SIZE + 4..HEADER_SIZE + 8].copy_from_slice(&1u32.to_le_bytes());
    assert_bounds_msg(
        Pack::open(Arc::from(nonzero_sec_flags)).unwrap_err(),
        "block compression flag not allowed",
    );
    let mut reserved_sec_flags = bytes.clone();
    let str_flags_off = HEADER_SIZE + SECTION_ENTRY_SIZE + 4;
    reserved_sec_flags[str_flags_off..str_flags_off + 4].copy_from_slice(&2u32.to_le_bytes());
    assert_bounds_msg(
        Pack::open(Arc::from(reserved_sec_flags)).unwrap_err(),
        "reserved flags set on section 2",
    );

    // 6. Huge section_count.
    let mut huge_sections = bytes.clone();
    huge_sections[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_bounds_msg(
        Pack::open(Arc::from(huge_sections)).unwrap_err(),
        "section directory extends past end of pack",
    );

    // 7. Truncated pack.
    assert_bounds_msg(
        Pack::open(Arc::from(bytes[..bytes.len() / 2].to_vec())).unwrap_err(),
        "extends past end of pack",
    );

    // 8. Misaligned section offset.
    let mut misaligned = bytes.clone();
    let off_pos = HEADER_SIZE + 8;
    let orig_offset = u64::from_le_bytes(misaligned[off_pos..off_pos + 8].try_into().unwrap());
    misaligned[off_pos..off_pos + 8].copy_from_slice(&(orig_offset + 1).to_le_bytes());
    assert_bounds_msg(
        Pack::open(Arc::from(misaligned)).unwrap_err(),
        "not 16-byte aligned",
    );

    // 9. Overlapping sections (point section 1 at section 0's range).
    let mut overlapping = bytes.clone();
    let sec0 = SectionEntry::decode(
        &overlapping[HEADER_SIZE..HEADER_SIZE + SECTION_ENTRY_SIZE],
        table_end,
        overlapping.len(),
    )
    .unwrap();
    let sec1_off = HEADER_SIZE + SECTION_ENTRY_SIZE;
    overlapping[sec1_off + 8..sec1_off + 16].copy_from_slice(&sec0.offset.to_le_bytes());
    overlapping[sec1_off + 16..sec1_off + 24].copy_from_slice(&sec0.length.to_le_bytes());
    assert_bounds_msg(
        Pack::open(Arc::from(overlapping)).unwrap_err(),
        "overlapping sections in pack",
    );

    // 10. Missing required section (15 sections instead of 16).
    let mut missing_section = bytes.clone();
    missing_section[16..20].copy_from_slice(&15u32.to_le_bytes());
    assert_bounds_msg(
        Pack::open(Arc::from(missing_section)).unwrap_err(),
        "missing required section 16",
    );

    // 11. Tampered section payload bytes: verify_bytes fails immediately without decompression,
    //     and open passes while verify fails with pack_hash.
    let mut tampered = build_pack_with_extra_section(1, 99, 0, b"original-payload");
    let last_byte = tampered.len() - 1;
    tampered[last_byte] ^= 0x01;
    let err = Pack::verify_bytes(&tampered).expect_err("verify_bytes must reject tampered bytes");
    assert_eq!(err.code(), "pack_hash");
    let opened = Pack::open(Arc::from(tampered)).expect("open succeeds without verifying sha256");
    let err = opened
        .verify()
        .expect_err("verify must reject tampered section payload");
    assert_eq!(err.code(), "pack_hash");

    // 12a. Corrupt raw REVIEWS section: Pack::open rejects eagerly with pack_archive.
    let mut bad_reviews = bytes.clone();
    let reviews_dir = HEADER_SIZE + 15 * SECTION_ENTRY_SIZE;
    let reviews_entry = SectionEntry::decode(
        &bad_reviews[reviews_dir..reviews_dir + SECTION_ENTRY_SIZE],
        table_end,
        bad_reviews.len(),
    )
    .unwrap();
    bad_reviews[reviews_entry.offset as usize] = 0xff;
    assert_eq!(
        Pack::open(Arc::from(bad_reviews)).unwrap_err().code(),
        "pack_archive"
    );

    // 12b. Corrupt block 0 inside ENTRIES: Pack::open reads block 0 for the count header
    //      and rejects with pack_archive.
    let mut bad_entries = bytes.clone();
    let entries_dir = HEADER_SIZE + 2 * SECTION_ENTRY_SIZE;
    let entries_entry = SectionEntry::decode(
        &bad_entries[entries_dir..entries_dir + SECTION_ENTRY_SIZE],
        table_end,
        bad_entries.len(),
    )
    .unwrap();
    let entries_end = (entries_entry.offset + entries_entry.length) as usize;
    bad_entries[entries_end - 1] ^= 0xff;
    assert_eq!(
        Pack::open(Arc::from(bad_entries)).unwrap_err().code(),
        "pack_archive"
    );

    // 13. Corrupt FST interior bytes (FST_LEMMA): Pack::open must reject via fst::verify().
    let mut bad_fst = bytes;
    let fst_lemma_dir = HEADER_SIZE + 6 * SECTION_ENTRY_SIZE;
    let fst_entry = SectionEntry::decode(
        &bad_fst[fst_lemma_dir..fst_lemma_dir + SECTION_ENTRY_SIZE],
        table_end,
        bad_fst.len(),
    )
    .unwrap();
    let mid = (fst_entry.offset as usize) + (fst_entry.length as usize) / 2;
    bad_fst[mid] ^= 0xff;
    assert_eq!(
        Pack::open(Arc::from(bad_fst)).unwrap_err().code(),
        "pack_archive"
    );
}

#[test]
fn writer_rejects_duplicate_ids_conflicting_redirects_and_invalid_affix() {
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

    let mut bad_affix = sample_pack_input();
    bad_affix.entries[3].affix = Some(AffixKind::Prefix);
    let err = PackWriter::write(&bad_affix).expect_err("affix on non-X POS must fail");
    assert!(matches!(
        err,
        WriterError::InvalidEntry { reason, .. } if reason.contains("Pos::X")
    ));
}

#[test]
#[ignore = "timing benchmark run explicitly in --release mode"]
fn bench_5mb_pack_open_and_verify() {
    let base = sample_pack_input();
    let mut entries = Vec::new();
    for i in 0..3600usize {
        let mut entry = base.entries[0].clone();
        entry.id = format!("gem-pro/word-{i:05}-1");
        entry.lemma = format!("worda{i:05}ą");
        entry.rune_keys = vec![format!("elder.w.o.r.d.a.{i:05}")];
        for f in &mut entry.forms {
            f.form = format!("worda{i:05}maz");
            f.rune_keys = vec![format!("elder.w.o.r.d.a.{i:05}.m.a.z")];
        }
        entries.push(entry);
    }
    let big_input = PackInput {
        meta: base.meta,
        entries,
        redirects: base.redirects,
    };
    let bytes = PackWriter::write(&big_input).expect("5MB pack write");
    let size_mb = bytes.len() as f64 / (1024.0 * 1024.0);
    let shared: Arc<[u8]> = Arc::from(bytes);

    let t0 = std::time::Instant::now();
    let pack = Pack::open(Arc::clone(&shared)).expect("5MB pack open");
    let open_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let t1 = std::time::Instant::now();
    Pack::verify_bytes(&shared).expect("5MB pack verify_bytes");
    let verify_bytes_ms = t1.elapsed().as_secs_f64() * 1000.0;

    let t2 = std::time::Instant::now();
    pack.verify().expect("5MB pack verify");
    let verify_ms = t2.elapsed().as_secs_f64() * 1000.0;

    eprintln!(
        "5MB benchmark: size={size_mb:.2} MiB ({} bytes), open={open_ms:.2} ms, verify_bytes={verify_bytes_ms:.2} ms, verify={verify_ms:.2} ms",
        shared.len()
    );
}

#[test]
fn verify_rejects_deep_dag_descendant_count_mismatch_and_forged_postings_len() {
    // 1. 65-node chain (height 65 > MAX_DESCENDANT_TREE_DEPTH = 64) rejected by Pack::verify.
    let mut deep_input = sample_pack_input();
    let src = wiktionary_source("swerda");
    let rev = imported_review();
    let mut node = DescendantInput {
        lang: "enm".to_owned(),
        term: "leaf".to_owned(),
        roman: None,
        target_id: None,
        uncertain: false,
        source: src.clone(),
        review: rev.clone(),
        children: Vec::new(),
    };
    for i in 0..64 {
        node = DescendantInput {
            lang: "ang".to_owned(),
            term: format!("n{i}"),
            roman: None,
            target_id: None,
            uncertain: false,
            source: src.clone(),
            review: rev.clone(),
            children: vec![node],
        };
    }
    deep_input.entries[0].etymology.descendants = vec![node];
    let deep_bytes = PackWriter::write(&deep_input).expect("write deep chain");
    let deep_pack = Pack::open(Arc::from(deep_bytes)).expect("open deep chain");
    let err = deep_pack.verify().expect_err("depth 65 must fail verify");
    assert_eq!(err.code(), "pack_archive");

    // 2. Expanded descendant count mismatch against META.counts.descendants rejected by verify.
    let mut mismatch_bytes = PackWriter::write(&sample_pack_input()).expect("write sample");
    let table_end = HEADER_SIZE + 16 * SECTION_ENTRY_SIZE;
    let meta_entry = SectionEntry::decode(
        &mismatch_bytes[HEADER_SIZE..HEADER_SIZE + SECTION_ENTRY_SIZE],
        table_end,
        mismatch_bytes.len(),
    )
    .expect("meta entry");
    let meta_range = meta_entry.byte_range().expect("meta range");
    let mut meta: PackMeta =
        postcard::from_bytes(&mismatch_bytes[meta_range.clone()]).expect("meta decode");
    meta.counts.descendants = meta.counts.descendants.saturating_add(1);
    let new_meta = postcard::to_stdvec(&meta).expect("meta encode");
    assert_eq!(new_meta.len(), meta_range.len());
    mismatch_bytes[meta_range.clone()].copy_from_slice(&new_meta);
    let new_meta_hash: [u8; 32] = Sha256::digest(&new_meta).into();
    mismatch_bytes[HEADER_SIZE + 24..HEADER_SIZE + 56].copy_from_slice(&new_meta_hash);
    let mismatch_pack = Pack::open(Arc::from(mismatch_bytes)).expect("open mismatched META");
    let err = mismatch_pack
        .verify()
        .expect_err("descendant count mismatch must fail verify");
    assert_eq!(err.code(), "pack_archive");

    // 3. Forged POSTINGS uncompressed_len = 0x7FFF_FFFF must fail verify without OOM/panic.
    let mut forged_bytes = PackWriter::write(&sample_pack_input()).expect("write sample");
    let post_dir = HEADER_SIZE + 4 * SECTION_ENTRY_SIZE;
    let post_entry = SectionEntry::decode(
        &forged_bytes[post_dir..post_dir + SECTION_ENTRY_SIZE],
        table_end,
        forged_bytes.len(),
    )
    .expect("postings entry");
    let post_range = post_entry.byte_range().expect("postings range");
    forged_bytes[post_range.start..post_range.start + 4]
        .copy_from_slice(&0x7FFF_FFFFu32.to_le_bytes());
    let new_post_hash: [u8; 32] = Sha256::digest(&forged_bytes[post_range]).into();
    forged_bytes[post_dir + 24..post_dir + 56].copy_from_slice(&new_post_hash);
    let err = Pack::open(Arc::from(forged_bytes))
        .expect_err("forged uncompressed_len must fail open without OOM/panic");
    assert_eq!(err.code(), "pack_archive");
}

fn rewrite_section_bytes(pack_bytes: &[u8], kind: SectionKind, new_payload: &[u8]) -> Vec<u8> {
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
        let range = entry.byte_range().expect("section range");
        let data = if entry.kind == Some(kind) {
            new_payload.to_vec()
        } else {
            pack_bytes[range].to_vec()
        };
        entries.push(entry);
        payloads.push(data);
    }

    let mut out = Vec::new();
    out.extend_from_slice(&pack_bytes[..table_end]);
    for (i, (mut entry, data)) in entries.into_iter().zip(payloads).enumerate() {
        let aligned = align_up_16(out.len());
        out.resize(aligned, 0);
        let offset = out.len() as u64;
        out.extend_from_slice(&data);
        entry.offset = offset;
        entry.length = data.len() as u64;
        entry.sha256 = Sha256::digest(&data).into();
        let dir_off = HEADER_SIZE + i * SECTION_ENTRY_SIZE;
        out[dir_off..dir_off + SECTION_ENTRY_SIZE].copy_from_slice(&entry.encode());
    }
    out
}

#[test]
fn rejects_offset_table_bombs_and_unverified_diff_out_of_range_root() {
    use wurda_lexicon::EtymNodeId;
    use wurda_lexicon::record_codec::encode_etym_record;
    use wurda_lexicon_builder::BuildReport;
    use wurda_lexicon_builder::block_writer::compress_block_section;

    let base_bytes = PackWriter::write(&sample_pack_input()).expect("write sample");

    // 1. Compressed SOURCES offset-table bomb: count = 200_000 with zero offsets.
    let mut sources_raw = Vec::new();
    sources_raw.extend_from_slice(&200_000u32.to_le_bytes());
    sources_raw.resize(4 + 200_001 * 4, 0);
    let sources_comp = compress_block_section(&sources_raw).expect("compress sources bomb");
    let bomb_sources = rewrite_section_bytes(&base_bytes, SectionKind::Sources, &sources_comp);
    let err = Pack::open(Arc::from(bomb_sources))
        .expect_err("SOURCES offset-table bomb must fail open without large allocation");
    assert_eq!(err.code(), "pack_archive");

    // 2. Compressed ETYM_NODES offset-table bomb: count = 50_000, stride = 32, zero offsets.
    let mut nodes_raw = Vec::new();
    nodes_raw.extend_from_slice(&50_000u32.to_le_bytes());
    nodes_raw.extend_from_slice(&32u32.to_le_bytes());
    let chunk_count = 50_000u32.div_ceil(32) as usize;
    nodes_raw.resize(8 + (chunk_count + 1) * 4, 0);
    let nodes_comp = compress_block_section(&nodes_raw).expect("compress etym_nodes bomb");
    let bomb_nodes = rewrite_section_bytes(&base_bytes, SectionKind::EtymNodes, &nodes_comp);
    let err = Pack::open(Arc::from(bomb_nodes))
        .expect_err("ETYM_NODES offset-table bomb must fail open without large allocation");
    assert_eq!(err.code(), "pack_archive");

    // 3. Unverified pack with an out-of-range ETYM root_node ID must return Err from compute_diff.
    let base_pack = Pack::open(Arc::from(base_bytes.clone())).expect("open sample");
    let entry_count = base_pack.meta().counts.entries;
    let mut etym_blobs = Vec::with_capacity(entry_count as usize);
    for idx in 0..entry_count {
        let mut rec = base_pack
            .etymology_by_index_result(idx)
            .expect("etym view")
            .etymology()
            .clone();
        if idx == 0 {
            rec.root_nodes = vec![EtymNodeId(base_pack.etym_node_count() + 10)];
        }
        let blob = encode_etym_record(&rec).expect("encode etym");
        etym_blobs.push(blob);
    }
    let mut etym_raw = Vec::new();
    etym_raw.extend_from_slice(&entry_count.to_le_bytes());
    let mut offset = 0u32;
    etym_raw.extend_from_slice(&offset.to_le_bytes());
    for blob in &etym_blobs {
        offset += blob.len() as u32;
        etym_raw.extend_from_slice(&offset.to_le_bytes());
    }
    for blob in &etym_blobs {
        etym_raw.extend_from_slice(blob);
    }
    let etym_comp = compress_block_section(&etym_raw).expect("compress patched etym");
    let bad_etym_bytes = rewrite_section_bytes(&base_bytes, SectionKind::Etym, &etym_comp);
    let bad_pack = Pack::open(Arc::from(bad_etym_bytes)).expect("open unverified bad etym pack");
    let mut report = BuildReport::default();
    let err = report
        .compute_diff(&[], &BTreeMap::new(), &[], Some(&bad_pack), None)
        .expect_err("compute_diff on unverified out-of-range root must return Err");
    assert_eq!(err.code(), "pack_archive");
}

#[test]
fn descendant_romans_round_trip_dedup_diff_and_robustness() {
    use std::collections::BTreeMap;
    use wurda_lexicon::StringId;
    use wurda_lexicon::codec::{
        decode_descendant_romans_section, encode_descendant_romans_section,
    };
    use wurda_lexicon_builder::{BuildReport, verify_pack_matches_jsonl, write_jsonl_export};

    // 1. Two nodes identical except for `roman` must get distinct EtymNodeIds and round-trip losslessly.
    let mut input = sample_pack_input();
    input.entries[0].etymology.descendants = vec![
        DescendantInput {
            lang: "gmq-pro".to_owned(),
            term: "ᚺᛟᚱᚾᚨ".to_owned(),
            roman: Some("horna".to_owned()),
            target_id: None,
            uncertain: false,
            source: wiktionary_source("hurną"),
            review: imported_review(),
            children: vec![],
        },
        DescendantInput {
            lang: "got".to_owned(),
            term: "𐌷𐌰𐌿𐍂𐌽".to_owned(),
            roman: Some("haurn".to_owned()),
            target_id: None,
            uncertain: false,
            source: wiktionary_source("hurną"),
            review: imported_review(),
            children: vec![],
        },
        DescendantInput {
            lang: "yi".to_owned(),
            term: "האָרן".to_owned(),
            roman: Some("horn".to_owned()),
            target_id: None,
            uncertain: false,
            source: wiktionary_source("hurną"),
            review: imported_review(),
            children: vec![],
        },
        DescendantInput {
            lang: "gmq-pro".to_owned(),
            term: "ᚺᛟᚱᚾᚨ".to_owned(),
            roman: None,
            target_id: None,
            uncertain: false,
            source: wiktionary_source("hurną"),
            review: imported_review(),
            children: vec![],
        },
    ];

    let bytes = PackWriter::write(&input).expect("write format 2.2 pack");
    let pack = Pack::open(Arc::from(bytes.clone())).expect("open pack");
    pack.verify().expect("verify pack");
    assert_eq!(pack.header().major, 2);
    assert_eq!(pack.header().minor, 2);

    let etym = pack.etymology(&input.entries[0].id).expect("etym");
    let tree = etym.descendants_tree().expect("descendants");
    assert_eq!(tree.len(), 4);
    assert_eq!(tree[0].term, "ᚺᛟᚱᚾᚨ");
    assert_eq!(tree[0].roman.as_deref(), Some("horna"));
    assert_eq!(tree[1].term, "𐌷𐌰𐌿𐍂𐌽");
    assert_eq!(tree[1].roman.as_deref(), Some("haurn"));
    assert_eq!(tree[2].term, "האָרן");
    assert_eq!(tree[2].roman.as_deref(), Some("horn"));
    assert_eq!(tree[3].term, "ᚺᛟᚱᚾᚨ");
    assert_eq!(tree[3].roman, None);

    // JSONL round-trip preserves `roman` and omits it when absent.
    let mut expected_jsonl = Vec::new();
    write_jsonl_export(&mut expected_jsonl, &input).expect("export jsonl");
    let jsonl_str = String::from_utf8(expected_jsonl.clone()).expect("utf8");
    assert!(jsonl_str.contains("\"roman\":\"horna\""));
    assert!(jsonl_str.contains("\"roman\":\"haurn\""));
    assert!(jsonl_str.contains("\"roman\":\"horn\""));
    verify_pack_matches_jsonl(&pack, &expected_jsonl).expect("lossless jsonl round-trip");

    // 2. Diff detects added/changed `roman`.
    let mut without_roman = input.clone();
    without_roman.entries[0].etymology.descendants[0].roman = None;
    let old_bytes = PackWriter::write(&without_roman).expect("write old pack");
    let old_pack = Pack::open(Arc::from(old_bytes)).expect("open old pack");
    let mut report = BuildReport::default();
    report
        .compute_diff(&input.entries, &BTreeMap::new(), &[], Some(&old_pack), None)
        .expect("compute diff");
    assert!(
        report
            .changed_fields
            .iter()
            .any(|c| c.field == "etymology.descendants"),
        "diff must flag descendant roman change"
    );

    // 3. DESCENDANT_ROMANS codec rejects non-ascending, out-of-range, and trailing bytes.
    assert!(encode_descendant_romans_section(&[(2, StringId(0)), (2, StringId(1))]).is_err());
    assert!(encode_descendant_romans_section(&[(3, StringId(0)), (1, StringId(1))]).is_err());
    let valid = encode_descendant_romans_section(&[(0, StringId(1)), (4, StringId(2))]).unwrap();
    assert_eq!(
        decode_descendant_romans_section(&valid, 5, 3).unwrap(),
        vec![(0, StringId(1)), (4, StringId(2))]
    );
    assert!(decode_descendant_romans_section(&valid, 4, 3).is_err());
    assert!(decode_descendant_romans_section(&valid, 5, 2).is_err());
    let mut with_trailing = valid;
    with_trailing.push(0);
    assert!(decode_descendant_romans_section(&with_trailing, 5, 3).is_err());
}
