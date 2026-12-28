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
//! Manifests that name removed `host_module` or `ui_module` fields are refused as incompatible.

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use serde_json::Value;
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

#[test]
fn host_module_and_ui_module_manifests_are_refused_as_incompatible() -> TestResult {
    let tmp = TempDir::new()?;
    let template = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/plugin-template");
    let host_mod = variant(
        &template,
        &tmp.path().join("host-mod"),
        &[(
            "prometheon-plugin.json",
            "\"host_api\": { \"min\": 2, \"max\": 2 },",
            "\"host_api\": { \"min\": 2, \"max\": 2 }, \"host_module\": \"prompt_lab\",",
        )],
    )?;
    let ui_mod = variant(
        &template,
        &tmp.path().join("ui-mod"),
        &[(
            "prometheon-plugin.json",
            "\"host_api\": { \"min\": 2, \"max\": 2 },",
            "\"host_api\": { \"min\": 2, \"max\": 2 }, \"ui_module\": \"knowledge\",",
        )],
    )?;
    for (folder, field) in [(&host_mod, "host_module"), (&ui_mod, "ui_module")] {
        let out = Command::new(env!("CARGO_BIN_EXE_flow-daemon"))
            .args(["plugin", "check"])
            .arg(folder)
            .env("FLOW_DATA_DIR", tmp.path().join("app-data"))
            .stdin(Stdio::null())
            .output()?;
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.code(), Some(1), "{text}");
        assert!(
            text.contains(&format!("Refused: manifest.{field}")),
            "{text}"
        );
        assert!(text.contains(&format!("It uses {field}")), "{text}");
    }
    Ok(())
}

#[test]
fn plugin_check_prints_third_party_notice_and_refuses_bad_notice_text() -> TestResult {
    let tmp = TempDir::new()?;
    let app_data = tmp.path().join("app-data");
    let make = |name: &str, manifest: Value| -> TestResult<PathBuf> {
        let dir = tmp.path().join(name);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(
            dir.join("prometheon-plugin.json"),
            serde_json::to_string_pretty(&manifest)?,
        )?;
        std::fs::write(dir.join("SKILL.md"), "# Skill\n")?;
        Ok(dir)
    };
    let with_grants = make(
        "with-grants",
        serde_json::json!({
            "schema_version": 2,
            "plugin_id": "notice-with-grants",
            "name": "Notice Plugin",
            "version": "1.2.3",
            "description": "Plugin requesting host grants.",
            "author": "Ada Lovelace",
            "capabilities": ["skill"],
            "skill_file": "SKILL.md",
            "permissions": {
                "uses_grants": ["runs.start", "records.read", "definitions.propose"]
            }
        }),
    )?;
    let no_author = make(
        "no-author",
        serde_json::json!({
            "schema_version": 1,
            "plugin_id": "notice-no-author",
            "name": "Anonymous Plugin",
            "version": "0.1.0",
            "description": "Plugin without stated author or grants.",
            "capabilities": ["skill"],
            "skill_file": "SKILL.md"
        }),
    )?;
    let bad_author = make(
        "bad-author",
        serde_json::json!({
            "schema_version": 1,
            "plugin_id": "notice-bad-author",
            "name": "Bad Author Plugin",
            "version": "0.1.0",
            "description": "Author holds a bidi override.",
            "author": "Ada\u{202e}ecalevoL",
            "capabilities": ["skill"],
            "skill_file": "SKILL.md"
        }),
    )?;

    let run = |dir: &Path| -> TestResult<(Option<i32>, String)> {
        let out = Command::new(env!("CARGO_BIN_EXE_flow-daemon"))
            .args(["plugin", "check"])
            .arg(dir)
            .env("FLOW_DATA_DIR", &app_data)
            .stdin(Stdio::null())
            .output()?;
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        Ok((out.status.code(), text))
    };

    let (code, text) = run(&with_grants)?;
    assert_eq!(code, Some(0), "{text}");
    for expected in [
        "Before install you confirm its notice:",
        "Made by Ada Lovelace, as its manifest says.",
        "It runs programs on this computer, as you.",
        "It can ask to start agent runs, which spend your own CLI subscriptions (runs.start).",
        "It can ask to read this project's sessions and past runs, through the runs it starts (records.read).",
        "It can ask to propose changes to your agents and flows (definitions.propose).",
        "Installing gives none of these: you give each one afterwards.",
        "Prometheon has not reviewed it and cannot answer for what it does.",
    ] {
        assert!(text.contains(expected), "missing '{expected}' in:\n{text}");
    }

    let (code, text) = run(&no_author)?;
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("No stated author."), "{text}");
    assert!(
        !text.contains("Installing gives none of these"),
        "unexpected grants line in:\n{text}"
    );
    assert!(
        text.contains("Prometheon has not reviewed it and cannot answer for what it does."),
        "{text}"
    );

    let (code, text) = run(&bad_author)?;
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("Refused: manifest.author"), "{text}");

    assert!(!app_data.exists(), "the check never touches FLOW_DATA_DIR");
    Ok(())
}
