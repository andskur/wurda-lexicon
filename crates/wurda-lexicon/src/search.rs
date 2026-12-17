//! Pure, deterministic headword, inflected-form, and English gloss search over [`Pack`].

use std::collections::{BTreeMap, BTreeSet};

use fst::automaton::Levenshtein;
use fst::{IntoStreamer, Streamer};

use crate::error::PackError;
use crate::format::{MAX_QUERY_CHARS, Posting, fold_term};
use crate::model::EntryRef;
use crate::pack::Pack;

/// Default maximum number of results returned by [`Pack::search`].
pub const DEFAULT_SEARCH_LIMIT: u16 = 20;

/// Hard upper bound on results returned by [`Pack::search`].
pub const MAX_SEARCH_LIMIT: u16 = 100;

const MAX_AUTOMATON_SCAN: usize = 2048;
const MAX_GLOSS_CANDIDATES: usize = 2048;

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
    /// only when the query contains non-ASCII Proto-Germanic characters or a leading `*`).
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
    /// Maximum hits to return (clamped to [`MAX_SEARCH_LIMIT`] = 100; `0` returns no hits
    /// while setting `truncated` when matches exist).
    pub limit: u16,
    /// Enables bounded FST Levenshtein typo tolerance on headwords (`4..=7` chars: 1 edit; `>= 8` chars: 2 edits).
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
    /// Exact match against the folded headword lemma (`score = 1000`).
    Headword,
    /// Prefix match against a folded headword lemma (`score = 600..=699`).
    HeadwordPrefix,
    /// Fuzzy Levenshtein match against a folded headword lemma (`1` or `2` edits).
    HeadwordTypo(u8),
    /// Match against an English gloss in the given sense identifier (`"s1"`, `"s2"`, ...).
    Gloss {
        /// Matched sense identifier.
        sense: String,
    },
    /// Exact match against a folded inflected form (`score = 550`).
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
    /// `true` when more matching entries existed than `limit` allowed.
    pub truncated: bool,
}

#[derive(Debug, Clone)]
struct CandidateMatch {
    score: u32,
    kind_rank: u8,
    matched: MatchKind,
    gloss_preview: Option<String>,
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

    let limit = usize::from(q.limit.min(MAX_SEARCH_LIMIT));
    let has_pgmc_signal = trimmed.starts_with('*') || !trimmed.is_ascii();

    let (run_headword, run_forms, run_gloss) = match q.mode {
        SearchMode::Auto => (true, true, !has_pgmc_signal),
        SearchMode::Headword => (true, false, false),
        SearchMode::Gloss => (false, false, true),
    };

    let mut best_by_entry: BTreeMap<u32, CandidateMatch> = BTreeMap::new();

    if run_headword {
        search_headwords(pack, trimmed, q.typos, &mut best_by_entry)?;
    }
    if run_forms {
        search_forms(pack, trimmed, &mut best_by_entry);
    }
    if run_gloss {
        search_glosses(pack, trimmed, &mut best_by_entry);
    }

    let mut hits = Vec::with_capacity(best_by_entry.len());
    for (entry_idx, cand) in best_by_entry {
        let Some(view) = pack.entry_by_index(entry_idx) else {
            continue;
        };
        let entry_ref = view.to_ref();
        if let Some(lang_filter) = q.language
            && entry_ref.lang != lang_filter
        {
            continue;
        }
        let gloss_preview = cand
            .gloss_preview
            .unwrap_or_else(|| default_gloss_preview(&view));
        hits.push(SearchHit {
            entry: entry_ref,
            matched: cand.matched,
            score: cand.score,
            gloss_preview,
        });
    }

    hits.sort_by(|a, b| {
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

    let truncated = hits.len() > limit;
    hits.truncate(limit);
    Ok(SearchResults { hits, truncated })
}

fn record_candidate(
    best_by_entry: &mut BTreeMap<u32, CandidateMatch>,
    entry_idx: u32,
    cand: CandidateMatch,
) {
    match best_by_entry.get_mut(&entry_idx) {
        None => {
            best_by_entry.insert(entry_idx, cand);
        }
        Some(existing) => {
            let better = cand.score > existing.score
                || (cand.score == existing.score && cand.kind_rank < existing.kind_rank);
            if better {
                *existing = cand;
            }
        }
    }
}

fn search_headwords(
    pack: &Pack,
    raw_query: &str,
    typos: bool,
    best_by_entry: &mut BTreeMap<u32, CandidateMatch>,
) -> Result<(), PackError> {
    let folded = fold_term(raw_query);
    if folded.is_empty() {
        return Ok(());
    }
    let query_chars = folded.chars().count();

    if let Some(offset) = pack.fst_lemma().get(&folded) {
        for p in pack.read_postings_slice(offset) {
            record_candidate(
                best_by_entry,
                p.entry_idx,
                CandidateMatch {
                    score: 1000,
                    kind_rank: 0,
                    matched: MatchKind::Headword,
                    gloss_preview: None,
                },
            );
        }
    }

    // Folded prefix scan using bounded FST range streaming.
    let mut prefix_stream = pack.fst_lemma().range().ge(&folded).into_stream();
    let mut prefix_scanned = 0usize;
    while let Some((key_bytes, offset)) = prefix_stream.next() {
        let Ok(key_str) = std::str::from_utf8(key_bytes) else {
            break;
        };
        if !key_str.starts_with(&folded) {
            break;
        }
        prefix_scanned += 1;
        if prefix_scanned > MAX_AUTOMATON_SCAN {
            break;
        }
        if key_str == folded {
            continue;
        }
        let extra_chars = key_str.chars().count().saturating_sub(query_chars) as u32;
        let score = 700u32.saturating_sub(extra_chars).max(600);
        for p in pack.read_postings_slice(offset) {
            record_candidate(
                best_by_entry,
                p.entry_idx,
                CandidateMatch {
                    score,
                    kind_rank: 3,
                    matched: MatchKind::HeadwordPrefix,
                    gloss_preview: None,
                },
            );
        }
    }

    if typos && query_chars >= 4 {
        let max_edits: u32 = if query_chars >= 8 { 2 } else { 1 };
        let aut = Levenshtein::new(&folded, max_edits).or_else(|_| Levenshtein::new(&folded, 1));
        if let Ok(automaton) = aut {
            let mut stream = pack.fst_lemma().search(&automaton).into_stream();
            let mut typo_scanned = 0usize;
            while let Some((key_bytes, offset)) = stream.next() {
                typo_scanned += 1;
                if typo_scanned > MAX_AUTOMATON_SCAN {
                    break;
                }
                let Ok(key_str) = std::str::from_utf8(key_bytes) else {
                    continue;
                };
                if key_str == folded {
                    continue;
                }
                let dist = levenshtein_distance(&folded, key_str);
                if dist == 0 || dist > max_edits as usize {
                    continue;
                }
                let score = if dist == 1 { 500 } else { 400 };
                let rank = if dist == 1 { 6 } else { 7 };
                for p in pack.read_postings_slice(offset) {
                    record_candidate(
                        best_by_entry,
                        p.entry_idx,
                        CandidateMatch {
                            score,
                            kind_rank: rank,
                            matched: MatchKind::HeadwordTypo(dist as u8),
                            gloss_preview: None,
                        },
                    );
                }
            }
        }
    }

    Ok(())
}

fn search_forms(pack: &Pack, raw_query: &str, best_by_entry: &mut BTreeMap<u32, CandidateMatch>) {
    let folded = fold_term(raw_query);
    if folded.is_empty() {
        return;
    }
    let Some(offset) = pack.fst_form().get(&folded) else {
        return;
    };
    for p in pack.read_postings_slice(offset) {
        let Some(forms_view) = pack.forms_by_index(p.entry_idx) else {
            continue;
        };
        let Some(row) = forms_view.archived().rows.get(p.secondary as usize) else {
            continue;
        };
        let Some(slot) = pack.string(crate::model::StringId(row.slot.0.to_native())) else {
            continue;
        };
        record_candidate(
            best_by_entry,
            p.entry_idx,
            CandidateMatch {
                score: 550,
                kind_rank: 5,
                matched: MatchKind::Form {
                    slot: slot.to_owned(),
                },
                gloss_preview: None,
            },
        );
    }
}

fn search_glosses(pack: &Pack, raw_query: &str, best_by_entry: &mut BTreeMap<u32, CandidateMatch>) {
    let raw_tokens = tokenize_gloss_words(raw_query);
    if raw_tokens.is_empty() {
        return;
    }
    let mut query_terms: Vec<String> = raw_tokens
        .iter()
        .filter(|w| !STOP_WORDS.contains(&w.as_str()))
        .cloned()
        .collect();
    if query_terms.is_empty() {
        query_terms = raw_tokens;
    }
    query_terms.sort();
    query_terms.dedup();

    // Intersect candidate `(entry_idx, sense_idx)` sets across all query words.
    let mut intersection: Option<BTreeSet<(u32, u32)>> = None;
    for term in &query_terms {
        let mut per_term: BTreeSet<(u32, u32)> = BTreeSet::new();
        for variant in gloss_query_variants(term) {
            if let Some(offset) = pack.fst_gloss().get(&variant) {
                for p in pack.read_postings_slice(offset) {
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
            return;
        }
    }

    let Some(candidates) = intersection else {
        return;
    };

    let lowered_query = raw_query.to_lowercase();
    let req_stems: BTreeSet<String> = query_terms.iter().map(|t| stem_english_plural(t)).collect();

    for (checked, (entry_idx, sense_idx)) in candidates.into_iter().enumerate() {
        if checked >= MAX_GLOSS_CANDIDATES {
            break;
        }
        let Some(view) = pack.entry_by_index(entry_idx) else {
            continue;
        };
        let Some(sense) = view.archived().senses.get(sense_idx as usize) else {
            continue;
        };

        let mut best_for_sense: Option<(u32, u8, String)> = None;
        for gloss in sense.glosses.iter() {
            let text = gloss.text.as_str();
            let trimmed_gloss = text.trim();
            if trimmed_gloss.to_lowercase() == lowered_query {
                let (score, rank) = if sense_idx == 0 { (900, 1) } else { (850, 2) };
                best_for_sense = Some((score, rank, trimmed_gloss.to_owned()));
                break;
            }
            let gloss_stems: BTreeSet<String> = tokenize_gloss_words(trimmed_gloss)
                .into_iter()
                .map(|w| stem_english_plural(&w))
                .collect();
            if req_stems.is_subset(&gloss_stems) && best_for_sense.is_none() {
                best_for_sense = Some((600, 4, trimmed_gloss.to_owned()));
            }
        }

        if let Some((score, rank, preview)) = best_for_sense {
            record_candidate(
                best_by_entry,
                entry_idx,
                CandidateMatch {
                    score,
                    kind_rank: rank,
                    matched: MatchKind::Gloss {
                        sense: sense.id.as_str().to_owned(),
                    },
                    gloss_preview: Some(preview),
                },
            );
        }
    }
}

fn tokenize_gloss_words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn stem_english_plural(word: &str) -> String {
    if word.len() > 3
        && let Some(stem) = word.strip_suffix("es")
        && (stem.ends_with('s')
            || stem.ends_with('x')
            || stem.ends_with('z')
            || stem.ends_with("ch")
            || stem.ends_with("sh"))
    {
        return stem.to_owned();
    }
    if word.len() > 2
        && let Some(stem) = word.strip_suffix('s')
        && !stem.ends_with('s')
    {
        return stem.to_owned();
    }
    word.to_owned()
}

fn gloss_query_variants(word: &str) -> Vec<String> {
    let mut variants = Vec::with_capacity(4);
    variants.push(word.to_owned());
    let stemmed = stem_english_plural(word);
    if stemmed != word {
        variants.push(stemmed.clone());
    }
    if !stemmed.ends_with('s') {
        variants.push(format!("{stemmed}s"));
    }
    variants.push(format!("{stemmed}es"));
    variants.sort();
    variants.dedup();
    variants
}

fn default_gloss_preview(view: &crate::pack::EntryView<'_>) -> String {
    view.archived()
        .senses
        .first()
        .and_then(|s| s.glosses.first())
        .map(|g| g.text.as_str().to_owned())
        .unwrap_or_default()
}

fn levenshtein_distance(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];

    for (i, &ac) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in b_chars.iter().enumerate() {
            let cost = usize::from(ac != bc);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        core::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

impl Pack {
    pub(crate) fn read_postings_slice(&self, offset: u64) -> Vec<Posting> {
        let Ok(off) = usize::try_from(offset) else {
            return Vec::new();
        };
        crate::format::decode_postings(self.bytes_slice_postings(), off).unwrap_or_default()
    }
}
