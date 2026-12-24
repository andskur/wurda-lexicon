//! Zoëga (1910) Old Icelandic dictionary importer, strict Wiktionary merger,
//! curated OCR fix layer, and verified inflection-class rules.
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
use wurda_lexicon::{Gender, OverrideKind, Pos, ReviewStatus, sha256_hex};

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

/// Curated OCR fixes verified against Cleasby-Vigfússon (1874).
/// Always emitted with `ReviewStatus::Imported` (never marked human-reviewed).
const OCR_CORRECTIONS: [(&str, &str, &str, &str); 1] = [("vatn", "vatris", "vatns", "s.v. vatn")];

/// All 16 inflected forms of `maðr` (masculine consonant stem `noun.c1.m`) used for
/// verified `-maðr` compounds (for example `úlundarmaðr`).
const MADR_SUFFIX_SLOTS: [(&str, &[&str]); 16] = [
    ("Case=Nom|Definite=Ind|Number=Sing", &["maðr"]),
    ("Case=Nom|Definite=Def|Number=Sing", &["maðrinn"]),
    ("Case=Acc|Definite=Ind|Number=Sing", &["mann"]),
    ("Case=Acc|Definite=Def|Number=Sing", &["manninn"]),
    ("Case=Dat|Definite=Ind|Number=Sing", &["manni"]),
    ("Case=Dat|Definite=Def|Number=Sing", &["manninum"]),
    ("Case=Gen|Definite=Ind|Number=Sing", &["manns"]),
    ("Case=Gen|Definite=Def|Number=Sing", &["mannsins"]),
    ("Case=Nom|Definite=Ind|Number=Plur", &["menn", "meðr"]),
    ("Case=Nom|Definite=Def|Number=Plur", &["menninir"]),
    ("Case=Acc|Definite=Ind|Number=Plur", &["menn", "meðr"]),
    ("Case=Acc|Definite=Def|Number=Plur", &["mennina"]),
    ("Case=Dat|Definite=Ind|Number=Plur", &["mǫnnum"]),
    ("Case=Dat|Definite=Def|Number=Plur", &["mǫnnunum"]),
    ("Case=Gen|Definite=Ind|Number=Plur", &["manna"]),
    ("Case=Gen|Definite=Def|Number=Plur", &["mannanna"]),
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

/// Summary statistics produced by [`merge_zoega`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZoegaStats {
    /// Total records read from the Zoëga JSON file.
    pub total_records: usize,
    /// Records with empty headword or empty definitions skipped.
    pub skipped_empty: usize,
    /// Entries strictly matched and appended as senses below Wiktionary senses.
    pub merged_into_wiktionary: usize,
    /// Entries added as Zoëga-only entries (no forms stored in pack).
    pub zoega_only_added: usize,
    /// Headword collisions kept separate because POS/gender did not uniquely match.
    pub unsure_matches: Vec<ZoegaUnsureMatch>,
    /// Doubtful `ö` headwords seen during import.
    pub doubtful_o_diaeresis: Vec<String>,
    /// OCR fixes applied during import (all marked `imported`).
    pub ocr_fixes: Vec<ZoegaOcrFix>,
    /// Count of Zoëga-only entries assigned a class, grouped by rule name.
    pub class_rule_counts: BTreeMap<String, usize>,
    /// Count of Zoëga-only nouns/verbs/adjectives left without a safe table.
    pub no_table_count: usize,
    /// Count of Zoëga records with no parsed POS (for example cross-references like `from róa.`).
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
    hint: String,
}

/// Returns `true` when `entry` originates solely from Zoëga (no Wiktionary source).
pub fn is_zoega_only(entry: &EntryInput) -> bool {
    !entry.sources.is_empty()
        && entry
            .sources
            .iter()
            .all(|s| matches!(s, SourceInput::Work { work, .. } if work == ZOEGA_WORK_ID))
}

/// Generates the 18 `FullTable` inflection overrides (`(slot, form)`) for a `-maðr` compound
/// (`noun.c1.m`, for example `úlundarmaðr`) without storing them inside the pack.
pub fn madr_compound_overrides(lemma: &str) -> Option<Vec<(&'static str, String)>> {
    if lemma == "maðr" {
        return None;
    }
    let prefix = lemma.strip_suffix("maðr")?;
    if prefix.is_empty() {
        return None;
    }
    let mut overrides = Vec::with_capacity(18);
    for &(slot, suffixes) in &MADR_SUFFIX_SLOTS {
        for suffix in suffixes {
            overrides.push((slot, format!("{prefix}{suffix}")));
        }
    }
    Some(overrides)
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

    // Index existing Wiktionary entries strictly by `(normalized_spelling, pos, gender)`
    // and loosely by `normalized_spelling` to record unsure matches.
    let mut strict_index: BTreeMap<(String, Pos, Option<Gender>), Vec<usize>> = BTreeMap::new();
    let mut by_headword: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (idx, entry) in wiktionary_entries.iter().enumerate() {
        let mut keys = BTreeSet::new();
        keys.insert(normalize_zoega_word(&entry.lemma));
        if let Some(alts) = alt_spellings_by_id.get(&entry.id) {
            for alt in alts {
                let norm = normalize_zoega_word(alt);
                if !norm.is_empty() {
                    keys.insert(norm);
                }
            }
        }
        let gender = entry.gender.as_ref().map(|g| g.value);
        for k in keys {
            strict_index
                .entry((k.clone(), entry.pos, gender))
                .or_default()
                .push(idx);
            by_headword.entry(k).or_default().push(idx);
        }
    }

    let doubtful_set: BTreeSet<&str> = DOUBTFUL_O_DIAERESIS_HEADWORDS.into_iter().collect();
    let mut seen_doubtful = BTreeSet::new();
    let mut zoega_only_items: Vec<ImportedEntry> = Vec::new();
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

        let lemma = normalize_zoega_word(&raw_word);
        let (gloss_raw, ocr_fix) = apply_ocr_fixes(&raw_word, &defs.join(" "));
        let sense_source = if let Some(fix) = &ocr_fix {
            stats.ocr_fixes.push(fix.clone());
            SourceInput::Work {
                work: fix.source_work.clone(),
                locator: fix.locator.clone(),
            }
        } else {
            SourceInput::Work {
                work: ZOEGA_WORK_ID.to_owned(),
                locator: format!("s.v. {raw_word}"),
            }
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

        let header = parse_zoega_header(&defs[0]);
        if header.is_none() {
            stats.unparsed_pos_count += 1;
        }

        if let Some(ref hdr) = header {
            let key = (lemma.clone(), hdr.pos, hdr.gender);
            if let Some(matches) = strict_index.get(&key)
                && matches.len() == 1
            {
                let target = &mut wiktionary_entries[matches[0]];
                let next_id = format!("s{}", target.senses.len() + 1);
                let mut sense_gloss = gloss_raw;
                if let Some(fix) = &ocr_fix {
                    sense_gloss.push_str(&format!(
                        " [OCR fix: {} -> {}, cf. {} {}]",
                        fix.from, fix.to, fix.source_work, fix.locator
                    ));
                }
                target.senses.push(SenseInput {
                    id: next_id,
                    glosses: vec![GlossInput {
                        lang: "en".to_owned(),
                        text: sense_gloss,
                        source: entry_source.clone(),
                        review: review.clone(),
                    }],
                    tags: vec![ZOEGA_WORK_ID.to_owned()],
                });
                if !target.sources.iter().any(|s| s == &entry_source) {
                    target.sources.push(entry_source);
                }
                if ocr_fix.is_some() && !target.sources.iter().any(|s| s == &sense_source) {
                    target.sources.push(sense_source);
                }
                stats.merged_into_wiktionary += 1;
                continue;
            }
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

        let (pos, gender_val) = match &header {
            Some(h) => (h.pos, h.gender),
            None => (Pos::X, None),
        };
        let gender = gender_val.map(|g| FactInput {
            value: g,
            source: entry_source.clone(),
            review: review.clone(),
        });

        let (class_fact, stems_fact, overrides) = if let Some(ref hdr) = header {
            match classify_zoega_entry(&lemma, hdr) {
                Some(classified) => {
                    *stats
                        .class_rule_counts
                        .entry(classified.rule.to_owned())
                        .or_insert(0) += 1;
                    let cls = Some(FactInput {
                        value: classified.class_id.to_owned(),
                        source: entry_source.clone(),
                        review: review.clone(),
                    });
                    let stems = classified.stems.map(|s| FactInput {
                        value: s,
                        source: entry_source.clone(),
                        review: review.clone(),
                    });
                    let ovs = classified
                        .full_table_overrides
                        .into_iter()
                        .map(|(slot, form)| FormOverrideInput {
                            slot: slot.to_owned(),
                            kind: OverrideKind::FullTable,
                            form: Some(form),
                            source: entry_source.clone(),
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
        if ocr_fix.is_some() {
            sources.push(sense_source);
        }

        let entry = EntryInput {
            id: String::new(),
            lang: language.to_owned(),
            lemma,
            pos,
            affix: None,
            gender,
            class: class_fact,
            stems: stems_fact,
            overrides,
            senses: vec![SenseInput {
                id: "s1".to_owned(),
                glosses: vec![GlossInput {
                    lang: "en".to_owned(),
                    text: gloss_raw,
                    source: entry_source,
                    review: review.clone(),
                }],
                tags: vec![ZOEGA_WORK_ID.to_owned()],
            }],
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

    Ok(stats)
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

fn apply_ocr_fixes(raw_word: &str, text: &str) -> (String, Option<ZoegaOcrFix>) {
    let mut out = text.to_owned();
    for &(headword, from, to, locator) in &OCR_CORRECTIONS {
        if raw_word == headword && out.contains(from) {
            out = out.replace(from, to);
            return (
                out,
                Some(ZoegaOcrFix {
                    headword: normalize_zoega_word(raw_word),
                    from: from.to_owned(),
                    to: to.to_owned(),
                    source_work: CLEASBY_WORK_ID.to_owned(),
                    locator: locator.to_owned(),
                }),
            );
        }
    }
    (out, None)
}

fn parse_zoega_header(def0: &str) -> Option<ParsedZoegaHeader> {
    let mut rest = def0.trim();
    let mut hints = Vec::new();
    while rest.starts_with('(') {
        let end = rest.find(')')?;
        hints.push(rest[1..end].trim());
        rest = rest[end + 1..].trim_start();
        if let Some(after_comma) = rest.strip_prefix(',') {
            rest = after_comma.trim_start();
        }
    }
    let hint = hints.join("; ");

    let (pos, gender) = if rest.starts_with("m.") {
        (Pos::Noun, Some(Gender::Masc))
    } else if rest.starts_with("f.") {
        (Pos::Noun, Some(Gender::Fem))
    } else if rest.starts_with("n.") {
        (Pos::Noun, Some(Gender::Neut))
    } else if rest.starts_with("v.") {
        (Pos::Verb, None)
    } else if rest.starts_with("a.") {
        (Pos::Adj, None)
    } else if rest.starts_with("adv.") {
        (Pos::Adv, None)
    } else if rest.starts_with("prep.") {
        (Pos::Adp, None)
    } else if rest.starts_with("conj.") {
        (Pos::Cconj, None)
    } else if rest.starts_with("pron.") {
        (Pos::Pron, None)
    } else if rest.starts_with("num.") {
        (Pos::Num, None)
    } else if rest.starts_with("interj.") || rest.starts_with("int.") {
        (Pos::Intj, None)
    } else {
        return None;
    };

    Some(ParsedZoegaHeader { pos, gender, hint })
}

struct ZoegaClassMatch {
    rule: &'static str,
    class_id: &'static str,
    stems: Option<Vec<String>>,
    full_table_overrides: Vec<(&'static str, String)>,
}

fn classify_zoega_entry(lemma: &str, hdr: &ParsedZoegaHeader) -> Option<ZoegaClassMatch> {
    let norm_hint = hdr.hint.trim();

    // 1. m_s_ar: (-s, -ar), m. restricted to r/nn/ll/ss endings (94/95 = 98.95% on shared words).
    if hdr.pos == Pos::Noun
        && hdr.gender == Some(Gender::Masc)
        && is_s_ar_hint(norm_hint)
        && (lemma.ends_with('r')
            || lemma.ends_with("nn")
            || lemma.ends_with("ll")
            || lemma.ends_with("ss"))
    {
        let class_id = if lemma.ends_with("nn") {
            "noun.a-nn.m"
        } else if lemma.ends_with("ll") {
            "noun.a-ll.m"
        } else if lemma.ends_with("ss") {
            "noun.a-ss.m"
        } else {
            "noun.a.m"
        };
        return Some(ZoegaClassMatch {
            rule: "m_s_ar",
            class_id,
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

    // 3. f_ing: feminine nouns in -ing (20/20 = 100.00% on shared words).
    if hdr.pos == Pos::Noun && hdr.gender == Some(Gender::Fem) && lemma.ends_with("ing") {
        return Some(ZoegaClassMatch {
            rule: "f_ing",
            class_id: "noun.o.f",
            stems: None,
            full_table_overrides: Vec::new(),
        });
    }

    // 4. v_ad_split: (að), v. ending in -a (excluding reflexive -st; 110/112 = 98.21% on shared words).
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
    // subset verified 26/26 (100.00%) against Wiktionary.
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

    // 6. a_ligr: regular -ligr adjectives (33/33 = 100.00% on shared words).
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
