//! Integration tests for signed release manifests and Ed25519 minisign verification.

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use wurda_lexicon::{
    MANIFEST_FORMAT_VERSION, MAX_MANIFEST_BYTES, MAX_SIGNATURE_BYTES, ManifestError,
    ReleaseManifest, ReleasePublicKey,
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

fn sample_pack_bytes() -> Vec<u8> {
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
            data_version: "2027.01.15-1".to_owned(),
            languages: vec!["gem-pro".to_owned()],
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
            lang: "gem-pro".to_owned(),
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
    let manifest = ReleaseManifest {
        manifest_format: MANIFEST_FORMAT_VERSION,
        data_version: "2027.01.15-1".to_owned(),
        min_sdk: "0.1.0".to_owned(),
        packs: vec![pack_entry],
        next_key: None,
    };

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

    let verified_manifest =
        ReleaseManifest::verify_and_parse(&manifest_bytes, &manifest_sig, &pub_key_file, "0.1.0")
            .expect("verify manifest");
    assert_eq!(verified_manifest, manifest);
    assert_eq!(verified_manifest.schema_version(), 1);

    let pack = verified_manifest
        .verify_pack("lexicon-gem-pro", &pack_bytes, &pack_sig, &pub_key_file)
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

    let manifest = ReleaseManifest {
        manifest_format: MANIFEST_FORMAT_VERSION,
        data_version: "2027.01.15-1".to_owned(),
        min_sdk: "0.1.0".to_owned(),
        packs: vec![build_manifest_pack(
            "lexicon-gem-pro",
            "gem-pro",
            "https://example.invalid/pack.wpk",
            &pack_bytes,
            "pack.wpk.minisig",
        )],
        next_key: None,
    };
    let (manifest_bytes, manifest_sig) = sign_manifest(
        &manifest,
        &keypair,
        "wurda-test-key-do-not-trust",
        "file:manifest.json",
    )
    .expect("sign manifest");

    // 1. Flip 1 byte in pack_bytes -> Sha256Mismatch ("pack_hash").
    let mut bad_pack = pack_bytes.clone();
    let last = bad_pack.len() - 1;
    bad_pack[last] ^= 0x01;
    let err = manifest
        .verify_pack("lexicon-gem-pro", &bad_pack, &pack_sig, &pub_key)
        .expect_err("flipped byte in pack must fail");
    assert!(matches!(err, ManifestError::Sha256Mismatch { .. }));
    assert_eq!(err.code(), "pack_hash");

    // Even if manifest sha256 matched the tampered pack, signature verification still fails.
    let mut rehashed_manifest = manifest.clone();
    rehashed_manifest.packs[0] = build_manifest_pack(
        "lexicon-gem-pro",
        "gem-pro",
        "https://example.invalid/pack.wpk",
        &bad_pack,
        "pack.wpk.minisig",
    );
    let sig_err = rehashed_manifest
        .verify_pack("lexicon-gem-pro", &bad_pack, &pack_sig, &pub_key)
        .expect_err("signature must catch tampered pack even if sha256 recomputed");
    assert!(matches!(
        sig_err,
        ManifestError::SignatureVerificationFailed
    ));
    assert_eq!(sig_err.code(), "signature_invalid");

    // 2. Pack size mismatch.
    let mut truncated_pack = pack_bytes;
    truncated_pack.pop();
    let size_err = manifest
        .verify_pack("lexicon-gem-pro", &truncated_pack, &pack_sig, &pub_key)
        .expect_err("truncated pack must fail");
    assert!(matches!(size_err, ManifestError::SizeMismatch { .. }));

    // 3. Flip 1 byte in manifest_bytes -> SignatureVerificationFailed.
    let mut bad_manifest = manifest_bytes.clone();
    let pos = bad_manifest
        .iter()
        .position(|&b| b == b'7')
        .expect("digit in manifest");
    bad_manifest[pos] = b'8';
    let man_err =
        ReleaseManifest::verify_and_parse(&bad_manifest, &manifest_sig, &pub_key, "0.1.0")
            .expect_err("tampered manifest must fail");
    assert!(matches!(
        man_err,
        ManifestError::SignatureVerificationFailed
    ));

    // 4. Tamper with trusted comment in manifest_sig -> SignatureVerificationFailed (global sig).
    let tampered_comment_sig = manifest_sig.replace("file:manifest.json", "file:evil.json");
    assert!(matches!(
        ReleaseManifest::verify_and_parse(
            &manifest_bytes,
            &tampered_comment_sig,
            &pub_key,
            "0.1.0"
        ),
        Err(ManifestError::SignatureVerificationFailed)
    ));

    // 5. Corrupt signature line 2 byte -> SignatureVerificationFailed or InvalidSignatureEncoding.
    let mut lines: Vec<String> = manifest_sig.lines().map(ToOwned::to_owned).collect();
    let mut raw_sig = STANDARD.decode(&lines[1]).expect("b64");
    raw_sig[20] ^= 0xFF;
    lines[1] = STANDARD.encode(raw_sig);
    let flipped_sig = format!("{}\n", lines.join("\n"));
    assert!(matches!(
        ReleaseManifest::verify_and_parse(&manifest_bytes, &flipped_sig, &pub_key, "0.1.0"),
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

    let manifest = ReleaseManifest {
        manifest_format: MANIFEST_FORMAT_VERSION,
        data_version: "2027.01.15-1".to_owned(),
        min_sdk: "0.2.0".to_owned(),
        packs: vec![build_manifest_pack(
            "lexicon-gem-pro",
            "gem-pro",
            "https://example.invalid/pack.wpk",
            &pack_bytes,
            "pack.wpk.minisig",
        )],
        next_key: None,
    };
    let (manifest_bytes, manifest_sig) = sign_manifest(
        &manifest,
        &key1,
        "wurda-test-key-do-not-trust",
        "file:manifest.json",
    )
    .expect("sign manifest");

    // Wrong key ID -> UnexpectedKeyId
    assert!(matches!(
        ReleaseManifest::verify_and_parse(
            &manifest_bytes,
            &manifest_sig,
            &wrong_id_key.release_public_key().expect("pub"),
            "0.2.0"
        ),
        Err(ManifestError::UnexpectedKeyId)
    ));

    // Same key ID, different secret -> SignatureVerificationFailed
    assert!(matches!(
        ReleaseManifest::verify_and_parse(
            &manifest_bytes,
            &manifest_sig,
            &same_id_wrong_secret.release_public_key().expect("pub"),
            "0.2.0"
        ),
        Err(ManifestError::SignatureVerificationFailed)
    ));

    // Incompatible min_sdk ("0.1.0" < "0.2.0")
    let pub1 = key1.release_public_key().expect("pub1");
    let sdk_err = ReleaseManifest::verify_and_parse(&manifest_bytes, &manifest_sig, &pub1, "0.1.0")
        .expect_err("older SDK must fail");
    assert!(matches!(sdk_err, ManifestError::IncompatibleSdk { .. }));
    assert_eq!(sdk_err.code(), "sdk_incompatible");

    // Unsupported manifest_format (2)
    let mut bad_schema = manifest.clone();
    bad_schema.manifest_format = 2;
    let bad_schema_bytes = serde_json::to_vec(&bad_schema).expect("json");
    let bad_schema_sig = key1
        .sign_bytes(&bad_schema_bytes, "wurda-test-key-do-not-trust", "v2")
        .expect("sign");
    let schema_err =
        ReleaseManifest::verify_and_parse(&bad_schema_bytes, &bad_schema_sig, &pub1, "0.2.0")
            .expect_err("unsupported schema version must fail");
    assert!(matches!(
        schema_err,
        ManifestError::UnsupportedSchemaVersion {
            found: 2,
            supported: 1
        }
    ));
    assert_eq!(schema_err.code(), "pack_major");

    // Unknown field rejected (`deny_unknown_fields`)
    let extra_json =
        br#"{"manifest_format":1,"data_version":"1","min_sdk":"0.1.0","packs":[],"extra":1}"#;
    assert!(matches!(
        ReleaseManifest::from_json_bytes(extra_json),
        Err(ManifestError::Json(_))
    ));

    // Unsupported non-Ed25519 key prefix rejected
    let slh_fake_b64 = STANDARD.encode([b'S', b'L', 1, 2, 3, 4, 5, 6, 7, 8]);
    assert!(matches!(
        ReleasePublicKey::parse(&slh_fake_b64),
        Err(ManifestError::InvalidPublicKey(_))
    ));

    // Legacy unhashed `Ed` signature rejected
    let mut sig_lines: Vec<String> = pack_sig.lines().map(ToOwned::to_owned).collect();
    let mut bin1 = STANDARD.decode(&sig_lines[1]).expect("b64");
    bin1[1] = b'd'; // flip `ED` -> `Ed` (legacy)
    sig_lines[1] = STANDARD.encode(bin1);
    let legacy_sig = format!("{}\n", sig_lines.join("\n"));
    assert!(matches!(
        pub1.verify_bytes(&pack_bytes, &legacy_sig),
        Err(ManifestError::UnsupportedSignatureAlgorithm)
    ));

    // Oversized manifest and signature limits
    assert!(matches!(
        ReleaseManifest::from_json_bytes(&vec![b' '; MAX_MANIFEST_BYTES + 1]),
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
fn supports_key_rotation_via_next_key() {
    let key1 = ephemeral_test_keypair();
    let key2 = ephemeral_test_keypair();
    let pub1 = key1.release_public_key().expect("pub1");

    let pack_bytes = sample_pack_bytes();
    let pack_sig_2 = key2
        .sign_bytes(&pack_bytes, "wurda-test-key-do-not-trust", "rotated")
        .expect("sign pack with key2");

    // Release 1 signed with key1 announces key2 via `next_key`.
    let m1 = ReleaseManifest {
        manifest_format: MANIFEST_FORMAT_VERSION,
        data_version: "2027.01.15-1".to_owned(),
        min_sdk: "0.1.0".to_owned(),
        packs: vec![build_manifest_pack(
            "lexicon-gem-pro",
            "gem-pro",
            "https://example.invalid/r1.wpk",
            &pack_bytes,
            "r1.wpk.minisig",
        )],
        next_key: Some(key2.public_key_base64()),
    };
    let (m1_bytes, m1_sig) =
        sign_manifest(&m1, &key1, "wurda-test-key-do-not-trust", "r1").expect("sign m1");
    let verified_m1 =
        ReleaseManifest::verify_and_parse(&m1_bytes, &m1_sig, &pub1, "0.1.0").expect("verify m1");
    let rotated_pub = ReleasePublicKey::parse(verified_m1.next_key.as_deref().expect("next_key"))
        .expect("parse rotated next_key");

    // Release 2 signed with key2 verifies cleanly under rotated_pub.
    let m2 = ReleaseManifest {
        manifest_format: MANIFEST_FORMAT_VERSION,
        data_version: "2027.02.01-1".to_owned(),
        min_sdk: "0.1.0".to_owned(),
        packs: vec![build_manifest_pack(
            "lexicon-gem-pro",
            "gem-pro",
            "https://example.invalid/r2.wpk",
            &pack_bytes,
            "r2.wpk.minisig",
        )],
        next_key: None,
    };
    let (m2_bytes, m2_sig) =
        sign_manifest(&m2, &key2, "wurda-test-key-do-not-trust", "r2").expect("sign m2");
    let verified_m2 = ReleaseManifest::verify_and_parse(&m2_bytes, &m2_sig, &rotated_pub, "0.1.0")
        .expect("verify m2 under rotated key");
    let pack = verified_m2
        .verify_pack("lexicon-gem-pro", &pack_bytes, &pack_sig_2, &rotated_pub)
        .expect("verify pack under rotated key");
    assert_eq!(pack.entry_count(), 1);
}
