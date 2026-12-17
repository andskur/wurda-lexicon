//! Thin standalone runner building the Lexicon pack, exports, manifest draft, and diff report.
//!
//! Top-level `wurda build lexicon` CLI orchestration lives in `SF-388` (`wurda`).

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process;

use wurda_lexicon_builder::{BuildError, BuildMode, BuildRequest, DataRepoLayout, run_build};

fn main() {
    if let Err(msg) = run_cli() {
        eprintln!("error: {msg}");
        process::exit(1);
    }
}

fn run_cli() -> Result<(), String> {
    let mut data_repo: Option<PathBuf> = None;
    let mut extract: Option<PathBuf> = None;
    let mut output_dir: Option<PathBuf> = None;
    let mut language = "gem-pro".to_owned();
    let mut data_version = "2026.10.01-1".to_owned();
    let mut build_date = "2026-10-30".to_owned();
    let mut mode = BuildMode::Preview;
    let mut prev_pack: Option<PathBuf> = None;
    let mut download_base_url: Option<String> = None;

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                print_usage();
                return Ok(());
            }
            "--data-repo" => data_repo = Some(PathBuf::from(next_val(&mut args, "--data-repo")?)),
            "--extract" => extract = Some(PathBuf::from(next_val(&mut args, "--extract")?)),
            "--output-dir" => {
                output_dir = Some(PathBuf::from(next_val(&mut args, "--output-dir")?))
            }
            "--language" => language = next_val(&mut args, "--language")?,
            "--data-version" => data_version = next_val(&mut args, "--data-version")?,
            "--build-date" => build_date = next_val(&mut args, "--build-date")?,
            "--mode" => {
                let raw = next_val(&mut args, "--mode")?;
                mode = match raw.as_str() {
                    "preview" => BuildMode::Preview,
                    "release" => BuildMode::Release,
                    _ => {
                        return Err(format!(
                            "invalid --mode '{raw}': expected preview or release"
                        ));
                    }
                };
            }
            "--prev-pack" => prev_pack = Some(PathBuf::from(next_val(&mut args, "--prev-pack")?)),
            "--download-base-url" => {
                download_base_url = Some(next_val(&mut args, "--download-base-url")?);
            }
            other => return Err(format!("unknown argument '{other}' (see --help)")),
        }
    }

    let data_repo = data_repo.ok_or_else(|| "missing required --data-repo <PATH>".to_owned())?;
    let extract = extract.ok_or_else(|| "missing required --extract <PATH>".to_owned())?;
    let output_dir = output_dir.ok_or_else(|| "missing required --output-dir <PATH>".to_owned())?;

    let prev_bytes = prev_pack
        .as_ref()
        .map(fs::read)
        .transpose()
        .map_err(|err| format!("failed to read --prev-pack: {err}"))?;

    let repo = DataRepoLayout::from_root(&data_repo, &language);
    match run_build(&BuildRequest {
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
    }) {
        Ok(out) => {
            println!("pack: {}", out.pack_path.display());
            println!("sha256: {}", out.pack_sha256);
            println!("sqlite: {}", out.sqlite_zst_path.display());
            println!("jsonl: {}", out.jsonl_zst_path.display());
            println!("manifest: {}", out.manifest_path.display());
            println!("report.json: {}", out.report_json_path.display());
            println!("report.md: {}", out.report_md_path.display());
            println!(
                "counts: entries={} senses={} forms={} errors={}",
                out.report.counts.entries,
                out.report.counts.senses,
                out.report.counts.forms,
                out.report.errors.len()
            );
            Ok(())
        }
        Err(BuildError::ReleaseBlocked(report)) => Err(format!(
            "release blocked ({} blocking error(s)): {:?}\n{}",
            report.errors.len(),
            report.error_counts,
            report.to_markdown()
        )),
        Err(err) => Err(err.to_string()),
    }
}

fn next_val(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    args.next()
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn print_usage() {
    println!(
        "Usage: wurda-lexicon-build --data-repo <PATH> --extract <PATH> --output-dir <PATH> [OPTIONS]

Options:
  --language <CODE>           Target language code (default: gem-pro)
  --data-version <VERSION>    Data version YYYY.MM.DD-N (default: 2026.10.01-1)
  --build-date <DATE>         ISO build date YYYY-MM-DD (default: 2026-10-30)
  --mode <preview|release>    Build mode (default: preview)
  --prev-pack <PATH>          Previous .wpk pack for diff reporting
  --download-base-url <URL>   Override manifest download URL prefix
  -h, --help                  Show this help message"
    );
}
