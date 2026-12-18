# Conformance Fixture Attribution

`gem-pro-sample.jsonl` contains `10` verbatim records copied without modification from the pinned English Wiktionary Kaikki extract (`dump_date = "2026-10-01"`, `wiktextract` commit `19f9a30`; Tatu Ylonen, Wiktextract, LREC 2022, https://kaikki.org/dictionary/):

- `bazją`
- `ehwaz`
- `hildiz`
- `hlewaz`
- `hundaz`
- `hūsą`
- `mēkijaz`
- `swerdô`
- `swerdą`
- `þurisaz`

`../lexicon_conformance.json` also embeds Wiktionary-derived content generated from `gem-pro-sample.jsonl` (glosses, `etymology_text` such as the `mēkijaz` paragraph, descendant reflex trees, and inflected forms). That Wiktionary-derived material in both `gem-pro-sample.jsonl` and `../lexicon_conformance.json` is adapted under the Creative Commons Attribution-ShareAlike 4.0 International Licence (CC BY-SA 4.0), attributed to English Wiktionary contributors (https://en.wiktionary.org/) via `kaikki.org` (Wiktextract). See [LICENSE](LICENSE).
