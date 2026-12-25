//! Word lists that add words and meanings to a Wiktionary extract.
//!
//! A list is a JSON Lines file in the data repository. A row either joins an entry that is already
//! there (`join`), or adds a new one. Lists are read in the order of the configuration, so a later
//! list can join the entries of an earlier one.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;
use unicode_normalization::UnicodeNormalization;
use wurda_lexicon::format::fold_term;
use wurda_lexicon::{EtymologyRelation, Gender, Pos, ReviewStatus};

use crate::extract::WordListConfig;
use crate::ids::{AssignMode, IdError, IdMap, IdState};
use crate::import::{ImportKey, ImportedEntry, map_pos, percent_encode_wiki_path};
use crate::pack_writer::{
    EntryInput, EtymologyInput, EtymologyLinkInput, FactInput, GlossInput, ReviewInput, SenseInput,
    SourceInput,
};

/// Sense tag of a word that its source reconstructs.
const RECONSTRUCTION_TAG: &str = "reconstruction";

/// Errors while reading a word list.
#[derive(Debug, thiserror::Error)]
pub enum WordListError {
    /// The file can't be read.
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// Stable IDs can't be assigned.
    #[error("{0}")]
    Ids(#[from] IdError),
    /// No list gives a meaning for a word.
    #[error("no source gives a meaning for `{0}`")]
    NoMeaning(String),
    /// A row is not valid.
    #[error("{file}:{line}: {reason}")]
    Row {
        /// File from the configuration.
        file: String,
        /// Line number, counted from 1.
        line: usize,
        /// What is wrong.
        reason: String,
    },
}

/// Key of an entry: Wiktionary page or `<list>:<headword>`, part of speech, etymology number.
type Key = (String, String, String);

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    /// Headword, without an asterisk.
    lemma: String,
    /// Part of speech as Wiktextract writes it (`noun`, `verb`), or `x` when it is not known.
    pos: String,
    /// Number that tells apart words with the same headword and part of speech.
    #[serde(default)]
    number: String,
    /// `m`, `f` or `n`.
    #[serde(default)]
    gender: Option<String>,
    /// Further spellings of the headword.
    #[serde(default)]
    spellings: Vec<String>,
    /// Meanings, one sense each.
    #[serde(default)]
    meanings: Vec<Meaning>,
    /// Place in the work of the list, for example `p. 868`.
    #[serde(default)]
    locator: Option<String>,
    /// Wiktionary page that lists the word, when the list has no work.
    #[serde(default)]
    page: Option<String>,
    /// The source marks the word as reconstructed.
    #[serde(default)]
    reconstructed: bool,
    /// Ancestors, the nearest first.
    #[serde(default)]
    ancestors: Vec<Ancestor>,
    /// Entry that this row belongs to.
    #[serde(default)]
    join: Option<Key>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Meaning {
    lang: String,
    text: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ancestor {
    relation: Relation,
    lang: String,
    term: String,
    #[serde(default)]
    gloss: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Relation {
    Inherited,
    Borrowed,
    Uncertain,
}

/// Counts of one list for the build report.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct WordListStats {
    /// File from the configuration.
    pub file: String,
    /// Rows that added a new entry.
    pub added: usize,
    /// Rows that joined an entry.
    pub joined: usize,
}

/// Reads all `lists` and adds their words to `entries`. Further spellings go to `spellings` by
/// entry ID.
#[allow(clippy::too_many_arguments)]
pub fn merge_word_lists(
    lists: &[WordListConfig],
    root: &Path,
    dump_date: &str,
    language: &str,
    build_date: &str,
    entries: &mut Vec<EntryInput>,
    id_map: &mut IdMap,
    spellings: &mut BTreeMap<String, Vec<String>>,
) -> Result<Vec<WordListStats>, WordListError> {
    if lists.is_empty() {
        return Ok(Vec::new());
    }
    let mut stats = Vec::new();
    for list in lists {
        let text = std::fs::read_to_string(root.join(&list.file))?;
        stats.push(merge_one(
            list, &text, dump_date, language, build_date, entries, id_map, spellings,
        )?);
    }
    if let Some(entry) = entries.iter().find(|e| e.senses.is_empty()) {
        return Err(WordListError::NoMeaning(entry.id.clone()));
    }
    Ok(stats)
}

#[allow(clippy::too_many_arguments)]
fn merge_one(
    list: &WordListConfig,
    text: &str,
    dump_date: &str,
    language: &str,
    build_date: &str,
    entries: &mut Vec<EntryInput>,
    id_map: &mut IdMap,
    spellings: &mut BTreeMap<String, Vec<String>>,
) -> Result<WordListStats, WordListError> {
    let review = ReviewInput {
        status: ReviewStatus::Imported,
        by: None,
        date: None,
    };
    let index_by_id: BTreeMap<String, usize> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id.clone(), i))
        .collect();
    let index_by_key: BTreeMap<Key, usize> = id_map
        .entries()
        .values()
        .filter(|row| row.state == IdState::Active)
        .filter_map(|row| {
            let key = row.import_key();
            index_by_id
                .get(&row.id)
                .map(|&i| ((key.page, key.pos, key.etymology_number), i))
        })
        .collect();
    let mut stats = WordListStats {
        file: list.file.clone(),
        ..WordListStats::default()
    };
    let mut added: Vec<ImportedEntry> = Vec::new();
    let mut added_spellings: Vec<Vec<String>> = Vec::new();

    for (n, line) in text.lines().enumerate() {
        let fail = |reason: String| WordListError::Row {
            file: list.file.clone(),
            line: n + 1,
            reason,
        };
        let row: Row = serde_json::from_str(line).map_err(|e| fail(e.to_string()))?;
        let source = match (&list.work, &row.locator, &row.page) {
            (Some(work), Some(locator), None) => SourceInput::Work {
                work: work.clone(),
                locator: locator.clone(),
            },
            (None, None, Some(page)) => SourceInput::Wiktionary {
                page: page.clone(),
                url: format!(
                    "https://en.wiktionary.org/wiki/{}",
                    percent_encode_wiki_path(page)
                ),
                dump_date: dump_date.to_owned(),
            },
            _ => {
                return Err(fail(
                    "a row needs a locator when the list has a work, and a page when it has none"
                        .to_owned(),
                ));
            }
        };
        let lemma: String = row.lemma.trim().nfc().collect();
        if lemma.is_empty() || lemma.starts_with('*') {
            return Err(fail("the headword is empty or has an asterisk".to_owned()));
        }
        let (pos, affix) = match row.pos.as_str() {
            "x" => (Pos::X, None),
            "article" => (Pos::Det, None),
            other => map_pos(other).ok_or_else(|| fail(format!("unknown pos '{other}'")))?,
        };
        let gender = match row.gender.as_deref() {
            None => None,
            Some("m") => Some(Gender::Masc),
            Some("f") => Some(Gender::Fem),
            Some("n") => Some(Gender::Neut),
            Some(other) => return Err(fail(format!("unknown gender '{other}'"))),
        }
        .map(|value| FactInput {
            value,
            source: source.clone(),
            review: review.clone(),
        });
        let tags = if row.reconstructed {
            vec![RECONSTRUCTION_TAG.to_owned()]
        } else {
            Vec::new()
        };
        let senses = |first: usize| -> Vec<SenseInput> {
            row.meanings
                .iter()
                .enumerate()
                .map(|(i, m)| SenseInput {
                    id: format!("s{}", first + i),
                    glosses: vec![GlossInput {
                        lang: m.lang.clone(),
                        text: m.text.nfc().collect(),
                        source: source.clone(),
                        review: review.clone(),
                    }],
                    tags: tags.clone(),
                })
                .collect()
        };
        let links: Vec<EtymologyLinkInput> = row
            .ancestors
            .iter()
            .map(|a| EtymologyLinkInput {
                relation: match a.relation {
                    Relation::Inherited => EtymologyRelation::Inherited,
                    Relation::Borrowed => EtymologyRelation::Borrowed,
                    Relation::Uncertain => EtymologyRelation::Uncertain,
                },
                lang: a.lang.clone(),
                term: Some(a.term.nfc().collect()),
                gloss: a.gloss.clone(),
                target_id: None,
                source: source.clone(),
                review: review.clone(),
            })
            .collect();
        let more: Vec<String> = row
            .spellings
            .iter()
            .map(|s| s.trim().nfc().collect::<String>())
            .filter(|s| !s.is_empty())
            .collect();

        if let Some(join) = &row.join {
            let &i = index_by_key
                .get(join)
                .ok_or_else(|| fail(format!("no entry {join:?} to join")))?;
            let target = &mut entries[i];
            let next = target.senses.len() + 1;
            target.senses.extend(senses(next));
            for link in links {
                let same = target.etymology.links.iter().any(|l| {
                    l.lang == link.lang
                        && l.term.as_deref().map(bare_term) == link.term.as_deref().map(bare_term)
                });
                if !same {
                    target.etymology.links.push(link);
                }
            }
            if target.gender.is_none() && matches!(target.pos, Pos::Noun | Pos::Propn) {
                target.gender = gender;
            }
            if !target.sources.contains(&source) {
                target.sources.push(source);
            }
            let mut all = vec![lemma];
            all.extend(more);
            add_spellings(spellings, &target.id, &target.lemma, all);
            stats.joined += 1;
            continue;
        }
        let page = match &list.work {
            Some(work) => format!("{work}:{lemma}"),
            None => format!("{language}:{lemma}"),
        };
        added.push(ImportedEntry {
            key: ImportKey {
                page: page.clone(),
                pos: row.pos.clone(),
                etymology_number: row.number.clone(),
            },
            attribution_id: page,
            entry: EntryInput {
                id: String::new(),
                lang: language.to_owned(),
                lemma,
                pos,
                affix,
                gender,
                class: None,
                stems: None,
                overrides: Vec::new(),
                senses: senses(1),
                name: None,
                wiktionary_forms: Vec::new(),
                rune_keys: Vec::new(),
                sources: vec![source],
                review: review.clone(),
                forms: Vec::new(),
                etymology: EtymologyInput {
                    text: None,
                    links,
                    descendants: Vec::new(),
                },
            },
        });
        added_spellings.push(more);
    }

    if !added.is_empty() {
        id_map.assign_ids_with_mode(
            &mut added,
            language,
            build_date,
            AssignMode::AllowNewWithUnmatched,
        )?;
    }
    stats.added = added.len();
    for (item, more) in added.into_iter().zip(added_spellings) {
        add_spellings(spellings, &item.entry.id, &item.entry.lemma, more);
        entries.push(item.entry);
    }
    Ok(stats)
}

fn bare_term(term: &str) -> &str {
    term.trim_start_matches('*')
}

/// Adds spellings of an entry that are not there yet. A spelling that search treats like the
/// headword (`asega` for `āsega`) is left out.
pub fn add_spellings(
    spellings: &mut BTreeMap<String, Vec<String>>,
    id: &str,
    lemma: &str,
    more: Vec<String>,
) {
    for s in more {
        if fold_term(&s) == fold_term(lemma) {
            continue;
        }
        let list = spellings.entry(id.to_owned()).or_default();
        if !list.contains(&s) {
            list.push(s);
        }
    }
}
