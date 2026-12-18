//! Reader-side conformance vector checks for `wurda-lexicon`.

use serde::Deserialize;
use wurda_lexicon::{
    DataVersion, ManifestError, ManifestPack, ReleaseManifest, ReleasePublicKey, fold_term,
};

#[derive(Debug, Deserialize)]
struct ConformanceDoc {
    format_version: u32,
    fold_cases: Vec<FoldCase>,
    manifest_cases: ManifestCases,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FoldCase {
    input: String,
    expected: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestCases {
    minisign_vector_trusted_comment: String,
    minisign_legacy_error_code: String,
    data_version_ordered: Vec<String>,
    invalid_data_versions: Vec<String>,
    incompatible_sdk_error_code: String,
    invalid_manifest_error_code: String,
}

fn load_vectors() -> ConformanceDoc {
    serde_json::from_str(include_str!(
        "../../../tests/vectors/lexicon_conformance.json"
    ))
    .expect("lexicon_conformance.json parses")
}

#[test]
fn lexicon_reader_conformance_vectors() {
    let doc = load_vectors();
    assert_eq!(doc.format_version, 1);

    for case in &doc.fold_cases {
        assert_eq!(
            fold_term(&case.input),
            case.expected,
            "fold_term mismatch for {}",
            case.input
        );
    }

    let pub_key = ReleasePublicKey::parse(include_str!("../../../tests/vectors/minisign-test.pub"))
        .expect("reference CLI public key parses");
    let data = include_bytes!("../../../tests/vectors/minisign-test-data.txt");
    let prehashed_sig = include_str!("../../../tests/vectors/minisign-test-data.txt.minisig");
    let legacy_sig = include_str!("../../../tests/vectors/minisign-test-legacy.minisig");

    let trusted_comment = pub_key
        .verify_bytes(data, prehashed_sig)
        .expect("prehashed minisign CLI vector verifies");
    assert_eq!(
        trusted_comment,
        doc.manifest_cases.minisign_vector_trusted_comment
    );

    let legacy_err = pub_key
        .verify_bytes(data, legacy_sig)
        .expect_err("legacy unhashed Ed signature must fail");
    assert_eq!(
        legacy_err.code(),
        doc.manifest_cases.minisign_legacy_error_code
    );

    let parsed_versions: Vec<DataVersion> = doc
        .manifest_cases
        .data_version_ordered
        .iter()
        .map(|s| DataVersion::parse(s).expect("valid DataVersion"))
        .collect();
    for pair in parsed_versions.windows(2) {
        assert!(pair[0] < pair[1], "expected {} < {}", pair[0], pair[1]);
    }
    for bad in &doc.manifest_cases.invalid_data_versions {
        assert!(
            DataVersion::parse(bad).is_err(),
            "expected invalid DataVersion error for {bad}"
        );
    }

    let manifest = ReleaseManifest::new(
        "2026.10.01-1",
        "0.2.0",
        vec![ManifestPack {
            name: "lexicon-gem-pro".to_owned(),
            kind: "lexicon".to_owned(),
            language: "gem-pro".to_owned(),
            format: "1.0".to_owned(),
            url: "https://github.com/andskur/wurda-lexicon-data/releases/download/2026.10.01-1/wurda-lexicon-gem-pro-2026.10.01-1.wpk".to_owned(),
            size: 1024,
            sha256: "a".repeat(64),
            signature: "wurda-lexicon-gem-pro-2026.10.01-1.wpk.minisig".to_owned(),
        }],
    );
    let sdk_err = manifest
        .check_sdk_compatibility("0.1.0")
        .expect_err("newer min_sdk must be rejected");
    assert_eq!(
        sdk_err.code(),
        doc.manifest_cases.incompatible_sdk_error_code
    );

    let bad_url_manifest = ReleaseManifest::new(
        "2026.10.01-1",
        "0.1.0",
        vec![ManifestPack {
            name: "lexicon-gem-pro".to_owned(),
            kind: "lexicon".to_owned(),
            language: "gem-pro".to_owned(),
            format: "1.0".to_owned(),
            url: "http://example.invalid/pack.wpk".to_owned(),
            size: 1024,
            sha256: "a".repeat(64),
            signature: "pack.wpk.minisig".to_owned(),
        }],
    );
    let url_err = bad_url_manifest
        .validate()
        .expect_err("non-HTTPS pack URL must fail");
    assert!(matches!(
        url_err,
        ManifestError::InvalidField { field: "url", .. }
    ));
    assert_eq!(
        url_err.code(),
        doc.manifest_cases.invalid_manifest_error_code
    );
}
