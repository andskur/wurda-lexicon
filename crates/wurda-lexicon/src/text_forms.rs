//! Optional format 2.4 extension section `TEXT_FORMS` (22): word forms with their places in texts.
//!
//! A pack built from the word list of a text edition records, for each entry, which forms stand in
//! which text and where. Section 21 holds `RUNIC_SPELLINGS`.

use serde::{Deserialize, Serialize};

use crate::error::PackError;

/// One text or manuscript that forms are cited from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextSource {
    /// Stable short identifier inside the pack (for example `"guta-lag"`).
    pub id: String,
    /// Short display name (for example `"Guta lag"`).
    pub name: String,
    /// Longer description naming the manuscript or edition.
    pub description: String,
    /// Key of the edition in the pack's source list whose page and line the places use.
    pub work: String,
}

/// One form as it stands in one text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextFormRow {
    /// Zero-based index of the form row in the entry's `FORMS` record.
    pub form_row: u32,
    /// Zero-based index into [`TextFormsSection::texts`].
    pub text: u16,
    /// Places as `page:line` of the edition, in the order of the edition. Empty when the edition
    /// gives only a number of occurrences.
    pub places: Vec<String>,
    /// Number of occurrences the edition gives for this form in this text.
    pub count: u32,
    /// Optional plain-English remark (for example a correction made by the edition).
    pub note: Option<String>,
}

/// Text evidence for one entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextFormsRecord {
    /// Zero-based entry index in `ENTRIES`.
    pub entry_idx: u32,
    /// `false` when the headword itself does not stand in a text and was set by the edition.
    pub headword_attested: bool,
    /// `true` when the edition marks the headword as uncertain.
    pub uncertain: bool,
    /// Headword as printed, when it differs from the lemma.
    pub printed: Option<String>,
    /// Further headwords printed beside the first one.
    pub other_headwords: Vec<String>,
    /// Grammar note as printed in the edition.
    pub grammar: Option<String>,
    /// Lemma respelled for the rune rules of the related language, or `None` when no sourced rule
    /// covers all of its sounds.
    pub runic_text: Option<String>,
    /// Entries under which the edition lists the places of this word, for words without rows.
    pub places_under: Vec<String>,
    /// Forms with their places.
    pub rows: Vec<TextFormRow>,
}

/// Optional section `22` (`TEXT_FORMS`), records sorted strictly by `entry_idx`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextFormsSection {
    /// Language whose rune rules `runic_text` follows and whose entries the words belong beside.
    pub related_language: String,
    /// Display name of the words' own language (for example `"Old Gutnish"`).
    pub language_name: String,
    /// Heading for the words beside an entry of the related language (for example
    /// `"On Gotland"`).
    pub place_label: String,
    /// Beginnings of the inscription numbers that belong to the same place (for example `"G "`).
    pub inscription_prefixes: Vec<String>,
    /// Texts cited by the records.
    pub texts: Vec<TextSource>,
    /// Records sorted by strictly increasing `entry_idx`.
    pub records: Vec<TextFormsRecord>,
}

impl TextFormsSection {
    /// Checks that every form row index of one entry points into its `FORMS` record.
    pub(crate) fn check_form_rows(
        &self,
        entry_idx: u32,
        form_count: usize,
    ) -> Result<(), PackError> {
        let Ok(at) = self
            .records
            .binary_search_by_key(&entry_idx, |rec| rec.entry_idx)
        else {
            return Ok(());
        };
        match self.records[at]
            .rows
            .iter()
            .find(|row| row.form_row as usize >= form_count)
        {
            Some(row) => Err(PackError::Bounds(format!(
                "TEXT_FORMS form_row {} of entry {entry_idx} out of bounds (count={form_count})",
                row.form_row
            ))),
            None => Ok(()),
        }
    }
}

/// Encodes [`TextFormsSection`] into raw bytes for `SectionKind::TextForms` (22).
pub fn encode_text_forms_section(section: &TextFormsSection) -> Result<Vec<u8>, PackError> {
    postcard::to_stdvec(section)
        .map_err(|err| PackError::Archive(format!("failed to encode TEXT_FORMS: {err}")))
}

/// Decodes and validates [`TextFormsSection`] from raw bytes of section `22`.
pub fn decode_text_forms_section(
    bytes: &[u8],
    entry_count: u32,
) -> Result<TextFormsSection, PackError> {
    let (section, rem) = postcard::take_from_bytes::<TextFormsSection>(bytes)
        .map_err(|err| PackError::Archive(format!("invalid TEXT_FORMS section: {err}")))?;
    if !rem.is_empty() {
        return Err(PackError::Archive(
            "trailing bytes in TEXT_FORMS section".to_owned(),
        ));
    }
    let mut prev: Option<u32> = None;
    for rec in &section.records {
        if rec.entry_idx >= entry_count {
            return Err(PackError::Bounds(format!(
                "TEXT_FORMS entry_idx {} out of bounds (count={entry_count})",
                rec.entry_idx
            )));
        }
        if prev.is_some_and(|p| rec.entry_idx <= p) {
            return Err(PackError::Archive(
                "TEXT_FORMS records must be sorted strictly by entry_idx".to_owned(),
            ));
        }
        prev = Some(rec.entry_idx);
        for row in &rec.rows {
            if usize::from(row.text) >= section.texts.len() {
                return Err(PackError::Bounds(format!(
                    "TEXT_FORMS text index {} out of bounds (count={})",
                    row.text,
                    section.texts.len()
                )));
            }
        }
    }
    Ok(section)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> TextFormsSection {
        TextFormsSection {
            related_language: "non".to_owned(),
            language_name: "Old Gutnish".to_owned(),
            place_label: "On Gotland".to_owned(),
            inscription_prefixes: vec!["G ".to_owned()],
            texts: vec![TextSource {
                id: "guta-lag".to_owned(),
                name: "Guta lag".to_owned(),
                description: "main text".to_owned(),
                work: "pipping-1905".to_owned(),
            }],
            records: vec![TextFormsRecord {
                entry_idx: 1,
                headword_attested: true,
                uncertain: false,
                printed: None,
                other_headwords: Vec::new(),
                grammar: Some("n.".to_owned()),
                runic_text: None,
                places_under: Vec::new(),
                rows: vec![TextFormRow {
                    form_row: 0,
                    text: 0,
                    places: vec!["26:9".to_owned(), "26:11".to_owned()],
                    count: 2,
                    note: None,
                }],
            }],
        }
    }

    #[test]
    fn text_forms_roundtrip_and_bounds() {
        let sec = sample();
        let bytes = encode_text_forms_section(&sec).expect("encode");
        assert_eq!(decode_text_forms_section(&bytes, 2).expect("decode"), sec);
        assert!(decode_text_forms_section(&bytes, 1).is_err());

        let mut bad_text = sec.clone();
        bad_text.records[0].rows[0].text = 1;
        let bytes = encode_text_forms_section(&bad_text).expect("encode");
        assert!(decode_text_forms_section(&bytes, 2).is_err());

        let mut unsorted = sec;
        let again = unsorted.records[0].clone();
        unsorted.records.push(again);
        let bytes = encode_text_forms_section(&unsorted).expect("encode");
        assert!(decode_text_forms_section(&bytes, 2).is_err());
    }
    #[test]
    fn form_rows_must_point_into_the_forms_of_the_entry() {
        let sec = sample();
        assert!(sec.check_form_rows(1, 1).is_ok());
        assert!(sec.check_form_rows(1, 0).is_err());
        assert!(
            sec.check_form_rows(0, 0).is_ok(),
            "an entry without text forms"
        );
    }
}
