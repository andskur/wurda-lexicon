//! Tests for Old Norse (`non`) slugs, Wiktionary import, optional sections 19/20,
//! and backward compatibility with released Proto-Germanic packs.

use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use wurda_lexicon::{
    CrossLinkBucket, CrossLinksSection, EntryMetaRecord, EntryMetaSection, OverrideKind, Pack,
    SectionKind, fold_term,
};
use wurda_lexicon_builder::ids::lemma_slug_with_replacements;
use wurda_lexicon_builder::import::is_runic_headword;
use wurda_lexicon_builder::{
    ImportConfig, ImportOptions, PackWriter, TableReader, import_jsonl_with_options, lemma_slug,
};

#[test]
fn old_norse_slugs_and_folding_preserve_proto_germanic() {
    let repls = [("ð", "d"), ("ø", "oe"), ("œ", "oe"), ("ǫ", "o")]
        .map(|(from, to)| (from.to_owned(), to.to_owned()))
        .into();
    let non_slug = |lemma: &str| lemma_slug_with_replacements(lemma, &repls);
    assert_eq!(non_slug("ulfr"), "ulfr");
    assert_eq!(non_slug("úlfr"), "ulfr");
    assert_eq!(non_slug("sverð"), "sverd");
    assert_eq!(non_slug("maðr"), "madr");
    assert_eq!(non_slug("dœma"), "doema");
    assert_eq!(non_slug("øx"), "oex");
    assert_eq!(non_slug("lǫnd"), "lond");
    assert_eq!(non_slug("góðr"), "godr");
    assert_eq!(non_slug("þórr"), "thorr");

    // Proto-Germanic slugging stays unchanged.
    assert_eq!(lemma_slug("*swerdą"), "swerda");
    assert_eq!(lemma_slug("*þurisaz"), "thurisaz");

    // Search folding handles Old Norse accents, eth, thorn, and ö/ǫ.
    assert_eq!(fold_term("úlfr"), fold_term("ulfr"));
    assert_eq!(fold_term("sverð"), "sverd");
    assert_eq!(fold_term("lǫnd"), fold_term("lönd"));
    assert_eq!(fold_term("þórr"), "thorr");
}

#[test]
fn old_norse_wiktionary_import_skips_form_of_and_detects_runes() {
    let lines = [
        r#"{"word":"ulfr","lang_code":"non","pos":"noun","head_templates":[{"name":"non-noun","args":{"1":"m"}}],"inflection_templates":[{"name":"non-decl-m-a","args":{"1":"ulf"}}],"senses":[{"glosses":["wolf"]}],"etymology_templates":[{"name":"inh","args":{"1":"non","2":"gem-pro","3":"*wulfaz"}}],"forms":[{"form":"ulfr","tags":["indefinite","nominative","singular"]}]}"#,
        r#"{"word":"ulfs","lang_code":"non","pos":"noun","senses":[{"glosses":["genitive singular of ulfr"],"tags":["form-of","genitive","singular"]}]}"#,
        r#"{"word":"ᚴᚢᚾᚢᚴᛦ","lang_code":"non","pos":"noun","head_templates":[{"name":"non-noun","args":{"1":"m"}}],"senses":[{"glosses":["king"]}]}"#,
        r#"{"word":"ᚴᚢᚾᚢᚴᛋ","lang_code":"non","pos":"noun","senses":[{"glosses":["Runic spelling of konungs"],"tags":["form-of"],"form_of":[{"word":"konungs"}]}]}"#,
        r#"{"word":"*test","lang_code":"non","pos":"noun","senses":[{"glosses":["hypothetical sense"],"tags":["reconstruction"]}]}"#,
    ]
    .join("\n");

    let cfg = ImportConfig {
        dump_date: "2026-10-01".to_owned(),
        lang_code: "non".to_owned(),
    };
    let opts = ImportOptions {
        skip_form_of: true,
        head_templates: vec!["non-noun".to_owned()],
        table_reader: TableReader::OldNorse,
        head_gender: true,
        plus_etymology_templates: true,
        ..ImportOptions::default()
    };
    let report =
        import_jsonl_with_options(Cursor::new(lines.as_bytes()), &cfg, &opts).expect("import non");
    assert_eq!(report.imported.len(), 3);
    assert_eq!(report.skipped_form_of, 2);
    assert_eq!(report.runic_headwords.len(), 1);
    // A rune spelling of any part of speech is kept for its word, not only of adjectives.
    assert_eq!(report.runic_form_of_records.len(), 1);
    assert_eq!(report.runic_form_of_records[0].target, "konungs");
    assert!(is_runic_headword("ᚴᚢᚾᚢᚴᛦ"));
    assert!(!is_runic_headword("konungr"));

    let ulfr = report
        .imported
        .iter()
        .find(|e| e.entry.lemma == "ulfr")
        .expect("ulfr");
    assert_eq!(
        ulfr.entry.class.as_ref().map(|c| c.value.as_str()),
        Some("noun.a.m")
    );
    assert_eq!(ulfr.entry.etymology.links.len(), 1);
    assert_eq!(
        ulfr.entry.etymology.links[0].term.as_deref(),
        Some("*wulfaz")
    );

    let recon = report
        .imported
        .iter()
        .find(|e| e.entry.lemma == "test")
        .expect("reconstructed entry");
    assert!(
        recon.entry.senses[0]
            .tags
            .iter()
            .any(|t| t == "reconstruction")
    );
}

#[test]
#[ignore = "set WURDA_GEM_PRO_PACK to test opening a released Proto-Germanic pack"]
fn released_proto_germanic_pack_opens_when_env_set() {
    let Ok(raw_path) = std::env::var("WURDA_GEM_PRO_PACK") else {
        eprintln!("skipping: WURDA_GEM_PRO_PACK is not set");
        return;
    };
    let path = Path::new(&raw_path);
    let bytes = std::fs::read(path).expect("read released pgmc pack");
    let pack = Pack::open(Arc::from(bytes)).expect("open released pgmc pack");
    pack.verify().expect("verify released pgmc pack");
    assert!(pack.entry("gem-pro/wulfaz-1").is_some());
    assert!(pack.entry_meta(0).is_none());
    assert!(pack.cross_links_to("gem-pro/wulfaz-1").is_empty());
}

#[test]
fn extensions_round_trip_through_pack_writer_and_reader() {
    use std::collections::BTreeMap;
    use wurda_lexicon::{Pos, ReviewStatus};
    use wurda_lexicon_builder::pack_writer::{
        EntryInput, EtymologyInput, GlossInput, PackInput, PackMetaInput, ReviewInput, SenseInput,
        SourceInput,
    };

    let src = SourceInput::Wiktionary {
        page: "ulfr".to_owned(),
        url: "https://en.wiktionary.org/wiki/ulfr".to_owned(),
        dump_date: "2026-10-01".to_owned(),
    };
    let rev = ReviewInput {
        status: ReviewStatus::Imported,
        by: None,
        date: None,
    };
    let input = PackInput {
        meta: PackMetaInput {
            data_version: "2026.12.24-1".to_owned(),
            languages: vec!["non".to_owned()],
            sources: vec![],
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: "test".to_owned(),
            builder_version: "0.3.0".to_owned(),
            alphabet_rule_pack: None,
            morphology_table_pack: None,
            orthography_majors: BTreeMap::new(),
        },
        entries: vec![EntryInput {
            id: "non/ulfr-1".to_owned(),
            lang: "non".to_owned(),
            lemma: "ulfr".to_owned(),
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

    // Without extensions: minor <= 2 and no sections 19/20.
    let base_bytes = PackWriter::write(&input).expect("write base");
    let base_pack = Pack::open(Arc::from(base_bytes)).expect("open base");
    assert!(base_pack.header().minor <= 2);
    assert!(
        base_pack
            .sections()
            .iter()
            .all(|s| s.kind_raw < SectionKind::EntryMeta.as_u32())
    );

    // With extensions: minor == 3 and sections 19/20 readable.
    let meta = EntryMetaSection {
        records: vec![EntryMetaRecord {
            entry_idx: 0,
            dictionary_attested: true,
            no_table_reason: Some("no endings given".to_owned()),
            reconstructed_senses: vec![0],
        }],
    };
    let links = CrossLinksSection {
        buckets: vec![CrossLinkBucket {
            target_id: "gem-pro/wulfaz-1".to_owned(),
            entry_indices: vec![0],
        }],
    };
    let ext_bytes =
        PackWriter::write_extended(&input, None, Some(&meta), Some(&links)).expect("write ext");
    let ext_pack = Pack::open(Arc::from(ext_bytes)).expect("open ext");
    assert_eq!(ext_pack.header().minor, 3);
    assert_eq!(ext_pack.entry_meta(0), Some(&meta.records[0]));
    let back = ext_pack.cross_links_to("gem-pro/wulfaz-1");
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].id, "non/ulfr-1");
}

#[test]
fn old_norse_overrides_for_madr_godr_bera_and_config_slugs() {
    use std::collections::BTreeMap;

    let mut repls = BTreeMap::new();
    repls.insert("ß".to_owned(), "ss".to_owned());
    assert_eq!(lemma_slug_with_replacements("straße", &repls), "strasse");

    let lines = [
        r#"{"word":"maðr","lang_code":"non","pos":"noun","head_templates":[{"name":"non-noun","args":{"1":"m"}}],"inflection_templates":[{"name":"non-decl-m-c1","args":{"1":"mann"}},{"name":"non-decl-blank-full","args":{"nsi":"maðr","nsd":"maðrinn","asi":"mann","asd":"manninn","dsi":"manni","dsd":"manninum","gsi":"manns","gsd":"mannsins","npi":"menn,meðr","npd":"menninir","api":"menn,meðr","apd":"mennina","dpi":"mǫnnum","dpd":"mǫnnunum","gpi":"manna","gpd":"mannanna"}}],"senses":[{"glosses":["man"]}]}"#,
        r#"{"word":"góðr","lang_code":"non","pos":"adj","head_templates":[{"name":"non-adj","args":{"1":"betri","2":"beztr"}}],"senses":[{"glosses":["good"]}]}"#,
        r#"{"word":"bera","lang_code":"non","pos":"verb","inflection_templates":[{"name":"non-conj-strong","args":{"class":"4","1":"ber","2":"bar","3":"bǫ́r","3i":"bær","4":"bor"}},{"name":"non-conj-table","args":{"mode":"act","past_sub_1sg":"bæra","past_sub_3sg":"bæri"}},{"name":"non-conj-table","args":{"mode":"mpass","past_sub_1sg":"bærumk","past_sub_3sg":"bærisk"}}],"senses":[{"glosses":["to carry"]}]}"#,
    ]
    .join("\n");

    let cfg = ImportConfig {
        dump_date: "2026-10-01".to_owned(),
        lang_code: "non".to_owned(),
    };
    let opts = ImportOptions {
        skip_form_of: true,
        head_templates: vec!["non-noun".to_owned()],
        table_reader: TableReader::OldNorse,
        head_gender: true,
        plus_etymology_templates: true,
        ..ImportOptions::default()
    };
    let report =
        import_jsonl_with_options(Cursor::new(lines.as_bytes()), &cfg, &opts).expect("import");

    let madr = report
        .imported
        .iter()
        .find(|e| e.entry.lemma == "maðr")
        .expect("maðr");
    assert_eq!(
        madr.entry.class.as_ref().map(|c| c.value.as_str()),
        Some("noun.c1.m")
    );
    assert_eq!(madr.entry.overrides.len(), 18); // 16 slots + extra meðr for npi and api
    assert!(
        madr.entry
            .overrides
            .iter()
            .all(|o| o.kind == OverrideKind::FullTable)
    );
    assert!(
        madr.entry
            .overrides
            .iter()
            .any(|o| o.form.as_deref() == Some("meðr"))
    );

    let (godr_idx, godr) = report
        .imported
        .iter()
        .enumerate()
        .find(|(_, e)| e.entry.lemma == "góðr")
        .expect("góðr");
    // Generic `-ðr` adjectives do not meet the 98% cell accuracy gate without a Wiktionary table;
    // their comparative and superlative forms are captured in `extra_wiktionary_forms`.
    assert_eq!(godr.entry.class.as_ref().map(|c| c.value.as_str()), None);
    let godr_extra = report
        .extra_wiktionary_forms
        .get(&godr_idx)
        .expect("góðr extra wiktionary forms");
    assert!(
        godr_extra
            .iter()
            .any(|wf| wf.slot == "comparative" && wf.form == "betri")
    );
    assert!(
        godr_extra
            .iter()
            .any(|wf| wf.slot == "superlative" && wf.form == "beztr")
    );

    let bera = report
        .imported
        .iter()
        .find(|e| e.entry.lemma == "bera")
        .expect("bera");
    assert_eq!(
        bera.entry.class.as_ref().map(|c| c.value.as_str()),
        Some("verb.st")
    );
    assert!(bera.entry.overrides.iter().any(|o| {
        o.slot == "Mood=Sub|Number=Sing|Person=1|Tense=Past|VerbForm=Fin|Voice=Act"
            && o.form.as_deref() == Some("bæra")
    }));
    assert!(bera.entry.overrides.iter().any(|o| {
        o.slot == "Mood=Sub|Number=Sing|Person=3|Tense=Past|VerbForm=Fin|Voice=Mid"
            && o.form.as_deref() == Some("bærisk")
    }));
}

#[test]
fn gem_pro_import_ignores_non_only_rules_and_preserves_released_behavior() {
    let lines = [
        r#"{"word":"*az","lang_code":"gem-pro","pos":"noun","senses":[{"glosses":["test"]}],"etymology_templates":[{"name":"inh","args":{"1":"gem-pro","2":"ine-pro","3":"*-os"}},{"name":"inh+","args":{"1":"gem-pro","2":"ine-pro","3":"*-os"}}]}"#,
        r#"{"word":"*dalą","lang_code":"gem-pro","pos":"noun","head_templates":[{"name":"head","args":{"1":"gem-pro","2":"noun","g":"n"}}],"inflection_templates":[{"name":"gem-decl-noun","args":{}}],"senses":[{"glosses":["valley"]}]}"#,
        r#"{"word":"*bataz","lang_code":"gem-pro","pos":"adj","inflection_templates":[{"name":"gem-decl-adj-a","args":{}}],"forms":[{"form":"batizô","tags":["comparative"]},{"form":"batistaz","tags":["superlative"]}],"senses":[{"glosses":["good"]}]}"#,
    ]
    .join("\n");

    let cfg = ImportConfig {
        dump_date: "2026-10-01".to_owned(),
        lang_code: "gem-pro".to_owned(),
    };
    let report = import_jsonl_with_options(
        Cursor::new(lines.as_bytes()),
        &cfg,
        &ImportOptions::default(),
    )
    .expect("import gem-pro");
    assert_eq!(report.imported.len(), 3);

    let az = &report.imported[0].entry;
    assert_eq!(az.etymology.links.len(), 1);

    let dala = &report.imported[1].entry;
    assert!(dala.gender.is_none());

    let bataz = &report.imported[2].entry;
    assert!(bataz.overrides.is_empty());
}

#[test]
fn old_norse_part_a_multi_table_template_bugs_and_adj_order() {
    let lines = [
        // Verb with a mismatched noun table: must skip the noun table and record it.
        r#"{"word":"fata","lang_code":"non","pos":"verb","senses":[{"glosses":["to catch"]}],"forms":[{"form":"declension of fata","tags":["table-tags"]},{"form":"non-decl-f-on","tags":["inflection-template"]},{"form":"fata","tags":["indefinite","nominative","singular"]},{"form":"conjugation of fata","tags":["table-tags"]},{"form":"non-conj-weak2","tags":["inflection-template"]},{"form":"fata","tags":["infinitive","active"]}]}"#,
        // Noun with unexpanded template bug, suffix-only cell, uncertain '?', and secondary table.
        r#"{"word":"auga","lang_code":"non","pos":"noun","head_templates":[{"name":"non-noun","args":{"1":"n"}}],"senses":[{"glosses":["eye"]}],"forms":[{"form":"declension 1","tags":["table-tags"]},{"form":"non-decl-n-an","tags":["inflection-template"]},{"form":"auga","tags":["indefinite","nominative","singular"]},{"form":"{{{2}}}u","tags":["indefinite","nominative","plural"]},{"form":"-um","tags":["indefinite","dative","plural"]},{"form":"?","tags":["indefinite","genitive","plural"]},{"form":"declension 2","tags":["table-tags"]},{"form":"augna","tags":["indefinite","genitive","plural"]}]}"#,
        // Adjective preserving Wiktionary form order `gott,gótt` in `non-decl-cell`.
        r#"{"word":"góðr","lang_code":"non","pos":"adj","head_templates":[{"name":"non-adj","args":{"1":"betri","2":"beztr"}}],"inflection_templates":[{"name":"non-decl-cell","args":{"1":"gott,gótt","2":"nsn","3":"str"}}],"senses":[{"glosses":["good"]}]}"#,
        // Adjective with single neuter form `kalt`.
        r#"{"word":"kaldr","lang_code":"non","pos":"adj","head_templates":[{"name":"non-adj"}],"inflection_templates":[{"name":"non-decl-cell","args":{"1":"kalt","2":"nsn","3":"str"}}],"senses":[{"glosses":["cold"]}]}"#,
    ]
    .join("\n");

    let cfg = ImportConfig {
        dump_date: "2026-10-01".to_owned(),
        lang_code: "non".to_owned(),
    };
    let opts = ImportOptions {
        skip_form_of: true,
        head_templates: vec!["non-noun".to_owned()],
        table_reader: TableReader::OldNorse,
        head_gender: true,
        plus_etymology_templates: true,
        ..ImportOptions::default()
    };
    let report =
        import_jsonl_with_options(Cursor::new(lines.as_bytes()), &cfg, &opts).expect("import");

    let fata = report
        .imported
        .iter()
        .find(|e| e.entry.lemma == "fata")
        .expect("fata");
    assert_eq!(fata.entry.wiktionary_forms.len(), 1);
    assert_eq!(fata.entry.wiktionary_forms[0].form, "fata");
    assert!(
        report
            .skipped_wiktionary_cells
            .iter()
            .any(|(_, _, reason)| reason.contains("mismatched noun declension"))
    );

    let auga = report
        .imported
        .iter()
        .find(|e| e.entry.lemma == "auga")
        .expect("auga");
    assert_eq!(auga.entry.wiktionary_forms.len(), 2);
    assert_eq!(auga.entry.wiktionary_forms[0].form, "auga");
    assert_eq!(auga.entry.wiktionary_forms[1].form, "augna");
    assert!(
        report
            .skipped_wiktionary_cells
            .iter()
            .any(|(_, f, _)| f == "{{{2}}}u")
    );
    assert!(
        report
            .skipped_wiktionary_cells
            .iter()
            .any(|(_, f, _)| f == "-um")
    );
    assert!(
        report
            .skipped_wiktionary_cells
            .iter()
            .all(|(_, _, r)| !r.contains("secondary noun")),
        "secondary noun tables should be merged, not skipped: {:?}",
        report.skipped_wiktionary_cells
    );

    let (godr_idx, _) = report
        .imported
        .iter()
        .enumerate()
        .find(|(_, e)| e.entry.lemma == "góðr")
        .expect("góðr");
    let godr_nsn: Vec<&str> = report.extra_wiktionary_forms[&godr_idx]
        .iter()
        .filter(|wf| wf.slot == "neuter.nominative.singular.strong")
        .map(|wf| wf.form.as_str())
        .collect();
    assert_eq!(godr_nsn, vec!["gott", "gótt"]);

    let (kaldr_idx, _) = report
        .imported
        .iter()
        .enumerate()
        .find(|(_, e)| e.entry.lemma == "kaldr")
        .expect("kaldr");
    let kaldr_nsn: Vec<&str> = report.extra_wiktionary_forms[&kaldr_idx]
        .iter()
        .filter(|wf| wf.slot == "neuter.nominative.singular.strong")
        .map(|wf| wf.form.as_str())
        .collect();
    assert_eq!(kaldr_nsn, vec!["kalt"]);
}

#[test]
fn old_norse_adj_non_decl_cell_block_is_not_skipped_as_noun_table() {
    let lines = r#"{"word":"blár","lang_code":"non","pos":"adj","inflection_templates":[{"name":"non-decl-cell","args":{"1":"blár","2":"nsm","3":"str"}}],"senses":[{"glosses":["blue"]}],"forms":[{"form":"strong","tags":["table-tags"]},{"form":"non-decl-cell","tags":["inflection-template"]},{"form":"blár","tags":["masculine","nominative","singular"]},{"form":"blá","tags":["feminine","nominative","singular"]},{"form":"weak","tags":["table-tags"]},{"form":"non-decl-cell","tags":["inflection-template"]},{"form":"blái","tags":["masculine","nominative","singular"]}]}"#;
    let cfg = ImportConfig {
        dump_date: "2026-10-01".to_owned(),
        lang_code: "non".to_owned(),
    };
    let opts = ImportOptions {
        skip_form_of: true,
        head_templates: vec!["non-noun".to_owned()],
        table_reader: TableReader::OldNorse,
        head_gender: true,
        plus_etymology_templates: true,
        ..ImportOptions::default()
    };
    let report =
        import_jsonl_with_options(Cursor::new(lines.as_bytes()), &cfg, &opts).expect("import");
    assert!(
        report
            .skipped_wiktionary_cells
            .iter()
            .all(|(_, _, r)| !r.contains("mismatched noun declension")),
        "unexpected skip: {:?}",
        report.skipped_wiktionary_cells
    );
    let extra = report
        .extra_wiktionary_forms
        .get(&0)
        .expect("blár extra forms");
    assert!(
        extra
            .iter()
            .any(|wf| wf.slot == "masculine.nominative.singular.strong" && wf.form == "blár")
    );
    assert!(
        extra
            .iter()
            .any(|wf| wf.slot == "masculine.nominative.singular.weak" && wf.form == "blái")
    );
    assert!(
        report.imported[0].entry.wiktionary_forms.is_empty(),
        "adj forms must live in extra_wiktionary_forms, not duplicated into wiktionary_forms"
    );
}

#[test]
fn old_norse_merges_multiple_tables_for_nouns_and_verbs() {
    let lines = [
        r#"{"word":"stafr","lang_code":"non","pos":"noun","head_templates":[{"name":"non-noun","args":{"1":"m"}}],"senses":[{"glosses":["staff"]}],"forms":[{"form":"declension 1","tags":["table-tags"]},{"form":"non-decl-m-i1","tags":["inflection-template"]},{"form":"stafir","tags":["indefinite","nominative","plural"]},{"form":"declension 2","tags":["table-tags"]},{"form":"non-decl-m-a","tags":["inflection-template"]},{"form":"stafar","tags":["indefinite","nominative","plural"]},{"form":"stafir","tags":["indefinite","nominative","plural"]}]}"#,
        r#"{"word":"flýja","lang_code":"non","pos":"verb","senses":[{"glosses":["to flee"]}],"forms":[{"form":"conjugation 1","tags":["table-tags"]},{"form":"non-conj-weak1-short","tags":["inflection-template"]},{"form":"flúða","tags":["first-person","indicative","past","singular"]},{"form":"conjugation 2","tags":["table-tags"]},{"form":"non-conj-strong","tags":["inflection-template"]},{"form":"fló","tags":["first-person","indicative","past","singular"]}]}"#,
    ]
    .join("\n");
    let cfg = ImportConfig {
        dump_date: "2026-10-01".to_owned(),
        lang_code: "non".to_owned(),
    };
    let opts = ImportOptions {
        skip_form_of: true,
        head_templates: vec!["non-noun".to_owned()],
        table_reader: TableReader::OldNorse,
        head_gender: true,
        plus_etymology_templates: true,
        ..ImportOptions::default()
    };
    let report =
        import_jsonl_with_options(Cursor::new(lines.as_bytes()), &cfg, &opts).expect("import");
    assert!(
        report
            .skipped_wiktionary_cells
            .iter()
            .all(|(_, _, r)| !r.contains("secondary")),
        "unexpected skipped secondary table: {:?}",
        report.skipped_wiktionary_cells
    );

    let stafr_nom_pl: Vec<&str> = report.imported[0]
        .entry
        .wiktionary_forms
        .iter()
        .filter(|wf| wf.slot == "indefinite.nominative.plural")
        .map(|wf| wf.form.as_str())
        .collect();
    assert_eq!(stafr_nom_pl, vec!["stafir", "stafar"]);

    let flyja_1sg_past: Vec<&str> = report.imported[1]
        .entry
        .wiktionary_forms
        .iter()
        .filter(|wf| wf.slot == "active.first-person.indicative.past.singular")
        .map(|wf| wf.form.as_str())
        .collect();
    assert_eq!(flyja_1sg_past, vec!["flúða", "fló"]);
}

#[test]
fn zoega_compound_split_blocks_shorter_false_heads_and_fixes_stigr() {
    use wurda_lexicon::{Gender, Pos, ReviewStatus};
    use wurda_lexicon_builder::pack_writer::{
        EntryInput, EtymologyInput, FactInput, FormInput, GlossInput, ReviewInput, SenseInput,
        SourceInput,
    };
    use wurda_lexicon_builder::zoega::{ZoegaStats, assign_zoega_compound_tables};

    let zoega_src = SourceInput::Work {
        work: "zoega-1910".to_owned(),
        locator: "1910".to_owned(),
    };
    let wikt_src = |page: &str| SourceInput::Wiktionary {
        page: page.to_owned(),
        url: format!("https://en.wiktionary.org/wiki/{page}"),
        dump_date: "2026-10-01".to_owned(),
    };
    let rev = ReviewInput {
        status: ReviewStatus::Imported,
        by: None,
        date: None,
    };
    let mk_entry = |id: &str,
                    lemma: &str,
                    pos: Pos,
                    gender: Option<Gender>,
                    src: SourceInput,
                    class: Option<&str>,
                    forms: Vec<FormInput>| EntryInput {
        id: id.to_owned(),
        lang: "non".to_owned(),
        lemma: lemma.to_owned(),
        pos,
        affix: None,
        gender: gender.map(|g| FactInput {
            value: g,
            source: src.clone(),
            review: rev.clone(),
        }),
        class: class.map(|c| FactInput {
            value: c.to_owned(),
            source: src.clone(),
            review: rev.clone(),
        }),
        stems: None,
        overrides: Vec::new(),
        senses: vec![SenseInput {
            id: "s1".to_owned(),
            glosses: vec![GlossInput {
                lang: "en".to_owned(),
                text: "gloss".to_owned(),
                source: src.clone(),
                review: rev.clone(),
            }],
            tags: Vec::new(),
        }],
        name: None,
        wiktionary_forms: Vec::new(),
        rune_keys: Vec::new(),
        sources: vec![src],
        review: rev.clone(),
        forms,
        etymology: EtymologyInput::default(),
    };
    let dummy_form = |s: &str, f: &str| FormInput {
        slot: s.to_owned(),
        form: f.to_owned(),
        origin: wurda_lexicon::FormOrigin::Wiktionary,
        rune_keys: Vec::new(),
    };

    let mut entries = vec![
        // Short Wiktionary heads (with stored forms)
        mk_entry(
            "non/tigr-1",
            "tigr",
            Pos::Noun,
            Some(Gender::Masc),
            wikt_src("tigr"),
            Some("noun.u.m"),
            vec![dummy_form("Case=Acc|Number=Plur", "tigu")],
        ),
        mk_entry(
            "non/eta-1",
            "eta",
            Pos::Noun,
            Some(Gender::Fem),
            wikt_src("eta"),
            Some("noun.on.f"),
            vec![dummy_form("Case=Nom|Number=Sing", "eta")],
        ),
        mk_entry(
            "non/kot-1",
            "kot",
            Pos::Noun,
            Some(Gender::Neut),
            wikt_src("kot"),
            Some("noun.a.n"),
            vec![dummy_form("Case=Nom|Number=Sing", "kot")],
        ),
        mk_entry(
            "non/nos-1",
            "nǫs",
            Pos::Noun,
            Some(Gender::Fem),
            wikt_src("nǫs"),
            Some("noun.o.f"),
            vec![dummy_form("Case=Nom|Number=Sing", "nǫs")],
        ),
        mk_entry(
            "non/eidr-1",
            "eiðr",
            Pos::Noun,
            Some(Gender::Masc),
            wikt_src("eiðr"),
            Some("noun.a.m"),
            vec![dummy_form("Case=Nom|Number=Sing", "eiðr")],
        ),
        mk_entry(
            "non/hof-1",
            "hof",
            Pos::Noun,
            Some(Gender::Neut),
            wikt_src("hof"),
            Some("noun.a.n"),
            vec![],
        ),
        // Longer known words (no stored forms)
        mk_entry(
            "non/stigr-2",
            "stigr",
            Pos::Noun,
            Some(Gender::Masc),
            zoega_src.clone(),
            None,
            vec![],
        ),
        mk_entry(
            "non/seta-1",
            "seta",
            Pos::Noun,
            Some(Gender::Fem),
            zoega_src.clone(),
            None,
            vec![],
        ),
        mk_entry(
            "non/sogn-1",
            "sǫgn",
            Pos::Noun,
            Some(Gender::Fem),
            zoega_src.clone(),
            None,
            vec![],
        ),
        mk_entry(
            "non/skot-1",
            "skot",
            Pos::Noun,
            Some(Gender::Neut),
            zoega_src.clone(),
            None,
            vec![],
        ),
        mk_entry(
            "non/snos-1",
            "snǫs",
            Pos::Noun,
            Some(Gender::Fem),
            zoega_src.clone(),
            None,
            vec![],
        ),
        mk_entry(
            "non/seidr-1",
            "seiðr",
            Pos::Noun,
            Some(Gender::Masc),
            zoega_src.clone(),
            None,
            vec![],
        ),
        mk_entry(
            "non/ogn-1",
            "ǫgn",
            Pos::Noun,
            Some(Gender::Fem),
            wikt_src("ǫgn"),
            Some("noun.o.f"),
            vec![dummy_form("Case=Nom|Number=Sing", "ǫgn")],
        ),
        // First parts
        mk_entry(
            "non/einn-1",
            "einn",
            Pos::Det,
            None,
            wikt_src("einn"),
            None,
            vec![],
        ),
        mk_entry(
            "non/laun-1",
            "laun",
            Pos::Noun,
            Some(Gender::Neut),
            zoega_src.clone(),
            None,
            vec![],
        ),
        mk_entry(
            "non/at-1",
            "at",
            Pos::Adp,
            None,
            zoega_src.clone(),
            None,
            vec![],
        ),
        mk_entry(
            "non/bana-1",
            "bana",
            Pos::Noun,
            Some(Gender::Masc),
            zoega_src.clone(),
            None,
            vec![],
        ),
        mk_entry(
            "non/bjarg-1",
            "bjarg",
            Pos::Noun,
            Some(Gender::Neut),
            zoega_src.clone(),
            None,
            vec![],
        ),
        mk_entry(
            "non/berg-1",
            "berg",
            Pos::Noun,
            Some(Gender::Neut),
            zoega_src.clone(),
            None,
            vec![],
        ),
        // Compounds to classify
        mk_entry(
            "non/launstigr-1",
            "launstigr",
            Pos::Noun,
            Some(Gender::Masc),
            zoega_src.clone(),
            None,
            vec![],
        ),
        mk_entry(
            "non/atseta-1",
            "atseta",
            Pos::Noun,
            Some(Gender::Fem),
            zoega_src.clone(),
            None,
            vec![],
        ),
        mk_entry(
            "non/einseta-1",
            "einseta",
            Pos::Noun,
            Some(Gender::Fem),
            zoega_src.clone(),
            None,
            vec![],
        ),
        mk_entry(
            "non/einsogn-1",
            "einsǫgn",
            Pos::Noun,
            Some(Gender::Fem),
            zoega_src.clone(),
            None,
            vec![],
        ),
        mk_entry(
            "non/banaskot-1",
            "banaskot",
            Pos::Noun,
            Some(Gender::Neut),
            zoega_src.clone(),
            None,
            vec![],
        ),
        mk_entry(
            "non/bjargsnos-1",
            "bjargsnǫs",
            Pos::Noun,
            Some(Gender::Fem),
            zoega_src.clone(),
            None,
            vec![],
        ),
        mk_entry(
            "non/bergnos-1",
            "bergnǫs",
            Pos::Noun,
            Some(Gender::Fem),
            zoega_src.clone(),
            None,
            vec![],
        ),
        mk_entry(
            "non/hofseidr-1",
            "hofseiðr",
            Pos::Noun,
            Some(Gender::Masc),
            zoega_src.clone(),
            None,
            vec![],
        ),
    ];

    let mut stats = ZoegaStats::default();
    assign_zoega_compound_tables(&mut entries, &mut stats);

    let cls_of = |id: &str| {
        entries
            .iter()
            .find(|e| e.id == id)
            .and_then(|e| e.class.as_ref().map(|c| c.value.as_str()))
    };
    assert_eq!(cls_of("non/launstigr-1"), Some("noun.a.m"));
    assert_eq!(cls_of("non/atseta-1"), None);
    assert_eq!(cls_of("non/einseta-1"), None);
    assert_eq!(cls_of("non/einsogn-1"), None);
    assert_eq!(cls_of("non/banaskot-1"), None);
    assert_eq!(cls_of("non/bjargsnos-1"), None);
    assert_eq!(cls_of("non/bergnos-1"), Some("noun.o.f"));
    assert_eq!(cls_of("non/hofseidr-1"), Some("noun.a.m"));
}

#[test]
fn old_norse_compound_form_lookup_and_search_ranking() {
    use wurda_lexicon::{FormOrigin, HitKind, Pos, ReviewStatus, SearchMode, SearchQuery};
    use wurda_lexicon_builder::pack_writer::{
        EntryInput, EtymologyInput, FactInput, FormInput, GlossInput, PackInput, PackMetaInput,
        ReviewInput, SenseInput, SourceInput,
    };

    let zoega_src = SourceInput::Work {
        work: "zoega-1910".to_owned(),
        locator: "1910".to_owned(),
    };
    let wikt_src = |page: &str| SourceInput::Wiktionary {
        page: page.to_owned(),
        url: format!("https://en.wiktionary.org/wiki/{page}"),
        dump_date: "2026-10-01".to_owned(),
    };
    let rev = ReviewInput {
        status: ReviewStatus::Imported,
        by: None,
        date: None,
    };
    let mk = |id: &str,
              lemma: &str,
              gloss: &str,
              gloss_src: SourceInput,
              class_loc: Option<&str>,
              forms: Vec<FormInput>| EntryInput {
        id: id.to_owned(),
        lang: "non".to_owned(),
        lemma: lemma.to_owned(),
        pos: Pos::Noun,
        affix: None,
        gender: None,
        class: class_loc.map(|loc| FactInput {
            value: "noun.on.f".to_owned(),
            source: SourceInput::Work {
                work: "zoega-1910".to_owned(),
                locator: loc.to_owned(),
            },
            review: rev.clone(),
        }),
        stems: None,
        overrides: Vec::new(),
        senses: vec![SenseInput {
            id: "s1".to_owned(),
            glosses: vec![GlossInput {
                lang: "en".to_owned(),
                text: gloss.to_owned(),
                source: gloss_src.clone(),
                review: rev.clone(),
            }],
            tags: Vec::new(),
        }],
        name: None,
        wiktionary_forms: Vec::new(),
        rune_keys: Vec::new(),
        sources: vec![gloss_src],
        review: rev.clone(),
        forms,
        etymology: EtymologyInput::default(),
    };

    let entries = vec![
        mk(
            "non/kona-1",
            "kona",
            "woman",
            wikt_src("kona"),
            None,
            vec![FormInput {
                slot: "Case=Gen|Definite=Ind|Number=Plur".to_owned(),
                form: "kvenna".to_owned(),
                origin: FormOrigin::Wiktionary,
                rune_keys: Vec::new(),
            }],
        ),
        mk(
            "non/hornkona-1",
            "hornkona",
            "wife living in a corner",
            zoega_src.clone(),
            Some("1910 (compound last part: non/kona-1)"),
            vec![],
        ),
        mk(
            "non/konungr-1",
            "konungr",
            "king",
            wikt_src("konungr"),
            None,
            vec![FormInput {
                slot: "Case=Dat|Definite=Ind|Number=Sing".to_owned(),
                form: "konungi".to_owned(),
                origin: FormOrigin::Wiktionary,
                rune_keys: Vec::new(),
            }],
        ),
        mk(
            "non/byrla-1",
            "byrla",
            "to pour out (Snjófrið byriaði ker mjaðar fullt konungi).",
            zoega_src.clone(),
            None,
            vec![],
        ),
        mk(
            "non/af-1",
            "af",
            "bréf af Magnúsi konungi, a letter from king Magnus",
            zoega_src,
            None,
            vec![],
        ),
    ];

    let bytes = PackWriter::write(&PackInput {
        meta: PackMetaInput {
            data_version: "2026.12.25-1".to_owned(),
            languages: vec!["non".to_owned()],
            sources: vec![],
            licence: "CC-BY-SA-4.0".to_owned(),
            attribution: "test".to_owned(),
            builder_version: "0.3.0".to_owned(),
            alphabet_rule_pack: Some("2026.12.8".to_owned()),
            morphology_table_pack: Some("2026.12.7".to_owned()),
            orthography_majors: std::collections::BTreeMap::new(),
        },
        entries,
        redirects: Vec::new(),
    })
    .expect("build test pack");
    let pack = Pack::open(Arc::from(bytes)).expect("open test pack");

    // Irregular compound form lookup finds hornkona for hornkvenna.
    let comp_hits = pack.by_compound_form("hornkvenna");
    assert_eq!(comp_hits.len(), 1);
    assert_eq!(comp_hits[0].entry.id, "non/hornkona-1");
    assert!(matches!(
        &comp_hits[0].kind,
        HitKind::Form { slot, origin: FormOrigin::Generated } if slot == "Case=Gen|Definite=Ind|Number=Plur"
    ));

    // Exact inflected form konungi ranks konungr first, before Zoega quotation matches.
    let res = pack
        .search(&SearchQuery {
            text: "konungi",
            language: Some("non"),
            mode: SearchMode::Auto,
            limit: 10,
            typos: false,
        })
        .expect("search konungi");
    assert_eq!(res.hits[0].entry.id, "non/konungr-1");
    assert!(res.hits[0].score > res.hits[1].score);
    // Zoega quotation-only matches rank in the lowest tier (150..=245).
    for h in &res.hits[1..] {
        assert!(
            (150..=245).contains(&h.score),
            "unexpected high score for quotation match: {h:?}"
        );
    }

    // English search for king still puts konungr first.
    let king = pack
        .search(&SearchQuery {
            text: "king",
            language: Some("non"),
            mode: SearchMode::Auto,
            limit: 10,
            typos: false,
        })
        .expect("search king");
    assert_eq!(king.hits[0].entry.id, "non/konungr-1");
}
