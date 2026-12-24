//! SQLite and JSONL dataset exporters with licence and attribution metadata.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;

use rusqlite::{Connection, params};
use serde::Serialize;
use thiserror::Error;
use wurda_lexicon::{
    AffixKind, EtymologyRelation, FormOrigin, Gender, NameKind, OverrideKind, Pack, PackCounts,
    PackError, PackSource, Pos, Position, RedirectRecord, RedirectTarget, Resolution,
    ResolvedDescendant, ResolvedReview, ResolvedSource, ReviewStatus,
};

use crate::extract::{ZSTD_COMPRESSION_LEVEL, sha256_file};
use crate::pack_writer::{
    DescendantInput, EntryInput, EtymologyInput, EtymologyLinkInput, FactInput, FormInput,
    FormOverrideInput, GlossInput, NameInput, PackInput, PackMetaInput, ReviewInput, SenseInput,
    SourceInput, WiktionaryFormInput,
};

/// Errors returned while writing SQLite or JSONL exports.
#[derive(Debug, Error)]
pub enum ExportError {
    /// Filesystem I/O failure.
    #[error("export I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// SQLite database error.
    #[error("SQLite export error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    /// JSON serialization failure.
    #[error("JSONL export error: {0}")]
    Json(#[from] serde_json::Error),

    /// Reader error while reconstructing pack contents for lossless verification.
    #[error("pack reader error: {0}")]
    Pack(#[from] PackError),

    /// Reconstructed pack output differed from the expected JSONL export.
    #[error("lossless verification mismatch: {0}")]
    LosslessMismatch(String),
}

#[derive(Serialize)]
struct JsonlMetaLine<'a> {
    record_type: &'static str,
    data_version: &'a str,
    languages: &'a [String],
    licence: &'a str,
    attribution: &'a str,
    builder_version: &'a str,
    alphabet_rule_pack: Option<&'a str>,
    morphology_table_pack: Option<&'a str>,
    orthography_majors: &'a BTreeMap<String, u16>,
    sources: &'a [PackSource],
    redirects: Vec<JsonlRedirect<'a>>,
    counts: PackCounts,
}

#[derive(Serialize)]
struct JsonlRedirect<'a> {
    old_id: &'a str,
    status: &'static str,
    target_id: Option<&'a str>,
}

#[derive(Serialize)]
struct JsonlFact<'a, T> {
    value: T,
    source: JsonlSource<'a>,
    review: JsonlReview<'a>,
}

#[derive(Serialize)]
struct JsonlEntryLine<'a> {
    record_type: &'static str,
    id: &'a str,
    lang: &'a str,
    lemma: &'a str,
    pos: &'static str,
    affix: Option<&'static str>,
    gender: Option<JsonlFact<'a, &'static str>>,
    class: Option<JsonlFact<'a, &'a str>>,
    stems: Option<JsonlFact<'a, &'a [String]>>,
    overrides: Vec<JsonlOverride<'a>>,
    rune_keys: &'a [String],
    senses: Vec<JsonlSense<'a>>,
    forms: Vec<JsonlForm<'a>>,
    wiktionary_forms: Vec<JsonlWiktionaryForm<'a>>,
    etymology_text: Option<&'a str>,
    etymology_links: Vec<JsonlEtymLink<'a>>,
    descendants: Vec<JsonlDescendant<'a>>,
    name: Option<JsonlName<'a>>,
    sources: Vec<JsonlSource<'a>>,
    review: JsonlReview<'a>,
}

#[derive(Serialize)]
struct JsonlSense<'a> {
    id: &'a str,
    tags: &'a [String],
    glosses: Vec<JsonlGloss<'a>>,
}

#[derive(Serialize)]
struct JsonlGloss<'a> {
    lang: &'a str,
    text: &'a str,
    source: JsonlSource<'a>,
    review: JsonlReview<'a>,
}

#[derive(Serialize)]
struct JsonlForm<'a> {
    slot: &'a str,
    form: &'a str,
    origin: &'static str,
    rune_keys: &'a [String],
}

#[derive(Serialize)]
struct JsonlWiktionaryForm<'a> {
    slot: &'a str,
    form: &'a str,
}

#[derive(Serialize)]
struct JsonlEtymLink<'a> {
    relation: &'static str,
    lang: &'a str,
    term: Option<&'a str>,
    gloss: Option<&'a str>,
    target_id: Option<&'a str>,
    source: JsonlSource<'a>,
    review: JsonlReview<'a>,
}

#[derive(Serialize)]
struct JsonlDescendant<'a> {
    lang: &'a str,
    term: &'a str,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    roman: Option<&'a str>,
    target_id: Option<&'a str>,
    uncertain: bool,
    source: JsonlSource<'a>,
    review: JsonlReview<'a>,
    children: Vec<JsonlDescendant<'a>>,
}

#[derive(Serialize)]
struct JsonlName<'a> {
    kind: &'static str,
    positions: Vec<&'static str>,
    compounding_stem: Option<&'a str>,
    gender: Option<&'static str>,
    sources: Vec<JsonlSource<'a>>,
    review: JsonlReview<'a>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum JsonlSource<'a> {
    Wiktionary {
        page: &'a str,
        url: &'a str,
        dump_date: &'a str,
    },
    Work {
        work: &'a str,
        locator: &'a str,
    },
    Inscription {
        inscription: &'a str,
    },
}

#[derive(Serialize)]
struct JsonlReview<'a> {
    status: &'static str,
    by: Option<&'a str>,
    date: Option<&'a str>,
}

#[derive(Serialize)]
struct JsonlOverride<'a> {
    kind: &'static str,
    slot: &'a str,
    form: Option<&'a str>,
    source: JsonlSource<'a>,
    review: JsonlReview<'a>,
}

/// Writes the JSONL export to `writer` (metadata line first, followed by entries sorted by ID).
pub fn write_jsonl_export<W: Write>(
    writer: &mut W,
    input: &PackInput,
) -> Result<usize, ExportError> {
    let counts = compute_counts(input);
    let mut redirects: Vec<&RedirectRecord> = input.redirects.iter().collect();
    redirects.sort_by(|a, b| a.old_id.cmp(&b.old_id));
    let meta_redirects = redirects
        .iter()
        .map(|r| match &r.target {
            RedirectTarget::Redirect(to) => JsonlRedirect {
                old_id: &r.old_id,
                status: "redirect",
                target_id: Some(to.as_str()),
            },
            RedirectTarget::Retired => JsonlRedirect {
                old_id: &r.old_id,
                status: "retired",
                target_id: None,
            },
        })
        .collect();

    let meta_line = JsonlMetaLine {
        record_type: "meta",
        data_version: &input.meta.data_version,
        languages: &input.meta.languages,
        licence: &input.meta.licence,
        attribution: &input.meta.attribution,
        builder_version: &input.meta.builder_version,
        alphabet_rule_pack: input.meta.alphabet_rule_pack.as_deref(),
        morphology_table_pack: input.meta.morphology_table_pack.as_deref(),
        orthography_majors: &input.meta.orthography_majors,
        sources: &input.meta.sources,
        redirects: meta_redirects,
        counts,
    };
    serde_json::to_writer(&mut *writer, &meta_line)?;
    writer.write_all(b"\n")?;

    let mut entries: Vec<&EntryInput> = input.entries.iter().collect();
    entries.sort_by(|a, b| a.id.cmp(&b.id));
    for entry in &entries {
        let line = to_jsonl_entry(entry);
        serde_json::to_writer(&mut *writer, &line)?;
        writer.write_all(b"\n")?;
    }
    writer.flush()?;
    Ok(entries.len())
}

fn source_from_resolved(src: ResolvedSource) -> SourceInput {
    match src {
        ResolvedSource::Wiktionary {
            page,
            url,
            dump_date,
        } => SourceInput::Wiktionary {
            page,
            url,
            dump_date,
        },
        ResolvedSource::Work { work, locator } => SourceInput::Work { work, locator },
        ResolvedSource::Inscription { inscription } => SourceInput::Inscription { inscription },
    }
}

fn review_from_resolved(rev: ResolvedReview) -> ReviewInput {
    ReviewInput {
        status: rev.status,
        by: rev.by,
        date: rev.date,
    }
}

fn descendant_from_resolved(d: ResolvedDescendant) -> DescendantInput {
    DescendantInput {
        lang: d.lang,
        term: d.term,
        roman: d.roman,
        target_id: d.target_id,
        uncertain: d.uncertain,
        source: source_from_resolved(d.source),
        review: review_from_resolved(d.review),
        children: d
            .children
            .into_iter()
            .map(descendant_from_resolved)
            .collect(),
    }
}

/// Reconstructs a full [`PackInput`] using only public Format 2.0 [`Pack`] reader APIs.
pub fn reconstruct_pack_input_from_pack(pack: &Pack) -> Result<PackInput, PackError> {
    let meta = pack.meta();
    let entry_count = meta.counts.entries;
    let mut entries = Vec::with_capacity(entry_count as usize);
    for idx in 0..entry_count {
        let view = pack.entry_by_index_result(idx)?;
        let rec = view.record();
        let forms_view = pack.forms_by_index_result(idx)?;
        let etym_view = pack.etymology_by_index_result(idx)?;

        let gender = match &rec.gender {
            Some(f) => Some(FactInput {
                value: f.value,
                source: source_from_resolved(pack.resolve_source_id(f.source)?),
                review: review_from_resolved(pack.resolve_review_id(f.review)?),
            }),
            None => None,
        };
        let class = match &rec.class {
            Some(f) => Some(FactInput {
                value: pack.string_result(f.value)?,
                source: source_from_resolved(pack.resolve_source_id(f.source)?),
                review: review_from_resolved(pack.resolve_review_id(f.review)?),
            }),
            None => None,
        };
        let stems = match &rec.stems {
            Some(f) => Some(FactInput {
                value: f
                    .value
                    .iter()
                    .map(|&sid| pack.string_result(sid))
                    .collect::<Result<Vec<_>, _>>()?,
                source: source_from_resolved(pack.resolve_source_id(f.source)?),
                review: review_from_resolved(pack.resolve_review_id(f.review)?),
            }),
            None => None,
        };

        let overrides = rec
            .overrides
            .iter()
            .map(|ov| {
                Ok(FormOverrideInput {
                    kind: ov.kind,
                    slot: pack.string_result(ov.slot)?,
                    form: ov.form.map(|sid| pack.string_result(sid)).transpose()?,
                    source: source_from_resolved(pack.resolve_source_id(ov.source)?),
                    review: review_from_resolved(pack.resolve_review_id(ov.review)?),
                })
            })
            .collect::<Result<Vec<_>, PackError>>()?;

        let senses = rec
            .senses
            .iter()
            .map(|s| {
                let glosses = s
                    .glosses
                    .iter()
                    .map(|g| {
                        Ok(GlossInput {
                            lang: pack.string_result(g.lang)?,
                            text: pack.string_result(g.text)?,
                            source: source_from_resolved(pack.resolve_source_id(g.source)?),
                            review: review_from_resolved(pack.resolve_review_id(g.review)?),
                        })
                    })
                    .collect::<Result<Vec<_>, PackError>>()?;
                let tags = s
                    .tags
                    .iter()
                    .map(|&sid| pack.string_result(sid))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(SenseInput {
                    id: pack.string_result(s.id)?,
                    glosses,
                    tags,
                })
            })
            .collect::<Result<Vec<_>, PackError>>()?;

        let name = match &rec.name {
            Some(n) => Some(NameInput {
                kind: n.kind,
                positions: n.positions.clone(),
                compounding_stem: n
                    .compounding_stem
                    .map(|sid| pack.string_result(sid))
                    .transpose()?,
                gender: n.gender,
                sources: n
                    .sources
                    .iter()
                    .map(|&sid| Ok(source_from_resolved(pack.resolve_source_id(sid)?)))
                    .collect::<Result<Vec<_>, PackError>>()?,
                review: review_from_resolved(pack.resolve_review_id(n.review)?),
            }),
            None => None,
        };

        let wiktionary_forms = rec
            .wiktionary_forms
            .iter()
            .map(|wf| {
                Ok(WiktionaryFormInput {
                    slot: pack.string_result(wf.slot)?,
                    form: pack.string_result(wf.form)?,
                })
            })
            .collect::<Result<Vec<_>, PackError>>()?;

        let rune_keys = rec
            .rune_keys
            .iter()
            .map(|&rk| pack.resolve_rune_key(rk))
            .collect::<Result<Vec<_>, _>>()?;

        let sources = rec
            .sources
            .iter()
            .map(|&sid| Ok(source_from_resolved(pack.resolve_source_id(sid)?)))
            .collect::<Result<Vec<_>, PackError>>()?;
        let review = review_from_resolved(pack.resolve_review_id(rec.review)?);

        let forms = forms_view
            .forms()
            .rows
            .iter()
            .map(|row| {
                Ok(FormInput {
                    slot: pack.string_result(row.slot)?,
                    form: pack.string_result(row.form)?,
                    origin: row.origin,
                    rune_keys: row
                        .rune_keys
                        .iter()
                        .map(|&rk| pack.resolve_rune_key(rk))
                        .collect::<Result<Vec<_>, _>>()?,
                })
            })
            .collect::<Result<Vec<_>, PackError>>()?;

        let etym_text = etym_view
            .etymology()
            .text
            .map(|sid| pack.string_result(sid))
            .transpose()?;
        let etym_links = etym_view
            .resolved_links()?
            .into_iter()
            .map(|l| EtymologyLinkInput {
                relation: l.relation,
                lang: l.lang,
                term: l.term,
                gloss: l.gloss,
                target_id: l.target_id,
                source: source_from_resolved(l.source),
                review: review_from_resolved(l.review),
            })
            .collect();
        let (desc_tree, truncated) = etym_view.descendants_tree_bounded(usize::MAX)?;
        if truncated {
            return Err(PackError::Archive(format!(
                "descendant tree truncated while reconstructing entry {}",
                view.id()
            )));
        }
        let descendants = desc_tree
            .into_iter()
            .map(descendant_from_resolved)
            .collect();

        entries.push(EntryInput {
            id: view.id().to_owned(),
            lang: pack.string_result(rec.lang)?,
            lemma: view.lemma().to_owned(),
            pos: rec.pos,
            affix: rec.affix,
            gender,
            class,
            stems,
            overrides,
            senses,
            name,
            wiktionary_forms,
            rune_keys,
            sources,
            review,
            forms,
            etymology: EtymologyInput {
                text: etym_text,
                links: etym_links,
                descendants,
            },
        });
    }

    Ok(PackInput {
        meta: PackMetaInput {
            data_version: meta.data_version.clone(),
            languages: meta.languages.clone(),
            sources: meta.sources.clone(),
            licence: meta.licence.clone(),
            attribution: meta.attribution.clone(),
            builder_version: meta.builder_version.clone(),
            alphabet_rule_pack: meta.alphabet_rule_pack.clone(),
            morphology_table_pack: meta.morphology_table_pack.clone(),
            orthography_majors: meta.orthography_majors.clone(),
        },
        entries,
        redirects: pack.redirects().to_vec(),
    })
}

/// Verifies that `pack` reproduces `expected_jsonl`, name element lists, and redirects losslessly.
pub fn verify_pack_matches_jsonl(pack: &Pack, expected_jsonl: &[u8]) -> Result<usize, ExportError> {
    let reconstructed = reconstruct_pack_input_from_pack(pack)?;

    for (pos, label) in [(Position::First, "first"), (Position::Second, "second")] {
        let mut expected_ids: Vec<String> = reconstructed
            .entries
            .iter()
            .filter(|e| e.name.as_ref().is_some_and(|n| n.positions.contains(&pos)))
            .map(|e| e.id.clone())
            .collect();
        expected_ids.sort();
        let actual_ids: Vec<String> = pack.name_elements(pos).into_iter().map(|r| r.id).collect();
        if actual_ids != expected_ids {
            return Err(ExportError::LosslessMismatch(format!(
                "name_elements({label}) mismatch: expected {} entries, got {}",
                expected_ids.len(),
                actual_ids.len()
            )));
        }
    }

    for rec in pack.redirects() {
        let res = pack.resolve(&rec.old_id);
        let ok = match &rec.target {
            RedirectTarget::Retired => matches!(res, Resolution::Retired),
            RedirectTarget::Redirect(target) => match res {
                Resolution::Redirected { to, .. } => to == *target,
                _ => false,
            },
        };
        if !ok {
            return Err(ExportError::LosslessMismatch(format!(
                "redirect resolution mismatch for '{}'",
                rec.old_id
            )));
        }
    }

    let mut actual_jsonl = Vec::new();
    let count = write_jsonl_export(&mut actual_jsonl, &reconstructed)?;
    let expected_str = std::str::from_utf8(expected_jsonl)
        .map_err(|e| ExportError::LosslessMismatch(format!("expected JSONL invalid UTF-8: {e}")))?;
    let actual_str = std::str::from_utf8(&actual_jsonl)
        .map_err(|e| ExportError::LosslessMismatch(format!("actual JSONL invalid UTF-8: {e}")))?;

    let expected_lines: Vec<&str> = expected_str.lines().collect();
    let actual_lines: Vec<&str> = actual_str.lines().collect();
    if expected_lines.len() != actual_lines.len() {
        return Err(ExportError::LosslessMismatch(format!(
            "line count mismatch: expected {}, got {}",
            expected_lines.len(),
            actual_lines.len()
        )));
    }
    for (idx, (exp, act)) in expected_lines.iter().zip(actual_lines.iter()).enumerate() {
        if exp != act {
            return Err(ExportError::LosslessMismatch(format!(
                "JSONL line {} differs:\n  expected: {exp}\n  actual:   {act}",
                idx + 1
            )));
        }
    }
    Ok(count)
}

/// Writes the JSONL export atomically to `path`.
pub fn write_jsonl_export_file(path: &Path, input: &PackInput) -> Result<usize, ExportError> {
    let tmp = sibling_temp_path(path, "jsonl.tmp");
    let result = (|| {
        let file = File::create(&tmp)?;
        let mut writer = BufWriter::new(file);
        let count = write_jsonl_export(&mut writer, input)?;
        Ok(count)
    })();
    match result {
        Ok(count) => {
            fs::rename(&tmp, path)?;
            Ok(count)
        }
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            Err(err)
        }
    }
}

/// Writes the SQLite export atomically to `path` with all spec tables, provenance columns, and metadata.
pub fn write_sqlite_export_file(path: &Path, input: &PackInput) -> Result<usize, ExportError> {
    let tmp = sibling_temp_path(path, "sqlite.tmp");
    if tmp.exists() {
        let _ = fs::remove_file(&tmp);
    }
    let result = write_sqlite_inner(&tmp, input);
    match result {
        Ok(count) => {
            fs::rename(&tmp, path)?;
            Ok(count)
        }
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            Err(err)
        }
    }
}

/// Compresses `src` with zstd at [`ZSTD_COMPRESSION_LEVEL`] into `dst` atomically and returns SHA-256.
pub fn compress_asset_zst(src: &Path, dst: &Path) -> Result<String, ExportError> {
    let tmp = sibling_temp_path(dst, "zst.tmp");
    let result = (|| -> Result<(), ExportError> {
        let mut input = BufReader::new(File::open(src)?);
        let out = File::create(&tmp)?;
        let mut encoder = zstd::stream::write::Encoder::new(out, ZSTD_COMPRESSION_LEVEL)?;
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            encoder.write_all(&buf[..n])?;
        }
        let inner = encoder.finish()?;
        inner.sync_all()?;
        Ok(())
    })();
    match result {
        Ok(()) => {
            fs::rename(&tmp, dst)?;
            let digest = sha256_file(dst).map_err(std::io::Error::other)?;
            Ok(digest)
        }
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            Err(err)
        }
    }
}

fn write_sqlite_inner(path: &Path, input: &PackInput) -> Result<usize, ExportError> {
    let mut conn = Connection::open(path)?;
    conn.execute_batch(
        "
        PRAGMA journal_mode = OFF;
        PRAGMA synchronous = OFF;
        CREATE TABLE meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        CREATE TABLE sources (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            licence TEXT NOT NULL,
            url TEXT NOT NULL,
            attribution TEXT NOT NULL
        );
        CREATE TABLE entries (
            id TEXT PRIMARY KEY,
            lang TEXT NOT NULL,
            lemma TEXT NOT NULL,
            pos TEXT NOT NULL,
            affix TEXT,
            gender TEXT,
            gender_source_json TEXT,
            gender_review_json TEXT,
            class TEXT,
            class_source_json TEXT,
            class_review_json TEXT,
            stems_json TEXT,
            stems_source_json TEXT,
            stems_review_json TEXT,
            overrides_json TEXT NOT NULL,
            rune_keys_json TEXT NOT NULL,
            sources_json TEXT NOT NULL,
            review_json TEXT NOT NULL
        );
        CREATE TABLE overrides (
            entry_id TEXT NOT NULL,
            override_index INTEGER NOT NULL,
            kind TEXT NOT NULL,
            slot TEXT NOT NULL,
            form TEXT,
            source_json TEXT NOT NULL,
            review_json TEXT NOT NULL,
            PRIMARY KEY (entry_id, override_index)
        );
        CREATE TABLE senses (
            entry_id TEXT NOT NULL,
            sense_index INTEGER NOT NULL,
            sense_id TEXT NOT NULL,
            tags_json TEXT NOT NULL,
            PRIMARY KEY (entry_id, sense_index)
        );
        CREATE TABLE glosses (
            entry_id TEXT NOT NULL,
            sense_index INTEGER NOT NULL,
            gloss_index INTEGER NOT NULL,
            lang TEXT NOT NULL,
            text TEXT NOT NULL,
            source_json TEXT NOT NULL,
            review_json TEXT NOT NULL,
            PRIMARY KEY (entry_id, sense_index, gloss_index)
        );
        CREATE TABLE forms (
            entry_id TEXT NOT NULL,
            form_index INTEGER NOT NULL,
            slot TEXT NOT NULL,
            form TEXT NOT NULL,
            origin TEXT NOT NULL,
            rune_keys_json TEXT NOT NULL,
            PRIMARY KEY (entry_id, form_index)
        );
        CREATE TABLE wiktionary_forms (
            entry_id TEXT NOT NULL,
            form_index INTEGER NOT NULL,
            slot TEXT NOT NULL,
            form TEXT NOT NULL,
            PRIMARY KEY (entry_id, form_index)
        );
        CREATE TABLE etymology (
            entry_id TEXT NOT NULL,
            link_index INTEGER NOT NULL,
            text TEXT,
            relation TEXT,
            lang TEXT,
            term TEXT,
            gloss TEXT,
            target_id TEXT,
            source_json TEXT,
            review_json TEXT,
            PRIMARY KEY (entry_id, link_index)
        );
        CREATE TABLE descendants (
            entry_id TEXT NOT NULL,
            node_index INTEGER NOT NULL,
            parent_index INTEGER,
            lang TEXT NOT NULL,
            term TEXT NOT NULL,
            roman TEXT,
            target_id TEXT,
            uncertain INTEGER NOT NULL,
            source_json TEXT NOT NULL,
            review_json TEXT NOT NULL,
            PRIMARY KEY (entry_id, node_index)
        );
        CREATE TABLE names (
            entry_id TEXT PRIMARY KEY,
            kind TEXT NOT NULL,
            positions_json TEXT NOT NULL,
            compounding_stem TEXT,
            gender TEXT,
            sources_json TEXT NOT NULL,
            review_json TEXT NOT NULL
        );
        CREATE TABLE redirects (
            old_id TEXT PRIMARY KEY,
            status TEXT NOT NULL,
            target_id TEXT
        );
        ",
    )?;

    let counts = compute_counts(input);
    let tx = conn.transaction()?;

    {
        let mut meta_stmt = tx.prepare("INSERT INTO meta (key, value) VALUES (?1, ?2)")?;
        meta_stmt.execute(params!["data_version", &input.meta.data_version])?;
        meta_stmt.execute(params![
            "languages",
            serde_json::to_string(&input.meta.languages)?
        ])?;
        meta_stmt.execute(params!["licence", &input.meta.licence])?;
        meta_stmt.execute(params!["attribution", &input.meta.attribution])?;
        meta_stmt.execute(params!["builder_version", &input.meta.builder_version])?;
        meta_stmt.execute(params![
            "alphabet_rule_pack",
            input.meta.alphabet_rule_pack.as_deref().unwrap_or("")
        ])?;
        meta_stmt.execute(params![
            "morphology_table_pack",
            input.meta.morphology_table_pack.as_deref().unwrap_or("")
        ])?;
        meta_stmt.execute(params![
            "orthography_majors",
            serde_json::to_string(&input.meta.orthography_majors)?
        ])?;
        meta_stmt.execute(params!["counts", serde_json::to_string(&counts)?])?;

        let mut src_stmt = tx.prepare(
            "INSERT INTO sources (id, name, licence, url, attribution) VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        let mut sorted_sources: Vec<&PackSource> = input.meta.sources.iter().collect();
        sorted_sources.sort_by(|a, b| a.id.cmp(&b.id));
        for src in sorted_sources {
            src_stmt.execute(params![
                src.id,
                src.name,
                src.licence,
                src.url,
                src.attribution
            ])?;
        }

        let mut redir_stmt =
            tx.prepare("INSERT INTO redirects (old_id, status, target_id) VALUES (?1, ?2, ?3)")?;
        let mut sorted_redirects: Vec<&RedirectRecord> = input.redirects.iter().collect();
        sorted_redirects.sort_by(|a, b| a.old_id.cmp(&b.old_id));
        for redir in sorted_redirects {
            match &redir.target {
                RedirectTarget::Redirect(to) => {
                    redir_stmt.execute(params![redir.old_id, "redirect", Some(to.as_str())])?;
                }
                RedirectTarget::Retired => {
                    redir_stmt.execute(params![redir.old_id, "retired", Option::<&str>::None])?;
                }
            }
        }

        let mut entry_stmt = tx.prepare(
            "INSERT INTO entries (
                id, lang, lemma, pos, affix,
                gender, gender_source_json, gender_review_json,
                class, class_source_json, class_review_json,
                stems_json, stems_source_json, stems_review_json,
                overrides_json, rune_keys_json, sources_json, review_json
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
        )?;
        let mut override_stmt = tx.prepare(
            "INSERT INTO overrides (entry_id, override_index, kind, slot, form, source_json, review_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?;
        let mut sense_stmt = tx.prepare(
            "INSERT INTO senses (entry_id, sense_index, sense_id, tags_json) VALUES (?1, ?2, ?3, ?4)",
        )?;
        let mut gloss_stmt = tx.prepare(
            "INSERT INTO glosses (entry_id, sense_index, gloss_index, lang, text, source_json, review_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?;
        let mut form_stmt = tx.prepare(
            "INSERT INTO forms (entry_id, form_index, slot, form, origin, rune_keys_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        let mut wik_form_stmt = tx.prepare(
            "INSERT INTO wiktionary_forms (entry_id, form_index, slot, form) VALUES (?1, ?2, ?3, ?4)",
        )?;
        let mut etym_stmt = tx.prepare(
            "INSERT INTO etymology (entry_id, link_index, text, relation, lang, term, gloss, target_id, source_json, review_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )?;
        let mut desc_stmt = tx.prepare(
            "INSERT INTO descendants (entry_id, node_index, parent_index, lang, term, roman, target_id, uncertain, source_json, review_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )?;
        let mut name_stmt = tx.prepare(
            "INSERT INTO names (entry_id, kind, positions_json, compounding_stem, gender, sources_json, review_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?;

        let mut entries: Vec<&EntryInput> = input.entries.iter().collect();
        entries.sort_by(|a, b| a.id.cmp(&b.id));
        for entry in entries {
            let gender_src = entry
                .gender
                .as_ref()
                .map(|g| serde_json::to_string(&to_jsonl_source(&g.source)))
                .transpose()?;
            let gender_rev = entry
                .gender
                .as_ref()
                .map(|g| serde_json::to_string(&to_jsonl_review(&g.review)))
                .transpose()?;
            let class_src = entry
                .class
                .as_ref()
                .map(|c| serde_json::to_string(&to_jsonl_source(&c.source)))
                .transpose()?;
            let class_rev = entry
                .class
                .as_ref()
                .map(|c| serde_json::to_string(&to_jsonl_review(&c.review)))
                .transpose()?;
            let stems_json = entry
                .stems
                .as_ref()
                .map(|s| serde_json::to_string(&s.value))
                .transpose()?;
            let stems_src = entry
                .stems
                .as_ref()
                .map(|s| serde_json::to_string(&to_jsonl_source(&s.source)))
                .transpose()?;
            let stems_rev = entry
                .stems
                .as_ref()
                .map(|s| serde_json::to_string(&to_jsonl_review(&s.review)))
                .transpose()?;

            let overrides: Vec<JsonlOverride<'_>> = entry
                .overrides
                .iter()
                .map(|ov| JsonlOverride {
                    kind: override_kind_str(ov.kind),
                    slot: &ov.slot,
                    form: ov.form.as_deref(),
                    source: to_jsonl_source(&ov.source),
                    review: to_jsonl_review(&ov.review),
                })
                .collect();
            let sources: Vec<JsonlSource<'_>> = entry.sources.iter().map(to_jsonl_source).collect();
            entry_stmt.execute(params![
                entry.id,
                entry.lang,
                entry.lemma,
                pos_str(entry.pos),
                entry.affix.map(affix_str),
                entry.gender.as_ref().map(|g| gender_str(g.value)),
                gender_src,
                gender_rev,
                entry.class.as_ref().map(|c| c.value.as_str()),
                class_src,
                class_rev,
                stems_json,
                stems_src,
                stems_rev,
                serde_json::to_string(&overrides)?,
                serde_json::to_string(&entry.rune_keys)?,
                serde_json::to_string(&sources)?,
                serde_json::to_string(&to_jsonl_review(&entry.review))?,
            ])?;

            for (o_idx, ov) in entry.overrides.iter().enumerate() {
                override_stmt.execute(params![
                    entry.id,
                    o_idx as i64,
                    override_kind_str(ov.kind),
                    ov.slot,
                    ov.form,
                    serde_json::to_string(&to_jsonl_source(&ov.source))?,
                    serde_json::to_string(&to_jsonl_review(&ov.review))?,
                ])?;
            }

            for (s_idx, sense) in entry.senses.iter().enumerate() {
                sense_stmt.execute(params![
                    entry.id,
                    s_idx as i64,
                    sense.id,
                    serde_json::to_string(&sense.tags)?,
                ])?;
                for (g_idx, gloss) in sense.glosses.iter().enumerate() {
                    gloss_stmt.execute(params![
                        entry.id,
                        s_idx as i64,
                        g_idx as i64,
                        gloss.lang,
                        gloss.text,
                        serde_json::to_string(&to_jsonl_source(&gloss.source))?,
                        serde_json::to_string(&to_jsonl_review(&gloss.review))?,
                    ])?;
                }
            }

            for (f_idx, form) in entry.forms.iter().enumerate() {
                form_stmt.execute(params![
                    entry.id,
                    f_idx as i64,
                    form.slot,
                    form.form,
                    form_origin_str(form.origin),
                    serde_json::to_string(&form.rune_keys)?,
                ])?;
            }

            for (w_idx, wf) in entry.wiktionary_forms.iter().enumerate() {
                wik_form_stmt.execute(params![entry.id, w_idx as i64, wf.slot, wf.form])?;
            }

            if let Some(text) = &entry.etymology.text {
                etym_stmt.execute(params![
                    entry.id,
                    -1i64,
                    text,
                    Option::<&str>::None,
                    Option::<&str>::None,
                    Option::<&str>::None,
                    Option::<&str>::None,
                    Option::<&str>::None,
                    Option::<&str>::None,
                    Option::<&str>::None,
                ])?;
            }
            for (l_idx, link) in entry.etymology.links.iter().enumerate() {
                etym_stmt.execute(params![
                    entry.id,
                    l_idx as i64,
                    Option::<&str>::None,
                    etym_rel_str(link.relation),
                    link.lang,
                    link.term,
                    link.gloss,
                    link.target_id,
                    serde_json::to_string(&to_jsonl_source(&link.source))?,
                    serde_json::to_string(&to_jsonl_review(&link.review))?,
                ])?;
            }

            let mut flat_desc = Vec::new();
            flatten_descendants(&entry.etymology.descendants, None, &mut flat_desc);
            for (idx, (parent_idx, node)) in flat_desc.into_iter().enumerate() {
                desc_stmt.execute(params![
                    entry.id,
                    idx as i64,
                    parent_idx.map(|p| p as i64),
                    node.lang,
                    node.term,
                    node.roman,
                    node.target_id,
                    i64::from(node.uncertain),
                    serde_json::to_string(&to_jsonl_source(&node.source))?,
                    serde_json::to_string(&to_jsonl_review(&node.review))?,
                ])?;
            }

            if let Some(name) = &entry.name {
                let positions: Vec<&str> =
                    name.positions.iter().copied().map(pos_dir_str).collect();
                let name_sources: Vec<JsonlSource<'_>> =
                    name.sources.iter().map(to_jsonl_source).collect();
                name_stmt.execute(params![
                    entry.id,
                    name_kind_str(name.kind),
                    serde_json::to_string(&positions)?,
                    name.compounding_stem,
                    name.gender.map(gender_str),
                    serde_json::to_string(&name_sources)?,
                    serde_json::to_string(&to_jsonl_review(&name.review))?,
                ])?;
            }
        }
    }

    tx.commit()?;
    Ok(input.entries.len())
}

fn flatten_descendants<'a>(
    nodes: &'a [DescendantInput],
    parent_idx: Option<usize>,
    out: &mut Vec<(Option<usize>, &'a DescendantInput)>,
) {
    for node in nodes {
        let my_idx = out.len();
        out.push((parent_idx, node));
        flatten_descendants(&node.children, Some(my_idx), out);
    }
}

fn compute_counts(input: &PackInput) -> PackCounts {
    let mut counts = PackCounts {
        entries: input.entries.len() as u32,
        redirects: input.redirects.len() as u32,
        ..PackCounts::default()
    };
    for e in &input.entries {
        counts.senses = counts.senses.saturating_add(e.senses.len() as u32);
        counts.forms = counts.forms.saturating_add(e.forms.len() as u32);
        if e.name.is_some() {
            counts.names = counts.names.saturating_add(1);
        }
        counts.etymology_links = counts
            .etymology_links
            .saturating_add(e.etymology.links.len() as u32);
        counts.descendants = counts
            .descendants
            .saturating_add(count_descendants(&e.etymology.descendants) as u32);
    }
    counts
}

fn count_descendants(nodes: &[DescendantInput]) -> usize {
    nodes
        .iter()
        .map(|n| 1 + count_descendants(&n.children))
        .sum()
}

fn sibling_temp_path(target: &Path, ext: &str) -> std::path::PathBuf {
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("export");
    target.with_file_name(format!(".{file_name}.{}.{}", std::process::id(), ext))
}

fn to_jsonl_fact<'a, T, U>(fact: &'a FactInput<T>, value: U) -> JsonlFact<'a, U> {
    JsonlFact {
        value,
        source: to_jsonl_source(&fact.source),
        review: to_jsonl_review(&fact.review),
    }
}

fn to_jsonl_entry(entry: &EntryInput) -> JsonlEntryLine<'_> {
    JsonlEntryLine {
        record_type: "entry",
        id: &entry.id,
        lang: &entry.lang,
        lemma: &entry.lemma,
        pos: pos_str(entry.pos),
        affix: entry.affix.map(affix_str),
        gender: entry
            .gender
            .as_ref()
            .map(|g| to_jsonl_fact(g, gender_str(g.value))),
        class: entry
            .class
            .as_ref()
            .map(|c| to_jsonl_fact(c, c.value.as_str())),
        stems: entry
            .stems
            .as_ref()
            .map(|s| to_jsonl_fact(s, s.value.as_slice())),
        overrides: entry
            .overrides
            .iter()
            .map(|ov| JsonlOverride {
                kind: override_kind_str(ov.kind),
                slot: &ov.slot,
                form: ov.form.as_deref(),
                source: to_jsonl_source(&ov.source),
                review: to_jsonl_review(&ov.review),
            })
            .collect(),
        rune_keys: &entry.rune_keys,
        senses: entry
            .senses
            .iter()
            .map(|s| JsonlSense {
                id: &s.id,
                tags: &s.tags,
                glosses: s
                    .glosses
                    .iter()
                    .map(|g| JsonlGloss {
                        lang: &g.lang,
                        text: &g.text,
                        source: to_jsonl_source(&g.source),
                        review: to_jsonl_review(&g.review),
                    })
                    .collect(),
            })
            .collect(),
        forms: entry
            .forms
            .iter()
            .map(|f| JsonlForm {
                slot: &f.slot,
                form: &f.form,
                origin: form_origin_str(f.origin),
                rune_keys: &f.rune_keys,
            })
            .collect(),
        wiktionary_forms: entry
            .wiktionary_forms
            .iter()
            .map(|wf| JsonlWiktionaryForm {
                slot: &wf.slot,
                form: &wf.form,
            })
            .collect(),
        etymology_text: entry.etymology.text.as_deref(),
        etymology_links: entry
            .etymology
            .links
            .iter()
            .map(to_jsonl_etym_link)
            .collect(),
        descendants: entry
            .etymology
            .descendants
            .iter()
            .map(to_jsonl_descendant)
            .collect(),
        name: entry.name.as_ref().map(|n| JsonlName {
            kind: name_kind_str(n.kind),
            positions: n.positions.iter().copied().map(pos_dir_str).collect(),
            compounding_stem: n.compounding_stem.as_deref(),
            gender: n.gender.map(gender_str),
            sources: n.sources.iter().map(to_jsonl_source).collect(),
            review: to_jsonl_review(&n.review),
        }),
        sources: entry.sources.iter().map(to_jsonl_source).collect(),
        review: to_jsonl_review(&entry.review),
    }
}

fn to_jsonl_etym_link(link: &EtymologyLinkInput) -> JsonlEtymLink<'_> {
    JsonlEtymLink {
        relation: etym_rel_str(link.relation),
        lang: &link.lang,
        term: link.term.as_deref(),
        gloss: link.gloss.as_deref(),
        target_id: link.target_id.as_deref(),
        source: to_jsonl_source(&link.source),
        review: to_jsonl_review(&link.review),
    }
}

fn to_jsonl_descendant(node: &DescendantInput) -> JsonlDescendant<'_> {
    JsonlDescendant {
        lang: &node.lang,
        term: &node.term,
        roman: node.roman.as_deref(),
        target_id: node.target_id.as_deref(),
        uncertain: node.uncertain,
        source: to_jsonl_source(&node.source),
        review: to_jsonl_review(&node.review),
        children: node.children.iter().map(to_jsonl_descendant).collect(),
    }
}

fn to_jsonl_source(src: &SourceInput) -> JsonlSource<'_> {
    match src {
        SourceInput::Wiktionary {
            page,
            url,
            dump_date,
        } => JsonlSource::Wiktionary {
            page,
            url,
            dump_date,
        },
        SourceInput::Work { work, locator } => JsonlSource::Work { work, locator },
        SourceInput::Inscription { inscription } => JsonlSource::Inscription { inscription },
    }
}

fn to_jsonl_review(rev: &ReviewInput) -> JsonlReview<'_> {
    JsonlReview {
        status: match rev.status {
            ReviewStatus::Imported => "imported",
            ReviewStatus::Reviewed => "reviewed",
            ReviewStatus::Verified => "verified",
        },
        by: rev.by.as_deref(),
        date: rev.date.as_deref(),
    }
}

const fn pos_str(pos: Pos) -> &'static str {
    match pos {
        Pos::Noun => "NOUN",
        Pos::Propn => "PROPN",
        Pos::Verb => "VERB",
        Pos::Adj => "ADJ",
        Pos::Adv => "ADV",
        Pos::Pron => "PRON",
        Pos::Det => "DET",
        Pos::Num => "NUM",
        Pos::Adp => "ADP",
        Pos::Cconj => "CCONJ",
        Pos::Part => "PART",
        Pos::Intj => "INTJ",
        Pos::X => "X",
    }
}

const fn affix_str(a: AffixKind) -> &'static str {
    match a {
        AffixKind::Prefix => "prefix",
        AffixKind::Suffix => "suffix",
    }
}

const fn gender_str(g: Gender) -> &'static str {
    match g {
        Gender::Masc => "Masc",
        Gender::Fem => "Fem",
        Gender::Neut => "Neut",
    }
}

const fn override_kind_str(k: OverrideKind) -> &'static str {
    match k {
        OverrideKind::Form => "form",
        OverrideKind::Addition => "addition",
        OverrideKind::Defective => "defective",
        OverrideKind::FullTable => "full_table",
    }
}

const fn form_origin_str(o: FormOrigin) -> &'static str {
    match o {
        FormOrigin::Generated => "generated",
        FormOrigin::Overridden => "overridden",
        FormOrigin::Wiktionary => "wiktionary",
        FormOrigin::Curated => "curated",
    }
}

const fn etym_rel_str(r: EtymologyRelation) -> &'static str {
    match r {
        EtymologyRelation::Inherited => "inherited",
        EtymologyRelation::Derived => "derived",
        EtymologyRelation::Borrowed => "borrowed",
        EtymologyRelation::Cognate => "cognate",
        EtymologyRelation::Uncertain => "uncertain",
    }
}

const fn name_kind_str(k: NameKind) -> &'static str {
    match k {
        NameKind::Name => "name",
        NameKind::Element => "element",
    }
}

const fn pos_dir_str(p: Position) -> &'static str {
    match p {
        Position::First => "first",
        Position::Second => "second",
    }
}
