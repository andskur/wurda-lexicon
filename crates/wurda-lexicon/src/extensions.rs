//! Optional format 2.3 extension sections: `ENTRY_META` (19) and `CROSS_LINKS` (20).

use serde::{Deserialize, Serialize};

use crate::error::PackError;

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

/// Encodes [`EntryMetaSection`] into raw bytes for `SectionKind::EntryMeta` (19).
pub fn encode_entry_meta_section(section: &EntryMetaSection) -> Result<Vec<u8>, PackError> {
    postcard::to_stdvec(section)
        .map_err(|err| PackError::Archive(format!("failed to encode ENTRY_META: {err}")))
}

/// Decodes and validates [`EntryMetaSection`] from raw bytes of section `19`.
pub fn decode_entry_meta_section(
    bytes: &[u8],
    entry_count: u32,
) -> Result<EntryMetaSection, PackError> {
    let (section, rem) = postcard::take_from_bytes::<EntryMetaSection>(bytes)
        .map_err(|err| PackError::Archive(format!("invalid ENTRY_META section: {err}")))?;
    if !rem.is_empty() {
        return Err(PackError::Archive(
            "trailing bytes in ENTRY_META section".to_owned(),
        ));
    }
    let mut prev: Option<u32> = None;
    for rec in &section.records {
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
    }
    Ok(section)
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
        assert_eq!(decode_entry_meta_section(&bytes, 2).expect("decode"), sec);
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
