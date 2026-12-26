//! Optional format 2.3 extension sections: `ENTRY_META` (19), `CROSS_LINKS` (20), and
//! `ENTRY_EXTRAS` (23).

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::error::PackError;
use crate::model::SourceId;

/// Sparse additive metadata for one entry, stored in `SectionKind::EntryMeta` (19).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryMetaRecord {
    /// Zero-based entry index in `ENTRIES`.
    pub entry_idx: u32,
    /// When `true`, the entry is attested in a dictionary source (for example Wiktionary or Zoega).
    pub dictionary_attested: bool,
    /// Optional plain-English reason when no safe inflection table can be generated.
    pub no_table_reason: Option<String>,
    /// Zero-based sense indices explicitly marked as reconstructed in the source dictionary.
    pub reconstructed_senses: Vec<u16>,
}

/// Optional section `19` (`ENTRY_META`), sorted strictly by `entry_idx`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryMetaSection {
    /// Records sorted by strictly increasing `entry_idx`.
    pub records: Vec<EntryMetaRecord>,
}

/// Reverse cross-language link bucket mapping one external entry ID to local entry indices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrossLinkBucket {
    /// External target entry ID (for example `"gem-pro/wulfaz-1"`).
    pub target_id: String,
    /// Zero-based local entry indices linking to `target_id` (strictly increasing).
    pub entry_indices: Vec<u32>,
}

/// Optional section `20` (`CROSS_LINKS`), sorted strictly by `target_id`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrossLinksSection {
    /// Buckets sorted by strictly increasing `target_id`.
    pub buckets: Vec<CrossLinkBucket>,
}

/// Other spellings that find one entry in a search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntrySpellings {
    /// Zero-based entry index in `ENTRIES`.
    pub entry_idx: u32,
    /// Spellings of the headword as the source writes them, sorted and unique.
    pub spellings: Vec<String>,
    /// Inflected forms that the source lists without a place in the table, sorted and unique.
    pub forms: Vec<String>,
}

/// One verse of the attesting text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct VerseRef {
    /// Zero-based index into [`TextAttestation::books`].
    pub book: u8,
    /// Chapter number.
    pub chapter: u16,
    /// Verse number.
    pub verse: u16,
}

/// The verses where words with one spelling occur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormVerses {
    /// Spelling key from [`text_form_key`].
    pub key: String,
    /// Number of verses with this spelling.
    pub places: u32,
    /// Number of entries in the pack with a headword or form of this spelling. If there are several,
    /// the spelling alone does not show which word the text has.
    pub headwords: u32,
    /// The first verses with this spelling, in the order of the text.
    pub verses: Vec<VerseRef>,
}

/// A text whose verses attest inflected forms, for example the Gothic Bible.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextAttestation {
    /// Display name of the text.
    pub name: String,
    /// Edition the spellings were taken from.
    pub edition: String,
    /// Address of the digital text.
    pub url: String,
    /// Book names in the order of the text.
    pub books: Vec<String>,
    /// Forms sorted strictly by key.
    pub forms: Vec<FormVerses>,
}

/// Optional section `23` (`ENTRY_EXTRAS`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryExtrasSection {
    /// Other spellings, sorted strictly by `entry_idx`.
    pub spellings: Vec<EntrySpellings>,
    /// The text that attests inflected forms, if the language has one.
    pub text: Option<TextAttestation>,
}

/// Key that compares a normalised form with a text that writes neither vowel length nor the
/// diaeresis: combining marks are removed and capitals lowered.
pub fn text_form_key(form: &str) -> String {
    form.nfd()
        .filter(|c| !is_combining_mark(*c) && *c != '*')
        .flat_map(char::to_lowercase)
        .collect()
}

/// Encodes [`EntryExtrasSection`] into raw bytes for `SectionKind::EntryExtras` (23).
pub fn encode_entry_extras_section(section: &EntryExtrasSection) -> Result<Vec<u8>, PackError> {
    postcard::to_stdvec(section)
        .map_err(|err| PackError::Archive(format!("failed to encode ENTRY_EXTRAS: {err}")))
}

/// Decodes and validates [`EntryExtrasSection`] from raw bytes of section `23`.
pub fn decode_entry_extras_section(
    bytes: &[u8],
    entry_count: u32,
) -> Result<EntryExtrasSection, PackError> {
    let (section, rem) = postcard::take_from_bytes::<EntryExtrasSection>(bytes)
        .map_err(|err| PackError::Archive(format!("invalid ENTRY_EXTRAS section: {err}")))?;
    if !rem.is_empty() {
        return Err(PackError::Archive(
            "trailing bytes in ENTRY_EXTRAS section".to_owned(),
        ));
    }
    if let Some(rec) = section
        .spellings
        .iter()
        .find(|r| r.entry_idx >= entry_count)
    {
        return Err(PackError::Bounds(format!(
            "ENTRY_EXTRAS entry_idx {} out of bounds (count={entry_count})",
            rec.entry_idx
        )));
    }
    if !section
        .spellings
        .is_sorted_by(|a, b| a.entry_idx < b.entry_idx)
    {
        return Err(PackError::Archive(
            "ENTRY_EXTRAS spellings must be sorted strictly by entry_idx".to_owned(),
        ));
    }
    if let Some(text) = &section.text {
        if !text.forms.is_sorted_by(|a, b| a.key < b.key) {
            return Err(PackError::Archive(
                "ENTRY_EXTRAS forms must be sorted strictly by key".to_owned(),
            ));
        }
        if let Some(verse) = text
            .forms
            .iter()
            .flat_map(|f| &f.verses)
            .find(|v| usize::from(v.book) >= text.books.len())
        {
            return Err(PackError::Bounds(format!(
                "ENTRY_EXTRAS book index {} out of bounds (count={})",
                verse.book,
                text.books.len()
            )));
        }
    }
    Ok(section)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CompactEntryMetaRecord {
    entry_idx: u32,
    dictionary_attested: bool,
    no_table_reason_idx: Option<u16>,
    reconstructed_senses: Vec<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CompactEntryMetaSection {
    default_dictionary_attested: bool,
    reasons: Vec<String>,
    records: Vec<CompactEntryMetaRecord>,
}

/// Encodes [`EntryMetaSection`] compactly (deduplicating `no_table_reason` strings and omitting
/// records matching `default_dictionary_attested` with no reason and no reconstructed senses).
pub fn encode_entry_meta_section(section: &EntryMetaSection) -> Result<Vec<u8>, PackError> {
    let attested_count = section
        .records
        .iter()
        .filter(|r| r.dictionary_attested)
        .count();
    let is_dense = section
        .records
        .iter()
        .enumerate()
        .all(|(i, r)| r.entry_idx as usize == i);
    let default_dictionary_attested = is_dense && attested_count > section.records.len() / 2;
    let mut reasons: Vec<String> = Vec::new();
    let mut reason_idx_map = std::collections::BTreeMap::<&str, u16>::new();
    let mut records = Vec::new();
    for rec in &section.records {
        let reason_idx = match rec.no_table_reason.as_deref() {
            Some(reason) => {
                if let Some(&idx) = reason_idx_map.get(reason) {
                    Some(idx)
                } else {
                    let idx = u16::try_from(reasons.len()).map_err(|_| {
                        PackError::Bounds("too many distinct no_table_reason strings".to_owned())
                    })?;
                    reasons.push(reason.to_owned());
                    reason_idx_map.insert(reason, idx);
                    Some(idx)
                }
            }
            None => None,
        };
        if rec.dictionary_attested == default_dictionary_attested
            && reason_idx.is_none()
            && rec.reconstructed_senses.is_empty()
        {
            continue;
        }
        records.push(CompactEntryMetaRecord {
            entry_idx: rec.entry_idx,
            dictionary_attested: rec.dictionary_attested,
            no_table_reason_idx: reason_idx,
            reconstructed_senses: rec.reconstructed_senses.clone(),
        });
    }
    let compact = CompactEntryMetaSection {
        default_dictionary_attested,
        reasons,
        records,
    };
    postcard::to_stdvec(&compact)
        .map_err(|err| PackError::Archive(format!("failed to encode ENTRY_META: {err}")))
}

/// Decodes and validates [`EntryMetaSection`] from raw bytes of section `19`, expanding omitted
/// default records when `default_dictionary_attested` is `true`.
pub fn decode_entry_meta_section(
    bytes: &[u8],
    entry_count: u32,
) -> Result<EntryMetaSection, PackError> {
    let (compact, rem) = postcard::take_from_bytes::<CompactEntryMetaSection>(bytes)
        .map_err(|err| PackError::Archive(format!("invalid ENTRY_META section: {err}")))?;
    if !rem.is_empty() {
        return Err(PackError::Archive(
            "trailing bytes in ENTRY_META section".to_owned(),
        ));
    }
    let mut prev: Option<u32> = None;
    let mut sparse = Vec::with_capacity(compact.records.len());
    for rec in compact.records {
        if rec.entry_idx >= entry_count {
            return Err(PackError::Bounds(format!(
                "ENTRY_META entry_idx {} out of bounds (count={entry_count})",
                rec.entry_idx
            )));
        }
        if let Some(p) = prev
            && rec.entry_idx <= p
        {
            return Err(PackError::Archive(
                "ENTRY_META records must be sorted strictly by entry_idx".to_owned(),
            ));
        }
        prev = Some(rec.entry_idx);
        let no_table_reason = match rec.no_table_reason_idx {
            Some(idx) => Some(compact.reasons.get(idx as usize).cloned().ok_or_else(|| {
                PackError::Bounds(format!(
                    "ENTRY_META reason index {idx} out of bounds (count={})",
                    compact.reasons.len()
                ))
            })?),
            None => None,
        };
        sparse.push(EntryMetaRecord {
            entry_idx: rec.entry_idx,
            dictionary_attested: rec.dictionary_attested,
            no_table_reason,
            reconstructed_senses: rec.reconstructed_senses,
        });
    }
    let records = if compact.default_dictionary_attested {
        let mut expanded = Vec::with_capacity(entry_count as usize);
        let mut iter = sparse.into_iter().peekable();
        for idx in 0..entry_count {
            if iter.peek().is_some_and(|r| r.entry_idx == idx) {
                if let Some(rec) = iter.next() {
                    expanded.push(rec);
                }
            } else {
                expanded.push(EntryMetaRecord {
                    entry_idx: idx,
                    dictionary_attested: true,
                    no_table_reason: None,
                    reconstructed_senses: Vec::new(),
                });
            }
        }
        expanded
    } else {
        sparse
    };
    Ok(EntryMetaSection { records })
}

/// Single attested runic spelling attached to a headword entry in `RUNIC_SPELLINGS` (21).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunicSpellingEntry {
    /// Runic headword text as printed in the source dictionary (for example `"ᛋᛏᛅᛁᚾ"`).
    pub runes: String,
    /// Source citation ID indexing into `SOURCES`.
    pub source: SourceId,
}

/// Per-entry runic spellings stored in `SectionKind::RunicSpellings` (21).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunicSpellingRecord {
    /// Zero-based entry index in `ENTRIES`.
    pub entry_idx: u32,
    /// Runic spellings attached to this entry.
    pub spellings: Vec<RunicSpellingEntry>,
}

/// Optional section `21` (`RUNIC_SPELLINGS`), sorted strictly by `entry_idx`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunicSpellingsSection {
    /// Records sorted by strictly increasing `entry_idx`.
    pub records: Vec<RunicSpellingRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CompactRunicSpellingEntry {
    runes: String,
    source_id: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CompactRunicSpellingRecord {
    entry_idx: u32,
    spellings: Vec<CompactRunicSpellingEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CompactRunicSpellingsSection {
    records: Vec<CompactRunicSpellingRecord>,
}

/// Encodes [`RunicSpellingsSection`] into raw bytes for `SectionKind::RunicSpellings` (21).
pub fn encode_runic_spellings_section(
    section: &RunicSpellingsSection,
) -> Result<Vec<u8>, PackError> {
    let compact = CompactRunicSpellingsSection {
        records: section
            .records
            .iter()
            .map(|r| CompactRunicSpellingRecord {
                entry_idx: r.entry_idx,
                spellings: r
                    .spellings
                    .iter()
                    .map(|sp| CompactRunicSpellingEntry {
                        runes: sp.runes.clone(),
                        source_id: sp.source.0,
                    })
                    .collect(),
            })
            .collect(),
    };
    postcard::to_stdvec(&compact)
        .map_err(|err| PackError::Archive(format!("failed to encode RUNIC_SPELLINGS: {err}")))
}

/// Decodes and validates [`RunicSpellingsSection`] from raw bytes of section `21`.
pub fn decode_runic_spellings_section(
    bytes: &[u8],
    entry_count: u32,
    source_count: u32,
) -> Result<RunicSpellingsSection, PackError> {
    let (compact, rem) = postcard::take_from_bytes::<CompactRunicSpellingsSection>(bytes)
        .map_err(|err| PackError::Archive(format!("invalid RUNIC_SPELLINGS section: {err}")))?;
    if !rem.is_empty() {
        return Err(PackError::Archive(
            "trailing bytes in RUNIC_SPELLINGS section".to_owned(),
        ));
    }
    let mut prev_idx: Option<u32> = None;
    let mut records = Vec::with_capacity(compact.records.len());
    for rec in compact.records {
        if rec.entry_idx >= entry_count {
            return Err(PackError::Bounds(format!(
                "RUNIC_SPELLINGS entry_idx {} out of bounds (count={entry_count})",
                rec.entry_idx
            )));
        }
        if let Some(p) = prev_idx
            && rec.entry_idx <= p
        {
            return Err(PackError::Archive(
                "RUNIC_SPELLINGS records must be sorted strictly by entry_idx".to_owned(),
            ));
        }
        prev_idx = Some(rec.entry_idx);
        if rec.spellings.is_empty() {
            return Err(PackError::Archive(
                "RUNIC_SPELLINGS record must contain at least one spelling".to_owned(),
            ));
        }
        let mut spellings = Vec::with_capacity(rec.spellings.len());
        for sp in rec.spellings {
            if sp.runes.is_empty() {
                return Err(PackError::Archive(
                    "RUNIC_SPELLINGS runes must not be empty".to_owned(),
                ));
            }
            if sp.source_id >= source_count {
                return Err(PackError::Bounds(format!(
                    "RUNIC_SPELLINGS source id {} out of bounds (count={source_count})",
                    sp.source_id
                )));
            }
            spellings.push(RunicSpellingEntry {
                runes: sp.runes,
                source: SourceId(sp.source_id),
            });
        }
        records.push(RunicSpellingRecord {
            entry_idx: rec.entry_idx,
            spellings,
        });
    }
    Ok(RunicSpellingsSection { records })
}

/// Encodes [`CrossLinksSection`] into raw bytes for `SectionKind::CrossLinks` (20).
pub fn encode_cross_links_section(section: &CrossLinksSection) -> Result<Vec<u8>, PackError> {
    postcard::to_stdvec(section)
        .map_err(|err| PackError::Archive(format!("failed to encode CROSS_LINKS: {err}")))
}

/// Decodes and validates [`CrossLinksSection`] from raw bytes of section `20`.
pub fn decode_cross_links_section(
    bytes: &[u8],
    entry_count: u32,
) -> Result<CrossLinksSection, PackError> {
    let (section, rem) = postcard::take_from_bytes::<CrossLinksSection>(bytes)
        .map_err(|err| PackError::Archive(format!("invalid CROSS_LINKS section: {err}")))?;
    if !rem.is_empty() {
        return Err(PackError::Archive(
            "trailing bytes in CROSS_LINKS section".to_owned(),
        ));
    }
    let mut prev_id: Option<&str> = None;
    for bucket in &section.buckets {
        if bucket.target_id.is_empty() {
            return Err(PackError::Archive(
                "CROSS_LINKS target_id must not be empty".to_owned(),
            ));
        }
        if let Some(p) = prev_id
            && bucket.target_id.as_str() <= p
        {
            return Err(PackError::Archive(
                "CROSS_LINKS buckets must be sorted strictly by target_id".to_owned(),
            ));
        }
        prev_id = Some(bucket.target_id.as_str());
        let mut prev_idx: Option<u32> = None;
        for &idx in &bucket.entry_indices {
            if idx >= entry_count {
                return Err(PackError::Bounds(format!(
                    "CROSS_LINKS entry_idx {idx} out of bounds (count={entry_count})"
                )));
            }
            if let Some(p) = prev_idx
                && idx <= p
            {
                return Err(PackError::Archive(
                    "CROSS_LINKS entry_indices must be strictly increasing".to_owned(),
                ));
            }
            prev_idx = Some(idx);
        }
    }
    Ok(section)
}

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

/// Folded inflected suffixes of `-maðr` compounds mapped back to `prefix + "maðr"` during search.
const MADR_FOLDED_TAILS: [&str; 16] = [
    "mannanna", "monnunum", "menninir", "madrinn", "manninn", "manninum", "mannsins", "mennina",
    "monnum", "manni", "manns", "manna", "madr", "mann", "menn", "medr",
];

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

/// Returns candidate `-maðr` compound lemmas (folded for `FstLemma` lookup) when `query` ends
/// with an inflected form of `maðr`.
pub fn madr_compound_lemma_candidates(query: &str) -> Vec<String> {
    let folded = crate::format::fold_term(query);
    let mut out = Vec::new();
    for tail in MADR_FOLDED_TAILS {
        if let Some(prefix) = folded.strip_suffix(tail)
            && !prefix.is_empty()
        {
            let cand = format!("{prefix}maðr");
            if !out.contains(&cand) {
                out.push(cand);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_meta_roundtrip_and_bounds() {
        let sec = EntryMetaSection {
            records: vec![EntryMetaRecord {
                entry_idx: 0,
                dictionary_attested: true,
                no_table_reason: Some("no endings given".to_owned()),
                reconstructed_senses: vec![1],
            }],
        };
        let bytes = encode_entry_meta_section(&sec).expect("encode");
        assert_eq!(decode_entry_meta_section(&bytes, 1).expect("decode"), sec);
        assert!(decode_entry_meta_section(&bytes, 0).is_err());
    }

    #[test]
    fn cross_links_roundtrip_and_order() {
        let sec = CrossLinksSection {
            buckets: vec![
                CrossLinkBucket {
                    target_id: "gem-pro/swerda-1".to_owned(),
                    entry_indices: vec![1],
                },
                CrossLinkBucket {
                    target_id: "gem-pro/wulfaz-1".to_owned(),
                    entry_indices: vec![0, 2],
                },
            ],
        };
        let bytes = encode_cross_links_section(&sec).expect("encode");
        assert_eq!(decode_cross_links_section(&bytes, 3).expect("decode"), sec);
        assert!(decode_cross_links_section(&bytes, 2).is_err());
    }
}
