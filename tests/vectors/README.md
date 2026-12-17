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
