# wurda-lexicon-builder

Native pack builder, importer, curated-layer applicator, diff reporter, and exporter for [Wurda](https://github.com/wurdanet/wurda) `WURDAPK\0` format `2.0` lexicon packs.

Provides both a library crate and the `wurda-lexicon-build` CLI binary for:

- SHA-256-verified `.jsonl.gz` to `.jsonl.zst` Wiktextract extraction and permanent ID mapping.
- Validating and applying curated YAML overlays against Draft 2020-12 JSON Schemas.
- Generating inflected paradigms via `wurda-morphology` and runic spellings via `wurda-alphabet`.
- Building deterministic format `2.0` `.wpk` packs (with the 5,000,000-byte release gate), `.sqlite.zst` and `.jsonl.zst` exports, diff reports, and release manifests.

## Documentation and Licence

- Repository: https://github.com/wurdanet/wurda-lexicon
- Format specification: https://github.com/wurdanet/wurda-lexicon/blob/main/docs/spec.md
- Decision log: https://github.com/wurdanet/wurda-lexicon/blob/main/docs/decisions.md
- Licence: Mozilla Public License, version 2.0 (`MPL-2.0`).
