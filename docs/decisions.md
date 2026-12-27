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
- **Spec section:** `docs/spec.md` (Pack format, Errors)
- **PR:** https://github.com/andskur/wurda-lexicon/pull/4 (and https://github.com/andskur/wurda/pull/6)

## 2026-12-17: Indexed-blob layout for ENTRIES, FORMS, ETYM, and STRINGS

- **Question:** How `ENTRIES`, `FORMS`, `ETYM`, and `STRINGS` are laid out so individual records can be accessed in O(1) without `unsafe` code or re-validating an entire section per lookup.
- **Options:** Single root `rkyv` `Vec` per section (requiring full-section `bytecheck` on every lookup unless `unsafe` is used) vs an offset-indexed blob array with independent per-entry `rkyv` archives.
- **Choice:** Use `[count: u32 LE][offsets: [u32 LE; count + 1]][concatenated payloads]` for `STRINGS`, `ENTRIES`, `FORMS`, and `ETYM`. Each item in `ENTRIES`, `FORMS`, and `ETYM` is an independent `rkyv` archive validated via `bytecheck` at `Pack::open`; `STRINGS` is validated once for monotonic offsets and UTF-8 boundaries.
- **Reason:** Enables safe O(1) per-entry access under `#![forbid(unsafe_code)]` while keeping full-section validation at open fast.
- **Spec section:** `docs/spec.md` (Pack format, Non-functional)
- **PR:** https://github.com/andskur/wurda-lexicon/pull/4 (and https://github.com/andskur/wurda/pull/6)

## 2026-12-17: Varint posting encoding, lemma sentinel, and gloss sense flag

- **Question:** Exact binary layout of posting lists in `POSTINGS` and the meaning of `secondary` and `flags` per FST index.
- **Options:** Fixed-width 12-byte tuples vs LEB128 varint triples; separate posting format per index vs one shared triple format.
- **Choice:** Each posting list in `POSTINGS` starts with `count` (LEB128 `u32`), followed by `count` triples of LEB128 `u32` values `(entry_idx, secondary, flags)`. In `FST_FORM` and `FST_RUNEKEY`, `secondary` holds the zero-based `FormRow` index (with `u32::MAX` = `LEMMA_POSTING_SLOT` marking a lemma-level rune key) and `flags` carries the `FormOrigin` discriminant. In `FST_GLOSS`, `secondary` holds the sense index and `flags` bit `0` (`1`) marks the entry's first sense.
- **Reason:** One compact shared varint encoding serves all four posting-backed FST indexes.
- **Spec section:** `docs/spec.md` (Pack format, Folding and search)
- **PR:** https://github.com/andskur/wurda-lexicon/pull/4 (and https://github.com/andskur/wurda/pull/6)

## 2026-12-17: Explicit rkyv format features and postcard for META

- **Question:** Which `rkyv` format-control features are pinned for cross-platform packs, and which serialization format encodes `META`.
- **Options:** Implicit default `rkyv` features vs explicitly pinning `little_endian`, `unaligned`, and `pointer_width_32`; `rkyv` vs `postcard` for `META`.
- **Choice:** Pin `rkyv = "0.8.18"` with `default-features = false` and features `["std", "bytecheck", "little_endian", "unaligned", "pointer_width_32"]`, and serialize `PackMeta` in `META` with `postcard = "1.2.0"` (`default-features = false`, `features = ["use-std"]`).
- **Reason:** Pinning `little_endian`, `unaligned`, and `pointer_width_32` guarantees byte-identical archives and safe `rkyv::access` across 32-bit (`wasm32`) and 64-bit hosts regardless of `Arc<[u8]>` slice alignment, while `postcard` avoids `heapless` advisories and matches the spec proposal.
- **Spec section:** `docs/spec.md` (Pack format, Open points)
- **PR:** https://github.com/andskur/wurda-lexicon/pull/4 (and https://github.com/andskur/wurda/pull/6)

## 2026-12-17: Zero unsafe reader, eager NAMES/REDIRECTS, and validation split vs 20 ms budget

- **Question:** Whether `wurda-lexicon` uses `unsafe` for archived access, how `NAMES` and `REDIRECTS` are accessed after open, and which checks run at `Pack::open` vs `Pack::verify` / `Pack::verify_bytes` given the `< 20 ms` phone open budget and untrusted-FST safety.
- **Options:** Audited `unsafe` access after open vs `#![forbid(unsafe_code)]`; streaming all 5 FSTs and decoding all posting lists during `Pack::open` vs running CRC32C FST verification + `bytecheck` at `open` and full FST stream/SHA-256 verification in `verify`/`verify_bytes`.
- **Choice:** Keep `#![forbid(unsafe_code)]` across the workspace. Deserialize `NAMES` and `REDIRECTS` (verified sorted) once into owned vectors during `Pack::open`. At `Pack::open`, validate header, bounds, alignment, `META`, `STRINGS`, `ENTRIES`/`FORMS`/`ETYM` (`bytecheck`, `affix` only on `Pos::X`, strictly pre-order `descendants`), `POSTINGS`, and all five FST headers and CRC32C checksums (`as_fst().verify()`). Move full SHA-256 section checks into `Pack::verify_bytes(&[u8])` (callable before `open` without parsing FST/rkyv) and `Pack::verify(&self)` (which also runs full `FST_ID` and posting-FST stream/offset checks). Because a crafted FST with a valid CRC32C checksum can still panic inside `fst` traversal, callers MUST verify the release signature and whole-pack hash (or `Pack::verify_bytes`) before calling `Pack::open`.
- **Reason:** Release benchmark on a 5.45 MiB (3,600-entry) synthetic pack measured `open = 2.31 ms`, `verify_bytes = 2.70 ms`, and `verify = 3.94 ms` (well within the 20 ms open budget) while preserving zero `unsafe` and an explicit untrusted-pack verification boundary.
- **Spec section:** `docs/spec.md` (Non-functional, Pack format, Security, Testing and acceptance)
- **PR:** https://github.com/andskur/wurda-lexicon/pull/4 (and https://github.com/andskur/wurda/pull/6)

## 2026-12-17: Entry model provenance, descendant tree representation, and FormHit shape

- **Question:** How `descendants` trees, per-fact provenance on grammar/etymology fields, and lemma vs form rune-key hits (`FormHit`) are typed in v1.
- **Options:** Recursive `Vec<DescendantNode>` vs pre-order `parent_index: Option<u32>`; optional vs required `source` and `review` on etymology/descendant edges; synthetic `"lemma"` slot on `FormHit` vs explicit `HitKind` enum.
- **Choice:**
  1. Store `descendants` as a pre-order `Vec<DescendantNode>` with `parent_index: Option<u32>` (`parent_index < index`, validated at `Pack::open`) so arbitrary tree depth needs no recursive `rkyv` bounds.
  2. Require `source` and `review` on `gender`, `class`, `stems` (via `Fact<T>`), `FormOverride`, `EtymologyLink`, and `DescendantNode`, and require `review` on `NameData`. Enforce `affix.is_some() => pos == Pos::X` in both writer and reader.
  3. Type `FormHit` as `{ entry, form, kind: HitKind }` (`HitKind::Lemma` vs `HitKind::Form { slot, origin }`), requesting a Lexicon spec Rust API update; final public search/lookup ergonomics remain owned by the reader search stage (and `fst` `levenshtein` is deferred to that stage).
- **Reason:** Enforces "refuse a fact without a source" and per-fact review in the type system, keeps `rkyv` validation stack-safe, and separates lemma rune-key matches from inflected form matches.
- **Spec section:** `docs/spec.md` (Requirements, Entry model, Interfaces)
- **PR:** https://github.com/andskur/wurda-lexicon/pull/4 (and https://github.com/andskur/wurda/pull/6)

## 2026-12-17: Align sha2 on 0.11 across all Wurda engines

- **Question:** Which `sha2` major version `wurda-lexicon` uses alongside `wurda-alphabet` and `wurda-morphology`.
- **Options:** Keep `sha2 = "0.10"` vs align on `sha2 = "0.11"`.
- **Choice:** Use `sha2 = "0.11"` in `Cargo.toml` workspace dependencies.
- **Reason:** Matches `wurda-alphabet` and `wurda-morphology` so the builder (builder) and SDK do not compile two `sha2`/`digest` dependency trees.
- **Spec section:** `docs/spec.md` (Architecture)
- **PR:** https://github.com/andskur/wurda-lexicon/pull/4 (and https://github.com/andskur/wurda/pull/6)

## 2026-12-17: Pinned extract format, streaming gzip/zstd, and CLI/release ownership

- **Question:** How the pinned Proto-Germanic extract is configured, compressed, streamed, and wired into the CLI and release workflow.
- **Options:** Uncompressed `.jsonl` in `sources/gem-pro.yaml` vs spec's `config/build.toml` `[source]` pinning `gem-pro-2026-10-01.jsonl.zst`; deferring streaming compression vs implementing `flate2` + `zstd` in `wurda-lexicon-builder`.
- **Choice:**
  1. Pin the extract in `wurda-lexicon-data/config/build.toml` under `[source]`, `[language.gem-pro]`, and `[release]` matching `docs/spec.md`, pinning `gem-pro-2026-10-01.jsonl.zst` with both `extract_sha256` (transport `.jsonl.zst` SHA-256) and `extract_content_sha256` (uncompressed canonical sorted JSONL SHA-256, verified after decompression). Reject unknown fields with `#[serde(deny_unknown_fields)]` and require 64 lowercase hex characters on both SHA fields.
  2. Pin `zstd = { version = "=0.13.6", default-features = false }` (bundled `zstd-sys = 2.2.0+zstd.1.6.0`, no `pkg-config`, no `legacy`/`arrays`/`zdict_builder`) and `ZSTD_COMPRESSION_LEVEL = 3` for `extract_gz_to_zst` / `extract_gz_to_zst_streams` (streaming `flate2::read::MultiGzDecoder` input to atomic sibling-temp-file zstd output), `open_extract_reader` (`.jsonl` and `.jsonl.zst`), `BuildConfig::verify_pinned_extract`, and allocation-free bounded line reading (`MAX_JSONL_LINE_BYTES = 16 MiB`).
  3. Skip raw-dump non-entry/redirect lines lacking matching `lang_code` cleanly, and sort `etymology_number` numerically (`Absent < Num(u64) < Text`) before tie-breaking on raw line bytes.
  4. CLI wiring (`wurda data extract`) moves to `wurda`, and uploading `gem-pro-2026-10-01.jsonl.zst` as a `wurda-lexicon-data` release asset moves to the release preparation checklist.
- **Reason:** Keeps `wurda-lexicon-builder` aligned with `docs/spec.md`, guarantees deterministic uncompressed content checks across platforms even if zstd frame headers change across encoder versions, prevents OOM on malformed lines, ensures deterministic stable ID ordering, and keeps CLI/publish tasks separated.
- **Spec section:** `docs/spec.md` (Upstream data, Builder config, Security, Delivery)
- **PR:** https://github.com/andskur/wurda-lexicon/pull/6 (and https://github.com/andskur/wurda-lexicon-data/pull/3, follow-up `config/build.toml` PR for `extract_content_sha256`)

## 2026-12-17: Wiktextract import mapping, provenance, and edge-case rules

- **Question:** How `import_jsonl` handles real 2026-10-01 Kaikki extract quirks: `pron.full` deferral, `ncog`/`noncog`, bare `unc`, `cog` positional args, `raw_glosses` fallback, `gem-conj-st-j` stems, `noun.root` review flags, sense ID numbering, and Wiktionary URL/revision attribution.
- **Options:** Emitting `pron.full` before Morphology defines it vs reporting it in `unmapped_classes`; mapping `ncog` to `Cognate` vs skipping it; dropping bare `{{unc|gem-pro}}` vs preserving an uncertain link marker with `term: None`; keeping raw sense indices with gaps vs numbering kept senses sequentially.
- **Choice:**
  1. Map `noun` and `name` (`Pos::Propn`) through `map_noun_class` (supporting `m-p`, `f-p`, `n-p` plurale tantum genders and untagged `gem-decl-noun` -> `noun.root`, while flagging those entries in `ImportReport::needs_override_review` for builder review), `adj`/`det`/`num` through `map_adj_class`, and `verb` through `map_verb_class` (`gem-conj-wk1..4`, `gem-conj-st`, `gem-conj-st-j`, `gem-conj-pp`, `gem-conj-irreg`). Report `gem-conj-wk1-j`, `gem-conj-wk3-j`, `gem-conj-wk-nosuff`, `gem-decl-pron-hwaz`/`gem-decl-num-pron` (`pron.full` deferred until pronoun table integration), dual-template entries, and missing-gender nouns in `ImportReport::unmapped_classes` with `class: None`.
  2. Extract positional stems from `gem-conj-st` (4 args), `gem-conj-st-j` (4 args), and `gem-conj-pp` (3 args) only when all positional args are present; incomplete positional stems are recorded in `ImportReport::stem_warnings` (never compacted/shifted), and multi-template entries are recorded in `ImportReport::multi_template_entries`.
  3. Skip `ncog`/`noncog` templates cleanly and count them in `ImportReport::skipped_non_cognates` (`154` skipped on the 5,764-record `gem-pro` extract, matching spec alignment, which tracks adding a non-cognate relation to the spec). Record bare/descriptive `{{unc|gem-pro}}` / `{{unc|gem-pro|disputed}}` as `EtymologyRelation::Uncertain` markers with `term: None` and any descriptive note in `gloss` (never setting a non-term placeholder in `term`). For `cog`, resolve `term` via `arg 2 -> arg 3 -> tr` and `gloss` via `t -> gloss -> arg 4`; for `inh`/`der`/`bor`, resolve `term` via `arg 3 -> arg 4 -> tr`.
  4. Reject entries with zero English glosses (such as `huldą` tagged `no-gloss`), oversized lines (`> 16 MiB`), or invalid UTF-8 lines into `ImportReport::unmapped` with an explicit reason so `imported.len() + unmapped.len() == total_records`. Number kept senses sequentially (`s1`, `s2`, ...) and fall back to `raw_glosses` when `glosses` is empty.
  5. Percent-encode Wiktionary URL paths (`percent_encode_wiki_path`, spaces as `_`), and use `dump_date` (`"2026-10-01"`) in place of a revision ID because Kaikki extracts omit Wiktionary `revision_id`.
  6. Promote descendant children across language-group header nodes that lack `word` or `lang_code`, and filter Wiktionary form rows tagged `table-tags`, `inflection-template`, `class`, `alternative`, `canonical`, or `error-unrecognized-form`.
- **Reason:** Matches `wurda-morphology/docs/class-census.md`, guarantees every record in the pinned extract is either imported with valid Morphology-aligned data or listed with a reason, and avoids corrupting positional stems or non-cognate links.
- **Spec section:** `docs/spec.md` (Upstream data, Mapping from the extract, Testing and acceptance)
- **PR:** https://github.com/andskur/wurda-lexicon/pull/6 (and https://github.com/andskur/wurda-lexicon-data/pull/3)

## 2026-12-17: Stable ID map TSV schema, slug edge cases, duplicate-key handling, and re-import guardrails

- **Question:** Exact TSV encoding for `ids/<lang>.tsv`, POS representation in `(page, pos, etymology_number)` matching, slug normalization beyond the examples in `docs/spec.md`, handling duplicate keys (`amliz`, `saigaz`) and unmapped records (`huldą`), and preventing split-minting on upstream page renames.
- **Options:** Headerless TSV vs explicit header row; matching on collapsed UD `Pos` vs raw Wiktextract `pos`; auto-matching duplicate keys via gloss sorting vs holding them for curation; minting new IDs alongside unmatched active rows vs holding new keys until unmatched rows are resolved.
- **Choice:**
  1. **TSV schema (`ids/<lang>.tsv`)**: Serialize sorted lexicographically by `id` with an explicit 7-column header `id\tlemma\tpos\tpage\tetymology_number\tstate\tdate`, encoding `state` as `active`, `redirect:<target_id>`, or `retired`. Enforce `#[serde(deny_unknown_fields)]`, valid calendar `YYYY-MM-DD` dates, rejection of control characters (`\t`, `\n`, `\r`, `\0`), duplicate IDs, retired ID reuse (`max_n` scanned across all active, redirected, and retired rows), and redirect cycles/dangling/retired targets.
  2. **Hold-new-when-unmatched guardrail (`AssignMode::HoldNewWhenUnmatched`)**: When a re-import leaves any existing active ID unmatched (`report.unmatched`), `assign_ids` mints zero new IDs and holds incoming new keys in `report.pending_new` until the unmatched entries are resolved via `move_entry`, `merge_or_redirect`, or `retire` (or explicitly overridden via `AssignMode::AllowNewWithUnmatched`). Both `assign_ids` and `merge_or_redirect` apply all validations before committing state so failed calls mutate nothing.
  3. **Duplicate keys (`amliz`, `saigaz`) and unmapped records (`huldą`)**: Keys appearing more than once in an extract or active map (`Reconstruction:Proto-Germanic/amliz` noun x2 and `Reconstruction:Proto-Germanic/saigaz` adj x2 in `2026-10-01`) are never auto-matched or auto-minted; all affected records are held in `report.ambiguous_records` for manual curation, and `PackWriter::write` rejects any unassigned (`id == ""`) or invalid `<lang>/<slug>-<n>` entry. Record `huldą` (noun, extract line `2479`) was skipped at import (`"no English glosses in senses"`) and therefore has no ID map row. The resulting initial map (`wurda-lexicon-data/ids/gem-pro.tsv`) assigns `5,759` active Proto-Germanic IDs dated `2026-10-30`.
  4. **Parked for maintainer confirmation before the first data release**:
     - Trimming leading/trailing hyphens in `lemma_slug` (affecting `187` rows such as `ana-1..3`, `az-1..4`, `bi-2`, merging affixes with stems into one numeric counter).
     - `"entry"` fallback for slugs with no ASCII alphanumeric characters after normalization (including standalone `ð`, `ß`, `ŋ`, `ʀ`).
     - Characters not covered explicitly in `docs/spec.md`: `ð`, `ß`, `ŋ`, `ʀ` mapping to hyphens, and subscript `₂` (preserved by NFD) mapping to a hyphen (turning `hē₂r` into `he-r-1` and `Wē₂landuz` into `we-landuz-1`).
     - Matching `ImportKey::pos` on raw Wiktextract `pos` strings (`prefix` vs `suffix`) rather than mapped UD `Pos`, plus the curation/disambiguation strategy for `amliz` (x2) and `saigaz` (x2).
     - **Gate**: `wurda-lexicon-data/ids/gem-pro.tsv` must NOT ship in the first data release until the maintainer confirms these parked choices.
- **Reason:** Prevents silent ID swaps on upstream gloss edits, prevents minting duplicate IDs when upstream pages move, enforces strict transactional and graph invariants, and keeps provisional slug/disambiguation rules clearly gated before IDs freeze at the first data release.
- **Spec section:** `docs/spec.md` (Stable IDs, Repositories, Testing and acceptance)
- **PR:** https://github.com/andskur/wurda-lexicon/pull/7 (and https://github.com/andskur/wurda-lexicon-data/pull/5)

## 2026-12-17: Curated YAML parser, schemas, curated-entry ID registration, and spec divergences

- **Question:** How `wurda-lexicon-builder` parses curated YAML safely under `docs/spec.md` security rules, how `entry.add` and `entry.move` interact with `IdMap`, how Preview vs Release handle unsourced/unreviewed/stale changes, and which curated-layer divergences from `docs/spec.md` are recorded for spec alignment.
- **Options:** Leaving `review.set` / `gloss.replace` without `expect` vs pinning values for stale detection; failing Preview on unsourced facts vs skipping and reporting them; keeping free-text Wiktionary curated sources vs allowing only `works.yaml` + inscriptions; deferring `schemas/config.schema.json` to the builder stage.
- **Choice:**
  1. **YAML parser & Draft 2020-12 JSON Schemas**: Use `serde-saphyr = "3.1"` (`default-features = false`, `features = ["deserialize"]`) paired with a `granit-parser` event pre-scan and a 1 MiB (`MAX_CURATED_YAML_BYTES`) file cap, rejecting ALL YAML tags (including core tags like `!!str`), anchors, aliases, merge keys (`<<`), duplicate keys, multi-document streams, and unknown fields (`#[serde(deny_unknown_fields)]`). Ship Draft 2020-12 JSON Schemas in `schemas/works.schema.json`, `schemas/reviewers.schema.json`, and `schemas/curated.schema.json` (validated in tests via dev-dependency `jsonschema = "0.18"`). `schemas/config.schema.json` (for `config/build.toml`) is deferred to the builder stage.
  2. **Canonical spec operations & `IdMap` integration**: Support `entry.add` (requiring `sources` in both schema and Rust), `entry.move`, `entry.retire`, `gloss.add`, `gloss.replace`, `gloss.remove`, `class.set`, `gender.set`, `stems.set`, `overrides.set`, `etymology.add`, `etymology.remove`, `descendant.add`, `name.set`, and `review.set` with single canonical enum spellings (`Masc`/`Fem`/`Neut`, `name`/`element`, `form`/`addition`/`defective`/`full_table`). Require `term` on `etymology.remove`. `apply_curated_on_import` applies lifecycle ops (`entry.move`, `entry.retire`) in Phase 1, rejects split collisions where both old and moved pages exist, re-runs `IdMap::assign_ids` so newly unblocked or still-held pending entries surface in `ApplyReport`, and commits `id_map` **only** in `BuildMode::Release` (Preview runs against a scratch copy and never mutates the caller's `IdMap`). `IdMap::register_curated` records `entry.add` IDs using `build_date` (or explicit review date) and raw Wiktextract POS vocabulary.
  3. **curated-layer divergences logged and recorded on spec alignment**:
     - `review.set` requires `expect` (`ReviewExpect`), so the literal example in `docs/spec.md` must include `expect:` to parse.
     - `gloss.replace` and `gloss.remove` both require non-empty `expect`.
     - `entry.move` supports optional `new_lemma`, `new_pos`, and `new_etymology_number` alongside `new_page`.
     - `gloss.add` adds `new_sense: bool` (default `false`) so missing target senses report stale unless `new_sense: true` is explicit.
     - `BuildMode::Preview` skips applying unsourced curated facts and records them in `ApplyReport::unsourced` (`code = "unsourced_fact"`) rather than emitting unsourced facts, while `BuildMode::Release` stops.
     - `CuratedSource::Wiktionary` (free-text Wiktionary curated citation) is removed; curated changes cite only `{ work, locator }` or `{ inscription }`.
     - `CuratedError::code()` adds `"curated_invalid"` (including `InvalidReview` catalog/field errors) alongside `docs/spec.md` Builder error codes (`"unsourced_fact"`, `"unreviewed_change"`, `"stale_change"`, `"unmatched_id"`).
     - `schemas/config.schema.json` is deferred to the builder stage; `WorkEntry.year` is `u16`, `ReviewerEntry.name` is optional (key-only consented verifiers), and any present `by` key is checked against `reviewers.yaml` regardless of status.
  4. **`wurda-lexicon-data` seed scope**: Ship empty typed catalogs (`sources/works.yaml` `works: {}`, `reviewers.yaml` `reviewers: {}`) and `curated/README.md`, keeping `curated/gem-pro/` clean until builder morphology integration and human sign-off.
- **Reason:** Eliminates C-transpiled `unsafe-libyaml`, prevents silent drift on reviewed/replaced facts, protects `IdMap` from Preview mutations and split-page ID collisions, keeps schemas aligned with Rust deserialization, and explicitly documents all spec divergences for spec alignment.
- **Spec section:** `docs/spec.md` (Curated layer, Builder, Security, Errors, Repositories, Testing and acceptance)
- **PR:** https://github.com/andskur/wurda-lexicon/pull/8 (and https://github.com/andskur/wurda-lexicon-data/pull/6)

## 2026-12-17: Signed release manifests and pure-Rust minisign Ed25519 verification

- **Question:** Which pure-Rust crates, type guarantees, and minisign algorithm policies `wurda-lexicon` and `wurda-lexicon-builder` use for `manifest.json` verification and offline/test signing.
- **Options:** Custom Ed25519/minisign parser vs `minisign-verify` (`0.3`, MIT, zero deps) in reader + `ed25519-dalek` (`3.0`) + `blake2` (`0.11`) + `base64` (`0.22`) in builder; permitting legacy unhashed `Ed` or post-quantum signatures vs enforcing pre-hashed Ed25519 (`ED`) only; always compiling raw-seed signing vs feature-gating it.
- **Choice:**
  1. **Reader verification (`wurda-lexicon`, wasm32-compatible)**: Use `minisign-verify = "0.3"` (`#!forbid(unsafe_code)`-compatible, zero external deps) and `serde_json` to parse `ReleaseManifest` (`manifest_format = 1`, ordered `DataVersion` `YYYY.MM.DD-N` with `year >= 1`, `min_sdk`, `packs`, private `next_key`) with `#[serde(deny_unknown_fields)]`, strict HTTPS URLs (rejecting control chars, whitespace, and authority userinfo `@`), bounded sizes (`MAX_MANIFEST_BYTES = 256 KiB`, `MAX_SIGNATURE_BYTES = 8 KiB`), semver `min_sdk` enforcement (allowing pre-release/build suffixes on `current_sdk`), and single-pass `Pack::open` + `pack.verify` + `META` cross-checks (`data_version` and `languages`).
  2. **Verified vs unverified separation and spec error codes**: `VerifiedManifest::verify_and_parse` returns a `VerifiedManifest` newtype that retains the verifying key, and `verify_pack` + `next_key()` live exclusively on `VerifiedManifest`. A minimal `{ manifest_format }` probe runs before `#[serde(deny_unknown_fields)]` so future schema versions return `UnsupportedSchemaVersion` (`"incompatible"`). `ManifestError::code()` returns the `wurda` pack-update codes `"incompatible"`, `"manifest"`, `"signature"`, `"pack_hash"`, and `"pack_major"`.
  3. **Mixed-major manifests (pending spec review)**: `ReleaseManifest::validate` checks only that every pack's `format` field is valid `MAJOR.MINOR` syntax (returning `"manifest"` on malformed strings like `"abc"` or `"1"`), allowing a single `manifest.json` to list both `"1.0"` and `"2.0"` packs for graceful upgrades. `VerifiedManifest::supported_packs` filters for `FORMAT_MAJOR`, and `VerifiedManifest::verify_pack` returns `UnsupportedPackFormat` (`"pack_major"`) if asked to verify a pack of another major version.
  4. **Ed25519 pre-hashed (`ED`) only and test vectors**: `ReleasePublicKey::parse` rejects non-`"RW"` public keys, and `verify_bytes(..., allow_legacy: false)` rejects unhashed `Ed` signatures and non-Ed25519 algorithms (including SLH-DSA keys, whose ~10.5 KB signatures also exceed `MAX_SIGNATURE_BYTES = 8 KiB`). Production release signing keys MUST be Ed25519 (production key setup and spec alignment). Committed CLI interop vectors in `tests/vectors/` come from upstream `minisign` / `minisign-verify` v0.3.2 (key ID `E7620F1842B4E81F`, held by the upstream author, untrusted comment marked `wurda-test-key-do-not-trust`, never trusted outside tests).
  5. **Test-gated builder signing (`wurda-lexicon-builder`)**: `signing` (`MinisignKeyPair`, `sign_manifest`, `ed25519-dalek = "3.0"`, `blake2 = "0.11"`, `base64 = "0.22"`) is gated behind the non-default `test-signing` feature and used only with ephemeral throwaway keys generated in tests (`getrandom` dev-only). Production release signing belongs to `wurda` (`wurda sign` using scrypt-encrypted minisign keys and refusing when `CI` is set).
- **Reason:** Prevents unverified manifests from exposing `next_key` or verifying packs, keeps the runtime reader small and `wasm32`-clean with Frank Denis's reference `minisign-verify` crate, avoids weak legacy or oversized signatures, and prevents raw-seed test signing helpers from entering default production builds.
- **Spec section:** `docs/spec.md` (Release manifest, Security, Limits), `wurda/docs/signing.md`, production key setup
- **PR:** https://github.com/andskur/wurda-lexicon/pull/9

## 2026-12-17: Builder pipeline integration, rune key generation, exports, and real-pack size finding

- **Question:** How `wurda-lexicon-builder` integrates `wurda-alphabet` and `wurda-morphology`, formats SQLite/JSONL exports, and handles real Proto-Germanic extract findings.
- **Options:** Depend on sibling authoring features vs use `Alphabet::builtin()` and `Morphology::builtin()` (with optional `&Alphabet`/`&Morphology` injection on `BuildRequest`); ignore vs log real-extract spelling/form/size metrics against the proposed 5 MB pack target.
- **Choice:**
  1. **Sibling crate isolation (`builtin()` vs `authoring`, pending spec alignment)**: Only `wurda-lexicon-builder` depends on `wurda-alphabet` (`95546d1e`) and `wurda-morphology` (`96005422`) via default features (`Alphabet::builtin` / `Morphology::builtin`, with `BuildRequest` injection for custom engines). `wurda-lexicon` remains pure, I/O-free, and `wasm32`-clean with zero dependency on either sibling engine.
  2. **Rune key generation, rule trace, and v1 upgrade `old_runes` (pending spec review)**: Call `Alphabet::write` for each lemma (with `trace: true` to record fired rule IDs per pairing) and generated/overridden form across `[language.<lang>].pairings` (memoized per `(text, pairing)`), strip script separators, and record `<orthography>@<major>:<transliteration>` for main and alternative renderings alongside `orthography_majors` in `META`. Diff reports compute rule changes per pairing when rule packs match and explicitly report `"rule pack unchanged"` when rule pack versions match. When `alphabet_rule_pack` changes between a previous v1 `.wpk` pack and a new build, `old_runes` is decoded from `prev_pack`'s stored `rune_keys` via `Alphabet::from_transliteration_lenient` using the `OrthographyProfile.script` resolved from `Alphabet::orthography_profiles()`, and only the new trace's fired rule IDs are listed because v1 `.wpk` packs do not store per-lemma rule traces.
  3. **Builder diagnostics, `morphology_error`, `Release` blocking, and Wiktionary comparison (pending spec review)**: Separate blocking `error_counts` (`errors` only) from deduplicated `diagnostic_counts` (`diagnostics`: blocking + non-blocking, always including every `form_difference`, `uncompared_verb_slot`, `suffix_only_wiktionary_cell`, and distinct ambiguous `unmatched_id` in both `Preview` and `Release`). Distinct diagnostic codes cover `extract_hash`, `unmapped_record`, `unmatched_id`, `unsourced_fact`, `unreviewed_change`, `stale_change`, `unknown_class`, `morphology_error` (separating `Morphology::generate` and override errors from `form_difference`), `form_difference`, `uncompared_verb_slot`, `suffix_only_wiktionary_cell`, `spelling_error`, and `dangling_target` (including ambiguous exact-lemma etymology targets). `BuildMode::Release` blocks whenever unmatched, pending, ambiguous ID records, `uncompared_verb_slot`, or `suffix_only_wiktionary_cell` diagnostics exist (with comparison gates evaluated after step 6). Both `report.json` and `report.md` are always written before returning `BuildError::ReleaseBlocked`, and `wurda-lexicon-build` requires `--data-version` and `--build-date` and exits with code `2` on `ReleaseBlocked`. Etymology/descendant auto-resolution matches NFC normalized lemmas with leading `*` stripped (preserving case, diacritics, and hyphens). For Wiktionary form comparison, bare markers (`"-"`, `U+2014`, `U+2013`, `"?"`) are omitted from both exported `wiktionary_forms` and comparison, finite active Wiktextract verb rows infer `"present"`/`"past"` from table block order (reset at `table-tags`, treating imperative and passive as present and switching after the second `first-person.indicative.singular`), and those inferred `"present"`/`"past"` tags are also carried into the exported `wiktionary_forms` in `.wpk`, SQLite (`29,390` finite past verb rows on `gem-pro`), and JSONL without modifying frozen v1 schemas. Spurious `"active"`/`"subjunctive"` tags on Wiktextract participles (and `"active"` on infinitives) are ignored, any remaining untagged finite verb rows are tracked in `uncompared_verb_slots`, suffixal lemmas (`-*`) retain leading `-` as full forms, and abbreviated ending shorthands expand against sibling full forms in the same inflection cell via optional `sibling_suffix_pairs` / `sibling_suffix_endings` in `LanguageConfig` (`schemas/config.schema.json`), with a backward-compatible `"gem-pro"` fallback when omitted (`sibling_suffix_pairs = [["ijas", "īs"]]`, `sibling_suffix_endings = ["asuh", "as", "ą", "į", "ų"]`) and zero fallback for other languages. When diffing `gender`/`class`/`stems` Wiktionary sources across releases, `enwiktionary:<dump_date>:<page>` normalizes away `dump_date` so dump-date-only bumps are recorded in `source_date_updates` without marking entries changed. The `.jsonl.zst` extract checksum check runs before surfacing zstd/JSON decode errors on corrupt bytes, and `download_base_url` is validated upfront before step 1 using a local `is_valid_https_url` helper in `wurda-lexicon-builder` so `wurda-lexicon`'s manifest public API stays unchanged. A thin runner binary (`wurda-lexicon-build`) executes one-command builds here while the top-level `wurda build lexicon` CLI subcommand belongs to `wurda`.
  4. **SQLite and JSONL exports**: Use `rusqlite = { version = "0.44", default-features = false, features = ["bundled"] }` (MIT) to write deterministic SQLite exports covering `meta`, `sources`, `entries` (with per-fact source/review JSON columns), `overrides`, `senses`, `glosses`, `forms`, `wiktionary_forms`, `etymology` (omitting `source_json`/`review_json` on `-1` prose rows to match JSONL `etymology_text` parity without inventing per-prose attribution), `descendants`, `names`, and `redirects`, using spec `Gender` values (`Masc`/`Fem`/`Neut`), `wiktextract` (`Ylonen, LREC 2022`) attribution, JSONL `meta` + sorted entry lines with attributed fact wrappers, and zstd `.zst` assets at `ZSTD_COMPRESSION_LEVEL = 3`.
  5. **Real `gem-pro-2026-10-01` dry-run metrics (pre-release metrics)**: Running `BuildMode::Preview` over the pinned `.jsonl.zst` (`5,764` records) yields `5,759` active entries, `7,784` senses, `175,171` generated forms, `1` `unmapped_record` (`huldą`), `4` distinct ambiguous `unmatched_id` diagnostics (`amliz` x2, `saigaz` x2), `551` without class, `97` unmapped classes, `48` `spelling_error`s (all parenthesized optional notation such as `beban(n)` / `tat(t)uraz`), `80` `morphology_error`s (`noun.root` ending mismatches and `verb.irreg` missing stems), `2` ambiguous `dangling_target`s (`130` blocking errors in `Preview`; `4,658` blocking `Release` errors under `fail_on_unexplained_form_differences = true` once `unmatched_id` and `form_difference` are included), `4,524` `form_differences` (`0` `uncompared_verb_slots`, `0` `suffix_only_wiktionary_cells`), and `2` unmapped Wiktextract tags. Measured asset sizes are `115,440,088` bytes (`110.1 MiB` / `115.4 MB`) for `.wpk`, `19,442,255` bytes (`18.5 MiB` / `19.4 MB`) for `.sqlite.zst`, and `5,033,960` bytes (`4.8 MiB` / `5.0 MB`) for `.jsonl.zst`. Flagged for spec alignment for pack-size compaction before the first data release.
- **Reason:** Keeps runtime reader wasm32-clean and CI reproducible against pinned sibling commits, satisfies deterministic SQLite/JSONL/diff-report outputs, and surfaces concrete data-cleanup and pack-size numbers for the first data release and spec alignment without breaking the frozen v1 pack layout.
- **Spec section:** `docs/spec.md` (Requirements, Builder, Exports, Diff report, Builder config, Errors)
- **PR:** https://github.com/andskur/wurda-lexicon/pull/10

## 2026-12-17: Reader search API, redirect safety, etymology walks, and real-pack latencies

- **Question:** How `Pack::search`, `Pack::lookup`, FST Levenshtein typo search, and `Pack::walk_etymology` reconcile `docs/spec.md` (`Rust API` vs `Errors` and `Limits`), `FormHit` from v1, and the speed budget.
- **Options:** Return infallible `SearchResults` (ignoring `query_too_long`) vs return `Result<SearchResults, PackError>` enforcing `MAX_QUERY_CHARS = 64`; `fst::automaton::Levenshtein` DFA vs bounded early-exit DP scan over `fst_lemma`; unbounded recursion vs iterative bounded BFS `walk_etymology` with resolved attribution.
- **Choice:**
  1. **`Pack::search` returns `Result<SearchResults, PackError>` and `bounded_levenshtein` typo scan (pending spec review)**: Enforces `MAX_QUERY_CHARS = 64` with `PackError::QueryTooLong` (`query_too_long`), treats `limit == 0` as `DEFAULT_SEARCH_LIMIT = 20` and clamps `limit` to `MAX_SEARCH_LIMIT = 100`, and sets `truncated = true` whenever results exceed `limit` or internal scan caps (`MAX_PREFIX_SCAN = 2048`, `MAX_TYPO_KEY_SCAN = 16_384`, `MAX_GLOSS_CANDIDATES = 2048`) truncate candidates. In `SearchMode::Auto`, `has_pgmc_signal` routes Proto-Germanic queries (`*`, `þ`, `ð`, `ƕ`, `æ`, `ǫ`, `ŋ`, `ʀ`, `ƀ`, `ǥ`, `đ`, macrons, ogoneks, underdots, subscripts) to headword+form search only while allowing English accents/punctuation (`café`, `naïve`, `king’s`) to search English glosses. Gloss search drops stop words (falling back to the raw tokens when all query tokens are stop words), emits `-s`, `-es`, and `-ies -> -y` singular/plural stems (`horses -> horse`, `houses -> house`, `boxes -> box`, `berries -> berry`), and scores stemmed exact gloss matches cleanly at `900` (first sense) / `850` (other sense). Both typo length thresholds (`4..=7 -> 1` edit at `500`, `>= 8 -> 2` edits at `400`) and edit distances operate consistently in the folded key space (`þ -> th`, `ƕ -> hw`, `æ -> ae`, `ǫ -> o`, so `"þurisaz"` == `"thurisaz"` at `8` chars / `2` edits and `"ƕat"` == `"hwat"` at `4` chars / `1` edit), with single-edit digraph substitution (`th`/`hw`/`ae` <-> single char = cost `1`, so `"durisaz"` matches `"þurisaz"` in `1` edit) implemented via `bounded_levenshtein` (length filter `|key_len - query_len| <= max_edits` + early-exit 3-row DP over `fst_lemma` stream, avoiding `fst::automaton::Levenshtein`'s 25-73 ms / 60 MB DFA overhead on `64 x þ` and dropping `utf8-ranges`). Ties break by shorter lemma chars then ID (`1000`, `900`, `850`, `600..=699`, `600`, `550`, `500`, `400`).
  2. **Public reader API additions (`wurda-lexicon`)**: Alongside `Pack::entry(&self, id) -> Option<EntryView<'_>>`, add `Pack::lookup(&self, id) -> Result<EntryView<'_>, PackError>` (`NotFound`, `Retired`, `Archive` on redirect cycles/depth overflow at `MAX_REDIRECT_HOPS = 8`), `Pack::search`, `Pack::walk_etymology`, `Pack::resolve_source`, `Pack::resolve_review`, `EtymologyView::{resolved_links, descendants_tree, descendants_tree_bounded}`, `SearchQuery` (`SearchQuery::new`), `SearchMode`, `SearchResults`, `SearchHit`, `MatchKind`, `DEFAULT_SEARCH_LIMIT`, `MAX_SEARCH_LIMIT`, `EtymologyWalk`, `EtymologyStep`, `ResolvedSource`, `ResolvedReview`, `ResolvedEtymologyLink`, `ResolvedDescendant`, `MAX_ETYMOLOGY_WALK_DEPTH`, `MAX_ETYMOLOGY_WALK_NODES`, `MAX_ETYMOLOGY_WALK_DESCENDANTS`, `MAX_STEP_DESCENDANTS`, and `MAX_DESCENDANT_TREE_DEPTH`. Retain `FormHit { entry, form, kind: HitKind }` as frozen in v1.
  3. **Bounded, attribution-preserving `Pack::walk_etymology`**: Reconstructs `Arc<[ResolvedDescendant]>` iteratively directly from bounded `ArchivedDescendantNode` slices (`MAX_STEP_DESCENDANTS = 64` per step, `MAX_ETYMOLOGY_WALK_DESCENDANTS = 256` total walk cap, `MAX_DESCENDANT_TREE_DEPTH = 64`, and default `256` cap on `EtymologyView::descendants_tree`), avoiding double root-tree cloning, preserving ancestor-step descendants on deep walks (`guto-1`), and capping `ertho-2`'s `27,250` nodes cleanly. Runs 3-color DFS (`has_directed_cycle`) over the visited subgraph with typed `RedirectLookupError` matching so DAG diamonds (`guto-1`, `steuraz-1`) never misreport cycles, both direct and cross-branch cycles (`fanja-1`, `funhtijaz-1`, `B <-> C`) set `cycle_detected = true`, and corrupt archives propagate `PackError::Archive`. Bounds depth to `max_depth.min(MAX_ETYMOLOGY_WALK_DEPTH = 16)` and visited entries to `MAX_ETYMOLOGY_WALK_NODES = 256`.
  4. **Real Proto-Germanic pack latencies (`--release`)**: On the `5,759`-entry pack (`115.4 MB` uncompacted; `5,482` folded headword keys, keeping linear `bounded_levenshtein` at a `~0.4 to 0.7 ms` scan floor well under budget), `search("sword")` takes `0.74 ms` (7 hits including `swerdą` and `mēkijaz`), `search("swerda")` takes `0.56 ms`, genuine 1-typo `"swerdx"` takes `0.56 ms`, 2-typo `"thurasiz"` takes `0.72 ms`, worst-case `64 x þ` takes `0.43 ms`, `64`-char ASCII takes `0.40 ms`, `walk_etymology("gem-pro/swerda-1", 4)` takes `0.05 ms`, and bounded `walk_etymology("gem-pro/ertho-2", 4)` takes `1.18 ms` (`desc_nodes = 64`, `truncated = true`), all well under the `10 ms` budget. `Pack::open` takes `56.7 ms` on the `115.4 MB` pack pending pack format v2 `Etym` compaction.
- **Reason:** Matches the Lexicon error, ranking, and latency specs in pure `wasm32`-clean Rust (`#![forbid(unsafe_code)]`, zero I/O) without modifying the frozen v1 binary format.
- **Spec section:** `docs/spec.md` (Folding and search, Reader, Rust API, Errors, Limits, Testing)
- **PR:** https://github.com/andskur/wurda-lexicon/pull/11

## 2026-12-18: Lexicon Conformance Vectors and CI Contract

- **Question:** How should Lexicon reader, pack builder, search, etymology, and manifest signing conformance vectors be sourced, verified, regenerated, and gated in CI without modifying `crates/*/src/`?
- **Options:**
  1. Hand-maintain abbreviated field-level JSON assertions in Rust tests and reference `wurda-ci@main`.
  2. Build a split verbatim-plus-synthetic fixture (`tests/vectors/fixture/gem-pro-sample.jsonl` under CC BY-SA 4.0 plus strictly `test/synth-*` synthetic edge cases with `synthetic-test-work` / `fixture-test-reviewer`), compare full canonical JSON responses byte-for-byte with `#[serde(deny_unknown_fields)]` and an `--ignored` deterministic regenerator, use a fixed throwaway Ed25519 signing seed (`wurda-test-key-do-not-trust`), and pin `ci.yml` to an exact `wurda-ci` SHA.
- **Choice:** Option 2.
- **Reason:** Guarantees zero invented citations or fake sign-offs, records full canonical JSON outputs (with exhaustive field destructuring in conformance tests so new public fields fail to compile unless mapped) for entry/forms/etymology records, `resolve`/`lookup`, `search`, `by_lemma`/`by_form`/`by_rune_key`, `name_elements`, and manifest verification, uses a fixed `"conformance-fixture-1"` `builder_version` and `morphology_table_pack: None` so workspace version or morphology table bumps do not drift Lexicon vectors, and freezes redirect cycle lookups as `PackError::Archive` (`"pack_archive"`). `.github/workflows/ci.yml` pins `andskur/wurda-ci/.github/workflows/rust-ci.yml@a597275872ee16d328671014e26817f1cc8e2e0b` and runs `cargo test -p wurda-lexicon-builder -p wurda-lexicon --test conformance_vectors --all-features` on `ubuntu-latest`. This PR covers the Lexicon engine/reader portion of conformance vectors (with CLI JSON/conformance vectors tracked in `wurda#13`).
- **Spec section:** `docs/spec.md` (Pack format, Lookup, Search, Etymology, Signed releases and manifest, Testing)
- **PR:** https://github.com/andskur/wurda-lexicon/pull/12

## 2026-12-18: Dependabot configuration for private `wurda-ci` workflows and sibling path dependencies

- **Question:** How should `.github/dependabot.yml` handle `git_dependencies_not_reachable` on `andskur/wurda-ci` and `path_dependencies_not_reachable` on `../wurda-alphabet` and `../wurda-morphology`?
- **Options:**
  1. Keep `cargo` enabled in `.github/dependabot.yml` and store a broad personal-account PAT as a Dependabot `git` registry secret for `wurda-ci`.
  2. Ignore `andskur/wurda-ci*` under `github-actions`, and remove the root `cargo` update block while `Cargo.toml` uses sibling `path = "../..."` overrides (re-enabling `cargo` once engine crates are published to `crates.io`).
- **Choice:** Option 2.
- **Reason:** Dependabot's Cargo file fetcher aborts on unreachable relative `path = "../..."` dependencies before `ignore` rules are evaluated, so `cargo` updates cannot succeed while sibling path dependencies remain in `Cargo.toml`. Ignoring `andskur/wurda-ci*` keeps `github-actions` updates green without storing a broad PAT in Dependabot secrets, while shared workflow and sibling SHAs are updated explicitly.
- **Spec section:** Repository CI / Dependabot configuration

## 2026-12-18: Upgrade `jsonschema` to `0.66` and allow `MIT-0` in `deny.toml`

- **Question:** Should `wurda-lexicon` upgrade its workspace `jsonschema` dev-dependency alongside `wurda-alphabet` and `wurda-morphology` and allow `MIT-0` in `deny.toml`?
- **Options:**
  1. Keep `jsonschema = "0.18"` pinned.
  2. Upgrade to the latest stable `jsonschema` (`0.66.1`, `version = "0.66"`, `default-features = false`), migrate test helpers to `jsonschema::draft202012::new`, add `"MIT-0"` to `deny.toml`, and bump sibling `alphabet-ref` / `morphology-ref` pins.
- **Choice:** Option 2.
- **Reason:** Keeps schema validation aligned on Draft 2020-12 across all four Rust repos without enabling network/file resolvers (`default-features = false` omits `resolve-http`, `resolve-file`, `tls-aws-lc-rs`, and `idna`). Transitive `borrow-or-share` (via `referencing` -> `fluent-uri`) uses `MIT-0`, which is OSI-approved and more permissive than `MIT`.
- **Spec section:** Repository CI / Dependabot configuration, Curated YAML & Draft 2020-12 JSON Schemas

## 2026-12-18: Weekly `deps-update.yml` workflow for `Cargo.lock` while using sibling path overrides

- **Question:** How should third-party crate dependencies in `Cargo.lock` stay updated while `Cargo.toml` uses relative `path = "../..."` sibling overrides that block Dependabot's root `cargo` updater?
- **Options:**
  1. Wait until v0.1 crates are published to crates.io with no automated lockfile updates.
  2. Add a weekly `.github/workflows/deps-update.yml` workflow (plus `workflow_dispatch`) that checks out pinned sibling SHAs from `.github/workflows/ci.yml`, runs `cargo update --workspace` and `cargo upgrade --dry-run --incompatible --pinned` (from `cargo-edit`, since `cargo-outdated` fails when stripping relative path dependencies referenced in `[features]`), opens/updates a `chore(deps): weekly cargo update` PR on `deps/cargo-update`, and dispatches `ci.yml` on that branch.
- **Choice:** Option 2.
- **Reason:** Keeps transitive dependencies within semver up to date and surfaces semver-incompatible updates without broad credentials. Once the engine crates resolve from crates.io, drop the `path = "../…"` overrides, restore the root `cargo` block in `.github/dependabot.yml` of wurda and wurda-lexicon, and delete `deps-update.yml`.
- **Spec section:** Repository CI / Dependabot configuration

## 2026-12-19: Pack format 2.0 binary layout, shared descendant DAG, reference tables, and removal of rkyv

- **Question:** How should pack format 2.0 replace format 1.0 to bring the Proto-Germanic pack under 5,000,000 bytes losslessly while keeping deterministic output, zero `unsafe` in Wurda code, and fast random access?
- **Options:**
  1. Keep `rkyv` alongside format 1.0 compatibility or inside `NAMES` / `REDIRECTS`.
  2. Replace format 1.0 completely (format 1.0 was never published), define 16 required sections (`1..=16`), remove `rkyv` from both `wurda-lexicon` and `wurda-lexicon-builder`, encode all non-FST, non-`META` records with compact LEB128 varints, store strings/sources/reviews/descendant nodes by reference, chunk `STRINGS` and `ETYM_NODES` with stride 32, and delta-encode `POSTINGS` and `NAMES`.
- **Choice:** Option 2.
  1. **16 required sections (`1..=16`)**: Add `ETYM_NODES = 14` (chunked stride 32, block-compressed), `SOURCES = 15` (offset-indexed, block-compressed, keeping Wiktionary URLs explicitly rather than deriving them), and `REVIEWS = 16` (raw, eagerly decoded at `Pack::open`). Drop `rkyv` from `ENTRIES`, `FORMS`, `ETYM`, `NAMES`, and `REDIRECTS` so `rkyv` is removed completely from both crates.
  2. **Stride-32 chunked offset tables**: `STRINGS` and `ETYM_NODES` use `[count: u32 LE][stride: u32 LE (= 32)][chunk_offsets: [u32 LE; ceil(count / 32) + 1]][chunks]`, with each item prefixed by `byte_len: vu32`. This cuts offset tables from roughly 1.95 MB (62 blocks) to roughly 60 KB (3 blocks), reducing both size and cache pressure on the 64-block reader cache (2 MiB max).
  3. **Single string pool and rune keys**: Every string in the pack is stored once in `STRINGS`. Rune keys are stored as `(prefix: StringId, body: StringId)` split at the first `':'` inclusive (or `("", key)` when no `':'` is present), so `prefix + body` reproduces every rune key losslessly without repeating pairing prefixes.
  4. **Deterministic hash-consed descendant DAG**: `ETYM_NODES` deduplicates descendant nodes on `(lang, term, uncertain, target_id, own_source, review, children)` and numbers them in post-order (children before parents, first seen, entries in ascending ID order). Every child ID inside node `N` must satisfy `child < N`, preventing cycles in O(1) per edge. The writer sets `has_own_source = true` if and only if a node's source differs from its owning entry's `sources[0]`; otherwise it inherits the owning entry's `sources[0]`, so source-less nodes are safely shared even across entries with different first sources.
  5. **Delta-encoded postings and names**: `POSTINGS` lists store `(entry_idx_delta, secondary, flags)` triples, and `NAMES` stores delta-encoded `entry_idx` lists. `REDIRECTS` stores sorted inline length-prefixed UTF-8 strings so `Pack::open` requires zero decompression.
- **Reason:** Eliminates duplicated wiktextract subtrees, inline unshared strings, and repeated Wiktionary provenance records while removing the `rkyv` dependency and keeping exact round-trip fidelity with zero `unsafe` in Wurda code.
- **Spec section:** `docs/spec.md` (Summary, Non-functional, Pack format, Errors)

## 2026-12-19: 32 KiB zstd block compression with ruzstd reader and bounded 64-block cache

- **Question:** Which compression scheme and pure-Rust decoder should format 2.0 use so packs stay under 5 MB both on disk and as a download, build deterministically, and stay `wasm32`-clean with bounded memory?
- **Options:**
  1. Use C-backed `zstd-sys` in the reader (breaks `wasm32-unknown-unknown` builds) or compress whole sections as single streams (hurts random-access latency).
  2. Compress `STRINGS`, `ENTRIES`, `FORMS`, `ETYM`, `ETYM_NODES`, `SOURCES`, and `POSTINGS` as 32 KiB independent zstd frames with a block index, encode with single-threaded `zstd` in the builder at fixed level `15` (`content_size_flag = true`, `checksum_flag = false`), and decode with pure-Rust `ruzstd` (`0.9`, MIT) in the reader through a 64-block LRU cache (2 MiB max).
- **Choice:** Option 2.
  1. **Decoder selection**: `ruzstd` (`0.9`, MIT license, pure Rust, builds for `wasm32-unknown-unknown`, only optional transitive dep `twox-hash` under MIT, passes `cargo deny`, zero `unsafe` in Wurda code) replaces C-backed decompression in the reader. The builder keeps `zstd` (`=0.13.6`) solely for native compression.
  2. **Block container and flags**: Section flag bit 0 (`SECTION_FLAG_BLOCK_COMPRESSED = 0x0000_0001`) marks compressed sections; raw sections (`META`, the five FSTs, `NAMES`, `REDIRECTS`, `REVIEWS`) require `flags == 0`. Header `sha256` digests cover the stored (compressed) bytes.
  3. **Bounds and concurrency**: Each block decompresses to exact expected length `min(32_768, uncompressed_len - i * 32_768)`. The reader caps zstd window size at 128 KiB and rejects any truncation, error, or excess output with `PackError::Archive`. Records, chunks, and posting lists may straddle 32 KiB block boundaries; cross-block reads stream consecutive blocks sequentially through the cache without requiring every block of one read to stay resident at once. A `Mutex<BlockCache>` holding at most 64 decompressed blocks (2 MiB max) inside `Arc<PackInner>` keeps `Pack` `Clone + Send + Sync` with bounded memory.
  4. **Validation split**: `Pack::open` checks magic, major `2`, flags, bounds, alignment, raw sections (`META`, `NAMES`, `REDIRECTS`, `REVIEWS`), FST headers/CRC32C, and block index headers (plus table offset arrays) without decompressing all record payloads. `Pack::verify_bytes` checks stored SHA-256 digests, and `Pack::verify` decompresses and validates every block, record, table index, DAG invariant, and FST stream.
- **Reason:** Independent 32 KiB blocks give fast random access and small memory footprint while achieving the under-5 MB target deterministically across platforms and `wasm32`.
- **Spec section:** `docs/spec.md` (Non-functional, Pack format, Security)

## 2026-12-19: Owned reader views and fallible accessors for format 2.0

- **Question:** How should `Pack` views and accessors change once records live inside compressed blocks rather than directly addressable `rkyv` archives?
- **Options:**
  1. Keep lifetime-borrowed `EntryView<'a>` / `FormsView<'a>` / `EtymologyView<'a>` pointing into a global arena or keeping all blocks decompressed in memory.
  2. Return owned views (`EntryView`, `FormsView`, `EtymologyView`) decoded on demand through the 64-block cache (2 MiB max), pre-resolve `id`, `lemma`, and `lang` on `EntryView` while keeping `EntryRecord` ID-indexed, replace `.archived()` with `.record()` / `.forms()` / `.etymology()`, return `Option<String>` from `Pack::string`, and add fallible accessors returning `Result<_, PackError>`.
- **Choice:** Option 2.
  - Keep existing method names and semantics where possible (`entry`, `by_lemma`, `search`, `forms`, `by_form`, `by_rune_key`, `etymology`, `name_elements`, `resolve`, `lookup`, `walk_etymology`).
  - Align the `docs/spec.md` Rust API snippet for `Pack::search` with its existing `Result<SearchResults, PackError>` signature (introduced in the 2026-12-17 reader search entry to report `query_too_long`).
  - Document that infallible-typed accessors (`entry`, `forms`, `etymology`, `by_lemma`, `by_form`, `by_rune_key`, `name_elements`) return `None` or an empty `Vec` on corrupt blocks or invalid records and never panic; callers needing to distinguish corruption from not-found use the fallible accessors.
  - Pre-resolving `id`, `lemma`, and `lang` on `EntryView` keeps `EntryRef` construction and scans from thrashing the `STRINGS` block cache.
  - Add `lookup_forms`, `lookup_etymology`, `string_result`, `resolve_source_id`, `resolve_review_id`, and `resolve_rune_key` so callers can handle corrupt-block or out-of-range errors explicitly via `PackError`.
- **Reason:** Matches the fact that compressed blocks cannot lend `&'a str` directly from pack bytes, keeps memory bounded, and lets the SDK copy/return values cleanly with explicit error propagation.
- **Spec section:** `docs/spec.md` (Reader, Rust API, Errors)

## 2026-12-19: Raise block cache to 64 blocks and pre-load table offset arrays

- **Question:** Why did the initial 8-block shared LRU cache miss the 10 ms query latency budget on the real 5,760-entry Proto-Germanic pack (`4,703,602` bytes), and what bounded memory trade-off restores sub-10 ms latencies across lookups, walks, and gloss search?
- **Options:**
  1. Keep an 8-block cache (256 KiB): offset tables alone occupy roughly 5 of the 8 slots, so queries thrash across 7 compressed sections (with `search("the")` / `search("a")` at 26 to 53 ms and worst `walk_etymology` at 28 to 37 ms even after pre-loading offset tables).
  2. Pre-load the 6 table offset arrays (about 153 KiB total) at `Pack::open`, raise `BLOCK_CACHE_CAPACITY` from `8` to `64` blocks (2 MiB max bounded LRU), cache `(id, lang, lemma, pos)` on gloss candidates in `search_glosses` so `execute_search` skips a second `ENTRIES` decode, and memoize decoded `EtymNodeId` entries within each `build_descendants_tree_bounded` walk.
- **Choice:** Option 2.
- **Measured `--release` timings** on the 5,760-entry Proto-Germanic pack (`4,703,602` bytes; `349,706` strings, `5,783` sources, `1` review, `133,654` unique `ETYM_NODES`, `480,269` expanded descendants):
  - `Pack::open` median: `1.96 ms` (budget `< 20 ms`); `Pack::verify`: `151.6 ms`
  - `search("sword")`: `3.02 ms` cold / `1.01 ms` warm
  - `search("swerda")`: `1.94 ms` cold / `0.65 ms` warm
  - 1-typo `search("swerdx")`: `1.53 ms` cold / `0.56 ms` warm
  - 2-typo `search("thurasiz")`: `1.36 ms` cold / `0.88 ms` warm
  - `forms("gem-pro/swerda-1")`: `0.22 ms` cold / `0.001 ms` warm
  - `by_form`: `0.82 ms` cold / `0.007 ms` warm
  - `by_rune_key`: `0.80 ms` cold / `0.008 ms` warm
  - `walk_etymology("gem-pro/swerda-1", 4)`: `2.81 ms` cold / `0.044 ms` warm
  - `walk_etymology("gem-pro/ertho-2", 4)`: `2.33 ms` cold / `0.039 ms` warm
  - Worst `walk_etymology(*, 4)` (`gem-pro/steuraz-1`): `2.09 ms`
  - Full `ertho-2` tree: `9.31 ms` (down from 650 to 990 ms)
  - High-cardinality single-stop-word gloss queries (scanning up to `MAX_GLOSS_CANDIDATES = 2048` entries): `search("the")` `15.08 ms` cold / `1.54 ms` warm; `search("a")` `16.38 ms` cold / `3.46 ms` warm. On a completely cold cache these decompress over 40 blocks across `ENTRIES` and `STRINGS` on first touch; warm queries stay well under 10 ms.
  - `report.compute_diff` (5,760 unchanged entries with structural bottom-up SHA-256 node digests): `705.73 ms` (down from about 56 s).
- **Reason:** 2 MiB is still compact for desktop, mobile, and `wasm32`, eliminates cross-section cache thrashing, and brings every required lookup, search, and walk well under budget with zero format change.
- **Spec section:** `docs/spec.md` (Non-functional, Pack format, Reader)

## 2026-12-19: Real-pack Format 2.0 size gate, lossless verification, and per-section measurements

- **Question:** How are the 5,000,000-byte size limit, lossless Pack-vs-JSONL parity, determinism, and cold/warm speed gates enforced for Format 2.0, and what are the final measured section sizes on the draft Proto-Germanic pack `2026.10.01-1`?
- **Options:**
  1. Keep size and lossless verification as one-off manual scripts outside the repository.
  2. Enforce `MAX_PACK_BYTES = 5_000_000` directly in `run_build` (`BuildError::PackTooLarge`, code `"pack_too_large"`), add `reconstruct_pack_input_from_pack` and `verify_pack_matches_jsonl` (plus `Pack::redirects()`), run lossless/size/determinism checks on every commit in `build_pipeline` and `real_pack_v2`, and add the ignored `--release` `real_draft_pack_v2_lossless_size_determinism_and_speed` suite for full real-pack verification via `WURDA_REAL_JSONL`.
- **Choice:** Option 2.
- **Measured real draft Proto-Germanic pack (`2026.10.01-1`, 5,760 entries, built from exported JSONL):**
  - Total pack size: `4,703,602` bytes (under `5,000,000` bytes; Format 1.0 draft was `115,986,808` bytes).
  - Determinism: two consecutive `PackWriter::write` builds are byte-identical.
  - Lossless verification: `verify_pack_matches_jsonl` passed for all `5,760` entries with `0` differences across entries, senses, glosses, facts, sources, reviews, forms, rune keys, Wiktionary forms, etymology links, fully expanded descendant trees with per-node sources and reviews, name elements, and redirects.
  - Table counts: `349,706` strings, `5,783` sources, `1` review, `133,654` unique `ETYM_NODES` representing `480,269` expanded descendants.
  - Per-section sizes (bytes, stored vs logical uncompressed):

| Section | Stored | Uncompressed | Compressed |
| --- | ---: | ---: | --- |
| `Meta` | 468 | 468 | false |
| `Strings` | 1,540,180 | 4,835,904 | true |
| `Entries` | 543,943 | 1,339,314 | true |
| `Forms` | 800,435 | 1,937,662 | true |
| `Postings` | 565,431 | 1,786,948 | true |
| `FstId` | 32,504 | 32,504 | false |
| `FstLemma` | 31,487 | 31,487 | false |
| `FstForm` | 91,362 | 91,362 | false |
| `FstGloss` | 39,886 | 39,886 | false |
| `FstRunekey` | 107,951 | 107,951 | false |
| `Names` | 2 | 2 | false |
| `Etym` | 116,953 | 187,527 | true |
| `Redirects` | 1 | 1 | false |
| `EtymNodes` | 798,485 | 1,946,474 | true |
| `Sources` | 33,455 | 80,391 | true |
| `Reviews` | 2 | 2 | false |

  - Cold and warm `--release` timings from `real_draft_pack_v2_lossless_size_determinism_and_speed`:
    - `Pack::open` median: `1.667 ms` (budget `< 20 ms`)
    - `search("sword")`: `3.455 ms` cold / `0.519 ms` warm
    - `search("swerda")`: `1.815 ms` cold / `0.555 ms` warm
    - 1-typo `search("swerdx")`: `1.754 ms` cold / `0.698 ms` warm
    - 2-typo `search("thurasiz")`: `1.415 ms` cold / `0.705 ms` warm
    - `forms("gem-pro/swerda-1")`: `0.215 ms` cold / `0.001 ms` warm
    - `by_form(sample)`: `0.936 ms` cold / `0.008 ms` warm
    - `by_rune_key(sample)`: `1.800 ms` cold / `0.009 ms` warm
    - `walk_etymology("gem-pro/swerda-1", 4)`: `3.056 ms` cold / `0.039 ms` warm
    - `walk_etymology("gem-pro/ertho-2", 4)`: `1.742 ms` cold / `0.035 ms` warm
- **Reason:** Prevents size regressions in every build, proves losslessness directly through the public Format 2.0 reader API, and records reproducible measurements alongside the specification. `MAX_PACK_BYTES = 5_000_000` is a global builder default while Proto-Germanic is the only language; when a second language is added, move it to a per-language setting in `config/build.toml` (defaulting to `5_000_000` for `gem-pro`).
- **Spec section:** `docs/spec.md` (Non-functional, Pack format, Exports)

## Format 2.3 compressed FSTs and block sizes

Format 2.3 packs carrying `EntryMeta` (section 19) or `CrossLinks` (section 20) also block-compress the five FST sections (`6..=10`) and permit `64 KiB` and `128 KiB` blocks (up to `MAX_BLOCK_SIZE = 131_072`, matching the existing `MAX_ZSTD_WINDOW_SIZE`). Released `wurda-lexicon` `0.3.0` readers reject those packs cleanly because they require raw FSTs and exact `32 KiB` blocks. Format 2.3 packs therefore require `wurda-lexicon` `0.4` or later. Proto-Germanic packs omit sections 19 and 20, stay at format `2.0..=2.2` with raw FSTs and `32 KiB` blocks, and remain readable by `0.3.0`.

## Format 2.4 text forms, and packs from a word list

- **Decision:** Languages known only from a few edited texts get their own small pack, built from a checked word list instead of a Wiktionary extract. Optional section `TEXT_FORMS` (`22`) stores where each form stands. Section `21` holds `RUNIC_SPELLINGS`.
- **Reason:** Such words need their places (page and line of the edition) shown with them, and they must never look like generated forms. The pack of the related language has no room left under its size limit, and a separate pack lets an app load the words only when they are wanted.
- **Runes:** `ʀ` is placed from the rune key of the related word. Where that word has `r` and `ʀ` together and the headword is spelled with a single `r` (*hamar* beside *hamarr*), one `r` is written.
- **Validation:** `Pack::verify` refuses a form row index that points outside the forms of its entry.
- **Compatibility:** Readers that do not know section `22` ignore it. Packs without text forms are written exactly as before.

## 2026-12-25: Gothic import and section 23

- **Question:** How the Gothic Wiktionary extract is read, and where alternative spellings and text references are stored.
- **Options:** Rules tied to the language code vs settings in the language's config file; page titles vs transliterations as headwords; dropping alternative-spelling pages vs making them entries vs making them searchable.
- **Choice:**
  - Headwords come from the setting `headword`: `page` (default), `romanization` (the form tagged `romanization`, else the transliteration in the headword line) or `canonical` (the form tagged `canonical`). The page title stays the import key and the source link.
  - `search_spellings = true` keeps alternative spellings. A page that is only an alternative spelling and has no table of its own becomes a search term of the main word, not an entry.
  - `disambiguate_shared_numbers = true` keeps records that share a page, part of speech and etymology number (`wisan` "to be" and `wisan` "to remain").
  - `table_reader = "gothic"` reads the tables by the position of a cell. Wiktextract tags the passive `error-unrecognized-form`, does not separate the indicative from the subjunctive, and leaves out a cell that repeats an earlier one. Cells that do not fit the layout are reported, never guessed.
  - `table_classes` lists the Morphology classes a template can have. An entry gets the first class that generates its whole table and fills the same cells. Strong and preterite-present verbs may differ in two cells. Entries that no class fits keep Wiktionary's forms and are listed in the report.
  - An inflected form with a page of its own that no table has (*qiþandans*) becomes a listed form of its word. A form whose headword has no page (*sik*) is an entry.
  - Optional section `23` (`ENTRY_EXTRAS`, format `2.5`) holds the search spellings, the listed forms, and for a language with an attesting text the first verse of each spelling, the number of verses, and the number of entries with this spelling. Packs without it are unchanged.
  - The text is read from the TEI edition of Project Wulfila: running words and verse numbers of the Bible books only. A word is left out when any letter of it is inside `<add>`, `<del>` or `<unclear>`. The setting `cleared_for_release = false` stops a release build until the project has agreed.
- **Reason:** A new language needs a config file, not a new check for its code. The word `iudaius` is found under `judaius` without a second entry that has no meaning of its own.
- **Spec section:** `docs/spec.md` (Pack format, Builder config)

## 2026-12-25: Old English from Wiktionary and Clark Hall

- **Question:** How the Old English tables are read, how a second dictionary joins the pack, and which of its words get a table.
- **Options:** Forms from the rules of Morphology vs the tables of Wiktionary; one entry per dictionary vs one entry per word; tables for every word of Clark Hall vs only where the class is safe.
- **Choice:**
  - `table_reader = "old-english"` reads a cell by its position. The tables of Wiktionary lead, and all their forms are stored. Morphology is checked against them and its differences are listed in the report.
  - `--clark-hall <PATH>` reads J. R. Clark Hall, *A Concise Anglo-Saxon Dictionary* (second edition, 1916, public domain), from the text of Project Gutenberg no. 31543, checked by its SHA-256. The words of Project Gutenberg around the dictionary are not used.
  - Clark Hall writes `ð` for `þ` and has no dots on `c` and `g`. A word that Wiktionary has takes its spelling from there. Other words are respelled from known parts and endings (`-līċ`, `-iġ`, `sċ-`, `ġe-`); where nothing says that a `c` or `g` is soft it stays plain.
  - A word joins a Wiktionary entry when spelling, part of speech and gender agree. If several entries fit, the meanings decide: words that both have, or one whole phrase ("to be"). If they don't, the word stays apart and is counted in the report.
  - Its 10,934 cross references become search spellings (section `21`), not entries.
  - A Wiktionary page in runes ("Runic spelling of wylf") and a page that only writes `ð` for `þ` are search spellings too, also when the page has its own table.
  - A Clark Hall word gets a table in two cases: its last part is a word with a Wiktionary table and the same part of speech and gender (`ābacan` like `bacan`), or its ending fixes the class (`-nes`, `-ung`, `-a`, `-end`, `-ian`). Both kinds are marked in the source of the entry and labelled reconstructed. All other words have no table.
  - `max_pack_bytes` sets the limit per language: 7,000,000 for Old English, 5,000,000 without the setting.
- **Reason:** The rule for last parts was tested on 4,229 compounds that have their own Wiktionary table: 4,056 have the class of their last part, and 74,271 of 75,256 cells in those tables are the same (98.7%).
- **Spec section:** `docs/spec.md` (Pack format, Builder config)

## Old Frisian: word lists and further spellings

- **Decision:** Words from a printed dictionary and from the family trees of the ancestor languages come in as word lists: JSON Lines files in the data repository in which each row says which entry it joins. The builder does not guess which words belong together. Further spellings of a headword go in the optional section `23` (`ENTRY_EXTRAS`), like those of Gothic and Old English.
- **Reason:** Matching words across sources needs judgement, so the choices are data that can be reviewed line by line. Old Frisian texts spell a word in many ways, and a reader who searches one of these spellings should find the word. Search ranks such a match just below the headword itself.
- **Tables:** Wiktextract gives Old Frisian verb cells without a mood and drops a cell that repeats an earlier one, so the reader (`table_reader = "old-frisian"`) tells the mood by the position in the table. A table with a second stem or a missing part gets no class; its cells are stored as Wiktionary lists them.
- **Spec section:** `docs/spec.md` (Word lists, Pack format, Folding and search)
