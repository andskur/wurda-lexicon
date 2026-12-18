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

`lexicon_conformance.json` defines deterministic canonical JSON outputs across `wurda-lexicon` and `wurda-lexicon-builder`, verified byte-for-byte by `crates/wurda-lexicon/tests/conformance_vectors.rs` and `crates/wurda-lexicon-builder/tests/conformance_vectors.rs` (`#[serde(deny_unknown_fields)]`):

- **Real Proto-Germanic fixture (`fixture/gem-pro-sample.jsonl`):** `10` verbatim records from the pinned `2026-10-01` Wiktionary/Kaikki extract (CC BY-SA 4.0, see `fixture/LICENSE` and `fixture/ATTRIBUTION.md`), imported with `import_jsonl`, assigned deterministic IDs, equipped with attested Wiktionary forms and real `Alphabet::builtin()` Elder Futhark rune keys, and packed with `PackWriter`. The Wiktionary-derived content in `lexicon_conformance.json` (glosses, `etymology_text` including the `mēkijaz` paragraph, descendants, and forms) is adapted CC BY-SA 4.0 material under the same Wiktionary / Wiktextract attribution (see `fixture/ATTRIBUTION.md` and `fixture/LICENSE`).
- **Synthetic edge-case fixture (`test/synth-*`):** Clearly labeled synthetic entries (`synthetic-test-work`, `fixture-test-reviewer`) exercising multi-hop ID redirects, retired IDs, redirect cycles (`pack_archive`), etymology cycle detection, uncertain descendants, `name_elements` (`First` and `Second`), and `resolve`.
- **Covered contracts:** `fold_term`, `DataVersion` ordering/rejection, SDK compatibility, full entry/forms/etymology records with provenance and review attribution, `resolve`, `lookup`, `by_lemma`, `by_form`, `by_rune_key`, `name_elements`, full `SearchResults` (`Auto`, `Headword`, `Gloss`, prefix, inflected form, 1- and 2-typo tolerance, `< 4`-char no-typo boundary, plural stemming, filters, limits, `query_too_long`), full `walk_etymology` and `descendants_tree_bounded`, `minisign-test.*` vectors, and deterministic `VerifiedManifest::verify_and_parse` / `verify_pack` round-trip using a fixed throwaway test-only Ed25519 seed (`wurda-test-key-do-not-trust`).

## Running and Regenerating

- Run conformance checks (`--all-features` and default features):
  - `cargo test -p wurda-lexicon-builder -p wurda-lexicon --test conformance_vectors --all-features`
  - `cargo test -p wurda-lexicon-builder -p wurda-lexicon --test conformance_vectors`
- Regenerate `tests/vectors/lexicon_conformance.json` from deterministic engine outputs:
  - `cargo test -p wurda-lexicon-builder --test conformance_vectors --all-features -- --ignored regenerate_lexicon_conformance_vectors`
