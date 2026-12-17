//! Default-feature verification tests for release manifests, `DataVersion`, and minisign CLI vectors.

use wurda_lexicon::{DataVersion, ManifestError, ManifestPack, ReleaseManifest, ReleasePublicKey};

const GOLDEN_MANIFEST_JSON: &str = concat!(
    r#"{
  "manifest_format": 1,
  "data_version": "2027.01.15-1",
  "min_sdk": "0.1.0",
  "packs": [
    {
      "name": "lexicon-gem-pro",
      "kind": "lexicon",
      "language": "gem-pro",
      "format": "1.0",
      "url": "https://github.com/andskur/wurda-lexicon-data/releases/download/2027.01.15-1/wurda-lexicon-gem-pro-2027.01.15-1.wpk",
      "size": 4718592,
      "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
      "signature": "wurda-lexicon-gem-pro-2027.01.15-1.wpk.minisig"
    }
  ],
  "next_key": null
}"#,
    "\n"
);

#[test]
fn official_minisign_cli_vectors_verify_and_reject_legacy() {
    let pub_key = ReleasePublicKey::parse(include_str!("../../../tests/vectors/minisign-test.pub"))
        .expect("reference CLI public key parses");
    let data = include_bytes!("../../../tests/vectors/minisign-test-data.txt");
    let prehashed_sig = include_str!("../../../tests/vectors/minisign-test-data.txt.minisig");
    let legacy_sig = include_str!("../../../tests/vectors/minisign-test-legacy.minisig");

    let trusted_comment = pub_key
        .verify_bytes(data, prehashed_sig)
        .expect("pre-hashed ED CLI reference signature must verify");
    assert_eq!(trusted_comment, "timestamp:1556193335\tfile:test");

    let legacy_err = pub_key
        .verify_bytes(data, legacy_sig)
        .expect_err("legacy unhashed Ed CLI signature must be rejected");
    assert!(matches!(
        legacy_err,
        ManifestError::UnsupportedSignatureAlgorithm
    ));
    assert_eq!(legacy_err.code(), "signature");
}

#[test]
fn golden_manifest_json_matches_spec_layout() {
    let manifest = ReleaseManifest::new(
        "2027.01.15-1",
        "0.1.0",
        vec![ManifestPack {
            name: "lexicon-gem-pro".to_owned(),
            kind: "lexicon".to_owned(),
            language: "gem-pro".to_owned(),
            format: "1.0".to_owned(),
            url: "https://github.com/andskur/wurda-lexicon-data/releases/download/2027.01.15-1/wurda-lexicon-gem-pro-2027.01.15-1.wpk".to_owned(),
            size: 4_718_592,
            sha256: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_owned(),
            signature: "wurda-lexicon-gem-pro-2027.01.15-1.wpk.minisig".to_owned(),
        }],
    );
    let actual_bytes = manifest.to_json_vec().expect("golden manifest serializes");
    let actual_str = String::from_utf8(actual_bytes).expect("utf-8 json");
    assert_eq!(actual_str, GOLDEN_MANIFEST_JSON);
}

#[test]
fn data_version_parsing_ordering_and_rejection() {
    let v2 = DataVersion::parse("2027.01.15-2").expect("v2");
    let v10 = DataVersion::parse("2027.01.15-10").expect("v10");
    let v_next = DataVersion::parse("2027.02.01-1").expect("v_next");
    assert!(v2 < v10);
    assert!(v10 < v_next);
    assert_eq!(v10.to_string(), "2027.01.15-10");

    assert!(DataVersion::parse("2024.02.29-1").is_ok());
    assert!(DataVersion::parse("0000.01.01-1").is_err());
    assert!(DataVersion::parse("2026.02.29-1").is_err());
    assert!(DataVersion::parse("2026.10.01-0").is_err());
    assert!(DataVersion::parse("2026.10.01-01").is_err());
    assert!(DataVersion::parse("1.0.0").is_err());
}

#[test]
fn rejects_unsafe_urls_malformed_format_and_multiline_next_key() {
    for bad_url in [
        "http://example.invalid/pack.wpk",
        "https://h\0/p",
        "https://user@evil/p",
    ] {
        let bad_url_manifest = ReleaseManifest::new(
            "2027.01.15-1",
            "0.1.0",
            vec![ManifestPack {
                name: "lexicon-gem-pro".to_owned(),
                kind: "lexicon".to_owned(),
                language: "gem-pro".to_owned(),
                format: "1.0".to_owned(),
                url: bad_url.to_owned(),
                size: 128,
                sha256: "a".repeat(64),
                signature: "pack.wpk.minisig".to_owned(),
            }],
        );
        let url_err = bad_url_manifest
            .validate()
            .expect_err("unsafe pack URL must fail");
        assert!(matches!(
            url_err,
            ManifestError::InvalidField { field: "url", .. }
        ));
        assert_eq!(url_err.code(), "manifest");
    }

    for bad_fmt in ["abc", "1"] {
        let bad_fmt_manifest = ReleaseManifest::new(
            "2027.01.15-1",
            "0.1.0",
            vec![ManifestPack {
                name: "lexicon-gem-pro".to_owned(),
                kind: "lexicon".to_owned(),
                language: "gem-pro".to_owned(),
                format: bad_fmt.to_owned(),
                url: "https://example.invalid/pack.wpk".to_owned(),
                size: 128,
                sha256: "a".repeat(64),
                signature: "pack.wpk.minisig".to_owned(),
            }],
        );
        let fmt_err = bad_fmt_manifest
            .validate()
            .expect_err("malformed format must fail");
        assert!(matches!(
            fmt_err,
            ManifestError::InvalidField {
                field: "format",
                ..
            }
        ));
        assert_eq!(fmt_err.code(), "manifest");
    }

    let multiline_next_key = format!(
        "untrusted comment: evil\n{}",
        include_str!("../../../tests/vectors/minisign-test.pub")
            .lines()
            .nth(1)
            .expect("key line")
    );
    let bad_next_key = ReleaseManifest::new(
        "2027.01.15-1",
        "0.1.0",
        vec![ManifestPack {
            name: "lexicon-gem-pro".to_owned(),
            kind: "lexicon".to_owned(),
            language: "gem-pro".to_owned(),
            format: "1.0".to_owned(),
            url: "https://example.invalid/pack.wpk".to_owned(),
            size: 128,
            sha256: "a".repeat(64),
            signature: "pack.wpk.minisig".to_owned(),
        }],
    )
    .with_next_key(Some(multiline_next_key));
    let next_err = bad_next_key
        .validate()
        .expect_err("multiline next_key must fail");
    assert!(matches!(next_err, ManifestError::InvalidPublicKey(_)));
    assert_eq!(next_err.code(), "manifest");
}

#[test]
fn sdk_compatibility_supports_prerelease_and_build_metadata() {
    let manifest = ReleaseManifest::new("2027.01.15-1", "0.1.0", Vec::new());
    manifest
        .check_sdk_compatibility("0.1.0-alpha.1")
        .expect("0.1.0-alpha.1 accepted");
    manifest
        .check_sdk_compatibility("0.1.0+build.7")
        .expect("0.1.0+build.7 accepted");

    let older = manifest
        .check_sdk_compatibility("0.0.9-alpha.1")
        .expect_err("0.0.9-alpha.1 rejected");
    assert!(matches!(older, ManifestError::IncompatibleSdk { .. }));
    assert_eq!(older.code(), "incompatible");
}
