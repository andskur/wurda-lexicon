//! Thin standalone runner building the Lexicon pack, exports, manifest draft, and diff report.
//!
//! Top-level `wurda build lexicon` CLI orchestration lives in `wurda`.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;

use wurda_lexicon_builder::{
    BuildError, BuildExtraOptions, BuildMode, BuildRequest, ClarkHallSource, DataRepoLayout,
    MAX_PACK_BYTES, PINNED_CLARK_HALL_SHA256, PINNED_ZOEGA_SHA256, WordListRequest, ZoegaSource,
    build_word_list_pack, run_build_with_options,
};

enum CliExit {
    Ok,
    ReleaseBlocked(String),
    Failed(String),
}

fn main() {
    match run_cli() {
        CliExit::Ok => {}
        CliExit::ReleaseBlocked(msg) => {
            eprintln!("release blocked: {msg}");
            process::exit(2);
        }
        CliExit::Failed(msg) => {
            eprintln!("error: {msg}");
            process::exit(1);
        }
    }
}

fn run_cli() -> CliExit {
    match parse_and_run() {
        Ok(()) => CliExit::Ok,
        Err(CliErr::Blocked(msg)) => CliExit::ReleaseBlocked(msg),
        Err(CliErr::Other(msg)) => CliExit::Failed(msg),
    }
}

enum CliErr {
    Blocked(String),
    Other(String),
}

fn parse_and_run() -> Result<(), CliErr> {
    let mut data_repo: Option<PathBuf> = None;
    let mut config_override: Option<PathBuf> = None;
    let mut extract: Option<PathBuf> = None;
    let mut output_dir: Option<PathBuf> = None;
    let mut language = "gem-pro".to_owned();
    let mut data_version: Option<String> = None;
    let mut build_date: Option<String> = None;
    let mut mode = BuildMode::Preview;
    let mut prev_pack: Option<PathBuf> = None;
    let mut download_base_url: Option<String> = None;
    let mut clark_hall_path: Option<PathBuf> = None;
    let mut text_path: Option<PathBuf> = None;
    let mut zoega_path: Option<PathBuf> = None;
    let mut zoega_sha256: Option<String> = None;
    let mut cross_pack: Option<PathBuf> = None;
    let mut word_list: Option<PathBuf> = None;
    let mut write_id_map: Option<PathBuf> = None;

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                print_usage();
                return Ok(());
            }
            "--data-repo" => {
                data_repo = Some(PathBuf::from(next_val(&mut args, "--data-repo")?));
            }
            "--config" => {
                config_override = Some(PathBuf::from(next_val(&mut args, "--config")?));
            }
            "--extract" => {
                extract = Some(PathBuf::from(next_val(&mut args, "--extract")?));
            }
            "--output-dir" => {
                output_dir = Some(PathBuf::from(next_val(&mut args, "--output-dir")?));
            }
            "--language" => language = next_val(&mut args, "--language")?,
            "--data-version" => data_version = Some(next_val(&mut args, "--data-version")?),
            "--build-date" => build_date = Some(next_val(&mut args, "--build-date")?),
            "--mode" => {
                let raw = next_val(&mut args, "--mode")?;
                mode = match raw.as_str() {
                    "preview" => BuildMode::Preview,
                    "release" => BuildMode::Release,
                    _ => {
                        return Err(CliErr::Other(format!(
                            "invalid --mode '{raw}': expected preview or release"
                        )));
                    }
                };
            }
            "--prev-pack" => {
                prev_pack = Some(PathBuf::from(next_val(&mut args, "--prev-pack")?));
            }
            "--download-base-url" => {
                download_base_url = Some(next_val(&mut args, "--download-base-url")?);
            }
            "--clark-hall" => {
                clark_hall_path = Some(PathBuf::from(next_val(&mut args, "--clark-hall")?));
            }
            "--text" => {
                text_path = Some(PathBuf::from(next_val(&mut args, "--text")?));
            }
            "--zoega" => {
                zoega_path = Some(PathBuf::from(next_val(&mut args, "--zoega")?));
            }
            "--zoega-sha256" => {
                zoega_sha256 = Some(next_val(&mut args, "--zoega-sha256")?);
            }
            "--cross-pack" => {
                cross_pack = Some(PathBuf::from(next_val(&mut args, "--cross-pack")?));
            }
            "--word-list" => {
                word_list = Some(PathBuf::from(next_val(&mut args, "--word-list")?));
            }
            "--write-id-map" => {
                write_id_map = Some(PathBuf::from(next_val(&mut args, "--write-id-map")?));
            }
            other => {
                return Err(CliErr::Other(format!(
                    "unknown argument '{other}' (see --help)"
                )));
            }
        }
    }

    let data_repo =
        data_repo.ok_or_else(|| CliErr::Other("missing required --data-repo <PATH>".to_owned()))?;
    if let Some(config_path) = word_list {
        return run_word_list(
            &config_path,
            &data_repo,
            cross_pack.as_deref(),
            output_dir.as_deref(),
            data_version.as_deref(),
            download_base_url.as_deref(),
        );
    }
    let extract =
        extract.ok_or_else(|| CliErr::Other("missing required --extract <PATH>".to_owned()))?;
    let output_dir = output_dir
        .ok_or_else(|| CliErr::Other("missing required --output-dir <PATH>".to_owned()))?;
    let data_version = data_version.ok_or_else(|| {
        CliErr::Other("missing required --data-version <YYYY.MM.DD-N>".to_owned())
    })?;
    let build_date = build_date
        .ok_or_else(|| CliErr::Other("missing required --build-date <YYYY-MM-DD>".to_owned()))?;

    let prev_bytes = prev_pack
        .as_ref()
        .map(fs::read)
        .transpose()
        .map_err(|err| CliErr::Other(format!("failed to read --prev-pack: {err}")))?;

    let mut repo = DataRepoLayout::from_root(&data_repo, &language);
    if let Some(cfg) = config_override {
        repo.config_path = cfg;
    }
    let zoega_src = zoega_path.as_ref().map(|p| ZoegaSource {
        path: p.as_path(),
        sha256: zoega_sha256.as_deref().unwrap_or(PINNED_ZOEGA_SHA256),
    });
    match run_build_with_options(
        &BuildRequest {
            language: &language,
            data_version: &data_version,
            build_date: &build_date,
            mode,
            repo: &repo,
            extract_path: &extract,
            output_dir: &output_dir,
            previous_pack_bytes: prev_bytes.as_deref(),
            download_base_url: download_base_url.as_deref(),
            alphabet: None,
            morphology: None,
        },
        MAX_PACK_BYTES,
        &BuildExtraOptions {
            zoega: zoega_src,
            clark_hall: clark_hall_path.as_ref().map(|p| ClarkHallSource {
                path: p.as_path(),
                sha256: PINNED_CLARK_HALL_SHA256,
            }),
            cross_pack: cross_pack.as_deref(),
            text: text_path.as_deref(),
        },
    ) {
        Ok(out) => {
            if let Some(id_map_out) = &write_id_map {
                let Some(updated) = &out.updated_id_map else {
                    return Err(CliErr::Other(
                        "--write-id-map requires --mode release".to_owned(),
                    ));
                };
                updated
                    .write_path(id_map_out)
                    .map_err(|err| CliErr::Other(format!("failed to write id map: {err}")))?;
                println!("id_map: {}", id_map_out.display());
            }
            println!("pack: {}", out.pack_path.display());
            println!("sha256: {}", out.pack_sha256);
            println!("sqlite: {}", out.sqlite_zst_path.display());
            println!("jsonl: {}", out.jsonl_zst_path.display());
            println!("manifest: {}", out.manifest_path.display());
            println!("report.json: {}", out.report_json_path.display());
            println!("report.md: {}", out.report_md_path.display());
            println!(
                "counts: entries={} senses={} forms={} blocking_errors={} diagnostic_counts={:?}",
                out.report.counts.entries,
                out.report.counts.senses,
                out.report.counts.forms,
                out.report.errors.len(),
                out.report.diagnostic_counts
            );
            Ok(())
        }
        Err(BuildError::ReleaseBlocked(report)) => Err(CliErr::Blocked(format!(
            "blocking_errors={} error_counts={:?} diagnostic_counts={:?} report.json={} report.md={}",
            report.errors.len(),
            report.error_counts,
            report.diagnostic_counts,
            output_dir.join("report.json").display(),
            output_dir.join("report.md").display()
        ))),
        Err(err) => Err(CliErr::Other(err.to_string())),
    }
}

fn run_word_list(
    config_path: &Path,
    data_repo: &Path,
    related_pack: Option<&Path>,
    output_dir: Option<&Path>,
    data_version: Option<&str>,
    download_base_url: Option<&str>,
) -> Result<(), CliErr> {
    let missing = |flag: &str| CliErr::Other(format!("missing required {flag}"));
    let out = build_word_list_pack(&WordListRequest {
        config_path,
        works_path: &data_repo.join("sources").join("works.yaml"),
        related_pack: related_pack.ok_or_else(|| missing("--cross-pack <PATH>"))?,
        data_version: data_version.ok_or_else(|| missing("--data-version <YYYY.MM.DD-N>"))?,
        output_dir: output_dir.ok_or_else(|| missing("--output-dir <PATH>"))?,
        download_base_url,
        max_pack_bytes: MAX_PACK_BYTES,
    })
    .map_err(|err| CliErr::Other(err.to_string()))?;
    println!("pack: {}", out.pack_path.display());
    println!("sha256: {}", out.report.pack_sha256);
    println!("manifest: {}", out.manifest_path.display());
    println!(
        "counts: words={} form_lines={} forms={} linked_words={} related_entries={} words_with_runes={} bytes={}",
        out.report.words,
        out.report.form_lines,
        out.report.forms,
        out.report.linked_words,
        out.report.related_entries,
        out.report.words_with_runes,
        out.report.pack_bytes
    );
    Ok(())
}

fn next_val(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, CliErr> {
    args.next()
        .ok_or_else(|| CliErr::Other(format!("missing value for {flag}")))
}

fn print_usage() {
    println!(
        "Usage: wurda-lexicon-build --data-repo <PATH> --extract <PATH> --output-dir <PATH> --data-version <YYYY.MM.DD-N> --build-date <YYYY-MM-DD> [OPTIONS]

Options:
  --language <CODE>           Target language code (default: gem-pro)
  --config <PATH>             Override config TOML path (default: config/<lang>.toml or config/build.toml)
  --mode <preview|release>    Build mode (default: preview)
  --prev-pack <PATH>          Previous .wpk pack for diff reporting
  --download-base-url <URL>   Override manifest download URL prefix
  --clark-hall <PATH>         Optional Clark Hall (1916) text, Project Gutenberg 31543-0.txt
  --text <PATH>               Optional TEI file of the text in the language's `text` setting
  --zoega <PATH>              Optional Zoega (1910) zoega-no-markup.json file
  --zoega-sha256 <HEX>        Expected SHA-256 of --zoega (defaults to pinned 1.2.5 digest)
  --cross-pack <PATH>         Optional verified sibling-language .wpk pack for cross links
  --word-list <PATH>          Build from the word list of a text edition (its word-list.toml);
                              needs only --data-repo, --cross-pack, --output-dir and --data-version
  -h, --help                  Show this help message"
    );
}
