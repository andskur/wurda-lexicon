//! Builder-plus-reader conformance vector suite for `wurda-lexicon`.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::Deserialize;
use wurda_lexicon::{
    AffixKind, EtymologyRelation, FormOrigin, Gender, HitKind, MatchKind, Pack, PackSource, Pos,
    Position, RedirectRecord, RedirectTarget, ReviewStatus, SearchMode, SearchQuery, fold_term,
    sha256_hex,
};
use wurda_lexicon_builder::{
    DescendantInput, EntryInput, EtymologyInput, EtymologyLinkInput, FormInput, GlossInput,
    NameInput, PackInput, PackMetaInput, PackWriter, ReviewInput, SenseInput, SourceInput,
};

#[derive(Debug, Deserialize)]
struct ConformanceDoc {
    format_version: u32,
    fixture: FixtureSpec,
    fold_cases: Vec<FoldCase>,
    entry_cases: Vec<EntryCase>,
    lookup_cases: Vec<LookupCase>,
    search_cases: Vec<SearchCase>,
    search_error_cases: Vec<SearchErrorCase>,
    etymology_cases: Vec<EtymologyCase>,
    rune_key_cases: Vec<RuneKeyCase>,
    manifest_cases: ManifestCases,
}

#[derive(Debug, Deserialize)]
struct FixtureSpec {
    data_version: String,
    language: String,
    entry_count: u32,
    expected_pack_bytes: usize,
    expected_pack_sha256: String,
}

#[derive(Debug, Deserialize)]
struct FoldCase {
    input: String,
    expected: String,
}

#[derive(Debug, Deserialize)]
struct EntryCase {
    id: String,
    lemma: String,
    lang: String,
    pos: String,
    sense_count: usize,
    form_count: usize,
    first_gloss: String,
}

#[derive(Debug, Deserialize)]
struct LookupCase {
    id: String,
    outcome: String,
    target_id: Option<String>,
    lemma: Option<String>,
    error_code: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SearchCase {
    query: String,
    mode: String,
    language: Option<String>,
    limit: u16,
    typos: bool,
    expected_truncated: bool,
    hits: Vec<ExpectedSearchHit>,
}

#[derive(Debug, Deserialize)]
struct ExpectedSearchHit {
    id: String,
    kind: String,
    score: u32,
}

#[derive(Debug, Deserialize)]
struct SearchErrorCase {
    query_repeat_char: String,
    repeat_len: usize,
    error_code: String,
}

#[derive(Debug, Deserialize)]
struct EtymologyCase {
    id: String,
    max_depth: u8,
    root_id: String,
    cycle_detected: bool,
    truncated: bool,
    steps: Vec<ExpectedStep>,
    cognates: Vec<ExpectedCognate>,
    descendants: Vec<ExpectedDescendant>,
    bounded_limit: usize,
    bounded_root_count: usize,
    bounded_truncated: bool,
}

#[derive(Debug, Deserialize)]
struct ExpectedStep {
    entry_id: String,
    depth: u8,
    via_relation: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ExpectedCognate {
    lang: String,
    term: Option<String>,
    gloss: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ExpectedDescendant {
    lang: String,
    term: String,
    children: Vec<ExpectedDescendant>,
}

#[derive(Debug, Deserialize)]
struct RuneKeyCase {
    key: String,
    hits: Vec<ExpectedRuneHit>,
}

#[derive(Debug, Deserialize)]
struct ExpectedRuneHit {
    entry_id: String,
    form: String,
    kind: String,
    slot: Option<String>,
    origin: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ManifestCases {
    minisign_vector_trusted_comment: String,
    minisign_legacy_error_code: String,
}

fn load_vectors() -> ConformanceDoc {
    serde_json::from_str(include_str!(
        "../../../tests/vectors/lexicon_conformance.json"
    ))
    .expect("lexicon_conformance.json parses")
}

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

fn build_conformance_pack_bytes(doc: &ConformanceDoc) -> Vec<u8> {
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
        vec![],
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

    let input = PackInput {
        meta: PackMetaInput {
            data_version: doc.fixture.data_version.clone(),
            languages: vec![doc.fixture.language.clone()],
            sources: vec![PackSource {
                id: "enwiktionary-2026-10-01".to_owned(),
                name: "English Wiktionary".to_owned(),
                licence: "CC BY-SA 4.0".to_owned(),
                url: "https://en.wiktionary.org".to_owned(),
                attribution: "Wiktionary contributors".to_owned(),
            }],
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: "Wiktionary contributors".to_owned(),
            builder_version: "0.1.0".to_owned(),
            alphabet_rule_pack: Some("2026.12.6".to_owned()),
            morphology_table_pack: Some("2026.12.1".to_owned()),
            orthography_majors: BTreeMap::from([("gem-pro.elder-futhark".to_owned(), 1)]),
        },
        entries: vec![
            hlewa,
            hwat,
            mekijaz,
            swerda,
            swerda_kind,
            swerda_root,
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

    let bytes = PackWriter::write(&input).expect("write deterministic conformance pack");
    let second_bytes = PackWriter::write(&input).expect("second write must match");
    assert_eq!(
        bytes, second_bytes,
        "PackWriter output must be deterministic"
    );
    bytes
}

fn format_match_kind(kind: &MatchKind) -> String {
    match kind {
        MatchKind::Headword => "Headword".to_owned(),
        MatchKind::HeadwordPrefix => "HeadwordPrefix".to_owned(),
        MatchKind::HeadwordTypo(n) => format!("HeadwordTypo:{n}"),
        MatchKind::Gloss { sense } => format!("Gloss:{sense}"),
        MatchKind::Form { slot } => format!("Form:{slot}"),
    }
}

fn parse_mode(mode: &str) -> SearchMode {
    match mode {
        "Auto" => SearchMode::Auto,
        "Headword" => SearchMode::Headword,
        "Gloss" => SearchMode::Gloss,
        other => panic!("unsupported SearchMode in vector: {other}"),
    }
}

fn format_pos(pos: Pos) -> &'static str {
    match pos {
        Pos::Noun => "Noun",
        Pos::Propn => "Propn",
        Pos::Verb => "Verb",
        Pos::Adj => "Adj",
        Pos::Adv => "Adv",
        Pos::Pron => "Pron",
        Pos::Det => "Det",
        Pos::Num => "Num",
        Pos::Adp => "Adp",
        Pos::Cconj => "Cconj",
        Pos::Part => "Part",
        Pos::Intj => "Intj",
        Pos::X => "X",
    }
}

fn format_relation(rel: EtymologyRelation) -> &'static str {
    match rel {
        EtymologyRelation::Inherited => "Inherited",
        EtymologyRelation::Derived => "Derived",
        EtymologyRelation::Borrowed => "Borrowed",
        EtymologyRelation::Cognate => "Cognate",
        EtymologyRelation::Uncertain => "Uncertain",
    }
}

fn format_origin(origin: FormOrigin) -> &'static str {
    match origin {
        FormOrigin::Generated => "Generated",
        FormOrigin::Wiktionary => "Wiktionary",
        FormOrigin::Overridden => "Overridden",
        FormOrigin::Curated => "Curated",
    }
}

fn assert_descendants_eq(
    actual: &[wurda_lexicon::ResolvedDescendant],
    expected: &[ExpectedDescendant],
) {
    assert_eq!(actual.len(), expected.len(), "descendant length mismatch");
    for (act, exp) in actual.iter().zip(expected.iter()) {
        assert_eq!(act.lang, exp.lang);
        assert_eq!(act.term, exp.term);
        assert_descendants_eq(&act.children, &exp.children);
    }
}

#[test]
fn lexicon_pack_and_reader_conformance_vectors() {
    let doc = load_vectors();
    assert_eq!(doc.format_version, 1);

    let bytes = build_conformance_pack_bytes(&doc);
    let actual_sha = sha256_hex(&bytes);
    assert_eq!(
        bytes.len(),
        doc.fixture.expected_pack_bytes,
        "pack byte size changed (sha={actual_sha})"
    );
    assert_eq!(
        actual_sha, doc.fixture.expected_pack_sha256,
        "pack sha256 changed"
    );

    let pack = Pack::open(Arc::from(bytes.clone())).expect("open conformance pack");
    pack.verify().expect("verify conformance pack");
    assert_eq!(pack.entry_count(), doc.fixture.entry_count);

    for case in &doc.fold_cases {
        assert_eq!(fold_term(&case.input), case.expected, "fold {}", case.input);
    }

    for case in &doc.entry_cases {
        let view = pack.entry(&case.id).expect("entry exists");
        let record = view.to_owned().expect("owned entry record");
        assert_eq!(view.id(), case.id);
        assert_eq!(view.lemma(), case.lemma);
        assert_eq!(view.lang(), Some(case.lang.as_str()));
        assert_eq!(format_pos(record.pos), case.pos);
        assert_eq!(record.senses.len(), case.sense_count);
        let first_gloss = &record.senses[0].glosses[0].text;
        assert_eq!(first_gloss, &case.first_gloss);
        let form_count = pack.forms(&case.id).map_or(0, |f| f.archived().rows.len());
        assert_eq!(form_count, case.form_count);
    }

    for case in &doc.lookup_cases {
        match case.outcome.as_str() {
            "found" | "redirect" => {
                let view = pack.lookup(&case.id).expect("lookup succeeds");
                assert_eq!(view.id(), case.target_id.as_deref().expect("target_id"));
                assert_eq!(view.lemma(), case.lemma.as_deref().expect("lemma"));
            }
            "error" => {
                let err = pack.lookup(&case.id).expect_err("lookup should error");
                assert_eq!(err.code(), case.error_code.as_deref().expect("error_code"));
            }
            other => panic!("unknown lookup outcome: {other}"),
        }
    }

    for case in &doc.search_cases {
        let res = pack
            .search(&SearchQuery {
                text: &case.query,
                language: case.language.as_deref(),
                mode: parse_mode(&case.mode),
                limit: case.limit,
                typos: case.typos,
            })
            .expect("search vector executes");
        assert_eq!(
            res.truncated, case.expected_truncated,
            "truncated mismatch for query={}",
            case.query
        );
        let actual: Vec<(String, String, u32)> = res
            .hits
            .iter()
            .map(|h| (h.entry.id.clone(), format_match_kind(&h.matched), h.score))
            .collect();
        let expected: Vec<(String, String, u32)> = case
            .hits
            .iter()
            .map(|h| (h.id.clone(), h.kind.clone(), h.score))
            .collect();
        assert_eq!(
            actual, expected,
            "search hit mismatch for query={}",
            case.query
        );
    }

    for case in &doc.search_error_cases {
        let text = case.query_repeat_char.repeat(case.repeat_len);
        let err = pack
            .search(&SearchQuery::new(&text))
            .expect_err("over-long search query must error");
        assert_eq!(err.code(), case.error_code);
    }

    for case in &doc.etymology_cases {
        let walk = pack
            .walk_etymology(&case.id, case.max_depth)
            .expect("walk_etymology vector succeeds");
        assert_eq!(walk.root.id, case.root_id);
        assert_eq!(walk.cycle_detected, case.cycle_detected);
        assert_eq!(walk.truncated, case.truncated);
        assert_eq!(walk.steps.len(), case.steps.len());
        for (act, exp) in walk.steps.iter().zip(case.steps.iter()) {
            assert_eq!(act.entry.id, exp.entry_id);
            assert_eq!(act.depth, exp.depth);
            assert_eq!(
                act.via_relation.map(format_relation),
                exp.via_relation.as_deref()
            );
        }
        assert_eq!(walk.cognates.len(), case.cognates.len());
        for (act, exp) in walk.cognates.iter().zip(case.cognates.iter()) {
            assert_eq!(act.lang, exp.lang);
            assert_eq!(act.term, exp.term);
            assert_eq!(act.gloss, exp.gloss);
        }
        assert_descendants_eq(&walk.descendants, &case.descendants);

        let etym_view = pack.etymology(&case.id).expect("etymology view");
        let (bounded, bounded_trunc) = etym_view
            .descendants_tree_bounded(case.bounded_limit)
            .expect("bounded descendants");
        assert_eq!(bounded.len(), case.bounded_root_count);
        assert_eq!(bounded_trunc, case.bounded_truncated);
    }

    for case in &doc.rune_key_cases {
        let hits = pack.by_rune_key(&case.key);
        assert_eq!(hits.len(), case.hits.len(), "rune key={}", case.key);
        for (act, exp) in hits.iter().zip(case.hits.iter()) {
            assert_eq!(act.entry.id, exp.entry_id);
            assert_eq!(act.form, exp.form);
            match (&act.kind, exp.kind.as_str()) {
                (HitKind::Lemma, "Lemma") => {
                    assert!(exp.slot.is_none());
                    assert!(exp.origin.is_none());
                }
                (HitKind::Form { slot, origin }, "Form") => {
                    assert_eq!(Some(slot.as_str()), exp.slot.as_deref());
                    assert_eq!(Some(format_origin(*origin)), exp.origin.as_deref());
                }
                (kind, expected) => panic!("unexpected HitKind {kind:?} vs {expected}"),
            }
        }
    }

    let pub_key = wurda_lexicon::ReleasePublicKey::parse(include_str!(
        "../../../tests/vectors/minisign-test.pub"
    ))
    .expect("upstream pub key parses");
    let payload = include_bytes!("../../../tests/vectors/minisign-test-data.txt");
    let prehashed_sig = include_str!("../../../tests/vectors/minisign-test-data.txt.minisig");
    let legacy_sig = include_str!("../../../tests/vectors/minisign-test-legacy.minisig");
    assert_eq!(
        pub_key
            .verify_bytes(payload, prehashed_sig)
            .expect("upstream prehashed sig verifies"),
        doc.manifest_cases.minisign_vector_trusted_comment
    );
    assert_eq!(
        pub_key
            .verify_bytes(payload, legacy_sig)
            .expect_err("legacy sig fails")
            .code(),
        doc.manifest_cases.minisign_legacy_error_code
    );
}

#[cfg(feature = "test-signing")]
#[test]
fn signed_manifest_and_conformance_pack_verify_round_trip() {
    use wurda_lexicon::{ReleaseManifest, ReleasePublicKey, VerifiedManifest};
    use wurda_lexicon_builder::{MinisignKeyPair, build_manifest_pack, sign_manifest};

    let doc = load_vectors();
    let pack_bytes = build_conformance_pack_bytes(&doc);

    let mut seed = [0u8; 32];
    let mut key_id = [0u8; 8];
    getrandom::fill(&mut seed).expect("os rng seed");
    getrandom::fill(&mut key_id).expect("os rng key id");
    let kp = MinisignKeyPair::from_seed(seed, key_id);
    let pub_key = ReleasePublicKey::parse(&kp.public_key_base64()).expect("pub key");

    let pack_entry = build_manifest_pack(
        "lexicon-gem-pro",
        &doc.fixture.language,
        "https://github.com/andskur/wurda-lexicon-data/releases/download/2026.10.01-1/wurda-lexicon-gem-pro-2026.10.01-1.wpk",
        &pack_bytes,
        "wurda-lexicon-gem-pro-2026.10.01-1.wpk.minisig",
    );
    let pack_sig = kp
        .sign_bytes(
            &pack_bytes,
            "conformance test pack",
            "wurda-test-key-do-not-trust",
        )
        .expect("sign pack");

    let manifest = ReleaseManifest::new(&doc.fixture.data_version, "0.1.0", vec![pack_entry]);
    let (manifest_json, manifest_sig) = sign_manifest(
        &manifest,
        &kp,
        "wurda-test-key-do-not-trust",
        "conformance manifest",
    )
    .expect("sign manifest");

    let verified =
        VerifiedManifest::verify_and_parse(&manifest_json, &manifest_sig, &pub_key, "0.1.0")
            .expect("verified manifest");
    let verified_pack = verified
        .verify_pack("lexicon-gem-pro", &pack_bytes, &pack_sig)
        .expect("pack verifies against verified manifest");
    assert_eq!(verified_pack.entry_count(), doc.fixture.entry_count);

    let mut tampered = pack_bytes;
    let last = tampered.len() - 1;
    tampered[last] ^= 0x01;
    let err = verified
        .verify_pack("lexicon-gem-pro", &tampered, &pack_sig)
        .expect_err("tampered pack must fail");
    assert_eq!(err.code(), "pack_hash");
}
