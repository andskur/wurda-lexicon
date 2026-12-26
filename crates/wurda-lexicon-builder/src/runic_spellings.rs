//! Folding of Wiktionary `"Runic spelling of ..."` entries onto their target headwords.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use wurda_lexicon::{Pos, RedirectRecord, RedirectTarget};

use crate::import::{RunicFormOfRecord, percent_encode_wiki_path};
use crate::pack_writer::{EntryInput, RunicSpellingInput, SourceInput};

/// Returns `true` when `text` contains at least one Unicode Runic code point (`U+16A0..=U+16FF`).
pub fn contains_runic(text: &str) -> bool {
    text.chars().any(|ch| matches!(ch, '\u{16A0}'..='\u{16FF}'))
}

/// Returns `true` when `lemma` belongs to the `"Runes and signs"` group (contains Runic characters
/// or starts with the scribal abbreviation signs `ꝥ` / `ꝧ`).
pub fn is_rune_or_sign_lemma(lemma: &str) -> bool {
    let trimmed = lemma.trim().trim_start_matches('*');
    contains_runic(trimmed) || matches!(trimmed.chars().next(), Some('ꝥ' | 'ꝧ'))
}

/// Extracts target headwords named by a Wiktionary `"Runic spelling of ..."` gloss.
///
/// Only matches glosses starting with `"runic spelling of "` (case-insensitive). Strips trailing
/// prose after `:`, parenthetical or quoted notes inside each clause, splits comma/slash lists
/// (for example `"øy (East Norse), ey (West Norse)"` or `"reisa /ræisa (“to raise”)"`), and trims
/// whitespace and leading `*` on reconstructed headwords.
pub fn extract_runic_spelling_targets(gloss: &str) -> Vec<String> {
    let trimmed = gloss.trim();
    let prefix = "runic spelling of ";
    let Some(rest_start) = trimmed.get(..prefix.len()).and_then(|head| {
        if head.eq_ignore_ascii_case(prefix) {
            trimmed.get(prefix.len()..)
        } else {
            None
        }
    }) else {
        return Vec::new();
    };

    // Split on top-level ',' or '/' while ignoring separators inside (...) or “...” / "...".
    // Stop at top-level ':' or ';' (for example ": God; god, deity" or ": a male given name").
    let mut clauses = Vec::new();
    let mut start = 0usize;
    let mut paren_depth = 0usize;
    let mut curly_quote = false;
    let mut straight_quote = false;
    let mut end = rest_start.len();

    for (idx, ch) in rest_start.char_indices() {
        let top_level = paren_depth == 0 && !curly_quote && !straight_quote;
        match ch {
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '“' => curly_quote = true,
            '”' => curly_quote = false,
            '"' => straight_quote = !straight_quote,
            ':' | ';' if top_level => {
                end = idx;
                break;
            }
            ',' | '/' if top_level => {
                clauses.push(&rest_start[start..idx]);
                start = idx + ch.len_utf8();
            }
            _ => {}
        }
    }
    clauses.push(&rest_start[start..end]);

    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for raw_clause in clauses {
        // Drop anything starting at '(', '“', '"', or ';' inside a clause.
        let cut = raw_clause
            .find(['(', '“', '"', ';'])
            .map_or(raw_clause, |idx| &raw_clause[..idx]);
        let cleaned = cut
            .trim()
            .trim_end_matches('.')
            .trim()
            .trim_start_matches('*')
            .trim();
        if cleaned.is_empty() {
            continue;
        }
        let nfc: String = cleaned.nfc().collect();
        if seen.insert(nfc.clone()) {
            out.push(nfc);
        }
    }
    out
}

/// Audit record describing what happened to one runic or scribal-sign entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunicSpellingAuditEntry {
    /// Original entry ID (for example `"non/entry-27"`).
    pub old_id: String,
    /// Original headword lemma (for example `"ᛋᛏᛅᛁᚾ"`).
    pub lemma: String,
    /// Original part of speech (lowercase).
    pub pos: String,
    /// Action taken: `"folded"` or `"kept"`.
    pub action: String,
    /// Target entry IDs that received this runic spelling (empty when kept).
    pub targets: Vec<String>,
    /// Reason when kept or target gloss summary when folded.
    pub reason: String,
}

/// Summary report returned by [`fold_runic_spelling_entries`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunicSpellingReport {
    /// Total runic and scribal-sign entries inspected.
    pub total_inspected: usize,
    /// Number of entries folded onto target headwords and removed from `entries`.
    pub folded_count: usize,
    /// Number of entries kept standalone (for `"Runes and signs"`).
    pub kept_count: usize,
    /// Per-entry audit trail sorted by `old_id`.
    pub entries: Vec<RunicSpellingAuditEntry>,
}

fn pos_compatible(src: Pos, target: Pos) -> bool {
    src == target
        || matches!(
            (src, target),
            (Pos::Propn, Pos::Noun) | (Pos::Noun, Pos::Propn)
        )
}

/// Folds Wiktionary `"Runic spelling of ..."` entries whose headword contains Runic characters
/// onto exact-lemma non-runic target entries.
///
/// Updates `entries` (removing folded entries), appends `old_id -> first_target_id` entries into
/// `redirects`, and returns both the [`RunicSpellingInput`] attachments and an audit report.
pub fn fold_runic_spelling_entries(
    entries: &mut Vec<EntryInput>,
    redirects: &mut Vec<RedirectRecord>,
) -> (Vec<RunicSpellingInput>, RunicSpellingReport) {
    // Index all non-runic entries by exact NFC lemma -> list of (id, pos).
    let mut by_lemma: BTreeMap<String, Vec<(String, Pos)>> = BTreeMap::new();
    for entry in entries.iter() {
        if contains_runic(&entry.lemma) {
            continue;
        }
        let key: String = entry.lemma.trim().trim_start_matches('*').nfc().collect();
        by_lemma
            .entry(key)
            .or_default()
            .push((entry.id.clone(), entry.pos));
    }
    for bucket in by_lemma.values_mut() {
        bucket.sort_by(|a, b| a.0.cmp(&b.0));
    }

    let mut existing_redirects: BTreeSet<String> =
        redirects.iter().map(|r| r.old_id.clone()).collect();
    let mut remove_ids = BTreeSet::new();
    let mut attachments: Vec<RunicSpellingInput> = Vec::new();
    let mut audit_entries: Vec<RunicSpellingAuditEntry> = Vec::new();
    let mut folded_count = 0usize;
    let mut kept_count = 0usize;

    for entry in entries.iter() {
        if !is_rune_or_sign_lemma(&entry.lemma) {
            continue;
        }
        let pos_str = format!("{:?}", entry.pos).to_ascii_lowercase();
        let all_glosses: Vec<&str> = entry
            .senses
            .iter()
            .flat_map(|s| s.glosses.iter().map(|g| g.text.as_str()))
            .collect();

        if !contains_runic(&entry.lemma) {
            kept_count += 1;
            audit_entries.push(RunicSpellingAuditEntry {
                old_id: entry.id.clone(),
                lemma: entry.lemma.clone(),
                pos: pos_str,
                action: "kept".to_owned(),
                targets: Vec::new(),
                reason: "scribal sign".to_owned(),
            });
            continue;
        }

        let mut target_names = Vec::new();
        let mut seen_names = BTreeSet::new();
        for g in &all_glosses {
            for t in extract_runic_spelling_targets(g) {
                if seen_names.insert(t.clone()) {
                    target_names.push(t);
                }
            }
        }

        if target_names.is_empty() {
            kept_count += 1;
            let first_gloss = all_glosses.first().copied().unwrap_or("");
            audit_entries.push(RunicSpellingAuditEntry {
                old_id: entry.id.clone(),
                lemma: entry.lemma.clone(),
                pos: pos_str,
                action: "kept".to_owned(),
                targets: Vec::new(),
                reason: if first_gloss.is_empty() {
                    "no Runic spelling target named".to_owned()
                } else {
                    format!("not a Runic spelling gloss: {first_gloss}")
                },
            });
            continue;
        }

        let mut matched_ids = Vec::new();
        let mut seen_ids = BTreeSet::new();
        for name in &target_names {
            let Some(candidates) = by_lemma.get(name) else {
                continue;
            };
            let compat: Vec<&(String, Pos)> = candidates
                .iter()
                .filter(|(_, p)| pos_compatible(entry.pos, *p))
                .collect();
            let chosen = if !compat.is_empty() {
                compat
            } else {
                candidates.iter().collect()
            };
            for (cid, _) in chosen {
                if seen_ids.insert(cid.clone()) {
                    matched_ids.push(cid.clone());
                }
            }
        }
        matched_ids.sort();

        if matched_ids.is_empty() {
            kept_count += 1;
            audit_entries.push(RunicSpellingAuditEntry {
                old_id: entry.id.clone(),
                lemma: entry.lemma.clone(),
                pos: pos_str,
                action: "kept".to_owned(),
                targets: Vec::new(),
                reason: format!(
                    "named target(s) not in dictionary: {}",
                    target_names.join(", ")
                ),
            });
            continue;
        }

        let source = entry.sources[0].clone();
        for target_id in &matched_ids {
            attachments.push(RunicSpellingInput {
                entry_id: target_id.clone(),
                runes: entry.lemma.clone(),
                source: source.clone(),
            });
        }
        if existing_redirects.insert(entry.id.clone()) {
            redirects.push(RedirectRecord {
                old_id: entry.id.clone(),
                target: RedirectTarget::Redirect(matched_ids[0].clone()),
            });
        }
        remove_ids.insert(entry.id.clone());
        folded_count += 1;
        audit_entries.push(RunicSpellingAuditEntry {
            old_id: entry.id.clone(),
            lemma: entry.lemma.clone(),
            pos: pos_str,
            action: "folded".to_owned(),
            targets: matched_ids,
            reason: format!("named target(s): {}", target_names.join(", ")),
        });
    }

    if !remove_ids.is_empty() {
        entries.retain(|e| !remove_ids.contains(&e.id));
        redirects.sort_by(|a, b| a.old_id.cmp(&b.old_id));
    }

    attachments.sort_by(|a, b| {
        a.entry_id
            .cmp(&b.entry_id)
            .then_with(|| a.runes.cmp(&b.runes))
    });
    audit_entries.sort_by(|a, b| a.old_id.cmp(&b.old_id));

    let report = RunicSpellingReport {
        total_inspected: audit_entries.len(),
        folded_count,
        kept_count,
        entries: audit_entries,
    };
    (attachments, report)
}

/// Resolves Wiktionary Runic `form-of` records (for example `ᛅᚱᚾᛁ` -> `ǫrn` and transitive
/// `ᛁᛅᚱᛚᛋ` -> `ᛁᛅᚱᛚ` -> `jarl`) onto target entries and appends them to `attachments` so
/// inflected runic pages are found by dictionary search.
pub fn attach_runic_form_of_records(
    entries: &[EntryInput],
    runic_report: &RunicSpellingReport,
    form_of_records: &[RunicFormOfRecord],
    dump_date: &str,
    attachments: &mut Vec<RunicSpellingInput>,
) -> usize {
    if form_of_records.is_empty() {
        return 0;
    }
    let mut by_lemma: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for entry in entries {
        if contains_runic(&entry.lemma) {
            continue;
        }
        let key: String = entry.lemma.trim().trim_start_matches('*').nfc().collect();
        by_lemma.entry(key).or_default().push(entry.id.clone());
    }
    for bucket in by_lemma.values_mut() {
        bucket.sort();
        bucket.dedup();
    }

    let mut by_folded_runes: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for item in &runic_report.entries {
        if item.action == "folded" && !item.targets.is_empty() {
            let key: String = item.lemma.trim().nfc().collect();
            by_folded_runes
                .entry(key)
                .or_default()
                .extend(item.targets.iter().cloned());
        }
    }
    for bucket in by_folded_runes.values_mut() {
        bucket.sort();
        bucket.dedup();
    }

    let mut seen: BTreeSet<(String, String)> = attachments
        .iter()
        .map(|a| (a.entry_id.clone(), a.runes.clone()))
        .collect();
    let mut added = 0usize;

    for rec in form_of_records {
        let targets = by_lemma
            .get(&rec.target)
            .or_else(|| by_folded_runes.get(&rec.target));
        let Some(target_ids) = targets else {
            continue;
        };
        let url = format!(
            "https://en.wiktionary.org/wiki/{}",
            percent_encode_wiki_path(&rec.form)
        );
        let source = SourceInput::Wiktionary {
            page: rec.form.clone(),
            url,
            dump_date: dump_date.to_owned(),
        };
        for target_id in target_ids {
            if seen.insert((target_id.clone(), rec.form.clone())) {
                attachments.push(RunicSpellingInput {
                    entry_id: target_id.clone(),
                    runes: rec.form.clone(),
                    source: source.clone(),
                });
                added += 1;
            }
        }
    }

    if added > 0 {
        attachments.sort_by(|a, b| {
            a.entry_id
                .cmp(&b.entry_id)
                .then_with(|| a.runes.cmp(&b.runes))
        });
    }
    added
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack_writer::{GlossInput, ReviewInput, SenseInput};
    use wurda_lexicon::ReviewStatus;

    fn make_entry(id: &str, lemma: &str, pos: Pos, gloss: &str) -> EntryInput {
        let source = SourceInput::Wiktionary {
            page: lemma.to_owned(),
            url: format!(
                "https://en.wiktionary.org/wiki/{}",
                percent_encode_wiki_path(lemma)
            ),
            dump_date: "2026-10-01".to_owned(),
        };
        EntryInput {
            id: id.to_owned(),
            lang: "non".to_owned(),
            lemma: lemma.to_owned(),
            pos,
            affix: None,
            gender: None,
            class: None,
            stems: None,
            overrides: Vec::new(),
            senses: vec![SenseInput {
                id: "s1".to_owned(),
                glosses: vec![GlossInput {
                    lang: "en".to_owned(),
                    text: gloss.to_owned(),
                    source: source.clone(),
                    review: ReviewInput {
                        status: ReviewStatus::Imported,
                        by: None,
                        date: None,
                    },
                }],
                tags: Vec::new(),
            }],
            forms: Vec::new(),
            wiktionary_forms: Vec::new(),
            rune_keys: Vec::new(),
            etymology: Default::default(),
            name: None,
            sources: vec![source],
            review: ReviewInput {
                status: ReviewStatus::Imported,
                by: None,
                date: None,
            },
        }
    }

    #[test]
    fn attach_runic_form_of_handles_direct_and_transitive_targets() {
        let mut entries = vec![
            make_entry("non/orn-1", "ǫrn", Pos::Noun, "eagle"),
            make_entry("non/jarl-1", "jarl", Pos::Noun, "earl"),
            make_entry("non/entry-1", "ᛁᛅᚱᛚ", Pos::Noun, "Runic spelling of jarl"),
        ];
        let mut redirects = Vec::new();
        let (mut attachments, report) = fold_runic_spelling_entries(&mut entries, &mut redirects);
        let form_of = vec![
            RunicFormOfRecord {
                form: "ᛅᚱᚾᛁ".to_owned(),
                target: "ǫrn".to_owned(),
            },
            RunicFormOfRecord {
                form: "ᛁᛅᚱᛚᛋ".to_owned(),
                target: "ᛁᛅᚱᛚ".to_owned(),
            },
        ];

        let added = attach_runic_form_of_records(
            &entries,
            &report,
            &form_of,
            "2026-10-01",
            &mut attachments,
        );
        assert_eq!(added, 2);

        let orn_runes: Vec<&str> = attachments
            .iter()
            .filter(|a| a.entry_id == "non/orn-1")
            .map(|a| a.runes.as_str())
            .collect();
        assert_eq!(orn_runes, vec!["ᛅᚱᚾᛁ"]);

        let jarl_runes: Vec<&str> = attachments
            .iter()
            .filter(|a| a.entry_id == "non/jarl-1")
            .map(|a| a.runes.as_str())
            .collect();
        assert_eq!(jarl_runes, vec!["ᛁᛅᚱᛚ", "ᛁᛅᚱᛚᛋ"]);
    }
}
