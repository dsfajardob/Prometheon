#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{env, path::PathBuf, process::ExitCode};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(target) = args.first() else {
        eprintln!("Usage: export-types <output-path> [--check]");
        return ExitCode::FAILURE;
    };
    let check_only = args.get(1).is_some_and(|flag| flag == "--check");
    let output_path = PathBuf::from(target);

    if check_only {
        let rendered = match flow_contracts::export::render_typescript() {
            Ok(content) => content,
            Err(err) => {
                eprintln!("{err}");
                return ExitCode::FAILURE;
            }
        };
        let existing = match std::fs::read_to_string(&output_path) {
            Ok(content) => content,
            Err(err) => {
                eprintln!(
                    "Failed to read existing bindings at {}: {err}. Run `pnpm run types:export`.",
                    output_path.display()
                );
                return ExitCode::FAILURE;
            }
        };
        if existing != rendered {
            eprintln!(
                "TypeScript bindings at {} are out of sync with Rust contracts. Run `pnpm run types:export`.",
                output_path.display()
            );
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    match flow_contracts::export::export_typescript_to(&output_path) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}
