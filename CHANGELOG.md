# Changelog

All notable changes to `wurda-lexicon` and `wurda-lexicon-builder` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.9.0] - 2026-12-27

### Changed

- Updated `wurda-alphabet` dependency from `0.5.0` to `0.6.0` (breaking change in `wurda-lexicon-builder`'s `BuildReport::compute_diff` signature; `wurda-lexicon` reader behavior is unchanged).
- Embedded `wurda-alphabet` rule-pack version moves from `2026.12.12` to `2026.12.13`.

## [0.8.0] - 2026-12-27

### Added

- Old Frisian (`ofs`): Wiktionary table reader `old-frisian` in `wurda-lexicon-builder`. Inflected forms rank above meanings in a search.
- `word_lists` in the language config: reviewed JSON Lines lists that join entries or add new ones.
- `wiktionary_spellings` in the language config: the alternative forms of Wiktionary become search spellings.
- `EntryView::gloss_preview` for formatting an entry's first gloss preview, naming non-English languages.

### Changed

- Search ranks meanings in another language than English below English ones and names the language in the preview.
- In Old Frisian (`ofs`), newly built packs rank a further spelling just below an exact headword (`950` vs `1000`), and quoted ancestor meanings rank at `620` (first meaning) or `610` (later meaning). Other languages keep `1000` and `600`.
- `config.schema.json` covers all language settings that the builder reads (including `link_homographs` and `text.licence`).
- The conformance vector fixture SHA-256 and signatures updated only because the embedded `wurda-alphabet` rule-pack version moved from `2026.12.11` to `2026.12.12`.

## [0.7.0] - 2026-12-27

### Added

- Old English import: a table reader that works by cell position, `max_pack_bytes` per language and `default_rune_keys_only`.
- Clark Hall's dictionary (1916) as a second source for Old English, with `--clark-hall <PATH>`. Its spellings are aligned with Wiktionary's (`ċ`, `ġ`, `sċ`, `þ`), and its cross references become search spellings.

### Changed

- Inflected forms rank above meanings in a search for Old English (`ang`) too.
- `Pack::resolve_compound_forms` leaves out the participle prefix `ġe-` of the simple verb when the compound has another prefix.

## [0.6.0] - 2026-12-26

### Added

- Five-step English gloss ordering for Old Norse (`non`) and packs linked to it through `related_language` (such as Old Gutnish), configurable via `RANKED_GLOSS_LANGUAGES` in `search.rs`. Strips brackets, splits at semicolons and commas, ignores leading `to`/`a`/`an`/`the` and trailing full stops, filters Zoëga Norse example clauses, prefers entries in both Wiktionary and Zoëga, ranks non-poetic entries above poetic/alternative/reconstructed ones, breaks ties by encoded entry size (`ENTRIES` + `FORMS` + `ETYM`), and keeps companion packs below primary entries in the same step.
- Query-time Old Norse spelling variants without changing `fold_term`: `œ`/`ø`/`ǿ`/`"oe"`, `ft`/`pt`, and initial `ó-`/`ú-` negative prefix (for folded queries of length >= 4 starting with accented `ó`/`Ó` or `ú`/`Ú`). `ö` stays folded to `o` to match `ǫ`.
- `MatchKind::HeadwordVariant` for variant headword matches (strictly below exact headword matches and above typo matches), plus `Pack::by_lemma_variants` and `Pack::by_form_variants` (Old Norse packs only).

### Changed

- Increased `MAX_TYPO_KEY_SCAN` for Old Norse packs to `32_768` so typo search covers all `29,503` distinct folded lemma keys in the released Old Norse pack; Proto-Germanic keeps `16_384` and unchanged search results and scores.
- Breaking (`0.6.0`): added `MatchKind::HeadwordVariant` to the exhaustive `MatchKind` enum.

## [0.5.0] - 2026-12-26

### Added

- Gothic import: Latin headwords for pages in Gothic letters, a table reader that works by cell position, and alternative spellings as search terms.
- Optional pack format `2.5` section `23` (`ENTRY_EXTRAS`) with search spellings and verses that attest forms.
- Setting `etymon_templates`: `{{etymon}}` creates etymology links to the word that a page is inherited, derived or borrowed from, and its drawn tree is left out of the etymology text.
- Settings `table_classes` and `text`, and the option `--text`, which adds the verses of a TEI edition.
- Setting `licence` in `text`: the terms of a text and its credit line are written into a pack that has its verses.
- Settings `headword`, `search_spellings`, `disambiguate_shared_numbers`, `table_reader`, `head_gender`, `plus_etymology_templates` and `spelling_replacements`.
- Setting `link_homographs` and `resolve_cross_pack_links_with_homographs`: a link to a word with homographs in the related pack goes to the one that lists this word among its descendants, or else to the one with the meaning of the link.
- Resolution rule `drop_form` for one wrong cell of a table. A `link_resolution` rule can lead to an entry of the related pack.
- Public module `text_source`, which reads the words and verses of a TEI edition.
- `PackWriter::write_with_sections` with `OptionalSections`.

### Changed

- Breaking: `lemma_slug_for_lang` is removed. Use `lemma_slug_with_replacements` with the `slug_replacements` of the language.
- Breaking: a build with this version needs the settings above in the language's file, so `wurda-lexicon-data` must be updated together with it. Version `0.4.0` can't read the new files.
- The languages whose inflected forms rank above meanings in a search are a list in the reader (`non` and `got`). Results for published packs stay the same.

- Updated `wurda-alphabet` dependency to `0.3.0` and `wurda-morphology` dependency to `0.4.0`.
- The checks for Old Norse by language code are settings in `config/<lang>.toml`.

## [0.4.0] - 2026-12-25

### Added

- Optional pack format `2.3` `ENTRY_META` (`19`), `CROSS_LINKS` (`20`), and `RUNIC_SPELLINGS` (`21`) sections with on-demand morphology helpers and compound lookup.
- Optional pack format `2.4` `TEXT_FORMS` section (`22`): word forms with their places in the texts of an edition, read with `Pack::text_forms()` and `Pack::text_forms_for()`.
- `wurda-lexicon-build --word-list` and `build_word_list_pack`: builds a small pack from the checked word list of a text edition, linked to the pack of a related language.
- Old Norse Wiktionary importer, Zoëga (1910) importer with verified 1910-scan OCR fixes, source-cited `resolutions_file` support (`crates/wurda-lexicon-builder/src/resolutions.rs`), and `--write-id-map` with reserved `redirect:` IDs.

### Changed

- Updated `wurda-alphabet` dependency to `0.2.0` and `wurda-morphology` dependency to `0.3.0`.
- Format `2.3` and newer packs block-compress the five FST sections (`6..=10`) and permit `64 KiB` and `128 KiB` blocks (up to `MAX_BLOCK_SIZE = 131_072`). Proto-Germanic packs omit sections `19..=22` and stay readable by `wurda-lexicon` `0.3.0`.
- Enabled `--zoega` in release builds following the maintainer's decision of 2026-12-25 to publish with full credit; all other release checks remain enforced.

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
