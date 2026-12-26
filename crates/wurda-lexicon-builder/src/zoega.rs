//! Zoëga (1910) Old Icelandic dictionary importer, strict Wiktionary merger,
//! homograph splitter, form cross-reference pointer resolver, curated OCR fix layer,
//! and verified inflection-class rules.
//!
//! Digital text input: `zoega-no-markup.json` (SHA-256 verified before parsing).
//! Every imported fact is marked `ReviewStatus::Imported` and cites `zoega-1910`
//! (or `cleasby-vigfusson-1874` for verified OCR corrections).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use unicode_normalization::UnicodeNormalization;
pub use wurda_lexicon::madr_compound_overrides;
use wurda_lexicon::{
    AffixKind, COMPOUND_LAST_PART_MARKER, Gender, OverrideKind, Pos, ReviewStatus, sha256_hex,
};

use crate::ids::{AssignMode, IdError, IdMap};
use crate::import::{ImportKey, ImportedEntry};
use crate::pack_writer::{
    EntryInput, EtymologyInput, FactInput, FormOverrideInput, GlossInput, ReviewInput, SenseInput,
    SourceInput,
};

/// Work catalog key for Geir T. Zoëga (1910), *A Concise Dictionary of Old Icelandic*.
pub const ZOEGA_WORK_ID: &str = "zoega-1910";

/// Work catalog key for Cleasby-Vigfússon (1874), used strictly for OCR cross-checks.
pub const CLEASBY_WORK_ID: &str = "cleasby-vigfusson-1874";

/// Pinned SHA-256 of `zoega-no-markup.json` from `old-icelandic-zoega@1.2.5`.
pub const PINNED_ZOEGA_SHA256: &str =
    "c5ebeb8d628c439d5cc7155a30d3a1732ef6f0d981b5ba454d29432b6ed685b3";

/// Doubtful headwords where digital `ö` maps to `ø`/`ǿ`/`œ` in Wiktionary rather than `ǫ`.
pub const DOUBTFUL_O_DIAERESIS_HEADWORDS: [&str; 6] =
    ["frörinn", "görsemi", "kör", "röri", "þröngð", "öx"];

/// Curated OCR and scan-verified text fixes (always `ReviewStatus::Imported`).
/// Each tuple is `(raw_headword, from, to, source_work, locator)`.
const OCR_CORRECTIONS: [(&str, &str, &str, &str, &str); 2] = [
    (
        "vatn",
        "vatris",
        "vatns",
        ZOEGA_WORK_ID,
        "p. 473 (1910 print scan; cross-checked Cleasby-Vigfusson 1874 s.v. vatn)",
    ),
    (
        "vatn",
        "fears",
        "tears",
        ZOEGA_WORK_ID,
        "p. 473 (1910 print scan; cross-checked Cleasby-Vigfusson 1874 s.v. vatn)",
    ),
];

/// Scan-verified Zoega 1910 headword corrections applied before `normalize_zoega_word`.
/// Each tuple is `(raw_headword, corrected_headword, locator)`.
/// Note: `kör -> kǫr` (p. 257) and `öx -> ǫx` (p. 531) already normalize via `ö -> ǫ`.
const HEADWORD_CORRECTIONS: [(&str, &str, &str); 5] = [
    ("frörinn", "frørinn", "p. 151 (s.v. frjósa)"),
    ("görsemi", "gørsemi", "p. 178"),
    ("röri", "røri", "p. 342 (s.v. róa)"),
    ("þröngð", "þrøngð", "p. 519"),
    ("þrywja", "þrymja", "p. 518"),
];

/// English stop words excluded when checking gloss meaning overlap between spelling variants.
const GLOSS_STOP_WORDS: &[&str] = &[
    "a",
    "an",
    "and",
    "are",
    "as",
    "at",
    "be",
    "been",
    "being",
    "by",
    "cf",
    "esp",
    "fig",
    "for",
    "form",
    "from",
    "gen",
    "had",
    "has",
    "have",
    "having",
    "in",
    "into",
    "is",
    "its",
    "kind",
    "more",
    "most",
    "not",
    "obs",
    "of",
    "off",
    "on",
    "one",
    "onto",
    "or",
    "out",
    "over",
    "person",
    "pl",
    "poet",
    "see",
    "sing",
    "some",
    "someone",
    "something",
    "sort",
    "state",
    "that",
    "the",
    "their",
    "thing",
    "this",
    "to",
    "two",
    "under",
    "upon",
    "used",
    "very",
    "was",
    "were",
    "with",
];

/// Location and pinned SHA-256 digest of a Zoëga JSON file.
#[derive(Debug, Clone, Copy)]
pub struct ZoegaSource<'a> {
    /// Path to `zoega-no-markup.json`.
    pub path: &'a Path,
    /// Expected lowercase hex SHA-256 digest.
    pub sha256: &'a str,
}

/// Errors returned when verifying, parsing, or assigning IDs for Zoëga entries.
#[derive(Debug, Error)]
pub enum ZoegaError {
    /// Filesystem read error.
    #[error("failed to read Zoega file: {0}")]
    Io(#[from] std::io::Error),
    /// SHA-256 mismatch against the pinned digest.
    #[error("Zoega SHA-256 mismatch: expected {expected}, got {actual}")]
    HashMismatch {
        /// Expected hex digest.
        expected: String,
        /// Actual computed hex digest.
        actual: String,
    },
    /// Malformed JSON payload.
    #[error("invalid Zoega JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// Stable ID assignment failure for Zoëga-only entries.
    #[error("Zoega ID assignment failed: {0}")]
    Ids(#[from] IdError),
}

/// Applied OCR correction record for audit reporting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZoegaOcrFix {
    /// Normalized headword.
    pub headword: String,
    /// Incorrect scanned substring.
    pub from: String,
    /// Verified replacement substring.
    pub to: String,
    /// Work catalog key backing the correction.
    pub source_work: String,
    /// Source locator string.
    pub locator: String,
}

/// Headword that appeared in both Zoëga and Wiktionary without a strict POS/gender match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZoegaUnsureMatch {
    /// Normalized Zoëga headword.
    pub headword: String,
    /// Parsed Zoëga part of speech, if any.
    pub zoega_pos: Option<String>,
    /// Parsed Zoëga gender, if any.
    pub zoega_gender: Option<String>,
    /// Existing Wiktionary `(id, pos, gender)` candidate descriptions.
    pub wiktionary_candidates: Vec<String>,
}

/// Resolved or unresolved Zoëga form cross-reference pointer (not emitted as its own entry).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoegaFormPointer {
    /// Normalized inflected or variant headword in Zoëga.
    pub form_lemma: String,
    /// Normalized target lemma referenced by Zoëga.
    pub target_lemma: String,
}

/// Summary statistics produced by [`merge_zoega`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZoegaStats {
    /// Total records read from the Zoëga JSON file.
    pub total_records: usize,
    /// Records with empty headword or empty definitions skipped.
    pub skipped_empty: usize,
    /// Additional homograph records created by splitting `I)` / `II)` / POS branches.
    pub split_entries: usize,
    /// Entries strictly matched and appended as senses below Wiktionary senses.
    pub merged_into_wiktionary: usize,
    /// Subset of `merged_into_wiktionary` merged via alternate spelling or verified accent pair.
    pub spelling_variant_merges: usize,
    /// Pure cross-reference entries (`gen. from`, `pp. from`, `from`, etc.) converted to pointers.
    pub form_pointers: usize,
    /// Entries added as Zoëga-only entries (no forms stored in pack).
    pub zoega_only_added: usize,
    /// Headword collisions kept separate because POS/gender/meaning did not uniquely match.
    pub unsure_matches: Vec<ZoegaUnsureMatch>,
    /// Doubtful `ö` headwords seen during import.
    pub doubtful_o_diaeresis: Vec<String>,
    /// OCR fixes applied during import (all marked `imported`).
    pub ocr_fixes: Vec<ZoegaOcrFix>,
    /// Count of Zoëga-only entries assigned a class, grouped by rule name.
    pub class_rule_counts: BTreeMap<String, usize>,
    /// Count of Zoëga-only nouns/verbs/adjectives left without a safe table.
    pub no_table_count: usize,
    /// Count of Zoëga records with no parsed POS after splitting and cross-reference handling.
    pub unparsed_pos_count: usize,
}

#[derive(Deserialize)]
struct RawZoegaEntry {
    word: String,
    #[serde(default)]
    definitions: Vec<String>,
}

#[derive(Debug, Clone)]
struct ParsedZoegaHeader {
    pos: Pos,
    gender: Option<Gender>,
    affix: Option<AffixKind>,
    hint: String,
    /// Character offset in the joined definition string where the body gloss begins.
    body_start: usize,
}

enum ZoegaHeadKind {
    Parsed(ParsedZoegaHeader),
    FormPointer { target_lemma: String },
    Unparsed,
}

/// Returns `true` when `entry` originates solely from Zoëga (no Wiktionary source).
pub fn is_zoega_only(entry: &EntryInput) -> bool {
    !entry.sources.is_empty()
        && entry
            .sources
            .iter()
            .all(|s| matches!(s, SourceInput::Work { work, .. } if work == ZOEGA_WORK_ID))
}

/// Derivational suffixes excluded from compound head matching because they are not independent
/// compound heads or resist stem umlaut (e.g. unstressed `-samr`, Barnes 3rd ed. section 3.3.8.1).
const EXCLUDED_COMPOUND_SUFFIXES: &[&str] = &[
    "naðr", "andi", "ing", "ungr", "leikr", "átt", "und", "ari", "samr",
];

/// Linking elements stripped between a compound's first part and its last part when checking
/// whether the first part is attested in the lexicon (`-s-`, `-a-`, `-ar-`, `-u-`, plus `-is-`
/// for compounds like `hátíðisdagr` from `hátíð`).
const COMPOUND_LINKING_ELEMENTS: &[&str] = &["", "s", "a", "ar", "u", "i", "is"];

/// Source locator used for classes inferred from endings printed directly in Zoëga (1910).
pub const ZOEGA_DICT_ENDINGS_LOCATOR: &str = "1910 (dictionary endings)";

/// Returns `true` when `entry` comes only from a printed dictionary and has no Wiktionary source.
pub fn is_dictionary_only(entry: &EntryInput) -> bool {
    is_zoega_only(entry)
        || (!entry.sources.is_empty() && entry.sources.iter().all(crate::clark_hall::is_clark_hall))
}

/// Returns `true` when `entry` has a dictionary source that links it to a compound last part.
pub fn has_compound_last_part_source(entry: &EntryInput) -> bool {
    let check_src = |src: &SourceInput| -> bool {
        matches!(
            src,
            SourceInput::Work { work, locator }
                if (work == ZOEGA_WORK_ID || work == crate::clark_hall::CLARK_HALL_WORK_ID)
                    && locator.contains(COMPOUND_LAST_PART_MARKER)
        )
    };
    entry.class.as_ref().is_some_and(|c| check_src(&c.source))
        || entry.sources.iter().any(check_src)
}

type CompoundHeadKey = (String, Pos, Option<Gender>);
type CompoundHeadCandidate = (String, Option<String>);

/// Source-verified compound-split decisions where a longer known suffix and a shorter Wiktionary
/// head both match. Each entry names the exact compound, the decision, and the lexical source.
enum CompoundOverride {
    /// Assign a verified Morphology class directly (for example `-stigr` compounds, citing Zoëga
    /// 1910 `s.v. stigr` and Cleasby-Vigfússon 1874 `s.v. stigr`, never `tigr`).
    DirectClass {
        class: &'static str,
        locator: &'static str,
    },
    /// Allow falling through to a shorter known Wiktionary head proven by Zoëga's gloss.
    AllowShorterHead { shorter_norm: &'static str },
}

fn compound_split_override(norm_lemma: &str) -> Option<CompoundOverride> {
    match norm_lemma {
        // Zoëga (1910) s.v. stigr: "(-s, ar; pl. -ar, -ir, acc. -a, -u), m. path";
        // Cleasby-Vigfússon (1874) s.v. stigr: "(also sounded stígr), m., gen. stigs, dat. stig; pl. stigar".
        // All 10 compounds mean "path", not "tigr" (ten, decade).
        "afstigr" | "flugstigr" | "gagnstigr" | "glapstigr" | "hjástigr" | "hlaupstigr"
        | "launstigr" | "leynistigr" | "vástigr" | "þverstigr" => {
            Some(CompoundOverride::DirectClass {
                class: "noun.a.m",
                locator: "1910 (s.v. stigr; noun.a.m per Zoega 1910 and Cleasby-Vigfusson 1874)",
            })
        }
        // Zoëga (1910) glosses confirm the shorter headword in these 5 compounds:
        "hofseiðr" => Some(CompoundOverride::AllowShorterHead {
            shorter_norm: "eiðr", // "temple-oath", not seiðr (coalfish)
        }),
        "markland" => Some(CompoundOverride::AllowShorterHead {
            shorter_norm: "land", // "forest-land", not kland (molestation)
        }),
        "þangatferð" => Some(CompoundOverride::AllowShorterHead {
            shorter_norm: "ferð", // "a journey thither", not atferð
        }),
        "skipaleiga" => Some(CompoundOverride::AllowShorterHead {
            shorter_norm: "leiga", // "hire of a ship", not aleiga
        }),
        "tilœskingarsonr" => Some(CompoundOverride::AllowShorterHead {
            shorter_norm: "sonr", // "adopted son", not til + œskingarsonr
        }),
        // Longer heads are Zoëga compounds of the exact same base with identical class:
        "erkibiskupsgarðr" => Some(CompoundOverride::AllowShorterHead {
            shorter_norm: "garðr", // biskupsgarðr -> noun.a.m
        }),
        "kveldmáltíð" => Some(CompoundOverride::AllowShorterHead {
            shorter_norm: "tíð", // máltíð -> noun.i.f
        }),
        "eldhúsdyrr" => Some(CompoundOverride::AllowShorterHead {
            shorter_norm: "dyrr", // húsdyrr -> noun.c.f
        }),
        _ => None,
    }
}

/// Assigns compound last-part table links to Zoëga-only nouns, verbs, and adjectives that lack
/// dictionary endings, using verified Wiktionary base entries whose `forms` have already been
/// populated.
///
/// Forms are NOT materialized into the pack to keep pack size within the 5,000,000 B limit;
/// runtime callers resolve them on demand via [`wurda_lexicon::Pack::resolve_compound_forms`].
///
/// Guards against false shorter splits: when a longer known word of the same POS and compatible
/// gender (including `None`) also matches a valid prefix (including `-r`-stripped nominative
/// stems), the loop does NOT silently fall through to a shorter suffix unless a source-verified
/// decision in [`compound_split_override`] allows it.
///
/// Measured on Wiktionary compounds (excluding [`EXCLUDED_COMPOUND_SUFFIXES`], minimum base
/// length 3 chars, unique non-Zoëga-only head with matching POS and gender):
/// - Class accuracy: 129/131 (98.47%), with the only two misses being `líkhamr` and `orðstírr`.
/// - Cell accuracy (counting `ǿ`/`œ` equivalence): 2,965/3,045 (97.37%) raw; 2,908/2,953 (98.48%)
///   excluding three entries with Wiktionary template errors (`baðkona`, `fyrtelja`, `vantempran`,
///   92 cells total).
pub fn assign_zoega_compound_tables(entries: &mut [EntryInput], stats: &mut ZoegaStats) {
    let mut known_first_parts: BTreeSet<String> = BTreeSet::new();
    let mut known_first_parts_stem: BTreeSet<String> = BTreeSet::new();
    for p in ["á", "í", "ó", "ú"] {
        known_first_parts_stem.insert(p.to_owned());
    }
    let mut heads: BTreeMap<CompoundHeadKey, Vec<CompoundHeadCandidate>> = BTreeMap::new();
    type AnyHeadCandidate = (Option<Gender>, Option<String>);
    let mut all_heads: BTreeMap<(String, Pos), Vec<AnyHeadCandidate>> = BTreeMap::new();

    for entry in entries.iter() {
        let norm = normalize_zoega_word(&entry.lemma);
        let stem = norm.trim_end_matches('-');
        if stem.chars().count() >= 2 {
            known_first_parts.insert(stem.to_owned());
            known_first_parts_stem.insert(stem.to_owned());
            if let Some(stripped) = stem.strip_suffix('r')
                && stripped.chars().count() >= 2
            {
                known_first_parts_stem.insert(stripped.to_owned());
            }
            for (doubled, single) in [("nn", "n"), ("ll", "l"), ("ss", "s")] {
                if let Some(stripped) = stem.strip_suffix(doubled)
                    && stripped.chars().count() >= 1
                {
                    let mut single_stem = stripped.to_owned();
                    single_stem.push_str(single);
                    if single_stem.chars().count() >= 2 {
                        known_first_parts_stem.insert(single_stem);
                    }
                }
            }
        }
        if matches!(entry.pos, Pos::Noun | Pos::Verb | Pos::Adj) {
            let gender = entry.gender.as_ref().map(|g| g.value);
            let cls = entry.class.as_ref().map(|c| c.value.clone());
            all_heads
                .entry((norm.clone(), entry.pos))
                .or_default()
                .push((gender, cls.clone()));
            if !is_zoega_only(entry) && !entry.forms.is_empty() {
                heads
                    .entry((norm, entry.pos, gender))
                    .or_default()
                    .push((entry.id.clone(), cls));
            }
        }
    }

    let first_part_matches_in = |prefix: &str, set: &BTreeSet<String>| -> bool {
        for link in COMPOUND_LINKING_ELEMENTS {
            if link.is_empty() {
                if set.contains(prefix) {
                    return true;
                }
            } else if let Some(stem) = prefix.strip_suffix(link)
                && stem.chars().count() >= 2
                && set.contains(stem)
            {
                return true;
            }
        }
        false
    };

    for entry in entries.iter_mut() {
        if !is_zoega_only(entry)
            || !matches!(entry.pos, Pos::Noun | Pos::Verb | Pos::Adj)
            || entry.class.is_some()
            || !entry.forms.is_empty()
        {
            continue;
        }
        let norm = normalize_zoega_word(&entry.lemma);
        let gender = entry.gender.as_ref().map(|g| g.value);

        let override_decision = compound_split_override(&norm);
        if let Some(CompoundOverride::DirectClass { class, locator }) = override_decision {
            let comp_source = SourceInput::Work {
                work: ZOEGA_WORK_ID.to_owned(),
                locator: locator.to_owned(),
            };
            if !entry.sources.iter().any(|s| s == &comp_source) {
                entry.sources.push(comp_source.clone());
            }
            entry.class = Some(FactInput {
                value: class.to_owned(),
                source: comp_source,
                review: entry.review.clone(),
            });
            *stats
                .class_rule_counts
                .entry("compound_stigr_source".to_owned())
                .or_insert(0) += 1;
            stats.no_table_count = stats.no_table_count.saturating_sub(1);
            continue;
        }

        let allowed_shorter = match override_decision {
            Some(CompoundOverride::AllowShorterHead { shorter_norm }) => Some(shorter_norm),
            _ => None,
        };

        // Search from shortest prefix (longest base suffix) upward so nested compounds match
        // their largest attested head. Record whether any longer known word fits so we never
        // silently fall through to a shorter false split.
        let mut matched: Option<(String, Option<String>)> = None;
        let mut blocked_by_longer = false;
        for (byte_idx, _) in norm.char_indices().skip(1) {
            let prefix = &norm[..byte_idx];
            let suffix = &norm[byte_idx..];
            if suffix.chars().count() < 3 || EXCLUDED_COMPOUND_SUFFIXES.contains(&suffix) {
                continue;
            }
            let exact_first_ok = first_part_matches_in(prefix, &known_first_parts);
            let stem_first_ok =
                exact_first_ok || first_part_matches_in(prefix, &known_first_parts_stem);
            if !stem_first_ok {
                continue;
            }
            if exact_first_ok
                && !blocked_by_longer
                && let Some(cands) = heads.get(&(suffix.to_owned(), entry.pos, gender))
                && cands.len() == 1
            {
                matched = Some(cands[0].clone());
                break;
            }
            if allowed_shorter == Some(suffix)
                && exact_first_ok
                && let Some(cands) = heads.get(&(suffix.to_owned(), entry.pos, gender))
                && cands.len() == 1
            {
                matched = Some(cands[0].clone());
                break;
            }
            // If a longer known word of matching POS and compatible gender exists here, do not
            // silently fall through to a shorter suffix.
            if allowed_shorter.is_none()
                && let Some(cands) = all_heads.get(&(suffix.to_owned(), entry.pos))
                && cands
                    .iter()
                    .any(|(cg, _)| cg.is_none() || gender.is_none() || *cg == gender)
            {
                blocked_by_longer = true;
            }
        }

        if let Some((base_id, base_class)) = matched {
            let locator = format!("1910 ({COMPOUND_LAST_PART_MARKER}{base_id})");
            let comp_source = SourceInput::Work {
                work: ZOEGA_WORK_ID.to_owned(),
                locator,
            };
            if !entry.sources.iter().any(|s| s == &comp_source) {
                entry.sources.push(comp_source.clone());
            }
            if let Some(cls) = base_class {
                entry.class = Some(FactInput {
                    value: cls,
                    source: comp_source,
                    review: entry.review.clone(),
                });
            }
            *stats
                .class_rule_counts
                .entry("compound_last_part".to_owned())
                .or_insert(0) += 1;
            stats.no_table_count = stats.no_table_count.saturating_sub(1);
        }
    }
}

/// Verifies `source` SHA-256, parses Zoëga entries, strictly merges matching records into
/// `wiktionary_entries` (Wiktionary leads), assigns permanent IDs for Zoëga-only entries,
/// and appends them to `wiktionary_entries`.
pub fn merge_zoega(
    source: ZoegaSource<'_>,
    language: &str,
    build_date: &str,
    wiktionary_entries: &mut Vec<EntryInput>,
    alt_spellings_by_id: &BTreeMap<String, Vec<String>>,
    id_map: &mut IdMap,
) -> Result<ZoegaStats, ZoegaError> {
    let (stats, _pointers) = merge_zoega_with_pointers(
        source,
        language,
        build_date,
        wiktionary_entries,
        alt_spellings_by_id,
        id_map,
        true,
    )?;
    Ok(stats)
}

/// Same as [`merge_zoega`], also returning resolved/raw form cross-reference pointers and
/// allowing callers to disable numbered-sense splitting when checking pack-size budgets.
pub fn merge_zoega_with_pointers(
    source: ZoegaSource<'_>,
    language: &str,
    build_date: &str,
    wiktionary_entries: &mut Vec<EntryInput>,
    alt_spellings_by_id: &BTreeMap<String, Vec<String>>,
    id_map: &mut IdMap,
    split_senses: bool,
) -> Result<(ZoegaStats, Vec<ZoegaFormPointer>), ZoegaError> {
    let raw_bytes = fs::read(source.path)?;
    let actual_sha = sha256_hex(&raw_bytes);
    let expected_sha = source.sha256.trim().to_ascii_lowercase();
    if actual_sha != expected_sha {
        return Err(ZoegaError::HashMismatch {
            expected: expected_sha,
            actual: actual_sha,
        });
    }

    let raw_entries: Vec<RawZoegaEntry> = serde_json::from_slice(&raw_bytes)?;
    let mut stats = ZoegaStats {
        total_records: raw_entries.len(),
        ..ZoegaStats::default()
    };

    // Build three lookup tiers so exact lemma matches always beat alternate spellings,
    // and accent-only pairs require POS, gender, inflection, and gloss-meaning agreement.
    let mut exact_index: BTreeMap<(String, Pos, Option<Gender>), Vec<usize>> = BTreeMap::new();
    let mut alt_index: BTreeMap<(String, Pos, Option<Gender>), Vec<usize>> = BTreeMap::new();
    let mut accent_index: BTreeMap<(String, Pos, Option<Gender>), Vec<usize>> = BTreeMap::new();
    let mut by_headword: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut wikt_gloss_tokens: Vec<BTreeSet<String>> = Vec::with_capacity(wiktionary_entries.len());

    for (idx, entry) in wiktionary_entries.iter().enumerate() {
        let mut gtoks = BTreeSet::new();
        for s in &entry.senses {
            for g in &s.glosses {
                gtoks.extend(gloss_tokens(&g.text));
            }
        }
        wikt_gloss_tokens.push(gtoks);

        let exact_key = normalize_zoega_word(&entry.lemma);
        let gender = entry.gender.as_ref().map(|g| g.value);
        exact_index
            .entry((exact_key.clone(), entry.pos, gender))
            .or_default()
            .push(idx);
        accent_index
            .entry((strip_acute(&exact_key), entry.pos, gender))
            .or_default()
            .push(idx);
        by_headword.entry(exact_key.clone()).or_default().push(idx);

        if let Some(alts) = alt_spellings_by_id.get(&entry.id) {
            for alt in alts {
                let norm = normalize_zoega_word(alt);
                if !norm.is_empty() && norm != exact_key {
                    alt_index
                        .entry((norm.clone(), entry.pos, gender))
                        .or_default()
                        .push(idx);
                    accent_index
                        .entry((strip_acute(&norm), entry.pos, gender))
                        .or_default()
                        .push(idx);
                    by_headword.entry(norm).or_default().push(idx);
                }
            }
        }
    }

    let doubtful_set: BTreeSet<&str> = DOUBTFUL_O_DIAERESIS_HEADWORDS.into_iter().collect();
    let mut seen_doubtful = BTreeSet::new();
    let mut zoega_only_items: Vec<ImportedEntry> = Vec::new();
    let mut form_pointers: Vec<ZoegaFormPointer> = Vec::new();
    let mut occurrence_by_key: BTreeMap<(String, String), usize> = BTreeMap::new();

    for raw in raw_entries {
        let raw_word: String = raw.word.trim().nfc().collect();
        let defs: Vec<String> = raw
            .definitions
            .into_iter()
            .map(|d| d.trim().nfc().collect::<String>())
            .filter(|d| !d.is_empty())
            .collect();
        if raw_word.is_empty() || defs.is_empty() {
            stats.skipped_empty += 1;
            continue;
        }

        if doubtful_set.contains(raw_word.as_str()) && seen_doubtful.insert(raw_word.clone()) {
            stats.doubtful_o_diaeresis.push(raw_word.clone());
        }

        let corrected_headword = HEADWORD_CORRECTIONS
            .iter()
            .find(|&&(raw, _, _)| raw == raw_word.as_str())
            .map(|&(_, fixed, loc)| (fixed, loc));
        let lemma = if let Some((fixed, _)) = corrected_headword {
            normalize_zoega_word(fixed)
        } else {
            normalize_zoega_word(&raw_word)
        };
        let homographs = split_zoega_homographs(&defs);
        if homographs.len() > 1 {
            stats.split_entries += homographs.len() - 1;
        }

        for part_defs in homographs {
            let joined_raw = part_defs.join(" ");
            let (joined_fixed, mut ocr_fixes) = apply_ocr_fixes(&raw_word, &joined_raw);
            if let Some((fixed, loc)) = corrected_headword {
                ocr_fixes.push(ZoegaOcrFix {
                    headword: lemma.clone(),
                    from: raw_word.clone(),
                    to: fixed.to_owned(),
                    source_work: ZOEGA_WORK_ID.to_owned(),
                    locator: loc.to_owned(),
                });
            }
            for fix in &ocr_fixes {
                stats.ocr_fixes.push(fix.clone());
            }
            let sense_sources: Vec<SourceInput> = if !ocr_fixes.is_empty() {
                let mut seen_src = Vec::new();
                for fix in &ocr_fixes {
                    let src = SourceInput::Work {
                        work: fix.source_work.clone(),
                        locator: fix.locator.clone(),
                    };
                    if !seen_src.contains(&src) {
                        seen_src.push(src);
                    }
                }
                seen_src
            } else {
                vec![SourceInput::Work {
                    work: ZOEGA_WORK_ID.to_owned(),
                    locator: format!("s.v. {raw_word}"),
                }]
            };
            let ocr_note = if ocr_fixes.is_empty() {
                None
            } else {
                let parts: Vec<String> = ocr_fixes
                    .iter()
                    .map(|fix| {
                        format!(
                            "OCR fix: {} -> {}, cf. {} {}",
                            fix.from, fix.to, fix.source_work, fix.locator
                        )
                    })
                    .collect();
                Some(format!(" [{}]", parts.join("; ")))
            };
            let entry_source = SourceInput::Work {
                work: ZOEGA_WORK_ID.to_owned(),
                locator: "1910".to_owned(),
            };
            let review = ReviewInput {
                status: ReviewStatus::Imported,
                by: None,
                date: None,
            };

            let head_kind = parse_zoega_head(&raw_word, &joined_fixed);
            let header = match head_kind {
                ZoegaHeadKind::FormPointer { target_lemma } => {
                    stats.form_pointers += 1;
                    form_pointers.push(ZoegaFormPointer {
                        form_lemma: lemma.clone(),
                        target_lemma,
                    });
                    continue;
                }
                ZoegaHeadKind::Parsed(h) => Some(h),
                ZoegaHeadKind::Unparsed => {
                    stats.unparsed_pos_count += 1;
                    None
                }
            };

            let cleaned_body = match &header {
                Some(h) => {
                    let body = joined_fixed[h.body_start..].trim();
                    if body.is_empty() {
                        joined_fixed.trim().to_owned()
                    } else {
                        body.to_owned()
                    }
                }
                None => joined_fixed.trim().to_owned(),
            };

            let z_head_toks = gloss_tokens(truncate_chars(&cleaned_body, 180));

            let matched_idx = header.as_ref().and_then(|hdr| {
                // Tier 1: exact normalized headword.
                if let Some(cands) = lookup_strict_candidates(&exact_index, &lemma, hdr)
                    && let Some(idx) =
                        disambiguate_by_gloss(&cands, &z_head_toks, &wikt_gloss_tokens)
                {
                    return Some((idx, false));
                }
                // Tier 2: Wiktionary-listed alternate spelling.
                if let Some(cands) = lookup_strict_candidates(&alt_index, &lemma, hdr)
                    && let Some(idx) =
                        disambiguate_by_gloss(&cands, &z_head_toks, &wikt_gloss_tokens)
                {
                    return Some((idx, true));
                }
                // Tier 3: acute-accent-stripped spelling ONLY with POS, gender,
                // inflection compatibility, and gloss meaning overlap.
                let stripped = strip_acute(&lemma);
                if let Some(cands) = lookup_strict_candidates(&accent_index, &stripped, hdr) {
                    let compatible: Vec<usize> = cands
                        .into_iter()
                        .filter(|&i| {
                            let target = &wiktionary_entries[i];
                            let target_lemma = normalize_zoega_word(&target.lemma);
                            if target_lemma == lemma {
                                return false;
                            }
                            if !inflection_compatible(hdr, target) {
                                return false;
                            }
                            !z_head_toks.is_disjoint(&wikt_gloss_tokens[i])
                        })
                        .collect();
                    if let Some(idx) =
                        disambiguate_by_gloss(&compatible, &z_head_toks, &wikt_gloss_tokens)
                    {
                        return Some((idx, true));
                    }
                }
                None
            });

            let sense_texts: Vec<String> = if split_senses {
                split_numbered_senses(&cleaned_body)
            } else {
                vec![cleaned_body.clone()]
            };

            if let Some((target_idx, via_variant)) = matched_idx {
                let target = &mut wiktionary_entries[target_idx];
                for (si, stext) in sense_texts.into_iter().enumerate() {
                    let mut text = stext;
                    if si == 0
                        && let Some(note) = &ocr_note
                    {
                        text.push_str(note);
                    }
                    let next_id = format!("s{}", target.senses.len() + 1);
                    target.senses.push(SenseInput {
                        id: next_id,
                        glosses: vec![GlossInput {
                            lang: "en".to_owned(),
                            text,
                            source: entry_source.clone(),
                            review: review.clone(),
                        }],
                        tags: vec![ZOEGA_WORK_ID.to_owned()],
                    });
                }
                if !target.sources.iter().any(|s| s == &entry_source) {
                    target.sources.push(entry_source);
                }
                if !ocr_fixes.is_empty() {
                    for src in &sense_sources {
                        if !target.sources.iter().any(|s| s == src) {
                            target.sources.push(src.clone());
                        }
                    }
                }
                stats.merged_into_wiktionary += 1;
                if via_variant {
                    stats.spelling_variant_merges += 1;
                }
                continue;
            }

            if let Some(cands) = by_headword.get(&lemma) {
                let cand_descs: Vec<String> = cands
                    .iter()
                    .map(|&i| {
                        let e = &wiktionary_entries[i];
                        let g = e
                            .gender
                            .as_ref()
                            .map(|g| format!("{:?}", g.value))
                            .unwrap_or_else(|| "-".to_owned());
                        format!("{} ({:?}, {g})", e.id, e.pos)
                    })
                    .collect();
                stats.unsure_matches.push(ZoegaUnsureMatch {
                    headword: lemma.clone(),
                    zoega_pos: header.as_ref().map(|h| format!("{:?}", h.pos)),
                    zoega_gender: header
                        .as_ref()
                        .and_then(|h| h.gender.map(|g| format!("{g:?}"))),
                    wiktionary_candidates: cand_descs,
                });
            }

            let (pos, gender_val, affix) = match &header {
                Some(h) => (h.pos, h.gender, h.affix),
                None => (Pos::X, None, None),
            };
            let gender = gender_val.map(|g| FactInput {
                value: g,
                source: entry_source.clone(),
                review: review.clone(),
            });

            let (class_fact, stems_fact, overrides) = if let Some(ref hdr) = header {
                match classify_zoega_entry(&lemma, hdr) {
                    Some(classified) => {
                        let endings_source = SourceInput::Work {
                            work: ZOEGA_WORK_ID.to_owned(),
                            locator: ZOEGA_DICT_ENDINGS_LOCATOR.to_owned(),
                        };
                        *stats
                            .class_rule_counts
                            .entry(classified.rule.to_owned())
                            .or_insert(0) += 1;
                        let cls = Some(FactInput {
                            value: classified.class_id.to_owned(),
                            source: endings_source.clone(),
                            review: review.clone(),
                        });
                        let stems = classified.stems.map(|s| FactInput {
                            value: s,
                            source: endings_source.clone(),
                            review: review.clone(),
                        });
                        let ovs = classified
                            .full_table_overrides
                            .into_iter()
                            .map(|(slot, form)| FormOverrideInput {
                                slot: slot.to_owned(),
                                kind: OverrideKind::FullTable,
                                form: Some(form),
                                source: endings_source.clone(),
                                review: review.clone(),
                            })
                            .collect();
                        (cls, stems, ovs)
                    }
                    None => {
                        if matches!(pos, Pos::Noun | Pos::Verb | Pos::Adj) {
                            stats.no_table_count += 1;
                        }
                        (None, None, Vec::new())
                    }
                }
            } else {
                (None, None, Vec::new())
            };

            let pos_str = format!("{pos:?}").to_ascii_lowercase();
            let occ_key = (raw_word.clone(), pos_str.clone());
            let occ = {
                let slot = occurrence_by_key.entry(occ_key).or_insert(0);
                *slot += 1;
                *slot
            };
            let etym_num = if occ == 1 {
                String::new()
            } else {
                occ.to_string()
            };

            let mut sources = vec![entry_source.clone()];
            if !ocr_fixes.is_empty() {
                for src in &sense_sources {
                    if !sources.contains(src) {
                        sources.push(src.clone());
                    }
                }
            }

            let senses: Vec<SenseInput> = sense_texts
                .into_iter()
                .enumerate()
                .map(|(si, mut stext)| {
                    if si == 0
                        && let Some(note) = &ocr_note
                    {
                        stext.push_str(note);
                    }
                    SenseInput {
                        id: format!("s{}", si + 1),
                        glosses: vec![GlossInput {
                            lang: "en".to_owned(),
                            text: stext,
                            source: entry_source.clone(),
                            review: review.clone(),
                        }],
                        tags: vec![ZOEGA_WORK_ID.to_owned()],
                    }
                })
                .collect();

            let entry = EntryInput {
                id: String::new(),
                lang: language.to_owned(),
                lemma: lemma.clone(),
                pos,
                affix,
                gender,
                class: class_fact,
                stems: stems_fact,
                overrides,
                senses,
                name: None,
                wiktionary_forms: Vec::new(),
                rune_keys: Vec::new(),
                sources,
                review,
                forms: Vec::new(),
                etymology: EtymologyInput::default(),
            };

            let import_key = ImportKey {
                page: format!("zoega:{raw_word}"),
                pos: pos_str,
                etymology_number: etym_num,
            };
            zoega_only_items.push(ImportedEntry {
                key: import_key,
                attribution_id: format!("{ZOEGA_WORK_ID}:{raw_word}"),
                entry,
            });
        }
    }

    if !zoega_only_items.is_empty() {
        id_map.assign_ids_with_mode(
            &mut zoega_only_items,
            language,
            build_date,
            AssignMode::AllowNewWithUnmatched,
        )?;
        stats.zoega_only_added = zoega_only_items.len();
        wiktionary_entries.extend(zoega_only_items.into_iter().map(|i| i.entry));
    }

    Ok((stats, form_pointers))
}

/// Normalizes a Zoëga headword or spelling: NFC and `ö -> ǫ` / `Ö -> Ǫ`.
pub fn normalize_zoega_word(input: &str) -> String {
    let nfc: String = input.trim().nfc().collect();
    let mut out = String::with_capacity(nfc.len());
    for ch in nfc.chars() {
        match ch {
            'ö' => out.push('ǫ'),
            'Ö' => out.push('Ǫ'),
            other => out.push(other),
        }
    }
    out
}

fn strip_acute(input: &str) -> String {
    input
        .nfd()
        .filter(|&c| c != '\u{0301}')
        .nfc()
        .collect::<String>()
}

fn truncate_chars(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

fn gloss_tokens(s: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut word = String::new();
    let push_word = |w: &mut String, out: &mut BTreeSet<String>| {
        if w.len() >= 3 && !GLOSS_STOP_WORDS.contains(&w.as_str()) {
            out.insert(w.clone());
            if let Some(stem) = w.strip_suffix("ies")
                && stem.len() >= 2
            {
                out.insert(format!("{stem}y"));
            } else if let Some(stem) = w.strip_suffix("es")
                && stem.len() >= 3
            {
                out.insert(stem.to_owned());
            } else if let Some(stem) = w.strip_suffix('s')
                && stem.len() >= 3
                && !stem.ends_with('s')
            {
                out.insert(stem.to_owned());
            }
        }
        w.clear();
    };
    for ch in s.chars() {
        if ch.is_ascii_alphabetic() {
            word.push(ch.to_ascii_lowercase());
        } else {
            push_word(&mut word, &mut out);
        }
    }
    push_word(&mut word, &mut out);
    out
}

fn lookup_strict_candidates(
    index: &BTreeMap<(String, Pos, Option<Gender>), Vec<usize>>,
    key_lemma: &str,
    hdr: &ParsedZoegaHeader,
) -> Option<Vec<usize>> {
    if let Some(v) = index.get(&(key_lemma.to_owned(), hdr.pos, hdr.gender)) {
        return Some(v.clone());
    }
    if hdr.gender.is_some()
        && let Some(v) = index.get(&(key_lemma.to_owned(), hdr.pos, None))
    {
        return Some(v.clone());
    }
    None
}

fn disambiguate_by_gloss(
    cands: &[usize],
    z_toks: &BTreeSet<String>,
    wikt_toks: &[BTreeSet<String>],
) -> Option<usize> {
    if cands.is_empty() {
        return None;
    }
    if cands.len() == 1 {
        return Some(cands[0]);
    }
    if z_toks.is_empty() {
        return None;
    }
    let mut best_score = 0usize;
    let mut best_idx = None;
    let mut tie = false;
    for &idx in cands {
        let score = z_toks.intersection(&wikt_toks[idx]).count();
        if score > best_score {
            best_score = score;
            best_idx = Some(idx);
            tie = false;
        } else if score == best_score && score > 0 {
            tie = true;
        }
    }
    if best_score > 0 && !tie {
        best_idx
    } else {
        None
    }
}

fn inflection_compatible(hdr: &ParsedZoegaHeader, target: &EntryInput) -> bool {
    if hdr.pos != Pos::Verb {
        return true;
    }
    let z_weak = hdr.hint == "að"
        || hdr.hint.contains("-ta")
        || hdr.hint.contains("-da")
        || hdr.hint.contains("-ða")
        || hdr.hint.contains("-tta")
        || hdr.hint.contains("-dda");
    let target_class = target.class.as_ref().map(|c| c.value.as_str());
    if z_weak && target_class == Some("verb.st") {
        return false;
    }
    let z_strong = hdr.hint.contains(';') && !z_weak;
    !(z_strong && target_class.is_some_and(|c| c.starts_with("verb.wk.")))
}

fn apply_ocr_fixes(raw_word: &str, text: &str) -> (String, Vec<ZoegaOcrFix>) {
    let mut out = text.to_owned();
    let mut fixes = Vec::new();
    for &(headword, from, to, source_work, locator) in &OCR_CORRECTIONS {
        if raw_word == headword && out.contains(from) {
            out = out.replace(from, to);
            fixes.push(ZoegaOcrFix {
                headword: normalize_zoega_word(raw_word),
                from: from.to_owned(),
                to: to.to_owned(),
                source_work: source_work.to_owned(),
                locator: locator.to_owned(),
            });
        }
    }
    (out, fixes)
}

fn match_roman_marker(s: &str) -> Option<(usize, usize)> {
    const MARKERS: [&str; 6] = ["I)", "II)", "III)", "IV)", "V)", "VI)"];
    MARKERS
        .iter()
        .find_map(|m| s.strip_prefix(m).map(|_| (0, m.len())))
}

/// Splits a Zoëga `definitions` slice on top-level Roman-numeral homograph markers (`I)`, `II)`,
/// etc., never on period-terminated sense headers like `I.` or `II.`).
fn split_zoega_homographs(defs: &[String]) -> Vec<Vec<String>> {
    // First pass: split elements that contain inline ` II) `, ` III) `, etc.
    let mut expanded: Vec<String> = Vec::new();
    for d in defs {
        let mut rest = d.as_str();
        while let Some(pos) = find_inline_roman_marker(rest) {
            let before = rest[..pos].trim();
            if !before.is_empty() {
                expanded.push(before.to_owned());
            }
            rest = rest[pos..].trim_start();
        }
        let tail = rest.trim();
        if !tail.is_empty() {
            expanded.push(tail.to_owned());
        }
    }

    let starts_with_roman_i = expanded
        .first()
        .is_some_and(|s| match_roman_marker(s.trim_start()).is_some());
    if !starts_with_roman_i {
        return vec![expanded];
    }

    let mut groups: Vec<Vec<String>> = Vec::new();
    let mut current: Vec<String> = Vec::new();
    for item in expanded {
        let trimmed = item.trim_start();
        if let Some((_, mlen)) = match_roman_marker(trimmed) {
            if !current.is_empty() {
                groups.push(current);
                current = Vec::new();
            }
            let after = trimmed[mlen..].trim_start();
            if !after.is_empty() {
                current.push(after.to_owned());
            }
        } else {
            current.push(item);
        }
    }
    if !current.is_empty() {
        groups.push(current);
    }
    if groups.is_empty() {
        vec![defs.to_vec()]
    } else {
        groups
    }
}

fn find_inline_roman_marker(s: &str) -> Option<usize> {
    const INLINE: [&str; 5] = [" II)", " III)", " IV)", " V)", " VI)"];
    let mut best: Option<usize> = None;
    for pat in INLINE {
        if let Some(idx) = s.find(pat) {
            let after_idx = idx + pat.len();
            let valid_boundary = after_idx == s.len()
                || s[after_idx..]
                    .chars()
                    .next()
                    .is_some_and(char::is_whitespace);
            if valid_boundary {
                let start = idx + 1;
                best = Some(best.map_or(start, |b| b.min(start)));
            }
        }
    }
    best
}

fn parse_pos_prefix(rest: &str) -> Option<(Pos, Option<Gender>, &'static str)> {
    const TABLE: &[(&str, Pos, Option<Gender>)] = &[
        ("card. numb.", Pos::Num, None),
        ("card. num.", Pos::Num, None),
        ("ord. numb.", Pos::Num, None),
        ("ord. num.", Pos::Num, None),
        ("indef. pron.", Pos::Pron, None),
        ("indef. pr.", Pos::Pron, None),
        ("pers. pron.", Pos::Pron, None),
        ("pers. pr.", Pos::Pron, None),
        ("dem. pron.", Pos::Pron, None),
        ("dem. pr.", Pos::Pron, None),
        ("poss. pron.", Pos::Pron, None),
        ("poss. pr.", Pos::Pron, None),
        ("rel. pron.", Pos::Pron, None),
        ("rel. pr.", Pos::Pron, None),
        ("interrog. pron.", Pos::Pron, None),
        ("interrog. pr.", Pos::Pron, None),
        ("refl. pron.", Pos::Pron, None),
        ("refl. pr.", Pos::Pron, None),
        ("rel. part.", Pos::Part, None),
        ("neg. part.", Pos::Part, None),
        ("comp. adv.", Pos::Adv, None),
        ("superl. adv.", Pos::Adv, None),
        ("compar. adv.", Pos::Adv, None),
        ("interj.", Pos::Intj, None),
        ("int.", Pos::Intj, None),
        ("conj.", Pos::Cconj, None),
        ("prep.", Pos::Adp, None),
        ("pron.", Pos::Pron, None),
        ("part.", Pos::Part, None),
        ("numb.", Pos::Num, None),
        ("num.", Pos::Num, None),
        ("adv.", Pos::Adv, None),
        ("adj.", Pos::Adj, None),
        ("pr. p.", Pos::Adj, None),
        ("pres. p.", Pos::Adj, None),
        ("p.p.", Pos::Adj, None),
        ("pp.", Pos::Adj, None),
        ("ger.", Pos::Adj, None),
        ("m.", Pos::Noun, Some(Gender::Masc)),
        ("f.", Pos::Noun, Some(Gender::Fem)),
        ("n.", Pos::Noun, Some(Gender::Neut)),
        ("v.", Pos::Verb, None),
        ("a.", Pos::Adj, None),
    ];
    for &(pfx, pos, gender) in TABLE {
        if let Some(after) = rest.strip_prefix(pfx)
            && (after.is_empty()
                || after.starts_with(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ':')))
        {
            return Some((pos, gender, pfx));
        }
    }
    if rest.starts_with("prep ") {
        return Some((Pos::Adp, None, "prep"));
    }
    None
}

fn consume_parens_and_commas(input: &str) -> (usize, String) {
    let bytes_start = input.as_ptr() as usize;
    let mut rest = input.trim_start();
    let mut hints = Vec::new();
    while rest.starts_with('(') {
        let Some(end) = rest.find(')') else {
            break;
        };
        hints.push(rest[1..end].trim());
        rest = rest[end + 1..].trim_start();
        if let Some(after_comma) = rest.strip_prefix(',') {
            rest = after_comma.trim_start();
        }
    }
    let offset = rest.as_ptr() as usize - bytes_start;
    (offset, hints.join("; "))
}

fn extract_pointer_target(after: &str) -> Option<String> {
    let trimmed = after.trim_start().trim_start_matches(['‘', '’', '\'', '"']);
    let raw_tok = trimmed
        .split(|c: char| {
            c.is_whitespace() || matches!(c, ',' | ';' | '.' | ':' | '’' | '\'' | '"' | ')')
        })
        .find(|t| !t.is_empty())?;
    let clean = raw_tok.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '́');
    if clean.is_empty() {
        None
    } else {
        Some(normalize_zoega_word(clean))
    }
}

fn parse_form_pointer(text: &str) -> Option<String> {
    let t = text.trim();
    if let Some(after) = t.strip_prefix("from ") {
        return extract_pointer_target(after);
    }
    if let Some(after) = t.strip_prefix("= ") {
        // Only treat as a pure spelling pointer when it is a single short word reference.
        let tok_count = after.split_whitespace().count();
        if tok_count <= 2 && !after.contains(')') {
            return extract_pointer_target(after);
        }
    }
    const FORM_TAGS: &[&str] = &[
        "gen. pl. from ",
        "gen. sg. from ",
        "gen. sing. from ",
        "dat. pl. from ",
        "dat. sg. from ",
        "dat. sing. from ",
        "acc. pl. from ",
        "acc. sg. from ",
        "acc. sing. from ",
        "nom. pl. from ",
        "nom. sg. from ",
        "nom. sing. from ",
        "gen. from ",
        "dat. from ",
        "acc. from ",
        "nom. from ",
        "pl. from ",
        "sg. from ",
        "sing. from ",
        "pp. from ",
        "p.p. from ",
        "pr. p. from ",
        "pret. from ",
        "pret. pl. from ",
        "pret. sg. from ",
        "pres. from ",
        "pres. sg. from ",
        "imp. from ",
        "imperat. from ",
        "indic. from ",
        "subj. from ",
        "inf. from ",
        "pf. from ",
        "comp. from ",
        "superl. from ",
        "compar. from ",
        "neut. from ",
        "masc. from ",
        "fem. from ",
        "n. from ",
        "m. from ",
        "f. from ",
        "neut, dat. from ",
        "neut. dat. from ",
        "gen. sing. of ",
        "gen. pl. of ",
        "nom. pl. to ",
    ];
    for pat in FORM_TAGS {
        if let Some(after) = t.strip_prefix(pat) {
            // Keep lexicalized adverb/intensive entries like `used as an intensive` / `used as adv.`.
            if t.contains("used as ") {
                return None;
            }
            return extract_pointer_target(after);
        }
    }
    None
}

fn parse_zoega_head(raw_word: &str, joined: &str) -> ZoegaHeadKind {
    let trimmed = joined.trim_start();
    let leading_ws = joined.len() - trimmed.len();

    // 1. Lexicalized cross-reference entries (`gen. from X, used as adv. ...`).
    if trimmed.contains("used as adv.") || trimmed.contains("used as an intensive") {
        return ZoegaHeadKind::Parsed(ParsedZoegaHeader {
            pos: Pos::Adv,
            gender: None,
            affix: None,
            hint: String::new(),
            body_start: leading_ws,
        });
    }

    // 2. Pure form cross-references become pointers, not standalone entries.
    if let Some(target_lemma) = parse_form_pointer(trimmed) {
        return ZoegaHeadKind::FormPointer { target_lemma };
    }

    // 3. Explicit prefix/suffix entries (`all-`, `and-`, `auð-`, etc.).
    let affix = if raw_word.ends_with('-') && !raw_word.starts_with('-') {
        Some(AffixKind::Prefix)
    } else if raw_word.starts_with('-') && !raw_word.ends_with('-') {
        Some(AffixKind::Suffix)
    } else {
        None
    };

    // 4. Consume optional parenthetical endings/inflection hints.
    let (paren_off, hint) = consume_parens_and_commas(trimmed);
    let after_parens = &trimmed[paren_off..];

    if let Some((pos, gender, pfx)) = parse_pos_prefix(after_parens) {
        let mut rest = &after_parens[pfx.len()..];
        rest = rest.trim_start();
        // Strip secondary sub-tags like `pl.`, `indecl.`, `impers.`, `refl.`, `aux.`, `a.`, `n.`.
        if matches!(pos, Pos::Noun | Pos::Verb | Pos::Adj) {
            for sub in [
                "pl.", "sg.", "indecl.", "impers.", "refl.", "aux.", "pass.", "n.", "a.",
            ] {
                if let Some(after_sub) = rest.strip_prefix(sub)
                    && (after_sub.is_empty()
                        || after_sub
                            .starts_with(|c: char| c.is_whitespace() || c == ',' || c == ';'))
                {
                    rest = after_sub.trim_start();
                }
            }
        }
        // Strip a leading comma/semicolon after POS/sub-tags.
        if let Some(after_sep) = rest.strip_prefix(',').or_else(|| rest.strip_prefix(';')) {
            rest = after_sep.trim_start();
        }
        let body_start = rest.as_ptr() as usize - joined.as_ptr() as usize;
        return ZoegaHeadKind::Parsed(ParsedZoegaHeader {
            pos,
            gender,
            // Pack format allows `affix` only when `pos == Pos::X`.
            affix: (pos == Pos::X).then_some(affix).flatten(),
            hint,
            body_start,
        });
    }

    // 5. OCR-omitted `v.` after verb inflection hint like `(að), to break` or `(-tta, -tt), to hasten`.
    if !hint.is_empty()
        && (hint == "að" || parse_wk1_long_dental(&hint).is_some())
        && after_parens.starts_with("to ")
    {
        let body_start = after_parens.as_ptr() as usize - joined.as_ptr() as usize;
        return ZoegaHeadKind::Parsed(ParsedZoegaHeader {
            pos: Pos::Verb,
            gender: None,
            affix: None,
            hint,
            body_start,
        });
    }

    // 6. Prefix/suffix entries without explicit POS tag.
    if let Some(aff) = affix {
        return ZoegaHeadKind::Parsed(ParsedZoegaHeader {
            pos: Pos::X,
            gender: None,
            affix: Some(aff),
            hint,
            body_start: leading_ws + paren_off,
        });
    }

    ZoegaHeadKind::Unparsed
}

/// Splits top-level numbered senses (`1) ... 2) ... 3) ...`) when at least `1)` and `2)` appear
/// outside parentheses in order. Returns the single trimmed string otherwise.
fn split_numbered_senses(text: &str) -> Vec<String> {
    let mut positions: Vec<(usize, usize)> = Vec::new();
    let mut depth = 0usize;
    let mut expected_num = 1usize;
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => {
                depth += 1;
                i += 1;
            }
            b')' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b'0'..=b'9' if depth == 0 => {
                let prev_ok = i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b';';
                if prev_ok {
                    let start = i;
                    let mut j = i;
                    while j < bytes.len() && bytes[j].is_ascii_digit() {
                        j += 1;
                    }
                    if j < bytes.len()
                        && bytes[j] == b')'
                        && j + 1 < bytes.len()
                        && bytes[j + 1].is_ascii_whitespace()
                        && let Ok(num) = text[start..j].parse::<usize>()
                        && num == expected_num
                    {
                        positions.push((start, j + 1));
                        expected_num += 1;
                        i = j + 1;
                        continue;
                    }
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    if positions.len() < 2 {
        return vec![text.trim().to_owned()];
    }
    let mut out = Vec::with_capacity(positions.len() + 1);
    let preamble = text[..positions[0].0].trim().trim_end_matches(';').trim();
    if !preamble.is_empty() {
        out.push(preamble.to_owned());
    }
    for (idx, &(_, after_marker)) in positions.iter().enumerate() {
        let end = positions
            .get(idx + 1)
            .map_or(text.len(), |&(next_start, _)| next_start);
        let seg = text[after_marker..end].trim().trim_end_matches(';').trim();
        if !seg.is_empty() {
            out.push(seg.to_owned());
        }
    }
    if out.is_empty() {
        vec![text.trim().to_owned()]
    } else {
        out
    }
}

struct ZoegaClassMatch {
    rule: &'static str,
    class_id: &'static str,
    stems: Option<Vec<String>>,
    full_table_overrides: Vec<(&'static str, String)>,
}

/// Assigns verified inflection classes from dictionary endings printed in Zoëga (1910).
///
/// The five plain single-class rules measured below the required 98% cell-level accuracy gate
/// against Wiktionary (Part A) and are intentionally left disabled for Zoëga-only words:
/// - masculine `-i` (not `-ndi`), `noun.an.m`: 88.38% cell accuracy
/// - feminine `-a` (not `-ja`), `noun.on.f`: 95.11% cell accuracy
/// - feminine `-i`, `noun.in.f`: 93.75% cell accuracy
/// - feminine `-an`, `noun.i-an.f`: 94.51% cell accuracy
/// - neuter `-i`, `noun.ja.n`: 92.57% cell accuracy (67/69 = 97.10% class match)
fn classify_zoega_entry(lemma: &str, hdr: &ParsedZoegaHeader) -> Option<ZoegaClassMatch> {
    let norm_hint = hdr.hint.trim();

    // 1. m_s_ar: (-s, -ar), m. restricted to `-r` endings (`noun.a.m`: 1,226/1,248 = 98.24% cells
    //    matching on the Zoëga-filtered subset). `-ll` (75.00%), `-nn` (85.23%), and `-ss` (78.57%)
    //    fall below the 98% cell-accuracy gate and are disabled.
    if hdr.pos == Pos::Noun
        && hdr.gender == Some(Gender::Masc)
        && is_s_ar_hint(norm_hint)
        && lemma.ends_with('r')
    {
        return Some(ZoegaClassMatch {
            rule: "m_s_ar",
            class_id: "noun.a.m",
            stems: None,
            full_table_overrides: Vec::new(),
        });
    }

    // 2. m_compound_madr: compounds of maðr (24/24 = 100.00% on shared words).
    // Overrides are synthesized on demand via `madr_compound_overrides` to keep the pack compact.
    if hdr.pos == Pos::Noun
        && hdr.gender == Some(Gender::Masc)
        && madr_compound_overrides(lemma).is_some()
    {
        return Some(ZoegaClassMatch {
            rule: "m_compound_madr",
            class_id: "noun.c1.m",
            stems: None,
            full_table_overrides: Vec::new(),
        });
    }

    // 3. f_ing: feminine nouns in -ing (24/24 class match in Wiktionary; noun.o-ing.f = 430/432 = 99.54% cells).
    if hdr.pos == Pos::Noun && hdr.gender == Some(Gender::Fem) && lemma.ends_with("ing") {
        return Some(ZoegaClassMatch {
            rule: "f_ing",
            class_id: "noun.o-ing.f",
            stems: None,
            full_table_overrides: Vec::new(),
        });
    }

    // 4. v_ad_split: (að), v. ending in -a (excluding reflexive -st; 110/112 = 98.21% class match;
    //    verb.wk.2 = 7,878/7,980 = 98.72% cells, verb.wk.2.j = 420/420 = 100.00% cells).
    if hdr.pos == Pos::Verb && norm_hint == "að" && lemma.ends_with('a') {
        let class_id = if lemma.ends_with("ja") {
            "verb.wk.2.j"
        } else {
            "verb.wk.2"
        };
        return Some(ZoegaClassMatch {
            rule: "v_ad_split",
            class_id,
            stems: None,
            full_table_overrides: Vec::new(),
        });
    }

    // 5. v_wk1_long: -(ta|da|ða|tta|dda), -(tr|dr|ðr|ttr|ddr), v. restricted to the exact-stem
    //    subset verified 26/26 (100.00%) class match; verb.wk.1.long = 6,880/7,020 = 98.01% cells.
    if hdr.pos == Pos::Verb
        && lemma.ends_with('a')
        && !lemma.ends_with("ja")
        && !lemma.ends_with("va")
        && let Some(past) = parse_wk1_long_dental(norm_hint)
        && let Some(s1) = lemma.strip_suffix('a')
        && !s1.is_empty()
        && !ends_with_double_char(s1)
        && !(past == "da" && (s1.ends_with('m') || s1.ends_with("ng")))
    {
        let past_stem_suffix = past.strip_suffix('a').unwrap_or(past);
        let s2 = if past_stem_suffix.len() == 2
            && (s1.ends_with('ð') || s1.ends_with('d') || s1.ends_with('t'))
        {
            let mut chars = s1.chars();
            chars.next_back();
            format!("{}{}", chars.as_str(), past_stem_suffix)
        } else if past_stem_suffix.len() == 1 && s1.ends_with(past_stem_suffix) {
            s1.to_owned()
        } else {
            format!("{s1}{past_stem_suffix}")
        };
        return Some(ZoegaClassMatch {
            rule: "v_wk1_long",
            class_id: "verb.wk.1.long",
            stems: Some(vec![s1.to_owned(), s2.clone(), s2.clone(), s2]),
            full_table_overrides: Vec::new(),
        });
    }

    // 6. a_ligr: regular -ligr adjectives (33/33 = 100.00% class match; 11/11 = 100.00% form-of;
    //    28/28 non-typo non-decl-cell words = 100.00%).
    if hdr.pos == Pos::Adj && lemma.ends_with("ligr") {
        return Some(ZoegaClassMatch {
            rule: "a_ligr",
            class_id: "adj.a",
            stems: None,
            full_table_overrides: Vec::new(),
        });
    }

    None
}

fn is_s_ar_hint(hint: &str) -> bool {
    let mut parts = hint.split(',').map(str::trim);
    matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some("-s"), Some("-ar"), None)
    )
}

fn parse_wk1_long_dental(hint: &str) -> Option<&'static str> {
    let mut parts = hint.split(',').map(str::trim);
    let (Some(past), Some(pp), None) = (parts.next(), parts.next(), parts.next()) else {
        return None;
    };
    match (past, pp) {
        ("-ta", "-tr") => Some("ta"),
        ("-da", "-dr") => Some("da"),
        ("-ða", "-ðr") => Some("ða"),
        ("-tta", "-ttr") => Some("tta"),
        ("-dda", "-ddr") => Some("dda"),
        _ => None,
    }
}

fn ends_with_double_char(s: &str) -> bool {
    let mut chars = s.chars().rev();
    match (chars.next(), chars.next()) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}
