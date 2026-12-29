#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Clean runs of every harness class through the real adapter. The child is `node` running a
//! probe that writes what it sees: its arguments and, for each name in [`PROBED`], a
//! fingerprint of the variable's value or `null` (a value is never written or printed).

use std::collections::{BTreeMap, BTreeSet};
use std::{error::Error, path::Path, sync::Arc, time::Duration};

use flow_contracts::{
    ContractResult, EnvChanges, HarnessAdapter, HarnessCommandLine, HarnessDefinitionFile,
    HarnessId, HarnessOutcome, HarnessRegistry, HarnessRequest, NodeId, RunId,
};
use flow_harnesses::{DefaultHarnessRegistry, HeadlessHarnessAdapter, preview_invocation};
use serde_json::Value;
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

type TestResult = Result<(), Box<dyn Error>>;

/// A variable the test process always has and no clean run below passes on.
const OUTSIDE: &str = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
const CLEAN_VARS: [&str; 3] = [
    "CLAUDE_CODE_DISABLE_AUTO_MEMORY",
    "OPENCODE_DISABLE_PROJECT_CONFIG",
    "OPENCODE_CONFIG_DIR",
];
/// The child: writes its arguments and, per name, an FNV-1a fingerprint of the value or `null`.
const PROBE_JS: &str = r#"import fs from 'node:fs';
const fnv = (t) => { let h = 0x811c9dc5; for (const b of Buffer.from(t)) { h ^= b; h = Math.imul(h, 0x01000193) >>> 0; } return h; };
try { fs.readFileSync(0); } catch {}
const names = ['PATH', 'HOME', 'USERPROFILE', 'TMPDIR', 'FLOW_RUN_ID', 'CLAUDE_CODE_DISABLE_AUTO_MEMORY', 'OPENCODE_DISABLE_PROJECT_CONFIG', 'OPENCODE_CONFIG_DIR'];
const env = Object.fromEntries(names.map((n) => [n, process.env[n] === undefined ? null : fnv(process.env[n])]));
fs.writeFileSync('probe.json', JSON.stringify({ args: process.argv.slice(2), env }));
"#;
/// Stands for the run's scratch folder in [`CLEAN_RUNS`].
const SCRATCH: &str = "<scratch>";
type Strs = &'static [&'static str];
type Vars = &'static [(&'static str, &'static str)];
/// Per class: the arguments every run carries side by side, the variables it sets, the
/// sign-in names its shipped definition file declares, and some of the billing names it
/// declares (none: the CLI's help names none, so it declares none).
#[rustfmt::skip]
const CLEAN_RUNS: [(&str, Strs, Vars, Strs, Strs); 6] = [
    ("ClaudeCode", &["--setting-sources", "", "--strict-mcp-config", "--disable-slash-commands"],
        &[("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1")], &["CLAUDE_CODE_OAUTH_TOKEN"],
        &["ANTHROPIC_API_KEY"]),
    ("Codex", &["exec", "--disable", "memories", "--disable", "hooks", "--disable", "plugins"],
        &[], &[], &[]),
    ("OpenCode", &[],
        &[("OPENCODE_DISABLE_PROJECT_CONFIG", "1"), ("OPENCODE_CONFIG_DIR", SCRATCH)], &[], &[]),
    ("Pi", &["--no-skills", "--no-prompt-templates", "--no-context-files"], &[],
        &["ANTHROPIC_OAUTH_TOKEN"], &["OPENAI_API_KEY", "AWS_BEARER_TOKEN_BEDROCK"]),
    ("Antigravity", &[], &[], &[], &[]),
    ("Hermes", &[], &[], &[], &[]),
];

fn fnv(text: &str) -> u64 {
    let hash = text.bytes().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    u64::from(hash)
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| (*name).to_owned()).collect()
}

fn shipped_registry() -> Result<Arc<DefaultHarnessRegistry>, Box<dyn Error>> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions/harnesses");
    let mut definitions = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let text = std::fs::read_to_string(entry?.path())?;
        definitions.push(serde_json::from_str::<HarnessDefinitionFile>(&text)?);
    }
    Ok(Arc::new(DefaultHarnessRegistry::new(definitions)))
}

async fn execute(
    adapter: &HeadlessHarnessAdapter,
    dir: &Path,
    harness_id: Option<HarnessId>,
    command_line: HarnessCommandLine,
) -> Result<ContractResult<HarnessOutcome>, Box<dyn Error>> {
    let req = HarnessRequest {
        run_id: RunId::from("run-env03"),
        node_id: NodeId::from("clean-node"),
        iteration: 1,
        harness_id,
        command_line,
        output_globs: Vec::new(),
        workdir: dir.join("work"),
        scratch_dir: dir.join("scratch"),
        log_file: dir.join("node.log"),
        inputs: BTreeMap::new(),
        tool_access: None,
    };
    std::fs::create_dir_all(dir.join("work"))?;
    let (log_tx, _log_rx) = mpsc::channel(64);
    let run = adapter.execute(req, log_tx, CancellationToken::new());
    Ok(tokio::time::timeout(Duration::from_secs(20), run).await?)
}

/// Runs `command_line` as `node <probe> <its args>` in `dir`; answers what the child saw:
/// `{ "args": [...], "env": { name: fingerprint | null } }`.
async fn run_probe(
    adapter: &HeadlessHarnessAdapter,
    dir: &Path,
    harness_id: &str,
    mut command_line: HarnessCommandLine,
) -> Result<Value, Box<dyn Error>> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("probe.mjs"), PROBE_JS)?;
    "node".clone_into(&mut command_line.program);
    let probe = dir.join("probe.mjs").to_string_lossy().into_owned();
    command_line.args.insert(0, probe);
    let outcome = execute(adapter, dir, Some(HarnessId::new(harness_id)), command_line).await??;
    assert_eq!(outcome.exit_code, 0, "probe failed for {harness_id}");
    let report = std::fs::read_to_string(dir.join("work/probe.json"))?;
    Ok(serde_json::from_str(&report)?)
}

/// What the child saw of each probed name: a fingerprint, or `None` when it was not set.
fn env_of(seen: &Value) -> BTreeMap<&str, Option<u64>> {
    let env = seen["env"].as_object().into_iter().flatten();
    env.map(|(name, print)| (name.as_str(), print.as_u64()))
        .collect()
}

/// The rule of `validate_env_names` in `flow-engine` (not a dependency of this crate).
fn is_variable_name(name: &str) -> bool {
    name.len() <= 128
        && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[test]
fn shipped_descriptors_declare_sign_in_billing_and_limits_for_every_class() -> TestResult {
    let registry = shipped_registry()?;
    assert_eq!(registry.all().len(), CLEAN_RUNS.len());
    // A billing name of any CLI is held back on every run, so none may be a sign-in name.
    let sign_ins: Vec<&str> = CLEAN_RUNS.iter().flat_map(|run| run.3).copied().collect();
    for (id, _, _, login, billing) in CLEAN_RUNS {
        let facts = registry.env_facts(&HarnessId::new(id)).ok_or(id)?;
        assert_eq!(facts.login_env_names, names(login), "sign-in names of {id}");
        assert!(!facts.isolation_limits.is_empty(), "limits of {id}");
        let declared = &facts.billing_env_vars;
        assert_eq!(declared.is_empty(), billing.is_empty(), "billing of {id}");
        for anchor in billing {
            let found = declared.iter().any(|var| var.name == *anchor);
            assert!(found, "{id} does not declare {anchor}");
        }
        let mut seen = BTreeSet::new();
        for var in declared {
            let name = var.name.to_ascii_uppercase();
            assert!(is_variable_name(&var.name), "{id}: bad name {name}");
            assert!(!var.effect.trim().is_empty(), "{id}: {name} has no effect");
            assert!(!sign_ins.contains(&name.as_str()), "{name} is a sign-in");
            assert!(seen.insert(name.clone()), "{id}: {name} twice");
        }
    }
    Ok(())
}

#[tokio::test]
async fn every_class_switches_its_clean_run_on_work_and_consult_runs_with_only_passed_names()
-> TestResult {
    let path = std::env::var("PATH")?;
    assert!(
        std::env::var_os(OUTSIDE).is_some(),
        "the test needs {OUTSIDE}"
    );
    let tmp = TempDir::new()?;
    let registry = shipped_registry()?;
    let adapter =
        HeadlessHarnessAdapter::with_registry(Arc::<DefaultHarnessRegistry>::clone(&registry));
    for (id, clean_args, clean_vars, ..) in CLEAN_RUNS {
        let backend = registry.get(&HarnessId::new(id)).ok_or(id)?;
        for (kind, work) in [("work", true), ("consult", false)] {
            let dir = tmp.path().join(format!("{id}-{kind}"));
            let scratch = dir.join("scratch").to_string_lossy().into_owned();
            let mut invocation = preview_invocation(None, None, String::new(), "Probe".to_owned());
            invocation.permissions.read = true;
            invocation.permissions.edit = work;
            invocation.permissions.shell = work;
            invocation.scratch_dir = dir.join("scratch");
            let mut command_line = backend.build_invocation(&invocation);
            command_line.env.inherit_only = Some(names(&["PATH", "SYSTEMROOT", "TMPDIR"]));
            let seen = run_probe(&adapter, &dir, id, command_line).await?;

            let args = seen["args"].as_array().into_iter().flatten();
            let args: Vec<&str> = args.filter_map(Value::as_str).collect();
            let switched = args
                .windows(clean_args.len().max(1))
                .any(|w| w == clean_args);
            assert!(
                clean_args.is_empty() || switched,
                "{id} {kind} run: {args:?}"
            );
            // PATH inherited unchanged, HOME (or USERPROFILE) held back, the run's own TMPDIR
            // over the inherited one, and the class's clean-run variables and no other's.
            let mut expected = BTreeMap::from([
                ("PATH", Some(fnv(&path))),
                ("HOME", None),
                ("USERPROFILE", None),
                ("TMPDIR", Some(fnv(&scratch))),
                ("FLOW_RUN_ID", Some(fnv("run-env03"))),
            ]);
            expected.extend(CLEAN_VARS.map(|name| (name, None)));
            for (name, value) in clean_vars {
                expected.insert(
                    name,
                    Some(fnv(if *value == SCRATCH { &scratch } else { value })),
                );
            }
            assert_eq!(env_of(&seen), expected, "what the {id} {kind} run sees");
        }
    }
    Ok(())
}

#[tokio::test]
async fn inherited_names_apply_before_remove_and_set_and_none_inherits_everything() -> TestResult {
    let (path, host) = (std::env::var("PATH")?, std::env::var(OUTSIDE)?);
    let tmp = TempDir::new()?;
    let adapter = HeadlessHarnessAdapter::with_registry(shipped_registry()?);
    let from_set = tmp.path().join("set").to_string_lossy().into_owned();
    let listed = Some(names(&["PATH", "SYSTEMROOT", OUTSIDE]));
    // (passed names, removed, set, what the child sees of OUTSIDE)
    let cases = [
        (listed.clone(), names(&[OUTSIDE]), None, None),
        (
            listed,
            Vec::new(),
            Some(from_set.clone()),
            Some(fnv(&from_set)),
        ),
        (None, Vec::new(), None, Some(fnv(&host))),
    ];
    for (index, (inherit_only, remove, set, outside)) in cases.into_iter().enumerate() {
        let set = set
            .map(|value| (OUTSIDE.to_owned(), value))
            .into_iter()
            .collect();
        let env = EnvChanges {
            set,
            remove,
            inherit_only,
        };
        let command_line = HarnessCommandLine {
            env,
            ..HarnessCommandLine::default()
        };
        let dir = tmp.path().join(format!("case-{index}"));
        let report = run_probe(&adapter, &dir, "ClaudeCode", command_line).await?;
        let seen = env_of(&report);
        let memory = "CLAUDE_CODE_DISABLE_AUTO_MEMORY";
        for (name, want) in [
            (OUTSIDE, outside),
            ("PATH", Some(fnv(&path))),
            (memory, Some(fnv("1"))),
        ] {
            assert_eq!(
                seen.get(name).copied().flatten(),
                want,
                "{name} in case {index}"
            );
        }
    }

    // No PATH passed on: a binary that cannot be found says why.
    let env = EnvChanges {
        inherit_only: Some(Vec::new()),
        ..EnvChanges::default()
    };
    let program = "prometheon-env03-no-such-cli".to_owned();
    let command_line = HarnessCommandLine {
        program,
        env,
        ..HarnessCommandLine::default()
    };
    let run = execute(&adapter, &tmp.path().join("no-path"), None, command_line).await?;
    let error = run.err().ok_or("spawned without PATH")?.to_string();
    assert!(error.contains("no PATH"), "{error}");
    Ok(())
}
