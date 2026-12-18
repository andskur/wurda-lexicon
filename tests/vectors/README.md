# Minisign Test Vectors

These files verify `wurda-lexicon` compatibility with upstream `minisign` CLI signatures:

- `minisign-test.pub`
- `minisign-test-data.txt`
- `minisign-test-data.txt.minisig` (`ED` pre-hashed Ed25519 signature)
- `minisign-test-legacy.minisig` (`Ed` legacy unhashed signature, expected to be rejected)

## Provenance

- Upstream source: `minisign` / `minisign-verify` reference test vector (`minisign-verify` v0.3.2 `src/tests.rs`: `ED25519_PK`, `ED25519_PREHASHED_SIG`, `ED25519_LEGACY_SIG`, payload `test`).
- Public key ID: `E7620F1842B4E81F` (the corresponding private key belongs to the upstream minisign author and is not stored anywhere in Wurda).
- Untrusted comment header: rewritten to `wurda-test-key-do-not-trust` (untrusted comments are outside the signed data and are not cryptographically verified).
- Usage restriction: never trust this key outside automated tests.

# Lexicon Engine Conformance Vectors

`lexicon_conformance.json` defines deterministic expected outputs across `wurda-lexicon` and `wurda-lexicon-builder`, verified by `crates/wurda-lexicon/tests/conformance_vectors.rs` and `crates/wurda-lexicon-builder/tests/conformance_vectors.rs`:

- Term folding (`fold_term`: leading `*`, diacritics, `þ`, `ƕ`, `ǣ`, hyphens/subscripts)
- Deterministic `.wpk` fixture size (`7102` bytes) and SHA-256 checksum
- Entry inspection (`entry`), redirect/retired/cycle/not-found `lookup` outcomes and error codes
- Search (`Auto`, `Headword`, `Gloss`, prefix, inflected form, 1- and 2-typo tolerance, language filter, limit truncation, `query_too_long`)
- Etymology walk (`walk_etymology`, cognates, nested descendant tree, cycle detection, `descendants_tree_bounded`)
- Rune key reverse index (`by_rune_key`: `HitKind::Lemma` and `HitKind::Form`)
- Manifest validation, `DataVersion` ordering, SDK compatibility error codes, and `minisign-test.*` vector checks
