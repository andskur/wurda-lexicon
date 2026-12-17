# Wurda: Lexicon specification

- Source: https://app.notion.com/p/439a0a73ae6181f1a3bac63a68009b7a
- Last edited in Notion: `2026-12-17T01:16:01.330Z`

---

Wurda Lexicon: entry model, data, builder, pack format and reader. Specification, draft, 17 December 2026. Epic [SF-359](https://linear.app/felag/issue/SF-359), spec task [SF-345](https://linear.app/felag/issue/SF-345). Parent: <mention url="https://app.notion.com/p/439a0a73ae618167bab3c21f86bd39cc">Wurda: high-level architecture, 17 December 2026</mention>.

# Summary

The Lexicon is the dictionary behind Wurda. It has four parts joined by one pack format. The data repo holds the curated layer (corrections, additions, name element data and review records, as YAML files reviewed through pull requests), the stable ID map and the builder config that pins one Wiktionary extract. The builder takes the pinned extract, maps every entry to its stable ID, applies the curated layer, refuses any fact without a source, generates every form with Morphology, compares them with Wiktionary's tables, spells every lemma and form with Alphabet to make rune keys, and writes a signed binary pack, SQLite and JSONL exports and a diff report for review. The pack is read-only and memory-mappable: rkyv records for entries and FST indexes for headwords, forms, gloss words, rune keys and IDs, so the same file serves the server, the browser and phones. The reader opens a pack and answers lookups by ID, search that ignores accents, the asterisk and small typos, English gloss search, forms, form lookups, rune key lookups, etymology and name elements, with no I/O of its own. v0.1 holds Proto-Germanic from the [kaikki.org](http://kaikki.org) extract of the 2026-10-01 English Wiktionary dump. Lemmas use Wiktionary's notation. Items marked *proposed* are not yet agreed.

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
- Produce a diff report against the previous release for Andrew and the experts.

## Non-functional

- Reader: no I/O, no unsafe code outside the rkyv access path (*proposed*), builds for `wasm32-unknown-unknown`.
- Reproducible: the same extract, curated layer, engine versions and config give a byte-identical pack. No timestamps beyond the configured data version.
- Proto-Germanic pack with all forms under 5 MB (*proposed*); opening under 20 ms and search under 10 ms on a mid-range phone (*proposed*).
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
- Re-import matches on page, part of speech and etymology number. An entry that no longer matches is never silently re-assigned: it goes to the report as unmatched, and Andrew maps it with a curated `entry.move` or retires it.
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

## Pack format

Little endian, read-only, every section aligned to 16 bytes.

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 8 | magic `WURDAPK\0` |
| 8 | 2 | format major |
| 10 | 2 | format minor |
| 12 | 4 | flags, 0 in v1 |
| 16 | 4 | section count |
| 20 | 12 | reserved, 0 |
| 32 | 56 each | section table: kind (4), flags (4), offset (8), length (8), SHA-256 (32) |

| Section | Content |
| --- | --- |
| `META` | data version, languages, sources with licences, attribution text, builder, Alphabet rule pack, Morphology table pack and orthography majors used for rune keys, counts; postcard (*proposed*) |
| `STRINGS` | deduplicated strings |
| `ENTRIES` | entry records as rkyv archives, indexed by entry number |
| `FORMS` | per entry: slot and form rows, with origin |
| `POSTINGS` | varint lists of entry number, slot and flags, shared by the indexes |
| `FST_ID` | ID to entry number |
| `FST_LEMMA` | folded lemma to postings |
| `FST_FORM` | folded form to postings |
| `FST_GLOSS` | gloss word to postings |
| `FST_RUNEKEY` | rune key to postings |
| `NAMES` | name elements by position |
| `ETYM` | etymology and descendant edges |
| `REDIRECTS` | old ID to new ID or retired |

- A minor version may add section kinds; readers ignore kinds they do not know. A major version changes records; the SDK refuses an unsupported major.
- On open the reader checks the magic, the major, the section bounds and alignment, and validates the rkyv archive once (*proposed*: with bytecheck). Section hashes are checked by `Pack::verify`, which the SDK runs when it installs a pack.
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
| A gloss equal to the query, first sense | 900 |
| A gloss equal to the query, other sense | 850 |
| Headword prefix | 700 minus the extra letters, at least 600 |
| Every query word in one gloss | 600 |
| Exact inflected form | 550 |
| Headword with one edit | 500 |
| Headword with two edits | 400 |

## Reader

- Owns the pack bytes as a shared buffer, from memory or a memory map; immutable and safe to share across threads.
- Lookups: by ID with redirects, by exact lemma, search, forms of an entry, entries for a form, entries for a rune key, etymology and descendants, name elements by position.
- Returns borrowed views into the pack; the SDK copies only what it returns to callers.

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
| `.minisig` files | Andrew's signatures for the manifest and the pack |
| `report.md`, `report.json` | the diff report |
| `LICENSE`, `ATTRIBUTION.md` | CC BY-SA 4.0 and the attribution text |

CI builds everything and opens a draft release. Andrew reviews the report, signs the manifest and the pack on his own machine with `wurda sign`, attaches the signatures and publishes. No CI job or agent holds the private key.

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
    pub fn entry(&self, id: &str) -> Option<EntryView<'_>>; // follows redirects
    pub fn by_lemma(&self, lemma: &str) -> Vec<EntryRef>;
    pub fn search(&self, q: &SearchQuery) -> SearchResults;
    pub fn forms(&self, id: &str) -> Option<FormsView<'_>>;
    pub fn by_form(&self, form: &str) -> Vec<FormHit>;
    pub fn by_rune_key(&self, key: &str) -> Vec<FormHit>;
    pub fn etymology(&self, id: &str) -> Option<EtymologyView<'_>>;
    pub fn name_elements(&self, position: Position) -> Vec<EntryRef>;
}

pub struct SearchQuery<'a> { pub text: &'a str, pub language: Option<&'a str>, pub mode: SearchMode, pub limit: u16, pub typos: bool }
pub struct SearchResults { pub hits: Vec<SearchHit>, pub truncated: bool }
pub struct SearchHit { pub entry: EntryRef, pub matched: MatchKind, pub score: u32, pub gloss_preview: String }
pub enum MatchKind { Headword, HeadwordPrefix, HeadwordTypo(u8), Gloss { sense: String }, Form { slot: String } }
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
      "format": "1.0",
      "url": "https://github.com/andskur/wurda-lexicon-data/releases/download/2027.01.15-1/wurda-lexicon-gem-pro-2027.01.15-1.wpk",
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
| `pack_archive` | the rkyv archive fails validation |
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
  actor A as Andrew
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
  A->>A: wurda verify, then wurda sign on his machine
  A->>R: Attach signatures and publish
```

1. Andrew merges curated changes that passed review and bumps the data version.
2. The release workflow starts.
3. CI runs the builder on the pinned extract.
4. The builder returns the pack, the exports, the report and the manifest draft, or stops on a release failure.
5. CI opens a draft release with every asset.
6. Andrew and the experts read the report.
7. Andrew checks the hashes and signs the manifest and the pack on his own machine.
8. He attaches the signatures and publishes the release.

## Correction

1. Someone reports an error as an issue, with a source.
2. Andrew or an expert opens a pull request with the curated change and its source.
3. CI runs a preview build and posts the part of the diff report that the change touches.
4. A reviewer approves; the change gets its review status; it ships with the next release.

## New Wiktionary dump

1. Andrew runs `wurda data extract` on a new raw dump and updates the config in a pull request.
2. CI runs a preview build with the full report: unmatched records, stale changes, form differences.
3. Andrew maps unmatched records with `entry.move` or retires them, and fixes stale changes.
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

- Crates `wurda-lexicon` and `wurda-lexicon-builder` on [crates.io](http://crates.io); Andrew publishes.
- Data releases as GitHub releases of `wurda-lexicon-data`, mirrored to the CDN later.
- The pinned extract as a release asset of the data repo, so a build never depends on [kaikki.org](http://kaikki.org) staying online.

# Security

- Packs are data. The reader validates bounds and the archive before use; a pack from outside is installed only after the SDK checks the manifest signature, the pack hash and `Pack::verify`.
- The private signing key stays on Andrew's machine. CI and agents only build and verify.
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

Tasks under SF-359, in order.

| Task | Scope | Gate |
| --- | --- | --- |
| [SF-377](https://linear.app/felag/issue/SF-377) | Pack format crate: header, sections, writer and reader core | Round trip tests pass |
| [SF-378](https://linear.app/felag/issue/SF-378) | `wurda data extract` and the import mapping | Every record maps or is reported |
| [SF-379](https://linear.app/felag/issue/SF-379) | Stable IDs and the ID map | Re-import changes no ID |
| [SF-380](https://linear.app/felag/issue/SF-380) | Curated layer: schemas, operations, works, reviewers | Operation tests pass |
| [SF-381](https://linear.app/felag/issue/SF-381) | Builder: validation, forms, comparison, rune keys, exports, report | Reproducible build |
| [SF-382](https://linear.app/felag/issue/SF-382) | Reader: lookups and search | Search acceptance passes on the real pack |
| [SF-383](https://linear.app/felag/issue/SF-383) | Signed releases and the manifest | `wurda verify` passes on a signed draft |
| [SF-384](https://linear.app/felag/issue/SF-384) | First Proto-Germanic data release | Andrew has signed and published it |

# Sources

- [kaikki.org](http://kaikki.org), Proto-Germanic page and raw data page: extract of the 2026-10-01 English Wiktionary dump, made on 2026-10-30 with wiktextract; post-processed per-language files marked deprecated.
- wiktextract ([github.com/tatuylonen/wiktextract](http://github.com/tatuylonen/wiktextract)), field names; Tatu Ylonen, Wiktextract, LREC 2022, to be cited as [kaikki.org](http://kaikki.org) asks.
- Wiktionary, CC BY-SA 4.0, for the data and the attribution rules.
- Example records checked for this spec on [kaikki.org](http://kaikki.org): \*swerdą, \*hildiz, \*beraną.

# Open points

- The stable ID format, and whether element entries (hlewa-) get their own IDs.
- Whether to keep Wiktionary's forms in the pack for entries Wurda cannot generate yet.
- postcard for the metadata section and bytecheck validation on open.
- Stop words and plural stripping for gloss search.
- Mirroring data releases to a CDN, and when.
