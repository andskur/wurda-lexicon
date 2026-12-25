//! Reader for Old Frisian (`ofs-*`) Wiktionary templates and tables.
//!
//! Wiktextract tags the cells of an Old Frisian verb table without a mood, so verb cells are read
//! by their position in the table.

use std::collections::BTreeSet;

use unicode_normalization::UnicodeNormalization;

use crate::import::{NonWiktionaryForms, RawForm, RawRecord, template_arg};
use crate::pack_writer::WiktionaryFormInput;
use wurda_lexicon::format::fold_term;
use wurda_lexicon::{Gender, Pos};

/// Headword with its length marks (`hūs` on the page "hus").
pub(crate) fn headword(rec: &RawRecord) -> Option<String> {
    let page: String = rec.word.trim().trim_start_matches('*').nfc().collect();
    rec.forms
        .iter()
        .filter(|f| f.tags.iter().any(|t| t == "canonical"))
        .map(|f| {
            f.form
                .trim()
                .trim_start_matches('*')
                .nfc()
                .collect::<String>()
        })
        .find(|f| fold_term(f) == fold_term(&page))
}

/// Gender of the declension table, for a word with more than one gender (`herte` is feminine or
/// neuter, its table is neuter). `None` when the headword line does not list that gender.
pub(crate) fn table_gender(rec: &RawRecord) -> Option<Gender> {
    let (class, _) = class_and_stems(rec);
    let class = class.filter(|c| c.starts_with("noun."))?;
    let letter = class.rsplit('.').next()?;
    let listed = rec.head_templates.iter().any(|t| {
        ["1", "g", "g2", "g3"]
            .iter()
            .any(|k| template_arg(t, k) == Some(letter))
    });
    match letter {
        "m" if listed => Some(Gender::Masc),
        "f" if listed => Some(Gender::Fem),
        "n" if listed => Some(Gender::Neut),
        _ => None,
    }
}

/// Morphology class of a regular table. Words with a second stem or a missing part have no class,
/// because the class would generate other forms than Wiktionary lists.
pub(crate) fn class_and_stems(rec: &RawRecord) -> (Option<String>, Option<Vec<String>>) {
    // The noun templates expand to `ofs-decl-noun-table`, which Wiktextract lists as well.
    let templates: Vec<_> = rec
        .inflection_templates
        .iter()
        .filter(|t| t.name != "ofs-decl-noun-table")
        .collect();
    let [tpl] = templates.as_slice() else {
        return (None, None);
    };
    let args: BTreeSet<&str> = tpl
        .args
        .iter()
        .filter(|(_, v)| v.as_str().is_some_and(|s| !s.trim().is_empty()))
        .map(|(k, _)| k.as_str())
        .collect();
    let only_stem = args.len() == 1 && args.contains("1");
    if tpl.name == "ofs-conj-st" {
        let stems: Option<Vec<String>> = ["1", "2", "3", "4"]
            .iter()
            .map(|k| template_arg(tpl, k).map(|s| s.nfc().collect()))
            .collect();
        return match stems {
            Some(stems) if !args.contains("mutstem") => (Some("verb.st".to_owned()), Some(stems)),
            _ => (None, None),
        };
    }
    let stem = template_arg(tpl, "1").unwrap_or_default();
    let class = match tpl.name.as_str() {
        // A stem that already ends in a vowel does not fit the endings (*abba-ar).
        "ofs-decl-noun-a-m" if only_stem && !stem.ends_with('a') => "noun.a.m",
        "ofs-decl-noun-a-n" if only_stem => "noun.a.n",
        "ofs-decl-noun-a-n" if args.len() == 2 && args.contains("short") => "noun.a-short.n",
        "ofs-decl-noun-ja-m" if only_stem => "noun.ja.m",
        "ofs-decl-noun-o-f" if only_stem => "noun.o.f",
        "ofs-decl-noun-i-f" if only_stem => "noun.i.f",
        "ofs-decl-noun-n-m" if only_stem => "noun.n.m",
        "ofs-decl-noun-n-f" if only_stem => "noun.n.f",
        "ofs-decl-noun-n-n" if only_stem => "noun.n.n",
        "ofs-decl-noun-cons-m" if only_stem => "noun.cons.m",
        "ofs-decl-noun-cons-f" if only_stem => "noun.cons.f",
        "ofs-decl-noun-r-m" if only_stem => "noun.r.m",
        "ofs-decl-noun-r-f" if only_stem => "noun.r.f",
        "ofs-conj-wk1" if only_stem => "verb.wk.1",
        "ofs-conj-wk2" if only_stem => "verb.wk.2",
        _ => return (None, None),
    };
    (Some(class.to_owned()), None)
}

/// Collects the cells of all tables of `rec` under Universal Dependencies slots.
pub(crate) fn table_forms(rec: &RawRecord, pos: Pos) -> NonWiktionaryForms {
    let mut out = NonWiktionaryForms {
        primary: Vec::new(),
        extra: Vec::new(),
        defective_slots: Vec::new(),
        is_defective_table: false,
        skipped_cells: Vec::new(),
    };
    if rec.inflection_templates.iter().any(|t| {
        t.name == "ofs-decl-noun-a-m" && template_arg(t, "1").is_some_and(|s| s.ends_with('a'))
    }) {
        out.skipped_cells.push((
            rec.word.clone(),
            "table with a stem in -a, whose endings do not fit".to_owned(),
        ));
        return out;
    }
    let rows: Vec<&RawForm> = rec
        .forms
        .iter()
        .filter(|f| {
            !f.tags.iter().any(|t| {
                matches!(
                    t.as_str(),
                    "table-tags" | "inflection-template" | "class" | "alternative" | "canonical"
                )
            }) && matches!(
                f.source.as_deref(),
                Some("declension" | "conjugation" | "inflection")
            )
        })
        .collect();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    let mut verb = VerbCursor::default();
    let mut adj = AdjCursor::default();
    for row in rows {
        let has = |t: &str| row.tags.iter().any(|x| x == t);
        let form: String = row.form.trim().nfc().collect();
        let slot = match pos {
            Pos::Noun | Pos::Propn => noun_slot(&has),
            Pos::Verb => verb.slot(&has),
            Pos::Adj | Pos::Det | Pos::Pron | Pos::Num => adj.slot(&has),
            _ => None,
        };
        let Some(slot) = slot else {
            out.skipped_cells.push((
                form,
                format!("cell with unclear tags {}", row.tags.join(".")),
            ));
            continue;
        };
        if matches!(form.as_str(), "-" | "\u{2013}" | "\u{2014}") {
            if !out.defective_slots.contains(&slot) {
                out.defective_slots.push(slot);
            }
            continue;
        }
        if form.is_empty() {
            continue;
        }
        if seen.insert((slot.clone(), form.clone())) {
            out.primary.push(WiktionaryFormInput { slot, form });
        }
    }
    out
}

fn case(has: &dyn Fn(&str) -> bool) -> Option<&'static str> {
    [
        ("nominative", "Nom"),
        ("accusative", "Acc"),
        ("genitive", "Gen"),
        ("dative", "Dat"),
    ]
    .into_iter()
    .find(|(t, _)| has(t))
    .map(|(_, c)| c)
}

fn noun_slot(has: &dyn Fn(&str) -> bool) -> Option<String> {
    let number = match (has("singular"), has("plural")) {
        (true, false) => "Sing",
        (false, true) => "Plur",
        _ => return None,
    };
    Some(format!("Case={}|Number={number}", case(has)?))
}

/// Mood reached so far while the cells of a verb table are read in order.
#[derive(Default)]
struct VerbCursor {
    mood: usize,
    last_singular_present: bool,
}

impl VerbCursor {
    fn slot(&mut self, has: &dyn Fn(&str) -> bool) -> Option<String> {
        const MOODS: [&str; 3] = ["Ind", "Sub", "Imp"];
        if has("infinitive") {
            *self = Self::default();
            return Some("VerbForm=Inf".to_owned());
        }
        let tense = match (has("present"), has("past")) {
            (true, false) => "Pres",
            (false, true) => "Past",
            _ => return None,
        };
        let singular_present = tense == "Pres" && has("singular");
        for (tag, n) in [
            ("first-person", 1),
            ("second-person", 2),
            ("third-person", 3),
        ] {
            if has(tag) {
                return Some(format!(
                    "Mood=Ind|Number=Sing|Person={n}|Tense={tense}|VerbForm=Fin|Voice=Act"
                ));
            }
        }
        let number = if has("singular") {
            "Sing"
        } else if has("plural") {
            "Plur"
        } else {
            return Some(format!("Tense={tense}|VerbForm=Part"));
        };
        // Cells without a person start with the indicative plural. The next present singular
        // opens the subjunctive, and the one after it the imperative.
        if singular_present && !self.last_singular_present && self.mood < 2 {
            self.mood += 1;
        }
        self.last_singular_present = singular_present;
        let mood = MOODS[self.mood];
        let person = if mood == "Imp" { "Person=2|" } else { "" };
        Some(format!(
            "Mood={mood}|Number={number}|{person}Tense={tense}|VerbForm=Fin|Voice=Act"
        ))
    }
}

/// Position in an adjective table. Its plural cells carry the tags of the feminine singular, so
/// every cell after the dative neuter singular is left out.
#[derive(Default)]
struct AdjCursor {
    weak: bool,
    past_singular: bool,
    last_case: &'static str,
}

impl AdjCursor {
    fn slot(&mut self, has: &dyn Fn(&str) -> bool) -> Option<String> {
        let case = case(has)?;
        let gender = match (has("masculine"), has("feminine"), has("neuter")) {
            (true, false, false) => "Masc",
            (false, true, false) => "Fem",
            (false, false, true) => "Neut",
            _ => return None,
        };
        if !has("singular") {
            return None;
        }
        if case == "Nom" && gender == "Masc" && !matches!(self.last_case, "" | "Nom") {
            self.weak = true;
            self.past_singular = false;
        }
        let after_neuter_dative = self.last_case == "Dat" && self.past_singular;
        if after_neuter_dative && !(case == "Dat" && gender == "Neut") {
            return None;
        }
        self.last_case = case;
        if case == "Dat" && gender == "Neut" {
            self.past_singular = true;
        }
        let strength = if self.weak { "Weak" } else { "Strong" };
        Some(format!(
            "Case={case}|Gender={gender}|Number=Sing|Strength={strength}"
        ))
    }
}
