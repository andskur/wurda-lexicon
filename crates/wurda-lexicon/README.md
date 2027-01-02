# wurda-lexicon

Pure-Rust reader and binary pack format (`WURDAPK\0` format `2.0`) for [Wurda](https://github.com/wurdanet/wurda) lexicon packs.

It opens memory buffers with no filesystem I/O, network access, clocks, randomness, or `unsafe` code, and targets both native platforms and `wasm32-unknown-unknown`. Features include:

- Compact LEB128 varint records, stride-32 string and etymology node tables, and a hash-consed shared descendant DAG.
- 32 KiB zstd block-compressed sections decoded with pure-Rust `ruzstd` and a bounded 64-block LRU cache (2 MiB max per `Pack`).
- `fst` indexes for entry ID, folded lemma, inflected form, gloss word, and rune-key lookups.
- Per-section SHA-256 verification and Ed25519 minisign manifest/pack verification.

## Example

```rust
use wurda_lexicon::{Pack, SearchQuery};

let pack = Pack::open(pack_bytes)?;
let results = pack.search(&SearchQuery::new("sword"))?;
println!("{} -> {}", results.hits[0].entry.id, results.hits[0].entry.lemma);
```

## Documentation and Licence

- Repository: https://github.com/wurdanet/wurda-lexicon
- Format specification: https://github.com/wurdanet/wurda-lexicon/blob/main/docs/spec.md
- Decision log: https://github.com/wurdanet/wurda-lexicon/blob/main/docs/decisions.md
- Licence: Mozilla Public License, version 2.0 (`MPL-2.0`).
