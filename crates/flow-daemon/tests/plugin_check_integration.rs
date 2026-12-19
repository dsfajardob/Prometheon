#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! `flow-daemon plugin check` (PLUGSDK-01) run as the built binary on the starter plugin in
//! `docs/plugin-template/`, which is its fixture: it passes with `--smoke`, a broken field exits 1
//! naming it, a tool that writes outside its data folder fails the smoke check, and bad usage
//! exits 2. The check never creates `FLOW_DATA_DIR` and leaves nothing in the temporary folder.

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// A copy of the template with each `(file, from, to)` edit made.
fn variant(template: &Path, at: &Path, edits: &[(&str, &str, &str)]) -> TestResult<PathBuf> {
    std::fs::create_dir_all(at)?;
    for name in ["prometheon-plugin.json", "server.mjs"] {
        let mut text = std::fs::read_to_string(template.join(name))?;
        for (_, from, to) in edits.iter().filter(|(file, ..)| *file == name) {
            assert!(text.contains(from), "{name} holds {from}");
            text = text.replace(from, to);
        }
        std::fs::write(at.join(name), text)?;
    }
    Ok(at.to_path_buf())
}

#[test]
fn the_check_passes_the_template_and_names_what_it_refuses() -> TestResult {
    let tmp = TempDir::new()?;
    let template = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/plugin-template");
    let broken = variant(
        &template,
        &tmp.path().join("broken"),
        &[(
            "prometheon-plugin.json",
            "\"version\": \"0.1.0\"",
            "\"version\": \"one\"",
        )],
    )?;
    let escaping = variant(
        &template,
        &tmp.path().join("escaping"),
        &[(
            "server.mjs",
            "const dataDir = process.env.PROMETHEON_PLUGIN_DATA_DIR;",
            "const dataDir = process.env.PROMETHEON_WORKSPACE_ROOT;",
        )],
    )?;
    // An action whose argument has no default, on a server that answers a call without it with a
    // JSON-RPC error: the smoke check skips that action.
    let needs_args = variant(
        &template,
        &tmp.path().join("needs-args"),
        &[
            (
                "prometheon-plugin.json",
                "\"timeout_seconds\": 10 }",
                "\"timeout_seconds\": 10, \"arguments\": [{ \"key\": \"query\", \"label\": \"Query\", \"field_type\": \"string\" }] }",
            ),
            (
                "server.mjs",
                "case 'tools/call':",
                "case 'tools/call':\n      if (msg.params?.arguments?.query === undefined) return undefined;",
            ),
        ],
    )?;
    let (app_data, temp) = (tmp.path().join("app-data"), tmp.path().join("t"));
    std::fs::create_dir_all(&temp)?;
    let missing = tmp.path().join("missing");
    let cases: [(&Path, bool, i32, &str); 5] = [
        (&template, true, 0, "Smoke check: action refresh answered."),
        (
            &broken,
            true,
            1,
            "Refused: manifest.version (invalid_manifest)",
        ),
        (
            &escaping,
            true,
            1,
            "Smoke check failed: it wrote outside its data folder: workspace/table.json",
        ),
        (
            &needs_args,
            true,
            0,
            "Smoke check: action refresh skipped: it needs arguments",
        ),
        (&missing, false, 2, "cannot be opened"),
    ];
    for (folder, smoke, code, said) in cases {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_flow-daemon"));
        cmd.args(["plugin", "check"]).arg(folder);
        if smoke {
            cmd.arg("--smoke");
        }
        let out = cmd
            .env("FLOW_DATA_DIR", &app_data)
            .env("TMPDIR", &temp)
            .stdin(Stdio::null())
            .output()?;
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            out.status.code(),
            Some(code),
            "{}: {text}",
            folder.display()
        );
        assert!(text.contains(said), "{}: {text}", folder.display());
    }
    assert!(!app_data.exists(), "the check never touches FLOW_DATA_DIR");
    assert_eq!(std::fs::read_dir(&temp)?.count(), 0, "nothing left behind");
    Ok(())
}
