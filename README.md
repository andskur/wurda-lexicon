# wurda-lexicon

Lexicon binary pack format, pure-Rust reader (`wurda-lexicon`), and dataset builder (`wurda-lexicon-builder`) for [Wurda](https://github.com/andskur/wurda).

## Workspace Crates

The workspace enforces `#![forbid(unsafe_code)]` and `#![warn(missing_docs)]` across both crates and separates the runtime reader from the authoring and build pipeline:

- **`crates/wurda-lexicon` (`wurda-lexicon`):** Pure, I/O-free reader library targeting both native platforms and `wasm32-unknown-unknown`. Contains zero filesystem I/O, networking, system clock calls, or randomness. Opens `&[u8]` slices (`Arc<[u8]>`) of `WURDAPK\0` (`.wpk` format `1.0`) packs using `rkyv` archived records (`bytecheck` validated without `unsafe`), `postcard` metadata, LEB128 varint postings, `fst` indexes (`FST_ID`, `FST_LEMMA`, `FST_FORM`, `FST_GLOSS`, `FST_RUNEKEY`), per-section SHA-256 verification (`Pack::verify_bytes` and `Pack::verify`), and Ed25519 minisign manifest/pack verification (`VerifiedManifest`, `ReleasePublicKey`).
- **`crates/wurda-lexicon-builder` (`wurda-lexicon-builder`):** Native build pipeline (`extract`, `import`, `ids`, `curated`, `build`, `export`, `report`, `pack_writer`, and the `wurda-lexicon-build` binary). Handles SHA-256-verified Kaikki/Wiktionary `.jsonl.gz` to `.jsonl.zst` extraction, deterministic entry ID mapping (`IdMap`), curated YAML validation and application (`BuildMode::Preview` and `Release`), inflected paradigm generation and runic spelling via `wurda-morphology` and `wurda-alphabet`, diff reporting, `.sqlite.zst` and `.jsonl.zst` exports, and `.wpk` serialization (`PackWriter`). Test-only raw-seed minisign helpers sit behind the non-default `test-signing` feature flag.

## Reader Overview

Public entry points are re-exported from `crates/wurda-lexicon/src/lib.rs`:

1. Verify a signed `manifest.json` and `.wpk` pack before opening untrusted bytes:
   - Parse the trusted release public key with `ReleasePublicKey::parse`.
   - Verify and parse the manifest with `VerifiedManifest::verify_and_parse(manifest_bytes, signature_str, &public_key, current_sdk)`.
   - Verify the pack SHA-256 digest, size, format major version, minisign signature, section SHA-256 digests, and `META` compatibility with `verified_manifest.verify_pack(pack_name, pack_bytes, pack_signature)` to obtain a verified `Pack` (or call `Pack::verify_bytes` before `Pack::open` when opening locally verified bytes).
2. Query entries, forms, indexes, search, and etymology on `Pack`:
   - `pack.lookup(id)` and `pack.entry(id)` resolve stable IDs and follow redirects with cycle and depth bounds (`Pack::resolve` returns `Resolution`).
   - `pack.by_lemma(lemma)`, `pack.by_form(form)`, `pack.by_rune_key(key)`, and `pack.name_elements(position)` query exact folded lemmas, inflected forms, Elder Futhark rune keys, and name elements (`FormHit` / `EntryRef`).
   - `pack.search(&SearchQuery::new(query))` performs deterministic, integer-scored search across `SearchMode::Auto`, `SearchMode::Headword`, and `SearchMode::Gloss`, ignoring leading `*` and diacritics (`fold_term`) and supporting bounded typo tolerance (`1` or `2` edits on folded queries of `4+` characters).
   - `pack.walk_etymology(id, max_depth)` and `etymology_view.descendants_tree_bounded(max_nodes)` traverse linked etymologies, cognates, and nested descendant reflex trees with cycle detection and preserved source and review attribution (`Pack::resolve_source`, `Pack::resolve_review`).

## Build, Verification, and Conformance Checks

Sibling repositories `wurda-alphabet` and `wurda-morphology` are expected beside this checkout (as configured in root `Cargo.toml` and `.github/workflows/ci.yml`).

```sh
# Format and lint checks
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings

# Run tests with default features and with all features (including test-signing)
cargo test --workspace
cargo test --workspace --all-features

# Run conformance vector checks against tests/vectors/lexicon_conformance.json
cargo test -p wurda-lexicon-builder -p wurda-lexicon --test conformance_vectors --all-features

# Check wasm32 compatibility of the pure reader crate
cargo check -p wurda-lexicon --target wasm32-unknown-unknown

# Build workspace documentation with warnings denied
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
```

## Documentation and Vectors

- Architecture and format specification: [docs/spec.md](docs/spec.md)
- Decision log: [docs/decisions.md](docs/decisions.md)
- Conformance and minisign test vectors: [tests/vectors/README.md](tests/vectors/README.md)
- Umbrella CLI and workspace documentation: [github.com/andskur/wurda](https://github.com/andskur/wurda)

## Licensing

- **Code:** Licensed under the Mozilla Public License, version 2.0 (see [LICENSE](LICENSE)).
- **Wiktionary-derived test fixtures and vectors (`tests/vectors/`):** The `10` verbatim Proto-Germanic extract records in `tests/vectors/fixture/gem-pro-sample.jsonl` and the Wiktionary-derived content embedded in `tests/vectors/lexicon_conformance.json` (glosses, `etymology_text`, descendants, and forms) are adapted under the Creative Commons Attribution-ShareAlike 4.0 International Licence (`CC BY-SA 4.0`), attributed to English Wiktionary contributors via `kaikki.org` (Wiktextract). See [tests/vectors/fixture/ATTRIBUTION.md](tests/vectors/fixture/ATTRIBUTION.md) and [tests/vectors/fixture/LICENSE](tests/vectors/fixture/LICENSE).
