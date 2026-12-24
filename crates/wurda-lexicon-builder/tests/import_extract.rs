//! Tests for pinned Kaikki extract filtering, gzip/zstd streaming, config parsing, and Wiktextract import.

use std::io::{BufReader, Cursor, Read, Write};
use std::path::Path;

use flate2::Compression;
use flate2::write::GzEncoder;
use wurda_lexicon::{AffixKind, EtymologyRelation, Gender, Pos, ReviewStatus};
use wurda_lexicon_builder::{
    BuildConfig, ExtractError, ImportConfig, MAX_JSONL_LINE_BYTES, SourceInput,
    ZSTD_COMPRESSION_LEVEL, extract_gz_to_zst_streams, extract_language, extract_language_with_cap,
    import_jsonl, open_extract_reader, verify_file_sha256,
};

#[test]
fn extract_handles_redirects_missing_lang_numeric_etym_and_permuted_determinism() {
    let lines = [
        r#"{"title":"Reconstruction:Proto-Germanic/old","redirect":"Reconstruction:Proto-Germanic/new"}"#,
        r#"{"title":"Appendix:Glossary","pos":"noun"}"#,
        r#"{"lang_code":"en","word":"sword","pos":"noun"}"#,
        r#"{"lang_code":"gem-pro","word":"swerdą","original_title":"Reconstruction:Proto-Germanic/swerdą","pos":"noun","etymology_number":"10"}"#,
        r#"{"lang_code":"gem-pro","word":"swerdą","original_title":"Reconstruction:Proto-Germanic/swerdą","pos":"noun","etymology_number":"2"}"#,
        r#"{"lang_code":"gem-pro","word":"swerdą","original_title":"Reconstruction:Proto-Germanic/swerdą","pos":"noun"}"#,
        r#"{"lang_code":"gem-pro","word":"beraną","original_title":"Reconstruction:Proto-Germanic/beraną","pos":"verb"}"#,
    ];

    let input_a = format!("{}\n", lines.join("\n"));
    let mut rev = lines;
    rev.reverse();
    let input_b = format!("{}\n", rev.join("\n"));

    let mut out_a = Vec::new();
    let s_a = extract_language(BufReader::new(Cursor::new(input_a)), &mut out_a, "gem-pro")
        .expect("extract a should succeed");
    let mut out_b = Vec::new();
    let s_b = extract_language(BufReader::new(Cursor::new(input_b)), &mut out_b, "gem-pro")
        .expect("extract b should succeed");

    assert_eq!(
        out_a, out_b,
        "permuted input order must yield identical bytes"
    );
    assert_eq!(s_a, s_b);
    assert_eq!(s_a.total_read, 7);
    assert_eq!(s_a.matched_records, 4);

    let text = String::from_utf8(out_a).unwrap();
    let out_lines: Vec<&str> = text.lines().collect();
    assert_eq!(out_lines.len(), 4);
    assert!(out_lines[0].contains("beraną"));
    // Absent etymology_number sorts before 2, and 2 sorts numerically before 10.
    assert!(!out_lines[1].contains("etymology_number"));
    assert!(out_lines[2].contains("\"etymology_number\":\"2\""));
    assert!(out_lines[3].contains("\"etymology_number\":\"10\""));
}

#[test]
fn extract_rejects_malformed_json_invalid_utf8_and_exact_line_boundary() {
    let bad_json = b"{\"lang_code\":\"gem-pro\",\"word\":\"a\"}\n{bad-json\n";
    let mut out = Vec::new();
    let err = extract_language(
        BufReader::new(Cursor::new(&bad_json[..])),
        &mut out,
        "gem-pro",
    )
    .expect_err("malformed JSON must fail");
    assert!(matches!(err, ExtractError::InvalidJson { line: 2, .. }));

    let bad_utf8 = b"{\"lang_code\":\"gem-pro\"}\n\xff\xfe\n";
    let err = extract_language(
        BufReader::new(Cursor::new(&bad_utf8[..])),
        &mut out,
        "gem-pro",
    )
    .expect_err("invalid UTF-8 must fail");
    assert!(matches!(err, ExtractError::InvalidUtf8 { line: 2 }));

    // Content of exact cap (plus \r\n) must succeed, while cap + 1 must fail with LineTooLong.
    let prefix = "{\"lang_code\":\"en\",\"p\":\"";
    let suffix = "\"}";
    let cap = 64usize;
    let exact_pad = "a".repeat(cap - prefix.len() - suffix.len());
    let exact_line = format!("{prefix}{exact_pad}{suffix}\r\n");
    assert_eq!(exact_line.len() - 2, cap);
    let mut exact_out = Vec::new();
    let ok = extract_language_with_cap(
        BufReader::new(Cursor::new(exact_line.as_bytes())),
        &mut exact_out,
        "gem-pro",
        cap,
    )
    .expect("exact cap content plus CRLF must succeed");
    assert_eq!(ok.total_read, 1);

    let over_pad = "a".repeat(cap + 1 - prefix.len() - suffix.len());
    let over_line = format!("{prefix}{over_pad}{suffix}\n");
    let err = extract_language_with_cap(
        BufReader::new(Cursor::new(over_line.as_bytes())),
        &mut exact_out,
        "gem-pro",
        cap,
    )
    .expect_err("cap + 1 must fail");
    assert!(matches!(
        err,
        ExtractError::LineTooLong {
            line: 1,
            max_bytes: 64
        }
    ));
    assert_eq!(MAX_JSONL_LINE_BYTES, 16 * 1024 * 1024);
}

#[test]
fn extract_gz_to_zst_streams_in_memory_and_validates_build_toml() {
    let raw_dump = concat!(
        r#"{"title":"redirect","redirect":"other"}"#,
        "\n",
        r#"{"lang_code":"gem-pro","word":"swerdą","pos":"noun"}"#,
        "\n",
    );
    let mut gz_bytes = Vec::new();
    {
        let mut gz = GzEncoder::new(&mut gz_bytes, Compression::default());
        gz.write_all(raw_dump.as_bytes()).unwrap();
        gz.finish().unwrap();
    }

    let mut zst_bytes = Vec::new();
    let summary = extract_gz_to_zst_streams(
        BufReader::new(Cursor::new(&gz_bytes)),
        &mut zst_bytes,
        "gem-pro",
    )
    .expect("in-memory gz->zst stream must succeed");
    assert_eq!(summary.extract.matched_records, 1);
    assert_eq!(ZSTD_COMPRESSION_LEVEL, 3);

    let mut decoder = zstd::stream::read::Decoder::new(Cursor::new(&zst_bytes)).unwrap();
    let mut decompressed = String::new();
    decoder.read_to_string(&mut decompressed).unwrap();
    assert_eq!(
        decompressed,
        "{\"lang_code\":\"gem-pro\",\"word\":\"swerdą\",\"pos\":\"noun\"}\n"
    );

    let valid_toml = format!(
        r#"
[source]
name = "English Wiktionary via kaikki.org (wiktextract)"
dump_date = "2026-10-01"
extracted = "2026-10-30"
wiktextract_commit = "19f9a30"
extract = "gem-pro.jsonl.zst"
extract_sha256 = "{}"
extract_content_sha256 = "{}"

[language.gem-pro]
pairings = ["gem-pro.elder-futhark"]

[release]
min_sdk = "0.1.0"
fail_on_unexplained_form_differences = true
"#,
        summary.compressed_sha256_hex, summary.extract.sha256_hex
    );
    let cfg = BuildConfig::from_toml_str(&valid_toml).expect("valid build.toml must parse");
    assert_eq!(cfg.source.extract_sha256, summary.compressed_sha256_hex);
    assert_eq!(
        cfg.source.extract_content_sha256,
        summary.extract.sha256_hex
    );

    // Unknown field in [source] (e.g. typo extract_sha265), [language], [release], or top-level [extra].
    for bad_toml in [
        valid_toml.replace("extract_sha256 =", "extract_sha265 ="),
        format!("{valid_toml}\n[extra]\nflag = true\n"),
        valid_toml.replace("pairings =", "pairing ="),
        valid_toml.replace("min_sdk =", "min_sdk_extra = \"0\"\nmin_sdk ="),
        // Non-hex, uppercase, and wrong-length SHA-256 values.
        valid_toml.replace(&summary.compressed_sha256_hex, &"Z".repeat(64)),
        valid_toml.replace(
            &summary.compressed_sha256_hex,
            &summary.compressed_sha256_hex.to_ascii_uppercase(),
        ),
        valid_toml.replace(&summary.extract.sha256_hex, "deadbeef"),
    ] {
        let err = BuildConfig::from_toml_str(&bad_toml).expect_err("invalid config must fail");
        assert!(matches!(err, ExtractError::InvalidConfig(_)));
    }
}

#[test]
fn import_maps_all_classes_etymology_forms_and_reports_edge_cases() {
    let jsonl_records = [
        // 1. Real *swerdą shape: unc(disputed), der(arg 4), cog, ncog(skipped), der, cog; canonical filter.
        r#"{"lang_code":"gem-pro","word":"*swerdą","original_title":"Reconstruction:Proto-Germanic/swerdą","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"n"}}],"inflection_templates":[{"name":"gem-decl-noun","args":{}}],"senses":[{"tags":["no-gloss"]},{"raw_glosses":["sword"],"tags":["weapon"]}],"etymology_text":"Disputed.","etymology_templates":[{"name":"unc","args":{"1":"gem-pro","2":"disputed"}},{"name":"der","args":{"1":"gem-pro","2":"ine-pro","3":"","4":"*swerdʰ-","t":"sharp tool"}},{"name":"cog","args":{"1":"sla-pro","2":"*svьrdьlъ"}},{"name":"ncog","args":{"1":"gem-pro","2":"*sweraną"}},{"name":"der","args":{"1":"gem-pro","2":"ine-pro","3":"","4":"*sw-er"}},{"name":"cog","args":{"1":"xlu","2":"","3":"","4":"sword","tr":"šiḫual-"}}],"descendants":[{"lang_code":"gmw-pro","descendants":[{"lang_code":"ang","word":"sword","tags":["uncertain"]}]}],"forms":[{"form":"no-table-tags","tags":["table-tags"]},{"form":"gem-decl-noun","tags":["inflection-template"]},{"form":"a-stem","tags":["class"]},{"form":"ignored-alt","tags":["alternative"]},{"form":"ignored-canon","tags":["canonical"]},{"form":"swerdą","tags":["nominative","singular"]},{"form":"-","tags":["vocative","plural"]}]}"#,
        // 2. i-stem gender splits (m, f, n) + missing gender noun -> unmapped_classes.
        r#"{"lang_code":"gem-pro","word":"gastiz","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"m"}}],"inflection_templates":[{"name":"gem-decl-noun","args":{}}],"forms":[{"form":"i-stem","tags":["class"]}],"senses":[{"glosses":["guest"]}]}"#,
        r#"{"lang_code":"gem-pro","word":"hildiz","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"f"}}],"inflection_templates":[{"name":"gem-decl-noun","args":{}}],"forms":[{"form":"i-stem","tags":["class"]}],"senses":[{"glosses":["battle"]}]}"#,
        r#"{"lang_code":"gem-pro","word":"mari","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"n"}}],"inflection_templates":[{"name":"gem-decl-noun","args":{}}],"forms":[{"form":"i-stem","tags":["class"]}],"senses":[{"glosses":["sea"]}]}"#,
        r#"{"lang_code":"gem-pro","word":"nogender","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"?"}}],"inflection_templates":[{"name":"gem-decl-noun","args":{}}],"forms":[{"form":"a-stem","tags":["class"]}],"senses":[{"glosses":["unknown gender"]}]}"#,
        // 3. u-stem gender splits (m, f, n) + untagged gem-decl-noun -> noun.root + needs_override_review.
        r#"{"lang_code":"gem-pro","word":"sunuz","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"m"}}],"inflection_templates":[{"name":"gem-decl-noun","args":{}}],"forms":[{"form":"u-stem","tags":["class"]}],"senses":[{"glosses":["son"]}]}"#,
        r#"{"lang_code":"gem-pro","word":"handuz","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"f"}}],"inflection_templates":[{"name":"gem-decl-noun","args":{}}],"forms":[{"form":"u-stem","tags":["class"]}],"senses":[{"glosses":["hand"]}]}"#,
        r#"{"lang_code":"gem-pro","word":"fehu","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"n"}}],"inflection_templates":[{"name":"gem-decl-noun","args":{}}],"forms":[{"form":"u-stem","tags":["class"]}],"senses":[{"glosses":["cattle"]}]}"#,
        r#"{"lang_code":"gem-pro","word":"fōts","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"m"}}],"inflection_templates":[{"name":"gem-decl-noun","args":{}}],"senses":[{"glosses":["foot"]}]}"#,
        // 4. PROPN gender via gem-proper noun.
        r#"{"lang_code":"gem-pro","word":"Wōdanaz","pos":"name","head_templates":[{"name":"gem-proper noun","args":{"1":"m"}}],"inflection_templates":[{"name":"gem-decl-noun","args":{}}],"forms":[{"form":"a-stem","tags":["class"]}],"senses":[{"glosses":["Wodan"]}]}"#,
        // 5. Verbs: st-j (*hlahjaną), pp (3 stems), wk1..wk4, irreg, missing positional stem, dual template, wk1-j, nosuff.
        r#"{"lang_code":"gem-pro","word":"hlahjaną","pos":"verb","inflection_templates":[{"name":"gem-conj-st-j","args":{"class":"6","1":"hlah","2":"hlōh","3":"hlōg","4":"hlag"}}],"senses":[{"glosses":["to laugh"]}]}"#,
        r#"{"lang_code":"gem-pro","word":"witaną","pos":"verb","inflection_templates":[{"name":"gem-conj-pp","args":{"1":"wait","2":"wit","3":"wiss"}}],"senses":[{"glosses":["to know"]}]}"#,
        r#"{"lang_code":"gem-pro","word":"dōmijaną","pos":"verb","inflection_templates":[{"name":"gem-conj-wk1","args":{}}],"senses":[{"glosses":["to judge"]}]}"#,
        r#"{"lang_code":"gem-pro","word":"salbōną","pos":"verb","inflection_templates":[{"name":"gem-conj-wk2","args":{}}],"senses":[{"glosses":["to anoint"]}]}"#,
        r#"{"lang_code":"gem-pro","word":"habjaną","pos":"verb","inflection_templates":[{"name":"gem-conj-wk3","args":{}}],"senses":[{"glosses":["to have"]}]}"#,
        r#"{"lang_code":"gem-pro","word":"fullnaną","pos":"verb","inflection_templates":[{"name":"gem-conj-wk4","args":{}}],"senses":[{"glosses":["to fill"]}]}"#,
        r#"{"lang_code":"gem-pro","word":"wesaną","pos":"verb","inflection_templates":[{"name":"gem-conj-irreg","args":{}}],"senses":[{"glosses":["to be"]}]}"#,
        r#"{"lang_code":"gem-pro","word":"shiftst","pos":"verb","inflection_templates":[{"name":"gem-conj-st","args":{"class":"4","1":"ber","2":"","3":"bēr","4":"bur"}}],"senses":[{"glosses":["incomplete stems"]}]}"#,
        r#"{"lang_code":"gem-pro","word":"dualv","pos":"verb","inflection_templates":[{"name":"gem-conj-st","args":{"class":"3","1":"a","2":"b","3":"c","4":"d"}},{"name":"gem-conj-wk4","args":{}}],"senses":[{"glosses":["dual verb"]}]}"#,
        r#"{"lang_code":"gem-pro","word":"lagjaną","pos":"verb","inflection_templates":[{"name":"gem-conj-wk1-j","args":{}}],"senses":[{"glosses":["to lay"]}]}"#,
        r#"{"lang_code":"gem-pro","word":"brūkaną","pos":"verb","inflection_templates":[{"name":"gem-conj-wk-nosuff","args":{}}],"senses":[{"glosses":["to use"]}]}"#,
        // 6. Pron hwaz (deferred from pron.full -> unmapped_classes), borrowed link, prefix (without_class).
        r#"{"lang_code":"gem-pro","word":"hwaz","pos":"pron","inflection_templates":[{"name":"gem-decl-pron-hwaz","args":{}}],"senses":[{"glosses":["who"]}]}"#,
        r#"{"lang_code":"gem-pro","word":"kaupōną","pos":"verb","etymology_templates":[{"name":"bor","args":{"1":"gem-pro","2":"la","3":"caupō"}}],"senses":[{"glosses":["to trade"]}]}"#,
        r#"{"lang_code":"gem-pro","word":"ga-","pos":"prefix","senses":[{"glosses":["together"]}]}"#,
        // 7. Unmapped cases: wrong lang_code, no-gloss, unmapped POS, malformed JSON, invalid UTF-8.
        r#"{"lang_code":"ang","word":"sweord","pos":"noun","senses":[{"glosses":["sword"]}]}"#,
        r#"{"lang_code":"gem-pro","word":"huldą","pos":"noun","senses":[{"tags":["no-gloss"]}]}"#,
        r#"{"lang_code":"gem-pro","word":"foo","pos":"symbol","senses":[{"glosses":["unknown"]}]}"#,
    ];

    let mut raw_bytes = jsonl_records.join("\n").into_bytes();
    raw_bytes.extend_from_slice(b"\n{not-valid-json\n\xff\xfe\n");

    let cfg = ImportConfig {
        dump_date: "2026-10-01".to_owned(),
        lang_code: "gem-pro".to_owned(),
    };
    let report = import_jsonl(BufReader::new(Cursor::new(raw_bytes)), &cfg).expect("import runs");

    assert_eq!(report.total_records, 29);
    assert_eq!(report.imported.len(), 24);
    assert_eq!(report.unmapped.len(), 5);
    assert_eq!(
        report.imported.len() + report.unmapped.len(),
        report.total_records
    );

    // 1. Real *swerdą shape checks: unc has term=None, cog Luwian has term="šiḫual-" and gloss="sword".
    let swerda = &report.imported[0];
    assert_eq!(swerda.entry.senses.len(), 1);
    assert_eq!(swerda.entry.senses[0].id, "s1");
    assert_eq!(swerda.entry.senses[0].glosses[0].text, "sword");
    assert!(matches!(
        &swerda.entry.sources[0],
        SourceInput::Wiktionary { url, dump_date, .. }
        if url == "https://en.wiktionary.org/wiki/Reconstruction:Proto-Germanic/swerd%C4%85"
            && dump_date == "2026-10-01"
    ));
    assert_eq!(swerda.entry.review.status, ReviewStatus::Imported);
    assert_eq!(swerda.entry.etymology.links.len(), 5);
    assert_eq!(
        swerda.entry.etymology.links[0].relation,
        EtymologyRelation::Uncertain
    );
    assert_eq!(swerda.entry.etymology.links[0].term, None);
    assert_eq!(
        swerda.entry.etymology.links[0].gloss.as_deref(),
        Some("disputed")
    );
    assert_eq!(
        swerda.entry.etymology.links[1].relation,
        EtymologyRelation::Derived
    );
    assert_eq!(
        swerda.entry.etymology.links[1].term.as_deref(),
        Some("*swerdʰ-")
    );
    assert_eq!(
        swerda.entry.etymology.links[4].term.as_deref(),
        Some("šiḫual-")
    );
    assert_eq!(
        swerda.entry.etymology.links[4].gloss.as_deref(),
        Some("sword")
    );
    assert_eq!(report.skipped_non_cognates, 1);
    assert_eq!(swerda.entry.wiktionary_forms.len(), 1);
    assert_eq!(swerda.entry.wiktionary_forms[0].form, "swerdą");

    // 2-4. Class mappings.
    let class_of = |w: &str| -> Option<&str> {
        report
            .imported
            .iter()
            .find(|e| e.entry.lemma == w)
            .and_then(|e| e.entry.class.as_ref())
            .map(|c| c.value.as_str())
    };
    assert_eq!(class_of("gastiz"), Some("noun.i.m"));
    assert_eq!(class_of("hildiz"), Some("noun.i.f"));
    assert_eq!(class_of("mari"), Some("noun.i.n"));
    assert_eq!(class_of("nogender"), None);
    assert_eq!(class_of("sunuz"), Some("noun.u.m"));
    assert_eq!(class_of("handuz"), Some("noun.u.f"));
    assert_eq!(class_of("fehu"), Some("noun.u.n"));
    assert_eq!(class_of("fōts"), Some("noun.root"));
    assert_eq!(class_of("Wōdanaz"), Some("noun.a.m"));
    let wodanaz = report
        .imported
        .iter()
        .find(|e| e.entry.lemma == "Wōdanaz")
        .unwrap();
    assert_eq!(wodanaz.entry.pos, Pos::Propn);
    assert_eq!(wodanaz.entry.gender.as_ref().unwrap().value, Gender::Masc);
    assert_eq!(class_of("hlahjaną"), Some("verb.st-j.6"));
    assert_eq!(
        report
            .imported
            .iter()
            .find(|e| e.entry.lemma == "hlahjaną")
            .unwrap()
            .entry
            .stems
            .as_ref()
            .unwrap()
            .value,
        vec!["hlah", "hlōh", "hlōg", "hlag"]
    );
    assert_eq!(class_of("witaną"), Some("verb.pp"));
    assert_eq!(
        report
            .imported
            .iter()
            .find(|e| e.entry.lemma == "witaną")
            .unwrap()
            .entry
            .stems
            .as_ref()
            .unwrap()
            .value,
        vec!["wait", "wit", "wiss"]
    );
    assert_eq!(class_of("dōmijaną"), Some("verb.wk.1"));
    assert_eq!(class_of("salbōną"), Some("verb.wk.2"));
    assert_eq!(class_of("habjaną"), Some("verb.wk.3"));
    assert_eq!(class_of("fullnaną"), Some("verb.wk.4"));
    assert_eq!(class_of("wesaną"), Some("verb.irreg"));
    assert_eq!(class_of("lagjaną"), None);
    assert_eq!(class_of("brūkaną"), None);
    assert_eq!(class_of("hwaz"), None);
    assert_eq!(class_of("ga-"), None);
    assert_eq!(
        report
            .imported
            .iter()
            .find(|e| e.entry.lemma == "ga-")
            .unwrap()
            .entry
            .affix,
        Some(AffixKind::Prefix)
    );
    assert_eq!(
        report
            .imported
            .iter()
            .find(|e| e.entry.lemma == "kaupōną")
            .unwrap()
            .entry
            .etymology
            .links[0]
            .relation,
        EtymologyRelation::Borrowed
    );

    // Report lists: needs_override_review, stem_warnings, multi_template_entries, without_class, unmapped_classes.
    assert!(
        report
            .needs_override_review
            .iter()
            .any(|k| k.page == "fōts")
    );
    assert!(
        report
            .stem_warnings
            .iter()
            .any(|(k, _)| k.page == "shiftst")
    );
    assert!(
        report
            .imported
            .iter()
            .find(|e| e.entry.lemma == "shiftst")
            .unwrap()
            .entry
            .stems
            .is_none()
    );
    assert!(
        report
            .multi_template_entries
            .iter()
            .any(|(k, _)| k.page == "dualv")
    );
    assert!(report.without_class.iter().any(|k| k.page == "ga-"));
    assert!(
        report
            .unmapped_classes
            .iter()
            .any(|(k, _)| k.page == "nogender")
    );
    assert!(
        report
            .unmapped_classes
            .iter()
            .any(|(k, _)| k.page == "lagjaną")
    );
    assert!(
        report
            .unmapped_classes
            .iter()
            .any(|(k, _)| k.page == "brūkaną")
    );
    assert!(
        report
            .unmapped_classes
            .iter()
            .any(|(k, _)| k.page == "hwaz")
    );

    // Unmapped reasons.
    assert!(
        report.unmapped[0]
            .reason
            .contains("unexpected lang_code: ang")
    );
    assert!(report.unmapped[1].reason.contains("no English glosses"));
    assert!(report.unmapped[2].reason.contains("unmapped pos: symbol"));
    assert!(report.unmapped[3].reason.contains("invalid json"));
    assert!(report.unmapped[4].reason.contains("invalid UTF-8"));
}

#[test]
#[ignore = "set WURDA_GEM_PRO_EXTRACT to the pinned .jsonl or .jsonl.zst path to run"]
fn verify_real_gem_pro_extract_import() {
    let Some(path_os) = std::env::var_os("WURDA_GEM_PRO_EXTRACT") else {
        eprintln!("skipping verify_real_gem_pro_extract_import: WURDA_GEM_PRO_EXTRACT is unset");
        return;
    };
    let extract_path = Path::new(&path_os);

    if let Some(cfg_path_os) = std::env::var_os("WURDA_BUILD_CONFIG") {
        let cfg = BuildConfig::from_path(Path::new(&cfg_path_os)).expect("parse build.toml");
        cfg.verify_pinned_extract(extract_path)
            .expect("verify_pinned_extract must pass both transport and content SHA-256");
    } else if let Some(expected_sha) = std::env::var_os("WURDA_GEM_PRO_EXTRACT_SHA256") {
        let expected = expected_sha.to_string_lossy();
        verify_file_sha256(extract_path, &expected).expect("pinned extract SHA-256");
    }

    let reader = open_extract_reader(extract_path).expect("open extract");
    let cfg = ImportConfig {
        dump_date: "2026-10-01".to_owned(),
        lang_code: "gem-pro".to_owned(),
    };
    let report = import_jsonl(reader, &cfg).expect("import real extract");
    assert_eq!(report.total_records, 5764);
    assert_eq!(
        report.imported.len() + report.unmapped.len(),
        report.total_records
    );

    let total_senses: usize = report.imported.iter().map(|e| e.entry.senses.len()).sum();
    let total_forms: usize = report
        .imported
        .iter()
        .map(|e| e.entry.wiktionary_forms.len())
        .sum();
    println!(
        "REAL IMPORT SUMMARY: total={}, imported={}, unmapped={}, without_class={}, unmapped_classes={}, needs_override_review={}, stem_warnings={}, multi_template_entries={}, skipped_non_cognates={}, total_senses={}, total_wiktionary_forms={}",
        report.total_records,
        report.imported.len(),
        report.unmapped.len(),
        report.without_class.len(),
        report.unmapped_classes.len(),
        report.needs_override_review.len(),
        report.stem_warnings.len(),
        report.multi_template_entries.len(),
        report.skipped_non_cognates,
        total_senses,
        total_forms
    );
    for u in &report.unmapped {
        println!(
            "  UNMAPPED line {}: {} ({}) -> {}",
            u.line, u.word, u.pos, u.reason
        );
    }
}

#[test]
fn import_preserves_wiktionary_roman_and_never_fabricates() {
    let jsonl = concat!(
        r#"{"lang_code":"gem-pro","word":"hurną","original_title":"Reconstruction:Proto-Germanic/hurną","pos":"noun","senses":[{"glosses":["horn"]}],"descendants":["#,
        r#"{"lang_code":"gmq-pro","word":"ᚺᛟᚱᚾᚨ","roman":"horna"},"#,
        r#"{"lang_code":"got","word":"𐌷𐌰𐌿𐍂𐌽","roman":"haurn"},"#,
        r#"{"lang_code":"yi","word":"האָרן","roman":"horn"},"#,
        r#"{"lang_code":"gmq-pro","word":"*ᚺᛚᛖᚹᚨᛉ","roman":"*hlewaʀ"},"#,
        r#"{"lang_code":"got","word":"𐍅𐌿𐌻𐍆𐍃"},"#,
        r#"{"lang_code":"got","word":"𐌱𐌰𐌿𐍂","roman":"   "}"#,
        "]}\n"
    );
    let cfg = ImportConfig {
        dump_date: "2026-10-01".to_owned(),
        lang_code: "gem-pro".to_owned(),
    };
    let report = import_jsonl(BufReader::new(Cursor::new(jsonl)), &cfg).expect("import");
    assert_eq!(report.imported.len(), 1);
    let desc = &report.imported[0].entry.etymology.descendants;
    assert_eq!(desc.len(), 6);
    assert_eq!(desc[0].roman.as_deref(), Some("horna"));
    assert_eq!(desc[1].roman.as_deref(), Some("haurn"));
    assert_eq!(desc[2].roman.as_deref(), Some("horn"));
    // Wiktionary's Proto-Norse `ʀ` is preserved verbatim.
    assert_eq!(desc[3].roman.as_deref(), Some("*hlewaʀ"));
    // Missing or whitespace-only `roman` stays None; never fabricated.
    assert_eq!(desc[4].roman, None);
    assert_eq!(desc[5].roman, None);
}
