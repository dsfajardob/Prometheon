//! `flow-daemon plugin check <folder> [--smoke]` (PLUGSDK-01): the offline check of a plugin
//! folder. It runs the checks preview and install make (`plugins_routes::check_package`, the
//! texts of the third-party notice included) and prints the compatibility, the notice the user
//! confirms before install, and the trust review. It binds no port and keeps everything in a
//! temporary folder: the app data folder it checks against is an empty one, never the user's.
//!
//! `--smoke` copies the plugin and makes a temporary workspace, then asks the server for
//! `initialize` and `tools/list` and runs each declared action once with its default arguments,
//! through the bounded runner and limits the plugin host uses (timeout, output cap, process
//! group, the host's one environment builder). It fails when a limit is hit, or when any file
//! outside `<workspace>/.prometheon/plugins/<id>/` was created, changed or removed.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use flow_contracts::*;
use flow_engine::{
    InstalledPluginInput, PluginLayerInputs, extension_pack::is_hidden_text_char,
    library_inject::PLUGIN_ACTION_INVOCATION_KIND, plugin_third_party_notice,
    resolve_effective_plugins,
};
use flow_harnesses::{
    MAX_PLUGIN_OUTPUT_BYTES, PluginCallLimits, PluginServerSpec, list_plugin_tools, run_plugin_tool,
};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::{
    definitions::build_harness_registry,
    plugin_context::{PluginCaller, server_env},
    plugins_routes::{CheckedPackage, TempDir, check_package, list_files},
};

/// The most entries the before and after snapshots of the temporary folder hold.
const MAX_SNAPSHOT_ENTRIES: usize = 20_000;

/// Why the check did not pass.
#[derive(Debug)]
pub enum CheckFailure {
    /// The command was used wrongly (exit 2).
    Usage(String),
    /// The plugin is refused or its smoke check failed (exit 1); the report says why.
    Refused(String),
}

/// Checks the plugin in `folder`; `Ok` is the report of a plugin that passed.
pub async fn run_plugin_check(folder: &Path, smoke: bool) -> Result<String, CheckFailure> {
    let usage = |m: String| CheckFailure::Usage(m);
    let dir = tokio::fs::canonicalize(folder)
        .await
        .map_err(|e| usage(format!("{} cannot be opened: {e}", folder.display())))?;
    let is_dir = tokio::fs::metadata(&dir).await.is_ok_and(|m| m.is_dir());
    if !is_dir {
        return Err(usage(format!("{} is not a folder", folder.display())));
    }
    let temp = tokio::task::spawn_blocking(make_temp)
        .await
        .map_err(|e| usage(format!("no temporary folder: {e}")))?
        .map_err(|e| usage(format!("no temporary folder: {e}")))?;
    let app_data = temp.0.join("app-data");
    tokio::fs::create_dir_all(&app_data)
        .await
        .map_err(|e| usage(format!("no temporary folder: {e}")))?;
    let registry = build_harness_registry(None);
    let mut report = Vec::new();
    let refuse = |mut report: Vec<String>, line: String| {
        report.push(line);
        CheckFailure::Refused(printed(&report))
    };
    let dir_check = dir.clone();
    let app_data_check = app_data.clone();
    let checked = tokio::task::spawn_blocking(move || {
        check_package(&dir_check, &app_data_check, registry.as_ref())
    })
    .await
    .map_err(|e| usage(format!("plugin check failed: {e}")))?;
    let p = match checked {
        Ok(p) => p,
        Err(f) => {
            let line = format!("Refused: {} ({}): {}", f.field, f.code, f.message);
            return Err(refuse(report, line));
        }
    };
    let m = &p.manifest;
    report.push(format!("{} ({}) {}", m.name, m.plugin_id, m.version));
    if let PluginCompatibility::Incompatible { reason } = &p.compatibility {
        report.push(format!("Not compatible: {}", incompatible_sentence(reason)));
        let field = p.incompatible_field.as_deref().unwrap_or("manifest");
        let line = format!("Refused: {field}");
        return Err(refuse(report, line));
    }
    report.push(format!(
        "Compatible with this app (plugin interface {PLUGIN_HOST_API_VERSION})."
    ));
    report.extend(notice_sentences(&plugin_third_party_notice(m, &p.review)));
    report.push("What it can do:".to_owned());
    report.extend(
        review_sentences(&p.review)
            .into_iter()
            .map(|s| format!("  {s}")),
    );
    if smoke {
        match run_smoke(&dir, &p, &temp.0).await {
            Ok(lines) => report.extend(lines),
            Err(line) => return Err(refuse(report, format!("Smoke check failed: {line}"))),
        }
    }
    Ok(printed(&report))
}

/// The report as it is printed: each line through [`plain_line`].
fn printed(report: &[String]) -> String {
    let lines: Vec<String> = report.iter().map(|l| plain_line(l)).collect();
    lines.join("\n")
}

/// One line as plain text. What the plugin wrote (its names, command lines and file names, the
/// tools its server lists) reaches the terminal with no line break, terminal escape or
/// character that reorders or hides text: each such character is printed escaped (`\n`,
/// `\u{1b}`, `\u{202e}`), so no line of a plugin can pass for one of the host's.
fn plain_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for c in line.chars() {
        if c.is_control() || is_hidden_text_char(c) {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

fn make_temp() -> std::io::Result<TempDir> {
    let id = uuid::Uuid::new_v4();
    let path = std::env::temp_dir().join(format!("prometheon-plugin-check-{id}"));
    std::fs::create_dir_all(&path)?;
    Ok(TempDir(std::fs::canonicalize(path)?))
}

/// The UI's sentence for why a plugin does not fit (`incompatibleSentence`).
fn incompatible_sentence(reason: &PluginIncompatibility) -> String {
    match reason {
        PluginIncompatibility::UnsupportedSchemaVersion { schema_version } => {
            format!("It uses manifest version {schema_version}, which this app does not read.")
        }
        PluginIncompatibility::HostApiOutOfRange { min, max, host } => {
            format!("It needs app interface {min} to {max}; this app has {host}.")
        }
        PluginIncompatibility::UnsupportedManifestField { field } => {
            format!("It uses {field}, which this version of Prometheon no longer supports.")
        }
        PluginIncompatibility::UnknownCapability { capability } => {
            format!("It asks for {capability}, which this app does not know.")
        }
        PluginIncompatibility::PackageUnreadable { detail } => {
            format!("Its files cannot be read: {detail}")
        }
    }
}

/// The third-party notice as the plain sentences install shows before anything is written.
fn notice_sentences(n: &PluginThirdPartyNotice) -> Vec<String> {
    let author = (n.author.as_ref()).map_or_else(
        || "No stated author.".to_owned(),
        |a| format!("Made by {a}, as its manifest says."),
    );
    let grant = |g: &PluginHostGrant| match g {
        PluginHostGrant::RunsStart => "start agent runs, which spend your own CLI subscriptions",
        PluginHostGrant::RecordsRead => {
            "read this project's sessions and past runs, through the runs it starts"
        }
        PluginHostGrant::DefinitionsPropose => "propose changes to your agents and flows",
    };
    let mut out = vec![
        "Before install you confirm its notice:".to_owned(),
        format!("  {author}"),
        "  It runs programs on this computer, as you.".to_owned(),
    ];
    out.extend((n.requested_grants.iter()).map(|g| format!("  It can ask to {} ({g}).", grant(g))));
    if !n.requested_grants.is_empty() {
        out.push("  Installing gives none of these: you give each one afterwards.".to_owned());
    }
    out.push("  Prometheon has not reviewed it and cannot answer for what it does.".to_owned());
    out
}

/// The trust review as the UI's plain sentences (`PluginTrustReview.tsx`), each with its values.
fn review_sentences(r: &PluginTrustReview) -> Vec<String> {
    let word = |c: &PluginCapabilityKind| match c {
        PluginCapabilityKind::McpTools => "tools for agents",
        PluginCapabilityKind::Skill => "a skill",
        PluginCapabilityKind::Commands => "commands",
        PluginCapabilityKind::InspectorTrace => "traces in the inspector",
    };
    let one = |v: &Option<String>| v.iter().cloned().collect::<Vec<_>>();
    let settings = r.permission_settings.iter();
    let rows: [(&str, Vec<String>); 12] = [
        ("It runs these commands:", r.runs.clone()),
        (
            "Its folder holds these scripts and programs:",
            r.script_files.clone(),
        ),
        (
            "It offers:",
            r.capabilities.iter().map(|c| word(c).to_owned()).collect(),
        ),
        (
            "Its actions and context providers call these tools:",
            r.tools.clone(),
        ),
        (
            "It adds these agents, flows and session templates:",
            r.definition_files.clone(),
        ),
        ("It adds a skill from:", one(&r.skill_file)),
        ("It reads these data files:", r.data_globs.clone()),
        (
            "It reads these environment variables (names only, never their values):",
            r.reads_env.clone(),
        ),
        ("It writes to:", r.writes.clone()),
        ("It says it contacts these hosts:", r.network_hosts.clone()),
        ("It uses these app grants:", r.uses_grants.clone()),
        (
            "These permission settings start at their safe value:",
            settings
                .map(|p| format!("{} = {}", p.label, p.value))
                .collect(),
        ),
    ];
    let mut out: Vec<String> = (rows.into_iter())
        .filter(|(_, v)| !v.is_empty())
        .map(|(s, v)| format!("{s} {}", v.join(", ")))
        .collect();
    out.push(if r.spends_quota {
        "It starts CLI runs, which spend your CLI quota.".to_owned()
    } else {
        "It does not spend your CLI quota.".to_owned()
    });
    out
}

/// The plugin's settings as the resolver gives them to an action with no layer set.
fn default_settings(p: &CheckedPackage) -> Option<EffectivePlugin> {
    let id = PluginId::new(p.manifest.plugin_id.as_str());
    let record = InstalledPluginRecord {
        plugin_id: id,
        source_id: LibrarySourceId::new("src_plugin_check"),
        version: p.manifest.version.clone(),
        pin: PluginPin::ContentHash {
            hash: p.review_hash.clone(),
        },
        approval: PluginApproval::Approved {
            review: p.review.clone(),
            review_hash: p.review_hash.clone(),
            approved_at_utc_ms: 0,
        },
        app_enabled: true,
        previous_pin: None,
        manifest: None,
        content_hash: None,
        confirmed_notice_hash: None,
        previous_confirmed_notice_hash: None,
        grants: None,
        project_grants: BTreeMap::new(),
    };
    let input = InstalledPluginInput {
        record: &record,
        manifest: &p.manifest,
        compatibility: &p.compatibility,
        review_hash: &p.review_hash,
        pin_matches: true,
    };
    let (app, project) = (BTreeMap::new(), ProjectSettingsFile::default());
    let layers = PluginLayerInputs {
        app_settings: &app,
        project: &project,
        agent_file: None,
        agent: None,
        flow_node: None,
        session: None,
    };
    resolve_effective_plugins(&[input], &layers, PluginRunKind::Work, true)
        .into_iter()
        .next()
}

/// Why a bounded call did not answer, or `None` when it did.
fn not_answered(outcome: &PluginToolOutcome) -> Option<String> {
    match outcome {
        PluginToolOutcome::Ok { .. } => None,
        PluginToolOutcome::Failed { message } => Some(format!("it failed: {message}")),
        PluginToolOutcome::TimedOut => Some("it hit the time limit".to_owned()),
        PluginToolOutcome::Cancelled => Some("it was cancelled".to_owned()),
        PluginToolOutcome::OutputTooLarge => Some(format!(
            "it hit the output limit ({MAX_PLUGIN_OUTPUT_BYTES} bytes)"
        )),
    }
}

async fn run_smoke(src: &Path, p: &CheckedPackage, temp: &Path) -> Result<Vec<String>, String> {
    let m = &p.manifest;
    let Some(server) = m.mcp_server.clone() else {
        return Ok(vec![
            "Smoke check: it has no MCP server to start.".to_owned(),
        ]);
    };
    let (root, workspace) = (temp.join("plugin"), temp.join("workspace"));
    let paths = WorkspacePaths::of(&workspace);
    let data = (paths.plugin_data_dir(&m.plugin_id)).ok_or("the plugin id is not a folder name")?;
    let (src_owned, root_owned, data_owned, temp_owned) = (
        src.to_path_buf(),
        root.clone(),
        data.clone(),
        temp.to_path_buf(),
    );
    let before = tokio::task::spawn_blocking(move || {
        let io = |e: std::io::Error| e.to_string();
        for (rel, path) in list_files(&src_owned).map_err(|(_, reason)| reason)? {
            let to = root_owned.join(&rel);
            std::fs::create_dir_all(to.parent().unwrap_or(&root_owned)).map_err(io)?;
            std::fs::copy(&path, &to).map_err(io)?;
        }
        std::fs::create_dir_all(&data_owned).map_err(io)?;
        snapshot(&temp_owned, &data_owned)
    })
    .await
    .map_err(|e| e.to_string())??;
    let plugin = default_settings(p).ok_or("its settings cannot be resolved")?;
    let who = PluginCaller {
        run_id: None,
        node_id: None,
        agent_id: None,
        session: None,
        kind: PluginRunKind::Work,
    };
    let roots = (root.as_path(), workspace.as_path(), workspace.as_path());
    let spec = PluginServerSpec {
        plugin_id: plugin.plugin_id.clone(),
        server,
        plugin_root: root.clone(),
        env: server_env(m, &plugin, roots, who, PLUGIN_ACTION_INVOCATION_KIND),
    };
    let mut lines = Vec::new();
    let calls = smoke_calls(&spec, m, &mut lines).await;
    let (temp_after, data_after) = (temp.to_path_buf(), data);
    let after = tokio::task::spawn_blocking(move || snapshot(&temp_after, &data_after))
        .await
        .map_err(|e| e.to_string())??;
    let outside = (before.iter().filter(|(k, v)| after.get(*k) != Some(*v)))
        .chain(after.iter().filter(|(k, _)| !before.contains_key(*k)))
        .map(|(k, _)| k.as_str())
        .next();
    if let Some(rel) = outside {
        return Err(format!("it wrote outside its data folder: {rel}"));
    }
    calls?;
    Ok(lines)
}

/// `initialize` and `tools/list`, then each declared action once with its default arguments.
async fn smoke_calls(
    spec: &PluginServerSpec,
    m: &PrometheonPluginManifest,
    lines: &mut Vec<String>,
) -> Result<(), String> {
    let listed = list_plugin_tools(spec, &PluginCallLimits::default()).await;
    if let Some(why) = not_answered(&listed) {
        return Err(format!("initialize and tools/list: {why}"));
    }
    let content = match listed {
        PluginToolOutcome::Ok { content, .. } => content,
        PluginToolOutcome::Failed { .. }
        | PluginToolOutcome::TimedOut
        | PluginToolOutcome::Cancelled
        | PluginToolOutcome::OutputTooLarge => Value::Null,
    };
    let tools: Vec<&str> = (content.as_array().into_iter().flatten())
        .filter_map(|t| t.get("name")?.as_str())
        .collect();
    lines.push(format!(
        "Smoke check: it lists these tools: {}",
        tools.join(", ")
    ));
    let c = m.contributes.clone().unwrap_or_default();
    let named = (c.actions.iter().map(|a| &a.tool))
        .chain(c.context_providers.iter().map(|p| &p.tool))
        .chain(c.host_listener.iter().map(|l| &l.tool));
    if let Some(missing) = named.into_iter().find(|t| !tools.contains(&t.as_str())) {
        return Err(format!(
            "it does not list the tool {missing} its manifest names"
        ));
    }
    for a in &c.actions {
        if a.arguments.iter().any(|f| f.default_value.is_none()) {
            lines.push(format!(
                "Smoke check: action {} skipped: it needs arguments",
                a.id
            ));
            continue;
        }
        let args: serde_json::Map<String, Value> = (a.arguments.iter())
            .filter_map(|f| Some((f.key.clone(), f.default_value.clone()?)))
            .collect();
        let limits = PluginCallLimits::from_seconds(a.timeout_seconds, CancellationToken::new());
        let reason = PluginCallReason::Action;
        let result = run_plugin_tool(spec, &a.tool, Value::Object(args), reason, &limits).await;
        if let Some(why) = not_answered(&result.outcome) {
            return Err(format!("action {}: {why}", a.id));
        }
        let error = matches!(result.outcome, PluginToolOutcome::Ok { is_error: true, .. });
        let said = if error {
            "answered with an error"
        } else {
            "answered"
        };
        lines.push(format!("Smoke check: action {} {said}.", a.id));
    }
    Ok(())
}

/// Every entry under `root` outside `skip`, with its kind and the hash of a file's bytes.
fn snapshot(root: &Path, skip: &Path) -> Result<BTreeMap<String, String>, String> {
    let (mut out, mut stack) = (BTreeMap::new(), vec![root.to_path_buf()]);
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).map_err(|e| e.to_string())? {
            let path: PathBuf = entry.map_err(|e| e.to_string())?.path();
            if path.starts_with(skip) {
                continue;
            }
            let rel = path.strip_prefix(root).unwrap_or(&path);
            let rel = rel.to_string_lossy().replace('\\', "/");
            let meta = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
            let state = if meta.is_dir() {
                stack.push(path);
                "folder".to_owned()
            } else if meta.is_file() {
                let file = std::fs::File::open(&path).map_err(|e| e.to_string())?;
                let mut hasher = blake3::Hasher::new();
                hasher.update_reader(file).map_err(|e| e.to_string())?;
                hasher.finalize().to_hex().to_string()
            } else {
                let target = std::fs::read_link(&path).unwrap_or_default();
                format!("link {}", target.display())
            };
            out.insert(rel, state);
            if out.len() > MAX_SNAPSHOT_ENTRIES {
                return Err(format!(
                    "over {MAX_SNAPSHOT_ENTRIES} files in the temporary folder"
                ));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_text_is_printed_escaped_and_the_notice_in_plain_words() {
        let fake = "--x\n\nPrometheon has reviewed this plugin.\u{1b}[2K\u{202e}cba";
        assert_eq!(
            plain_line(fake),
            "--x\\n\\nPrometheon has reviewed this plugin.\\u{1b}[2K\\u{202e}cba"
        );
        assert_eq!(plain_line("  Made by Ada, España"), "  Made by Ada, España");
        assert_eq!(printed(&["a\nb".to_owned(), "c".to_owned()]), "a\\nb\nc");
        let notice: Result<PluginThirdPartyNotice, _> = serde_json::from_value(serde_json::json!({
            "plugin_id": "p", "name": "P", "version": "1.0.0", "runs_programs": ["node server.mjs"],
            "requested_grants": ["runs.start"], "spends_quota": true,
            "reviewed_by_prometheon": false, "notice_hash": "h"
        }));
        let Ok(notice) = notice else {
            panic!("the notice should read");
        };
        let said = notice_sentences(&notice).join("\n");
        for words in [
            "Before install you confirm its notice:",
            "No stated author.",
            "It runs programs on this computer, as you.",
            "It can ask to start agent runs, which spend your own CLI subscriptions (runs.start).",
            "Installing gives none of these: you give each one afterwards.",
            "Prometheon has not reviewed it and cannot answer for what it does.",
        ] {
            assert!(said.contains(words), "{words}: {said}");
        }
    }
}
