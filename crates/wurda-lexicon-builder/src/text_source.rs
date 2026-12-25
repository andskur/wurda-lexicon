//! Reads a TEI edition of a text and finds the verses where word forms occur.
//!
//! Only the running words and the verse numbers are read. Annotations are not.

use std::collections::{BTreeMap, BTreeSet};

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use thiserror::Error;
use wurda_lexicon::{FormVerses, TextAttestation, VerseRef, text_form_key};

use crate::extract::TextConfig;
use crate::pack_writer::EntryInput;
use crate::report::TextReport;

/// Error while reading the edition of an attesting text.
#[derive(Debug, Error)]
pub enum TextSourceError {
    /// The file is not well-formed XML.
    #[error("invalid XML at byte {position}: {source}")]
    Xml {
        /// Byte position in the file.
        position: u64,
        /// Parser error.
        source: quick_xml::Error,
    },
    /// The file has none of the expected books.
    #[error("the text has no words in the configured books")]
    Empty,
}

/// The words of a text with the verses where they occur.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextWords {
    /// Verses of each spelling key.
    pub verses: BTreeMap<String, BTreeSet<VerseRef>>,
    /// Number of words read from the configured books.
    pub words: usize,
    /// Number of words left out because the edition marks all or part of them as added, deleted, or
    /// hard to read.
    pub marked: usize,
    /// Number of words left out because they are numerals, fragments, or several words in one.
    pub not_plain: usize,
}

/// Reads the words of the first `books` books of a TEI edition.
///
/// The edition of Project Wulfila writes `<add>` for letters that Streitberg added, `<del>` for
/// those he would delete, and `<unclear>` for those he could not read safely. A word with any of
/// them is left out.
pub fn read_tei_words(xml: &str, books: usize) -> Result<TextWords, TextSourceError> {
    let mut reader = Reader::from_str(xml);
    let mut out = TextWords::default();
    let mut book: Option<u8> = None;
    let mut chapter: Option<u16> = None;
    let mut verse: Option<u16> = None;
    let mut marks = 0usize;
    let mut numerals = 0usize;
    let mut word: Option<(String, bool)> = None;
    let wrap = |reader: &Reader<&[u8]>, source| TextSourceError::Xml {
        position: reader.error_position(),
        source,
    };
    loop {
        match reader.read_event().map_err(|e| wrap(&reader, e))? {
            Event::Start(tag) => match tag.local_name().as_ref() {
                b"div" => match attribute(&tag, "type").as_deref() {
                    Some("book") => {
                        book = number::<u8>(&tag)
                            .and_then(|n| n.checked_sub(1))
                            .filter(|n| usize::from(*n) < books);
                        chapter = None;
                        verse = None;
                    }
                    Some("chapter") => {
                        chapter = number(&tag);
                        verse = None;
                    }
                    _ => {}
                },
                b"ab" => {
                    verse = (attribute(&tag, "type").as_deref() == Some("verse"))
                        .then(|| number(&tag))
                        .flatten();
                }
                b"add" | b"del" | b"unclear" => {
                    marks += 1;
                    if let Some((_, marked)) = &mut word {
                        *marked = true;
                    }
                }
                b"num" => numerals += 1,
                b"w" => word = Some((String::new(), marks > 0)),
                _ => {}
            },
            Event::Text(text) => {
                if let Some((letters, _)) = &mut word {
                    letters.push_str(&text.decode().map_err(|e| wrap(&reader, e.into()))?);
                }
            }
            Event::End(tag) => match tag.local_name().as_ref() {
                b"add" | b"del" | b"unclear" => marks -= 1,
                b"num" => numerals -= 1,
                b"ab" => verse = None,
                b"w" => {
                    let (Some((letters, marked)), Some(book), Some(chapter), Some(verse)) =
                        (word.take(), book, chapter, verse)
                    else {
                        continue;
                    };
                    out.words += 1;
                    let key = text_form_key(letters.trim());
                    if marked {
                        out.marked += 1;
                    } else if numerals > 0
                        || key.is_empty()
                        || !key.chars().all(char::is_alphabetic)
                    {
                        out.not_plain += 1;
                    } else {
                        out.verses.entry(key).or_default().insert(VerseRef {
                            book,
                            chapter,
                            verse,
                        });
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    if out.verses.is_empty() {
        return Err(TextSourceError::Empty);
    }
    Ok(out)
}

fn attribute(tag: &BytesStart<'_>, name: &str) -> Option<String> {
    let value = tag.try_get_attribute(name).ok()??.value;
    String::from_utf8(value.into_owned()).ok()
}

fn number<T: std::str::FromStr>(tag: &BytesStart<'_>) -> Option<T> {
    attribute(tag, "n")?.parse().ok()
}

/// Keeps the spellings that a headword or form in the pack has, with the number of headwords.
pub fn attest_forms(
    entries: &[EntryInput],
    other_spellings: &[&BTreeMap<String, BTreeSet<String>>],
    words: &TextWords,
    config: &TextConfig,
) -> TextAttestation {
    let mut headwords: BTreeMap<String, u32> = BTreeMap::new();
    for entry in entries {
        let keys: BTreeSet<String> = std::iter::once(entry.lemma.as_str())
            .chain(entry.forms.iter().map(|f| f.form.as_str()))
            .chain(
                other_spellings
                    .iter()
                    .filter_map(|by_id| by_id.get(&entry.id))
                    .flatten()
                    .map(String::as_str),
            )
            .map(text_form_key)
            .filter(|key| words.verses.contains_key(key))
            .collect();
        for key in keys {
            *headwords.entry(key).or_default() += 1;
        }
    }
    TextAttestation {
        name: config.name.clone(),
        edition: config.edition.clone(),
        url: config.url.clone(),
        books: config.books.clone(),
        forms: headwords
            .into_iter()
            .map(|(key, headwords)| {
                let verses = &words.verses[&key];
                FormVerses {
                    places: u32::try_from(verses.len()).unwrap_or(u32::MAX),
                    headwords,
                    verses: verses.iter().take(config.max_verses).copied().collect(),
                    key,
                }
            })
            .collect(),
    }
}

/// Number of spellings listed in [`TextReport::unmatched`].
const UNMATCHED_LISTED: usize = 60;

/// Counts how much of the text the pack covers.
pub fn text_report(words: &TextWords, text: &TextAttestation) -> TextReport {
    let known: BTreeSet<&str> = text.forms.iter().map(|f| f.key.as_str()).collect();
    let mut unmatched: Vec<(String, usize)> = words
        .verses
        .iter()
        .filter(|(key, _)| !known.contains(key.as_str()))
        .map(|(key, verses)| (key.clone(), verses.len()))
        .collect();
    unmatched.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let unmatched_spellings = unmatched.len();
    unmatched.truncate(UNMATCHED_LISTED);
    TextReport {
        words: words.words,
        marked_words: words.marked,
        not_plain_words: words.not_plain,
        spellings: words.verses.len(),
        matched_spellings: text.forms.len(),
        one_headword: text.forms.iter().filter(|f| f.headwords == 1).count(),
        unmatched_spellings,
        unmatched,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = r#"<TEI><text><front><w>ni</w></front><body>
        <div type="book" n="1"><head>Matthaeus</head><div type="chapter" n="10">
        <ab type="verse" n="34"><app><rdg wit="CA"><w xml:id="T1">Hairu</w><pc>,</pc>
        <w>ha<pb break="no"/>bai</w> <w>si<unclear>ponjans</unclear></w>
        <add><w>was</w></add> <w>jan~ni</w> <num value="8"><w>h</w></num></rdg>
        <rdg wit="A"><w>hairu</w></rdg></app></ab>
        <ab type="verse" n="35"><w>hairu</w></ab></div></div>
        <div type="book" n="2"><div type="chapter" n="1"><ab type="verse" n="1"><w>ei</w></ab>
        </div></div></body></text></TEI>"#;

    #[test]
    fn reads_plain_words_with_their_verses() {
        let words = read_tei_words(TEXT, 1).unwrap();
        let keys: Vec<&str> = words.verses.keys().map(String::as_str).collect();
        assert_eq!(keys, ["habai", "hairu"]);
        // Two manuscripts of one verse are one place.
        assert_eq!(
            words.verses["hairu"]
                .iter()
                .map(|v| v.verse)
                .collect::<Vec<_>>(),
            [34, 35]
        );
        assert_eq!((words.words, words.marked, words.not_plain), (8, 2, 2));
    }

    #[test]
    fn a_text_without_the_books_is_an_error() {
        assert!(read_tei_words("<TEI/>", 1).is_err());
        assert!(read_tei_words("<TEI><w></TEI>", 1).is_err());
    }
}
