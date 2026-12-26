//! Source-cited resolution rules for non-Wiktionary-lead or ambiguous dictionary diagnostics.
//!
//! Every rule in a `resolutions_file` must name a `source_work` present in `sources/works.yaml`,
//! a non-empty `locator`, and a non-empty `reason`. Rules never set human review fields
//! (`reviewed_by` / `ReviewStatus::Reviewed`); all mutated facts remain `ReviewStatus::Imported`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use wurda_lexicon::{Gender, ReviewStatus};

use crate::curated::WorksFile;
use crate::pack_writer::{DescendantInput, EntryInput, FactInput, ReviewInput, SourceInput};

/// Maximum permitted byte size for a resolutions TOML file (1 MiB).
pub const MAX_RESOLUTIONS_BYTES: usize = 1024 * 1024;

/// Errors returned while loading, validating, or applying a resolutions TOML file.
#[derive(Debug, Error)]
pub enum ResolutionError {
    /// Filesystem read error.
    #[error("failed to read resolutions file: {0}")]
    Io(#[from] std::io::Error),
    /// TOML parse error.
    #[error("invalid resolutions TOML: {0}")]
    Toml(#[from] toml::de::Error),
    /// File exceeded [`MAX_RESOLUTIONS_BYTES`].
    #[error("resolutions file exceeds maximum size of {MAX_RESOLUTIONS_BYTES} bytes")]
    FileTooLarge,
    /// Schema, provenance, target, or matching validation failure.
    #[error("invalid resolution rule: {0}")]
    Invalid(String),
}

/// Top-level schema for `config/<lang>-resolutions.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ResolutionsFile {
    /// Explicit gender assignments backed by a cited dictionary work.
    #[serde(default)]
    pub gender: Vec<GenderResolution>,
    /// Class clearing rules for mismatched Wiktionary inflection templates.
    #[serde(default)]
    pub clear_class: Vec<ClearClassResolution>,
    /// Single wrong cells of a Wiktionary table that are left out.
    #[serde(default)]
    pub drop_form: Vec<DropFormResolution>,
    /// Entries omitted from the compiled pack while keeping their ID reserved.
    #[serde(default)]
    pub omit_entry: Vec<OmitEntryResolution>,
    /// Runic spelling overrides or skips for non-standard or parenthesized headwords.
    #[serde(default)]
    pub runic_spelling: Vec<RunicSpellingResolution>,
    /// Deterministic resolution or omission of ambiguous etymology/descendant links.
    #[serde(default)]
    pub link_resolution: Vec<LinkResolution>,
}

/// Sets an entry's gender from a cited work (`ReviewStatus::Imported`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GenderResolution {
    /// Target entry ID (`<lang>/<slug>-<n>`).
    pub entry_id: String,
    /// Resolved grammatical gender (`Masc`, `Fem`, or `Neut`).
    pub gender: Gender,
    /// Work catalog key in `sources/works.yaml`.
    pub source_work: String,
    /// Non-empty source locator.
    pub locator: String,
    /// Non-empty explanation.
    pub reason: String,
}

/// Clears a mismatched Wiktionary class (and optionally drops erroneous Wiktionary forms).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClearClassResolution {
    /// Target entry ID (`<lang>/<slug>-<n>`).
    pub entry_id: String,
    /// When `true`, also removes stored Wiktionary forms generated from the wrong template.
    #[serde(default)]
    pub drop_wiktionary_forms: bool,
    /// Work catalog key in `sources/works.yaml`.
    pub source_work: String,
    /// Non-empty source locator.
    pub locator: String,
    /// Non-empty explanation.
    pub reason: String,
}

/// Leaves out one wrong cell of a Wiktionary table. Morphology can then fill the slot.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DropFormResolution {
    /// Target entry ID (`<lang>/<slug>-<n>`).
    pub entry_id: String,
    /// The form as Wiktionary has it. Every cell of the table with this form is left out.
    pub form: String,
    /// Work catalog key in `sources/works.yaml`.
    pub source_work: String,
    /// Non-empty source locator.
    pub locator: String,
    /// Non-empty explanation.
    pub reason: String,
}

/// Omits an entry from the built pack while keeping its ID permanently reserved in the ID map.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OmitEntryResolution {
    /// Target entry ID (`<lang>/<slug>-<n>`).
    pub entry_id: String,
    /// Work catalog key in `sources/works.yaml`.
    pub source_work: String,
    /// Non-empty source locator.
    pub locator: String,
    /// Non-empty explanation.
    pub reason: String,
}

/// Action for a [`RunicSpellingResolution`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunicSpellingAction {
    /// Override the spelling input text sent to Alphabet (stored lemma is unchanged).
    Override,
    /// Skip generating rune keys for this entry.
    Skip,
}

/// Overrides or skips Younger Futhark / Elder Futhark spelling for a specific entry.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunicSpellingResolution {
    /// Target entry ID (`<lang>/<slug>-<n>`).
    pub entry_id: String,
    /// Whether to override the spelling input or skip rune generation.
    pub action: RunicSpellingAction,
    /// Replacement spelling text (required iff `action == override`).
    #[serde(default)]
    pub text: Option<String>,
    /// Work catalog key in `sources/works.yaml`.
    pub source_work: String,
    /// Non-empty source locator.
    pub locator: String,
    /// Non-empty explanation.
    pub reason: String,
}

/// Link container kind for a [`LinkResolution`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    /// An entry inside `entry.etymology.links`.
    Etymology,
    /// A node inside `entry.etymology.descendants` (searched recursively).
    Descendant,
}

/// Action for a [`LinkResolution`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkAction {
    /// Set `target_id` on the matched link.
    Resolve,
    /// Remove the matched link from the entry.
    Omit,
}

/// Resolves or omits an ambiguous same-language etymology or descendant link.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LinkResolution {
    /// Owner entry ID (`<lang>/<slug>-<n>`).
    pub entry_id: String,
    /// Whether the link is an etymology link or a descendant node.
    pub kind: LinkKind,
    /// Exact link `term` to match.
    pub term: String,
    /// Optional substring filter matched case-insensitively against link `gloss` (etymology only).
    #[serde(default)]
    pub gloss_contains: Option<String>,
    /// Whether to resolve to `target_id` or omit the link.
    pub action: LinkAction,
    /// Target entry ID (required iff `action == resolve`).
    #[serde(default)]
    pub target_id: Option<String>,
    /// Work catalog key in `sources/works.yaml`.
    pub source_work: String,
    /// Non-empty source locator.
    pub locator: String,
    /// Non-empty explanation.
    pub reason: String,
}

/// Per-entry spelling plans produced from [`ResolutionsFile::runic_spelling`].
#[derive(Debug, Clone, Default)]
pub struct RunicSpellingOverrides {
    /// Entry IDs whose rune-key generation should be skipped.
    pub skip_ids: BTreeSet<String>,
    /// Entry IDs whose lemma spelling input is overridden (without altering stored lemma).
    pub text_overrides: BTreeMap<String, String>,
}

/// Summary of applied resolution rules.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppliedResolutions {
    /// Entry IDs omitted from the built pack.
    pub omitted_ids: BTreeSet<String>,
    /// Entry IDs whose mismatched Wiktionary forms should be dropped.
    pub drop_wiktionary_form_ids: BTreeSet<String>,
    /// Counts of rules applied per kind.
    pub counts: BTreeMap<String, usize>,
}

impl ResolutionsFile {
    /// Reads and validates a resolutions TOML file from disk.
    pub fn from_path(path: &Path, works: &WorksFile) -> Result<Self, ResolutionError> {
        let meta = fs::metadata(path)?;
        if meta.len() as usize > MAX_RESOLUTIONS_BYTES {
            return Err(ResolutionError::FileTooLarge);
        }
        let raw = fs::read_to_string(path)?;
        Self::from_toml_str(&raw, works)
    }

    /// Parses and validates a resolutions TOML string.
    pub fn from_toml_str(input: &str, works: &WorksFile) -> Result<Self, ResolutionError> {
        let file: Self = toml::from_str(input)?;
        file.validate(works)?;
        Ok(file)
    }

    /// Validates provenance fields and action-specific invariants without applying rules.
    pub fn validate(&self, works: &WorksFile) -> Result<(), ResolutionError> {
        let check_meta = |ctx: &str,
                          entry_id: &str,
                          source_work: &str,
                          locator: &str,
                          reason: &str|
         -> Result<(), ResolutionError> {
            if entry_id.trim().is_empty() {
                return Err(ResolutionError::Invalid(format!("{ctx}: empty entry_id")));
            }
            if source_work.trim().is_empty() {
                return Err(ResolutionError::Invalid(format!(
                    "{ctx} ({entry_id}): empty source_work"
                )));
            }
            if !works.works.contains_key(source_work) {
                return Err(ResolutionError::Invalid(format!(
                    "{ctx} ({entry_id}): unknown source_work '{source_work}' (not in sources/works.yaml)"
                )));
            }
            if locator.trim().is_empty() {
                return Err(ResolutionError::Invalid(format!(
                    "{ctx} ({entry_id}): empty locator"
                )));
            }
            if reason.trim().is_empty() {
                return Err(ResolutionError::Invalid(format!(
                    "{ctx} ({entry_id}): empty reason"
                )));
            }
            Ok(())
        };

        for r in &self.gender {
            check_meta("gender", &r.entry_id, &r.source_work, &r.locator, &r.reason)?;
        }
        for r in &self.clear_class {
            check_meta(
                "clear_class",
                &r.entry_id,
                &r.source_work,
                &r.locator,
                &r.reason,
            )?;
        }
        for r in &self.drop_form {
            check_meta(
                "drop_form",
                &r.entry_id,
                &r.source_work,
                &r.locator,
                &r.reason,
            )?;
        }
        for r in &self.omit_entry {
            check_meta(
                "omit_entry",
                &r.entry_id,
                &r.source_work,
                &r.locator,
                &r.reason,
            )?;
        }
        for r in &self.runic_spelling {
            check_meta(
                "runic_spelling",
                &r.entry_id,
                &r.source_work,
                &r.locator,
                &r.reason,
            )?;
            match (r.action, r.text.as_deref().map(str::trim)) {
                (RunicSpellingAction::Override, Some(t)) if !t.is_empty() => {}
                (RunicSpellingAction::Override, _) => {
                    return Err(ResolutionError::Invalid(format!(
                        "runic_spelling ({}): action 'override' requires non-empty text",
                        r.entry_id
                    )));
                }
                (RunicSpellingAction::Skip, None) => {}
                (RunicSpellingAction::Skip, Some(_)) => {
                    return Err(ResolutionError::Invalid(format!(
                        "runic_spelling ({}): action 'skip' must not specify text",
                        r.entry_id
                    )));
                }
            }
        }
        for r in &self.link_resolution {
            check_meta(
                "link_resolution",
                &r.entry_id,
                &r.source_work,
                &r.locator,
                &r.reason,
            )?;
            if r.term.trim().is_empty() {
                return Err(ResolutionError::Invalid(format!(
                    "link_resolution ({}): empty term",
                    r.entry_id
                )));
            }
            if r.kind == LinkKind::Descendant && r.gloss_contains.is_some() {
                return Err(ResolutionError::Invalid(format!(
                    "link_resolution ({}): gloss_contains is only supported for kind 'etymology'",
                    r.entry_id
                )));
            }
            match (r.action, r.target_id.as_deref().map(str::trim)) {
                (LinkAction::Resolve, Some(t)) if !t.is_empty() => {}
                (LinkAction::Resolve, _) => {
                    return Err(ResolutionError::Invalid(format!(
                        "link_resolution ({}): action 'resolve' requires non-empty target_id",
                        r.entry_id
                    )));
                }
                (LinkAction::Omit, None) => {}
                (LinkAction::Omit, Some(_)) => {
                    return Err(ResolutionError::Invalid(format!(
                        "link_resolution ({}): action 'omit' must not specify target_id",
                        r.entry_id
                    )));
                }
            }
        }

        Ok(())
    }

    /// Applies `omit_entry`, `gender`, `clear_class` and `drop_form` rules before morphology generation.
    /// Fails if any rule does not match an existing entry.
    pub fn apply_pre_morphology(
        &self,
        entries: &mut Vec<EntryInput>,
        active_ids: &mut BTreeSet<String>,
    ) -> Result<AppliedResolutions, ResolutionError> {
        let mut applied = AppliedResolutions::default();

        for r in &self.omit_entry {
            let before = entries.len();
            entries.retain(|e| e.id != r.entry_id);
            if entries.len() == before {
                return Err(ResolutionError::Invalid(format!(
                    "omit_entry rule did not match any entry: '{}'",
                    r.entry_id
                )));
            }
            active_ids.remove(&r.entry_id);
            applied.omitted_ids.insert(r.entry_id.clone());
            *applied.counts.entry("omit_entry".to_owned()).or_insert(0) += 1;
        }

        let mut idx_by_id: BTreeMap<String, usize> = BTreeMap::new();
        for (idx, e) in entries.iter().enumerate() {
            idx_by_id.insert(e.id.clone(), idx);
        }

        for r in &self.gender {
            let Some(&idx) = idx_by_id.get(&r.entry_id) else {
                return Err(ResolutionError::Invalid(format!(
                    "gender rule did not match any entry: '{}'",
                    r.entry_id
                )));
            };
            entries[idx].gender = Some(FactInput {
                value: r.gender,
                source: SourceInput::Work {
                    work: r.source_work.clone(),
                    locator: r.locator.clone(),
                },
                review: ReviewInput {
                    status: ReviewStatus::Imported,
                    by: None,
                    date: None,
                },
            });
            *applied.counts.entry("gender".to_owned()).or_insert(0) += 1;
        }

        for r in &self.clear_class {
            let Some(&idx) = idx_by_id.get(&r.entry_id) else {
                return Err(ResolutionError::Invalid(format!(
                    "clear_class rule did not match any entry: '{}'",
                    r.entry_id
                )));
            };
            entries[idx].class = None;
            entries[idx].stems = None;
            if r.drop_wiktionary_forms {
                entries[idx].wiktionary_forms.clear();
                entries[idx].forms.clear();
                applied.drop_wiktionary_form_ids.insert(r.entry_id.clone());
            }
            *applied.counts.entry("clear_class".to_owned()).or_insert(0) += 1;
        }

        for r in &self.drop_form {
            let forms = idx_by_id
                .get(&r.entry_id)
                .map(|&idx| &mut entries[idx].wiktionary_forms);
            let Some(forms) = forms.filter(|f| f.iter().any(|row| row.form == r.form)) else {
                return Err(ResolutionError::Invalid(format!(
                    "drop_form rule did not match any form: '{}' {}",
                    r.entry_id, r.form
                )));
            };
            forms.retain(|row| row.form != r.form);
            *applied.counts.entry("drop_form".to_owned()).or_insert(0) += 1;
        }

        Ok(applied)
    }

    /// Builds per-entry runic spelling overrides/skips, failing if any rule targets an unknown ID.
    pub fn build_runic_spelling_overrides(
        &self,
        entries: &[EntryInput],
    ) -> Result<RunicSpellingOverrides, ResolutionError> {
        let entry_ids: BTreeSet<&str> = entries.iter().map(|e| e.id.as_str()).collect();
        let mut out = RunicSpellingOverrides::default();
        for r in &self.runic_spelling {
            if !entry_ids.contains(r.entry_id.as_str()) {
                return Err(ResolutionError::Invalid(format!(
                    "runic_spelling rule did not match any entry: '{}'",
                    r.entry_id
                )));
            }
            match r.action {
                RunicSpellingAction::Skip => {
                    out.skip_ids.insert(r.entry_id.clone());
                }
                RunicSpellingAction::Override => {
                    let text = r.text.as_deref().unwrap_or("").trim().to_owned();
                    out.text_overrides.insert(r.entry_id.clone(), text);
                }
            }
        }
        Ok(out)
    }

    /// Applies `link_resolution` rules before target validation.
    /// Fails if any rule fails to match or cites an invalid `target_id`.
    pub fn apply_link_resolutions(
        &self,
        entries: &mut [EntryInput],
        active_ids: &BTreeSet<String>,
        cross_target_ids: &BTreeSet<String>,
        redirect_ids: &BTreeSet<String>,
    ) -> Result<usize, ResolutionError> {
        let mut idx_by_id: BTreeMap<String, usize> = BTreeMap::new();
        for (idx, e) in entries.iter().enumerate() {
            idx_by_id.insert(e.id.clone(), idx);
        }

        let mut applied_count = 0usize;
        for r in self.link_resolution.iter().filter(|r| !r.is_cross_pack()) {
            let Some(&idx) = idx_by_id.get(&r.entry_id) else {
                return Err(ResolutionError::Invalid(format!(
                    "link_resolution rule did not match owner entry: '{}'",
                    r.entry_id
                )));
            };
            if let Some(target_id) = r.target_id.as_deref()
                && !active_ids.contains(target_id)
                && !cross_target_ids.contains(target_id)
                && !redirect_ids.contains(target_id)
            {
                return Err(ResolutionError::Invalid(format!(
                    "link_resolution ({}): target_id '{target_id}' does not exist in active/cross/redirect IDs",
                    r.entry_id
                )));
            }

            let entry = &mut entries[idx];
            let entry_lang = entry.lang.clone();
            let matched = match r.kind {
                LinkKind::Etymology => apply_etymology_link_rule(entry, &entry_lang, r),
                LinkKind::Descendant => {
                    apply_descendant_link_rule(&mut entry.etymology.descendants, &entry_lang, r)
                }
            };
            if matched == 0 {
                return Err(ResolutionError::Invalid(format!(
                    "link_resolution rule did not match any {:?} link for '{}' term '{}' (gloss_contains={:?})",
                    r.kind, r.entry_id, r.term, r.gloss_contains
                )));
            }
            applied_count += matched;
        }
        Ok(applied_count)
    }

    /// Sets the targets of `link_resolution` rules that lead to an entry of another language.
    /// Runs before the links to the related pack are resolved, which checks that the targets exist.
    pub fn apply_cross_pack_links(
        &self,
        entries: &mut [EntryInput],
    ) -> Result<usize, ResolutionError> {
        let mut applied_count = 0usize;
        for r in self.link_resolution.iter().filter(|r| r.is_cross_pack()) {
            let target_lang = r.target_id.as_deref().map_or("", id_lang);
            let matched = entries
                .iter_mut()
                .find(|e| e.id == r.entry_id)
                .map_or(0, |entry| apply_etymology_link_rule(entry, target_lang, r));
            if matched == 0 {
                return Err(ResolutionError::Invalid(format!(
                    "link_resolution rule did not match any link for '{}' term '{}'",
                    r.entry_id, r.term
                )));
            }
            applied_count += matched;
        }
        Ok(applied_count)
    }
}

/// Language code of an entry ID (`<lang>/<slug>-<n>`).
fn id_lang(id: &str) -> &str {
    id.split_once('/').map_or("", |(lang, _)| lang)
}

impl LinkResolution {
    fn is_cross_pack(&self) -> bool {
        self.kind == LinkKind::Etymology
            && self
                .target_id
                .as_deref()
                .is_some_and(|target| id_lang(target) != id_lang(&self.entry_id))
    }
}

fn apply_etymology_link_rule(
    entry: &mut EntryInput,
    target_lang: &str,
    r: &LinkResolution,
) -> usize {
    let gloss_filter = r
        .gloss_contains
        .as_deref()
        .map(|g| g.trim().to_ascii_lowercase());
    let mut matched = 0usize;
    let mut kept = Vec::with_capacity(entry.etymology.links.len());
    for mut link in std::mem::take(&mut entry.etymology.links) {
        let lang_ok = link.lang == target_lang;
        let term_ok = link.term.as_deref() == Some(r.term.as_str());
        let gloss_ok = match &gloss_filter {
            None => true,
            Some(pat) => link
                .gloss
                .as_deref()
                .is_some_and(|g| g.to_ascii_lowercase().contains(pat)),
        };
        if lang_ok && term_ok && gloss_ok && link.target_id.is_none() {
            matched += 1;
            match r.action {
                LinkAction::Resolve => {
                    link.target_id = r.target_id.clone();
                    kept.push(link);
                }
                LinkAction::Omit => {}
            }
        } else {
            kept.push(link);
        }
    }
    entry.etymology.links = kept;
    matched
}

fn apply_descendant_link_rule(
    nodes: &mut Vec<DescendantInput>,
    entry_lang: &str,
    r: &LinkResolution,
) -> usize {
    let mut matched = 0usize;
    let mut kept = Vec::with_capacity(nodes.len());
    for mut node in std::mem::take(nodes) {
        let child_hits = apply_descendant_link_rule(&mut node.children, entry_lang, r);
        matched += child_hits;
        if node.lang == entry_lang && node.term == r.term && node.target_id.is_none() {
            matched += 1;
            match r.action {
                LinkAction::Resolve => {
                    node.target_id = r.target_id.clone();
                    kept.push(node);
                }
                LinkAction::Omit => {}
            }
        } else {
            kept.push(node);
        }
    }
    *nodes = kept;
    matched
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curated::WorkEntry;

    fn sample_works() -> WorksFile {
        let mut works = BTreeMap::new();
        works.insert(
            "zoega-1910".to_owned(),
            WorkEntry {
                author: "Geir T. Zoega".to_owned(),
                title: "A Concise Dictionary of Old Icelandic".to_owned(),
                year: 1910,
                publisher: "Clarendon Press".to_owned(),
                kind: "dictionary".to_owned(),
                url: None,
            },
        );
        WorksFile { works }
    }

    #[test]
    fn rejects_reviewed_by_and_unknown_source_work() {
        let works = sample_works();
        let with_reviewer = r#"
[[gender]]
entry_id = "non/arfkaup-1"
gender = "Neut"
source_work = "zoega-1910"
locator = "s.v. arfkaup"
reason = "test"
reviewed_by = "agent"
"#;
        assert!(ResolutionsFile::from_toml_str(with_reviewer, &works).is_err());

        let unknown_work = r#"
[[gender]]
entry_id = "non/arfkaup-1"
gender = "Neut"
source_work = "missing-work"
locator = "s.v. arfkaup"
reason = "test"
"#;
        assert!(ResolutionsFile::from_toml_str(unknown_work, &works).is_err());
    }

    #[test]
    fn drop_form_must_match_a_form() {
        let raw = r#"
[[drop_form]]
entry_id = "non/none-1"
form = "none"
source_work = "zoega-1910"
locator = "s.v. none"
reason = "test"
"#;
        let res = ResolutionsFile::from_toml_str(raw, &sample_works()).expect("valid");
        let err = res
            .apply_pre_morphology(&mut Vec::new(), &mut BTreeSet::new())
            .expect_err("no such form");
        assert!(err.to_string().contains("drop_form"));
    }

    #[test]
    fn applies_all_resolution_kinds_as_imported() {
        let works = sample_works();
        let raw = r#"
[[gender]]
entry_id = "non/arfkaup-1"
gender = "Neut"
source_work = "zoega-1910"
locator = "s.v. arfkaup"
reason = "neuter in Zoega"

[[clear_class]]
entry_id = "non/slagr-1"
drop_wiktionary_forms = true
source_work = "zoega-1910"
locator = "s.v. slagr"
reason = "wrong neuter table"

[[omit_entry]]
entry_id = "non/oos-1"
source_work = "zoega-1910"
locator = "s.v. oos"
reason = "corrupt entry"

[[runic_spelling]]
entry_id = "non/goer-v-a-1"
action = "override"
text = "gøra"
source_work = "zoega-1910"
locator = "s.v. gør(v)a"
reason = "strip parentheses"

[[runic_spelling]]
entry_id = "non/ec-1"
action = "skip"
source_work = "zoega-1910"
locator = "s.v. ec"
reason = "variant spelling"
"#;
        let res = ResolutionsFile::from_toml_str(raw, &works).expect("valid resolutions");
        let make = |id: &str| EntryInput {
            id: id.to_owned(),
            lang: "non".to_owned(),
            lemma: id.to_owned(),
            pos: wurda_lexicon::Pos::Noun,
            affix: None,
            gender: None,
            class: Some(FactInput {
                value: "noun.a.n".to_owned(),
                source: SourceInput::Work {
                    work: "zoega-1910".to_owned(),
                    locator: "1910".to_owned(),
                },
                review: ReviewInput {
                    status: ReviewStatus::Imported,
                    by: None,
                    date: None,
                },
            }),
            stems: None,
            overrides: Vec::new(),
            senses: Vec::new(),
            name: None,
            wiktionary_forms: Vec::new(),
            rune_keys: Vec::new(),
            sources: Vec::new(),
            review: ReviewInput {
                status: ReviewStatus::Imported,
                by: None,
                date: None,
            },
            forms: Vec::new(),
            etymology: crate::pack_writer::EtymologyInput::default(),
        };
        let mut entries = vec![
            make("non/arfkaup-1"),
            make("non/slagr-1"),
            make("non/oos-1"),
            make("non/goer-v-a-1"),
            make("non/ec-1"),
        ];
        let mut active: BTreeSet<String> = entries.iter().map(|e| e.id.clone()).collect();
        let applied = res
            .apply_pre_morphology(&mut entries, &mut active)
            .expect("apply pre-morphology");
        assert!(applied.omitted_ids.contains("non/oos-1"));
        assert!(!active.contains("non/oos-1"));
        let arf = entries.iter().find(|e| e.id == "non/arfkaup-1").unwrap();
        assert_eq!(arf.gender.as_ref().unwrap().value, Gender::Neut);
        assert_eq!(
            arf.gender.as_ref().unwrap().review.status,
            ReviewStatus::Imported
        );
        let slagr = entries.iter().find(|e| e.id == "non/slagr-1").unwrap();
        assert!(slagr.class.is_none());
        let overrides = res
            .build_runic_spelling_overrides(&entries)
            .expect("runic overrides");
        assert_eq!(
            overrides
                .text_overrides
                .get("non/goer-v-a-1")
                .map(String::as_str),
            Some("gøra")
        );
        assert!(overrides.skip_ids.contains("non/ec-1"));
    }
}
