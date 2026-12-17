//! Tests for pinned Kaikki extract filtering, SHA-256 verification, and Wiktextract import.

use std::io::{BufReader, Cursor};
use std::path::Path;

use wurda_lexicon::{AffixKind, EtymologyRelation, Gender, Pos, ReviewStatus};
use wurda_lexicon_builder::{
    ImportConfig, SourceInput, extract_language, import_jsonl, verify_file_sha256,
};

#[test]
fn extract_filters_sorts_and_hashes_deterministically() {
    let raw_dump = concat!(
        r#"{"lang_code":"en","word":"sword","pos":"noun"}"#,
        "\n",
        r#"{"lang_code":"gem-pro","word":"swerdą","original_title":"Reconstruction:Proto-Germanic/swerdą","pos":"noun","etymology_number":"1"}"#,
        "\n",
        r#"{"lang_code":"gem-pro","word":"beraną","original_title":"Reconstruction:Proto-Germanic/beraną","pos":"verb"}"#,
        "\n",
        r#"{"lang_code":"gem-pro","word":"swerdą","original_title":"Reconstruction:Proto-Germanic/swerdą","pos":"noun","etymology_number":"2"}"#,
        "\n",
    );

    let mut out1 = Vec::new();
    let s1 = extract_language(BufReader::new(Cursor::new(raw_dump)), &mut out1, "gem-pro")
        .expect("extract 1 should succeed");
    let mut out2 = Vec::new();
    let s2 = extract_language(BufReader::new(Cursor::new(raw_dump)), &mut out2, "gem-pro")
        .expect("extract 2 should succeed");

    assert_eq!(out1, out2);
    assert_eq!(s1, s2);
    assert_eq!(s1.total_read, 4);
    assert_eq!(s1.matched_records, 3);

    let text = String::from_utf8(out1).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3);
    assert!(lines[0].contains("beraną"));
    assert!(lines[1].contains("\"etymology_number\":\"1\""));
    assert!(lines[2].contains("\"etymology_number\":\"2\""));
}

#[test]
fn verify_file_sha256_accepts_match_and_rejects_mismatch() {
    let dir = std::env::temp_dir().join("wurda_lexicon_sf378_test");
    std::fs::create_dir_all(&dir).unwrap();
    let file_path = dir.join("extract.jsonl");

    let raw = r#"{"lang_code":"gem-pro","word":"swerdą","pos":"noun"}"#;
    let mut out = Vec::new();
    let summary = extract_language(BufReader::new(Cursor::new(raw)), &mut out, "gem-pro").unwrap();
    std::fs::write(&file_path, &out).unwrap();

    let got = verify_file_sha256(&file_path, &summary.sha256_hex).expect("checksum must match");
    assert_eq!(got, summary.sha256_hex);

    let err = verify_file_sha256(
        &file_path,
        "0000000000000000000000000000000000000000000000000000000000000000",
    )
    .expect_err("wrong checksum must fail");
    assert!(err.to_string().contains("SHA-256 mismatch"));

    let _ = std::fs::remove_file(&file_path);
    let _ = std::fs::remove_dir(&dir);
}

#[test]
fn import_maps_entries_and_reports_unmapped_with_reason() {
    let jsonl = concat!(
        r#"{"lang_code":"gem-pro","word":"*swerdą","original_title":"Reconstruction:Proto-Germanic/swerdą","pos":"noun","head_templates":[{"name":"gem-noun","args":{"1":"n"}}],"inflection_templates":[{"name":"gem-decl-noun","args":{}}],"senses":[{"glosses":["sword"],"tags":["weapon"]}],"etymology_text":"From PIE *swerdhom.","etymology_templates":[{"name":"inh","args":{"1":"gem-pro","2":"ine-pro","3":"*swerdhom","t":"cutting tool"}},{"name":"cog","args":{"1":"la","2":"ferrum"}}],"descendants":[{"lang_code":"gmw-pro","descendants":[{"lang_code":"ang","word":"sword","tags":["uncertain"]}]}],"forms":[{"form":"no-table-tags","tags":["table-tags"]},{"form":"gem-decl-noun","tags":["inflection-template"]},{"form":"a-stem","tags":["class"]},{"form":"ignored-alt","tags":["alternative"]},{"form":"swerdą","tags":["nominative","singular"]},{"form":"-","tags":["vocative","plural"]}]}"#,
        "\n",
        r#"{"lang_code":"gem-pro","word":"beraną","original_title":"Reconstruction:Proto-Germanic/beraną","pos":"verb","inflection_templates":[{"name":"gem-conj-st","args":{"class":"4","1":"ber","2":"bar","3":"bēr","4":"bur"}}],"senses":[{"glosses":["to carry"]}]}"#,
        "\n",
        r#"{"lang_code":"gem-pro","word":"langaz","original_title":"Reconstruction:Proto-Germanic/langaz","pos":"adj","inflection_templates":[{"name":"gem-decl-adj","args":{}}],"forms":[{"form":"a-stem","tags":["class"]}],"senses":[{"glosses":["long"]}]}"#,
        "\n",
        r#"{"lang_code":"gem-pro","word":"ga-","original_title":"Reconstruction:Proto-Germanic/ga-","pos":"prefix","senses":[{"glosses":["together"]}]}"#,
        "\n",
        r#"{"lang_code":"gem-pro","word":"huldą","original_title":"Reconstruction:Proto-Germanic/huldą","pos":"noun","senses":[{"tags":["no-gloss"]}]}"#,
        "\n",
        r#"{"lang_code":"gem-pro","word":"foo","pos":"symbol","senses":[{"glosses":["unknown"]}]}"#,
        "\n",
        "{not-valid-json\n",
    );

    let cfg = ImportConfig {
        dump_date: "2026-10-01".to_owned(),
        lang_code: "gem-pro".to_owned(),
    };
    let report = import_jsonl(BufReader::new(Cursor::new(jsonl)), &cfg).expect("import runs");

    assert_eq!(report.total_records, 7);
    assert_eq!(report.imported.len(), 4);
    assert_eq!(report.unmapped.len(), 3);
    assert_eq!(
        report.imported.len() + report.unmapped.len(),
        report.total_records
    );

    // 1. Noun swerdą.
    let swerda = &report.imported[0];
    assert_eq!(
        swerda.attribution_id,
        "enwiktionary:2026-10-01:Reconstruction:Proto-Germanic/swerdą"
    );
    assert_eq!(swerda.entry.lemma, "swerdą");
    assert_eq!(swerda.entry.pos, Pos::Noun);
    assert_eq!(swerda.entry.gender.as_ref().unwrap().value, Gender::Neut);
    assert_eq!(swerda.entry.class.as_ref().unwrap().value, "noun.a.n");
    assert!(matches!(
        &swerda.entry.sources[0],
        SourceInput::Wiktionary { dump_date, .. } if dump_date == "2026-10-01"
    ));
    assert_eq!(swerda.entry.review.status, ReviewStatus::Imported);
    assert_eq!(swerda.entry.senses.len(), 1);
    assert_eq!(swerda.entry.senses[0].glosses[0].text, "sword");
    assert_eq!(swerda.entry.etymology.links.len(), 2);
    assert_eq!(
        swerda.entry.etymology.links[0].relation,
        EtymologyRelation::Inherited
    );
    assert_eq!(
        swerda.entry.etymology.links[0].gloss.as_deref(),
        Some("cutting tool")
    );
    assert_eq!(swerda.entry.etymology.descendants.len(), 1);
    assert_eq!(swerda.entry.etymology.descendants[0].term, "sword");
    assert!(swerda.entry.etymology.descendants[0].uncertain);
    assert_eq!(swerda.entry.wiktionary_forms.len(), 2);
    assert_eq!(swerda.entry.wiktionary_forms[0].slot, "nominative.singular");
    assert_eq!(swerda.entry.wiktionary_forms[1].form, "-");

    // 2. Verb beraną.
    let berana = &report.imported[1];
    assert_eq!(berana.entry.pos, Pos::Verb);
    assert_eq!(berana.entry.class.as_ref().unwrap().value, "verb.st.4");
    assert_eq!(
        berana.entry.stems.as_ref().unwrap().value,
        vec!["ber", "bar", "bēr", "bur"]
    );

    // 3. Adj langaz.
    let langaz = &report.imported[2];
    assert_eq!(langaz.entry.pos, Pos::Adj);
    assert_eq!(langaz.entry.class.as_ref().unwrap().value, "adj.a");

    // 4. Prefix ga-.
    let ga = &report.imported[3];
    assert_eq!(ga.entry.pos, Pos::X);
    assert_eq!(ga.entry.affix, Some(AffixKind::Prefix));
    assert!(ga.entry.class.is_none());

    // Unmapped reasons.
    assert!(report.unmapped[0].reason.contains("no English glosses"));
    assert!(report.unmapped[1].reason.contains("unmapped pos: symbol"));
    assert!(report.unmapped[2].reason.contains("invalid json"));
}

#[test]
#[ignore = "requires local pinned gem-pro-2026-10-01.jsonl extract"]
fn verify_real_gem_pro_extract_import() {
    let extract_path = Path::new(
        "/Users/an/.gemini/antigravity/brain/ae096e3e-7c52-4dcb-a049-d4ebb46ee441/scratch/gem-pro-2026-10-01.jsonl",
    );
    let expected_sha = "6c077b266f5f9525e77803862c851be1493984c8f1e4d662a0ad767f9a42e236";
    let sha = verify_file_sha256(extract_path, expected_sha).expect("pinned extract SHA-256");
    assert_eq!(sha, expected_sha);

    let file = std::fs::File::open(extract_path).expect("open extract");
    let cfg = ImportConfig {
        dump_date: "2026-10-01".to_owned(),
        lang_code: "gem-pro".to_owned(),
    };
    let report = import_jsonl(BufReader::new(file), &cfg).expect("import real extract");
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
    let summary = serde_json::json!({
        "total_records": report.total_records,
        "imported": report.imported.len(),
        "unmapped": report.unmapped.len(),
        "without_class": report.without_class.len(),
        "unmapped_classes": report.unmapped_classes.len(),
        "total_senses": total_senses,
        "total_wiktionary_forms": total_forms,
        "unmapped_records": report.unmapped,
        "unmapped_class_samples": report.unmapped_classes.iter().take(25).collect::<Vec<_>>(),
    });
    let scratch_dir = Path::new(
        "/Users/an/.gemini/antigravity/brain/043e015d-3017-432b-b52c-8b5101183597/scratch",
    );
    std::fs::create_dir_all(scratch_dir).expect("create scratch dir");
    std::fs::write(
        scratch_dir.join("gem-pro-import-summary.json"),
        serde_json::to_string_pretty(&summary).expect("serialize summary"),
    )
    .expect("write summary");

    eprintln!(
        "REAL IMPORT SUMMARY: total={}, imported={}, unmapped={}, without_class={}, unmapped_classes={}, total_senses={}, total_wiktionary_forms={}",
        report.total_records,
        report.imported.len(),
        report.unmapped.len(),
        report.without_class.len(),
        report.unmapped_classes.len(),
        total_senses,
        total_forms
    );
    for u in &report.unmapped {
        eprintln!(
            "  UNMAPPED line {}: {} ({}) -> {}",
            u.line, u.word, u.pos, u.reason
        );
    }
}
