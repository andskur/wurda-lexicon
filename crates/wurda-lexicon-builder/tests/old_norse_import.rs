//! Tests for Old Norse (`non`) slugs, Wiktionary import, optional sections 19/20,
//! and backward compatibility with released Proto-Germanic packs.

use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use wurda_lexicon::{
    CrossLinkBucket, CrossLinksSection, EntryMetaRecord, EntryMetaSection, OverrideKind, Pack,
    SectionKind, fold_term,
};
use wurda_lexicon_builder::ids::{lemma_slug_for_lang, lemma_slug_with_replacements};
use wurda_lexicon_builder::import::is_runic_headword;
use wurda_lexicon_builder::{
    ImportConfig, ImportOptions, PackWriter, import_jsonl_with_options, lemma_slug,
};

#[test]
fn old_norse_slugs_and_folding_preserve_proto_germanic() {
    assert_eq!(lemma_slug_for_lang("non", "ulfr"), "ulfr");
    assert_eq!(lemma_slug_for_lang("non", "úlfr"), "ulfr");
    assert_eq!(lemma_slug_for_lang("non", "sverð"), "sverd");
    assert_eq!(lemma_slug_for_lang("non", "maðr"), "madr");
    assert_eq!(lemma_slug_for_lang("non", "dœma"), "doema");
    assert_eq!(lemma_slug_for_lang("non", "øx"), "oex");
    assert_eq!(lemma_slug_for_lang("non", "lǫnd"), "lond");
    assert_eq!(lemma_slug_for_lang("non", "góðr"), "godr");
    assert_eq!(lemma_slug_for_lang("non", "þórr"), "thorr");

    // Proto-Germanic slugging stays unchanged.
    assert_eq!(lemma_slug("*swerdą"), "swerda");
    assert_eq!(lemma_slug_for_lang("gem-pro", "*swerdą"), "swerda");
    assert_eq!(lemma_slug_for_lang("gem-pro", "*þurisaz"), "thurisaz");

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
        ..ImportOptions::default()
    };
    let report =
        import_jsonl_with_options(Cursor::new(lines.as_bytes()), &cfg, &opts).expect("import non");
    assert_eq!(report.imported.len(), 3);
    assert_eq!(report.skipped_form_of, 1);
    assert_eq!(report.runic_headwords.len(), 1);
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
    assert_eq!(auga.entry.wiktionary_forms.len(), 1);
    assert_eq!(auga.entry.wiktionary_forms[0].form, "auga");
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
            .any(|(_, _, r)| r.contains("secondary noun"))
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
