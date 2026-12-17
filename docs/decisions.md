# Wurda Lexicon Decision Log

This log records engineering and format choices made in `wurda-lexicon` where `docs/spec.md` was silent, marked proposed, or required a v1-frozen choice. Every change to this file goes through a pull request. Cross-engine decisions are mirrored in [wurda/docs/decisions.md](https://github.com/andskur/wurda/blob/main/docs/decisions.md) (`wurda#6`).

## Entry format

- **Date:** YYYY-MM-DD
- **Question:** What needed deciding
- **Options:** Alternatives considered
- **Choice:** What was chosen
- **Reason:** Why this keeps the engine deterministic, I/O-free, wasm-ready, and easy to maintain
- **Spec section:** Relevant document and section
- **PR:** Pull request link or identifier

---

## 2026-12-17: Numeric section kind IDs, required v1 sections, and flag handling

- **Question:** What numeric IDs identify the 13 pack sections, whether all 13 are required in format major 1, and how header flags, reserved bytes, and section flags are validated.
- **Options:** Optional subsets of v1 sections vs requiring all 13 canonical sections; rejecting non-zero flags on all sections vs rejecting non-zero flags on known v1 sections while ignoring flags on unknown minor-version sections.
- **Choice:** Freeze section kind IDs `1..=13` (`Meta = 1`, `Strings = 2`, `Entries = 3`, `Forms = 4`, `Postings = 5`, `FstId = 6`, `FstLemma = 7`, `FstForm = 8`, `FstGloss = 9`, `FstRunekey = 10`, `Names = 11`, `Etym = 12`, `Redirects = 13`), require all 13 sections in format major `1`, and require header `flags == 0`, reserved header bytes `20..32 == 0`, and known-section `flags == 0` (rejected with `pack_bounds`). Unknown section kinds (`> 13`) from newer minor versions are preserved for `Pack::verify` / `Pack::verify_bytes` and otherwise ignored, including any section flags on those unknown sections.
- **Reason:** Keeps v1 pack structure unambiguous while preserving forward compatibility when a minor version adds optional flagged sections.
- **Spec section:** `docs/spec.md` (Pack format, Errors), SF-377
- **PR:** https://github.com/andskur/wurda-lexicon/pull/4 (and https://github.com/andskur/wurda/pull/6)

## 2026-12-17: Indexed-blob layout for ENTRIES, FORMS, ETYM, and STRINGS

- **Question:** How `ENTRIES`, `FORMS`, `ETYM`, and `STRINGS` are laid out so individual records can be accessed in O(1) without `unsafe` code or re-validating an entire section per lookup.
- **Options:** Single root `rkyv` `Vec` per section (requiring full-section `bytecheck` on every lookup unless `unsafe` is used) vs an offset-indexed blob array with independent per-entry `rkyv` archives.
- **Choice:** Use `[count: u32 LE][offsets: [u32 LE; count + 1]][concatenated payloads]` for `STRINGS`, `ENTRIES`, `FORMS`, and `ETYM`. Each item in `ENTRIES`, `FORMS`, and `ETYM` is an independent `rkyv` archive validated via `bytecheck` at `Pack::open`; `STRINGS` is validated once for monotonic offsets and UTF-8 boundaries.
- **Reason:** Enables safe O(1) per-entry access under `#![forbid(unsafe_code)]` while keeping full-section validation at open fast.
- **Spec section:** `docs/spec.md` (Pack format, Non-functional), SF-377
- **PR:** https://github.com/andskur/wurda-lexicon/pull/4 (and https://github.com/andskur/wurda/pull/6)

## 2026-12-17: Varint posting encoding, lemma sentinel, and gloss sense flag

- **Question:** Exact binary layout of posting lists in `POSTINGS` and the meaning of `secondary` and `flags` per FST index.
- **Options:** Fixed-width 12-byte tuples vs LEB128 varint triples; separate posting format per index vs one shared triple format.
- **Choice:** Each posting list in `POSTINGS` starts with `count` (LEB128 `u32`), followed by `count` triples of LEB128 `u32` values `(entry_idx, secondary, flags)`. In `FST_FORM` and `FST_RUNEKEY`, `secondary` holds the zero-based `FormRow` index (with `u32::MAX` = `LEMMA_POSTING_SLOT` marking a lemma-level rune key) and `flags` carries the `FormOrigin` discriminant. In `FST_GLOSS`, `secondary` holds the sense index and `flags` bit `0` (`1`) marks the entry's first sense.
- **Reason:** One compact shared varint encoding serves all four posting-backed FST indexes.
- **Spec section:** `docs/spec.md` (Pack format, Folding and search), SF-377
- **PR:** https://github.com/andskur/wurda-lexicon/pull/4 (and https://github.com/andskur/wurda/pull/6)

## 2026-12-17: Explicit rkyv format features and postcard for META

- **Question:** Which `rkyv` format-control features are pinned for cross-platform packs, and which serialization format encodes `META`.
- **Options:** Implicit default `rkyv` features vs explicitly pinning `little_endian`, `unaligned`, and `pointer_width_32`; `rkyv` vs `postcard` for `META`.
- **Choice:** Pin `rkyv = "0.8.18"` with `default-features = false` and features `["std", "bytecheck", "little_endian", "unaligned", "pointer_width_32"]`, and serialize `PackMeta` in `META` with `postcard = "1.2.0"` (`default-features = false`, `features = ["use-std"]`).
- **Reason:** Pinning `little_endian`, `unaligned`, and `pointer_width_32` guarantees byte-identical archives and safe `rkyv::access` across 32-bit (`wasm32`) and 64-bit hosts regardless of `Arc<[u8]>` slice alignment, while `postcard` avoids `heapless` advisories and matches the spec proposal.
- **Spec section:** `docs/spec.md` (Pack format, Open points), SF-377
- **PR:** https://github.com/andskur/wurda-lexicon/pull/4 (and https://github.com/andskur/wurda/pull/6)

## 2026-12-17: Zero unsafe reader, eager NAMES/REDIRECTS, and validation split vs 20 ms budget

- **Question:** Whether `wurda-lexicon` uses `unsafe` for archived access, how `NAMES` and `REDIRECTS` are accessed after open, and which checks run at `Pack::open` vs `Pack::verify` / `Pack::verify_bytes` given the `< 20 ms` phone open budget and untrusted-FST safety.
- **Options:** Audited `unsafe` access after open vs `#![forbid(unsafe_code)]`; streaming all 5 FSTs and decoding all posting lists during `Pack::open` vs running CRC32C FST verification + `bytecheck` at `open` and full FST stream/SHA-256 verification in `verify`/`verify_bytes`.
- **Choice:** Keep `#![forbid(unsafe_code)]` across the workspace. Deserialize `NAMES` and `REDIRECTS` (verified sorted) once into owned vectors during `Pack::open`. At `Pack::open`, validate header, bounds, alignment, `META`, `STRINGS`, `ENTRIES`/`FORMS`/`ETYM` (`bytecheck`, `affix` only on `Pos::X`, strictly pre-order `descendants`), `POSTINGS`, and all five FST headers and CRC32C checksums (`as_fst().verify()`). Move full SHA-256 section checks into `Pack::verify_bytes(&[u8])` (callable before `open` without parsing FST/rkyv) and `Pack::verify(&self)` (which also runs full `FST_ID` and posting-FST stream/offset checks). Because a crafted FST with a valid CRC32C checksum can still panic inside `fst` traversal, callers MUST verify the release signature and whole-pack hash (or `Pack::verify_bytes`) before calling `Pack::open`.
- **Reason:** Release benchmark on a 5.45 MiB (3,600-entry) synthetic pack measured `open = 2.31 ms`, `verify_bytes = 2.70 ms`, and `verify = 3.94 ms` (well within the 20 ms open budget) while preserving zero `unsafe` and an explicit untrusted-pack verification boundary.
- **Spec section:** `docs/spec.md` (Non-functional, Pack format, Security, Testing and acceptance), SF-377
- **PR:** https://github.com/andskur/wurda-lexicon/pull/4 (and https://github.com/andskur/wurda/pull/6)

## 2026-12-17: Entry model provenance, descendant tree representation, and FormHit shape

- **Question:** How `descendants` trees, per-fact provenance on grammar/etymology fields, and lemma vs form rune-key hits (`FormHit`) are typed in v1.
- **Options:** Recursive `Vec<DescendantNode>` vs pre-order `parent_index: Option<u32>`; optional vs required `source` and `review` on etymology/descendant edges; synthetic `"lemma"` slot on `FormHit` vs explicit `HitKind` enum.
- **Choice:**
  1. Store `descendants` as a pre-order `Vec<DescendantNode>` with `parent_index: Option<u32>` (`parent_index < index`, validated at `Pack::open`) so arbitrary tree depth needs no recursive `rkyv` bounds.
  2. Require `source` and `review` on `gender`, `class`, `stems` (via `Fact<T>`), `FormOverride`, `EtymologyLink`, and `DescendantNode`, and require `review` on `NameData`. Enforce `affix.is_some() => pos == Pos::X` in both writer and reader.
  3. Type `FormHit` as `{ entry, form, kind: HitKind }` (`HitKind::Lemma` vs `HitKind::Form { slot, origin }`), requesting a Lexicon spec Rust API update; final public search/lookup ergonomics remain owned by `SF-382` (and `fst` `levenshtein` is deferred until `SF-382`).
- **Reason:** Enforces "refuse a fact without a source" and per-fact review in the type system, keeps `rkyv` validation stack-safe, and separates lemma rune-key matches from inflected form matches.
- **Spec section:** `docs/spec.md` (Requirements, Entry model, Interfaces), SF-377, SF-382
- **PR:** https://github.com/andskur/wurda-lexicon/pull/4 (and https://github.com/andskur/wurda/pull/6)

## 2026-12-17: Align sha2 on 0.11 across all Wurda engines

- **Question:** Which `sha2` major version `wurda-lexicon` uses alongside `wurda-alphabet` and `wurda-morphology`.
- **Options:** Keep `sha2 = "0.10"` vs align on `sha2 = "0.11"`.
- **Choice:** Use `sha2 = "0.11"` in `Cargo.toml` workspace dependencies.
- **Reason:** Matches `wurda-alphabet` and `wurda-morphology` so the builder (`SF-381`) and SDK do not compile two `sha2`/`digest` dependency trees.
- **Spec section:** `docs/spec.md` (Architecture), SF-377
- **PR:** https://github.com/andskur/wurda-lexicon/pull/4 (and https://github.com/andskur/wurda/pull/6)

## 2026-12-17: Pinned extract format, streaming gzip/zstd, and CLI/release ownership

- **Question:** How the pinned Proto-Germanic extract is configured, compressed, streamed, and wired into the CLI and release workflow.
- **Options:** Uncompressed `.jsonl` in `sources/gem-pro.yaml` vs spec's `config/build.toml` `[source]` pinning `gem-pro-2026-10-01.jsonl.zst`; deferring streaming compression vs implementing `flate2` + `zstd` in `wurda-lexicon-builder`.
- **Choice:**
  1. Pin the extract in `wurda-lexicon-data/config/build.toml` under `[source]`, `[language.gem-pro]`, and `[release]` matching `docs/spec.md`, pinning `gem-pro-2026-10-01.jsonl.zst` with both `extract_sha256` (transport `.jsonl.zst` SHA-256) and `extract_content_sha256` (uncompressed canonical sorted JSONL SHA-256, verified after decompression). Reject unknown fields with `#[serde(deny_unknown_fields)]` and require 64 lowercase hex characters on both SHA fields.
  2. Pin `zstd = { version = "=0.13.6", default-features = false }` (bundled `zstd-sys = 2.2.0+zstd.1.6.0`, no `pkg-config`, no `legacy`/`arrays`/`zdict_builder`) and `ZSTD_COMPRESSION_LEVEL = 3` for `extract_gz_to_zst` / `extract_gz_to_zst_streams` (streaming `flate2::read::MultiGzDecoder` input to atomic sibling-temp-file zstd output), `open_extract_reader` (`.jsonl` and `.jsonl.zst`), `BuildConfig::verify_pinned_extract`, and allocation-free bounded line reading (`MAX_JSONL_LINE_BYTES = 16 MiB`).
  3. Skip raw-dump non-entry/redirect lines lacking matching `lang_code` cleanly, and sort `etymology_number` numerically (`Absent < Num(u64) < Text`) before tie-breaking on raw line bytes.
  4. CLI wiring (`wurda data extract`) moves to `SF-388`, and uploading `gem-pro-2026-10-01.jsonl.zst` as a `wurda-lexicon-data` release asset moves to Andrew's release task `SF-426`.
- **Reason:** Keeps `wurda-lexicon-builder` aligned with `docs/spec.md`, guarantees deterministic uncompressed content checks across platforms even if zstd frame headers change across encoder versions, prevents OOM on malformed lines, ensures deterministic `SF-379` ID ordering, and keeps CLI/publish tasks separated.
- **Spec section:** `docs/spec.md` (Upstream data, Builder config, Security, Delivery), SF-378, SF-388, SF-426
- **PR:** https://github.com/andskur/wurda-lexicon/pull/6 (and https://github.com/andskur/wurda-lexicon-data/pull/3, follow-up `config/build.toml` PR for `extract_content_sha256`)

## 2026-12-17: Wiktextract import mapping, provenance, and edge-case rules

- **Question:** How `import_jsonl` handles real 2026-10-01 Kaikki extract quirks: `pron.full` deferral, `ncog`/`noncog`, bare `unc`, `cog` positional args, `raw_glosses` fallback, `gem-conj-st-j` stems, `noun.root` review flags, sense ID numbering, and Wiktionary URL/revision attribution.
- **Options:** Emitting `pron.full` before Morphology defines it vs reporting it in `unmapped_classes`; mapping `ncog` to `Cognate` vs skipping it; dropping bare `{{unc|gem-pro}}` vs preserving an uncertain link marker with `term: None`; keeping raw sense indices with gaps vs numbering kept senses sequentially.
- **Choice:**
  1. Map `noun` and `name` (`Pos::Propn`) through `map_noun_class` (supporting `m-p`, `f-p`, `n-p` plurale tantum genders and untagged `gem-decl-noun` -> `noun.root`, while flagging those entries in `ImportReport::needs_override_review` for `SF-381`), `adj`/`det`/`num` through `map_adj_class`, and `verb` through `map_verb_class` (`gem-conj-wk1..4`, `gem-conj-st`, `gem-conj-st-j`, `gem-conj-pp`, `gem-conj-irreg`). Report `gem-conj-wk1-j`, `gem-conj-wk3-j`, `gem-conj-wk-nosuff`, `gem-decl-pron-hwaz`/`gem-decl-num-pron` (`pron.full` deferred until `SF-373`), dual-template entries, and missing-gender nouns in `ImportReport::unmapped_classes` with `class: None`.
  2. Extract positional stems from `gem-conj-st` (4 args), `gem-conj-st-j` (4 args), and `gem-conj-pp` (3 args) only when all positional args are present; incomplete positional stems are recorded in `ImportReport::stem_warnings` (never compacted/shifted), and multi-template entries are recorded in `ImportReport::multi_template_entries`.
  3. Skip `ncog`/`noncog` templates cleanly and count them in `ImportReport::skipped_non_cognates` (`154` skipped on the 5,764-record `gem-pro` extract, matching `SF-426`, which tracks adding a non-cognate relation to the spec). Record bare/descriptive `{{unc|gem-pro}}` / `{{unc|gem-pro|disputed}}` as `EtymologyRelation::Uncertain` markers with `term: None` and any descriptive note in `gloss` (never setting a non-term placeholder in `term`). For `cog`, resolve `term` via `arg 2 -> arg 3 -> tr` and `gloss` via `t -> gloss -> arg 4`; for `inh`/`der`/`bor`, resolve `term` via `arg 3 -> arg 4 -> tr`.
  4. Reject entries with zero English glosses (such as `huldą` tagged `no-gloss`), oversized lines (`> 16 MiB`), or invalid UTF-8 lines into `ImportReport::unmapped` with an explicit reason so `imported.len() + unmapped.len() == total_records`. Number kept senses sequentially (`s1`, `s2`, ...) and fall back to `raw_glosses` when `glosses` is empty.
  5. Percent-encode Wiktionary URL paths (`percent_encode_wiki_path`, spaces as `_`), and use `dump_date` (`"2026-10-01"`) in place of a revision ID because Kaikki extracts omit Wiktionary `revision_id`.
  6. Promote descendant children across language-group header nodes that lack `word` or `lang_code`, and filter Wiktionary form rows tagged `table-tags`, `inflection-template`, `class`, `alternative`, `canonical`, or `error-unrecognized-form`.
- **Reason:** Matches `wurda-morphology/docs/class-census.md`, guarantees every record in the pinned extract is either imported with valid Morphology-aligned data or listed with a reason, and avoids corrupting positional stems or non-cognate links.
- **Spec section:** `docs/spec.md` (Upstream data, Mapping from the extract, Testing and acceptance), SF-378, SF-373, SF-426
- **PR:** https://github.com/andskur/wurda-lexicon/pull/6 (and https://github.com/andskur/wurda-lexicon-data/pull/3)

## 2026-12-17: Stable ID map TSV schema, slug edge cases, duplicate-key handling, and re-import guardrails

- **Question:** Exact TSV encoding for `ids/<lang>.tsv`, POS representation in `(page, pos, etymology_number)` matching, slug normalization beyond the examples in `docs/spec.md`, handling duplicate keys (`amliz`, `saigaz`) and unmapped records (`huldą`), and preventing split-minting on upstream page renames.
- **Options:** Headerless TSV vs explicit header row; matching on collapsed UD `Pos` vs raw Wiktextract `pos`; auto-matching duplicate keys via gloss sorting vs holding them for curation; minting new IDs alongside unmatched active rows vs holding new keys until unmatched rows are resolved.
- **Choice:**
  1. **TSV schema (`ids/<lang>.tsv`)**: Serialize sorted lexicographically by `id` with an explicit 7-column header `id\tlemma\tpos\tpage\tetymology_number\tstate\tdate`, encoding `state` as `active`, `redirect:<target_id>`, or `retired`. Enforce `#[serde(deny_unknown_fields)]`, valid calendar `YYYY-MM-DD` dates, rejection of control characters (`\t`, `\n`, `\r`, `\0`), duplicate IDs, retired ID reuse (`max_n` scanned across all active, redirected, and retired rows), and redirect cycles/dangling/retired targets.
  2. **Hold-new-when-unmatched guardrail (`AssignMode::HoldNewWhenUnmatched`)**: When a re-import leaves any existing active ID unmatched (`report.unmatched`), `assign_ids` mints zero new IDs and holds incoming new keys in `report.pending_new` until the unmatched entries are resolved via `move_entry`, `merge_or_redirect`, or `retire` (or explicitly overridden via `AssignMode::AllowNewWithUnmatched`). Both `assign_ids` and `merge_or_redirect` apply all validations before committing state so failed calls mutate nothing.
  3. **Duplicate keys (`amliz`, `saigaz`) and unmapped records (`huldą`)**: Keys appearing more than once in an extract or active map (`Reconstruction:Proto-Germanic/amliz` noun x2 and `Reconstruction:Proto-Germanic/saigaz` adj x2 in `2026-10-01`) are never auto-matched or auto-minted; all affected records are held in `report.ambiguous_records` for manual curation, and `PackWriter::write` rejects any unassigned (`id == ""`) or invalid `<lang>/<slug>-<n>` entry. Record `huldą` (noun, extract line `2479`) was skipped at import (`"no English glosses in senses"`) and therefore has no ID map row. The resulting initial map (`wurda-lexicon-data/ids/gem-pro.tsv`) assigns `5,759` active Proto-Germanic IDs dated `2026-10-30`.
  4. **Parked for Andrew's confirmation on `SF-426` (release gate before `SF-384`)**:
     - Trimming leading/trailing hyphens in `lemma_slug` (affecting `187` rows such as `ana-1..3`, `az-1..4`, `bi-2`, merging affixes with stems into one numeric counter).
     - `"entry"` fallback for slugs with no ASCII alphanumeric characters after normalization (including standalone `ð`, `ß`, `ŋ`, `ʀ`).
     - Characters not covered explicitly in `docs/spec.md`: `ð`, `ß`, `ŋ`, `ʀ` mapping to hyphens, and subscript `₂` (preserved by NFD) mapping to a hyphen (turning `hē₂r` into `he-r-1` and `Wē₂landuz` into `we-landuz-1`).
     - Matching `ImportKey::pos` on raw Wiktextract `pos` strings (`prefix` vs `suffix`) rather than mapped UD `Pos`, plus the curation/disambiguation strategy for `amliz` (x2) and `saigaz` (x2).
     - **Gate**: `wurda-lexicon-data/ids/gem-pro.tsv` must NOT ship in the `SF-384` data release until Andrew confirms these parked choices on `SF-426`.
- **Reason:** Prevents silent ID swaps on upstream gloss edits, prevents minting duplicate IDs when upstream pages move, enforces strict transactional and graph invariants, and keeps provisional slug/disambiguation rules clearly gated on `SF-426` before IDs freeze at `SF-384`.
- **Spec section:** `docs/spec.md` (Stable IDs, Repositories, Testing and acceptance), SF-379, SF-426, SF-384
- **PR:** https://github.com/andskur/wurda-lexicon/pull/7 (and https://github.com/andskur/wurda-lexicon-data/pull/5)

## 2026-12-17: Curated YAML parser, schemas, curated-entry ID registration, and spec divergences

- **Question:** How `wurda-lexicon-builder` parses curated YAML safely under `docs/spec.md` security rules, how `entry.add` and `entry.move` interact with `IdMap`, how Preview vs Release handle unsourced/unreviewed/stale changes, and which `SF-380` divergences from `docs/spec.md` are recorded on `SF-426`.
- **Options:** Leaving `review.set` / `gloss.replace` without `expect` vs pinning values for stale detection; failing Preview on unsourced facts vs skipping and reporting them; keeping free-text Wiktionary curated sources vs allowing only `works.yaml` + inscriptions; deferring `schemas/config.schema.json` to `SF-381`.
- **Choice:**
  1. **YAML parser & Draft 2020-12 JSON Schemas**: Use `serde-saphyr = "3.1"` (`default-features = false`, `features = ["deserialize"]`) paired with a `granit-parser` event pre-scan and a 1 MiB (`MAX_CURATED_YAML_BYTES`) file cap, rejecting ALL YAML tags (including core tags like `!!str`), anchors, aliases, merge keys (`<<`), duplicate keys, multi-document streams, and unknown fields (`#[serde(deny_unknown_fields)]`). Ship Draft 2020-12 JSON Schemas in `schemas/works.schema.json`, `schemas/reviewers.schema.json`, and `schemas/curated.schema.json` (validated in tests via dev-dependency `jsonschema = "0.18"`). `schemas/config.schema.json` (for `config/build.toml`) is deferred to `SF-381`.
  2. **Canonical spec operations & `IdMap` integration**: Support `entry.add` (requiring `sources` in both schema and Rust), `entry.move`, `entry.retire`, `gloss.add`, `gloss.replace`, `gloss.remove`, `class.set`, `gender.set`, `stems.set`, `overrides.set`, `etymology.add`, `etymology.remove`, `descendant.add`, `name.set`, and `review.set` with single canonical enum spellings (`Masc`/`Fem`/`Neut`, `name`/`element`, `form`/`addition`/`defective`/`full_table`). Require `term` on `etymology.remove`. `apply_curated_on_import` applies lifecycle ops (`entry.move`, `entry.retire`) in Phase 1, rejects split collisions where both old and moved pages exist, re-runs `IdMap::assign_ids` so newly unblocked or still-held pending entries surface in `ApplyReport`, and commits `id_map` **only** in `BuildMode::Release` (Preview runs against a scratch copy and never mutates the caller's `IdMap`). `IdMap::register_curated` records `entry.add` IDs using `build_date` (or explicit review date) and raw Wiktextract POS vocabulary.
  3. **`SF-380` divergences logged and recorded on https://linear.app/felag/issue/SF-426**:
     - `review.set` requires `expect` (`ReviewExpect`), so the literal example in `docs/spec.md` must include `expect:` to parse.
     - `gloss.replace` and `gloss.remove` both require non-empty `expect`.
     - `entry.move` supports optional `new_lemma`, `new_pos`, and `new_etymology_number` alongside `new_page`.
     - `gloss.add` adds `new_sense: bool` (default `false`) so missing target senses report stale unless `new_sense: true` is explicit.
     - `BuildMode::Preview` skips applying unsourced curated facts and records them in `ApplyReport::unsourced` (`code = "unsourced_fact"`) rather than emitting unsourced facts, while `BuildMode::Release` stops.
     - `CuratedSource::Wiktionary` (free-text Wiktionary curated citation) is removed; curated changes cite only `{ work, locator }` or `{ inscription }`.
     - `CuratedError::code()` adds `"curated_invalid"` (including `InvalidReview` catalog/field errors) alongside `docs/spec.md` Builder error codes (`"unsourced_fact"`, `"unreviewed_change"`, `"stale_change"`, `"unmatched_id"`).
     - `schemas/config.schema.json` is deferred to `SF-381`; `WorkEntry.year` is `u16`, `ReviewerEntry.name` is optional (key-only consented verifiers), and any present `by` key is checked against `reviewers.yaml` regardless of status.
  4. **`wurda-lexicon-data` seed scope**: Ship empty typed catalogs (`sources/works.yaml` `works: {}`, `reviewers.yaml` `reviewers: {}`) and `curated/README.md`, keeping `curated/gem-pro/` clean until `SF-381` morphology integration and human sign-off.
- **Reason:** Eliminates C-transpiled `unsafe-libyaml`, prevents silent drift on reviewed/replaced facts, protects `IdMap` from Preview mutations and split-page ID collisions, keeps schemas aligned with Rust deserialization, and explicitly documents all spec divergences on `SF-426`.
- **Spec section:** `docs/spec.md` (Curated layer, Builder, Security, Errors, Repositories, Testing and acceptance), SF-380, SF-381, SF-426
- **PR:** https://github.com/andskur/wurda-lexicon/pull/8 (and https://github.com/andskur/wurda-lexicon-data/pull/6)

## 2026-12-17: Signed release manifests and pure-Rust minisign Ed25519 verification

- **Question:** Which pure-Rust crates, type guarantees, and minisign algorithm policies `wurda-lexicon` and `wurda-lexicon-builder` use for `manifest.json` verification and offline/test signing.
- **Options:** Custom Ed25519/minisign parser vs `minisign-verify` (`0.3`, MIT, zero deps) in reader + `ed25519-dalek` (`3.0`) + `blake2` (`0.11`) + `base64` (`0.22`) in builder; permitting legacy unhashed `Ed` or post-quantum signatures vs enforcing pre-hashed Ed25519 (`ED`) only; always compiling raw-seed signing vs feature-gating it.
- **Choice:**
  1. **Reader verification (`wurda-lexicon`, wasm32-compatible)**: Use `minisign-verify = "0.3"` (`#!forbid(unsafe_code)`-compatible, zero external deps) and `serde_json` to parse `ReleaseManifest` (`manifest_format = 1`, ordered `DataVersion` `YYYY.MM.DD-N` with `year >= 1`, `min_sdk`, `packs`, private `next_key`) with `#[serde(deny_unknown_fields)]`, strict HTTPS URLs (rejecting control chars, whitespace, and authority userinfo `@`), bounded sizes (`MAX_MANIFEST_BYTES = 256 KiB`, `MAX_SIGNATURE_BYTES = 8 KiB`), semver `min_sdk` enforcement (allowing pre-release/build suffixes on `current_sdk`), and single-pass `Pack::open` + `pack.verify` + `META` cross-checks (`data_version` and `languages`).
  2. **Verified vs unverified separation and spec error codes**: `VerifiedManifest::verify_and_parse` returns a `VerifiedManifest` newtype that retains the verifying key, and `verify_pack` + `next_key()` live exclusively on `VerifiedManifest`. A minimal `{ manifest_format }` probe runs before `#[serde(deny_unknown_fields)]` so future schema versions return `UnsupportedSchemaVersion` (`"incompatible"`). `ManifestError::code()` returns the `wurda` pack-update codes `"incompatible"`, `"manifest"`, `"signature"`, `"pack_hash"`, and `"pack_major"`.
  3. **Mixed-major manifests (`SF-426`)**: `ReleaseManifest::validate` checks only that every pack's `format` field is valid `MAJOR.MINOR` syntax (returning `"manifest"` on malformed strings like `"abc"` or `"1"`), allowing a single `manifest.json` to list both `"1.0"` and `"2.0"` packs for graceful upgrades. `VerifiedManifest::supported_packs` filters for `FORMAT_MAJOR`, and `VerifiedManifest::verify_pack` returns `UnsupportedPackFormat` (`"pack_major"`) if asked to verify a pack of another major version.
  4. **Ed25519 pre-hashed (`ED`) only and test vectors**: `ReleasePublicKey::parse` rejects non-`"RW"` public keys, and `verify_bytes(..., allow_legacy: false)` rejects unhashed `Ed` signatures and non-Ed25519 algorithms (including SLH-DSA keys, whose ~10.5 KB signatures also exceed `MAX_SIGNATURE_BYTES = 8 KiB`). Production release signing keys MUST be Ed25519 (`SF-426` / `SF-353`). Committed CLI interop vectors in `tests/vectors/` come from upstream `minisign` / `minisign-verify` v0.3.2 (key ID `E7620F1842B4E81F`, held by the upstream author, untrusted comment marked `wurda-test-key-do-not-trust`, never trusted outside tests).
  5. **Test-gated builder signing (`wurda-lexicon-builder`)**: `signing` (`MinisignKeyPair`, `sign_manifest`, `ed25519-dalek = "3.0"`, `blake2 = "0.11"`, `base64 = "0.22"`) is gated behind the non-default `test-signing` feature and used only with ephemeral throwaway keys generated in tests (`getrandom` dev-only). Production release signing belongs to `SF-388` (`wurda sign` using scrypt-encrypted minisign keys and refusing when `CI` is set).
- **Reason:** Prevents unverified manifests from exposing `next_key` or verifying packs, keeps the runtime reader small and `wasm32`-clean with Frank Denis's reference `minisign-verify` crate, avoids weak legacy or oversized signatures, and prevents raw-seed test signing helpers from entering default production builds.
- **Spec section:** `docs/spec.md` (Release manifest, Security, Limits), `wurda/docs/signing.md`, SF-383, SF-388, SF-426 (`SF-353`)
- **PR:** https://github.com/andskur/wurda-lexicon/pull/9

## 2026-12-17: Builder pipeline integration, rune key generation, exports, and real-pack size finding

- **Question:** How `wurda-lexicon-builder` integrates `wurda-alphabet` and `wurda-morphology`, formats SQLite/JSONL exports, and handles real Proto-Germanic extract findings.
- **Options:** Depend on sibling authoring features vs use `Alphabet::builtin()` and `Morphology::builtin()` (with optional `&Alphabet`/`&Morphology` injection on `BuildRequest`); ignore vs log real-extract spelling/form/size metrics against the proposed 5 MB pack target.
- **Choice:**
  1. **Sibling crate isolation (`SF-426`: `builtin()` vs `authoring`)**: Only `wurda-lexicon-builder` depends on `wurda-alphabet` (`95546d1e`) and `wurda-morphology` (`96005422`) via default features (`Alphabet::builtin` / `Morphology::builtin`, with `BuildRequest` injection for custom engines). `wurda-lexicon` remains pure, I/O-free, and `wasm32`-clean with zero dependency on either sibling engine.
  2. **Rune key generation, rule trace, and v1 upgrade `old_runes` (`SF-426`)**: Call `Alphabet::write` for each lemma (with `trace: true` to record fired rule IDs per pairing) and generated/overridden form across `[language.<lang>].pairings` (memoized per `(text, pairing)`), strip script separators, and record `<orthography>@<major>:<transliteration>` for main and alternative renderings alongside `orthography_majors` in `META`. Diff reports compute rule changes per pairing when rule packs match and explicitly report `"rule pack unchanged"` when rule pack versions match. When `alphabet_rule_pack` changes between a previous v1 `.wpk` pack and a new build, `old_runes` is decoded from `prev_pack`'s stored `rune_keys` via `Alphabet::from_transliteration_lenient` and only the new trace's fired rule IDs are listed because v1 `.wpk` packs do not store per-lemma rule traces.
  3. **Builder diagnostics, `morphology_error`, `Release` blocking, and Wiktionary comparison (`SF-426`)**: Separate blocking `error_counts` (`errors` only) from deduplicated `diagnostic_counts` (`diagnostics`: blocking + non-blocking). Distinct diagnostic codes cover `extract_hash`, `unmapped_record`, `unmatched_id`, `unsourced_fact`, `unreviewed_change`, `stale_change`, `unknown_class`, `morphology_error` (separating `Morphology::generate` and override errors from `form_difference`), `form_difference`, `uncompared_verb_slot`, `suffix_only_wiktionary_cell`, `spelling_error`, and `dangling_target` (including ambiguous exact-lemma etymology targets). `BuildMode::Release` blocks whenever unmatched, pending, or ambiguous ID records exist. Both `report.json` and `report.md` are always written before returning `BuildError::ReleaseBlocked`, and `wurda-lexicon-build` requires `--data-version` and `--build-date` and exits with code `2` on `ReleaseBlocked`. Etymology/descendant auto-resolution matches NFC normalized lemmas with leading `*` stripped (preserving case, diacritics, and hyphens). For Wiktionary form comparison, bare markers (`"-"`, `U+2014`, `U+2013`, `"?"`) are omitted from both exported `wiktionary_forms` and comparison, finite active Wiktextract verb rows infer `"present"`/`"past"` from table block order (reset at `table-tags`, treating imperative/passive as present and switching after the second `first-person.indicative.singular`), spurious `"active"`/`"subjunctive"` tags on Wiktextract participles (and `"active"` on infinitives) are ignored, any remaining untagged finite verb rows are tracked in `uncompared_verb_slots`, and hyphen-suffix forms (`-īs`, `-atō`, `-is`, etc.) expand strictly against sibling full forms in the same inflection cell (with sibling-less suffix cells tracked in `suffix_only_wiktionary_cells`). When diffing `gender`/`class`/`stems` Wiktionary sources across releases, `enwiktionary:<dump_date>:<page>` normalizes away `dump_date` so dump-date-only bumps are recorded in `source_date_updates` without marking entries changed. The `.jsonl.zst` extract checksum check runs before surfacing zstd/JSON decode errors on corrupt bytes, and `download_base_url` is validated upfront before step 1. A thin runner binary (`wurda-lexicon-build`) executes one-command builds here while the top-level `wurda build lexicon` CLI subcommand belongs to `SF-388`.
  4. **SQLite and JSONL exports**: Use `rusqlite = { version = "0.44", default-features = false, features = ["bundled"] }` (MIT) to write deterministic SQLite exports covering `meta`, `sources`, `entries` (with per-fact source/review JSON columns), `overrides`, `senses`, `glosses`, `forms`, `wiktionary_forms`, `etymology` (omitting `source_json`/`review_json` on `-1` prose rows to match JSONL `etymology_text` parity without inventing per-prose attribution), `descendants`, `names`, and `redirects`, using spec `Gender` values (`Masc`/`Fem`/`Neut`), `wiktextract` (`Ylonen, LREC 2022`) attribution, JSONL `meta` + sorted entry lines with attributed fact wrappers, and zstd `.zst` assets at `ZSTD_COMPRESSION_LEVEL = 3`.
  5. **Real `gem-pro-2026-10-01` dry-run metrics (`SF-426` / `SF-384`)**: Running `BuildMode::Preview` over the pinned `.jsonl.zst` (`5,764` records) yields `5,759` active entries, `7,784` senses, `175,171` generated forms, `1` `unmapped_record` (`huldą`), `4` ambiguous `unmatched_id` (`amliz` x2, `saigaz` x2), `551` without class, `97` unmapped classes, `48` `spelling_error`s (all parenthesized optional notation such as `beban(n)` / `tat(t)uraz`), `80` `morphology_error`s (`noun.root` ending mismatches and `verb.irreg` missing stems), `2` ambiguous `dangling_target`s (`130` blocking Release errors total), `4,662` `form_differences` (after verb-tense block inference, bare marker omission, suffix-lemma recognition, and sibling-cell suffix expansion, with `0` `uncompared_verb_slots` and `0` `suffix_only_wiktionary_cells`), and `2` unmapped Wiktextract tags. Total `.wpk` size is `115.6 MB` (`Etym` `91.9 MB` due to repeated inline `WiktionarySource`/`ReviewRecord` on descendant tree nodes, `Forms` `12.6 MB`, `Entries` `9.0 MB`, `Postings` `1.9 MB`, all 5 FSTs `293 KB`), while `.sqlite.zst` is `15.3 MB` and `.jsonl.zst` is `4.0 MB`. Flagged on `SF-426` for pack-size compaction before `SF-384`.
- **Reason:** Keeps runtime reader wasm32-clean and CI reproducible against pinned sibling commits, satisfies deterministic SQLite/JSONL/diff-report outputs, and surfaces concrete data-cleanup and pack-size numbers for `SF-384` and `SF-426` without breaking the frozen v1 pack layout.
- **Spec section:** `docs/spec.md` (Requirements, Builder, Exports, Diff report, Builder config, Errors), SF-381, SF-426
- **PR:** https://github.com/andskur/wurda-lexicon/pull/10
