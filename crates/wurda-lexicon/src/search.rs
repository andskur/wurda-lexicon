//! Pure, deterministic headword, inflected-form, and English gloss search over [`Pack`].

use std::collections::{BTreeMap, BTreeSet};

use fst::{IntoStreamer, Streamer};
use unicode_normalization::UnicodeNormalization;

use crate::error::PackError;
use crate::format::{MAX_QUERY_CHARS, fold_term};
use crate::model::EntryRef;
use crate::pack::Pack;

/// Default maximum number of results returned by [`Pack::search`].
pub const DEFAULT_SEARCH_LIMIT: u16 = 20;

/// Hard upper bound on results returned by [`Pack::search`].
pub const MAX_SEARCH_LIMIT: u16 = 100;

const MAX_PREFIX_SCAN: usize = 2048;
const MAX_TYPO_KEY_SCAN: usize = 16_384;
const MAX_TYPO_KEY_SCAN_NON: usize = 32_768;
const MAX_GLOSS_CANDIDATES: usize = 2048;
const MAX_SPELLING_VARIANTS: usize = 16;

/// Languages that opt into the multi-step ranked English gloss ordering.
/// Other languages can enable this ordering by adding their BCP 47 code here.
const RANKED_GLOSS_LANGUAGES: &[&str] = &["non"];

/// Returns `true` when `pack` opts into ranked English gloss ordering directly
/// or through a companion `related_language` link (such as Old Gutnish beside Old Norse).
fn uses_ranked_gloss_order(pack: &Pack) -> bool {
    pack.meta()
        .languages
        .iter()
        .any(|l| RANKED_GLOSS_LANGUAGES.contains(&l.as_str()))
        || pack
            .text_forms()
            .is_some_and(|tf| RANKED_GLOSS_LANGUAGES.contains(&tf.related_language.as_str()))
}

pub(crate) fn uses_old_norse_spelling_variants(pack: &Pack) -> bool {
    pack.meta().languages.iter().any(|l| l == "non")
}

fn is_companion_pack(pack: &Pack) -> bool {
    pack.text_forms().is_some()
}

const STOP_WORDS: &[&str] = &[
    "a",
    "an",
    "and",
    "be",
    "of",
    "one",
    "or",
    "someone",
    "something",
    "the",
    "to",
];

/// Search strategy requested by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchMode {
    /// Searches headwords, forms, and English glosses (or headwords and forms
    /// only when the query contains Proto-Germanic characters or a leading `*`).
    #[default]
    Auto,
    /// Searches headwords (exact, prefix, and optionally typos) only.
    Headword,
    /// Searches English glosses only.
    Gloss,
}

/// Input parameters for [`Pack::search`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchQuery<'a> {
    /// User query string (at most [`MAX_QUERY_CHARS`] Unicode scalar values).
    pub text: &'a str,
    /// Optional language tag filter (for example `Some("gem-pro")`).
    pub language: Option<&'a str>,
    /// Routing mode controlling which indexes are queried.
    pub mode: SearchMode,
    /// Maximum hits to return (`0` uses [`DEFAULT_SEARCH_LIMIT`] = 20; values above
    /// [`MAX_SEARCH_LIMIT`] = 100 are clamped to 100).
    pub limit: u16,
    /// Enables bounded typo tolerance on headwords (`4..=7` folded chars: 1 edit;
    /// `>= 8` folded chars: 2 edits, with single-edit digraph substitution for `th`, `hw`, `ae`).
    pub typos: bool,
}

impl<'a> SearchQuery<'a> {
    /// Creates a [`SearchQuery`] with [`SearchMode::Auto`], [`DEFAULT_SEARCH_LIMIT`],
    /// no language filter, and typo tolerance enabled.
    pub const fn new(text: &'a str) -> Self {
        Self {
            text,
            language: None,
            mode: SearchMode::Auto,
            limit: DEFAULT_SEARCH_LIMIT,
            typos: true,
        }
    }
}

/// Classification of how a [`SearchHit`] matched the query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatchKind {
    /// Exact match against the folded headword lemma (`score = 1000`, or `950` for a further spelling in Old Frisian).
    Headword,
    /// Match against a folded headword lemma through a language spelling variant.
    HeadwordVariant,
    /// Prefix match against a folded headword lemma (`score = 600..=699`).
    HeadwordPrefix,
    /// Fuzzy Levenshtein match against a folded headword lemma (`1` or `2` edits).
    HeadwordTypo(u8),
    /// Match against an English gloss in the given sense identifier (`"s1"`, `"s2"`, ...).
    Gloss {
        /// Matched sense identifier.
        sense: String,
    },
    /// Exact match against a folded inflected form (`score = 550`, or `920` for Old Norse).
    Form {
        /// Universal Dependencies morphological slot of the matched form.
        slot: String,
    },
}

/// Single ranked search hit returned by [`Pack::search`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    /// Lightweight summary of the matching entry.
    pub entry: EntryRef,
    /// How this entry matched the query.
    pub matched: MatchKind,
    /// Deterministic integer ranking score.
    pub score: u32,
    /// Short English gloss preview for display.
    pub gloss_preview: String,
}

/// Ranked result set returned by [`Pack::search`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SearchResults {
    /// Ranked hits ordered by descending score, shorter lemma, and stable entry ID.
    pub hits: Vec<SearchHit>,
    /// `true` when more matching entries existed than `limit` allowed or a scan bound truncated candidates.
    pub truncated: bool,
}

#[derive(Debug, Clone)]
struct CandidateMatch {
    score: u32,
    kind_rank: u8,
    matched: MatchKind,
    gloss_preview: Option<String>,
    entry_summary: Option<(
        crate::model::StringId,
        crate::model::StringId,
        crate::model::StringId,
        crate::model::Pos,
    )>,
}

pub(crate) fn execute_search(pack: &Pack, q: &SearchQuery<'_>) -> Result<SearchResults, PackError> {
    let char_len = q.text.chars().count();
    if char_len > MAX_QUERY_CHARS {
        return Err(PackError::QueryTooLong {
            len: char_len,
            max: MAX_QUERY_CHARS,
        });
    }

    let trimmed = q.text.trim();
    if trimmed.is_empty() {
        return Ok(SearchResults {
            hits: Vec::new(),
            truncated: false,
        });
    }

    let effective_limit = if q.limit == 0 {
        DEFAULT_SEARCH_LIMIT
    } else {
        q.limit.min(MAX_SEARCH_LIMIT)
    } as usize;
    let pgmc_only = has_pgmc_signal(trimmed);

    let (run_headword, run_forms, run_gloss) = match q.mode {
        SearchMode::Auto => (true, true, !pgmc_only),
        SearchMode::Headword => (true, false, false),
        SearchMode::Gloss => (false, false, true),
    };

    let mut best_by_entry: BTreeMap<u32, CandidateMatch> = BTreeMap::new();
    let mut scan_truncated = false;

    if run_headword && search_headwords(pack, trimmed, q.typos, &mut best_by_entry)? {
        scan_truncated = true;
    }
    if run_forms {
        search_forms(pack, trimmed, &mut best_by_entry)?;
    }
    if run_gloss && search_glosses(pack, trimmed, &mut best_by_entry)? {
        scan_truncated = true;
    }

    let mut hits: Vec<(SearchHit, Option<u32>)> = Vec::with_capacity(best_by_entry.len());
    for (entry_idx, cand) in best_by_entry {
        let (entry_ref, preview_of) = if let (Some((id_sid, lang_sid, lemma_sid, pos)), Some(_)) =
            (cand.entry_summary, cand.gloss_preview.as_ref())
        {
            let lang = pack.string_result(lang_sid)?;
            if let Some(lang_filter) = q.language
                && lang != lang_filter
            {
                continue;
            }
            let id = pack.string_result(id_sid)?;
            let lemma = pack.string_result(lemma_sid)?;
            (
                EntryRef {
                    id,
                    lemma,
                    lang,
                    pos,
                },
                None,
            )
        } else {
            let view = pack.entry_by_index_result(entry_idx)?;
            let entry_ref = view.to_ref();
            if let Some(lang_filter) = q.language
                && entry_ref.lang != lang_filter
            {
                continue;
            }
            (entry_ref, cand.gloss_preview.is_none().then_some(entry_idx))
        };
        hits.push((
            SearchHit {
                entry: entry_ref,
                matched: cand.matched,
                score: cand.score,
                gloss_preview: cand.gloss_preview.unwrap_or_default(),
            },
            preview_of,
        ));
    }

    hits.sort_by(|(a, _), (b, _)| {
        b.score
            .cmp(&a.score)
            .then_with(|| {
                a.entry
                    .lemma
                    .chars()
                    .count()
                    .cmp(&b.entry.lemma.chars().count())
            })
            .then_with(|| a.entry.id.cmp(&b.entry.id))
    });

    let truncated = hits.len() > effective_limit || scan_truncated;
    hits.truncate(effective_limit);
    let mut final_hits = Vec::with_capacity(hits.len());
    for (mut hit, preview_of) in hits {
        if let Some(entry_idx) = preview_of {
            hit.gloss_preview = pack.entry_by_index_result(entry_idx)?.gloss_preview()?;
        }
        final_hits.push(hit);
    }
    Ok(SearchResults {
        hits: final_hits,
        truncated,
    })
}

fn has_pgmc_signal(query: &str) -> bool {
    if query.starts_with('*') {
        return true;
    }
    for ch in query.chars() {
        if matches!(
            ch,
            'þ' | 'Þ'
                | 'ð'
                | 'Ð'
                | 'ƕ'
                | 'Ƕ'
                | 'æ'
                | 'Æ'
                | 'ǫ'
                | 'Ǫ'
                | 'ŋ'
                | 'Ŋ'
                | 'ʀ'
                | 'Ʀ'
                | 'ƀ'
                | 'Ƀ'
                | 'ǥ'
                | 'Ǥ'
                | 'đ'
                | 'Đ'
                | 'ø'
                | 'Ø'
                | 'ǣ'
                | 'Ǣ'
                | 'ǭ'
                | 'Ǭ'
                | 'ā'
                | 'Ā'
                | 'ē'
                | 'Ē'
                | 'ī'
                | 'Ī'
                | 'ō'
                | 'Ō'
                | 'ū'
                | 'Ū'
                | 'ą'
                | 'Ą'
                | 'ę'
                | 'Ę'
                | 'į'
                | 'Į'
                | 'ų'
                | 'Ų'
                | '₀'..='₉'
        ) {
            return true;
        }
    }
    query
        .nfd()
        .any(|c| matches!(c, '\u{0304}' | '\u{0328}' | '\u{0323}'))
}

fn record_candidate(
    best_by_entry: &mut BTreeMap<u32, CandidateMatch>,
    entry_idx: u32,
    mut cand: CandidateMatch,
) {
    match best_by_entry.get_mut(&entry_idx) {
        None => {
            best_by_entry.insert(entry_idx, cand);
        }
        Some(existing) => {
            let better = cand.score > existing.score
                || (cand.score == existing.score && cand.kind_rank < existing.kind_rank);
            if better {
                if cand.entry_summary.is_none() {
                    cand.entry_summary = existing.entry_summary;
                }
                *existing = cand;
            } else if existing.entry_summary.is_none() {
                existing.entry_summary = cand.entry_summary;
            }
        }
    }
}

pub(crate) fn matches_required_initial(text: &str, required: Option<char>) -> bool {
    let Some(req) = required else {
        return true;
    };
    text.chars()
        .next()
        .is_some_and(|ch| ch.to_lowercase().next() == Some(req))
}

/// Generates query-time Old Norse spelling variants without altering `fold_term`
/// (so already-released packs remain readable without rebuilding indexes).
///
/// Sources (all checked directly against the released Old Norse pack):
/// 1. `œ` <-> `ø` (which already includes NFD-folded `ǿ`) <-> `"oe"`:
///    Zoega (1910), e.g. `non/boen-1` (`bǿn`: "request, petition = bœn"), and
///    Wiktionary alternative spellings `bœn`, `dœma`, `fœra`, `frœði` for
///    `bǿn`, `dǿma`, `fǿra`, `frǿði`.
///    Decision on `ö`: `fold_term` already folds `ö` via NFD to `o` to match `ǫ`
///    (normalized from 2,278 Zoega `ö` spellings and matching `wurda-alphabet`'s
///    `non.wiktionary.toml`). Merging `ö` with `œ`/`ø`/`ǿ`/`oe` creates false hits
///    such as `kǫr`/`kør`, `lǫgr`/`løgr`, `mǫrr`/`Mǿrr`, `ǫgr`/`ǿgr`, `ǫrr`/`ǿrr`,
///    and `fǫrum`/`fǿrum`, so `ö` stays folded to `o`.
/// 2. `ft` <-> `pt`:
///    Zoega (1910) cross-references `grepta` ("see grefta"), `greptra`
///    ("see greftra"), `grǫptr` ("= gröftr"), `hapt` ("bond; see haft"), and
///    `veptr` ("woof, = veftr"); Wiktionary `aftr`/`aptr`, `lyfta`/`lypta`,
///    `nift`/`nipt`.
/// 3. Initial `ó-` <-> `ú-` for the negative prefix (only when folded length >= 4
///    and the raw query begins with accented `ó`/`Ó` or `ú`/`Ú`, paired with a
///    target initial check for `ú` or `ó` respectively):
///    Zoega (1910), s.v. `ó-` ("the negative prefix un-. See 'ú-'"), `ó` and `ú`
///    ("a negative prefix before nouns, adjs., advs., and verbs, in-, un-, dis-"),
///    and cross-references `ófrýnligr`/`úfrýnligr`, `úfreskr`/`ófreskr`,
///    `úrræði`/`órræði`, `úrskurðr`/`órskurðr`.
pub(crate) fn old_norse_spelling_variants(raw_query: &str) -> Vec<(String, Option<char>)> {
    let trimmed = raw_query.trim();
    let folded = fold_term(trimmed);
    if folded.is_empty() {
        return Vec::new();
    }

    fn push_unique(list: &mut Vec<String>, s: String) {
        if !list.iter().any(|x| x == &s) {
            list.push(s);
        }
    }

    let mut stage_oe = vec![folded.clone()];
    for (from, to1, to2) in [('œ', "ø", "oe"), ('ø', "œ", "oe")] {
        if folded.contains(from) {
            push_unique(&mut stage_oe, folded.replace(from, to1));
            push_unique(&mut stage_oe, folded.replace(from, to2));
        }
    }
    if folded.contains("oe") {
        push_unique(&mut stage_oe, folded.replace("oe", "ø"));
        push_unique(&mut stage_oe, folded.replace("oe", "œ"));
    }

    let mut stage_ft = Vec::with_capacity(stage_oe.len() * 2);
    for s in &stage_oe {
        push_unique(&mut stage_ft, s.clone());
        if s.contains("ft") {
            push_unique(&mut stage_ft, s.replace("ft", "pt"));
        }
        if s.contains("pt") {
            push_unique(&mut stage_ft, s.replace("pt", "ft"));
        }
        if stage_ft.len() >= MAX_SPELLING_VARIANTS {
            break;
        }
    }

    let mut out: Vec<(String, Option<char>)> = Vec::new();
    for s in &stage_ft {
        if *s != folded && !out.iter().any(|(x, r)| x == s && r.is_none()) {
            out.push((s.clone(), None));
            if out.len() >= MAX_SPELLING_VARIANTS {
                return out;
            }
        }
    }

    if folded.chars().count() >= 4 {
        let raw_first = trimmed.chars().next().and_then(|c| c.to_lowercase().next());
        let swap = match raw_first {
            Some('ó') => Some(('o', 'u', 'ú')),
            Some('ú') => Some(('u', 'o', 'ó')),
            _ => None,
        };
        if let Some((from_ascii, to_ascii, req_initial)) = swap {
            for s in &stage_ft {
                if let Some(rest) = s.strip_prefix(from_ascii) {
                    let mut alt = String::with_capacity(s.len());
                    alt.push(to_ascii);
                    alt.push_str(rest);
                    if alt != folded
                        && !out
                            .iter()
                            .any(|(x, r)| x == &alt && *r == Some(req_initial))
                    {
                        out.push((alt, Some(req_initial)));
                        if out.len() >= MAX_SPELLING_VARIANTS {
                            break;
                        }
                    }
                }
            }
        }
    }

    out
}

fn search_headwords(
    pack: &Pack,
    raw_query: &str,
    typos: bool,
    best_by_entry: &mut BTreeMap<u32, CandidateMatch>,
) -> Result<bool, PackError> {
    let folded = fold_term(raw_query);
    if folded.is_empty() {
        return Ok(false);
    }
    let folded_chars: Vec<char> = folded.chars().collect();
    let query_folded_len = folded_chars.len();
    let use_variants = uses_old_norse_spelling_variants(pack);
    let variants = if use_variants {
        old_norse_spelling_variants(raw_query)
    } else {
        Vec::new()
    };

    let demote_secondary = uses_further_spelling_and_ancestor_ranking(pack);
    let mut had_exact_headword = false;
    if let Some(offset) = pack.fst_lemma().get(&folded) {
        for p in pack.read_postings_result(offset)? {
            had_exact_headword = true;
            record_candidate(
                best_by_entry,
                p.entry_idx,
                CandidateMatch {
                    // A further spelling of the headword ranks just below the headword in Old Frisian.
                    score: if demote_secondary && p.secondary != 0 {
                        950
                    } else {
                        1000
                    },
                    kind_rank: 0,
                    matched: MatchKind::Headword,
                    gloss_preview: None,
                    entry_summary: None,
                },
            );
        }
    }

    let mut had_exact_variant = false;
    for (variant, req_initial) in &variants {
        if let Some(offset) = pack.fst_lemma().get(variant) {
            for p in pack.read_postings_result(offset)? {
                if let Some(req) = *req_initial {
                    let Some(view) = pack.entry_by_index(p.entry_idx) else {
                        continue;
                    };
                    if !matches_required_initial(view.lemma(), Some(req)) {
                        continue;
                    }
                }
                had_exact_variant = true;
                record_candidate(
                    best_by_entry,
                    p.entry_idx,
                    CandidateMatch {
                        score: 950,
                        kind_rank: 1,
                        matched: MatchKind::HeadwordVariant,
                        gloss_preview: None,
                        entry_summary: None,
                    },
                );
            }
        }
    }

    // Folded prefix scan using bounded FST range streaming.
    let mut prefix_truncated = false;
    let mut prefix_stream = pack.fst_lemma().range().ge(&folded).into_stream();
    let mut prefix_scanned = 0usize;
    while let Some((key_bytes, offset)) = prefix_stream.next() {
        let Ok(key_str) = std::str::from_utf8(key_bytes) else {
            break;
        };
        if !key_str.starts_with(&folded) {
            break;
        }
        if key_str == folded {
            continue;
        }
        prefix_scanned += 1;
        if prefix_scanned > MAX_PREFIX_SCAN {
            prefix_truncated = true;
            break;
        }
        let extra_chars = key_str.chars().count().saturating_sub(query_folded_len) as u32;
        let score = 700u32.saturating_sub(extra_chars).max(600);
        for p in pack.read_postings_result(offset)? {
            record_candidate(
                best_by_entry,
                p.entry_idx,
                CandidateMatch {
                    score,
                    kind_rank: 3,
                    matched: MatchKind::HeadwordPrefix,
                    gloss_preview: None,
                    entry_summary: None,
                },
            );
        }
    }

    // Variant prefix scan (strictly below exact headword prefixes at the same length).
    for (variant, req_initial) in &variants {
        if prefix_truncated {
            break;
        }
        let variant_len = variant.chars().count();
        let mut var_stream = pack.fst_lemma().range().ge(variant.as_str()).into_stream();
        while let Some((key_bytes, offset)) = var_stream.next() {
            let Ok(key_str) = std::str::from_utf8(key_bytes) else {
                break;
            };
            if !key_str.starts_with(variant.as_str()) {
                break;
            }
            if key_str == variant.as_str() {
                continue;
            }
            prefix_scanned += 1;
            if prefix_scanned > MAX_PREFIX_SCAN {
                prefix_truncated = true;
                break;
            }
            let extra_chars = key_str.chars().count().saturating_sub(variant_len) as u32;
            let score = 690u32.saturating_sub(extra_chars).max(590);
            for p in pack.read_postings_result(offset)? {
                if let Some(req) = *req_initial {
                    let Some(view) = pack.entry_by_index(p.entry_idx) else {
                        continue;
                    };
                    if !matches_required_initial(view.lemma(), Some(req)) {
                        continue;
                    }
                }
                record_candidate(
                    best_by_entry,
                    p.entry_idx,
                    CandidateMatch {
                        score,
                        kind_rank: 4,
                        matched: MatchKind::HeadwordVariant,
                        gloss_preview: None,
                        entry_summary: None,
                    },
                );
            }
        }
    }

    // Bounded length-filtered Levenshtein scan over FST_LEMMA keys.
    let mut typo_truncated = false;
    if typos && query_folded_len >= 4 {
        let max_typo_scan = if use_variants {
            MAX_TYPO_KEY_SCAN_NON
        } else {
            MAX_TYPO_KEY_SCAN
        };
        let max_edits: usize = if query_folded_len >= 8 { 2 } else { 1 };
        let run_variant_typos = use_variants && !had_exact_headword && !had_exact_variant;
        let variant_targets: Vec<(Vec<char>, Option<char>)> = if run_variant_typos {
            variants
                .iter()
                .map(|(v, req)| (v.chars().collect::<Vec<char>>(), *req))
                .collect()
        } else {
            Vec::new()
        };
        let max_buf_len = variant_targets
            .iter()
            .map(|(vc, _)| vc.len())
            .fold(query_folded_len, usize::max);
        let mut row_m2 = vec![0usize; max_buf_len + 1];
        let mut row_m1 = vec![0usize; max_buf_len + 1];
        let mut curr = vec![0usize; max_buf_len + 1];
        let mut key_chars = Vec::with_capacity(64);
        let mut stream = pack.fst_lemma().stream();
        let mut typo_scanned = 0usize;
        while let Some((key_bytes, offset)) = stream.next() {
            typo_scanned += 1;
            if typo_scanned > max_typo_scan {
                typo_truncated = true;
                break;
            }
            let Ok(key_str) = std::str::from_utf8(key_bytes) else {
                continue;
            };
            key_chars.clear();
            let mut key_chars_loaded = false;

            if key_bytes.len() + max_edits >= query_folded_len && key_str != folded {
                key_chars.extend(key_str.chars());
                key_chars_loaded = true;
                if key_chars.len().abs_diff(query_folded_len) <= max_edits
                    && let Some(dist) = bounded_levenshtein(
                        &key_chars,
                        &folded_chars,
                        max_edits,
                        &mut row_m2[..=query_folded_len],
                        &mut row_m1[..=query_folded_len],
                        &mut curr[..=query_folded_len],
                    )
                    && dist > 0
                    && dist <= max_edits
                {
                    let score = if dist == 1 { 500 } else { 400 };
                    let rank = if dist == 1 { 6 } else { 8 };
                    for p in pack.read_postings_result(offset)? {
                        record_candidate(
                            best_by_entry,
                            p.entry_idx,
                            CandidateMatch {
                                score,
                                kind_rank: rank,
                                matched: MatchKind::HeadwordTypo(dist as u8),
                                gloss_preview: None,
                                entry_summary: None,
                            },
                        );
                    }
                    continue;
                }
            }

            if run_variant_typos {
                if !key_chars_loaded {
                    key_chars.extend(key_str.chars());
                }
                for (vc, req_initial) in &variant_targets {
                    let vlen = vc.len();
                    if vlen < 4 || key_chars.len().abs_diff(vlen) > 1 {
                        continue;
                    }
                    let Some(dist) = bounded_levenshtein(
                        &key_chars,
                        vc,
                        1,
                        &mut row_m2[..=vlen],
                        &mut row_m1[..=vlen],
                        &mut curr[..=vlen],
                    ) else {
                        continue;
                    };
                    if dist != 1 {
                        continue;
                    }
                    for p in pack.read_postings_result(offset)? {
                        if let Some(req) = *req_initial {
                            let Some(view) = pack.entry_by_index(p.entry_idx) else {
                                continue;
                            };
                            if !matches_required_initial(view.lemma(), Some(req)) {
                                continue;
                            }
                        }
                        record_candidate(
                            best_by_entry,
                            p.entry_idx,
                            CandidateMatch {
                                score: 480,
                                kind_rank: 7,
                                matched: MatchKind::HeadwordTypo(1),
                                gloss_preview: None,
                                entry_summary: None,
                            },
                        );
                    }
                    break;
                }
            }
        }
    }

    Ok(prefix_truncated || typo_truncated)
}

/// Languages whose further spellings rank below exact headwords (`950` vs `1000`) and whose
/// quoted ancestor meanings get a small gloss boost (`620`/`610` vs `600`).
const FURTHER_SPELLING_AND_ANCESTOR_LANGUAGES: &[&str] = &["ofs"];

fn uses_further_spelling_and_ancestor_ranking(pack: &Pack) -> bool {
    pack.meta()
        .languages
        .iter()
        .any(|lang| FURTHER_SPELLING_AND_ANCESTOR_LANGUAGES.contains(&lang.as_str()))
}

/// Languages whose inflected forms rank above gloss matches. The list decides, not a property of the
/// pack, so that published packs of other languages keep their order.
const FORMS_RANK_FIRST: &[&str] = &["non", "got", "ang", "ofs"];

fn forms_rank_first(pack: &Pack) -> bool {
    pack.meta()
        .languages
        .iter()
        .any(|lang| FORMS_RANK_FIRST.contains(&lang.as_str()))
}

fn search_forms(
    pack: &Pack,
    raw_query: &str,
    best_by_entry: &mut BTreeMap<u32, CandidateMatch>,
) -> Result<(), PackError> {
    let folded = fold_term(raw_query);
    if folded.is_empty() {
        return Ok(());
    }
    let forms_first = forms_rank_first(pack);
    let (form_score, form_rank) = if forms_first { (920, 2) } else { (550, 5) };
    if let Some(offset) = pack.fst_form().get(&folded) {
        for p in pack.read_postings_result(offset)? {
            let forms_view = pack.forms_by_index_result(p.entry_idx)?;
            let Some(row) = forms_view.forms().rows.get(p.secondary as usize) else {
                continue;
            };
            let slot = pack.string_result(row.slot)?;
            record_candidate(
                best_by_entry,
                p.entry_idx,
                CandidateMatch {
                    score: form_score,
                    kind_rank: form_rank,
                    matched: MatchKind::Form { slot },
                    gloss_preview: None,
                    entry_summary: None,
                },
            );
        }
    }
    if uses_old_norse_spelling_variants(pack) {
        for (variant, req_initial) in old_norse_spelling_variants(raw_query) {
            if let Some(offset) = pack.fst_form().get(&variant) {
                for p in pack.read_postings_result(offset)? {
                    let forms_view = pack.forms_by_index_result(p.entry_idx)?;
                    let Some(row) = forms_view.forms().rows.get(p.secondary as usize) else {
                        continue;
                    };
                    if let Some(req) = req_initial {
                        let form_text = pack.string_result(row.form)?;
                        if !matches_required_initial(&form_text, Some(req)) {
                            continue;
                        }
                    }
                    let slot = pack.string_result(row.slot)?;
                    record_candidate(
                        best_by_entry,
                        p.entry_idx,
                        CandidateMatch {
                            score: 680,
                            kind_rank: 5,
                            matched: MatchKind::Form { slot },
                            gloss_preview: None,
                            entry_summary: None,
                        },
                    );
                }
            }
        }
    }
    if forms_first {
        for hit in pack.by_compound_form(raw_query) {
            if let crate::model::HitKind::Form { slot, .. } = hit.kind
                && let Ok(entry_idx) = pack.resolve_lookup_index(&hit.entry.id)
            {
                record_candidate(
                    best_by_entry,
                    entry_idx,
                    CandidateMatch {
                        score: form_score,
                        kind_rank: form_rank,
                        matched: MatchKind::Form { slot },
                        gloss_preview: None,
                        entry_summary: None,
                    },
                );
            }
        }
    }
    Ok(())
}

fn search_glosses(
    pack: &Pack,
    raw_query: &str,
    best_by_entry: &mut BTreeMap<u32, CandidateMatch>,
) -> Result<bool, PackError> {
    let raw_tokens = tokenize_gloss_words(raw_query);
    if raw_tokens.is_empty() {
        return Ok(false);
    }
    let mut query_terms: Vec<String> = raw_tokens
        .iter()
        .filter(|w| !STOP_WORDS.contains(&w.as_str()))
        .cloned()
        .collect();
    if query_terms.is_empty() {
        query_terms = raw_tokens.clone();
    }
    query_terms.sort();
    query_terms.dedup();

    let mut intersection: Option<BTreeSet<(u32, u32)>> = None;
    for term in &query_terms {
        let mut per_term: BTreeSet<(u32, u32)> = BTreeSet::new();
        for variant in gloss_query_variants(term) {
            if let Some(offset) = pack.fst_gloss().get(&variant) {
                for p in pack.read_postings_result(offset)? {
                    per_term.insert((p.entry_idx, p.secondary));
                }
            }
        }
        match intersection {
            None => intersection = Some(per_term),
            Some(prev) => {
                let next: BTreeSet<(u32, u32)> = prev.intersection(&per_term).copied().collect();
                intersection = Some(next);
            }
        }
        if intersection.as_ref().is_some_and(BTreeSet::is_empty) {
            return Ok(false);
        }
    }

    let Some(candidates) = intersection else {
        return Ok(false);
    };

    if uses_ranked_gloss_order(pack) {
        return search_glosses_ranked(
            pack,
            raw_query,
            &raw_tokens,
            &query_terms,
            candidates,
            best_by_entry,
        );
    }

    let lowered_query = raw_query.to_lowercase();
    let query_word_stem_sets: Vec<BTreeSet<String>> = query_terms
        .iter()
        .map(|t| english_singular_candidates(t).into_iter().collect())
        .collect();
    let raw_query_stem_sets: Vec<BTreeSet<String>> = raw_tokens
        .iter()
        .map(|t| english_singular_candidates(t).into_iter().collect())
        .collect();

    let rank_ancestor = uses_further_spelling_and_ancestor_ranking(pack);
    let mut gloss_truncated = false;
    let mut cached_entry: Option<(u32, crate::model::EntryRecord)> = None;
    for (checked, (entry_idx, sense_idx)) in candidates.into_iter().enumerate() {
        if checked >= MAX_GLOSS_CANDIDATES {
            gloss_truncated = true;
            break;
        }
        let record = match &cached_entry {
            Some((id, rec)) if *id == entry_idx => rec,
            _ => {
                let rec = pack.entry_record_by_index_result(entry_idx)?;
                &cached_entry.insert((entry_idx, rec)).1
            }
        };
        let Some(sense) = record.senses.get(sense_idx as usize) else {
            continue;
        };

        let mut best_for_sense: Option<(u32, u8, String)> = None;
        for gloss in &sense.glosses {
            let full_gloss = pack.string_result(gloss.text)?;
            let trimmed_gloss = full_gloss.trim();
            if pack.string_result(gloss.lang)? != "en" {
                // A German word can look like an English one ("gift"), so meanings in another
                // language rank below every English one and say which language they are in.
                let stems: BTreeSet<String> = tokenize_gloss_words(trimmed_gloss)
                    .into_iter()
                    .flat_map(|w| english_singular_candidates(&w))
                    .collect();
                if best_for_sense.is_none()
                    && query_word_stem_sets
                        .iter()
                        .all(|req| !req.is_disjoint(&stems))
                {
                    let lang = pack.string_result(gloss.lang)?;
                    best_for_sense = Some((190, 10, gloss_in_language(&lang, trimmed_gloss)));
                }
                continue;
            }
            let is_zoega_gloss = pack.source(gloss.source).ok().is_some_and(|s| {
                matches!(
                    s,
                    crate::model::SourceRef::Work(w)
                        if pack.string(w.work).as_deref() == Some("zoega-1910")
                )
            });
            if trimmed_gloss.to_lowercase() == lowered_query
                || is_stemmed_exact_gloss(trimmed_gloss, &raw_query_stem_sets)
            {
                let (score, rank) = if sense_idx == 0 { (900, 1) } else { (850, 2) };
                best_for_sense = Some((score, rank, trimmed_gloss.to_owned()));
                break;
            }
            let gloss_word_stems: BTreeSet<String> = tokenize_gloss_words(trimmed_gloss)
                .into_iter()
                .flat_map(|w| english_singular_candidates(&w))
                .collect();
            let all_match = query_word_stem_sets
                .iter()
                .all(|req| !req.is_disjoint(&gloss_word_stems));
            if all_match {
                let (score, rank) = if is_zoega_gloss
                    && !zoega_english_part_matches(trimmed_gloss, &query_word_stem_sets)
                {
                    (200, 9)
                } else if let Some(at) = rank_ancestor
                    .then(|| ancestor_meaning(trimmed_gloss))
                    .flatten()
                    .and_then(|meaning| {
                        meaning
                            .split([';', ','])
                            .position(|part| is_stemmed_exact_gloss(part, &raw_query_stem_sets))
                    })
                {
                    if at == 0 { (620, 4) } else { (610, 4) }
                } else {
                    (600, 4)
                };
                if best_for_sense
                    .as_ref()
                    .is_none_or(|(prev_score, _, _)| score > *prev_score)
                {
                    best_for_sense = Some((score, rank, trimmed_gloss.to_owned()));
                }
            }
        }

        if let Some((score, rank, preview)) = best_for_sense {
            let sense_id = pack.string_result(sense.id)?;
            record_candidate(
                best_by_entry,
                entry_idx,
                CandidateMatch {
                    score,
                    kind_rank: rank,
                    matched: MatchKind::Gloss { sense: sense_id },
                    gloss_preview: Some(preview),
                    entry_summary: Some((record.id, record.lang, record.lemma, record.pos)),
                },
            );
        }
    }

    Ok(gloss_truncated)
}

/// A meaning in another language than English, with the name of that language in front.
pub(crate) fn gloss_in_language(lang: &str, text: &str) -> String {
    let name = match lang {
        "de" => "German",
        other => other,
    };
    format!("{name}: {text}")
}

/// Meaning quoted from an ancestor, for a word whose own meaning no source gives:
/// `sword` in `Proto-West Germanic *swerd “sword”`.
fn ancestor_meaning(gloss: &str) -> Option<&str> {
    let (ancestor, rest) = gloss.split_once('“')?;
    let meaning = rest.strip_suffix('”')?;
    ancestor.contains(" *").then_some(meaning)
}

#[derive(Debug, Clone)]
struct RankedGlossCandidate {
    best_step: u8,
    best_sense_id: crate::model::StringId,
    best_gloss: String,
    best_sense_demoted: bool,
    poetic_on_primary_match: bool,
    both_dicts: bool,
    matched_gloss_len: usize,
    sense_count: usize,
    summary: (
        crate::model::StringId,
        crate::model::StringId,
        crate::model::StringId,
        crate::model::Pos,
    ),
}

fn strip_brackets(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth_paren = 0usize;
    let mut depth_bracket = 0usize;
    for ch in s.chars() {
        match ch {
            '(' => {
                depth_paren += 1;
                out.push(' ');
            }
            ')' => {
                depth_paren = depth_paren.saturating_sub(1);
                out.push(' ');
            }
            '[' => {
                depth_bracket += 1;
                out.push(' ');
            }
            ']' => {
                depth_bracket = depth_bracket.saturating_sub(1);
                out.push(' ');
            }
            _ if depth_paren == 0 && depth_bracket == 0 => out.push(ch),
            _ => {}
        }
    }
    out
}

fn clean_meaning(raw: &str) -> &str {
    let mut s = raw.trim().trim_end_matches('.').trim();
    loop {
        let matched_prefix = ["to ", "a ", "an ", "the "].into_iter().find(|pref| {
            s.get(..pref.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(pref))
        });
        if let Some(pref) = matched_prefix {
            s = s[pref.len()..].trim();
        } else {
            break;
        }
    }
    s
}

fn strip_trailing_placeholders(tokens: &[String]) -> &[String] {
    let mut end = tokens.len();
    while end > 1
        && matches!(
            tokens[end - 1].as_str(),
            "someone" | "something" | "oneself" | "one"
        )
    {
        end -= 1;
    }
    &tokens[..end]
}

fn words_share_stem(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let a_cands = english_singular_candidates(a);
    let b_cands = english_singular_candidates(b);
    a_cands.iter().any(|ac| b_cands.contains(ac))
}

fn contains_token_phrase(haystack: &[String], needle: &[String]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|win| {
        win.iter()
            .zip(needle.iter())
            .all(|(h, n)| words_share_stem(h, n))
    })
}

fn has_poetic_marker(text: &str) -> bool {
    let low = text.to_lowercase();
    low.contains("poet.") || low.contains("(poet") || low.contains("poetic")
}

fn is_stemmed_exact_pair(tokens: &[String], query_tokens: &[String]) -> bool {
    tokens.len() == query_tokens.len()
        && !tokens.is_empty()
        && tokens
            .iter()
            .zip(query_tokens.iter())
            .all(|(t, q)| words_share_stem(t, q))
}

fn all_terms_in_tokens(tokens: &[String], query_terms: &[String]) -> bool {
    query_terms
        .iter()
        .all(|qt| tokens.iter().any(|t| words_share_stem(t, qt)))
}

fn all_terms_in_text(text: &str, query_terms: &[String]) -> bool {
    query_terms.iter().all(|qt| {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .any(|tok| words_share_stem(&tok.to_lowercase(), qt))
    })
}

fn search_glosses_ranked(
    pack: &Pack,
    raw_query: &str,
    raw_tokens: &[String],
    query_terms: &[String],
    candidates: BTreeSet<(u32, u32)>,
    best_by_entry: &mut BTreeMap<u32, CandidateMatch>,
) -> Result<bool, PackError> {
    let cleaned_q = clean_meaning(raw_query);
    let stripped_q_tokens = {
        let toks = tokenize_gloss_words(cleaned_q);
        if toks.is_empty() {
            raw_tokens.to_vec()
        } else {
            toks
        }
    };
    let is_multi_word_query = query_terms.len() >= 2;
    let is_companion = is_companion_pack(pack);

    let mut source_cache: Vec<(u32, bool, bool)> = Vec::new();
    let mut ranked: BTreeMap<u32, RankedGlossCandidate> = BTreeMap::new();
    let mut gloss_truncated = false;
    let mut cached_entry: Option<(u32, crate::model::EntryRecord, bool, Option<usize>)> = None;

    let mut check_source = |source_id: crate::model::SourceId| -> (bool, bool) {
        if let Some(&(_, w, z)) = source_cache.iter().find(|(id, _, _)| *id == source_id.0) {
            return (w, z);
        }
        let (w, z) = match pack.source(source_id).ok() {
            Some(crate::model::SourceRef::Wiktionary(_)) => (true, false),
            Some(crate::model::SourceRef::Work(wk)) => {
                (false, pack.string(wk.work).as_deref() == Some("zoega-1910"))
            }
            _ => (false, false),
        };
        source_cache.push((source_id.0, w, z));
        (w, z)
    };

    for (checked, (entry_idx, sense_idx)) in candidates.into_iter().enumerate() {
        if checked >= MAX_GLOSS_CANDIDATES {
            gloss_truncated = true;
            break;
        }
        let (record, both_dicts, first_zoega_idx) = match &cached_entry {
            Some((id, rec, both, fz)) if *id == entry_idx => (rec, *both, *fz),
            _ => {
                let rec = pack.entry_record_by_index_result(entry_idx)?;
                let mut has_wikt = false;
                let mut has_zoega = false;
                for &sid in &rec.sources {
                    let (w, z) = check_source(sid);
                    has_wikt |= w;
                    has_zoega |= z;
                }
                let mut fz = None;
                for (si, s) in rec.senses.iter().enumerate() {
                    for g in &s.glosses {
                        let (w, z) = check_source(g.source);
                        has_wikt |= w;
                        if z {
                            has_zoega = true;
                            if fz.is_none() {
                                fz = Some(si);
                            }
                        }
                    }
                }
                let inserted = cached_entry.insert((entry_idx, rec, has_wikt && has_zoega, fz));
                (&inserted.1, inserted.2, inserted.3)
            }
        };

        let Some(sense) = record.senses.get(sense_idx as usize) else {
            continue;
        };

        let mut sense_has_poetic_tag = false;
        let mut sense_has_demote_tag = false;
        for &tid in &sense.tags {
            if let Ok(tag) = pack.string_result(tid) {
                match tag.as_str() {
                    "poetic" => sense_has_poetic_tag = true,
                    "alt-of" | "form-of" | "alternative" | "reconstruction" => {
                        sense_has_demote_tag = true;
                    }
                    _ => {}
                }
            }
        }
        let is_first_zoega = first_zoega_idx == Some(sense_idx as usize);

        let mut best_step_for_sense = 0u8;
        let mut best_gloss_for_sense = String::new();
        let mut primary_match_poetic = false;
        for gloss in &sense.glosses {
            let full_gloss = pack.string_result(gloss.text)?;
            let trimmed_gloss = full_gloss.trim();
            if !all_terms_in_text(trimmed_gloss, query_terms) {
                continue;
            }

            let (_, is_zoega_gloss) = check_source(gloss.source);
            let outside = strip_brackets(trimmed_gloss);
            let mut meanings: Vec<&str> = Vec::new();
            let mut rest_matched_mask: u64 = 0;
            let all_mask: u64 = if query_terms.len() >= 64 {
                u64::MAX
            } else {
                (1u64 << query_terms.len()) - 1
            };
            let mut rest_fallback = false;
            for semi_clause in outside.split(';') {
                let sc = semi_clause.trim();
                if sc.is_empty() || (is_zoega_gloss && looks_like_norse_example(sc)) {
                    continue;
                }
                for sub in sc.split(',') {
                    let sub_t = sub.trim();
                    if sub_t.is_empty() || (is_zoega_gloss && looks_like_norse_example(sub_t)) {
                        continue;
                    }
                    let cleaned = clean_meaning(sub_t);
                    if !cleaned.is_empty() {
                        meanings.push(cleaned);
                    }
                    for tok in sub_t.split(|c: char| !c.is_alphanumeric()) {
                        if tok.is_empty() {
                            continue;
                        }
                        let low = tok.to_lowercase();
                        for (qi, qt) in query_terms.iter().enumerate() {
                            if qi < 64 && words_share_stem(&low, qt) {
                                rest_matched_mask |= 1u64 << qi;
                            }
                        }
                    }
                    if query_terms.len() >= 64 {
                        rest_fallback = true;
                    }
                }
            }

            let mut step = 1u8;
            let mut exact_hit_here = false;
            for (mi, mn) in meanings.iter().enumerate() {
                let mn_toks = tokenize_gloss_words(mn);
                let mn_core = strip_trailing_placeholders(&mn_toks);
                let is_exact = is_stemmed_exact_pair(&mn_toks, &stripped_q_tokens)
                    || is_stemmed_exact_pair(&mn_toks, raw_tokens)
                    || is_stemmed_exact_pair(mn_core, &stripped_q_tokens);
                if is_exact {
                    exact_hit_here = true;
                    if (sense_idx == 0 || is_first_zoega) && mi == 0 {
                        step = step.max(5);
                    } else if (sense_idx <= 2 || is_first_zoega) && mi <= 3 {
                        step = step.max(4);
                    } else {
                        step = step.max(3);
                    }
                } else if all_terms_in_tokens(&mn_toks, query_terms) {
                    let short_enough = mn_toks.len() <= query_terms.len() + 4;
                    let phrase_ok =
                        !is_multi_word_query || contains_token_phrase(&mn_toks, &stripped_q_tokens);
                    if short_enough && phrase_ok {
                        step = step.max(3);
                    } else {
                        step = step.max(2);
                    }
                }
            }
            if step < 2 && (rest_matched_mask == all_mask || rest_fallback) {
                step = 2;
            }
            if (sense_has_poetic_tag || has_poetic_marker(trimmed_gloss))
                && (sense_idx == 0 || exact_hit_here)
            {
                primary_match_poetic = true;
            }

            if step > best_step_for_sense {
                best_step_for_sense = step;
                best_gloss_for_sense = trimmed_gloss.to_owned();
            }
        }

        if best_step_for_sense == 0 {
            continue;
        }
        let sense_demoted = sense_has_poetic_tag || sense_has_demote_tag || primary_match_poetic;

        match ranked.get_mut(&entry_idx) {
            None => {
                ranked.insert(
                    entry_idx,
                    RankedGlossCandidate {
                        best_step: best_step_for_sense,
                        best_sense_id: sense.id,
                        matched_gloss_len: best_gloss_for_sense.len(),
                        best_gloss: best_gloss_for_sense,
                        best_sense_demoted: sense_demoted,
                        poetic_on_primary_match: primary_match_poetic,
                        both_dicts,
                        sense_count: record.senses.len(),
                        summary: (record.id, record.lang, record.lemma, record.pos),
                    },
                );
            }
            Some(existing) => {
                existing.poetic_on_primary_match |= primary_match_poetic;
                if best_step_for_sense > existing.best_step
                    || (best_step_for_sense == existing.best_step
                        && existing.best_sense_demoted
                        && !sense_demoted)
                {
                    existing.best_step = best_step_for_sense;
                    existing.best_sense_id = sense.id;
                    existing.matched_gloss_len = best_gloss_for_sense.len();
                    existing.best_gloss = best_gloss_for_sense;
                    existing.best_sense_demoted = sense_demoted;
                }
            }
        }
    }

    for (entry_idx, cand) in ranked {
        let base = match cand.best_step {
            5 => 820u32,
            4 => 720,
            3 => 560,
            2 => 420,
            _ => 150,
        };
        let encoded_size = pack
            .entry_size_signal(entry_idx)
            .saturating_add((cand.sense_count as u32).saturating_mul(20))
            .saturating_add(cand.matched_gloss_len as u32);
        let size_bucket = (encoded_size / 2).isqrt().min(35);
        let sub = if is_companion {
            (size_bucket / 2).min(19)
        } else {
            let demoted = cand.best_sense_demoted || cand.poetic_on_primary_match;
            match (cand.both_dicts, demoted) {
                (true, false) => 60 + size_bucket,
                (true, true) => 50 + (size_bucket / 4).min(9),
                (false, false) => 28 + (size_bucket * 21 / 35).min(21),
                (false, true) => 20 + (size_bucket / 5).min(7),
            }
        };
        let kind_rank = match cand.best_step {
            5 => 2,
            4 => 3,
            3 => 4,
            2 => 6,
            _ => 9,
        };
        let sense_id = pack.string_result(cand.best_sense_id)?;
        record_candidate(
            best_by_entry,
            entry_idx,
            CandidateMatch {
                score: base + sub,
                kind_rank,
                matched: MatchKind::Gloss { sense: sense_id },
                gloss_preview: Some(cand.best_gloss),
                entry_summary: Some(cand.summary),
            },
        );
    }

    Ok(gloss_truncated)
}

/// Returns `true` only when every query term matches outside Zoëga parenthetical quotations
/// and Old Norse example phrases (marked with `~`, Old Norse diacritics, or `e-m`/`e-n`/`e-s`/
/// `e-t`/`e-u` abbreviations). When English meaning and Norse example cannot be safely told
/// apart, returns `false` so the match ranks last.
fn zoega_english_part_matches(gloss: &str, query_word_stem_sets: &[BTreeSet<String>]) -> bool {
    let mut outside_parens = String::with_capacity(gloss.len());
    let mut depth = 0usize;
    for ch in gloss.chars() {
        match ch {
            '(' => {
                depth += 1;
                outside_parens.push(' ');
            }
            ')' => {
                depth = depth.saturating_sub(1);
                outside_parens.push(' ');
            }
            _ if depth == 0 => outside_parens.push(ch),
            _ => {}
        }
    }

    let mut english_stems: BTreeSet<String> = BTreeSet::new();
    for semi_clause in outside_parens.split(';') {
        for sub in semi_clause.split(',') {
            let t = sub.trim();
            if t.is_empty() || looks_like_norse_example(t) {
                continue;
            }
            for w in tokenize_gloss_words(t) {
                english_stems.extend(english_singular_candidates(&w));
            }
        }
    }
    query_word_stem_sets
        .iter()
        .all(|req| !req.is_disjoint(&english_stems))
}

fn looks_like_norse_example(clause: &str) -> bool {
    if clause.contains('~') {
        return true;
    }
    if clause.chars().any(|c| {
        matches!(
            c,
            'þ' | 'Þ'
                | 'ð'
                | 'Ð'
                | 'á'
                | 'Á'
                | 'é'
                | 'É'
                | 'í'
                | 'Í'
                | 'ó'
                | 'Ó'
                | 'ú'
                | 'Ú'
                | 'ý'
                | 'Ý'
                | 'æ'
                | 'Æ'
                | 'œ'
                | 'Œ'
                | 'ø'
                | 'Ø'
                | 'ǫ'
                | 'Ǫ'
                | 'ö'
                | 'Ö'
                | 'ǿ'
                | 'Ǿ'
        )
    }) {
        return true;
    }
    clause.split_whitespace().any(|tok| {
        let low = tok
            .trim_matches(|c: char| !c.is_alphanumeric() && c != '-')
            .to_lowercase();
        matches!(
            low.as_str(),
            "e-m"
                | "e-n"
                | "e-s"
                | "e-t"
                | "e-u"
                | "e-a"
                | "e-ar"
                | "e-i"
                | "ok"
                | "er"
                | "ek"
                | "hann"
                | "hón"
                | "hon"
                | "þeir"
                | "þat"
                | "því"
                | "eru"
                | "var"
                | "váru"
                | "eigi"
                | "vera"
                | "til"
                | "af"
                | "um"
                | "fyrir"
                | "eptir"
                | "með"
                | "við"
                | "hjá"
                | "frá"
                | "undir"
                | "yfir"
                | "inn"
                | "út"
                | "svá"
                | "sem"
                | "ef"
                | "en"
                | "at"
                | "í"
                | "á"
                | "ór"
                | "úr"
                | "nú"
                | "þar"
                | "þá"
                | "skal"
                | "skulu"
                | "mun"
                | "hefir"
                | "hafa"
                | "segir"
                | "sagði"
                | "kómu"
                | "kom"
        )
    })
}

fn is_stemmed_exact_gloss(gloss_text: &str, raw_query_stem_sets: &[BTreeSet<String>]) -> bool {
    let gloss_tokens = tokenize_gloss_words(gloss_text);
    if gloss_tokens.len() != raw_query_stem_sets.len() || gloss_tokens.is_empty() {
        return false;
    }
    gloss_tokens
        .iter()
        .zip(raw_query_stem_sets.iter())
        .all(|(gt, q_stems)| {
            english_singular_candidates(gt)
                .iter()
                .any(|cand| q_stems.contains(cand))
        })
}

fn tokenize_gloss_words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn english_singular_candidates(word: &str) -> Vec<String> {
    let mut out = Vec::with_capacity(4);
    out.push(word.to_owned());
    if word.len() > 4
        && let Some(stem) = word.strip_suffix("ies")
    {
        out.push(format!("{stem}y"));
    }
    if word.len() > 3
        && let Some(stem) = word.strip_suffix("es")
    {
        out.push(stem.to_owned());
    }
    if word.len() > 2
        && let Some(stem) = word.strip_suffix('s')
        && !stem.ends_with('s')
    {
        out.push(stem.to_owned());
    }
    out
}

fn gloss_query_variants(word: &str) -> Vec<String> {
    let mut variants = english_singular_candidates(word);
    for base in english_singular_candidates(word) {
        variants.push(format!("{base}s"));
        variants.push(format!("{base}es"));
        if base.len() > 2
            && let Some(stem_y) = base.strip_suffix('y')
        {
            variants.push(format!("{stem_y}ies"));
        }
    }
    variants.sort();
    variants.dedup();
    variants
}

const fn is_folded_digraph(c0: char, c1: char) -> bool {
    matches!((c0, c1), ('t', 'h') | ('h', 'w') | ('a', 'e'))
}

fn bounded_levenshtein(
    a: &[char],
    b: &[char],
    max_edits: usize,
    row_m2: &mut [usize],
    row_m1: &mut [usize],
    curr: &mut [usize],
) -> Option<usize> {
    let m = b.len();
    for (j, slot) in row_m1[..=m].iter_mut().enumerate() {
        *slot = j;
    }
    row_m2[..=m].copy_from_slice(&row_m1[..=m]);

    for (i, &ac) in a.iter().enumerate() {
        curr[0] = i + 1;
        let mut row_min = curr[0];
        let a_digraph = i >= 1 && is_folded_digraph(a[i - 1], ac);

        for (j, &bc) in b.iter().enumerate() {
            let cost = usize::from(ac != bc);
            let mut val = (row_m1[j + 1] + 1).min(curr[j] + 1).min(row_m1[j] + cost);
            if a_digraph {
                val = val.min(row_m2[j] + 1);
            }
            if j >= 1 && is_folded_digraph(b[j - 1], bc) {
                val = val.min(row_m1[j - 1] + 1);
            }
            curr[j + 1] = val;
            if val < row_min {
                row_min = val;
            }
        }
        if row_min > max_edits {
            return None;
        }
        row_m2[..=m].copy_from_slice(&row_m1[..=m]);
        row_m1[..=m].copy_from_slice(&curr[..=m]);
    }
    (row_m1[m] <= max_edits).then_some(row_m1[m])
}
