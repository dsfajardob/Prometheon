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
//! The shipped `plugins/prompt-lab` (LAB-06) passes the check, spends quota, writes only its data
//! folder, contributes read-only agents named in no source file, and is available, not installed.

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use flow_daemon::library_db::LibraryConfigStore;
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

fn json_at(path: &Path) -> TestResult<Value> {
    Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
}

/// Whether any `.rs`, `.ts` or `.tsx` file under `dir` holds one of `ids`.
fn source_names(dir: &Path, ids: &[String]) -> Option<PathBuf> {
    let skip = ["node_modules", "dist", "target", ".git"];
    std::fs::read_dir(dir).ok()?.flatten().find_map(|e| {
        let path = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            return (!skip.contains(&name.as_str())).then(|| source_names(&path, ids))?;
        }
        let code = [".rs", ".ts", ".tsx"].iter().any(|x| name.ends_with(x));
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        (code && ids.iter().any(|id| text.contains(id.as_str()))).then_some(path)
    })
}

#[test]
fn the_prompt_lab_plugin_passes_the_check_and_is_available_not_installed() -> TestResult {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let (repo, plugins) = (crate_dir.join("../.."), crate_dir.join("../../plugins"));
    let dir = plugins.join("prompt-lab");
    let m = json_at(&dir.join("prometheon-plugin.json"))?;
    // AC1: the manifest's modules, permissions and settings.
    assert_eq!(
        (&m["host_module"], &m["ui_module"]),
        (&"prompt_lab".into(), &"prompt_lab".into())
    );
    assert_eq!(m["permissions"]["spends_quota"], true);
    assert!(
        m["permissions"]["writes"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
    let settings = m["settings_schema"].as_array().ok_or("settings_schema")?;
    let default_of = |key: &str| {
        settings
            .iter()
            .find(|s| s["key"] == key)
            .map(|s| &s["default_value"])
    };
    for (key, default) in [
        ("max_runs_per_experiment", Value::from(12)),
        ("max_tokens_per_experiment", Value::from(400_000)),
        ("judge_allowed", Value::from(true)),
        ("coach_agent_id", Value::from("")),
        ("coach_trigger", Value::from("manual")),
    ] {
        assert_eq!(default_of(key), Some(&default), "{key}");
    }
    // AC2: read-only data agents with a fresh context and bounded budgets, named in no source.
    let files = m["contributes"]["agents"].as_array().ok_or("agents")?;
    let mut ids = Vec::new();
    for file in files.iter().filter_map(Value::as_str) {
        let a = json_at(&dir.join(file))?;
        let tools = &a["tools"];
        assert_eq!(
            (&tools["edit"], &tools["shell"], &tools["web"]),
            (&false.into(), &false.into(), &false.into()),
            "{file}"
        );
        assert_eq!(
            (&a["output_contract"]["kind"], &a["context_mode"]),
            (&"data".into(), &"fresh".into()),
            "{file}"
        );
        let (secs, turns) = (
            a["budgets"]["timeout_secs"].as_u64(),
            a["budgets"]["max_turns"].as_u64(),
        );
        assert!(
            secs.is_some_and(|s| s <= 600) && turns.is_some_and(|t| t <= 10),
            "{file}"
        );
        ids.push(a["agent_id"].as_str().ok_or("agent_id")?.to_owned());
    }
    assert_eq!(ids.len(), 3);
    for src in ["crates", "packages"] {
        assert!(
            repo.join(src).is_dir(),
            "{src} is scanned from the repo root"
        );
        assert_eq!(
            source_names(&repo.join(src), &ids),
            None,
            "an agent id in {src}"
        );
    }
    // AC3: one general rubric on a 1 to 5 scale with weighted criteria.
    let rubric = json_at(&dir.join("rubrics/general.json"))?;
    assert_eq!(
        (&rubric["scale"]["min"], &rubric["scale"]["max"]),
        (&1.into(), &5.into())
    );
    let criteria = rubric["criteria"].as_array().ok_or("criteria")?;
    assert!(
        !criteria.is_empty()
            && criteria
                .iter()
                .all(|c| c["weight"].as_u64().is_some_and(|w| w > 0))
    );
    // AC4: the check passes (it is refused only for the missing module until the module ships),
    // and on a fresh data folder the plugin is a bundled one with no install record.
    let tmp = TempDir::new()?;
    let out = Command::new(env!("CARGO_BIN_EXE_flow-daemon"))
        .args(["plugin", "check"])
        .arg(&dir)
        .env("FLOW_DATA_DIR", tmp.path().join("app-data"))
        .stdin(Stdio::null())
        .output()?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    // The check passes (so the plugin list would not call it incompatible): its host module is
    // compiled in, its agents pass the agent checks and its trust review names the quota spend.
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(
        text.contains("It starts CLI runs, which spend your CLI quota."),
        "{text}"
    );
    assert!(!text.contains("It writes to:"), "{text}");
    let store = LibraryConfigStore::with_plugins_dir(tmp.path().join("fresh"), &plugins);
    let found = store
        .discover_builtin_plugin_sources()
        .into_iter()
        .any(|(_, d)| d.ends_with("prompt-lab"));
    assert!(found, "prompt-lab is a bundled plugin");
    assert!(
        store
            .load()?
            .installed_plugins
            .unwrap_or_default()
            .is_empty()
    );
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
