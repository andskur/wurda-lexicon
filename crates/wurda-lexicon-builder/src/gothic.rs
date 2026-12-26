//! Reader for the Gothic inflection tables of English Wiktionary (`got-decl-*`, `got-conj-*`).
//!
//! Wiktextract keeps the cells of these tables in order but loses some of their meaning: the
//! indicative and the subjunctive get the same tags, the passive is tagged
//! `error-unrecognized-form`, the strong and weak halves of an adjective are not told apart, and a
//! cell that repeats an earlier cell with the same tags is left out. The layout of the tables is
//! fixed, so this reader walks each table by position and puts all of that back.

use std::collections::BTreeMap;

use unicode_normalization::UnicodeNormalization;

use crate::import::{RawForm, RawRecord};
use crate::pack_writer::WiktionaryFormInput;

/// Tag that Wiktextract gives to the passive cells.
const PASSIVE: &str = "error-unrecognized-form";

/// Tags that say where a cell is. Others, such as a class number, describe the whole table.
const CELL_TAGS: [&str; 21] = [
    "nominative",
    "vocative",
    "accusative",
    "genitive",
    "dative",
    "masculine",
    "feminine",
    "neuter",
    "singular",
    "dual",
    "plural",
    "first-person",
    "second-person",
    "third-person",
    "present",
    "past",
    "infinitive",
    "participle",
    "possessive",
    "reflexive",
    PASSIVE,
];

/// What was read from the tables of one record.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct GothicTables {
    /// Forms with corrected slot tags.
    pub forms: Vec<WiktionaryFormInput>,
    /// Slots that a table marks as empty with a dash.
    pub empty_slots: Vec<String>,
    /// Cells left out, as `(form, reason)`.
    pub skipped: Vec<(String, String)>,
}

/// Transliterates Gothic letters the way Wiktionary does: `𐌴` and `𐍉` are always long.
/// Only the digraph `𐌴𐌹` is `ei`. Characters outside the Gothic alphabet stay as they are.
pub(crate) fn transliterate(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.replace("𐌴𐌹", "ei").chars() {
        let latin = match ch {
            '𐌰' => "a",
            '𐌱' => "b",
            '𐌲' => "g",
            '𐌳' => "d",
            '𐌴' => "ē",
            '𐌵' => "q",
            '𐌶' => "z",
            '𐌷' => "h",
            '𐌸' => "þ",
            '𐌹' => "i",
            '𐌺' => "k",
            '𐌻' => "l",
            '𐌼' => "m",
            '𐌽' => "n",
            '𐌾' => "j",
            '𐌿' => "u",
            '𐍀' => "p",
            '𐍂' => "r",
            '𐍃' => "s",
            '𐍄' => "t",
            '𐍅' => "w",
            '𐍆' => "f",
            '𐍇' => "x",
            '𐍈' => "ƕ",
            '𐍉' => "ō",
            other => {
                out.push(other);
                continue;
            }
        };
        out.push_str(latin);
    }
    out.nfc().collect()
}

pub(crate) fn is_gothic(text: &str) -> bool {
    text.chars()
        .any(|c| ('\u{10330}'..='\u{1034A}').contains(&c))
}

/// One cell of a table: its form (`None` for a dash) and its Wiktextract tags, sorted.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Cell {
    form: Option<String>,
    tags: String,
}

struct Block<'a> {
    template: &'a str,
    heading: &'a str,
    cells: Vec<Cell>,
}

/// Reads every inflection table of `rec`. Forms of a second table are added to those of the first.
pub(crate) fn read_tables(rec: &RawRecord, lemma: &str) -> GothicTables {
    let mut out = GothicTables::default();
    for form in rec
        .forms
        .iter()
        .take_while(|f| !has_tag(f, "table-tags"))
        .filter(|f| has_tag(f, "comparative") || has_tag(f, "superlative"))
    {
        let degree = if has_tag(form, "comparative") {
            "comparative"
        } else {
            "superlative"
        };
        if let Some(text) = cell_form(form) {
            push_form(&mut out.forms, degree, &text);
        }
    }
    for block in blocks(&rec.forms, &mut out.skipped) {
        read_block(&block, lemma, &mut out);
    }
    // A dash in one table does not empty a slot that another table fills.
    let filled: Vec<&str> = out.forms.iter().map(|f| f.slot.as_str()).collect();
    out.empty_slots.retain(|s| !filled.contains(&s.as_str()));
    out.empty_slots.sort_unstable();
    out.empty_slots.dedup();
    out
}

fn has_tag(form: &RawForm, tag: &str) -> bool {
    form.tags.iter().any(|t| t == tag)
}

fn push_form(forms: &mut Vec<WiktionaryFormInput>, slot: &str, form: &str) {
    if !forms.iter().any(|f| f.slot == slot && f.form == form) {
        forms.push(WiktionaryFormInput {
            slot: slot.to_owned(),
            form: form.to_owned(),
        });
    }
}

/// Splits the form list into tables. Each starts with a `table-tags` row.
fn blocks<'a>(forms: &'a [RawForm], skipped: &mut Vec<(String, String)>) -> Vec<Block<'a>> {
    let mut out: Vec<Block<'a>> = Vec::new();
    for form in forms {
        if has_tag(form, "table-tags") {
            out.push(Block {
                template: "",
                heading: form.form.as_str(),
                cells: Vec::new(),
            });
            continue;
        }
        let Some(block) = out.last_mut() else {
            continue;
        };
        if has_tag(form, "inflection-template") {
            block.template = form.form.as_str();
            continue;
        }
        // Spellings listed after the last table are no cells.
        if has_tag(form, "class") || has_tag(form, "alternative") {
            continue;
        }
        // The passive is tagged only in the one table that spells its heading out.
        let mut tags: Vec<&str> = form
            .tags
            .iter()
            .map(|t| match t.as_str() {
                "passive" => PASSIVE,
                other => other,
            })
            .filter(|t| CELL_TAGS.contains(t))
            .collect();
        if tags.contains(&PASSIVE) {
            tags.retain(|t| *t != "present");
        }
        tags.sort_unstable();
        let tags = tags.join(".");
        let text = form.form.trim();
        if matches!(text, "" | "-" | "\u{2014}" | "\u{2013}") {
            block.cells.push(Cell { form: None, tags });
            continue;
        }
        let Some(value) = cell_form(form) else {
            skipped.push((text.to_owned(), "cell is not a Gothic form".to_owned()));
            continue;
        };
        // A cell without a transliteration field lists the Gothic spelling and then the Latin one.
        let repeats = block
            .cells
            .iter()
            .rev()
            .take_while(|c| c.tags == tags)
            .any(|c| {
                c.form
                    .as_deref()
                    .is_some_and(|f| without_length(f) == without_length(&value))
            });
        if !repeats {
            block.cells.push(Cell {
                form: Some(value),
                tags,
            });
        }
    }
    out
}

fn without_length(text: &str) -> String {
    wurda_lexicon::text_form_key(text)
}

/// Returns the Latin form of a cell. Stars and question marks are dropped, because every table form
/// is shown as reconstructed unless a verse has it. Gothic has no capitals.
fn cell_form(form: &RawForm) -> Option<String> {
    let text = form.form.trim();
    let raw = if let Some(roman) = form.roman.as_deref() {
        roman.to_lowercase()
    } else if let Some((outside, inside)) = text.split_once(" (") {
        // `𐌿𐌲𐌺𐌰𐍂 (*ugkar)` has the transliteration in brackets, `iudaius (judaius)` a variant.
        let inside = inside.trim_end_matches(')');
        if is_gothic(outside) && !is_gothic(inside) {
            inside.to_lowercase()
        } else {
            transliterate(outside).to_lowercase()
        }
    } else {
        transliterate(text).to_lowercase()
    };
    let clean: String = raw
        .trim()
        .trim_start_matches('*')
        .trim_end_matches('?')
        .nfc()
        .collect();
    let valid = !clean.is_empty()
        && clean
            .chars()
            .all(|c| c.is_alphabetic() || matches!(c, '-' | ' '));
    // The one cell with words of explanation in it is an English note.
    (valid && clean != "and gender uncertain").then_some(clean)
}

fn read_block(block: &Block<'_>, lemma: &str, out: &mut GothicTables) {
    let has = |tag: &str| {
        block
            .cells
            .iter()
            .any(|c| c.tags.split('.').any(|t| t == tag))
    };
    if block.template == "l-self" {
        read_personal_pronouns(block, lemma, out);
    } else if has("infinitive") {
        walk(&block.cells, &verb_layout(), out);
    } else if matches!(
        block.template,
        "got-decl-adj-a" | "got-decl-adj-i" | "got-decl-adj-u"
    ) && block.heading == "no-table-tags"
    {
        walk(&block.cells, &adjective_layout(), out);
    } else {
        // Present participles are inflected weakly except for one form, so the heading `strong`
        // that Wiktextract gives them is not kept.
        let strength = match block.heading {
            _ if block.template == "got-decl-adj-pp" => None,
            "strong" => Some("strong"),
            "weak" => Some("weak"),
            _ => None,
        };
        for cell in &block.cells {
            let slot = match strength {
                Some(s) if has("masculine") => format!("{}.{s}", cell.tags),
                _ => cell.tags.clone(),
            };
            match &cell.form {
                Some(form) => push_form(&mut out.forms, &slot, form),
                None => out.empty_slots.push(slot),
            }
        }
    }
}

/// One place in a table: the tags Wiktextract gives it, and the tags it should have.
struct Place {
    tags: &'static str,
    slot: String,
    /// Which part of the table this is. A later part can repeat a cell of an earlier one.
    part: u8,
}

/// Walks the cells along the known layout. A place without a cell repeats the cell with the same
/// tags in the first part that has one, because Wiktextract writes such a cell only once.
fn walk(cells: &[Cell], layout: &[Place], out: &mut GothicTables) {
    let mut filled: BTreeMap<usize, Vec<Option<String>>> = BTreeMap::new();
    let mut at: Option<usize> = None;
    for cell in cells {
        if let Some(i) = at
            && layout[i].tags == cell.tags
        {
            filled.entry(i).or_default().push(cell.form.clone());
            continue;
        }
        let from = at.map_or(0, |i| i + 1);
        let Some(next) = (from..layout.len()).find(|&i| layout[i].tags == cell.tags) else {
            out.skipped.push((
                cell.form.clone().unwrap_or_else(|| "-".to_owned()),
                format!("cell is not where the table layout has {}", cell.tags),
            ));
            continue;
        };
        filled.entry(next).or_default().push(cell.form.clone());
        at = Some(next);
    }
    let parts_seen: Vec<u8> = filled.keys().map(|&i| layout[i].part).collect();
    for (i, place) in layout.iter().enumerate() {
        let forms = filled.get(&i).or_else(|| {
            // A part that the table does not have at all stays empty.
            if !parts_seen.contains(&place.part) {
                return None;
            }
            (0..i)
                .find(|&j| layout[j].tags == place.tags && filled.contains_key(&j))
                .and_then(|j| filled.get(&j))
        });
        let Some(forms) = forms else {
            continue;
        };
        for form in forms {
            match form {
                Some(f) => push_form(&mut out.forms, &place.slot, f),
                None => out.empty_slots.push(place.slot.clone()),
            }
        }
    }
}

/// `got-conj-*`: infinitive; indicative and subjunctive with present, past and passive side by
/// side; imperative; participles.
fn verb_layout() -> Vec<Place> {
    // Person and number in the order of the rows, with the sorted tags of the three columns.
    const ROWS: [(&str, &str, &str, &str); 8] = [
        (
            "first-person.singular",
            "first-person.present.singular",
            "first-person.past.singular",
            "error-unrecognized-form.first-person.singular",
        ),
        (
            "second-person.singular",
            "present.second-person.singular",
            "past.second-person.singular",
            "error-unrecognized-form.second-person.singular",
        ),
        (
            "singular.third-person",
            "present.singular.third-person",
            "past.singular.third-person",
            "error-unrecognized-form.singular.third-person",
        ),
        (
            "dual.first-person",
            "dual.first-person.present",
            "dual.first-person.past",
            "dual.error-unrecognized-form.first-person",
        ),
        (
            "dual.second-person",
            "dual.present.second-person",
            "dual.past.second-person",
            "dual.error-unrecognized-form.second-person",
        ),
        (
            "first-person.plural",
            "first-person.plural.present",
            "first-person.past.plural",
            "error-unrecognized-form.first-person.plural",
        ),
        (
            "plural.second-person",
            "plural.present.second-person",
            "past.plural.second-person",
            "error-unrecognized-form.plural.second-person",
        ),
        (
            "plural.third-person",
            "plural.present.third-person",
            "past.plural.third-person",
            "error-unrecognized-form.plural.third-person",
        ),
    ];
    let mut out = vec![Place {
        tags: "infinitive",
        slot: "infinitive".to_owned(),
        part: 0,
    }];
    for (part, mood) in [(1, "indicative"), (2, "subjunctive")] {
        for (row, present, past, passive) in ROWS {
            for (tags, rest) in [
                (present, "active.present"),
                (past, "active.past"),
                (passive, "passive.present"),
            ] {
                out.push(Place {
                    tags,
                    slot: format!("{mood}.{row}.{rest}"),
                    part,
                });
            }
        }
    }
    // The imperative has no first person.
    for i in [1, 2, 4, 6, 7] {
        let (row, present, _, _) = ROWS[i];
        out.push(Place {
            tags: present,
            slot: format!("imperative.{row}.active.present"),
            part: 3,
        });
    }
    for (tags, slot) in [
        ("participle.present", "participle.present"),
        ("participle.past", "participle.past"),
    ] {
        out.push(Place {
            tags,
            slot: slot.to_owned(),
            part: 4,
        });
    }
    out
}

/// `got-decl-adj-a`, `-i`, `-u`: 24 strong cells and then the same 24 places weak.
fn adjective_layout() -> Vec<Place> {
    const PLACES: [&str; 24] = [
        "masculine.nominative.singular",
        "feminine.nominative.singular",
        "neuter.nominative.singular",
        "accusative.masculine.singular",
        "accusative.feminine.singular",
        "accusative.neuter.singular",
        "genitive.masculine.singular",
        "feminine.genitive.singular",
        "genitive.neuter.singular",
        "dative.masculine.singular",
        "dative.feminine.singular",
        "dative.neuter.singular",
        "masculine.nominative.plural",
        "feminine.nominative.plural",
        "neuter.nominative.plural",
        "accusative.masculine.plural",
        "accusative.feminine.plural",
        "accusative.neuter.plural",
        "genitive.masculine.plural",
        "feminine.genitive.plural",
        "genitive.neuter.plural",
        "dative.masculine.plural",
        "dative.feminine.plural",
        "dative.neuter.plural",
    ];
    [(0, "strong"), (1, "weak")]
        .into_iter()
        .flat_map(|(part, strength)| {
            PLACES.into_iter().map(move |tags| Place {
                tags,
                slot: format!("{tags}.{strength}"),
                part,
            })
        })
        .collect()
}

/// The page of every personal pronoun shows one table with all of them. Only the person and number
/// of `lemma` are its own forms.
fn read_personal_pronouns(block: &Block<'_>, lemma: &str, out: &mut GothicTables) {
    const PLACE: [&str; 7] = [
        "first-person",
        "second-person",
        "third-person",
        "reflexive",
        "singular",
        "dual",
        "plural",
    ];
    let row_of = |cell: &Cell| -> Vec<&'static str> {
        PLACE
            .into_iter()
            .filter(|p| cell.tags.split('.').any(|t| t == *p))
            .collect()
    };
    let is_case = |cell: &Cell| !cell.tags.split('.').any(|t| t == "possessive");
    let key = without_length(lemma);
    let own = block
        .cells
        .iter()
        .find(|c| is_case(c) && c.form.as_deref().map(without_length).as_ref() == Some(&key))
        .map(row_of);
    let Some(own) = own else {
        return;
    };
    for cell in block
        .cells
        .iter()
        .filter(|c| is_case(c) && row_of(c) == own)
    {
        let slot = cell
            .tags
            .split('.')
            .filter(|t| {
                matches!(
                    *t,
                    "nominative"
                        | "accusative"
                        | "genitive"
                        | "dative"
                        | "singular"
                        | "dual"
                        | "plural"
                )
            })
            .collect::<Vec<_>>()
            .join(".");
        match &cell.form {
            Some(form) => push_form(&mut out.forms, &slot, form),
            None => out.empty_slots.push(slot),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transliterates_like_wiktionary() {
        assert_eq!(transliterate("𐌵𐌴𐌸𐌿𐌽"), "qēþun");
        assert_eq!(transliterate("𐍈𐌰𐍃"), "ƕas");
        assert_eq!(transliterate("-𐌾𐌰"), "-ja");
        assert_eq!(transliterate("𐌹𐌿𐌳𐌰𐌹𐌴𐌹𐍃"), "iudaieis");
    }

    #[test]
    fn layouts_have_the_expected_number_of_places() {
        // Infinitive, two moods with eight rows of three columns, imperative, two participles.
        assert_eq!(verb_layout().len(), 1 + 2 * 8 * 3 + 5 + 2);
        assert_eq!(adjective_layout().len(), 48);
    }

    fn cell(tags: &str, form: &str) -> Cell {
        Cell {
            form: (form != "-").then(|| form.to_owned()),
            tags: tags.to_owned(),
        }
    }

    #[test]
    fn a_repeated_cell_that_the_extract_leaves_out_comes_back() {
        // salbōn: the first person singular is salbō in the indicative and in the subjunctive, so
        // the extract has it once.
        let cells = [
            cell("infinitive", "salbōn"),
            cell("first-person.present.singular", "salbō"),
            cell("first-person.past.singular", "salbōda"),
            cell("plural.present.third-person", "salbōnd"),
            cell("first-person.past.singular", "salbōdēdjau"),
            cell("plural.present.third-person", "salbōna"),
        ];
        let mut out = GothicTables::default();
        walk(&cells, &verb_layout(), &mut out);
        assert!(out.skipped.is_empty(), "{:?}", out.skipped);
        let form = |slot: &str| -> Vec<&str> {
            out.forms
                .iter()
                .filter(|f| f.slot == slot)
                .map(|f| f.form.as_str())
                .collect()
        };
        assert_eq!(
            form("subjunctive.first-person.singular.active.present"),
            ["salbō"]
        );
        assert_eq!(
            form("subjunctive.first-person.singular.active.past"),
            ["salbōdēdjau"]
        );
        assert_eq!(
            form("subjunctive.plural.third-person.active.present"),
            ["salbōna"]
        );
        // The table has no imperative, so none is made up from the indicative.
        assert!(out.forms.iter().all(|f| !f.slot.starts_with("imperative")));
    }
}
