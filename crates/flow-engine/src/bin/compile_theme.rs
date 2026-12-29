#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `compile-theme`: checks a theme pack folder against the contract and writes what the
//! compiler makes of it, as `export-types` does for the bindings (EPC-025, ENGINE-03).
//!
//! ```text
//! compile-theme <pack folder> [--scope root|preview|builtin] [--out <folder>] [--name <stem>]
//!               [--contract <file>] [--base <folder>] [--check]
//! ```
//!
//! It writes `<out>/<stem>.css` (the stylesheet) and `<out>/<stem>.runtime.json` (the runtime
//! object). The stem is the pack id unless `--name` gives one; `--out` is the current folder
//! unless given. The contract and the built-in pack are read from `definitions/` of the
//! current folder unless given, so run it from the repository root. `--check` writes nothing
//! and exits 1 when either file differs from what it would write.
//!
//! The golden files of the compiler are made with it:
//!
//! ```text
//! cargo run -p flow-engine --bin compile-theme -- definitions/themes/base --scope builtin --name default --out tests/fixtures/compiled-themes
//! cargo run -p flow-engine --bin compile-theme -- tests/fixtures/themes/sentinel --out tests/fixtures/compiled-themes
//! cargo run -p flow-engine --bin compile-theme -- tests/fixtures/themes/extreme --out tests/fixtures/compiled-themes
//! ```

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use flow_contracts::ThemePackTheme;
use flow_engine::theme_compile::{CompileInput, CompileScope, compile_theme};
use flow_engine::theme_contract::ThemeContract;
use flow_engine::theme_pack::{ThemeCheckContext, ThemePackEntry, check_theme_pack};

const USAGE: &str = "usage: compile-theme <pack folder> [--scope root|preview|builtin] [--out <folder>] [--name <stem>] [--contract <file>] [--base <folder>] [--check]";

struct Args {
    pack: PathBuf,
    scope: CompileScope,
    out: PathBuf,
    name: Option<String>,
    contract: PathBuf,
    base: PathBuf,
    check: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut args = std::env::args().skip(1);
    let mut pack = None;
    let mut parsed = Args {
        pack: PathBuf::new(),
        scope: CompileScope::Root,
        out: PathBuf::from("."),
        name: None,
        contract: PathBuf::from("definitions/theme-contract.json"),
        base: PathBuf::from("definitions/themes/base"),
        check: false,
    };
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .ok_or_else(|| format!("{arg} needs a value\n{USAGE}"))
        };
        match arg.as_str() {
            "--scope" => {
                parsed.scope = match value()?.as_str() {
                    "root" => CompileScope::Root,
                    "preview" => CompileScope::Preview,
                    "builtin" => CompileScope::Builtin,
                    other => return Err(format!("unknown scope {other}\n{USAGE}")),
                }
            }
            "--out" => parsed.out = PathBuf::from(value()?),
            "--name" => parsed.name = Some(value()?),
            "--contract" => parsed.contract = PathBuf::from(value()?),
            "--base" => parsed.base = PathBuf::from(value()?),
            "--check" => parsed.check = true,
            "--help" | "-h" => return Err(USAGE.to_owned()),
            _ if pack.is_none() && !arg.starts_with('-') => pack = Some(PathBuf::from(arg)),
            _ => return Err(format!("unexpected argument {arg}\n{USAGE}")),
        }
    }
    parsed.pack = pack.ok_or_else(|| USAGE.to_owned())?;
    Ok(parsed)
}

/// Every file under `root`, with its path inside the pack and whether it is a link (a link is
/// never followed: the check refuses it).
fn read_folder(root: &Path) -> Result<Vec<(String, Vec<u8>, bool)>, String> {
    let mut files = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let entries = fs::read_dir(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        for entry in entries {
            let path = entry.map_err(|e| e.to_string())?.path();
            let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
            let inside = path
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            if meta.file_type().is_symlink() {
                files.push((inside, Vec::new(), true));
            } else if meta.is_dir() {
                folders.push(path);
            } else {
                let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                files.push((inside, bytes, false));
            }
        }
    }
    files.sort();
    Ok(files)
}

fn run() -> Result<ExitCode, String> {
    let args = parse_args()?;
    let contract_bytes =
        fs::read(&args.contract).map_err(|e| format!("{}: {e}", args.contract.display()))?;
    let contract = ThemeContract::from_slice(&contract_bytes)
        .map_err(|e| format!("{}: {e:?}", args.contract.display()))?;
    let base_file = args.base.join("theme.json");
    let base: ThemePackTheme = serde_json::from_slice(
        &fs::read(&base_file).map_err(|e| format!("{}: {e}", base_file.display()))?,
    )
    .map_err(|e| format!("{}: {e}", base_file.display()))?;
    let files = read_folder(&args.pack)?;
    let entries: Vec<ThemePackEntry<'_>> = files
        .iter()
        .map(|(path, bytes, link)| ThemePackEntry {
            path,
            bytes,
            link: *link,
        })
        .collect();
    let checked = check_theme_pack(
        &entries,
        &ThemeCheckContext {
            contract: &contract,
            base: &base,
            core_version: env!("CARGO_PKG_VERSION"),
            builtin: args.scope == CompileScope::Builtin,
            installed: false,
        },
    )
    .map_err(|refusal| format!("the pack is refused: {refusal:?}"))?;
    let compiled = compile_theme(&CompileInput {
        contract: &contract,
        base: &base,
        pack: &checked,
        files: &entries,
        scope: args.scope,
    })
    .map_err(|e| e.to_string())?;
    for skipped in &compiled.skipped {
        eprintln!("compile-theme: left out {skipped}");
    }
    let stem = args
        .name
        .clone()
        .unwrap_or_else(|| checked.manifest.id.0.clone());
    let runtime =
        serde_json::to_string_pretty(&compiled.pack.runtime).map_err(|e| e.to_string())? + "\n";
    let outputs = [
        (
            args.out.join(format!("{stem}.css")),
            compiled.pack.stylesheet,
        ),
        (args.out.join(format!("{stem}.runtime.json")), runtime),
    ];
    if args.check {
        let stale: Vec<String> = outputs
            .iter()
            .filter(|(path, text)| fs::read_to_string(path).ok().as_deref() != Some(text.as_str()))
            .map(|(path, _)| path.display().to_string())
            .collect();
        if stale.is_empty() {
            return Ok(ExitCode::SUCCESS);
        }
        eprintln!("compile-theme: stale: {}", stale.join(", "));
        return Ok(ExitCode::from(1));
    }
    fs::create_dir_all(&args.out).map_err(|e| format!("{}: {e}", args.out.display()))?;
    for (path, text) in &outputs {
        fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))?;
        println!("compile-theme: wrote {}", path.display());
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(message) => {
            eprintln!("compile-theme: {message}");
            ExitCode::from(2)
        }
    }
}
