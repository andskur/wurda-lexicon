# Zoega (1910) Old Icelandic Import Report

This report records the import rules, source checks, and verification counts for Geir T. Zoega's *A Concise Dictionary of Old Icelandic* (Oxford, 1910) merged into the Old Norse (`non`) lexicon build.

## Source and provenance

- Digital input: `zoega-no-markup.json` from npm package `old-icelandic-zoega` 1.2.5 (`https://github.com/stscoundrel/old-icelandic-zoega`, wrapper code licensed MIT).
- Pinned SHA-256: `c5ebeb8d628c439d5cc7155a30d3a1732ef6f0d981b5ba454d29432b6ed685b3`.
- Record count: `29,951` entries.
- Provenance status: The printed 1910 dictionary is in the public domain. The upstream npm package does not include a separate statement documenting the full digitization lineage of its text. The maintainer has a tracked item to confirm that lineage before any Old Norse data release. Release builds (`--mode release`) with `--zoega` are currently rejected by `wurda-lexicon-builder` until that provenance is confirmed. Wiktionary-only builds remain supported when `--zoega` is omitted.
- OCR reference check: Cleasby-Vigfusson (1874), `cleasby-vigfusson-no-markup.json` (SHA-256 `d0225cd6c11dd0ce559e90771c4cc49eddb44359e61eb251638a07f6e4788bd8`, 35,207 entries). Cleasby-Vigfusson is used only to verify scanned readings and is not bundled in the pack.

## Merge results against pinned Wiktionary extract

Strict matching requires an exact `(normalized headword or Wiktionary alternative spelling, pos, gender)` unique match. On a match, the Wiktionary entry leads and the Zoega gloss is appended as an additional sense citing `zoega-1910`. Ambiguous or POS/gender-mismatched collisions stay separate.

| Metric | Count |
|---|---:|
| Total Zoega records | 29,951 |
| Skipped empty | 0 |
| Strictly merged below Wiktionary | 2,787 |
| Added as Zoega-only entries | 27,164 |
| Unsure matches kept separate | 665 |
| Unparsed POS records (cross-references, prefixes, participles) | 3,002 |
| Zoega-only entries assigned a safe class | 3,285 |
| Zoega-only nouns/verbs/adjectives with no safe table | 19,729 |

## Inflection class rule accuracy on shared words

Only rules verified at 98% or better precision on shared Wiktionary entries are enabled. For `v_wk1_long`, stem derivation was also verified directly against Wiktionary's stem arguments.

### Enabled rules (>= 98%)

| Rule | Pattern | Morphology class | Shared accuracy | Zoega-only entries | Notes |
|---|---|---|---:|---:|---|
| `m_s_ar` | `(-s, -ar), m.` ending in `r`, `nn`, `ll`, or `ss` | `noun.a.m`, `noun.a-nn.m`, `noun.a-ll.m`, `noun.a-ss.m` | 94/95 (98.95%) | 131 | Gives `lurkr` its table. 13 entries ending in `l`, `n`, `p`, or `t` are excluded. |
| `v_wk1_long` | `-(ta/da/ða/tta/dda), -(tr/dr/ðr/ttr/ddr), v.` | `verb.wk.1.long` | 65/65 class (100.00%); 26/26 exact stem subset | 193 | Restricted to verbs ending in `-a` (not `-ja`, `-va`), no doubled stem-final consonant, and excluding `m`/`ng` + `-da`. Gives `ræna` its table. |
| `v_ad_split` | `(að), v.` ending in `-a` | `verb.wk.2.j` (`-ja`) or `verb.wk.2` (`-a`) | 110/112 (98.21%) | 801 | Excludes reflexive `-st` verbs such as `abbast`. Gives `einhugsa` its table. |
| `m_compound_madr` | `-maðr, m.` (not bare `maðr`) | `noun.c1.m` | 24/24 (100.00%) | 603 | Overrides are synthesized on demand from `prefix + maðr` (`madr_compound_overrides`) instead of storing 10,854 redundant override strings in the pack. Gives `úlundarmaðr` its table. |
| `f_ing` | `-ing, f.` | `noun.o.f` | 20/20 (100.00%) | 430 | Regular feminine abstract nouns in `-ing`. |
| `a_ligr` | `-ligr, a.` | `adj.a` | 33/33 `nsn` (100.00%); 3/3 full declension `nsf` | 1,127 | Regular `-ligr` adjectives such as `hentiligr`. |

### Disabled rules (< 98%)

| Rule | Pattern | Shared accuracy | Reason disabled |
|---|---|---:|---|
| `m_s_ir` | `(-s, -ir), m.` | 8/9 (88.89%) | Below 98% threshold |
| `m_ar_ir` | `(-ar, -ir), m.` | 7/8 (87.50%) | Below 98% threshold |
| `f_ar_ir` | `(-ar, -ir), f.` | 1/2 (50.00%) | Below 98% threshold |
| `m_andi` | `-andi, m.` | 1/2 (50.00%) | Below 98% threshold (`andi` is an `an`-stem) |

All entries without a safe rule (including `stubbr, m.`) stay searchable with `class = None` and record `no safe inflection class identified` in `EntryMeta`.

## Character normalization (`ö` to `ǫ`)

The digital Zoega JSON writes `ǫ` as `ö` (`2,278` occurrences of `ö`, `353` of `ø`, `0` of `ǫ`). On import, `ö` is normalized to `ǫ` (`Ö` to `Ǫ`).

The following 6 headwords match Wiktionary forms with `ø`, `ǿ`, or `œ` instead of `ǫ` and are flagged for review:

- `frörinn`
- `görsemi`
- `kör`
- `röri`
- `þröngð`
- `öx`

## Curated OCR corrections

All OCR corrections are marked `imported` (never human-reviewed) and cite `cleasby-vigfusson-1874`.

| Headword | Scanned text | Corrected text | Source | Locator |
|---|---|---|---|---|
| `vatn` | `vatris` | `vatns` | `cleasby-vigfusson-1874` | `s.v. vatn` |

## Glosses and abbreviations

Zoega glosses are preserved as printed. Abbreviations are not expanded because the digital JSON package does not include Zoega's front-matter abbreviation table, and no expansions were invented.

## Pack storage note

Zoega-only entries store their lemma, gloss, rune keys, POS, gender, class, and stems, and do not store pre-generated inflection forms (`forms = []`). On-demand generation and inflected-form search are handled in the pack-reading and CLI layers. Using a single shared `SourceInput::Work { work: "zoega-1910", locator: "1910" }` citation and synthesizing `-maðr` compound overrides on demand avoids duplicating 29,951 locator strings and 10,854 override strings inside the pack.
