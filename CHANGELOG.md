# Changelog

All notable changes to `wurda-lexicon` and `wurda-lexicon-builder` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Old Frisian (`ofs`): Wiktionary table reader `old-frisian` in `wurda-lexicon-builder`.
- `word_lists` in the language config: reviewed JSON Lines lists that join entries or add new ones.
- `wiktionary_spellings` in the language config, and optional pack format `2.4` section `SPELLINGS` (`21`) with `Pack::spellings`. Search finds a further spelling just below an exact headword.

### Changed

- Search ranks meanings in another language than English below English ones and names the language in the preview.
- `config.schema.json` covers all language settings that the builder reads.

## [0.3.0] - 2026-12-24

### Added

- Optional pack format `2.2` `DESCENDANT_ROMANS` section (`18`) in `wurda-lexicon` preserving Wiktionary's verbatim `roman` spelling for descendant terms when present, without runtime transliteration.
- `roman: Option<String>` carried through `wurda-lexicon-builder` import, curated schema/layer, pack writer, exports, diff reports, and conformance vectors.

### Changed

- `ResolvedDescendant` and `DescendantInput` gained `roman: Option<String>`, and `SectionKind` gained `DescendantRomans`. Existing pack format `2.0` and `2.1` readers continue to open `2.2` packs safely because section `18` is additive and `ETYM_NODES` is unchanged.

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
