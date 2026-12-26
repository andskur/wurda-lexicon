//! Reader for Old English (`ang-*`) Wiktionary templates and tables: inflection classes, principal
//! parts, and form rows.
//!
//! Wiktextract loses three distinctions of the `ang-conj` table, which are restored here from the
//! fixed order of its rows: the inflected infinitive has the same tag as the plain one, indicative
//! and subjunctive have no mood tag, and the participles are tagged as imperatives.

use std::collections::BTreeSet;

use unicode_normalization::UnicodeNormalization;
use wurda_lexicon::{Gender, Pos};

use crate::import::{
    ClassInfo, FormBlock, NonWiktionaryForms, RawForm, RawRecord, check_non_cell_validity,
    is_non_defective_marker, split_form_blocks, template_arg,
};
use crate::pack_writer::WiktionaryFormInput;

fn mapped(id: &str) -> ClassInfo {
    ClassInfo {
        class_id: Some(id.to_owned()),
        unmapped: None,
        needs_override_review: false,
    }
}

fn unmapped(detail: Option<String>) -> ClassInfo {
    ClassInfo {
        class_id: None,
        unmapped: detail,
        needs_override_review: false,
    }
}

/// Returns `true` for rows that describe the table and are not cells of it.
fn is_metadata(fm: &RawForm) -> bool {
    fm.tags.iter().any(|t| {
        matches!(
            t.as_str(),
            "inflection-template"
                | "class"
                | "alternative"
                | "canonical"
                | "error-unrecognized-form"
        )
    })
}

fn has(fm: &RawForm, tag: &str) -> bool {
    fm.tags.iter().any(|t| t == tag)
}

/// Maps the inflection templates of an Old English record to a Morphology class.
pub(crate) fn map_class(
    rec: &RawRecord,
    lemma: &str,
    pos: Pos,
    gender: Option<Gender>,
) -> ClassInfo {
    if rec.inflection_templates.is_empty() {
        return unmapped(None);
    }
    match pos {
        Pos::Noun | Pos::Propn => map_noun_class(rec, lemma, gender),
        Pos::Adj => map_adj_class(rec, lemma),
        Pos::Verb => map_verb_class(rec, lemma),
        _ => unmapped(None),
    }
}

fn map_noun_class(rec: &RawRecord, lemma: &str, gender: Option<Gender>) -> ClassInfo {
    let Some(tpl) = rec
        .inflection_templates
        .iter()
        .find(|t| t.name == "ang-decl-noun")
    else {
        return unmapped(Some("no ang-decl-noun table".to_owned()));
    };
    let kind = template_arg(tpl, "type")
        .unwrap_or("irregular")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .replace("- stem", "-stem");
    let kind = kind
        .trim_start_matches("anglian ")
        .trim_start_matches("strong ")
        .trim_end_matches(':');
    let ends_e = lemma.ends_with('e');
    let ends_u = lemma.ends_with('u') || lemma.ends_with('o');
    let plural_in_u = template_arg(tpl, "2").is_some_and(|f| f.ends_with('u'));
    let id = match (kind, gender) {
        ("a-stem", Some(Gender::Masc)) => "noun.a.m",
        ("a-stem", Some(Gender::Neut)) if plural_in_u => "noun.a-u.n",
        ("a-stem", Some(Gender::Neut)) => "noun.a.n",
        ("ja-stem", Some(Gender::Masc)) if ends_e => "noun.ja.m",
        ("ja-stem", Some(Gender::Masc)) => "noun.a.m",
        ("ja-stem", Some(Gender::Neut)) if ends_e => "noun.ja.n",
        ("ja-stem", Some(Gender::Neut)) => "noun.a.n",
        ("ō-stem", Some(Gender::Fem)) if lemma.ends_with("nes") => "noun.o-nes.f",
        ("ō-stem", Some(Gender::Fem)) if ends_u => "noun.o-u.f",
        ("ō-stem", Some(Gender::Fem)) => "noun.o.f",
        ("i-stem", Some(Gender::Masc)) if ends_e => "noun.i.m",
        ("i-stem", Some(Gender::Masc)) => "noun.i-long.m",
        ("i-stem", Some(Gender::Fem)) => "noun.i.f",
        ("i-stem", Some(Gender::Neut)) if ends_e => "noun.i.n",
        ("i-stem", Some(Gender::Neut)) => "noun.a.n",
        ("u-stem" | "u-stem/a-stem", Some(Gender::Masc)) if ends_u => "noun.u.m",
        ("u-stem" | "u-stem/a-stem", Some(Gender::Masc)) => "noun.u-long.m",
        ("u-stem", Some(Gender::Fem)) if ends_u => "noun.u.f",
        ("u-stem", Some(Gender::Fem)) => "noun.u-long.f",
        ("weak" | "weak n-stem", Some(Gender::Masc)) => "noun.n.m",
        ("weak" | "weak n-stem", Some(Gender::Fem)) => "noun.n.f",
        ("weak" | "weak n-stem", Some(Gender::Neut)) => "noun.n.n",
        ("īn-stem", Some(Gender::Fem)) => "noun.in.f",
        ("wa-stem", Some(Gender::Masc)) => "noun.wa.m",
        ("wa-stem", Some(Gender::Neut)) => "noun.wa.n",
        ("wō-stem" | "wō/ō-stem", Some(Gender::Fem)) => "noun.wo.f",
        ("z-stem", Some(Gender::Neut)) => "noun.z.n",
        ("nd-stem", Some(Gender::Masc)) => "noun.nd.m",
        ("consonant stem", Some(Gender::Masc)) => "noun.cons.m",
        ("consonant stem", Some(Gender::Fem)) => "noun.cons.f",
        (k, _) if k.contains("irregular") => "noun.irreg",
        _ => return unmapped(Some(format!("noun:type={kind:?},gender={gender:?}"))),
    };
    mapped(id)
}

fn map_adj_class(rec: &RawRecord, lemma: &str) -> ClassInfo {
    if !rec
        .inflection_templates
        .iter()
        .any(|t| t.name == "ang-adecl")
    {
        return unmapped(Some("no ang-adecl table".to_owned()));
    }
    if lemma.ends_with('e') {
        return mapped("adj.ja");
    }
    // The words in -iġ that lose the i before an ending (hāliġ, hālġe) have a class of their own.
    if lemma.strip_suffix("iġ").is_some_and(|stem| {
        let short = format!("{stem}ġe");
        rec.forms.iter().any(|f| f.form.nfc().eq(short.nfc()))
    }) {
        return mapped("adj.ig");
    }
    let (_, blocks) = split_form_blocks(&rec.forms);
    let feminine = blocks
        .iter()
        .filter(|b| b.header == "strong")
        .flat_map(|b| b.rows)
        .find(|r| has(r, "feminine") && has(r, "nominative") && has(r, "singular"));
    match feminine {
        Some(f) if f.form.trim() == lemma => mapped("adj.a"),
        Some(f) if f.form.trim().ends_with('u') => mapped("adj.a-u"),
        _ => mapped("adj.irreg"),
    }
}

fn map_verb_class(rec: &RawRecord, lemma: &str) -> ClassInfo {
    let (_, blocks) = split_form_blocks(&rec.forms);
    let Some(block) = blocks.first() else {
        return unmapped(Some("verb without a table".to_owned()));
    };
    let number = block
        .rows
        .iter()
        .find(|r| has(r, "class"))
        .and_then(|r| r.form.split_whitespace().next())
        .unwrap_or("");
    let id = match (block.header, number) {
        ("strong", "I" | "1") => "verb.st.1",
        ("strong", "II" | "2") => "verb.st.2",
        ("strong", "III" | "3") => "verb.st.3",
        ("strong", "IV" | "4") => "verb.st.4",
        ("strong", "V" | "5") => "verb.st.5",
        ("strong", "VI" | "6") => "verb.st.6",
        ("strong", "VII" | "7") => "verb.st.7",
        ("weak", "1") if lemma.ends_with("rian") => "verb.wk.1.r",
        ("weak", "1") => "verb.wk.1",
        ("weak", "2") => "verb.wk.2",
        ("weak", "3") => "verb.wk.3",
        ("present", _) => "verb.pp",
        ("irregular", _) => "verb.irreg",
        (header, _) => {
            return unmapped(Some(format!("verb:header={header:?},class={number:?}")));
        }
    };
    mapped(id)
}

/// Reads the four stems of a strong verb from its table (infinitive, past singular, past plural,
/// past participle), or `None` when the verb is contracted and has no regular stem.
pub(crate) fn strong_stems(rec: &RawRecord, lemma: &str) -> Option<Vec<String>> {
    let (_, blocks) = split_form_blocks(&rec.forms);
    let block = blocks.first().filter(|b| b.header == "strong")?;
    let rows = verb_rows(block);
    let first = |slot: &str| rows.iter().find(|(s, _)| s == slot).map(|(_, f)| *f);
    let nfc = |s: &str| s.nfc().collect::<String>();
    let participle = nfc(first("participle.past")?);
    let participle = participle.strip_suffix("en")?;
    Some(vec![
        lemma.strip_suffix("an")?.to_owned(),
        nfc(first("active.first-person.indicative.past.singular")?),
        nfc(first("active.indicative.past.plural")?.strip_suffix("on")?),
        participle.to_owned(),
    ])
}

/// Assigns full slot tags to the cells of one `ang-conj` table, in table order.
fn verb_rows<'a>(block: &FormBlock<'a>) -> Vec<(String, &'a str)> {
    let mut out = Vec::new();
    let mut subjunctive = false;
    for fm in block.rows {
        if is_metadata(fm) || fm.tags.is_empty() {
            continue;
        }
        let form = fm.form.trim();
        let tense = if has(fm, "past") { "past" } else { "present" };
        let number = if has(fm, "plural") {
            Some("plural")
        } else if has(fm, "singular") {
            Some("singular")
        } else {
            None
        };
        let person = ["first-person", "second-person", "third-person"]
            .into_iter()
            .find(|p| has(fm, p));
        let slot = if has(fm, "infinitive") {
            // The inflected infinitive (tō singenne) always ends in -ne, the plain one never does.
            if form.ends_with("ne") {
                "dative.infinitive".to_owned()
            } else {
                "infinitive".to_owned()
            }
        } else if has(fm, "imperative") {
            match number {
                Some(n) => format!("active.imperative.present.second-person.{n}"),
                None => format!("participle.{tense}"),
            }
        } else if let Some(p) = person {
            format!("active.{p}.indicative.{tense}.singular")
        } else if let Some(n) = number {
            // The first singular without a person opens the subjunctive half of the table.
            if n == "singular" {
                subjunctive = true;
            }
            let mood = if subjunctive {
                "subjunctive"
            } else {
                "indicative"
            };
            if n == "singular" {
                format!("active.{mood}.{tense}.singular")
            } else {
                format!("active.{mood}.{tense}.plural")
            }
        } else {
            continue;
        };
        out.push((slot, form));
    }
    out
}

#[derive(Default)]
struct Collector {
    seen: BTreeSet<(String, String)>,
    forms: Vec<WiktionaryFormInput>,
    defective: Vec<String>,
    skipped: Vec<(String, String)>,
}

impl Collector {
    fn cells(&mut self, lemma: &str, slots: Vec<String>, raw: &str) {
        for slot in slots {
            self.cell(lemma, slot, raw);
        }
    }

    fn cell(&mut self, lemma: &str, slot: String, raw: &str) {
        let form = raw.trim();
        if is_non_defective_marker(form) {
            if !self.defective.contains(&slot) {
                self.defective.push(slot);
            }
            return;
        }
        if form.is_empty() || form == "?" {
            return;
        }
        if form.contains('*') {
            self.skipped
                .push((form.to_owned(), "asterisk inside a cell".to_owned()));
            return;
        }
        if let Some(reason) = check_non_cell_validity(lemma, form) {
            self.skipped.push((form.to_owned(), reason.to_owned()));
            return;
        }
        let form: String = form.nfc().collect();
        if self.seen.insert((slot.clone(), form.clone())) {
            self.forms.push(WiktionaryFormInput { slot, form });
        }
    }
}

/// Reads every table of an Old English record as Wiktionary form rows. Several tables of one word
/// are merged in the order in which Wiktionary shows them.
pub(crate) fn map_forms(rec: &RawRecord, lemma: &str, pos: Pos) -> NonWiktionaryForms {
    let (pre_rows, blocks) = split_form_blocks(&rec.forms);
    let mut out = Collector::default();
    let is_defective_table = rec
        .inflection_templates
        .iter()
        .any(|t| template_arg(t, "num").is_some_and(|n| matches!(n, "sg" | "pl")));

    match pos {
        Pos::Noun | Pos::Propn => {
            for block in blocks
                .iter()
                .filter(|b| b.header != "strong" && b.header != "weak")
            {
                for fm in block.rows.iter().filter(|f| !is_metadata(f)) {
                    if has(fm, "singular") || has(fm, "plural") {
                        out.cells(lemma, plain_slots(fm, None), &fm.form);
                    }
                }
            }
        }
        Pos::Verb => {
            for block in &blocks {
                if block.rows.iter().any(|r| has(r, "nominative")) {
                    out.skipped.push((
                        block.tpl_name.unwrap_or("unknown").to_owned(),
                        "mismatched noun declension table on verb".to_owned(),
                    ));
                    continue;
                }
                for (slot, form) in verb_rows(block) {
                    out.cell(lemma, slot, form);
                }
            }
        }
        Pos::Adj => {
            for block in &blocks {
                let strength = match block.header {
                    "strong" | "weak" => block.header,
                    header => {
                        out.skipped.push((
                            block.tpl_name.unwrap_or("unknown").to_owned(),
                            format!("table {header:?} is not an adjective table"),
                        ));
                        continue;
                    }
                };
                for fm in block.rows.iter().filter(|f| !is_metadata(f)) {
                    out.cells(lemma, plain_slots(fm, Some(strength)), &fm.form);
                }
            }
            for fm in pre_rows {
                for degree in ["comparative", "superlative"] {
                    if has(fm, degree) {
                        out.cell(lemma, degree.to_owned(), &fm.form);
                    }
                }
            }
        }
        Pos::Pron | Pos::Det | Pos::Num => {
            let both = blocks.iter().any(|b| b.header == "strong")
                && blocks.iter().any(|b| b.header == "weak");
            for block in &blocks {
                let personal = personal_row(block, lemma);
                for fm in block.rows.iter().filter(|f| !is_metadata(f)) {
                    if has(fm, "personal") {
                        let Some(own) = &personal else { continue };
                        if person_key(fm) == *own {
                            out.cells(lemma, personal_slots(fm), &fm.form);
                        }
                    } else {
                        let strength = both.then_some(block.header);
                        out.cells(lemma, plain_slots(fm, strength), &fm.form);
                    }
                }
            }
        }
        _ => {}
    }

    NonWiktionaryForms {
        primary: out.forms,
        extra: Vec::new(),
        defective_slots: out.defective,
        is_defective_table,
        skipped_cells: out.skipped,
    }
}

/// Turns the tags of a declension cell into slots, with an optional adjective strength. A cell
/// that Wiktionary shares between two cases or genders (hwā, hire) gives one slot for each.
fn plain_slots(fm: &RawForm, strength: Option<&str>) -> Vec<String> {
    const CASES: [&str; 5] = [
        "nominative",
        "accusative",
        "genitive",
        "dative",
        "instrumental",
    ];
    const GENDERS: [&str; 3] = ["masculine", "feminine", "neuter"];
    let present = |set: &[&'static str]| -> Vec<Option<&'static str>> {
        let found: Vec<_> = set
            .iter()
            .filter(|t| has(fm, t))
            .map(|t| Some(*t))
            .collect();
        if found.is_empty() { vec![None] } else { found }
    };
    let rest: Vec<&str> = fm
        .tags
        .iter()
        .map(String::as_str)
        .filter(|t| !CASES.contains(t) && !GENDERS.contains(t))
        .chain(strength)
        .collect();
    let mut out = Vec::new();
    for case in present(&CASES) {
        for gender in present(&GENDERS) {
            let mut tags = rest.clone();
            tags.extend(case);
            tags.extend(gender);
            tags.sort_unstable();
            tags.dedup();
            out.push(tags.join("."));
        }
    }
    out
}

const PERSON_TAGS: [&str; 9] = [
    "first-person",
    "second-person",
    "third-person",
    "singular",
    "dual",
    "plural",
    "masculine",
    "feminine",
    "neuter",
];

/// Person, number, and gender of a cell in the shared table of personal pronouns.
fn person_key(fm: &RawForm) -> Vec<&str> {
    PERSON_TAGS.into_iter().filter(|t| has(fm, t)).collect()
}

/// Every personal pronoun shows the table of all of them: finds the row that belongs to `lemma`.
fn personal_row<'a>(block: &FormBlock<'a>, lemma: &str) -> Option<Vec<&'a str>> {
    block
        .rows
        .iter()
        .find(|fm| has(fm, "personal") && has(fm, "nominative") && fm.form.trim() == lemma)
        .map(|fm| PERSON_TAGS.into_iter().filter(|t| has(fm, t)).collect())
}

/// Slots of a personal pronoun cell: case and number, since person and gender belong to the word.
fn personal_slots(fm: &RawForm) -> Vec<String> {
    plain_slots(fm, None)
        .into_iter()
        .map(|slot| {
            slot.split('.')
                .filter(|t| {
                    !matches!(
                        *t,
                        "personal"
                            | "pronoun"
                            | "first-person"
                            | "second-person"
                            | "third-person"
                            | "masculine"
                            | "feminine"
                            | "neuter"
                    )
                })
                .collect::<Vec<_>>()
                .join(".")
        })
        .collect()
}
