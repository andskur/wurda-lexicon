# wurda-lexicon

Lexicon binary pack format, pure-Rust reader (`wurda-lexicon`), and dataset builder (`wurda-lexicon-builder`) for the [Wurda](https://github.com/andskur/wurda) project. It stores dictionary entries, generated inflected forms, etymologies, and FST search indexes in signed `WURDAPK\0` (`.wpk`) packs so apps and the CLI can query them offline without filesystem I/O, network calls, clocks, randomness, or `unsafe` code.

## Example

```rust
use wurda_lexicon::{Pack, SearchQuery};

let pack = Pack::open(pack_bytes)?;
let results = pack.search(&SearchQuery::new("sword"))?;
println!("{} -> {}", results.hits[0].entry.id, results.hits[0].entry.lemma);
// Output (fixture): gem-pro/swerda-1 -> swerdą
```

## Status and Licence

Status: v0.1, pre-release (`WURDAPK\0` format `2.0` reader and builder implemented with deduplicated tables, shared descendant DAG, and 32 KiB zstd block compression).

- **Code:** Licensed under the Mozilla Public License, version 2.0 (see [LICENSE](LICENSE)).
- **Wiktionary-derived test fixtures and vectors (`tests/vectors/`):** Licensed under the Creative Commons Attribution-ShareAlike 4.0 International Licence (`CC BY-SA 4.0`), attributed to English Wiktionary contributors via `kaikki.org` (Wiktextract). See [tests/vectors/fixture/ATTRIBUTION.md](tests/vectors/fixture/ATTRIBUTION.md) and [tests/vectors/fixture/LICENSE](tests/vectors/fixture/LICENSE).

## Workspace Crates

- **`crates/wurda-lexicon` (`wurda-lexicon`)**: Pure, I/O-free reader library targeting native platforms and `wasm32-unknown-unknown`. Opens `WURDAPK\0` format `2.0` byte slices using compact LEB128 varint records, a stride-32 string pool, a hash-consed shared descendant DAG, 32 KiB zstd block compression decoded with pure-Rust `ruzstd` and a bounded 64-block LRU cache (2 MiB max), `postcard` metadata, delta-encoded postings, `fst` indexes, per-section SHA-256 verification, and Ed25519 minisign manifest and pack verification.
- **`crates/wurda-lexicon-builder` (`wurda-lexicon-builder`)**: Native build pipeline (`wurda-lexicon-build`) covering SHA-256-verified `.jsonl.gz` to `.jsonl.zst` extraction, permanent ID assignment, curated YAML validation and application, form generation and runic spelling via `wurda-morphology` and `wurda-alphabet`, diff reports, `.sqlite.zst` and `.jsonl.zst` exports, and `.wpk` serialization.

## Building and Testing

Sibling repositories `wurda-alphabet` and `wurda-morphology` are expected beside this checkout (as configured in `Cargo.toml` and [.github/workflows/ci.yml](.github/workflows/ci.yml)):

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo check -p wurda-lexicon --target wasm32-unknown-unknown
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
```

## Documentation and Vectors

- Architecture and format specification: [docs/spec.md](docs/spec.md)
- Decision log: [docs/decisions.md](docs/decisions.md)
- Conformance and minisign test vectors: [tests/vectors/README.md](tests/vectors/README.md)
- Umbrella CLI and workspace documentation: [github.com/andskur/wurda](https://github.com/andskur/wurda)
