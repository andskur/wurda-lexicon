//! Importer for J. R. Clark Hall, *A Concise Anglo-Saxon Dictionary* (2nd ed., 1916, public domain)
//! from the plain text of Project Gutenberg no. 31543.
//!
//! The importer reads the dictionary body only. The Project Gutenberg header, licence text and the
//! notes of the transcriber in double brackets are left out. Meanings are kept as printed, without
//! the references to texts and editions.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use unicode_normalization::UnicodeNormalization;
use wurda_lexicon::{
    AffixKind, COMPOUND_LAST_PART_MARKER, Gender, Pos, ReviewStatus, fold_term, sha256_hex,
};

use crate::ids::{AssignMode, IdError, IdMap};
use crate::import::{ImportKey, ImportedEntry};
use crate::pack_writer::{
    EntryInput, EtymologyInput, FactInput, GlossInput, ReviewInput, SenseInput, SourceInput,
};

/// Work id of the dictionary in `sources/works.yaml` and in pack sources.
pub const CLARK_HALL_WORK_ID: &str = "clark-hall-1916";

/// SHA-256 of the pinned text file (`31543-0.txt`, UTF-8).
pub const PINNED_CLARK_HALL_SHA256: &str =
    "9c0b638760c4b8068e0b64d21992c2c467a8c742d6ea8f0bfc25bffa7c0dabaf";

/// Source locator of a class that follows from the ending and the gender of the headword.
pub const CLARK_HALL_ENDING_LOCATOR: &str = "1916 (class from the ending)";

/// Location and expected digest of the dictionary text.
#[derive(Debug, Clone, Copy)]
pub struct ClarkHallSource<'a> {
    /// Path to `31543-0.txt`.
    pub path: &'a Path,
    /// Expected lowercase hex SHA-256 digest.
    pub sha256: &'a str,
}

/// Errors returned while reading the dictionary text.
#[derive(Debug, Error)]
pub enum ClarkHallError {
    /// Filesystem read error.
    #[error("failed to read Clark Hall text: {0}")]
    Io(#[from] std::io::Error),
    /// SHA-256 mismatch against the pinned digest.
    #[error("Clark Hall SHA-256 mismatch: expected {expected}, got {actual}")]
    HashMismatch {
        /// Expected hex digest.
        expected: String,
        /// Actual computed hex digest.
        actual: String,
    },
    /// The file is not the expected text.
    #[error("Clark Hall text: {0}")]
    Format(&'static str),
    /// Stable ID assignment failure.
    #[error("Clark Hall ID assignment failed: {0}")]
    Ids(#[from] IdError),
}

/// Counts for the build report.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClarkHallStats {
    /// Articles in the dictionary body.
    pub articles: usize,
    /// Articles or numbered parts that only point to another word.
    pub cross_references: usize,
    /// Spellings from cross-references that now find their word.
    pub spellings_added: usize,
    /// Cross-references whose word is missing or not unique.
    pub cross_references_unresolved: usize,
    /// Words or numbered parts with a meaning.
    pub words: usize,
    /// Words added to an entry of Wiktionary.
    pub merged_into_wiktionary: usize,
    /// Subset of `merged_into_wiktionary` whose spelling differs in vowel length only.
    pub merged_by_meaning: usize,
    /// Words that only Clark Hall has.
    pub clark_hall_only: usize,
    /// Headwords that Wiktionary has as another part of speech, gender or meaning.
    pub kept_apart: usize,
    /// Words that the dictionary prints without a part of speech, by the one Wiktionary gives them.
    pub unmarked_by_wiktionary: BTreeMap<String, usize>,
    /// The rule for compounds tried on the words of Wiktionary that have a table of their own.
    pub compound_check: CompoundCheck,
    /// Words with a table, by the rule that gave it.
    pub class_rules: BTreeMap<String, usize>,
    /// Nouns, verbs and adjectives without a table.
    pub without_table: usize,
    /// Articles that could not be read, as printed.
    pub unread: Vec<String>,
}

/// How well the table of the last part predicts the tables that Wiktionary has for compounds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompoundCheck {
    /// Compounds for which the rule finds a last part.
    pub compounds: usize,
    /// Subset with the class of Wiktionary.
    pub same_class: usize,
    /// Table cells of these compounds.
    pub cells: usize,
    /// Cells where the predicted forms include a form of Wiktionary.
    pub cells_right: usize,
    /// Some of the words with a wrong cell.
    pub examples: Vec<String>,
}

/// Returns `true` when `source` names this dictionary.
pub(crate) fn is_clark_hall(source: &SourceInput) -> bool {
    matches!(source, SourceInput::Work { work, .. } if work == CLARK_HALL_WORK_ID)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum GePrefix {
    None,
    /// `+` in the dictionary: the word has the prefix.
    Always,
    /// `±` in the dictionary: the word is found with and without it.
    Both,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Word {
    /// Headword without `ge-` and without punctuation, as printed.
    head: String,
    other_heads: Vec<String>,
    ge: GePrefix,
    affix: Option<AffixKind>,
    pos: Pos,
    gender: Option<Gender>,
    strong_class: Option<u8>,
    gloss: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CrossReference {
    heads: Vec<String>,
    ge: GePrefix,
    targets: Vec<String>,
}

#[derive(Debug, Default)]
struct Article {
    words: Vec<Word>,
    references: Vec<CrossReference>,
}

/// Abbreviations of texts, editions and handbooks in the list of the dictionary, with those of the
/// glossed gospels and psalters that are built from them.
const REFERENCES: &[&str] = &[
    "A", "AB", "AF", "ANS", "AO", "APs", "AS", "Alm", "An", "AnT", "Andr", "Ap", "ApT", "Az", "B",
    "BB", "BC", "BDS", "BH", "BJPs", "BPs", "BR", "BT", "BTSup", "Bas", "Bd", "Bk", "Bl", "BlPs",
    "Bo", "Br", "CC", "CD", "CHy", "CLSPs", "CM", "CP", "CPs", "Chr", "ChrB", "ChrL", "Cos", "Cp",
    "Cr", "Cra", "Creat", "Ct", "DD", "DHy", "DR", "Da", "Dan", "Deor", "Dom", "E", "EC", "EETS",
    "EHy", "EK", "ELPs", "EPs", "ERPs", "ES", "EWS", "El", "Ep", "Erf", "Ex", "FAp", "FBO", "FM",
    "FT", "Fin", "G", "GD", "GK", "GPH", "Gen", "Gl", "Gn", "GnC", "GnE", "Gr", "Gu", "Guth",
    "HGl", "HL", "Hell", "Hept", "Hex", "Hu", "Hy", "IM", "JAW", "JGPh", "JHy", "JPs", "Jn", "JnL",
    "JnLR", "JnR", "Jud", "Jul", "K", "KC", "KGl", "Kl", "KlED", "LG", "LHy", "LL", "LPs", "LRG",
    "LV", "LWS", "Lcd", "Leas", "Leo", "Lieb", "Lk", "LkL", "LkLR", "LkR", "Ln", "Lor", "M", "MF",
    "MFH", "MH", "MLA", "MLN", "MP", "Ma", "Mdf", "Men", "Met", "Mk", "MkL", "MkLR", "MkR", "Mod",
    "Mt", "MtL", "MtLR", "MtR", "N", "NC", "NED", "NG", "NR", "Nar", "Nic", "OEG", "OET", "PPs",
    "PST", "Pa", "Part", "Ph", "Prov", "Ps", "QF", "RB", "RBL", "RG", "RHy", "RPs", "RSL", "Rd",
    "Rim", "Rood", "Ruin", "Run", "SHy", "SPs", "Sat", "Sc", "Seaf", "Shr", "SkED", "Sol", "Soul",
    "Swt", "TC", "VHy", "VP", "VPs", "W", "WG", "WS", "WW", "Wa", "Wald", "Wfg", "Whale", "Wid",
    "Wif", "Wt", "Wy", "ZDA", "ZDPh", "Æ", "ÆGr", "ÆH", "ÆL", "ÆP",
];

/// Roman numerals that number the parts of an article.
const PART_NUMBERS: &[&str] = &["I.", "II.", "III.", "IV.", "V.", "VI.", "VII."];

fn normalize_text(raw: &str) -> String {
    raw.trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .nfc()
        .collect()
}

/// Splits the dictionary body into articles, one string per article, without transcriber notes.
fn articles(text: &str) -> Result<Vec<String>, ClarkHallError> {
    let start = text
        .find("\nā- (unemphatic verbal prefix)")
        .ok_or(ClarkHallError::Format("first article not found"))?;
    let end = text
        .find("\nCAMBRIDGE: PRINTED BY JOHN CLAY")
        .ok_or(ClarkHallError::Format("end of the last article not found"))?;
    if end <= start {
        return Err(ClarkHallError::Format("articles are out of order"));
    }
    let mut body = String::with_capacity(end - start);
    let mut rest = &text[start..end];
    while let Some(open) = rest.find("[[") {
        body.push_str(&rest[..open]);
        rest = match rest[open..].find("]]") {
            Some(close) => &rest[open + close + 2..],
            None => "",
        };
    }
    body.push_str(rest);

    let mut out = Vec::new();
    for paragraph in body.split("\n\n") {
        let joined = paragraph.split_whitespace().collect::<Vec<_>>().join(" ");
        if joined.is_empty() || !joined.chars().any(char::is_alphabetic) {
            continue;
        }
        // A heading is one letter, such as `B`.
        if joined.chars().count() <= 2 && joined.chars().all(char::is_uppercase) {
            continue;
        }
        out.push(joined);
    }
    Ok(out)
}

fn is_word_char(c: char) -> bool {
    c.is_alphabetic() || matches!(c, '-' | '\u{304}')
}

/// Takes one headword from the front of `s`: letters, hyphens, and letters in round brackets that
/// belong to the word (`ābit(e)rian`). Returns the word and the bytes read.
fn take_head(s: &str) -> Option<(String, usize)> {
    let mut end = 0;
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if is_word_char(c) || c == '*' {
            end = i + c.len_utf8();
        } else if c == '(' && i > 0 {
            let close = s[i..].find(')')?;
            let inner = &s[i + 1..i + close];
            if inner.is_empty() || !inner.chars().all(is_word_char) {
                break;
            }
            end = i + close + 1;
            while chars.peek().is_some_and(|(j, _)| *j < end) {
                chars.next();
            }
        } else {
            break;
        }
    }
    let word = &s[..end];
    word.chars()
        .any(char::is_alphabetic)
        .then(|| (word.to_owned(), end))
}

/// Combines a second headword that is printed as an ending (`āblāw-nes, -ung`) with the first one.
fn complete_head(first: &str, other: &str) -> Option<String> {
    let Some(ending) = other.strip_prefix('-') else {
        return Some(other.to_owned());
    };
    if let Some((stem, _)) = first.trim_end_matches('-').rsplit_once('-') {
        return Some(format!("{stem}{ending}"));
    }
    // `abbad, -od`: the ending replaces the last letters of the same length.
    let keep = first.chars().count().checked_sub(ending.chars().count())?;
    (keep >= 2).then(|| first.chars().take(keep).chain(ending.chars()).collect())
}

/// Writes a printed headword without its punctuation. Letters in round brackets are kept.
fn plain_head(head: &str) -> String {
    head.chars()
        .filter(|c| !matches!(c, '(' | ')' | '*' | '-' | '+' | '±' | '†' | '‡'))
        .collect::<String>()
        .to_lowercase()
}

/// The same headword without the letters in round brackets, when it has any.
fn short_head(head: &str) -> Option<String> {
    let open = head.find('(')?;
    let close = head[open..].find(')')? + open;
    let short = format!("{}{}", &head[..open], &head[close + 1..]);
    Some(plain_head(&short))
}

fn parse_article(text: &str) -> Option<Article> {
    let mut s = text.trim_start_matches(['†', '‡', '*', '(', ' ']);
    let ge = if let Some(rest) = s.strip_prefix('+') {
        s = rest;
        GePrefix::Always
    } else if let Some(rest) = s.strip_prefix('±') {
        s = rest;
        GePrefix::Both
    } else if let Some(rest) = s.strip_prefix("(±)").or_else(|| s.strip_prefix("±)")) {
        s = rest;
        GePrefix::Both
    } else {
        GePrefix::None
    };
    s = s.trim_start();
    let (first, used) = take_head(s)?;
    s = &s[used..];
    let mut heads = vec![first.clone()];
    let mut strong_class = take_class(&mut s);
    loop {
        // Sources in brackets can stand between two headwords: `æfdæll, -dell (NG) = ofdæle`.
        let mut trimmed = s.trim_start();
        if trimmed.starts_with('(')
            && let Some(close) = trimmed.find(')')
            && (trimmed[close + 1..].starts_with(',') || trimmed[close + 1..].starts_with(" -"))
        {
            trimmed = &trimmed[close + 1..];
        }
        let after = trimmed
            .strip_prefix(',')
            .or_else(|| trimmed.strip_prefix(' ').filter(|t| t.starts_with('-')))
            .or_else(|| trimmed.starts_with('-').then_some(trimmed));
        let Some(after) = after else {
            break;
        };
        let after = after.trim_start();
        let after = after.strip_prefix(['+', '±']).unwrap_or(after);
        let Some((other, used)) = take_head(after) else {
            break;
        };
        let next = &after[used..];
        // `m.`, `adj.` and the like are not headwords.
        if next.starts_with('.') {
            break;
        }
        if let Some(full) = complete_head(&first, &other) {
            heads.push(full);
        }
        s = next;
        strong_class = strong_class.or(take_class(&mut s));
    }

    let mut article = Article::default();
    let (common, parts) = split_parts(s);
    for part in parts {
        let part = part.trim();
        if let Some(targets) = reference_targets(part) {
            article.references.push(CrossReference {
                heads: heads.clone(),
                ge: ge.clone(),
                targets,
            });
            continue;
        }
        let (marks, body) = split_marks(part);
        let all_marks = format!("{common} {marks}");
        let gloss = clean_gloss(&body, &marks);
        // Grammar without a meaning (`nap. of rā`) is no word.
        if gloss.is_empty() || gloss.starts_with('(') && gloss.ends_with(')') && !body.contains('_')
        {
            continue;
        }
        let mut head = plain_head(&first);
        let affix = if first.starts_with('-') {
            Some(AffixKind::Suffix)
        } else if first.ends_with('-') {
            Some(AffixKind::Prefix)
        } else {
            None
        };
        let class = strong_class.or_else(|| find_class(&marks));
        let (pos, gender) = part_of_speech(&head, &all_marks, &gloss, class, affix);
        // The dictionary prints the adjective ending -lic with a short vowel, Wiktionary -līċ.
        if matches!(pos, Pos::Adj | Pos::X)
            && affix.is_none()
            && let Some(stem) = head.strip_suffix("lic")
            && stem.chars().count() > 1
        {
            head = format!("{stem}līc");
        }
        let mut other_heads: Vec<String> = heads[1..].iter().map(|h| plain_head(h)).collect();
        other_heads.extend(heads.iter().filter_map(|h| short_head(h)));
        other_heads.retain(|h| *h != head && h.chars().count() > 1);
        article.words.push(Word {
            head,
            other_heads,
            ge: ge.clone(),
            affix,
            pos,
            gender,
            strong_class: class,
            gloss,
        });
    }
    (!article.words.is_empty() || !article.references.is_empty()).then_some(article)
}

/// Reads a strong verb class printed as a small figure (`ābacan^6`, `^1,2`).
fn take_class(s: &mut &str) -> Option<u8> {
    let rest = s.strip_prefix('^')?;
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, ',' | '{' | '}')))
        .unwrap_or(rest.len());
    let figure = rest[..end].trim_end_matches(',');
    let taken = figure.len();
    *s = &rest[taken..];
    let figure = figure.trim_matches(['{', '}']);
    match figure.parse::<u8>() {
        Ok(n @ 1..=7) => Some(n),
        _ => None,
    }
}

fn find_class(marks: &str) -> Option<u8> {
    let at = marks.find("sv^")?;
    let mut rest = &marks[at + 2..];
    take_class(&mut rest)
}

/// Splits an article at its Roman numerals. Returns the marks before `I.`, which hold for every
/// part, and the parts.
fn split_parts(s: &str) -> (String, Vec<&str>) {
    let mut cuts = Vec::new();
    let mut from = 0;
    for number in PART_NUMBERS {
        let found = s[from..].match_indices(number).find(|(i, _)| {
            let at = from + i;
            let before = s[..at].chars().next_back();
            let after = s[at + number.len()..].chars().next();
            before.is_none_or(|c| c == ' ') && after.is_none_or(|c| c == ' ')
        });
        let Some((i, _)) = found else { break };
        cuts.push((from + i, from + i + number.len()));
        from += i + number.len();
    }
    if cuts.len() < 2 {
        return (String::new(), vec![s]);
    }
    let common = s[..cuts[0].0].trim().to_owned();
    let mut parts = Vec::new();
    for (n, (_, start)) in cuts.iter().enumerate() {
        let end = cuts.get(n + 1).map_or(s.len(), |c| c.0);
        parts.push(&s[*start..end]);
    }
    (common, parts)
}

/// Removes groups in round brackets from the front of `s`.
fn skip_brackets(mut s: &str) -> &str {
    loop {
        s = s.trim_start_matches([' ', ',', '†', '‡', '*', '?']);
        if s.starts_with('(')
            && let Some(close) = s.find(')')
        {
            s = &s[close + 1..];
        } else {
            return s;
        }
    }
}

/// Returns the words a part points to when it has no meaning of its own (`= onbærnan`,
/// `pp. of ābelgan`).
fn reference_targets(part: &str) -> Option<Vec<String>> {
    let s = skip_brackets(part);
    // Grammar marks can stand before the sign: `ǣbylg n. = ǣbylgð`.
    let at_sign = match s.find('=') {
        Some(at)
            if !s[..at].contains(['_', '‘'])
                && s[..at]
                    .split_whitespace()
                    .all(|t| t.ends_with(['.', '?', ')', ',']) || t.starts_with('(')) =>
        {
            &s[at..]
        }
        _ => s,
    };
    let mut list = None;
    if let Some(rest) = at_sign.strip_prefix('=') {
        list = Some(rest.trim_start_matches('=').to_owned());
    } else {
        // `ǣnne v. ān.` sends the reader to another article.
        if let Some(rest) = s.strip_prefix("v. ")
            && !rest.contains(['_', '‘'])
        {
            list = Some(rest.to_owned());
        }
        let before_gloss = &s[..s.find('_').unwrap_or(s.len())];
        if let Some(at) = before_gloss.find(" of ") {
            let lead = before_gloss[..at].trim();
            let is_form = [
                "pret", "pp", "pres", "ptc", "imper", "gs", "ds", "as", "ns", "np", "gp", "dp",
                "nap", "gds", "comp", "superl", "sup", "subj", "inf", "pl", "obl", "3", "2", "1",
                "sbpl", "asm", "gsm", "dsm",
            ]
            .iter()
            .any(|m| lead.starts_with(m));
            if is_form {
                list = Some(before_gloss[at + 4..].to_owned());
            }
        }
    }
    let list = list?;
    // A meaning after the sign makes the article a word of its own.
    if list.contains('_') && list.split('_').nth(1).is_some_and(|g| g.contains(' ')) {
        return None;
    }
    let mut targets = Vec::new();
    for piece in list.split([',', ';']) {
        let mut piece = piece.trim();
        for numbering in ["(1)", "(2)", "(3)", "(4)", "and ", "or "] {
            piece = piece.strip_prefix(numbering).unwrap_or(piece).trim_start();
        }
        let with_ge = piece.starts_with('+');
        let piece = piece.trim_start_matches(['+', '±', '†', '*']);
        let Some((word, used)) = take_head(piece) else {
            continue;
        };
        // `v. un-ā.` shortens the word to its first letters.
        if piece[used..].starts_with('.') && word.contains('-') && s.starts_with("v. ") {
            continue;
        }
        let word = plain_head(&word);
        if word.chars().count() < 2 {
            continue;
        }
        targets.push(if with_ge { format!("ge{word}") } else { word });
    }
    (!targets.is_empty()).then_some(targets)
}

/// Splits a part before its meaning, which is the first text in italics or in quotation marks.
fn split_marks(part: &str) -> (String, String) {
    let at = part.find(['_', '‘']).unwrap_or(part.len());
    (part[..at].to_owned(), part[at..].to_owned())
}

fn part_of_speech(
    head: &str,
    marks: &str,
    gloss: &str,
    strong_class: Option<u8>,
    affix: Option<AffixKind>,
) -> (Pos, Option<Gender>) {
    if affix.is_some() {
        return (Pos::X, None);
    }
    let mut bare = String::with_capacity(marks.len());
    let mut depth = 0u32;
    for c in marks.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => bare.push(c),
            _ => {}
        }
    }
    let tokens: Vec<&str> = bare
        .split([' ', ','])
        .map(|t| t.trim_matches(['†', '‡', '?', ':', ';']))
        .filter(|t| !t.is_empty())
        .collect();
    let has = |t: &str| tokens.contains(&t);
    for t in &tokens {
        let gender = match *t {
            "m." | "mp." | "mpl." | "smpl." => Some(Some(Gender::Masc)),
            "f." | "fp." | "fpl." => Some(Some(Gender::Fem)),
            "n." | "npl." => Some(Some(Gender::Neut)),
            "mf." | "fm." | "mn." | "nm." | "fn." | "nf." | "mfn." | "fmn." | "sb." | "sbpl."
            | "sbs." => Some(None),
            _ => None,
        };
        if let Some(gender) = gender {
            return (Pos::Noun, gender);
        }
        // Forms after `pret.` and the like name other cells, so only the first marks count.
        if matches!(*t, "pret." | "pres." | "gs." | "ds.") {
            break;
        }
    }
    if strong_class.is_some()
        || ["swv.", "wv.", "anv.", "sv.", "swv", "wv", "anv"]
            .iter()
            .any(|t| has(t))
    {
        return (Pos::Verb, None);
    }
    for (mark, pos) in [
        ("adj.", Pos::Adj),
        ("adv.", Pos::Adv),
        ("prep.", Pos::Adp),
        ("conj.", Pos::Cconj),
        ("pron.", Pos::Pron),
        ("num.", Pos::Num),
        ("interj.", Pos::Intj),
    ] {
        if has(mark) {
            return (pos, None);
        }
    }
    if gloss.starts_with("to ") || gloss.contains(") to ") && gloss.starts_with('(') {
        let infinitive = ["an", "on", "ōn", "ēn", "ān", "un"]
            .iter()
            .any(|e| head.ends_with(e));
        return (if infinitive { Pos::Verb } else { Pos::X }, None);
    }
    if head.ends_with("līce") {
        return (Pos::Adv, None);
    }
    // The dictionary marks nouns by their gender and prints most adjectives without a mark.
    let adjective = [
        "līc", "lic", "ig", "lēas", "full", "ful", "sum", "isc", "ende", "ed", "od", "fæst",
        "bǣre", "iht", "weard", "en", "cund", "wīs", "mōd", "wyrðe", "hȳdig", "georn", "feald",
    ]
    .iter()
    .any(|e| head.ends_with(e) && head.chars().count() > e.chars().count() + 1);
    (if adjective { Pos::Adj } else { Pos::X }, None)
}

fn is_reference(token: &str) -> bool {
    let t = token.trim_matches(['.', '?', '†', '‡', '\'', '´', '(', ')', '#']);
    let name: String = t.chars().take_while(|c| c.is_alphabetic()).collect();
    // The glossed gospels, psalters and hymns have more letters than the list explains (`ERHy`).
    let is_compound_name = name.chars().count() <= 6
        && name.chars().next().is_some_and(char::is_uppercase)
        && name.chars().filter(|c| c.is_uppercase()).count() >= 2
        && !matches!(name.as_str(), "ABC");
    (REFERENCES.contains(&name.as_str()) || is_compound_name)
        && t[name.len()..]
            .chars()
            .all(|c| c.is_ascii_digit() || "^·,.´*{}[]-".contains(c) || c.is_ascii_lowercase())
}

/// Page numbers, line numbers and the words that go with them.
fn is_locator(token: &str) -> bool {
    let t = token.trim_matches(['.', '?', '(', ')', '´']);
    !t.is_empty()
        && (t.chars().any(|c| c.is_ascii_digit())
            && t.chars().all(|c| {
                c.is_ascii_digit() || c.is_ascii_lowercase() || "^·,.´*{}[]-⅓½:".contains(c)
            })
            || matches!(t, "ff" | "note" | "al"))
}

/// Turns the printed article text into a plain meaning. Text in italics and quotation marks is the
/// meaning. Phrases and grammar notes between them stay. References to texts are left out.
fn clean_gloss(body: &str, marks: &str) -> String {
    let mut out = String::new();
    let marks_note = grammar_note(marks);
    if !marks_note.is_empty() {
        out.push('(');
        out.push_str(&marks_note);
        out.push_str(") ");
    }
    let without_etymology = strip_square_brackets(body);
    let mut in_italics = false;
    for segment in without_etymology.split('_') {
        let segment = without_quotes(segment);
        if in_italics {
            let all_references = segment
                .split([',', ' '])
                .filter(|t| !t.trim().is_empty())
                .all(|t| is_reference(t) || is_locator(t));
            if !all_references {
                push_text(&mut out, &segment);
            }
        } else {
            push_roman(&mut out, &segment);
        }
        in_italics = !in_italics;
    }
    tidy(&out)
}

/// Removes quotation marks and keeps the apostrophe inside a word.
fn without_quotes(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    for (i, &c) in chars.iter().enumerate() {
        match c {
            '‘' => {}
            '’' => {
                let inside = i > 0
                    && chars[i - 1].is_alphabetic()
                    && chars.get(i + 1).is_some_and(|n| n.is_alphabetic());
                if inside {
                    out.push('\'');
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// Principal parts and other grammar printed between the headword and its meaning.
fn grammar_note(marks: &str) -> String {
    let s = marks.trim();
    let keep_from = [
        "pret.", "pres.", "pp.", "gs.", "ds.", "np.", "nap.", "pl.", "gp.", "comp.",
    ]
    .iter()
    .filter_map(|m| s.find(m))
    .min();
    let Some(from) = keep_from else {
        return String::new();
    };
    // Only a note that names forms is of use.
    let note = s[from..].replace(['†', '‡', '#'], "");
    let note = note.trim().trim_end_matches([',', ':', ';']);
    if note.split_whitespace().count() < 2 || note.contains('(') != note.contains(')') {
        return String::new();
    }
    let mut kept = String::new();
    push_roman(&mut kept, note);
    tidy(&kept)
}

fn strip_square_brackets(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0u32;
    let mut in_figure = false;
    for c in s.chars() {
        match c {
            // Square brackets inside a small figure belong to a page reference.
            '[' => {
                depth += 1;
                in_figure = in_figure || out.ends_with(|p: char| p.is_ascii_digit());
            }
            ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

fn push_text(out: &mut String, text: &str) {
    out.push_str(text);
}

fn push_roman(out: &mut String, text: &str) {
    let text = text.replace('#', "");
    let mut pending_reference = false;
    for (i, token) in text.split(' ').enumerate() {
        if i > 0 && !out.ends_with(' ') {
            out.push(' ');
        }
        let core = token.trim_matches([',', ';', ':', '.']);
        let tail: String = token
            .chars()
            .rev()
            .take_while(|c| matches!(c, ';' | ':'))
            .collect();
        if is_reference(core)
            || pending_reference && is_locator(core)
            || is_locator(core) && core.contains('^')
        {
            pending_reference = true;
            out.push_str(&tail);
            continue;
        }
        if pending_reference && matches!(token, "f." | "ff." | "n." | "etc." | "p.") {
            continue;
        }
        pending_reference = false;
        if matches!(core, "†" | "‡") {
            continue;
        }
        // `+` before a word is the prefix ge-.
        match token.strip_prefix('+') {
            Some(rest) if rest.starts_with(char::is_alphabetic) => {
                out.push_str("ge");
                out.push_str(rest);
            }
            _ => out.push_str(token),
        }
    }
}

/// Leaves out brackets that only name another vowel (`(ē)`, `(i, y)`) and spells out the sign for
/// the prefix `ge-`.
fn drop_small_brackets(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find('(') {
        let Some(close) = rest[open..].find(')') else {
            break;
        };
        let inner = &rest[open + 1..open + close];
        out.push_str(&rest[..open]);
        let only_vowels = inner.split([',', ' ']).all(|t| {
            t.chars().count() <= 4
                && t.chars()
                    .all(|c| "aæeiouyāǣēīōūȳ^?".contains(c) || c.is_ascii_digit())
        });
        if inner == "+" {
            out.push_str("(with ge-)");
        } else if !(only_vowels || matches!(inner, "±" | "†" | "‡")) {
            out.push_str(&rest[open..open + close + 1]);
        }
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    out
}

/// Removes empty brackets, doubled punctuation and loose reference words.
fn tidy(s: &str) -> String {
    let mut text = drop_small_brackets(s)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for _ in 0..4 {
        for (from, to) in [
            ("()", ""),
            ("( )", ""),
            ("(,", "("),
            ("(;", "("),
            (",)", ")"),
            (" )", ")"),
            ("( ", "("),
            (" ,", ","),
            (" ;", ";"),
            (" :", ":"),
            (" .", "."),
            (",,", ","),
            (",;", ";"),
            (",:", ":"),
            (".:", ":"),
            (";:", ":"),
            (":,", ":"),
            (";,", ";"),
            (":;", ":"),
            ("::", ":"),
            (",.", "."),
            (";.", "."),
            (":.", "."),
            ("..", "."),
            ("(v.)", ""),
            ("(cp.)", ""),
            ("  ", " "),
        ] {
            text = text.replace(from, to);
        }
    }
    let mut text = text.trim().to_owned();
    loop {
        let before = text.len();
        for end in [
            " v", " cp", " and", " v.", " cp.", " etc", " (", " also", " =", " s.v",
        ] {
            if let Some(short) = text.strip_suffix(end) {
                text = short.trim_end().to_owned();
            }
        }
        text = text
            .trim_end_matches([',', ';', ':', '.', ' '])
            .trim_start_matches([',', ';', ':', '.', ' ', ')'])
            .to_owned();
        // A page number whose reference has been left out.
        if let Some((start, last)) = text.rsplit_once(", ")
            && !last.is_empty()
            && last.chars().all(|c| c.is_ascii_digit() || c == '^')
        {
            text = start.to_owned();
        }
        if text.len() == before {
            break;
        }
    }
    // Bold letters stand between equals signs. A meaning that starts with one names a synonym.
    if let Some(same) = text.strip_prefix("= ") {
        text = format!("the same as {same}");
    }
    for letter in ["æ", "b", "ēo", "s", "ƿ", "w"] {
        text = text.replace(&format!("={letter}="), letter);
    }
    // The colon divides meanings in the dictionary and reads better as a semicolon.
    balance_brackets(&text).replace(": ", "; ")
}

/// Closes an open round bracket at the end and drops a closing one without a partner.
fn balance_brackets(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 1);
    let mut open = 0u32;
    for c in s.chars() {
        match c {
            '(' => open += 1,
            ')' if open == 0 => continue,
            ')' => open -= 1,
            _ => {}
        }
        out.push(c);
    }
    let end = out.trim_end_matches(['(', ' ', ',']).len();
    let dropped = u32::try_from(out[end..].matches('(').count()).unwrap_or(0);
    out.truncate(end);
    for _ in dropped..open {
        out.push(')');
    }
    out
}

/// Key that compares a printed headword with a normalised one: the dots of ċ and ġ are left out,
/// ð is þ, and vowel length stays.
fn compare_key(word: &str) -> String {
    word.nfd()
        .filter(|c| *c != '\u{307}')
        .nfc()
        .flat_map(char::to_lowercase)
        .filter(|c| !matches!(c, '-' | '*'))
        .map(|c| if c == 'ð' { 'þ' } else { c })
        .collect()
}

fn without_length(key: &str) -> String {
    key.nfd().filter(|c| *c != '\u{304}').nfc().collect()
}

const STOP_WORDS: &[&str] = &[
    "a",
    "an",
    "the",
    "to",
    "of",
    "or",
    "and",
    "in",
    "on",
    "for",
    "with",
    "be",
    "by",
    "at",
    "from",
    "as",
    "it",
    "is",
    "one",
    "someone",
    "something",
    "up",
    "out",
    "off",
    "make",
    "kind",
    "used",
    "not",
    "that",
    "which",
    "who",
    "person",
    "any",
];

fn gloss_words(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphabetic())
        .map(str::to_lowercase)
        .filter(|w| w.len() > 1 && !STOP_WORDS.contains(&w.as_str()))
        .collect()
}

/// Prefixes that stand before a verb or noun without being words of their own.
const PREFIXES: &[&str] = &[
    "ā", "ǣ", "æt", "and", "be", "bī", "ed", "for", "fore", "forþ", "fram", "ful", "full", "geond",
    "in", "mis", "of", "ofer", "on", "or", "oþ", "sam", "sām", "tō", "þurh", "un", "under", "up",
    "ūp", "ūt", "wan", "wiþ", "wiþer", "ymb", "ymbe",
];

/// Letters between the two parts of a compound.
const LINKS: &[&str] = &["", "e", "a", "s", "es", "an", "u"];

/// Words that look like the last part of many words without being it (`beterian`, `hūsel`).
const NOT_LAST_PARTS: &[&str] = &["erian", "ecgan", "ald", "alu", "sel", "þel", "dor"];

/// Endings with a soft consonant that Wiktionary always writes with a dot.
const DOTTED_ENDINGS: &[(&str, &str)] = &[
    ("līcnes", "līcnes"),
    ("līce", "līċe"),
    ("līc", "līċ"),
    ("scipe", "sċipe"),
    ("isc", "isċ"),
    ("ig", "iġ"),
];

type HeadKey = (String, Pos, Option<Gender>);

/// A word of Wiktionary with a table that can be the last part of a compound.
#[derive(Debug, Clone)]
struct Base {
    id: String,
    lemma: String,
    class: Option<String>,
}

/// What Wiktionary has, by comparison key.
#[derive(Default)]
struct Known {
    /// One spelling per key. Keys with several spellings are left out.
    spelling: BTreeMap<String, Option<String>>,
    bases: BTreeMap<HeadKey, Vec<Base>>,
    /// Every word by key and part of speech, with or without a table.
    words: BTreeSet<(String, Pos)>,
}

impl Known {
    fn new(entries: &[EntryInput]) -> Self {
        let mut known = Self::default();
        for e in entries.iter().filter(|e| e.affix.is_none()) {
            let lemma: String = e.lemma.nfc().collect();
            if lemma.contains([' ', '-']) || lemma.chars().any(char::is_uppercase) {
                continue;
            }
            let key = compare_key(&lemma);
            known
                .spelling
                .entry(key.clone())
                .and_modify(|s| {
                    if s.as_deref() != Some(lemma.as_str()) {
                        *s = None;
                    }
                })
                .or_insert_with(|| Some(lemma.clone()));
            known.words.insert((key.clone(), e.pos));
            if !e.wiktionary_forms.is_empty() {
                let gender = e.gender.as_ref().map(|g| g.value);
                known
                    .bases
                    .entry((key, e.pos, gender))
                    .or_default()
                    .push(Base {
                        id: e.id.clone(),
                        lemma,
                        class: e.class.as_ref().map(|c| c.value.clone()),
                    });
            }
        }
        known
    }

    fn spelled(&self, key: &str) -> Option<&str> {
        self.spelling.get(key).and_then(Option::as_deref)
    }

    /// Spelling of the first part of a compound, when it is a known word or a prefix.
    fn first_part(&self, key: &str) -> Option<String> {
        if PREFIXES.contains(&key) {
            return Some(key.to_owned());
        }
        for link in LINKS {
            let Some(stem) = key.strip_suffix(link) else {
                continue;
            };
            if stem.chars().count() < 2 {
                continue;
            }
            if self.spelling.contains_key(stem) {
                let stem = self.spelled(stem).unwrap_or(stem);
                return Some(format!("{stem}{link}"));
            }
        }
        // `ge-` before a known word, or a prefix before one.
        if let Some(rest) = key.strip_prefix("ge")
            && rest.chars().count() > 2
            && let Some(rest) = self.first_part(rest)
        {
            return Some(format!("ġe{rest}"));
        }
        None
    }

    /// Finds the longest last part that has a table in Wiktionary. A longer known word without a
    /// table ends the search, because the shorter one would be a false split.
    fn last_part(
        &self,
        key: &str,
        pos: Pos,
        gender: Option<Gender>,
        strong_class: Option<u8>,
        skip_id: Option<&str>,
    ) -> Option<(String, &Base)> {
        for (at, _) in key.char_indices().skip(1) {
            let (first, last) = key.split_at(at);
            if last.chars().count() < 3 {
                return None;
            }
            if NOT_LAST_PARTS.contains(&last) {
                continue;
            }
            let first = if pos == Pos::Verb && first == "ge" {
                Some("ġe".to_owned())
            } else {
                self.first_part(first)
            };
            let Some(first) = first else {
                continue;
            };
            let found = self
                .bases
                .get(&(last.to_owned(), pos, gender))
                .map(|b| {
                    b.iter()
                        .filter(|b| Some(b.id.as_str()) != skip_id)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let fits = |b: &&&Base| match (strong_class, b.class.as_deref()) {
                (Some(n), Some(class)) => {
                    !class.starts_with("verb.st.") && !class.starts_with("verb.wk.")
                        || class == format!("verb.st.{n}")
                }
                _ => true,
            };
            let fitting: Vec<&&Base> = found.iter().filter(fits).collect();
            if let [one] = fitting.as_slice() {
                return Some((first, **one));
            }
            if self.words.contains(&(last.to_owned(), pos)) {
                return None;
            }
        }
        None
    }

    /// Writes a printed word in the spelling of Wiktionary as far as its parts are known there.
    fn respell(&self, key: &str) -> String {
        if let Some(known) = self.spelled(key) {
            return known.to_owned();
        }
        if let Some(rest) = key.strip_prefix("ge")
            && rest.chars().count() > 2
            && !key.starts_with("geo")
            && !key.starts_with("gea")
        {
            return format!("ġe{}", self.respell(rest));
        }
        for (at, _) in key.char_indices().skip(1) {
            let (first, last) = key.split_at(at);
            if last.chars().count() < 3 {
                break;
            }
            if let (Some(first), Some(last)) = (self.first_part(first), self.spelled(last)) {
                return format!("{first}{last}");
            }
        }
        for prefix in PREFIXES.iter().filter(|p| p.chars().count() > 1) {
            if let Some(rest) = key.strip_prefix(prefix)
                && rest.starts_with("ge")
                && rest.chars().count() > 4
                && !rest.starts_with("gea")
                && !rest.starts_with("geo")
            {
                return format!("{prefix}{}", self.respell(rest));
            }
        }
        for (plain, dotted) in DOTTED_ENDINGS {
            if let Some(stem) = key.strip_suffix(plain)
                && stem.chars().count() > 1
            {
                let stem = self.first_part(stem).unwrap_or_else(|| stem.to_owned());
                return format!("{stem}{dotted}");
            }
        }
        key.to_owned()
    }
}

/// Inflection class that follows from the ending. Each rule holds for at least 97 in 100 words
/// of the same shape that have a table in Wiktionary.
fn class_from_ending(
    known: &Known,
    key: &str,
    pos: Pos,
    gender: Option<Gender>,
) -> Option<&'static str> {
    let ends = |list: &[&str]| {
        list.iter()
            .any(|e| key.ends_with(e) && key.chars().count() > e.chars().count() + 1)
    };
    match (pos, gender) {
        (Pos::Noun, Some(Gender::Masc)) => {
            if ends(&["scipe"]) {
                Some("noun.i.m")
            } else if ends(&["ere"]) {
                Some("noun.ja.m")
            } else if ends(&["hād", "dōm", "ing", "els"]) {
                Some("noun.a.m")
            } else if key.strip_suffix("end").is_some_and(|stem| {
                // The person who does something, beside a known verb (`hǣlend`, `hǣlan`).
                ["an", "ian"]
                    .iter()
                    .any(|e| known.words.contains(&(format!("{stem}{e}"), Pos::Verb)))
            }) {
                Some("noun.nd.m")
            } else if ends(&["a"]) {
                Some("noun.n.m")
            } else {
                None
            }
        }
        (Pos::Noun, Some(Gender::Fem)) => {
            if ends(&["nes"]) {
                Some("noun.o-nes.f")
            } else if ends(&["ung", "ing", "lēast"]) {
                Some("noun.o.f")
            } else if ends(&["e"]) {
                Some("noun.n.f")
            } else {
                None
            }
        }
        (Pos::Noun, Some(Gender::Neut)) if ends(&["lāc"]) => Some("noun.a.n"),
        (Pos::Adj, _) => {
            if ends(&["līc", "lēas", "full", "isc", "fæst", "iht", "weard"]) {
                Some("adj.a")
            } else if ends(&["sum"]) {
                Some("adj.a-u")
            } else if ends(&["ende", "bǣre"]) {
                Some("adj.ja")
            } else {
                None
            }
        }
        // `nerian` and the like belong to class 1; the length of the vowel decides.
        (Pos::Verb, _) if ends(&["ian"]) => {
            let stem: Vec<char> = key.trim_end_matches("ian").chars().collect();
            let short_r = matches!(stem.as_slice(), [.., v, 'r'] if "aeiyæ".contains(*v));
            (!short_r).then_some("verb.wk.2")
        }
        _ => None,
    }
}

fn best_by_meaning(
    candidates: &[usize],
    meaning: &BTreeSet<String>,
    entries: &[BTreeSet<String>],
) -> Option<usize> {
    let mut scored: Vec<(usize, usize)> = candidates
        .iter()
        .map(|&i| (entries[i].intersection(meaning).count(), i))
        .filter(|(n, _)| *n > 0)
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.first().map(|(_, i)| *i)
}

/// The one candidate that shares a whole phrase of the gloss, for meanings that have only common
/// words ("to be"). `None` if there are several.
fn only_same_phrase(candidates: &[usize], gloss: &str, entries: &[EntryInput]) -> Option<usize> {
    let phrases = gloss_phrases(gloss);
    let mut same = candidates.iter().copied().filter(|&i| {
        entries[i].senses.iter().any(|s| {
            s.glosses
                .iter()
                .any(|g| !gloss_phrases(&g.text).is_disjoint(&phrases))
        })
    });
    same.next().filter(|_| same.next().is_none())
}

/// The phrases between commas, semicolons and full stops, without what stands in brackets.
fn gloss_phrases(text: &str) -> BTreeSet<String> {
    let mut depth = 0usize;
    let plain: String = text
        .chars()
        .filter(|c| match c {
            '(' => {
                depth += 1;
                false
            }
            ')' => {
                depth = depth.saturating_sub(1);
                false
            }
            _ => depth == 0,
        })
        .collect();
    plain
        .split([',', ';', '.'])
        .map(|p| p.trim().to_lowercase())
        .filter(|p| !p.is_empty())
        .collect()
}

fn gender_name(gender: Gender) -> &'static str {
    match gender {
        Gender::Masc => "masculine",
        Gender::Fem => "feminine",
        _ => "neuter",
    }
}

/// Reads the dictionary, adds its meanings to the entries of Wiktionary, and appends the words
/// that only the dictionary has. Spellings from cross-references go to `spellings_by_id`.
pub fn merge_clark_hall(
    source: ClarkHallSource<'_>,
    language: &str,
    build_date: &str,
    entries: &mut Vec<EntryInput>,
    spellings_by_id: &mut BTreeMap<String, BTreeSet<String>>,
    id_map: &mut IdMap,
) -> Result<ClarkHallStats, ClarkHallError> {
    let raw = fs::read(source.path)?;
    let actual = sha256_hex(&raw);
    let expected = source.sha256.trim().to_ascii_lowercase();
    if actual != expected {
        return Err(ClarkHallError::HashMismatch { expected, actual });
    }
    let text = normalize_text(&String::from_utf8_lossy(&raw));
    merge_text(
        &text,
        language,
        build_date,
        entries,
        spellings_by_id,
        id_map,
    )
}

fn merge_text(
    text: &str,
    language: &str,
    build_date: &str,
    entries: &mut Vec<EntryInput>,
    spellings_by_id: &mut BTreeMap<String, BTreeSet<String>>,
    id_map: &mut IdMap,
) -> Result<ClarkHallStats, ClarkHallError> {
    let mut stats = ClarkHallStats::default();
    let known = Known::new(entries);
    stats.compound_check = check_compounds(&known, entries);
    let mut exact: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut loose: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut meanings = Vec::with_capacity(entries.len());
    for (idx, entry) in entries.iter().enumerate() {
        let key = compare_key(&entry.lemma);
        loose.entry(without_length(&key)).or_default().push(idx);
        exact.entry(key).or_default().push(idx);
        for spelling in spellings_by_id.get(&entry.id).into_iter().flatten() {
            let list = loose
                .entry(without_length(&compare_key(spelling)))
                .or_default();
            if !list.contains(&idx) {
                list.push(idx);
            }
        }
        let mut words = BTreeSet::new();
        for gloss in entry.senses.iter().flat_map(|s| &s.glosses) {
            words.extend(gloss_words(&gloss.text));
        }
        meanings.push(words);
    }

    let review = ReviewInput {
        status: ReviewStatus::Imported,
        by: None,
        date: None,
    };
    let work = |locator: &str| SourceInput::Work {
        work: CLARK_HALL_WORK_ID.to_owned(),
        locator: locator.to_owned(),
    };
    let sense = |n: usize, text: String| SenseInput {
        id: format!("s{n}"),
        glosses: vec![GlossInput {
            lang: "en".to_owned(),
            text,
            source: work("1916"),
            review: review.clone(),
        }],
        tags: vec![CLARK_HALL_WORK_ID.to_owned()],
    };

    let mut new_items: Vec<ImportedEntry> = Vec::new();
    let mut new_spellings: Vec<Vec<String>> = Vec::new();
    let mut merged_spellings: Vec<(usize, Vec<String>)> = Vec::new();
    let mut references: Vec<CrossReference> = Vec::new();
    let mut occurrences: BTreeMap<(String, String), usize> = BTreeMap::new();

    for printed in articles(text)? {
        stats.articles += 1;
        let Some(article) = parse_article(&printed) else {
            stats.unread.push(printed);
            continue;
        };
        stats.cross_references += article.references.len();
        references.extend(article.references);
        for word in article.words {
            stats.words += 1;
            let plain = compare_key(&word.head);
            let with_ge = format!("ge{plain}");
            let keys: Vec<&str> = match word.ge {
                GePrefix::None => vec![&plain],
                GePrefix::Always => vec![&with_ge],
                GePrefix::Both => vec![&plain, &with_ge],
            };
            let meaning = gloss_words(&word.gloss);
            let same_pos = |i: &usize| {
                let e = &entries[*i];
                e.affix.is_some() == word.affix.is_some()
                    && (e.pos == word.pos
                        || word.affix.is_some()
                        || (e.pos == Pos::Propn && word.pos == Pos::Noun))
            };
            let same_gender = |i: &usize| {
                let gender = entries[*i].gender.as_ref().map(|g| g.value);
                gender.is_none() || word.gender.is_none() || gender == word.gender
            };
            let mut found: Option<(usize, bool)> = None;
            for key in &keys {
                let list = exact.get(*key).map(Vec::as_slice).unwrap_or(&[]);
                let fitting: Vec<usize> = list
                    .iter()
                    .copied()
                    .filter(|i| same_pos(i) && same_gender(i))
                    .collect();
                let choice = match fitting.as_slice() {
                    [] => None,
                    [one] => Some(*one),
                    many => best_by_meaning(many, &meaning, &meanings)
                        .or_else(|| only_same_phrase(many, &word.gloss, entries)),
                };
                // The same spelling and meaning under another part of speech or gender.
                let choice = choice.or_else(|| {
                    let unsure: Vec<usize> = list
                        .iter()
                        .copied()
                        .filter(|i| word.pos == Pos::X || same_pos(i))
                        .collect();
                    best_by_meaning(&unsure, &meaning, &meanings)
                });
                if let Some(idx) = choice {
                    found = Some((idx, false));
                    break;
                }
            }
            if found.is_none() {
                for key in &keys {
                    let list: Vec<usize> = loose
                        .get(&without_length(key))
                        .into_iter()
                        .flatten()
                        .copied()
                        .filter(|i| (word.pos == Pos::X || same_pos(i)) && same_gender(i))
                        .collect();
                    if let Some(idx) = best_by_meaning(&list, &meaning, &meanings) {
                        found = Some((idx, true));
                        break;
                    }
                }
            }

            if let Some((idx, by_meaning)) = found {
                if word.pos == Pos::X && word.affix.is_none() {
                    *stats
                        .unmarked_by_wiktionary
                        .entry(format!("{:?}", entries[idx].pos))
                        .or_default() += 1;
                }
                let target = &mut entries[idx];
                let mut text = word.gloss;
                if let (Some(theirs), Some(ours)) = (target.gender.as_ref(), word.gender)
                    && theirs.value != ours
                {
                    text = format!("({}) {text}", gender_name(ours));
                }
                target.senses.push(sense(target.senses.len() + 1, text));
                let source = work("1916");
                if !target.sources.contains(&source) {
                    target.sources.push(source);
                }
                stats.merged_into_wiktionary += 1;
                stats.merged_by_meaning += usize::from(by_meaning);
                let mut heads = word.other_heads;
                heads.push(word.head);
                merged_spellings.push((idx, heads));
                continue;
            }
            if keys.iter().any(|k| exact.contains_key(*k)) {
                stats.kept_apart += 1;
            }

            let key = keys[0];
            let mut class = None;
            let mut lemma = known.respell(key);
            let mut sources = vec![work("1916")];
            if matches!(word.pos, Pos::Noun | Pos::Verb | Pos::Adj) && word.affix.is_none() {
                let part = known.last_part(key, word.pos, word.gender, word.strong_class, None);
                if let Some((first, base)) = part {
                    lemma = format!("{first}{}", base.lemma);
                    let link = work(&format!("1916 ({COMPOUND_LAST_PART_MARKER}{})", base.id));
                    sources.push(link.clone());
                    class = base.class.clone().map(|c| (c, link));
                    *stats
                        .class_rules
                        .entry("table of the last part".to_owned())
                        .or_default() += 1;
                } else if let Some(id) = class_from_ending(&known, key, word.pos, word.gender) {
                    class = Some((id.to_owned(), work(CLARK_HALL_ENDING_LOCATOR)));
                    *stats
                        .class_rules
                        .entry(format!("ending, {id}"))
                        .or_default() += 1;
                } else {
                    stats.without_table += 1;
                }
            }
            if let Some(affix) = word.affix {
                lemma = match affix {
                    AffixKind::Suffix => format!("-{key}"),
                    _ => format!("{key}-"),
                };
            }

            let pos_name = format!("{:?}", word.pos).to_ascii_lowercase();
            let count = occurrences
                .entry((lemma.clone(), pos_name.clone()))
                .or_default();
            *count += 1;
            let number = if *count == 1 {
                String::new()
            } else {
                count.to_string()
            };
            new_spellings.push(match word.ge {
                GePrefix::Both => {
                    let mut v = word.other_heads;
                    v.push(format!("ġe{lemma}"));
                    v
                }
                _ => word.other_heads,
            });
            new_items.push(ImportedEntry {
                key: ImportKey {
                    page: format!("clark-hall:{lemma}"),
                    pos: pos_name,
                    etymology_number: number,
                },
                attribution_id: format!("{CLARK_HALL_WORK_ID}:{lemma}"),
                entry: EntryInput {
                    id: String::new(),
                    lang: language.to_owned(),
                    lemma,
                    pos: word.pos,
                    affix: word.affix,
                    gender: word.gender.map(|value| FactInput {
                        value,
                        source: work("1916"),
                        review: review.clone(),
                    }),
                    class: class.map(|(value, source)| FactInput {
                        value,
                        source,
                        review: review.clone(),
                    }),
                    stems: None,
                    overrides: Vec::new(),
                    senses: vec![sense(1, word.gloss)],
                    name: None,
                    wiktionary_forms: Vec::new(),
                    rune_keys: Vec::new(),
                    sources,
                    review: review.clone(),
                    forms: Vec::new(),
                    etymology: EtymologyInput::default(),
                },
            });
        }
    }

    if !new_items.is_empty() {
        id_map.assign_ids_with_mode(
            &mut new_items,
            language,
            build_date,
            AssignMode::AllowNewWithUnmatched,
        )?;
        stats.clark_hall_only = new_items.len();
    }
    for (idx, heads) in merged_spellings {
        add_spellings(&entries[idx], heads, spellings_by_id);
    }
    for (item, heads) in new_items.into_iter().zip(new_spellings) {
        let idx = entries.len();
        let key = compare_key(&item.entry.lemma);
        loose.entry(without_length(&key)).or_default().push(idx);
        exact.entry(key).or_default().push(idx);
        add_spellings(&item.entry, heads, spellings_by_id);
        entries.push(item.entry);
    }

    for reference in references {
        if reference
            .heads
            .iter()
            .any(|h| h.contains('-') && h.ends_with('-'))
        {
            continue;
        }
        let heads: Vec<String> = reference
            .heads
            .iter()
            .filter(|h| !h.starts_with('-'))
            .map(|h| match reference.ge {
                GePrefix::Always => format!("ġe{}", plain_head(h)),
                _ => plain_head(h),
            })
            .collect();
        for target in &reference.targets {
            let key = compare_key(target);
            let hits = exact
                .get(&key)
                .or_else(|| loose.get(&without_length(&key)).filter(|l| l.len() == 1));
            match hits {
                Some(list) if list.len() <= 4 => {
                    for &idx in list {
                        stats.spellings_added +=
                            add_spellings(&entries[idx], heads.clone(), spellings_by_id);
                    }
                }
                _ => stats.cross_references_unresolved += 1,
            }
        }
    }
    Ok(stats)
}

/// Forms by table cell, in lower case letters without the dots of ċ and ġ.
fn cells(entry: &EntryInput) -> BTreeMap<&str, BTreeSet<String>> {
    let mut out: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for form in &entry.wiktionary_forms {
        out.entry(&form.slot)
            .or_default()
            .insert(compare_key(&form.form));
    }
    out
}

fn check_compounds(known: &Known, entries: &[EntryInput]) -> CompoundCheck {
    let by_id: BTreeMap<&str, &EntryInput> = entries.iter().map(|e| (e.id.as_str(), e)).collect();
    let mut check = CompoundCheck::default();
    for entry in entries {
        if entry.affix.is_some()
            || entry.wiktionary_forms.is_empty()
            || !matches!(entry.pos, Pos::Noun | Pos::Verb | Pos::Adj)
        {
            continue;
        }
        let key = compare_key(&entry.lemma);
        let class = entry.class.as_ref().map(|c| c.value.as_str());
        let strong = class
            .and_then(|c| c.strip_prefix("verb.st."))
            .and_then(|n| n.parse().ok());
        let gender = entry.gender.as_ref().map(|g| g.value);
        let Some((first, base)) = known.last_part(&key, entry.pos, gender, strong, Some(&entry.id))
        else {
            continue;
        };
        let Some(base_entry) = by_id.get(base.id.as_str()) else {
            continue;
        };
        check.compounds += 1;
        check.same_class += usize::from(base.class.as_deref() == class);
        let first = compare_key(&first);
        let predicted = cells(base_entry);
        let mut wrong = None;
        for (slot, right) in cells(entry) {
            let Some(forms) = predicted.get(slot) else {
                continue;
            };
            check.cells += 1;
            if forms.iter().any(|f| {
                right.contains(&format!("{first}{f}"))
                    || f.strip_prefix("ge")
                        .is_some_and(|f| right.contains(&format!("{first}{f}")))
            }) {
                check.cells_right += 1;
            } else if wrong.is_none() {
                wrong = Some(format!(
                    "{} from {}: {slot} is {right:?}",
                    entry.lemma, base.lemma
                ));
            }
        }
        if let Some(wrong) = wrong
            && check.examples.len() < 100
        {
            check.examples.push(wrong);
        }
    }
    check
}

/// Stores the spellings that a search would not find by the headword anyway.
fn add_spellings(
    entry: &EntryInput,
    heads: Vec<String>,
    spellings_by_id: &mut BTreeMap<String, BTreeSet<String>>,
) -> usize {
    let own = fold_term(&entry.lemma);
    let list = spellings_by_id.entry(entry.id.clone()).or_default();
    let mut taken: BTreeSet<String> = list.iter().map(|s| fold_term(s)).collect();
    let mut added = 0;
    for head in heads {
        let head = head.replace('ð', "þ");
        let folded = fold_term(&head);
        if folded.chars().count() < 2 || folded == own || !taken.insert(folded) {
            continue;
        }
        list.insert(head);
        added += 1;
    }
    if list.is_empty() {
        spellings_by_id.remove(&entry.id);
    }
    added
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<Word> {
        parse_article(text).expect(text).words
    }

    fn one(text: &str) -> Word {
        let mut list = words(text);
        assert_eq!(list.len(), 1, "{text}");
        list.remove(0)
    }

    #[test]
    fn reads_nouns_verbs_and_adjectives() {
        let noun = one("abbudhād m. _abbatial rank, dignity_, LL.");
        assert_eq!((noun.pos, noun.gender), (Pos::Noun, Some(Gender::Masc)));
        assert_eq!(noun.gloss, "abbatial rank, dignity");

        let verb = one("ābacan^6 _to bake_, ÆH 2·268^9.");
        assert_eq!((verb.pos, verb.strong_class), (Pos::Verb, Some(6)));
        assert_eq!(verb.gloss, "to bake");

        let adjective = one("orsorglic _secure_. adv. -līce, Æ.");
        assert_eq!(
            (adjective.head.as_str(), adjective.pos),
            ("orsorglīc", Pos::Adj)
        );
    }

    #[test]
    fn whole_phrases_decide_where_words_are_too_common() {
        let clark_hall = gloss_phrases("(pres. 1 sg. eom; 3 is) to be; happen. v. also bēon");
        assert!(!clark_hall.is_disjoint(&gloss_phrases("to be, exist")));
        assert!(clark_hall.is_disjoint(&gloss_phrases("to consume or feast")));
        // Two words `secg`: the sea is neither the warrior nor the sedge.
        assert!(gloss_phrases("ocean").is_disjoint(&gloss_phrases("man, warrior, hero")));
    }

    #[test]
    fn leaves_out_references_and_keeps_meanings() {
        let w = one(
            "ābēodan^2 _to order, proclaim_: _summon, call out_: _announce_, _AO_; Æ. hǣl ā. _to wish one good luck_. [‘_abede_’]",
        );
        assert_eq!(
            w.gloss,
            "to order, proclaim; summon, call out; announce; hǣl ā. to wish one good luck"
        );
        let w = one("wyrmcynn n. _serpent-kind, sort of serpent_, Æ, AO.");
        assert_eq!(w.gloss, "serpent-kind, sort of serpent");
        let w = one("grātan sbpl. _groats_, #Lcd# 3·292^24.");
        assert_eq!((w.pos, w.gloss.as_str()), (Pos::Noun, "groats"));
        let w = one("+weald (a) n. _might, power_ (±), _B_, Æ: _‘control,’ dominion_, _Mt_ 8^9.");
        assert_eq!(w.gloss, "might, power; control, dominion");
    }

    #[test]
    fn the_prefix_sign_is_read() {
        assert_eq!(
            one("+wyrpe n. _heap_? KC 5·78^29; Mdf.").ge,
            GePrefix::Always
        );
        assert_eq!(one("±fēra m. _associate, comrade_, AO.").ge, GePrefix::Both);
    }

    #[test]
    fn cross_references_name_their_word() {
        for (text, heads, targets) in [
            ("ābærnan = onbærnan", vec!["ābærnan"], vec!["onbærnan"]),
            ("abal (#Gen# 500) = afol", vec!["abal"], vec!["afol"]),
            (
                "abbad, abbod, abbot == abbud",
                vec!["abbad", "abbod", "abbot"],
                vec!["abbud"],
            ),
            ("ǣbylg n. = ǣbylgð", vec!["ǣbylg"], vec!["ǣbylgð"]),
            (
                "ābrēac pret. 3 sg. of ābrūcan.",
                vec!["ābrēac"],
                vec!["ābrūcan"],
            ),
            ("ǣnne (AO, CP) v. ān.", vec!["ǣnne"], vec!["ān"]),
        ] {
            let article = parse_article(text).expect(text);
            assert!(article.words.is_empty(), "{text}");
            assert_eq!(article.references[0].heads, heads, "{text}");
            assert_eq!(article.references[0].targets, targets, "{text}");
        }
        assert!(parse_article("ābȳgendlic v. un-ā.").is_none());
    }

    #[test]
    fn numbered_parts_are_words_of_their_own() {
        let list =
            words("rōw I. _quiet, calm, gentle_, CP. II. f. _quietness, rest_. [_Ger._ ruhe]");
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].gender, Some(Gender::Fem));
        assert_eq!(list[1].gloss, "quietness, rest");
        let article = parse_article("ūhtlic I. _morning, matutinal_. II. = ūtlic").expect("read");
        assert_eq!((article.words.len(), article.references.len()), (1, 1));
    }

    #[test]
    fn transcriber_notes_are_not_articles() {
        let text = "x\n\nā- (unemphatic verbal prefix); I. orig. = ‘_forth_’.\n\nābære (W 274^24) = ǣbære  [[headword spelled “ǣbǣre”]]\n\n  [[The first edition\n\n  gives more.]]\n\nB\n\nbæc n. _‘back.’_\n\nCAMBRIDGE: PRINTED BY JOHN CLAY";
        let list = articles(text).expect("articles");
        assert_eq!(list.len(), 3, "{list:?}");
        assert_eq!(list[1], "ābære (W 274^24) = ǣbære");
    }
}
