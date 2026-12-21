//! Loader and validator for optional `data/<lang>/name-elements.yaml` files.

use std::collections::BTreeSet;
use std::path::Path;

use serde::Deserialize;
use wurda_lexicon::{
    AttestedNameRecord, FemaleNameEnding, FemaleRuleMeta, FirstElementForm, FirstNameElement,
    FirstPartRuleMeta, Gender, NameElementsData, NameEvidence, NameLemmaAlias, NameReview,
    NameSource, ReviewStatus, SecondNameElement,
};

use crate::curated::{CuratedError, parse_yaml_strict, read_yaml_bounded};
use crate::ids::parse_entry_id;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct YamlNameElementsFile {
    format_version: u16,
    language: String,
    dump_date: String,
    source: YamlNameElementsSourceMeta,
    lemma_aliases: Vec<YamlNameLemmaAlias>,
    first_elements: Vec<YamlFirstNameElement>,
    second_elements: Vec<YamlSecondNameElement>,
    attested_names: Vec<YamlAttestedNameRecord>,
    first_part_rules: Vec<YamlFirstPartRuleMeta>,
    female_rules: Vec<YamlFemaleRuleMeta>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct YamlNameElementsSourceMeta {
    #[allow(dead_code)]
    name: String,
    #[allow(dead_code)]
    licence: String,
    #[allow(dead_code)]
    extract: String,
    inscriptions_release: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct YamlNameReview {
    status: String,
    #[serde(default)]
    by: Option<String>,
    #[serde(default)]
    date: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum YamlNameSource {
    Wiktionary(YamlWiktionaryNameSource),
    Inscription(YamlInscriptionNameSource),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct YamlWiktionaryNameSource {
    wiktionary: String,
    dump_date: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct YamlInscriptionNameSource {
    inscription: String,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum YamlNameEvidence {
    Entry(YamlEntryNameEvidence),
    Inscription(YamlInscriptionNameEvidence),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct YamlEntryNameEvidence {
    entry_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct YamlInscriptionNameEvidence {
    inscription: String,
    token_index: u32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct YamlNameLemmaAlias {
    alias: String,
    target_entry_id: String,
    target_lemma: String,
    note: String,
    sources: Vec<YamlNameSource>,
    review: YamlNameReview,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct YamlFirstElementForm {
    form: String,
    evidence: Vec<YamlNameEvidence>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct YamlFirstNameElement {
    entry_id: String,
    lemma: String,
    forms: Vec<YamlFirstElementForm>,
    sources: Vec<YamlNameSource>,
    review: YamlNameReview,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct YamlFemaleNameEnding {
    ending_form: String,
    class: String,
    gender: String,
    evidence: Vec<YamlNameEvidence>,
    sources: Vec<YamlNameSource>,
    review: YamlNameReview,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct YamlSecondNameElement {
    entry_id: String,
    lemma: String,
    ending_form: String,
    class: String,
    gender: String,
    #[serde(default)]
    female_ending: Option<YamlFemaleNameEnding>,
    evidence: Vec<YamlNameEvidence>,
    sources: Vec<YamlNameSource>,
    review: YamlNameReview,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct YamlAttestedNameRecord {
    inscription_id: String,
    token_index: u32,
    agreed_form: String,
    wiktionary_runic: String,
    first_entry_id: String,
    second_entry_id: String,
    #[serde(default)]
    wiktionary_entry_id: Option<String>,
    sources: Vec<YamlNameSource>,
    review: YamlNameReview,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct YamlFirstPartRuleMeta {
    id: String,
    classes: Vec<String>,
    #[serde(default)]
    strip_stem_suffix: Option<String>,
    append: String,
    #[serde(default)]
    variant_strip_stem_suffix: Option<String>,
    #[serde(default)]
    variant_append: Option<String>,
    weak_evidence: bool,
    supporting_count: u32,
    total_count: u32,
    supporting_names: Vec<String>,
    counter_examples: Vec<String>,
    #[serde(default)]
    note: Option<String>,
    sources: Vec<YamlNameSource>,
    review: YamlNameReview,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct YamlFemaleRuleMeta {
    id: String,
    source_ending: String,
    source_classes: Vec<String>,
    target_ending: String,
    target_class: String,
    #[serde(default)]
    note: Option<String>,
    sources: Vec<YamlNameSource>,
    review: YamlNameReview,
}

fn convert_review(raw: YamlNameReview, label: &str) -> Result<NameReview, CuratedError> {
    let status = match raw.status.as_str() {
        "imported" => ReviewStatus::Imported,
        "reviewed" => ReviewStatus::Reviewed,
        "verified" => ReviewStatus::Verified,
        other => {
            return Err(CuratedError::Yaml {
                path: label.to_owned(),
                reason: format!("invalid review status '{other}'"),
            });
        }
    };
    Ok(NameReview {
        status,
        by: raw.by,
        date: raw.date,
    })
}

fn convert_gender(raw: &str, label: &str) -> Result<Gender, CuratedError> {
    match raw {
        "Masc" => Ok(Gender::Masc),
        "Fem" => Ok(Gender::Fem),
        "Neut" => Ok(Gender::Neut),
        other => Err(CuratedError::Yaml {
            path: label.to_owned(),
            reason: format!("invalid gender '{other}'"),
        }),
    }
}

fn convert_sources(raw: Vec<YamlNameSource>) -> Vec<NameSource> {
    raw.into_iter()
        .map(|src| match src {
            YamlNameSource::Wiktionary(w) => NameSource::Wiktionary {
                page: w.wiktionary,
                dump_date: w.dump_date,
            },
            YamlNameSource::Inscription(i) => NameSource::Inscription {
                inscription: i.inscription,
            },
        })
        .collect()
}

fn convert_evidence(raw: Vec<YamlNameEvidence>) -> Vec<NameEvidence> {
    raw.into_iter()
        .map(|ev| match ev {
            YamlNameEvidence::Entry(e) => NameEvidence::Entry {
                entry_id: e.entry_id,
            },
            YamlNameEvidence::Inscription(i) => NameEvidence::Inscription {
                inscription: i.inscription,
                token_index: i.token_index,
            },
        })
        .collect()
}

/// Parses a `name-elements.yaml` file using the builder's strict YAML rules.
pub fn load_name_elements_file(path: &Path) -> Result<NameElementsData, CuratedError> {
    let raw = read_yaml_bounded(path)?;
    let label = path.display().to_string();
    let parsed: YamlNameElementsFile = parse_yaml_strict(&raw, &label)?;

    let lemma_aliases = parsed
        .lemma_aliases
        .into_iter()
        .map(|a| {
            Ok(NameLemmaAlias {
                alias: a.alias,
                target_entry_id: a.target_entry_id,
                target_lemma: a.target_lemma,
                note: a.note,
                sources: convert_sources(a.sources),
                review: convert_review(a.review, &label)?,
            })
        })
        .collect::<Result<Vec<_>, CuratedError>>()?;

    let first_elements = parsed
        .first_elements
        .into_iter()
        .map(|el| {
            Ok(FirstNameElement {
                entry_id: el.entry_id,
                lemma: el.lemma,
                forms: el
                    .forms
                    .into_iter()
                    .map(|f| FirstElementForm {
                        form: f.form,
                        evidence: convert_evidence(f.evidence),
                    })
                    .collect(),
                sources: convert_sources(el.sources),
                review: convert_review(el.review, &label)?,
            })
        })
        .collect::<Result<Vec<_>, CuratedError>>()?;

    let second_elements = parsed
        .second_elements
        .into_iter()
        .map(|el| {
            let female_ending = el
                .female_ending
                .map(|fe| {
                    Ok::<_, CuratedError>(FemaleNameEnding {
                        ending_form: fe.ending_form,
                        class: fe.class,
                        gender: convert_gender(&fe.gender, &label)?,
                        evidence: convert_evidence(fe.evidence),
                        sources: convert_sources(fe.sources),
                        review: convert_review(fe.review, &label)?,
                    })
                })
                .transpose()?;
            Ok(SecondNameElement {
                entry_id: el.entry_id,
                lemma: el.lemma,
                ending_form: el.ending_form,
                class: el.class,
                gender: convert_gender(&el.gender, &label)?,
                female_ending,
                evidence: convert_evidence(el.evidence),
                sources: convert_sources(el.sources),
                review: convert_review(el.review, &label)?,
            })
        })
        .collect::<Result<Vec<_>, CuratedError>>()?;

    let attested_names = parsed
        .attested_names
        .into_iter()
        .map(|an| {
            Ok(AttestedNameRecord {
                inscription_id: an.inscription_id,
                token_index: an.token_index,
                agreed_form: an.agreed_form,
                wiktionary_runic: an.wiktionary_runic,
                first_entry_id: an.first_entry_id,
                second_entry_id: an.second_entry_id,
                wiktionary_entry_id: an.wiktionary_entry_id,
                sources: convert_sources(an.sources),
                review: convert_review(an.review, &label)?,
            })
        })
        .collect::<Result<Vec<_>, CuratedError>>()?;

    let first_part_rules = parsed
        .first_part_rules
        .into_iter()
        .map(|r| {
            Ok(FirstPartRuleMeta {
                id: r.id,
                classes: r.classes,
                strip_stem_suffix: r.strip_stem_suffix,
                append: r.append,
                variant_strip_stem_suffix: r.variant_strip_stem_suffix,
                variant_append: r.variant_append,
                weak_evidence: r.weak_evidence,
                supporting_count: r.supporting_count,
                total_count: r.total_count,
                supporting_names: r.supporting_names,
                counter_examples: r.counter_examples,
                note: r.note,
                sources: convert_sources(r.sources),
                review: convert_review(r.review, &label)?,
            })
        })
        .collect::<Result<Vec<_>, CuratedError>>()?;

    let female_rules = parsed
        .female_rules
        .into_iter()
        .map(|r| {
            Ok(FemaleRuleMeta {
                id: r.id,
                source_ending: r.source_ending,
                source_classes: r.source_classes,
                target_ending: r.target_ending,
                target_class: r.target_class,
                note: r.note,
                sources: convert_sources(r.sources),
                review: convert_review(r.review, &label)?,
            })
        })
        .collect::<Result<Vec<_>, CuratedError>>()?;

    Ok(NameElementsData {
        format_version: parsed.format_version,
        language: parsed.language,
        dump_date: parsed.dump_date,
        inscriptions_release: parsed.source.inscriptions_release,
        lemma_aliases,
        first_elements,
        second_elements,
        attested_names,
        first_part_rules,
        female_rules,
    })
}

fn check_entry_ref(
    entry_id: &str,
    active_ids: &BTreeSet<String>,
    op: &str,
    owner: &str,
) -> Result<(), CuratedError> {
    parse_entry_id(entry_id)?;
    if !active_ids.contains(entry_id) {
        return Err(CuratedError::InvalidOperation {
            id: owner.to_owned(),
            op: op.to_owned(),
            reason: format!("referenced entry ID '{entry_id}' is not active in the pack"),
        });
    }
    Ok(())
}

fn check_sources(sources: &[NameSource], op: &str, owner: &str) -> Result<(), CuratedError> {
    if sources.is_empty() {
        return Err(CuratedError::MissingSource {
            id: owner.to_owned(),
            op: op.to_owned(),
        });
    }
    for src in sources {
        match src {
            NameSource::Wiktionary { page, dump_date } => {
                if page.trim().is_empty() || dump_date.trim().is_empty() {
                    return Err(CuratedError::MissingSource {
                        id: owner.to_owned(),
                        op: op.to_owned(),
                    });
                }
            }
            NameSource::Inscription { inscription } => {
                if inscription.trim().is_empty() {
                    return Err(CuratedError::MissingSource {
                        id: owner.to_owned(),
                        op: op.to_owned(),
                    });
                }
            }
        }
    }
    Ok(())
}

fn check_evidence(
    evidence: &[NameEvidence],
    active_ids: &BTreeSet<String>,
    op: &str,
    owner: &str,
) -> Result<(), CuratedError> {
    if evidence.is_empty() {
        return Err(CuratedError::InvalidOperation {
            id: owner.to_owned(),
            op: op.to_owned(),
            reason: "evidence list must not be empty".to_owned(),
        });
    }
    for ev in evidence {
        match ev {
            NameEvidence::Entry { entry_id } => {
                check_entry_ref(entry_id, active_ids, op, owner)?;
            }
            NameEvidence::Inscription { inscription, .. } => {
                if inscription.trim().is_empty() {
                    return Err(CuratedError::InvalidOperation {
                        id: owner.to_owned(),
                        op: op.to_owned(),
                        reason: "inscription ID in evidence must not be empty".to_owned(),
                    });
                }
            }
        }
    }
    Ok(())
}

/// Validates schema invariants and active entry ID references in [`NameElementsData`].
pub fn validate_name_elements(
    data: &NameElementsData,
    expected_lang: &str,
    active_ids: &BTreeSet<String>,
) -> Result<(), CuratedError> {
    if data.format_version != 1 {
        return Err(CuratedError::InvalidOperation {
            id: expected_lang.to_owned(),
            op: "name_elements".to_owned(),
            reason: format!(
                "unsupported name-elements format_version {}",
                data.format_version
            ),
        });
    }
    if data.language != expected_lang {
        return Err(CuratedError::InvalidOperation {
            id: data.language.clone(),
            op: "name_elements".to_owned(),
            reason: format!(
                "name-elements language '{}' does not match build language '{expected_lang}'",
                data.language
            ),
        });
    }
    if data.dump_date.trim().is_empty() || data.inscriptions_release.trim().is_empty() {
        return Err(CuratedError::InvalidOperation {
            id: expected_lang.to_owned(),
            op: "name_elements".to_owned(),
            reason: "dump_date and inscriptions_release must not be empty".to_owned(),
        });
    }

    let mut seen_aliases = BTreeSet::new();
    for alias in &data.lemma_aliases {
        if alias.alias.trim().is_empty() || alias.target_lemma.trim().is_empty() {
            return Err(CuratedError::InvalidOperation {
                id: alias.alias.clone(),
                op: "lemma_alias".to_owned(),
                reason: "alias and target_lemma must not be empty".to_owned(),
            });
        }
        if !seen_aliases.insert(alias.alias.as_str()) {
            return Err(CuratedError::InvalidOperation {
                id: alias.alias.clone(),
                op: "lemma_alias".to_owned(),
                reason: format!("duplicate lemma alias '{}'", alias.alias),
            });
        }
        check_entry_ref(
            &alias.target_entry_id,
            active_ids,
            "lemma_alias",
            &alias.alias,
        )?;
        check_sources(&alias.sources, "lemma_alias", &alias.alias)?;
    }

    let mut seen_first = BTreeSet::new();
    for el in &data.first_elements {
        if !seen_first.insert(el.entry_id.as_str()) {
            return Err(CuratedError::InvalidOperation {
                id: el.entry_id.clone(),
                op: "first_element".to_owned(),
                reason: format!("duplicate first element '{}'", el.entry_id),
            });
        }
        if el.lemma.trim().is_empty() || el.forms.is_empty() {
            return Err(CuratedError::InvalidOperation {
                id: el.entry_id.clone(),
                op: "first_element".to_owned(),
                reason: "first element lemma and forms must not be empty".to_owned(),
            });
        }
        check_entry_ref(&el.entry_id, active_ids, "first_element", &el.entry_id)?;
        check_sources(&el.sources, "first_element", &el.entry_id)?;
        for form in &el.forms {
            if form.form.trim().is_empty() {
                return Err(CuratedError::InvalidOperation {
                    id: el.entry_id.clone(),
                    op: "first_element".to_owned(),
                    reason: "first element form must not be empty".to_owned(),
                });
            }
            check_evidence(&form.evidence, active_ids, "first_element", &el.entry_id)?;
        }
    }

    let mut seen_second = BTreeSet::new();
    for el in &data.second_elements {
        if !seen_second.insert(el.entry_id.as_str()) {
            return Err(CuratedError::InvalidOperation {
                id: el.entry_id.clone(),
                op: "second_element".to_owned(),
                reason: format!("duplicate second element '{}'", el.entry_id),
            });
        }
        if el.lemma.trim().is_empty()
            || el.ending_form.trim().is_empty()
            || el.class.trim().is_empty()
        {
            return Err(CuratedError::InvalidOperation {
                id: el.entry_id.clone(),
                op: "second_element".to_owned(),
                reason: "second element lemma, ending_form, and class must not be empty".to_owned(),
            });
        }
        check_entry_ref(&el.entry_id, active_ids, "second_element", &el.entry_id)?;
        check_sources(&el.sources, "second_element", &el.entry_id)?;
        check_evidence(&el.evidence, active_ids, "second_element", &el.entry_id)?;
        if let Some(fe) = &el.female_ending {
            if fe.ending_form.trim().is_empty() || fe.class.trim().is_empty() {
                return Err(CuratedError::InvalidOperation {
                    id: el.entry_id.clone(),
                    op: "female_ending".to_owned(),
                    reason: "female ending_form and class must not be empty".to_owned(),
                });
            }
            check_sources(&fe.sources, "female_ending", &el.entry_id)?;
            check_evidence(&fe.evidence, active_ids, "female_ending", &el.entry_id)?;
        }
    }

    for an in &data.attested_names {
        let owner = format!("{}:{}", an.inscription_id, an.token_index);
        if an.inscription_id.trim().is_empty()
            || an.agreed_form.trim().is_empty()
            || an.wiktionary_runic.trim().is_empty()
        {
            return Err(CuratedError::InvalidOperation {
                id: owner,
                op: "attested_name".to_owned(),
                reason: "inscription_id, agreed_form, and wiktionary_runic must not be empty"
                    .to_owned(),
            });
        }
        check_entry_ref(&an.first_entry_id, active_ids, "attested_name", &owner)?;
        check_entry_ref(&an.second_entry_id, active_ids, "attested_name", &owner)?;
        if let Some(wik_id) = &an.wiktionary_entry_id {
            check_entry_ref(wik_id, active_ids, "attested_name", &owner)?;
        }
        check_sources(&an.sources, "attested_name", &owner)?;
    }

    for rule in &data.first_part_rules {
        if rule.id.trim().is_empty() || rule.classes.is_empty() || rule.append.trim().is_empty() {
            return Err(CuratedError::InvalidOperation {
                id: rule.id.clone(),
                op: "first_part_rule".to_owned(),
                reason: "rule id, classes, and append must not be empty".to_owned(),
            });
        }
        check_sources(&rule.sources, "first_part_rule", &rule.id)?;
    }

    for rule in &data.female_rules {
        if rule.id.trim().is_empty()
            || rule.source_ending.trim().is_empty()
            || rule.source_classes.is_empty()
            || rule.target_ending.trim().is_empty()
            || rule.target_class.trim().is_empty()
        {
            return Err(CuratedError::InvalidOperation {
                id: rule.id.clone(),
                op: "female_rule".to_owned(),
                reason: "female rule fields must not be empty".to_owned(),
            });
        }
        check_sources(&rule.sources, "female_rule", &rule.id)?;
    }

    Ok(())
}
