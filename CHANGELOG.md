# Changelog

All notable changes to `wurda-lexicon` and `wurda-lexicon-builder` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.2.0] - 2026-12-21

### Added

- Optional pack format `2.1` `NAME_ELEMENTS` section (`17`) in `wurda-lexicon` with read APIs for dithematic name elements and inscription evidence.
- YAML builder, validator, and pack writer support for `name-elements.yaml` against `schemas/name-elements.schema.json` in `wurda-lexicon-builder`.

### Changed

- Updated `wurda-morphology` dependency to `0.2.0`.

## [0.1.0] - 2026-12-19

### Added

- Pack format `2.0` (`WURDAPK\0` `.wpk`) with block-compressed sections, hash-consed descendant trees, deduplicated string/source/review tables, varint records, delta-encoded postings, and FST search indexes.
- Pure-Rust offline pack reader (`wurda-lexicon`) without filesystem I/O, network calls, clocks, randomness, or `unsafe` code.
- Dataset builder, importer, validator, and exporter (`wurda-lexicon-builder`) supporting curated YAML overlays, deterministic duplicate-key disambiguation (`disambiguate_duplicate_keys`), `entry.move` lemma updates, lossless JSONL verification, SQLite/JSONL exports, and a `5,000,000`-byte full-pack size gate.
- `crates.io` workspace metadata and per-crate READMEs for release.
