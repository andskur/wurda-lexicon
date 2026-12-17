//! Integration tests for signed release manifests and Ed25519 minisign verification.

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use wurda_lexicon::{
    DataVersion, MANIFEST_FORMAT_VERSION, MAX_MANIFEST_BYTES, MAX_SIGNATURE_BYTES, ManifestError,
    ReleaseManifest, ReleasePublicKey, VerifiedManifest,
};
use wurda_lexicon_builder::{
    EntryInput, GlossInput, MinisignKeyPair, PackInput, PackMetaInput, PackWriter, ReviewInput,
    SenseInput, SourceInput, build_manifest_pack, sign_manifest,
};

fn ephemeral_test_keypair() -> MinisignKeyPair {
    let mut seed = [0u8; 32];
    let mut key_id = [0u8; 8];
    getrandom::fill(&mut seed).expect("os rng for ephemeral throwaway seed");
    getrandom::fill(&mut key_id).expect("os rng for ephemeral throwaway key id");
    MinisignKeyPair::from_seed(seed, key_id)
}

fn sample_pack_bytes_for(data_version: &str, language: &str) -> Vec<u8> {
    let source = SourceInput::Wiktionary {
        page: "Reconstruction:Proto-Germanic/swerdą".to_owned(),
        url: "https://en.wiktionary.org/wiki/Reconstruction:Proto-Germanic/swerd%C4%85".to_owned(),
        dump_date: "2026-10-01".to_owned(),
    };
    let review = ReviewInput {
        status: wurda_lexicon::ReviewStatus::Imported,
        by: None,
        date: None,
    };
    PackWriter::write(&PackInput {
        meta: PackMetaInput {
            data_version: data_version.to_owned(),
            languages: vec![language.to_owned()],
            sources: vec![wurda_lexicon::PackSource {
                id: "enwiktionary-2026-10-01".to_owned(),
                name: "English Wiktionary".to_owned(),
                licence: "CC BY-SA 4.0".to_owned(),
                url: "https://en.wiktionary.org".to_owned(),
                attribution: "Wiktionary contributors".to_owned(),
            }],
            licence: "CC BY-SA 4.0".to_owned(),
            attribution: "Wiktionary contributors".to_owned(),
            builder_version: "0.1.0".to_owned(),
            alphabet_rule_pack: None,
            morphology_table_pack: None,
            orthography_majors: BTreeMap::new(),
        },
        entries: vec![EntryInput {
            id: "gem-pro/swerda-1".to_owned(),
            lang: language.to_owned(),
            lemma: "swerdą".to_owned(),
            pos: wurda_lexicon::Pos::Noun,
            affix: None,
            gender: None,
            class: None,
            stems: None,
            overrides: Vec::new(),
            senses: vec![SenseInput {
                id: "s1".to_owned(),
                glosses: vec![GlossInput {
                    lang: "en".to_owned(),
                    text: "sword".to_owned(),
                    source: source.clone(),
                    review: review.clone(),
                }],
                tags: Vec::new(),
            }],
            name: None,
            wiktionary_forms: Vec::new(),
            rune_keys: Vec::new(),
            sources: vec![source],
            review,
            forms: Vec::new(),
            etymology: Default::default(),
        }],
        redirects: Vec::new(),
    })
    .expect("pack write")
}

fn sample_pack_bytes() -> Vec<u8> {
    sample_pack_bytes_for("2027.01.15-1", "gem-pro")
}

#[test]
fn signed_manifest_and_pack_verify_round_trip_and_determinism() {
    let keypair = ephemeral_test_keypair();
    let pub_key_single = ReleasePublicKey::parse(&keypair.public_key_base64()).expect("single pub");
    let pub_file = keypair
        .public_key_file_string("wurda-test-key-do-not-trust")
        .expect("pub file");
    let pub_key_file = ReleasePublicKey::parse(&pub_file).expect("two-line pub");
    assert_eq!(pub_key_single, pub_key_file);

    let pack_bytes = sample_pack_bytes();
    let pack_sig = keypair
        .sign_bytes(
            &pack_bytes,
            "wurda-test-key-do-not-trust",
            "timestamp:2027-01-15\tfile:wurda-lexicon-gem-pro-2027.01.15-1.wpk",
        )
        .expect("sign pack");

    let pack_entry = build_manifest_pack(
        "lexicon-gem-pro",
        "gem-pro",
        "https://github.com/andskur/wurda-lexicon-data/releases/download/2027.01.15-1/wurda-lexicon-gem-pro-2027.01.15-1.wpk",
        &pack_bytes,
        "wurda-lexicon-gem-pro-2027.01.15-1.wpk.minisig",
    );
    let manifest = ReleaseManifest::new("2027.01.15-1", "0.1.0", vec![pack_entry]);

    let (manifest_bytes, manifest_sig) = sign_manifest(
        &manifest,
        &keypair,
        "wurda-test-key-do-not-trust",
        "timestamp:2027-01-15\tfile:manifest.json",
    )
    .expect("sign manifest");

    // Signing and serialization must be completely deterministic.
    let (manifest_bytes_2, manifest_sig_2) = sign_manifest(
        &manifest,
        &keypair,
        "wurda-test-key-do-not-trust",
        "timestamp:2027-01-15\tfile:manifest.json",
    )
    .expect("sign manifest again");
    assert_eq!(manifest_bytes, manifest_bytes_2);
    assert_eq!(manifest_sig, manifest_sig_2);

    // Pre-release current_sdk ("0.1.0-alpha.1") is accepted against min_sdk "0.1.0".
    let verified = VerifiedManifest::verify_and_parse(
        &manifest_bytes,
        &manifest_sig,
        &pub_key_file,
        "0.1.0-alpha.1",
    )
    .expect("verify manifest");
    assert_eq!(verified.manifest(), &manifest);
    assert_eq!(
        verified.manifest().schema_version(),
        MANIFEST_FORMAT_VERSION
    );
    assert_eq!(verified.verifying_key(), &pub_key_file);
    assert_eq!(
        verified.data_version(),
        DataVersion::parse("2027.01.15-1").expect("data_version")
    );
    assert_eq!(verified.next_key(), None);

    let pack = verified
        .verify_pack("lexicon-gem-pro", &pack_bytes, &pack_sig)
        .expect("verify pack");
    assert_eq!(
        pack.entry("gem-pro/swerda-1").expect("swerda-1").lemma(),
        "swerdą"
    );
}

#[test]
fn rejects_single_byte_tampering_in_pack_manifest_or_signatures() {
    let keypair = ephemeral_test_keypair();
    let pub_key = keypair.release_public_key().expect("pub");

    let pack_bytes = sample_pack_bytes();
    let pack_sig = keypair
        .sign_bytes(&pack_bytes, "wurda-test-key-do-not-trust", "file:pack.wpk")
        .expect("sign pack");

    let manifest = ReleaseManifest::new(
        "2027.01.15-1",
        "0.1.0",
        vec![build_manifest_pack(
            "lexicon-gem-pro",
            "gem-pro",
            "https://example.invalid/pack.wpk",
            &pack_bytes,
            "pack.wpk.minisig",
        )],
    );
    let (manifest_bytes, manifest_sig) = sign_manifest(
        &manifest,
        &keypair,
        "wurda-test-key-do-not-trust",
        "file:manifest.json",
    )
    .expect("sign manifest");
    let verified =
        VerifiedManifest::verify_and_parse(&manifest_bytes, &manifest_sig, &pub_key, "0.1.0")
            .expect("verify manifest");

    // 1. Flip 1 byte in pack_bytes -> Sha256Mismatch ("pack_hash").
    let mut bad_pack = pack_bytes.clone();
    let last = bad_pack.len() - 1;
    bad_pack[last] ^= 0x01;
    let err = verified
        .verify_pack("lexicon-gem-pro", &bad_pack, &pack_sig)
        .expect_err("flipped byte in pack must fail");
    assert!(matches!(err, ManifestError::Sha256Mismatch { .. }));
    assert_eq!(err.code(), "pack_hash");

    // Even if manifest sha256 matched the tampered pack, signature verification still fails ("signature").
    let mut rehashed_manifest = manifest;
    rehashed_manifest.packs[0] = build_manifest_pack(
        "lexicon-gem-pro",
        "gem-pro",
        "https://example.invalid/pack.wpk",
        &bad_pack,
        "pack.wpk.minisig",
    );
    let (rehashed_bytes, rehashed_sig) = sign_manifest(
        &rehashed_manifest,
        &keypair,
        "wurda-test-key-do-not-trust",
        "file:manifest.json",
    )
    .expect("sign rehashed manifest");
    let verified_rehashed =
        VerifiedManifest::verify_and_parse(&rehashed_bytes, &rehashed_sig, &pub_key, "0.1.0")
            .expect("verify rehashed manifest");
    let sig_err = verified_rehashed
        .verify_pack("lexicon-gem-pro", &bad_pack, &pack_sig)
        .expect_err("signature must catch tampered pack even if sha256 recomputed");
    assert!(matches!(
        sig_err,
        ManifestError::SignatureVerificationFailed
    ));
    assert_eq!(sig_err.code(), "signature");

    // 2. Pack size mismatch -> SizeMismatch ("pack_hash").
    let mut truncated_pack = pack_bytes;
    truncated_pack.pop();
    let size_err = verified
        .verify_pack("lexicon-gem-pro", &truncated_pack, &pack_sig)
        .expect_err("truncated pack must fail");
    assert!(matches!(size_err, ManifestError::SizeMismatch { .. }));
    assert_eq!(size_err.code(), "pack_hash");

    // Missing pack name -> PackNotFound ("manifest").
    let missing_err = verified
        .verify_pack("missing-pack", &truncated_pack, &pack_sig)
        .expect_err("missing pack must fail");
    assert!(matches!(missing_err, ManifestError::PackNotFound(_)));
    assert_eq!(missing_err.code(), "manifest");

    // 3. Flip 1 byte in manifest_bytes -> SignatureVerificationFailed ("signature").
    let mut bad_manifest = manifest_bytes.clone();
    let pos = bad_manifest
        .iter()
        .position(|&b| b == b'7')
        .expect("digit in manifest");
    bad_manifest[pos] = b'8';
    let man_err =
        VerifiedManifest::verify_and_parse(&bad_manifest, &manifest_sig, &pub_key, "0.1.0")
            .expect_err("tampered manifest must fail");
    assert!(matches!(
        man_err,
        ManifestError::SignatureVerificationFailed
    ));
    assert_eq!(man_err.code(), "signature");

    // 4. Tamper with trusted comment in manifest_sig -> SignatureVerificationFailed (global sig).
    let tampered_comment_sig = manifest_sig.replace("file:manifest.json", "file:evil.json");
    assert!(matches!(
        VerifiedManifest::verify_and_parse(
            &manifest_bytes,
            &tampered_comment_sig,
            &pub_key,
            "0.1.0"
        ),
        Err(ManifestError::SignatureVerificationFailed)
    ));

    // 5. Corrupt signature line 2 byte -> SignatureVerificationFailed.
    let mut lines: Vec<String> = manifest_sig.lines().map(ToOwned::to_owned).collect();
    let mut raw_sig = STANDARD.decode(&lines[1]).expect("b64");
    raw_sig[20] ^= 0xFF;
    lines[1] = STANDARD.encode(raw_sig);
    let flipped_sig = format!("{}\n", lines.join("\n"));
    assert!(matches!(
        VerifiedManifest::verify_and_parse(&manifest_bytes, &flipped_sig, &pub_key, "0.1.0"),
        Err(ManifestError::SignatureVerificationFailed)
    ));
}

#[test]
fn rejects_wrong_key_wrong_key_id_non_ed25519_legacy_and_incompatible_versions() {
    let key1 = ephemeral_test_keypair();
    let mut wrong_seed = [0u8; 32];
    getrandom::fill(&mut wrong_seed).expect("os rng");
    let wrong_id_key = ephemeral_test_keypair();
    let same_id_wrong_secret = MinisignKeyPair::from_seed(wrong_seed, key1.key_id());

    let pack_bytes = sample_pack_bytes();
    let pack_sig = key1
        .sign_bytes(&pack_bytes, "wurda-test-key-do-not-trust", "file:pack.wpk")
        .expect("sign pack");

    let manifest = ReleaseManifest::new(
        "2027.01.15-1",
        "0.2.0",
        vec![build_manifest_pack(
            "lexicon-gem-pro",
            "gem-pro",
            "https://example.invalid/pack.wpk",
            &pack_bytes,
            "pack.wpk.minisig",
        )],
    );
    let (manifest_bytes, manifest_sig) = sign_manifest(
        &manifest,
        &key1,
        "wurda-test-key-do-not-trust",
        "file:manifest.json",
    )
    .expect("sign manifest");

    // Wrong key ID -> UnexpectedKeyId ("signature").
    let wrong_id_err = VerifiedManifest::verify_and_parse(
        &manifest_bytes,
        &manifest_sig,
        &wrong_id_key.release_public_key().expect("pub"),
        "0.2.0",
    )
    .expect_err("wrong key id");
    assert!(matches!(wrong_id_err, ManifestError::UnexpectedKeyId));
    assert_eq!(wrong_id_err.code(), "signature");

    // Same key ID, different secret -> SignatureVerificationFailed ("signature").
    assert!(matches!(
        VerifiedManifest::verify_and_parse(
            &manifest_bytes,
            &manifest_sig,
            &same_id_wrong_secret.release_public_key().expect("pub"),
            "0.2.0"
        ),
        Err(ManifestError::SignatureVerificationFailed)
    ));

    // Incompatible min_sdk ("0.1.0-alpha.1" < "0.2.0") -> IncompatibleSdk ("incompatible").
    let pub1 = key1.release_public_key().expect("pub1");
    let sdk_err =
        VerifiedManifest::verify_and_parse(&manifest_bytes, &manifest_sig, &pub1, "0.1.0-alpha.1")
            .expect_err("older SDK must fail");
    assert!(matches!(sdk_err, ManifestError::IncompatibleSdk { .. }));
    assert_eq!(sdk_err.code(), "incompatible");

    // Future manifest_format (2) WITH unknown future fields -> UnsupportedSchemaVersion ("incompatible").
    let future_schema_bytes =
        br#"{"manifest_format":2,"future_field":{"nested":true},"data_version":"2028.01.01-1"}"#;
    let future_schema_sig = key1
        .sign_bytes(future_schema_bytes, "wurda-test-key-do-not-trust", "v2")
        .expect("sign");
    let schema_err =
        VerifiedManifest::verify_and_parse(future_schema_bytes, &future_schema_sig, &pub1, "0.2.0")
            .expect_err("unsupported schema version must fail");
    assert!(matches!(
        schema_err,
        ManifestError::UnsupportedSchemaVersion {
            found: 2,
            supported: 1
        }
    ));
    assert_eq!(schema_err.code(), "incompatible");

    // Unknown field on v1 rejected (`deny_unknown_fields`) -> Json ("manifest").
    let extra_json =
        br#"{"manifest_format":1,"data_version":"2027.01.15-1","min_sdk":"0.1.0","packs":[],"extra":1}"#;
    let extra_sig = key1
        .sign_bytes(extra_json, "wurda-test-key-do-not-trust", "extra")
        .expect("sign extra");
    let json_err = VerifiedManifest::verify_and_parse(extra_json, &extra_sig, &pub1, "0.2.0")
        .expect_err("unknown field on v1 must fail");
    assert!(matches!(json_err, ManifestError::Json(_)));
    assert_eq!(json_err.code(), "manifest");

    // Mixed-major manifest ("1.0" + "2.0") parses cleanly, selects supported v1 pack,
    // and rejects `verify_pack` on the v2 pack with UnsupportedPackFormat ("pack_major").
    let mut mixed = ReleaseManifest::new(
        "2027.01.15-1",
        "0.2.0",
        vec![
            build_manifest_pack(
                "lexicon-gem-pro",
                "gem-pro",
                "https://example.invalid/pack-v1.wpk",
                &pack_bytes,
                "pack-v1.wpk.minisig",
            ),
            build_manifest_pack(
                "lexicon-gem-pro-v2",
                "gem-pro",
                "https://example.invalid/pack-v2.wpk",
                &pack_bytes,
                "pack-v2.wpk.minisig",
            ),
        ],
    );
    mixed.packs[1].format = "2.0".to_owned();
    let (mixed_json, mixed_sig) =
        sign_manifest(&mixed, &key1, "wurda-test-key-do-not-trust", "mixed").expect("sign mixed");
    let verified_mixed =
        VerifiedManifest::verify_and_parse(&mixed_json, &mixed_sig, &pub1, "0.2.0")
            .expect("mixed-major manifest must parse cleanly");
    let supported: Vec<&str> = verified_mixed
        .supported_packs()
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(supported, vec!["lexicon-gem-pro"]);
    verified_mixed
        .verify_pack("lexicon-gem-pro", &pack_bytes, &pack_sig)
        .expect("supported 1.0 pack inside mixed-major manifest verifies");
    let fmt_err = verified_mixed
        .verify_pack("lexicon-gem-pro-v2", &pack_bytes, &pack_sig)
        .expect_err("unsupported pack major must fail on verify_pack");
    assert!(matches!(
        fmt_err,
        ManifestError::UnsupportedPackFormat { .. }
    ));
    assert_eq!(fmt_err.code(), "pack_major");

    // Malformed pack format ("abc") fails manifest validation with InvalidField ("manifest").
    let mut malformed_fmt = manifest;
    malformed_fmt.packs[0].format = "abc".to_owned();
    let malformed_json = serde_json::to_vec(&malformed_fmt).expect("json");
    let malformed_sig = key1
        .sign_bytes(&malformed_json, "wurda-test-key-do-not-trust", "badfmt")
        .expect("sign");
    let malformed_err =
        VerifiedManifest::verify_and_parse(&malformed_json, &malformed_sig, &pub1, "0.2.0")
            .expect_err("malformed pack format must fail");
    assert!(matches!(
        malformed_err,
        ManifestError::InvalidField {
            field: "format",
            ..
        }
    ));
    assert_eq!(malformed_err.code(), "manifest");

    // Unsupported non-Ed25519 key prefix rejected.
    let slh_fake_b64 = STANDARD.encode([b'S', b'L', 1, 2, 3, 4, 5, 6, 7, 8]);
    assert!(matches!(
        ReleasePublicKey::parse(&slh_fake_b64),
        Err(ManifestError::InvalidPublicKey(_))
    ));

    // Legacy unhashed `Ed` signature rejected.
    let mut sig_lines: Vec<String> = pack_sig.lines().map(ToOwned::to_owned).collect();
    let mut bin1 = STANDARD.decode(&sig_lines[1]).expect("b64");
    bin1[1] = b'd'; // flip `ED` -> `Ed` (legacy)
    sig_lines[1] = STANDARD.encode(bin1);
    let legacy_sig = format!("{}\n", sig_lines.join("\n"));
    assert!(matches!(
        pub1.verify_bytes(&pack_bytes, &legacy_sig),
        Err(ManifestError::UnsupportedSignatureAlgorithm)
    ));

    // Oversized manifest and signature limits.
    assert!(matches!(
        VerifiedManifest::verify_and_parse(
            &vec![b' '; MAX_MANIFEST_BYTES + 1],
            &manifest_sig,
            &pub1,
            "0.2.0"
        ),
        Err(ManifestError::TooLarge {
            kind: "manifest",
            ..
        })
    ));
    assert!(matches!(
        pub1.verify_bytes(&pack_bytes, &"a".repeat(MAX_SIGNATURE_BYTES + 1)),
        Err(ManifestError::TooLarge {
            kind: "signature",
            ..
        })
    ));
}

#[test]
fn rejects_pack_meta_data_version_and_language_mismatch() {
    let keypair = ephemeral_test_keypair();
    let pub_key = keypair.release_public_key().expect("pub");

    // Pack declares wrong data_version in META.
    let wrong_ver_pack = sample_pack_bytes_for("2027.01.14-1", "gem-pro");
    let wrong_ver_sig = keypair
        .sign_bytes(&wrong_ver_pack, "wurda-test-key-do-not-trust", "pack")
        .expect("sign pack");
    let m1 = ReleaseManifest::new(
        "2027.01.15-1",
        "0.1.0",
        vec![build_manifest_pack(
            "lexicon-gem-pro",
            "gem-pro",
            "https://example.invalid/pack.wpk",
            &wrong_ver_pack,
            "pack.wpk.minisig",
        )],
    );
    let (m1_bytes, m1_sig) =
        sign_manifest(&m1, &keypair, "wurda-test-key-do-not-trust", "m1").expect("sign m1");
    let v1 = VerifiedManifest::verify_and_parse(&m1_bytes, &m1_sig, &pub_key, "0.1.0")
        .expect("verify m1");
    let ver_err = v1
        .verify_pack("lexicon-gem-pro", &wrong_ver_pack, &wrong_ver_sig)
        .expect_err("pack meta data_version mismatch must fail");
    assert!(matches!(ver_err, ManifestError::PackMetaMismatch { .. }));
    assert_eq!(ver_err.code(), "manifest");

    // Pack declares wrong language in META.
    let wrong_lang_pack = sample_pack_bytes_for("2027.01.15-1", "non");
    let wrong_lang_sig = keypair
        .sign_bytes(&wrong_lang_pack, "wurda-test-key-do-not-trust", "pack")
        .expect("sign pack");
    let m2 = ReleaseManifest::new(
        "2027.01.15-1",
        "0.1.0",
        vec![build_manifest_pack(
            "lexicon-gem-pro",
            "gem-pro",
            "https://example.invalid/pack.wpk",
            &wrong_lang_pack,
            "pack.wpk.minisig",
        )],
    );
    let (m2_bytes, m2_sig) =
        sign_manifest(&m2, &keypair, "wurda-test-key-do-not-trust", "m2").expect("sign m2");
    let v2 = VerifiedManifest::verify_and_parse(&m2_bytes, &m2_sig, &pub_key, "0.1.0")
        .expect("verify m2");
    let lang_err = v2
        .verify_pack("lexicon-gem-pro", &wrong_lang_pack, &wrong_lang_sig)
        .expect_err("pack meta language mismatch must fail");
    assert!(matches!(lang_err, ManifestError::PackMetaMismatch { .. }));
    assert_eq!(lang_err.code(), "manifest");
}

#[test]
fn supports_key_rotation_via_next_key_only_after_verification() {
    let key1 = ephemeral_test_keypair();
    let key2 = ephemeral_test_keypair();
    let pub1 = key1.release_public_key().expect("pub1");

    let pack_bytes = sample_pack_bytes();
    let pack_bytes_2 = sample_pack_bytes_for("2027.02.01-1", "gem-pro");
    let pack_sig_2 = key2
        .sign_bytes(&pack_bytes_2, "wurda-test-key-do-not-trust", "rotated")
        .expect("sign pack with key2");

    // Release 1 signed with key1 announces key2 via `next_key`.
    // Note: `ReleaseManifest` itself does not expose `next_key()` or `verify_pack()`,
    // so only `VerifiedManifest` can yield `next_key`.
    let m1 = ReleaseManifest::new(
        "2027.01.15-1",
        "0.1.0",
        vec![build_manifest_pack(
            "lexicon-gem-pro",
            "gem-pro",
            "https://example.invalid/r1.wpk",
            &pack_bytes,
            "r1.wpk.minisig",
        )],
    )
    .with_next_key(Some(key2.public_key_base64()));
    let (m1_bytes, m1_sig) =
        sign_manifest(&m1, &key1, "wurda-test-key-do-not-trust", "r1").expect("sign m1");
    let verified_m1 =
        VerifiedManifest::verify_and_parse(&m1_bytes, &m1_sig, &pub1, "0.1.0").expect("verify m1");
    let rotated_pub = ReleasePublicKey::parse_single_line(
        verified_m1
            .next_key()
            .expect("next_key from VerifiedManifest"),
    )
    .expect("parse rotated next_key");

    // Release 2 signed with key2 verifies cleanly under rotated_pub.
    let m2 = ReleaseManifest::new(
        "2027.02.01-1",
        "0.1.0",
        vec![build_manifest_pack(
            "lexicon-gem-pro",
            "gem-pro",
            "https://example.invalid/r2.wpk",
            &pack_bytes_2,
            "r2.wpk.minisig",
        )],
    );
    assert!(verified_m1.data_version() < m2.parsed_data_version().expect("v2"));
    let (m2_bytes, m2_sig) =
        sign_manifest(&m2, &key2, "wurda-test-key-do-not-trust", "r2").expect("sign m2");
    let verified_m2 = VerifiedManifest::verify_and_parse(&m2_bytes, &m2_sig, &rotated_pub, "0.1.0")
        .expect("verify m2 under rotated key");
    let pack = verified_m2
        .verify_pack("lexicon-gem-pro", &pack_bytes_2, &pack_sig_2)
        .expect("verify pack under rotated key");
    assert_eq!(pack.entry_count(), 1);
}
