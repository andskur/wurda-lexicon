//! Format 2.0 real-pack lossless verification, 5 MB size gate, determinism, and speed tests.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::sync::Arc;
#[cfg(not(debug_assertions))]
use std::time::{Duration, Instant};

use serde::Deserialize;
#[cfg(not(debug_assertions))]
use wurda_lexicon::SearchQuery;
use wurda_lexicon::blocks::BlockIndex;
use wurda_lexicon::{
    AffixKind, EtymologyRelation, FormOrigin, Gender, HEADER_SIZE, NameKind, OverrideKind, Pack,
    PackHeader, PackSource, Pos, Position, RedirectRecord, RedirectTarget, ReviewStatus,
    SECTION_ENTRY_SIZE, SectionEntry,
};
use wurda_lexicon_builder::{
    DescendantInput, EntryInput, EtymologyInput, EtymologyLinkInput, FactInput, FormInput,
    FormOverrideInput, GlossInput, MAX_PACK_BYTES, NameInput, PackInput, PackMetaInput, PackWriter,
    ReviewInput, SenseInput, SourceInput, WiktionaryFormInput, verify_pack_matches_jsonl,
    write_jsonl_export,
};

#[derive(Deserialize)]
struct MetaLine {
    data_version: String,
    languages: Vec<String>,
    licence: String,
    attribution: String,
    builder_version: String,
    alphabet_rule_pack: Option<String>,
    morphology_table_pack: Option<String>,
    orthography_majors: BTreeMap<String, u16>,
    sources: Vec<PackSource>,
    redirects: Vec<RedirectLine>,
}

#[derive(Deserialize)]
struct RedirectLine {
    old_id: String,
    status: String,
    target_id: Option<String>,
}

#[derive(Deserialize)]
struct EntryLine {
    id: String,
    lang: String,
    lemma: String,
    pos: String,
    affix: Option<String>,
    gender: Option<FactLine<String>>,
    class: Option<FactLine<String>>,
    stems: Option<FactLine<Vec<String>>>,
    overrides: Vec<OverrideLine>,
    rune_keys: Vec<String>,
    senses: Vec<SenseLine>,
    forms: Vec<FormLine>,
    wiktionary_forms: Vec<WiktFormLine>,
    etymology_text: Option<String>,
    etymology_links: Vec<LinkLine>,
    descendants: Vec<DescLine>,
    name: Option<NameLine>,
    sources: Vec<SourceLine>,
    review: ReviewLine,
}

#[derive(Deserialize)]
struct FactLine<T> {
    value: T,
    source: SourceLine,
    review: ReviewLine,
}

#[derive(Deserialize)]
struct OverrideLine {
    kind: String,
    slot: String,
    form: Option<String>,
    source: SourceLine,
    review: ReviewLine,
}

#[derive(Deserialize)]
struct SenseLine {
    id: String,
    tags: Vec<String>,
    glosses: Vec<GlossLine>,
}

#[derive(Deserialize)]
struct GlossLine {
    lang: String,
    text: String,
    source: SourceLine,
    review: ReviewLine,
}

#[derive(Deserialize)]
struct FormLine {
    slot: String,
    form: String,
    origin: String,
    rune_keys: Vec<String>,
}

#[derive(Deserialize)]
struct WiktFormLine {
    slot: String,
    form: String,
}

#[derive(Deserialize)]
struct LinkLine {
    relation: String,
    lang: String,
    term: Option<String>,
    gloss: Option<String>,
    target_id: Option<String>,
    source: SourceLine,
    review: ReviewLine,
}

#[derive(Deserialize)]
struct DescLine {
    lang: String,
    term: String,
    target_id: Option<String>,
    uncertain: bool,
    source: SourceLine,
    review: ReviewLine,
    children: Vec<DescLine>,
}

#[derive(Deserialize)]
struct NameLine {
    kind: String,
    positions: Vec<String>,
    compounding_stem: Option<String>,
    gender: Option<String>,
    sources: Vec<SourceLine>,
    review: ReviewLine,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum SourceLine {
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

#[derive(Deserialize)]
struct ReviewLine {
    status: String,
    by: Option<String>,
    date: Option<String>,
}

fn cvt_src(s: SourceLine) -> SourceInput {
    match s {
        SourceLine::Wiktionary {
            page,
            url,
            dump_date,
        } => SourceInput::Wiktionary {
            page,
            url,
            dump_date,
        },
        SourceLine::Work { work, locator } => SourceInput::Work { work, locator },
        SourceLine::Inscription { inscription } => SourceInput::Inscription { inscription },
    }
}

fn cvt_rev(r: ReviewLine) -> ReviewInput {
    ReviewInput {
        status: match r.status.as_str() {
            "imported" => ReviewStatus::Imported,
            "reviewed" => ReviewStatus::Reviewed,
            "verified" => ReviewStatus::Verified,
            other => panic!("unknown review status: {other}"),
        },
        by: r.by,
        date: r.date,
    }
}

fn cvt_pos(s: &str) -> Pos {
    match s {
        "NOUN" => Pos::Noun,
        "PROPN" => Pos::Propn,
        "VERB" => Pos::Verb,
        "ADJ" => Pos::Adj,
        "ADV" => Pos::Adv,
        "PRON" => Pos::Pron,
        "DET" => Pos::Det,
        "NUM" => Pos::Num,
        "ADP" => Pos::Adp,
        "CCONJ" => Pos::Cconj,
        "PART" => Pos::Part,
        "INTJ" => Pos::Intj,
        "X" => Pos::X,
        other => panic!("unknown pos: {other}"),
    }
}

fn cvt_gender(s: &str) -> Gender {
    match s {
        "Masc" | "masc" | "m" => Gender::Masc,
        "Fem" | "fem" | "f" => Gender::Fem,
        "Neut" | "neut" | "n" => Gender::Neut,
        other => panic!("unknown gender: {other}"),
    }
}

fn cvt_desc(d: DescLine) -> DescendantInput {
    DescendantInput {
        lang: d.lang,
        term: d.term,
        roman: None,
        target_id: d.target_id,
        uncertain: d.uncertain,
        source: cvt_src(d.source),
        review: cvt_rev(d.review),
        children: d.children.into_iter().map(cvt_desc).collect(),
    }
}

fn load_jsonl_pack_input(path: &Path) -> PackInput {
    let f = File::open(path).expect("open jsonl");
    let reader: Box<dyn Read> = if path.extension().and_then(|e| e.to_str()) == Some("zst") {
        Box::new(zstd::stream::read::Decoder::new(f).expect("zstd decoder"))
    } else {
        Box::new(f)
    };
    let mut lines = BufReader::new(reader).lines();
    let meta_str = lines.next().expect("meta line").expect("read meta");
    let meta: MetaLine = serde_json::from_str(&meta_str).expect("parse meta");
    let mut entries = Vec::new();
    for line in lines {
        let line = line.expect("read line");
        if line.is_empty() {
            continue;
        }
        let e: EntryLine = serde_json::from_str(&line).expect("parse entry");
        entries.push(EntryInput {
            id: e.id,
            lang: e.lang,
            lemma: e.lemma,
            pos: cvt_pos(&e.pos),
            affix: e.affix.as_deref().map(|a| match a {
                "prefix" | "Prefix" => AffixKind::Prefix,
                "suffix" | "Suffix" => AffixKind::Suffix,
                other => panic!("unknown affix: {other}"),
            }),
            gender: e.gender.map(|g| FactInput {
                value: cvt_gender(&g.value),
                source: cvt_src(g.source),
                review: cvt_rev(g.review),
            }),
            class: e.class.map(|c| FactInput {
                value: c.value,
                source: cvt_src(c.source),
                review: cvt_rev(c.review),
            }),
            stems: e.stems.map(|s| FactInput {
                value: s.value,
                source: cvt_src(s.source),
                review: cvt_rev(s.review),
            }),
            overrides: e
                .overrides
                .into_iter()
                .map(|o| FormOverrideInput {
                    kind: match o.kind.as_str() {
                        "form" | "Form" => OverrideKind::Form,
                        "addition" | "Addition" => OverrideKind::Addition,
                        "defective" | "Defective" => OverrideKind::Defective,
                        "full_table" | "FullTable" => OverrideKind::FullTable,
                        other => panic!("unknown override kind: {other}"),
                    },
                    slot: o.slot,
                    form: o.form,
                    source: cvt_src(o.source),
                    review: cvt_rev(o.review),
                })
                .collect(),
            senses: e
                .senses
                .into_iter()
                .map(|s| SenseInput {
                    id: s.id,
                    tags: s.tags,
                    glosses: s
                        .glosses
                        .into_iter()
                        .map(|g| GlossInput {
                            lang: g.lang,
                            text: g.text,
                            source: cvt_src(g.source),
                            review: cvt_rev(g.review),
                        })
                        .collect(),
                })
                .collect(),
            name: e.name.map(|n| NameInput {
                kind: match n.kind.as_str() {
                    "name" | "Name" => NameKind::Name,
                    "element" | "Element" => NameKind::Element,
                    other => panic!("unknown name kind: {other}"),
                },
                positions: n
                    .positions
                    .into_iter()
                    .map(|p| match p.as_str() {
                        "first" | "First" => Position::First,
                        "second" | "Second" => Position::Second,
                        other => panic!("unknown position: {other}"),
                    })
                    .collect(),
                compounding_stem: n.compounding_stem,
                gender: n.gender.as_deref().map(cvt_gender),
                sources: n.sources.into_iter().map(cvt_src).collect(),
                review: cvt_rev(n.review),
            }),
            wiktionary_forms: e
                .wiktionary_forms
                .into_iter()
                .map(|w| WiktionaryFormInput {
                    slot: w.slot,
                    form: w.form,
                })
                .collect(),
            rune_keys: e.rune_keys,
            sources: e.sources.into_iter().map(cvt_src).collect(),
            review: cvt_rev(e.review),
            forms: e
                .forms
                .into_iter()
                .map(|f| FormInput {
                    slot: f.slot,
                    form: f.form,
                    origin: match f.origin.as_str() {
                        "generated" | "Generated" => FormOrigin::Generated,
                        "overridden" | "Overridden" => FormOrigin::Overridden,
                        "wiktionary" | "Wiktionary" => FormOrigin::Wiktionary,
                        "curated" | "Curated" => FormOrigin::Curated,
                        other => panic!("unknown form origin: {other}"),
                    },
                    rune_keys: f.rune_keys,
                })
                .collect(),
            etymology: EtymologyInput {
                text: e.etymology_text,
                links: e
                    .etymology_links
                    .into_iter()
                    .map(|l| EtymologyLinkInput {
                        relation: match l.relation.as_str() {
                            "inherited" | "Inherited" => EtymologyRelation::Inherited,
                            "derived" | "Derived" => EtymologyRelation::Derived,
                            "borrowed" | "Borrowed" => EtymologyRelation::Borrowed,
                            "cognate" | "Cognate" => EtymologyRelation::Cognate,
                            "uncertain" | "Uncertain" => EtymologyRelation::Uncertain,
                            other => panic!("unknown relation: {other}"),
                        },
                        lang: l.lang,
                        term: l.term,
                        gloss: l.gloss,
                        target_id: l.target_id,
                        source: cvt_src(l.source),
                        review: cvt_rev(l.review),
                    })
                    .collect(),
                descendants: e.descendants.into_iter().map(cvt_desc).collect(),
            },
        });
    }
    let redirects = meta
        .redirects
        .into_iter()
        .map(|r| RedirectRecord {
            old_id: r.old_id,
            target: if r.status == "retired" {
                RedirectTarget::Retired
            } else {
                RedirectTarget::Redirect(r.target_id.expect("target_id"))
            },
        })
        .collect();
    PackInput {
        meta: PackMetaInput {
            data_version: meta.data_version,
            languages: meta.languages,
            sources: meta.sources,
            licence: meta.licence,
            attribution: meta.attribution,
            builder_version: meta.builder_version,
            alphabet_rule_pack: meta.alphabet_rule_pack,
            morphology_table_pack: meta.morphology_table_pack,
            orthography_majors: meta.orthography_majors,
        },
        entries,
        redirects,
    }
}

fn print_section_sizes(bytes: &[u8]) {
    let header = PackHeader::decode(bytes).expect("header");
    let count = header.section_count as usize;
    let table_end = HEADER_SIZE + count * SECTION_ENTRY_SIZE;
    eprintln!("SECTION SIZES (total pack = {} bytes):", bytes.len());
    for i in 0..count {
        let dir_off = HEADER_SIZE + i * SECTION_ENTRY_SIZE;
        let entry = SectionEntry::decode(
            &bytes[dir_off..dir_off + SECTION_ENTRY_SIZE],
            table_end,
            bytes.len(),
        )
        .expect("section entry");
        let range = entry.byte_range().expect("range");
        let compressed = entry.flags & wurda_lexicon::SECTION_FLAG_BLOCK_COMPRESSED != 0;
        let uncomp = if compressed {
            BlockIndex::parse(&bytes[range.clone()])
                .expect("block index")
                .uncompressed_len() as usize
        } else {
            range.len()
        };
        eprintln!(
            "  {:<12?} stored={:>9}  uncompressed={:>9}  compressed={}",
            entry.kind,
            range.len(),
            uncomp,
            compressed
        );
    }
}

#[cfg(not(debug_assertions))]
fn measure_cold_warm<R>(label: &str, bytes: &Arc<[u8]>, mut f: impl FnMut(&Pack) -> R) {
    let cold_pack = Pack::open(Arc::clone(bytes)).expect("open cold");
    let t0 = Instant::now();
    let _ = f(&cold_pack);
    let cold = t0.elapsed();

    let mut warm_runs: Vec<Duration> = (0..5)
        .map(|_| {
            let t = Instant::now();
            let _ = f(&cold_pack);
            t.elapsed()
        })
        .collect();
    warm_runs.sort();
    let warm = warm_runs[warm_runs.len() / 2];
    eprintln!(
        "  {label:<36} cold={:>8.3} ms  warm={:>8.3} ms",
        cold.as_secs_f64() * 1000.0,
        warm.as_secs_f64() * 1000.0
    );
    assert!(
        cold.as_micros() < 10_000,
        "{label} cold took {cold:?} (budget < 10 ms)"
    );
    assert!(
        warm.as_micros() < 10_000,
        "{label} warm took {warm:?} (budget < 10 ms)"
    );
}

#[test]
fn fixture_pack_v2_lossless_size_and_determinism() {
    let src_a = SourceInput::Wiktionary {
        page: "swerda".to_owned(),
        url: "https://en.wiktionary.org/wiki/Reconstruction:Proto-Germanic/swerda".to_owned(),
        dump_date: "2026-10-01".to_owned(),
    };
    let src_work = SourceInput::Work {
        work: "pokorny".to_owned(),
        locator: "p. 1020".to_owned(),
    };
    let rev = ReviewInput {
        status: ReviewStatus::Imported,
        by: None,
        date: None,
    };
    let child = DescendantInput {
        lang: "enm".to_owned(),
        term: "swerd".to_owned(),
        roman: None,
        target_id: None,
        uncertain: false,
        source: src_a.clone(),
        review: rev.clone(),
        children: Vec::new(),
    };
    let input = PackInput {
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
            builder_version: "test".to_owned(),
            alphabet_rule_pack: Some("1".to_owned()),
            morphology_table_pack: Some("1".to_owned()),
            orthography_majors: BTreeMap::from([("gem-pro.elder-futhark".to_owned(), 1)]),
        },
        entries: vec![EntryInput {
            id: "gem-pro/swerda-1".to_owned(),
            lang: "gem-pro".to_owned(),
            lemma: "swerdą".to_owned(),
            pos: Pos::Noun,
            affix: None,
            gender: Some(FactInput {
                value: Gender::Neut,
                source: src_a.clone(),
                review: rev.clone(),
            }),
            class: Some(FactInput {
                value: "noun.a.n".to_owned(),
                source: src_a.clone(),
                review: rev.clone(),
            }),
            stems: None,
            overrides: Vec::new(),
            senses: vec![SenseInput {
                id: "s1".to_owned(),
                tags: vec!["weapon".to_owned()],
                glosses: vec![GlossInput {
                    lang: "en".to_owned(),
                    text: "sword".to_owned(),
                    source: src_a.clone(),
                    review: rev.clone(),
                }],
            }],
            name: Some(NameInput {
                kind: NameKind::Element,
                positions: vec![Position::First],
                compounding_stem: None,
                gender: Some(Gender::Neut),
                sources: vec![src_work.clone()],
                review: rev.clone(),
            }),
            wiktionary_forms: Vec::new(),
            rune_keys: vec!["elder-futhark.early@1:swerda".to_owned()],
            sources: vec![src_a.clone()],
            review: rev.clone(),
            forms: vec![FormInput {
                slot: "Case=Nom|Number=Sing".to_owned(),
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
                    source: src_work,
                    review: rev.clone(),
                }],
                descendants: vec![DescendantInput {
                    lang: "ang".to_owned(),
                    term: "sweord".to_owned(),
                    roman: None,
                    target_id: None,
                    uncertain: false,
                    source: src_a,
                    review: rev,
                    children: vec![child.clone(), child],
                }],
            },
        }],
        redirects: vec![RedirectRecord {
            old_id: "gem-pro/old-swerda-1".to_owned(),
            target: RedirectTarget::Redirect("gem-pro/swerda-1".to_owned()),
        }],
    };

    let wpk1 = PackWriter::write(&input).expect("write 1");
    let wpk2 = PackWriter::write(&input).expect("write 2");
    assert_eq!(wpk1, wpk2, "pack writer must be deterministic");
    assert!(wpk1.len() <= MAX_PACK_BYTES);

    let pack = Pack::open(Arc::from(wpk1)).expect("open");
    pack.verify().expect("verify");

    let mut jsonl = Vec::new();
    let count = write_jsonl_export(&mut jsonl, &input).expect("write jsonl");
    assert_eq!(count, 1);
    let verified = verify_pack_matches_jsonl(&pack, &jsonl).expect("lossless verify");
    assert_eq!(verified, 1);
}

#[test]
fn verify_pack_matches_jsonl_rejects_mutations_and_line_count_mismatches() {
    use wurda_lexicon_builder::ExportError;

    let src = SourceInput::Wiktionary {
        page: "swerda".to_owned(),
        url: "https://en.wiktionary.org/wiki/Reconstruction:Proto-Germanic/swerda".to_owned(),
        dump_date: "2026-10-01".to_owned(),
    };
    let rev = ReviewInput {
        status: ReviewStatus::Imported,
        by: None,
        date: None,
    };
    let child_a = DescendantInput {
        lang: "enm".to_owned(),
        term: "swerd".to_owned(),
        roman: None,
        target_id: None,
        uncertain: false,
        source: src.clone(),
        review: rev.clone(),
        children: Vec::new(),
    };
    let child_b = DescendantInput {
        lang: "non".to_owned(),
        term: "sverd".to_owned(),
        roman: None,
        target_id: None,
        uncertain: false,
        source: src.clone(),
        review: rev.clone(),
        children: Vec::new(),
    };
    let make_input = |gloss: &str, page: &str, c1: DescendantInput, c2: DescendantInput| {
        let gsrc = SourceInput::Wiktionary {
            page: page.to_owned(),
            url: format!("https://en.wiktionary.org/wiki/Reconstruction:Proto-Germanic/{page}"),
            dump_date: "2026-10-01".to_owned(),
        };
        PackInput {
            meta: PackMetaInput {
                data_version: "2026.10.01-1".to_owned(),
                languages: vec!["gem-pro".to_owned()],
                sources: Vec::new(),
                licence: "CC BY-SA 4.0".to_owned(),
                attribution: "Wiktionary contributors".to_owned(),
                builder_version: "test".to_owned(),
                alphabet_rule_pack: None,
                morphology_table_pack: None,
                orthography_majors: BTreeMap::new(),
            },
            entries: vec![EntryInput {
                id: "gem-pro/swerda-1".to_owned(),
                lang: "gem-pro".to_owned(),
                lemma: "swerdą".to_owned(),
                pos: Pos::Noun,
                affix: None,
                gender: None,
                class: None,
                stems: None,
                overrides: Vec::new(),
                senses: vec![SenseInput {
                    id: "s1".to_owned(),
                    tags: Vec::new(),
                    glosses: vec![GlossInput {
                        lang: "en".to_owned(),
                        text: gloss.to_owned(),
                        source: gsrc,
                        review: rev.clone(),
                    }],
                }],
                name: None,
                wiktionary_forms: Vec::new(),
                rune_keys: Vec::new(),
                sources: vec![src.clone()],
                review: rev.clone(),
                forms: Vec::new(),
                etymology: EtymologyInput {
                    text: None,
                    links: Vec::new(),
                    descendants: vec![DescendantInput {
                        lang: "ang".to_owned(),
                        term: "sweord".to_owned(),
                        roman: None,
                        target_id: None,
                        uncertain: false,
                        source: src.clone(),
                        review: rev.clone(),
                        children: vec![c1, c2],
                    }],
                },
            }],
            redirects: Vec::new(),
        }
    };

    let base_input = make_input("sword", "swerda", child_a.clone(), child_b.clone());
    let pack = Pack::open(Arc::from(
        PackWriter::write(&base_input).expect("write base"),
    ))
    .expect("open base");
    let mut base_jsonl = Vec::new();
    write_jsonl_export(&mut base_jsonl, &base_input).expect("write base jsonl");
    assert_eq!(verify_pack_matches_jsonl(&pack, &base_jsonl).unwrap(), 1);

    let assert_line2_mismatch = |label: &str, bad_input: &PackInput| {
        let mut bad_jsonl = Vec::new();
        write_jsonl_export(&mut bad_jsonl, bad_input).expect("write bad jsonl");
        match verify_pack_matches_jsonl(&pack, &bad_jsonl) {
            Err(ExportError::LosslessMismatch(msg)) => {
                assert!(msg.contains("line 2"), "{label}: expected line 2 in {msg}");
            }
            other => panic!("{label}: expected LosslessMismatch, got {other:?}"),
        }
    };

    // Changed gloss.
    assert_line2_mismatch(
        "changed gloss",
        &make_input("blade", "swerda", child_a.clone(), child_b.clone()),
    );
    // Changed source page.
    assert_line2_mismatch(
        "changed source",
        &make_input("sword", "other", child_a.clone(), child_b.clone()),
    );
    // Changed descendant term.
    let mut renamed_child = child_a.clone();
    renamed_child.term = "swerdt".to_owned();
    assert_line2_mismatch(
        "changed descendant term",
        &make_input("sword", "swerda", renamed_child, child_b.clone()),
    );
    // Swapped child order.
    assert_line2_mismatch(
        "swapped children",
        &make_input("sword", "swerda", child_b, child_a),
    );

    // Extra line.
    let mut extra_line = base_jsonl.clone();
    extra_line.extend_from_slice(b"{}\n");
    match verify_pack_matches_jsonl(&pack, &extra_line) {
        Err(ExportError::LosslessMismatch(msg)) => {
            assert!(msg.contains("line count mismatch"), "got {msg}");
        }
        other => panic!("extra line: expected LosslessMismatch, got {other:?}"),
    }

    // Missing entry line (meta line only).
    let meta_only = base_jsonl
        .split(|&b| b == b'\n')
        .next()
        .expect("meta line")
        .to_vec();
    match verify_pack_matches_jsonl(&pack, &meta_only) {
        Err(ExportError::LosslessMismatch(msg)) => {
            assert!(msg.contains("line count mismatch"), "got {msg}");
        }
        other => panic!("missing line: expected LosslessMismatch, got {other:?}"),
    }
}

#[test]
#[ignore = "set WURDA_REAL_JSONL to the exported .jsonl or .jsonl.zst path to run full real-pack lossless, size, determinism, and --release speed checks"]
fn real_draft_pack_v2_lossless_size_determinism_and_speed() {
    let Some(path_os) = std::env::var_os("WURDA_REAL_JSONL") else {
        eprintln!("skipping: WURDA_REAL_JSONL not set");
        return;
    };
    let path = Path::new(&path_os);
    let input = load_jsonl_pack_input(path);
    eprintln!(
        "Loaded {} entries from {}",
        input.entries.len(),
        path.display()
    );

    let wpk1 = PackWriter::write(&input).expect("write real pack 1");
    let wpk2 = PackWriter::write(&input).expect("write real pack 2");
    assert_eq!(
        wpk1, wpk2,
        "two builds from identical inputs must be byte-identical"
    );
    assert!(
        wpk1.len() <= MAX_PACK_BYTES,
        "real pack {} bytes exceeds {MAX_PACK_BYTES}-byte limit",
        wpk1.len()
    );
    print_section_sizes(&wpk1);

    let shared: Arc<[u8]> = Arc::from(wpk1);
    let pack = Pack::open(Arc::clone(&shared)).expect("open real pack");
    pack.verify().expect("verify real pack");
    eprintln!(
        "Counts: strings={} sources={} reviews={} etym_nodes={} descendants={}",
        pack.string_count(),
        pack.source_count(),
        pack.review_count(),
        pack.etym_node_count(),
        pack.meta().counts.descendants
    );

    let mut expected_jsonl = Vec::new();
    let expected_count =
        write_jsonl_export(&mut expected_jsonl, &input).expect("write expected jsonl");
    let verified_count =
        verify_pack_matches_jsonl(&pack, &expected_jsonl).expect("lossless pack vs JSONL");
    assert_eq!(verified_count, expected_count);
    eprintln!("Lossless verification passed: {verified_count} entries, 0 differences");

    #[cfg(not(debug_assertions))]
    {
        let mut open_times: Vec<Duration> = (0..11)
            .map(|_| {
                let t = Instant::now();
                let _ = Pack::open(Arc::clone(&shared)).expect("open");
                t.elapsed()
            })
            .collect();
        open_times.sort();
        let open_median = open_times[open_times.len() / 2];
        eprintln!(
            "  {:<36} median={:>6.3} ms",
            "Pack::open",
            open_median.as_secs_f64() * 1000.0
        );
        assert!(
            open_median.as_micros() < 20_000,
            "Pack::open median {open_median:?} exceeds 20 ms"
        );

        let swerda_forms = pack.forms("gem-pro/swerda-1").expect("swerda forms");
        let sample_form = swerda_forms
            .forms()
            .rows
            .first()
            .and_then(|r| pack.string(r.form))
            .expect("sample form");
        let swerda_entry = pack.entry("gem-pro/swerda-1").expect("swerda entry");
        let sample_rk = swerda_entry
            .record()
            .rune_keys
            .first()
            .and_then(|&rk| pack.resolve_rune_key(rk).ok())
            .expect("sample rune key");

        measure_cold_warm("search(\"sword\")", &shared, |p| {
            p.search(&SearchQuery::new("sword")).expect("sword")
        });
        measure_cold_warm("search(\"swerda\")", &shared, |p| {
            p.search(&SearchQuery::new("swerda")).expect("swerda")
        });
        measure_cold_warm("1-typo search(\"swerdx\")", &shared, |p| {
            p.search(&SearchQuery::new("swerdx")).expect("typo1")
        });
        measure_cold_warm("2-typo search(\"thurasiz\")", &shared, |p| {
            p.search(&SearchQuery::new("thurasiz")).expect("typo2")
        });
        measure_cold_warm("forms(\"gem-pro/swerda-1\")", &shared, |p| {
            p.forms("gem-pro/swerda-1").expect("forms")
        });
        measure_cold_warm("by_form(sample)", &shared, |p| p.by_form(&sample_form));
        measure_cold_warm("by_rune_key(sample)", &shared, |p| {
            p.by_rune_key(&sample_rk)
        });
        measure_cold_warm("walk_etymology(\"gem-pro/swerda-1\", 4)", &shared, |p| {
            p.walk_etymology("gem-pro/swerda-1", 4)
                .expect("walk swerda")
        });
        measure_cold_warm("walk_etymology(\"gem-pro/ertho-2\", 4)", &shared, |p| {
            p.walk_etymology("gem-pro/ertho-2", 4).expect("walk ertho2")
        });
    }
}
