# Wurda: Lexicon specification

- Source: https://app.notion.com/p/439a0a73ae6181f1a3bac63a68009b7a
- Last edited in Notion: `2026-12-17T01:16:01.330Z`

---

Wurda Lexicon: entry model, data, builder, pack format and reader. Specification, 17 December 2026. Pack format 2.0 was agreed on 2026-12-18 and replaces draft format 1.0 (which was never published). Parent: [Wurda: high-level architecture](https://github.com/wurdanet/wurda/blob/main/docs/architecture.md).

# Summary

The Lexicon is the dictionary behind Wurda. It has four parts joined by one pack format. The data repo holds the curated layer (corrections, additions, name element data and review records, as YAML files reviewed through pull requests), the stable ID map and the builder config that pins one Wiktionary extract. The builder takes the pinned extract, maps every entry to its stable ID, applies the curated layer, refuses any fact without a source, generates every form with Morphology, compares them with Wiktionary's tables, spells every lemma and form with Alphabet to make rune keys, and writes a signed binary pack, SQLite and JSONL exports and a diff report for review. The pack is read-only and immutable: compact LEB128 varint records in 32 KiB zstd-compressed blocks, a deduplicated string pool, source and review reference tables, hash-consed descendant trees, and raw FST indexes for headwords, forms, gloss words, rune keys and IDs, so the same file serves the server, the browser and phones. The reader opens a pack and answers lookups by ID, search that ignores accents, the asterisk and small typos, English gloss search, forms, form lookups, rune key lookups, etymology and name elements, with no I/O of its own. v0.1 holds Proto-Germanic from the [kaikki.org](http://kaikki.org) extract of the 2026-10-01 English Wiktionary dump. Lemmas use Wiktionary's notation. Items marked *proposed* are not yet agreed.

# Requirements

## Functional

- Import every Proto-Germanic entry in the pinned extract: lemma, part of speech, gender, inflection class, principal parts, senses with English glosses, etymology links, descendants and Wiktionary's own forms.
- Give every entry a stable ID on first import, never reuse one, and keep redirects for merged, moved and retired entries.
- Apply curated changes: add or remove glosses, set class, gender, principal parts and overrides, add etymology links and descendants, add name element data, add new entries, retire entries, mark imported facts as reviewed or verified.
- Refuse to release a fact without a source. Release imported facts labelled imported; release curated changes only once reviewed.
- Generate forms with Morphology for every entry with a class and store them in the pack; compare with Wiktionary's forms and report.
- Store rune keys for every lemma, form and alternative spelling, so reading runes is one lookup.
- Search folded headwords with prefix and typo tolerance, English glosses by word, and inflected forms; rank deterministically.
- Look up by ID, follow redirects, walk etymology and descendants, list name elements by position.
- Carry licence and attribution in the pack and every export; give every imported entry its Wiktionary page link.
- Produce a diff report against the previous release for the maintainer and the experts.

## Non-functional

- Reader: no I/O, no `unsafe` code in Wurda code (`#![forbid(unsafe_code)]`), builds for `wasm32-unknown-unknown`, `Send + Sync`, and uses a bounded per-`Pack` decompression cache of 64 blocks (2 MiB max, shared across `Clone`s of a `Pack`, not process-global; about 2.3 MiB resident total per open Proto-Germanic `Pack` including pre-loaded offset tables).
- Reproducible: the same extract, curated layer, engine versions and config give a byte-identical pack. No timestamps beyond the configured data version. Compression uses single-threaded zstd at a fixed level, and interning and node numbering are deterministic.
- Size budget: the Proto-Germanic pack with all forms is at most 5,000,000 bytes on disk and as a download.
- Speed budget (measured in `--release` on the real Proto-Germanic pack, both cold cache and warm cache): `Pack::open` under 20 ms; `search` (exact, prefix, 1-typo, 2-typo, gloss), `forms`, `by_form`, `by_rune_key`, and `walk_etymology` each under 10 ms.
- A full build under 2 minutes on a laptop (*proposed*).

# Architecture

```mermaid
flowchart LR
  subgraph Data repo
    CFG[Builder config, pinned extract]
    IDS[ID map]
    CUR[Curated layer]
    WRK[Works and reviewers]
  end
  RAW[kaikki raw dump] --> EXT[wurda data extract]
  EXT --> X[Pinned extract, release asset]
  subgraph Builder
    IMP[Import and map]
    IDM[Assign IDs]
    APP[Apply curated layer]
    VAL[Validate sources and review]
    GEN[Forms via Morphology]
    CMP[Compare with Wiktionary]
    RK[Rune keys via Alphabet]
    WR[Write pack and exports]
    REP[Diff report]
  end
  X --> IMP
  CFG --> IMP
  IMP --> IDM
  IDS --> IDM
  IDM --> APP
  CUR --> APP
  WRK --> VAL
  APP --> VAL
  VAL --> GEN
  GEN --> CMP
  CMP --> RK
  RK --> WR
  WR --> PACK[Pack]
  WR --> EXP[SQLite and JSONL]
  WR --> REP
  PACK --> RD[Reader]
  RD --> SDK[SDK]
```

The `wurda-lexicon` repo is a Cargo workspace with two crates:

- `wurda-lexicon`: the entry model, the pack format and the reader. No I/O, wasm-ready, used by the SDK.
- `wurda-lexicon-builder`: import, ID assignment, curated layer, validation, pack writer, exports and the report. Native only; depends on Morphology and Alphabet with their `authoring` features, and on SQLite for the export.

## Upstream data

- Source: English Wiktionary through [kaikki.org](http://kaikki.org), extracted with wiktextract. The per-language post-processed files on [kaikki.org](http://kaikki.org) are marked deprecated, so the builder reads the raw wiktextract dump instead.
- `wurda data extract` streams the raw dump (`raw-wiktextract-data.jsonl.gz`, about 2.9 GB compressed) and keeps the records whose `lang_code` is `gem-pro`, sorted by page title, part of speech and etymology number, compressed with zstd.
- The extract is pinned in `config/build.toml` by dump date (2026-10-01), extraction date (2026-10-30), wiktextract commit, file name and SHA-256, and stored as a release asset of the data repo, not in git.
- A new dump is taken on purpose, never automatically: the config change is a pull request, and its diff report is reviewed like any release.

## Entry model

| Field | Content |
| --- | --- |
| `id` | stable ID, such as `gem-pro/swerda-1` |
| `lang` | `gem-pro` |
| `lemma` | Wiktionary's notation without the asterisk, NFC: `swerdą` |
| `pos` | Universal Dependencies part of speech: NOUN, PROPN, VERB, ADJ, ADV, PRON, DET, NUM, ADP, CCONJ, PART, INTJ; affixes as X with `Affix=Prefix` or `Affix=Suffix` |
| `gender` | Masc, Fem, Neut, or none |
| `class` | Morphology class ID, or none |
| `stems` | principal parts for strong and preterite-present verbs |
| `overrides` | Morphology overrides: forms, additions, defective slots, full tables |
| `senses` | ordered; each has an ID (`s1`), glosses per language (English in v1) with sources, and tags such as figurative |
| `etymology` | text, and links: relation (inherited, derived, borrowed, cognate, uncertain), language, term, gloss, target entry ID when Wurda has that entry |
| `descendants` | tree of language, term, target ID when present, uncertainty |
| `name` | for names and name elements: kind, positions (first, second), compounding stem, gender, sources |
| `wiktionary` | the forms Wiktionary's table gives, kept for comparison and not shown as Wurda's forms |
| `sources` | Wiktionary page and dump date for imported facts; work and locator for curated ones; inscription ID from MS2 |
| `review` | per fact: imported, reviewed or verified, with reviewer and date |

## Stable IDs

- Format `<lang>/<slug>-<n>`, such as `gem-pro/hildiz-1` (*proposed*).
- Slug: the lemma decomposed (NFD), combining marks removed, þ to th, ƕ to hw, æ to ae, lower case, anything outside a to z and 0 to 9 becomes a hyphen, hyphens collapsed. swerdą gives `swerda`, þurisaz gives `thurisaz`.
- `n` counts entries with the same slug in order of first import. On the first import that order is page title, part of speech, etymology number, so it is reproducible.
- The ID map, `ids/gem-pro.tsv` in the data repo, has one line per ID: ID, lemma, part of speech, Wiktionary page, etymology number, state (active, redirect to an ID, retired), and the date of the change.
- Re-import matches on page, part of speech and etymology number. An entry that no longer matches is never silently re-assigned: it goes to the report as unmatched, and the maintainer maps it with a curated `entry.move` or retires it.
- IDs are never reused. Inscriptions, apps and web links refer to entries only by ID.

## Mapping from the extract

| Wurda field | From the wiktextract record |
| --- | --- |
| lemma | `word` |
| pos | `pos`, through a fixed table (noun to NOUN, name to PROPN, adj to ADJ, verb to VERB, and so on) |
| gender | `head_templates`, template `gem-noun`, argument `1` (m, f, n) |
| class, nouns | the form tagged `class` (such as a-stem, i-stem) with the gender, through Morphology's class map |
| class, adjectives | the `inflection_templates` name, `gem-decl-adj-a` and so on |
| class, verbs | the `inflection_templates` name and its `class` argument |
| stems | `gem-conj-st` arguments 1 to 4 (for \*beraną: ber, bar, bēr, bur); `gem-conj-pp` arguments 1 to 3 |
| senses | `senses`, `glosses` in order, with `tags` |
| etymology | `etymology_text`, and `etymology_templates` by name: inh, der, bor, cog, ncog, unc |
| descendants | `descendants` |
| wiktionary forms | `forms`, without rows tagged `table-tags`, `inflection-template` or `class`; "-" means defective |
| source | page title, its URL and the dump date |

Every record the mapping cannot place goes to the report with the reason, and the build continues.

## Curated layer

One YAML file per entry, `curated/gem-pro/<slug>-<n>.yaml`, holding a list of changes. A new entry gets a file with an `entry.add` change. Pull requests are the review.

```yaml
# curated/gem-pro/gastiz-1.yaml
id: gem-pro/gastiz-1
changes:
  - op: name.set
    kind: element
    positions: [second]
    gender: Masc
    source: { inscription: gallehus-horn }
    review: { status: reviewed, by: andskur, date: 2027-01-10 }
  - op: review.set
    target: senses.s1.glosses.en
    review: { status: verified, by: expert-1, date: 2027-01-12 }
```

| Operation | Does | Needs |
| --- | --- | --- |
| `entry.add` | adds an entry with all its fields | source |
| `entry.move` | points an ID at a moved Wiktionary page | reason |
| `entry.retire` | retires an ID, with an optional redirect | reason |
| `gloss.add`, `gloss.replace` | adds or replaces a gloss | source |
| `gloss.remove` | removes a gloss | reason |
| `class.set`, `gender.set`, `stems.set` | set grammar | source |
| `overrides.set` | Morphology overrides | source |
| `etymology.add`, `etymology.remove` | etymology links | source, or reason to remove |
| `descendant.add` | adds a descendant | source |
| `name.set` | name or name element data | source |
| `review.set` | marks an imported fact reviewed or verified without changing it | reviewer |

- `sources/works.yaml` lists every work by key (author, title, year, publisher, kind, URL). Changes cite keys and a locator, never free text.
- `reviewers.yaml` lists reviewer keys; an expert is named only with consent.
- Release builds apply only changes whose review status is reviewed or verified. Preview builds apply everything and mark the rest unreviewed.
- Curated text is written in Wurda's own words. Glosses and notes are not copied from handbooks; a handbook is cited as the source of a fact.
- A change whose target no longer matches the import (the gloss it replaces is gone upstream) is stale: it is not applied and goes to the report.

## Builder

Steps, each logged with counts:

1. Load the config and check the extract's SHA-256.
2. Import and map every record. Unplaceable records go to the report.
3. Match records to the ID map; assign new IDs; list unmatched ones.
4. Apply the curated layer in file order, then change order; mark stale changes.
5. Validate: every fact has a source, every curated change is reviewed (release builds), every class exists in Morphology, every etymology target ID exists. A release build stops on any failure; a preview build records it.
6. Generate forms with Morphology and compare with the Wiktionary forms. Unexplained differences stop a release build.
7. Spell every lemma and form with Alphabet for each pairing in the config, main rendering and alternatives, and make rune keys. `unmapped_input` and `unmapped_sound` stop a release build.
8. Resolve etymology and descendant targets to IDs.
9. Write the pack, the SQLite and JSONL exports, the report and the manifest draft.

### Word lists

`word_lists` in the language config names JSON Lines files in the data repository that add to the Wiktionary extract. They are read in order after Wiktionary, so a row can join an entry of Wiktionary or of an earlier list. Unknown fields stop the build with the file and line.

| Field | Meaning |
| --- | --- |
| `lemma` | headword without an asterisk |
| `pos` | part of speech as Wiktextract writes it, `x` when the source does not say |
| `number` | tells apart words with the same headword and part of speech |
| `gender` | `m`, `f` or `n` |
| `spellings` | further spellings of the headword |
| `meanings` | `lang` and `text`, one sense each; every entry needs one after all lists are read |
| `locator` | place in the work, for lists with a `work` from `sources/works.yaml` |
| `page` | Wiktionary page that lists the word, for lists without a `work` |
| `reconstructed` | the source marks the word as reconstructed |
| `ancestors` | `relation` (`inherited`, `borrowed`, `uncertain`), `lang`, `term`, `gloss`, the nearest first |
| `join` | page, part of speech and number of the entry that the row belongs to; the page of a list entry is `<work>:<lemma>`, or `<language>:<lemma>` without a work |

A joined row adds its meanings, source, spellings and missing ancestors, and a gender when the entry has none. The headword and the table stay as they are. `word-lists.json` in the output counts added and joined rows.

## Pack format

Format major `2` (`2.0`), little endian, read-only, every section aligned to 16 bytes. Format `1.0` was never published and is removed: the reader supports major `2` only.

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 8 | magic `WURDAPK\0` |
| 8 | 2 | format major (`2`) |
| 10 | 2 | format minor (`0`) |
| 12 | 4 | flags (`0` in format 2.0; non-zero rejected with `pack_bounds`) |
| 16 | 4 | section count (`u32`) |
| 20 | 12 | reserved (`12` zero bytes; non-zero rejected with `pack_bounds`) |
| 32 | 56 each | section table: kind (`u32`), flags (`u32`), offset (`u64`), length (`u64`), SHA-256 (`32` bytes) |

Every section `offset` must be 16-byte aligned, non-overlapping, and at least `32 + section_count * 56`. `length` is the stored byte length in the file. `sha256` covers the stored bytes at `[offset..offset + length]`.

Section `flags` bit 0 (`0x0000_0001`, `SECTION_FLAG_BLOCK_COMPRESSED`) marks a block-compressed section. Bits `1..=31` must be `0` on known sections `1..=16` (otherwise `pack_bounds`). Always-raw sections (`META`, the five FSTs, `NAMES`, `REDIRECTS`, `REVIEWS`) must have `flags == 0`. Unknown section kinds (`> 16`) from newer minor versions are preserved for `Pack::verify` and `Pack::verify_bytes` and otherwise ignored.

All 16 sections below are required in format major `2`:

| ID | Section | Storage | Content |
| --- | --- | --- | --- |
| 1 | `META` | raw | postcard-encoded `PackMeta` (counts still report total expanded descendants) |
| 2 | `STRINGS` | block-compressed | deduplicated UTF-8 string pool, chunked with stride `32` |
| 3 | `ENTRIES` | block-compressed | offset-indexed per-entry LEB128 varint records |
| 4 | `FORMS` | block-compressed | offset-indexed per-entry LEB128 varint form rows |
| 5 | `POSTINGS` | block-compressed | delta-encoded LEB128 varint posting lists referenced by uncompressed byte offset from the four posting FSTs |
| 6 | `FST_ID` | raw | `fst::Map` from stable ID to entry number |
| 7 | `FST_LEMMA` | raw | `fst::Map` from folded lemma to uncompressed byte offset in `POSTINGS` |
| 8 | `FST_FORM` | raw | `fst::Map` from folded form to uncompressed byte offset in `POSTINGS` |
| 9 | `FST_GLOSS` | raw | `fst::Map` from lowercased gloss word to uncompressed byte offset in `POSTINGS` |
| 10 | `FST_RUNEKEY` | raw | `fst::Map` from full rune key string to uncompressed byte offset in `POSTINGS` |
| 11 | `NAMES` | raw | delta-encoded LEB128 varint lists of entry numbers for first and second positions |
| 12 | `ETYM` | block-compressed | offset-indexed per-entry LEB128 varint etymology records (prose, links, root `ETYM_NODES` IDs) |
| 13 | `REDIRECTS` | raw | sorted LEB128 varint table of redirected and retired IDs (inline UTF-8 so `Pack::open` needs zero decompression) |
| 14 | `ETYM_NODES` | block-compressed | chunked (stride `32`) hash-consed shared descendant DAG nodes |
| 15 | `SOURCES` | block-compressed | offset-indexed deduplicated source citation records (Wiktionary URLs stored explicitly, never derived) |
| 16 | `REVIEWS` | raw | deduplicated LEB128 varint review records table, eagerly decoded at `Pack::open` |

Optional sections of later minor versions:

| ID | Section | Since | Content |
| --- | --- | --- | --- |
| 22 | `TEXT_FORMS` | 2.4 | block-compressed postcard record: the related language, the display names, the inscription number prefixes of the same place, the texts (name, manuscript, edition) and, per entry, the forms with their places in each text, the headword as printed, the grammar note and the spelling the rune rules read. Every form row index points into the entry's `FORMS` record. |
| 23 | `ENTRY_EXTRAS` | 2.5 | block-compressed postcard record: other spellings of an entry that find it in a search, inflected forms that its table does not have, and an optional attesting text with, per spelling, the first verse, the number of verses and the number of entries that share the spelling. |

Sections 17 to 20 are described in `docs/decisions.md` and in the crate documentation. Section 21 is `RUNIC_SPELLINGS`, described in the crate documentation.

### Block-compressed container

When `flags & 0x0000_0001 != 0`, the section payload is:

- `uncompressed_len: u32 LE`
- `block_size: u32 LE` (must equal `32_768` = 32 KiB)
- `block_count: u32 LE` (must equal `uncompressed_len.div_ceil(block_size)`, or `0` when `uncompressed_len == 0`)
- `compressed_offsets: [u32 LE; block_count + 1]`, relative to `data_start = 12 + (block_count + 1) * 4`, with `compressed_offsets[0] == 0`, strictly increasing for each non-empty block, and `compressed_offsets[block_count] == section.len() - data_start`
- `compressed_data`: concatenated RFC 8878 zstd frames, one per block

Block `i` must decompress to exact length `min(32_768, uncompressed_len - i * 32_768)`. The writer compresses single-threaded at fixed zstd level `15` with `content_size_flag = true` and `checksum_flag = false`. The reader uses pure-Rust `ruzstd`, enforcing a window size cap of at most 128 KiB and a strict output length cap equal to the expected block length (at most 32,768 bytes), returning `pack_archive` on any error, truncation, bad frame, or excess output.

Logical records, chunks, and posting lists are addressed by uncompressed byte offset and may straddle a 32 KiB block boundary. The reader assembles cross-block reads sequentially across consecutive blocks through the per-`Pack` 64-block cache (2 MiB max, shared across `Clone`s of a `Pack`, not process-global): if a single read spans more than 64 blocks, blocks are streamed in order and older blocks may be evicted from the cache without failing. Any read extending past `uncompressed_len`, or any block failing decompression or exact-length checks, returns `pack_archive`.

### Binary record encodings

Primitives:

- `vu32`: unsigned LEB128 `u32` (at most 5 bytes; overflow in byte 5 `> 0x0f` or truncation returns `pack_archive`).
- Offset-indexed section (`ENTRIES`, `FORMS`, `ETYM`, `SOURCES`): `[count: u32 LE][offsets: [u32 LE; count + 1]][payloads...]`, with `offsets[0] == 0`, monotonic offsets, and `offsets[count] == data.len()`.
- Chunked section (`STRINGS`, `ETYM_NODES`): `[count: u32 LE][stride: u32 LE (= 32)][chunk_offsets: [u32 LE; ceil(count / 32) + 1]][chunks...]`. Each chunk holds `min(32, remaining)` items, each prefixed by `byte_len: vu32` followed by `byte_len` payload bytes, with no trailing bytes in any chunk.
- Rune key reference (`RuneKeyRef`): pair of `(prefix: StringId, body: StringId)`. When interning a rune key, split at the first `':'` inclusive (if there is no `':'`, `prefix` is `""` and `body` is the full string) so `prefix + body` reproduces every rune key losslessly.

Section payloads (logical uncompressed bytes for block-compressed sections):

- `STRINGS` item: UTF-8 bytes of length `byte_len`. Every distinct string in the pack is stored once and referenced by `StringId` (`vu32`).
- `REVIEWS` (raw): `count: vu32`, then `count` records of `flags: u8` (`bits 0..=1`: `0 = Imported`, `1 = Reviewed`, `2 = Verified`; `bit 2 = has_by`; `bit 3 = has_date`; `bits 4..=7 = 0`), optional `by: StringId`, optional `date: StringId`.
- `SOURCES` item: `kind: u8` (`0 = Wiktionary`: `page`, `url`, `dump_date` as `StringId`; `1 = Work`: `work`, `locator` as `StringId`; `2 = Inscription`: `inscription` as `StringId`).
- `ENTRIES` item: `id: StringId`, `lang: StringId`, `lemma: StringId`, `pos: u8` (`0..=12`), `flags: u8` (`bit 0 = has_affix`, valid only when `pos == X`; `bit 1 = has_gender`; `bit 2 = has_class`; `bit 3 = has_stems`; `bit 4 = has_name`; `bits 5..=7 = 0`), optional `affix: u8`, optional `gender: (u8, SourceId, ReviewId)`, optional `class: (StringId, SourceId, ReviewId)`, optional `stems: (count: vu32, [StringId], SourceId, ReviewId)`, `overrides: (count: vu32, [(kind_and_flags: u8 [bits 0..=1 = kind 0..=3, bit 2 = has_form, bits 3..=7 = 0], slot: StringId, optional form: StringId, SourceId, ReviewId)])`, `senses: (count: vu32, [(id: StringId, glosses: (count: vu32, [(lang: StringId, text: StringId, SourceId, ReviewId)]), tags: (count: vu32, [StringId]))])`, optional `name: (name_flags: u8 [bit 0 = element kind (0 = Name, 1 = Element), bit 1 = has_compounding_stem, bit 2 = has_gender, bits 3..=7 = 0], positions: (count: vu32, [u8]), optional compounding_stem: StringId, optional gender: u8, sources: (count: vu32, [SourceId]), ReviewId)`, `wiktionary_forms: (count: vu32, [(slot: StringId, form: StringId)])`, `rune_keys: (count: vu32, [RuneKeyRef])`, `sources: (count: vu32 >= 1, [SourceId])`, `review: ReviewId`.
- Enum discriminants (declaration order in `model.rs`): `Pos`: `0 = Noun`, `1 = Propn`, `2 = Verb`, `3 = Adj`, `4 = Adv`, `5 = Pron`, `6 = Det`, `7 = Num`, `8 = Adp`, `9 = Cconj`, `10 = Part`, `11 = Intj`, `12 = X`. `AffixKind`: `0 = Prefix`, `1 = Suffix`. `Gender`: `0 = Masc`, `1 = Fem`, `2 = Neut`. `OverrideKind`: `0 = Form`, `1 = Addition`, `2 = Defective`, `3 = FullTable`. `Position`: `0 = First`, `1 = Second`. `FormOrigin`: `0 = Generated`, `1 = Overridden`, `2 = Wiktionary`, `3 = Curated`. `EtymologyRelation`: `0 = Inherited`, `1 = Derived`, `2 = Borrowed`, `3 = Cognate`, `4 = Uncertain`.
- `FORMS` item: `row_count: vu32`, then `row_count` rows of `(slot: StringId, form: StringId, origin: u8 (0..=3), rune_keys: (count: vu32, [RuneKeyRef]))`.
- `ETYM_NODES` item: `flags: u8` (`bit 0 = uncertain`, `bit 1 = has_target`, `bit 2 = has_own_source`, `bits 3..=7 = 0`), `lang: StringId`, `term: StringId`, optional `target_id: StringId`, optional `source: SourceId`, `review: ReviewId`, `children: (count: vu32, [EtymNodeId])`. Nodes are hash-consed on `(lang, term, uncertain, target_id, own_source, review, children)` and assigned deterministic IDs in post-order (children before parents, first seen, entries in ascending ID order). Because children precede parents, every child ID inside node `N` must satisfy `child < N`, which prevents cycles in O(1) per edge. The writer sets `has_own_source = true` (and stores `source`) if and only if a node's source differs from its owning entry's `sources[0]`; otherwise `has_own_source = false` and expansion inherits the owning entry's `sources[0]`. This means a source-less node (and its source-less descendants) can safely be shared across entries with different `sources[0]`, because each expansion re-inherits its own entry's first source.
- `ETYM` item: `flags: u8` (`bit 0 = has_text`, `bits 1..=7 = 0`), optional `text: StringId`, `links: (count: vu32, [(link_flags: u8 [bits 0..=2 = relation 0..=4, bit 3 = has_term, bit 4 = has_gloss, bit 5 = has_target, bits 6..=7 = 0], lang: StringId, optional term: StringId, optional gloss: StringId, optional target_id: StringId, SourceId, ReviewId)])`, `root_nodes: (count: vu32, [EtymNodeId])`.
- `POSTINGS` list: `count: vu32`, then `count` triples `(entry_idx_delta: vu32, secondary: vu32, flags: vu32)` where `entry_idx[0] = delta[0]` and `entry_idx[i] = entry_idx[i - 1] + delta[i]`.
- `NAMES` (raw): `first_count: vu32` plus `first_count` delta-encoded `entry_idx` values, then `second_count: vu32` plus `second_count` delta-encoded `entry_idx` values.
- `REDIRECTS` (raw): `count: vu32`, then `count` strictly sorted records of `(old_id_len: vu32, old_id_utf8, tag: u8 [0 = Retired, 1 = Redirect + target_id_len: vu32 + target_id_utf8])`.

### Versioning and validation

- A minor version may add section kinds; readers ignore kinds they do not know. A major version changes records; the SDK refuses an unsupported major.
- `Pack::open` validates the magic, format major `2`, header and known-section flags, alignment and bounds, `META`, `NAMES`, `REDIRECTS`, `REVIEWS`, all five FST headers and CRC32C checksums, and the block index headers plus table offset arrays (about 153 KiB total for the Proto-Germanic pack) of all block-compressed sections. It does not decompress all record payloads on open so opening stays under 20 ms.
- `Pack::verify_bytes` validates the header, directory bounds, flags and alignment, and the SHA-256 of every section's stored bytes.
- `Pack::verify` runs `verify_bytes`, decompresses and validates every block and every record of all compressed sections, checks all string, source, review and node bounds, DAG acyclicity (`child < parent`), `ETYM_NODES` subtree height (`<= 64`), and exact expanded descendant count against `META.counts.descendants`, and validates all five FST key streams and posting offsets.
- On-demand decompression and record decoding validate lengths, bounds, flags, UTF-8 and DAG invariants, returning `pack_archive` and never panicking.
- Data version: release date and counter, such as `2027.01.15-1`.

## Folding and search

Folding for headwords and forms: NFD, combining marks removed (macron, ogonek, circumflex), subscript digits removed, þ to th, ƕ to hw, æ to ae, ǫ to o, lower case, asterisk and hyphens removed. swerdǫ̂ folds to swerdo. Typed th, hw and plain vowels therefore match.

Search takes a query, a mode (auto, headword, gloss) and a limit.

- Headword: exact folded match, then folded prefix, then up to one edit for queries of 4 to 7 letters and two for 8 or more, through the FST's Levenshtein automaton.
- Gloss: the English query is lower-cased, split into words, stop words dropped (to, the, a, an, of, or, and, be, one, someone, something), and a plural s or es stripped (*proposed*). Every word must match a gloss word of the same sense.
- Forms: an exact folded match in the form index points to the entry with the slot.
- Auto mode runs all three; a query with Proto-Germanic letters (ą, þ, ō and the like) or a leading asterisk runs headword and form search only.

Ranking uses integer scores; ties break by shorter lemma, then ID.

| Match | Score |
| --- | --- |
| Exact headword | 1000 |
| Exact further spelling of the headword (`SPELLINGS`) | 950 |
| A gloss equal to the query, first sense | 900 |
| A gloss equal to the query, other sense | 850 |
| Headword prefix | 700 minus the extra letters, at least 600 |
| A meaning quoted from an ancestor (`Proto-West Germanic *swerd “sword”`) whose first part equals the query | 620 |
| The same, another part | 610 |
| Every query word in one gloss | 600 |
| Exact inflected form | 550 |
| Headword with one edit | 500 |
| Headword with two edits | 400 |
| Every query word in one gloss of another language than English | 190 |

A meaning in another language ranks below every English one, because a German word can look like an English one (*Gift* is "poison"). Its preview names the language: `German: gift`. Previews of other matches show the first English meaning, or else the first meaning with its language.

### Ranked gloss order and Old Norse spelling variants

Old Norse (`non`) and packs linked to it through `related_language` (such as Old Gutnish) opt into a five-step English gloss order via `RANKED_GLOSS_LANGUAGES` in `search.rs`. Other languages can turn this ordering on by adding their language code to that list. Proto-Germanic keeps the table above unchanged.

- Glosses are stripped of bracketed text, split at semicolons (dropping Zoëga Norse example clauses), and split at commas. Leading `to`, `a`, `an`, and `the` and trailing full stops are ignored.
- Steps: exact meaning at the start of the first sense or first Zoëga sense (`820..=915`), exact meaning in one of the next few meanings (`720..=815`), exact meaning later or a short meaning containing the query (`560..=655`; contiguous phrase for multi-word queries), rest of the English text (`420..=515`), and Norse example or bracket matches (`150..=245`).
- Within each step, companion packs (`text_forms` present) sit in the lowest slice (`+0..=19`), so Old Norse always precedes Old Gutnish in the same step. Primary entries rank both-dictionary entries (Wiktionary and Zoëga) above single-dictionary entries, non-poetic entries above poetic or alternative/reconstructed ones, and larger entries (encoded `ENTRIES` + `FORMS` + `ETYM` size) higher.

For Old Norse packs only, headword and form search also expand query-time spelling variants without changing `fold_term` (so released packs stay readable without rebuilding):

- `œ`, `ø` (including NFD-folded `ǿ`), and `"oe"` as the same sound (Zoëga 1910 cross-references and Wiktionary alternative spellings). `ö` stays folded to `o` to match `ǫ`.
- `ft` and `pt` (Zoëga 1910 cross-references such as `grepta`/`grefta`, `hapt`/`haft`, `veptr`/`veftr`, and Wiktionary `aftr`/`aptr`, `lyfta`/`lypta`).
- Initial `ó-` and `ú-` for the negative prefix only when the folded query has at least 4 characters and starts with accented `ó`/`Ó` or `ú`/`Ú`, checked against the target initial character (Zoëga 1910, s.v. `ó-`, `ú-`).

Order: exact headword (`1000`, `Headword`), exact spelling variant (`950`, `HeadwordVariant`), exact inflected form (`920` for Old Norse), headword prefix (`600..=699`), variant prefix (`590..=689`, `HeadwordVariant`), variant form (`680`), direct 1-edit typo (`500`), variant 1-edit typo fallback when no exact or variant headword matched (`480`), direct 2-edit typo (`400`).

## Reader

- Owns the pack bytes as a shared buffer (`Arc<[u8]>`); immutable, `Send + Sync`, zero I/O, and zero `unsafe` in Wurda code.
- Lookups: by ID with redirects, by exact lemma, search, forms of an entry, entries for a form, entries for a rune key, etymology and descendants, name elements by position.
- Decodes compact records on demand through a bounded per-`Pack` 64-block LRU cache (2 MiB max, shared across `Clone`s of a `Pack`, not process-global) of decompressed 32 KiB blocks and returns views (`EntryView`, `FormsView`, `EtymologyView`) holding owned decoded records rather than borrowing strings from the pack bytes.
- Keeps existing method names and semantics; `.archived()` is replaced by `.record()` / `.forms()` / `.etymology()`, `Pack::string` returns `Option<String>`, and fallible accessors (`lookup`, `lookup_forms`, `lookup_etymology`, `string_result`, `resolve_source_id`, `resolve_review_id`, `resolve_rune_key`) surface `PackError`.
- With on-demand block decoding, infallible-typed accessors (`entry`, `forms`, `etymology`, `by_lemma`, `by_form`, `by_rune_key`, `name_elements`) return `None` or an empty `Vec` (skipping unreadable entries) on a corrupt block or invalid record and never panic. Callers that need to distinguish corruption from not-found must use the fallible `lookup*` accessors (and `Pack::search` / `Pack::walk_etymology`, which return `Result`).

## Exports

- SQLite: tables `entries`, `senses`, `glosses`, `forms`, `etymology`, `descendants`, `names`, `sources`, `meta`, with the licence and attribution in `meta`.
- JSONL: one entry per line in the entry model, plus a first line with the metadata.
- Both are release assets next to the pack, for people who want the data without Rust.

## Release assets

| File | Content |
| --- | --- |
| `wurda-lexicon-gem-pro-<version>.wpk` | the pack |
| `wurda-lexicon-gem-pro-<version>.sqlite.zst` | SQLite export |
| `wurda-lexicon-gem-pro-<version>.jsonl.zst` | JSONL export |
| `manifest.json` | the release manifest |
| `.minisig` files | Release signer's signatures for the manifest and the pack |
| `report.md`, `report.json` | the diff report |
| `LICENSE`, `ATTRIBUTION.md` | CC BY-SA 4.0 and the attribution text |

CI builds everything and opens a draft release. The maintainer reviews the report, signs the manifest and the pack offline with `wurda sign`, attaches the signatures and publishes. No CI job or agent holds the private key.

## Packs from the word list of a text edition

`wurda-lexicon-build --word-list <word-list.toml>` builds a pack for a language known from a few texts. The word list is a JSON Lines file, one word per line, read from the glossary of an edition: headword, part of speech, meanings in English and in the language of the edition, and every form with its places. The configuration (`schemas/word-list.schema.json`) names the texts, the sources, the checksum of the list and the rules that respell a headword for the rune rules of the related language.

- Nothing is generated: no paradigm tables, no inflection classes, no meanings from the related language.
- A form without a place, a link without a reason, a link to a missing entry and a list with another checksum are refused.
- The pack is used beside the pack of the related language (`--cross-pack`), which the links were checked against. `Pack::text_forms()` tells an app which language it belongs beside.
- A word with a sound that has no sourced rune rule gets no runic spelling. The yr rune is taken from the related word; a final r without a related word gets no runic spelling.

## Diff report

Against the previous release, in Markdown for reading and JSON for tools:

- Counts: entries, senses, forms, names; added, removed, changed.
- New, retired and redirected IDs; unmatched records waiting for a mapping.
- Changed fields per entry, with old and new values and their sources.
- Stale curated changes and unreviewed changes left out.
- Differences from Wiktionary's forms, by class, after accepted ones.
- Spelling changes: lemmas whose runes changed, with the rule that caused it.
- Records the mapping could not place, and entries without a class.

# Interfaces

## Rust API

```rs
pub struct Pack { /* owns Arc<[u8]>, Send + Sync */ }

impl Pack {
    pub fn open(bytes: Arc<[u8]>) -> Result<Pack, PackError>;
    pub fn verify(&self) -> Result<(), PackError>;          // section hashes
    pub fn meta(&self) -> &PackMeta;
    pub fn resolve(&self, id: &str) -> Resolution;           // Found, Redirected { to }, Retired, NotFound
    pub fn entry(&self, id: &str) -> Option<EntryView>; // follows redirects
    pub fn by_lemma(&self, lemma: &str) -> Vec<EntryRef>;
    pub fn search(&self, q: &SearchQuery) -> Result<SearchResults, PackError>;
    pub fn forms(&self, id: &str) -> Option<FormsView>;
    pub fn by_form(&self, form: &str) -> Vec<FormHit>;
    pub fn by_rune_key(&self, key: &str) -> Vec<FormHit>;
    pub fn etymology(&self, id: &str) -> Option<EtymologyView>;
    pub fn name_elements(&self, position: Position) -> Vec<EntryRef>;
}

pub struct SearchQuery<'a> { pub text: &'a str, pub language: Option<&'a str>, pub mode: SearchMode, pub limit: u16, pub typos: bool }
pub struct SearchResults { pub hits: Vec<SearchHit>, pub truncated: bool }
pub struct SearchHit { pub entry: EntryRef, pub matched: MatchKind, pub score: u32, pub gloss_preview: String }
pub enum MatchKind { Headword, HeadwordVariant, HeadwordPrefix, HeadwordTypo(u8), Gloss { sense: String }, Form { slot: String } }
pub struct FormHit { pub entry: EntryRef, pub form: String, pub slot: String, pub origin: FormOrigin }
```

## Builder config

```toml
# config/build.toml
[source]
name = "English Wiktionary via kaikki.org (wiktextract)"
dump_date = "2026-10-01"
extracted = "2026-10-30"
wiktextract_commit = "19f9a30"
extract = "gem-pro-2026-10-01.jsonl.zst"
extract_sha256 = "set by wurda data extract"

[language.gem-pro]
pairings = ["gem-pro.elder-futhark"]

[release]
min_sdk = "0.1.0"
fail_on_unexplained_form_differences = true
```

## Release manifest

```json
{
  "manifest_format": 1,
  "data_version": "2027.01.15-1",
  "min_sdk": "0.1.0",
  "packs": [
    {
      "name": "lexicon-gem-pro",
      "kind": "lexicon",
      "language": "gem-pro",
      "format": "2.0",
      "url": "https://github.com/wurdanet/wurda-lexicon-data/releases/download/2027.01.15-1/wurda-lexicon-gem-pro-2027.01.15-1.wpk",
      "size": 4718592,
      "sha256": "hex",
      "signature": "wurda-lexicon-gem-pro-2027.01.15-1.wpk.minisig"
    }
  ],
  "next_key": null
}
```

The manifest is signed with minisign. The SDK ships the public key; `next_key` names the next one for rotation.

## Errors

| Code | When |
| --- | --- |
| `pack_magic` | not a Wurda pack |
| `pack_major` | unsupported format major |
| `pack_bounds` | a section outside the file or misaligned |
| `pack_hash` | a section hash does not match, from `verify` |
| `pack_archive` | invalid compressed block, block index, varint record, DAG cycle, or out-of-range table index |
| `not_found` | no entry for the ID |
| `retired` | the ID is retired |
| `query_too_long` | over 64 characters |

Builder errors have their own codes in the report: `extract_hash`, `unmapped_record`, `unmatched_id`, `unsourced_fact`, `unreviewed_change`, `stale_change`, `unknown_class`, `form_difference`, `spelling_error`, `dangling_target`.

## Limits

| Limit | Value |
| --- | --- |
| Search query | 64 characters |
| Search results | default 20, at most 100 |
| Typo search | queries of 4 letters or more |

# Flows

## Data release

```mermaid
sequenceDiagram
  autonumber
  actor A as Maintainer
  participant D as wurda-lexicon-data repo
  participant CI as CI
  participant B as Builder
  participant R as Draft release
  A->>D: Merge reviewed curated changes, bump the data version
  D->>CI: Release workflow
  CI->>B: Build from the pinned extract
  B-->>CI: Pack, exports, report, manifest draft
  CI->>R: Draft release with all assets
  R-->>A: Report to review with the experts
  A->>A: wurda verify, then wurda sign offline
  A->>R: Attach signatures and publish
```

1. The maintainer merges curated changes that passed review and bumps the data version.
2. The release workflow starts.
3. CI runs the builder on the pinned extract.
4. The builder returns the pack, the exports, the report and the manifest draft, or stops on a release failure.
5. CI opens a draft release with every asset.
6. The maintainer and the experts read the report.
7. The release signer checks the hashes and signs the manifest and the pack offline.
8. The release signer attaches the signatures and publishes the release.

## Correction

1. Someone reports an error as an issue, with a source.
2. The maintainer or an expert opens a pull request with the curated change and its source.
3. CI runs a preview build and posts the part of the diff report that the change touches.
4. A reviewer approves; the change gets its review status; it ships with the next release.

## New Wiktionary dump

1. The maintainer runs `wurda data extract` on a new raw dump and updates the config in a pull request.
2. CI runs a preview build with the full report: unmatched records, stale changes, form differences.
3. The maintainer maps unmatched records with `entry.move` or retires them, and fixes stale changes.
4. The pull request merges when the report has no unresolved items.

# Infrastructure

## Repositories

```txt
wurda-lexicon/                 MPL-2.0
  crates/wurda-lexicon/        model, pack format, reader
  crates/wurda-lexicon-builder/  import, IDs, curated layer, validation, writer, exports, report
  schemas/                     JSON Schemas for the curated layer, works, reviewers, config
  tests/vectors/

wurda-lexicon-data/            CC BY-SA 4.0
  config/build.toml
  ids/gem-pro.tsv
  curated/gem-pro/*.yaml
  sources/works.yaml
  reviewers.yaml
  notes/                       release notes
  LICENSE  ATTRIBUTION.md
```

## Delivery

- Crates `wurda-lexicon` and `wurda-lexicon-builder` on [crates.io](http://crates.io); the maintainer publishes.
- Data releases as GitHub releases of `wurda-lexicon-data`, mirrored to the CDN later.
- The pinned extract as a release asset of the data repo, so a build never depends on [kaikki.org](http://kaikki.org) staying online.

# Security

- Packs are data. The reader validates header, directory bounds, block indexes and section structure before use; a pack from outside is installed only after the SDK checks the manifest signature, the pack hash and `Pack::verify`.
- The private signing key stays on the release signer's machine. CI and agents only build and verify.
- The builder reads only the pinned extract and the data repo; it fetches nothing during a build.
- YAML is parsed into typed structures with unknown fields rejected; no YAML tags or anchors are allowed (*proposed*).

# Testing and acceptance

| Component | Accepted when |
| --- | --- |
| Extract | The same dump gives the same extract and SHA-256 twice |
| Import | Every record maps or is in the report with a reason; counts match the extract |
| IDs | Re-importing the same extract changes no ID; a test dump with a moved page gives an unmatched record, not a new ID |
| Curated layer | Every operation has tests; unsourced and unreviewed changes fail a release build; stale changes are detected |
| Builder | Two builds give byte-identical packs |
| Pack | Round trip: every entry, form and index read back equals the source; corrupt and truncated packs are rejected |
| Search | swerda, swerdą and \*swerdą find the same entry; sword finds \*swerdą; one typo is tolerated from 4 letters |
| Rune keys | Every lemma and form is found by the rune key of each of its renderings |
| Exports | SQLite and JSONL counts match the pack |
| Budgets | Pack size, open time and search time hold in CI |

# Timeline

Implementation stages in order.

| Stage | Scope | Gate |
| --- | --- | --- |
| Pack format | Pack format crate: header, sections, writer and reader core | Round trip tests pass |
| Extract & import | `wurda data extract` and the import mapping | Every record maps or is reported |
| Stable IDs | Stable IDs and the ID map | Re-import changes no ID |
| Curated layer | Curated layer: schemas, operations, works, reviewers | Operation tests pass |
| Builder | Builder: validation, forms, comparison, rune keys, exports, report | Reproducible build |
| Reader | Reader: lookups and search | Search acceptance passes on the real pack |
| Signing | Signed releases and the manifest | `wurda verify` passes on a signed draft |
| Data release | First Proto-Germanic data release | Release signer has signed and published it |

# Sources

- [kaikki.org](http://kaikki.org), Proto-Germanic page and raw data page: extract of the 2026-10-01 English Wiktionary dump, made on 2026-10-30 with wiktextract; post-processed per-language files marked deprecated.
- wiktextract ([github.com/tatuylonen/wiktextract](http://github.com/tatuylonen/wiktextract)), field names; Tatu Ylonen, Wiktextract, LREC 2022, to be cited as [kaikki.org](http://kaikki.org) asks.
- Wiktionary, CC BY-SA 4.0, for the data and the attribution rules.
- Example records checked for this spec on [kaikki.org](http://kaikki.org): \*swerdą, \*hildiz, \*beraną.

# Open points

- The stable ID format, and whether element entries (hlewa-) get their own IDs.
- Whether to keep Wiktionary's forms in the pack for entries Wurda cannot generate yet.
- postcard for the metadata section and lazy header checks on open (full record validation in `Pack::verify`).
- Stop words and plural stripping for gloss search.
- Mirroring data releases to a CDN, and when.
