//! Serializable Proto-Germanic name-elements data stored in optional pack section `NAME_ELEMENTS`.

use serde::{Deserialize, Serialize};

use crate::error::PackError;
use crate::model::{Gender, ReviewStatus};

/// Review metadata attached to a name-element record or rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NameReview {
    /// Review status (`imported`, `reviewed`, or `verified`).
    pub status: ReviewStatus,
    /// Optional reviewer identifier.
    #[serde(default)]
    pub by: Option<String>,
    /// Optional ISO-8601 review date.
    #[serde(default)]
    pub date: Option<String>,
}

/// Source citation attached to a name-element record or rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum NameSource {
    /// Citation to an English Wiktionary page at a pinned dump date.
    Wiktionary {
        /// Wiktionary page title (for example `Reconstruction:Proto-Germanic/Kunimunduz`).
        page: String,
        /// Wiktionary dump date (`YYYY-MM-DD`).
        dump_date: String,
    },
    /// Reference to an inscription ID in the inscriptions corpus (no Rundata text copied).
    Inscription {
        /// Stable inscription identifier (for example `dr-12`).
        inscription: String,
    },
}

/// Evidence pointer justifying an element form or attested name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum NameEvidence {
    /// Wiktionary given-name entry ID.
    Entry {
        /// Stable lexicon entry ID.
        entry_id: String,
    },
    /// Runic inscription ID and token index.
    Inscription {
        /// Stable inscription ID.
        inscription: String,
        /// Zero-based token index in the inscription.
        token_index: u32,
    },
}

/// Alias mapping a Wiktionary etymology lemma to an active lexicon entry ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NameLemmaAlias {
    /// Unentered lemma linked in Wiktionary etymologies (for example `sigiz`).
    pub alias: String,
    /// Active target entry ID (for example `gem-pro/segaz-1`).
    pub target_entry_id: String,
    /// Active target lemma without leading asterisk (for example `segaz`).
    pub target_lemma: String,
    /// Explanatory note documenting the mapping.
    pub note: String,
    /// Source citations.
    pub sources: Vec<NameSource>,
    /// Review metadata.
    pub review: NameReview,
}

/// One attested first-element compounding form with its evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirstElementForm {
    /// Lowercase compounding stem without trailing hyphen (for example `hlewa`).
    pub form: String,
    /// Evidence items attesting this compounding form.
    pub evidence: Vec<NameEvidence>,
}

/// Curated first-element entry (prototheme).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirstNameElement {
    /// Stable lexicon entry ID.
    pub entry_id: String,
    /// Headword lemma without leading asterisk.
    pub lemma: String,
    /// Attested first-part compounding forms.
    pub forms: Vec<FirstElementForm>,
    /// Source citations.
    pub sources: Vec<NameSource>,
    /// Review metadata.
    pub review: NameReview,
}

/// Optional attested feminine ending override on a second element.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FemaleNameEnding {
    /// Lowercase ending lemma without leading hyphen.
    pub ending_form: String,
    /// Morphology inflection class ID.
    pub class: String,
    /// Grammatical gender (`Fem`).
    pub gender: Gender,
    /// Evidence items attesting this feminine ending.
    pub evidence: Vec<NameEvidence>,
    /// Source citations.
    pub sources: Vec<NameSource>,
    /// Review metadata.
    pub review: NameReview,
}

/// Curated second-element entry (deuterotheme) with its name-ending form, class, and gender.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecondNameElement {
    /// Stable lexicon entry ID of the common noun or adjective.
    pub entry_id: String,
    /// Headword lemma of the common noun or adjective without leading asterisk.
    pub lemma: String,
    /// Lowercase name-ending lemma used in dithematic names (for example `munduz`).
    pub ending_form: String,
    /// Morphology inflection class ID of the name ending (for example `noun.u.m`).
    pub class: String,
    /// Grammatical gender of the name ending.
    pub gender: Gender,
    /// Optional attested feminine ending.
    pub female_ending: Option<FemaleNameEnding>,
    /// Evidence items attesting this second element.
    pub evidence: Vec<NameEvidence>,
    /// Source citations.
    pub sources: Vec<NameSource>,
    /// Review metadata.
    pub review: NameReview,
}

/// Auto-accepted inscription attestation of a two-element personal name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttestedNameRecord {
    /// Stable inscription identifier (for example `dr-12`).
    pub inscription_id: String,
    /// Zero-based token index in the inscription.
    pub token_index: u32,
    /// Lowercase normalised form agreed between Wiktionary and the inscription corpus.
    pub agreed_form: String,
    /// Runic `gmq-pro` descendant form from Wiktionary.
    pub wiktionary_runic: String,
    /// First element entry ID.
    pub first_entry_id: String,
    /// Second element entry ID.
    pub second_entry_id: String,
    /// Optional matching Wiktionary compound given-name entry ID.
    pub wiktionary_entry_id: Option<String>,
    /// Source citations.
    pub sources: Vec<NameSource>,
    /// Review metadata.
    pub review: NameReview,
}

/// Provenance summary of a first-part guessing rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirstPartRuleMeta {
    /// Rule identifier (for example `gem.name.first.a`).
    pub id: String,
    /// Morphology class IDs covered by this rule.
    pub classes: Vec<String>,
    /// Suffix stripped from the class stem before appending `append`.
    pub strip_stem_suffix: Option<String>,
    /// Primary suffix appended to the stem.
    pub append: String,
    /// Optional suffix stripped for the variant form.
    pub variant_strip_stem_suffix: Option<String>,
    /// Optional variant suffix.
    pub variant_append: Option<String>,
    /// Whether this rule carries weak empirical evidence.
    pub weak_evidence: bool,
    /// Attested elements matching this rule.
    pub supporting_count: u32,
    /// Total attested elements evaluated.
    pub total_count: u32,
    /// Supporting element examples.
    pub supporting_names: Vec<String>,
    /// Counter-example elements.
    pub counter_examples: Vec<String>,
    /// Optional explanatory note.
    pub note: Option<String>,
    /// Source citations.
    pub sources: Vec<NameSource>,
    /// Review metadata.
    pub review: NameReview,
}

/// Provenance summary of a female ending gender-switch rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FemaleRuleMeta {
    /// Rule identifier (for example `gem.name.female.a`).
    pub id: String,
    /// Source masculine ending.
    pub source_ending: String,
    /// Source masculine class IDs.
    pub source_classes: Vec<String>,
    /// Target feminine ending.
    pub target_ending: String,
    /// Target feminine class ID.
    pub target_class: String,
    /// Optional explanatory note.
    pub note: Option<String>,
    /// Source citations.
    pub sources: Vec<NameSource>,
    /// Review metadata.
    pub review: NameReview,
}

/// Complete name-elements dataset stored in optional section `SectionKind::NameElements` (17).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NameElementsData {
    /// Schema format version (`1`).
    pub format_version: u16,
    /// Language tag (for example `gem-pro`).
    pub language: String,
    /// Wiktionary dump date (`YYYY-MM-DD`).
    pub dump_date: String,
    /// Inscriptions corpus release version referenced by attested names.
    pub inscriptions_release: String,
    /// Lemma aliases (for example `sigiz` -> `gem-pro/segaz-1`).
    pub lemma_aliases: Vec<NameLemmaAlias>,
    /// Attested first elements.
    pub first_elements: Vec<FirstNameElement>,
    /// Attested second elements.
    pub second_elements: Vec<SecondNameElement>,
    /// Auto-accepted attested two-element inscription names.
    pub attested_names: Vec<AttestedNameRecord>,
    /// First-part rule table metadata and evidence counts.
    pub first_part_rules: Vec<FirstPartRuleMeta>,
    /// Female ending rule table metadata.
    pub female_rules: Vec<FemaleRuleMeta>,
}

/// Encodes [`NameElementsData`] into the raw payload bytes of section `17` (`NAME_ELEMENTS`).
pub fn encode_name_elements_section(data: &NameElementsData) -> Result<Vec<u8>, PackError> {
    postcard::to_stdvec(data)
        .map_err(|err| PackError::Archive(format!("NAME_ELEMENTS encode failed: {err}")))
}

/// Decodes and validates [`NameElementsData`] from the raw bytes of section `17`.
pub fn decode_name_elements_section(bytes: &[u8]) -> Result<NameElementsData, PackError> {
    let (data, rem) = postcard::take_from_bytes::<NameElementsData>(bytes)
        .map_err(|err| PackError::Archive(format!("NAME_ELEMENTS decode failed: {err}")))?;
    if !rem.is_empty() {
        return Err(PackError::Archive(
            "trailing bytes in NAME_ELEMENTS section".to_owned(),
        ));
    }
    if data.format_version != 1 {
        return Err(PackError::Archive(format!(
            "unsupported NAME_ELEMENTS format_version {}",
            data.format_version
        )));
    }
    if data.language.is_empty() {
        return Err(PackError::Archive(
            "NAME_ELEMENTS language must not be empty".to_owned(),
        ));
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_data() -> NameElementsData {
        NameElementsData {
            format_version: 1,
            language: "gem-pro".to_owned(),
            dump_date: "2026-10-01".to_owned(),
            inscriptions_release: "2026.12.20-1".to_owned(),
            lemma_aliases: vec![NameLemmaAlias {
                alias: "sigiz".to_owned(),
                target_entry_id: "gem-pro/segaz-1".to_owned(),
                target_lemma: "segaz".to_owned(),
                note: "alias note".to_owned(),
                sources: vec![NameSource::Wiktionary {
                    page: "Reconstruction:Proto-Germanic/Sigimunduz".to_owned(),
                    dump_date: "2026-10-01".to_owned(),
                }],
                review: NameReview {
                    status: ReviewStatus::Imported,
                    by: None,
                    date: None,
                },
            }],
            first_elements: vec![FirstNameElement {
                entry_id: "gem-pro/hlewaz-1".to_owned(),
                lemma: "hlewaz".to_owned(),
                forms: vec![FirstElementForm {
                    form: "hlewa".to_owned(),
                    evidence: vec![NameEvidence::Inscription {
                        inscription: "dr-12".to_owned(),
                        token_index: 1,
                    }],
                }],
                sources: vec![NameSource::Inscription {
                    inscription: "dr-12".to_owned(),
                }],
                review: NameReview {
                    status: ReviewStatus::Imported,
                    by: None,
                    date: None,
                },
            }],
            second_elements: vec![SecondNameElement {
                entry_id: "gem-pro/gastiz-1".to_owned(),
                lemma: "gastiz".to_owned(),
                ending_form: "gastiz".to_owned(),
                class: "noun.i.m".to_owned(),
                gender: Gender::Masc,
                female_ending: None,
                evidence: vec![NameEvidence::Entry {
                    entry_id: "gem-pro/harjagastiz-1".to_owned(),
                }],
                sources: vec![NameSource::Wiktionary {
                    page: "Reconstruction:Proto-Germanic/Harjagastiz".to_owned(),
                    dump_date: "2026-10-01".to_owned(),
                }],
                review: NameReview {
                    status: ReviewStatus::Imported,
                    by: None,
                    date: None,
                },
            }],
            attested_names: vec![AttestedNameRecord {
                inscription_id: "dr-12".to_owned(),
                token_index: 1,
                agreed_form: "hlewagastiz".to_owned(),
                wiktionary_runic: "ᚺᛚᛖᚹᚨᚷᚨᛊᛏᛁᛉ".to_owned(),
                first_entry_id: "gem-pro/hlewaz-1".to_owned(),
                second_entry_id: "gem-pro/gastiz-1".to_owned(),
                wiktionary_entry_id: None,
                sources: vec![NameSource::Inscription {
                    inscription: "dr-12".to_owned(),
                }],
                review: NameReview {
                    status: ReviewStatus::Imported,
                    by: None,
                    date: None,
                },
            }],
            first_part_rules: vec![],
            female_rules: vec![],
        }
    }

    #[test]
    fn name_elements_round_trip() {
        let data = sample_data();
        let encoded = encode_name_elements_section(&data).expect("encode");
        let decoded = decode_name_elements_section(&encoded).expect("decode");
        assert_eq!(decoded, data);
    }

    #[test]
    fn name_elements_rejects_trailing_bytes() {
        let data = sample_data();
        let mut encoded = encode_name_elements_section(&data).expect("encode");
        encoded.push(0);
        assert!(decode_name_elements_section(&encoded).is_err());
    }

    #[test]
    fn name_elements_rejects_bad_version_and_empty_language() {
        let mut bad_ver = sample_data();
        bad_ver.format_version = 2;
        let encoded = encode_name_elements_section(&bad_ver).expect("encode");
        assert!(decode_name_elements_section(&encoded).is_err());

        let mut empty_lang = sample_data();
        empty_lang.language.clear();
        let encoded = encode_name_elements_section(&empty_lang).expect("encode");
        assert!(decode_name_elements_section(&encoded).is_err());
    }
}
