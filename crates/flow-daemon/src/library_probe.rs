//! Which Library MCP tools a start can count on (STUDIO-02): those that are on and whose
//! program is a regular executable file on this computer. It reads the Library's settings and
//! folders and looks the program up on disk or on `PATH`; it never starts a process.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use flow_contracts::{
    AgentId, AgentProfile, AgentRuntimeConfig, FlowGraph, LibraryItemId, LibraryItemKind,
    LibrarySourceKind, LibrarySourceRecord, NodeKind, WorkspacePaths,
};
use flow_engine::scan_library_tree;

use crate::{
    library_db::{InstalledPluginExclusions, LibraryConfigStore},
    library_fetch::walk_library_files,
};

/// The Library tools ready for a start of `graph` in the workspace at `root`; none are looked
/// up when no node of it is an asset worker, the only nodes a start turns off for a tool.
pub(crate) async fn ready_tools_for(
    graph: &FlowGraph,
    agents: &BTreeMap<AgentId, AgentProfile>,
    data_dir: &Path,
    root: &Path,
) -> BTreeSet<LibraryItemId> {
    let worker = |id: &AgentId| {
        agents.get(id).is_some_and(|p| {
            matches!(
                &p.runtime,
                AgentRuntimeConfig::CliHarness {
                    asset_worker: Some(_),
                    ..
                }
            )
        })
    };
    let any_worker = (graph.nodes.iter())
        .any(|n| matches!(&n.kind, NodeKind::Agent { agent_id: Some(id), .. } if worker(id)));
    if !any_worker {
        return BTreeSet::new();
    }
    let (data_dir, root) = (data_dir.to_path_buf(), root.to_path_buf());
    let probe = tokio::task::spawn_blocking(move || ready_library_tools(&data_dir, &root));
    probe.await.unwrap_or_else(|err| {
        tracing::warn!(error = %err, "could not look up the Library tools");
        BTreeSet::new()
    })
}

/// The Library MCP tools that are on and whose program is found here: the local MCP servers,
/// and the MCP servers and plugin servers of the Library's sources (a GitHub source as copied
/// into the workspace at `root`). Installed plugins are the plugin resolver's, not counted.
fn ready_library_tools(data_dir: &Path, root: &Path) -> BTreeSet<LibraryItemId> {
    let store = LibraryConfigStore::new(data_dir);
    let cfg = store.load().unwrap_or_default();
    let mut ready: BTreeSet<LibraryItemId> = (cfg.local_mcp_servers.iter())
        .filter(|m| m.enabled && program_found(&m.command))
        .map(|m| m.id.clone())
        .collect();
    let installed = InstalledPluginExclusions::of(&cfg);
    let builtin = store.discover_builtin_plugin_sources();
    let builtin_ids: BTreeSet<_> = builtin.iter().map(|(s, _)| s.id.clone()).collect();
    let workspace = WorkspacePaths::of(root);
    let others = (cfg.sources.iter())
        .filter(|s| !builtin_ids.contains(&s.id))
        .filter_map(|s| Some((s.clone(), source_dir(s, &workspace)?)));
    for (src, dir) in builtin.into_iter().chain(others) {
        if installed.source_ids.contains(&src.id) {
            continue;
        }
        let Ok((files, _)) = walk_library_files(&dir, src.subpath.as_deref()) else {
            continue;
        };
        for item in scan_library_tree(&src.id, &files, &[], &BTreeMap::new()).0 {
            let manifest = item.plugin_manifest.as_ref();
            if !src.enabled_item_ids.contains(&item.id) || installed.excludes(&src.id, manifest) {
                continue;
            }
            let program = match item.kind {
                LibraryItemKind::McpServer => (files.iter())
                    .find(|f| f.rel_path == item.rel_path)
                    .and_then(|f| f.content.as_deref())
                    .and_then(|raw| mcp_program(raw, &item.name)),
                LibraryItemKind::Plugin => manifest
                    .and_then(|m| m.mcp_server.as_ref())
                    .map(|s| s.command.clone()),
                LibraryItemKind::Skill
                | LibraryItemKind::Command
                | LibraryItemKind::Rule
                | LibraryItemKind::AgentTemplate
                | LibraryItemKind::CustomAgent => None,
            };
            if program.is_some_and(|p| program_found(&p)) {
                ready.insert(item.id);
            }
        }
    }
    ready
}

/// The folder a source's items are read from, as a run reads them.
fn source_dir(src: &LibrarySourceRecord, workspace: &WorkspacePaths) -> Option<PathBuf> {
    let dir = match src.kind {
        LibrarySourceKind::LocalFolder | LibrarySourceKind::BuiltinPlugin => {
            Some(PathBuf::from(&src.location))
        }
        LibrarySourceKind::GitHub => workspace.library_source_dir(&src.id),
        LibrarySourceKind::LocalMcp => None,
    };
    dir.filter(|d| d.is_dir())
}

/// The program of the MCP server `name` in an MCP config file (`mcpServers.<name>`,
/// `servers.<name>`, else the file itself).
fn mcp_program(raw: &str, name: &str) -> Option<String> {
    let root: serde_json::Value = serde_json::from_str(raw).ok()?;
    let servers = root.get("mcpServers").or_else(|| root.get("servers"));
    let server = servers.and_then(|s| s.get(name)).unwrap_or(&root);
    let command = server.get("command")?.as_str()?.trim();
    (!command.is_empty()).then(|| command.to_owned())
}

/// Whether `program` is a regular executable file: an absolute path, or a bare name in an
/// absolute folder on `PATH`. A relative path names nothing, as each run starts elsewhere.
fn program_found(program: &str) -> bool {
    let program = program.trim();
    let path = Path::new(program);
    if path.is_absolute() {
        return is_executable_file(path);
    }
    if program.is_empty() || program.contains(['/', '\\']) {
        return false;
    }
    let names: Vec<String> = if cfg!(windows) {
        ["exe", "cmd", "bat"]
            .iter()
            .map(|ext| format!("{program}.{ext}"))
            .chain([program.to_owned()])
            .collect()
    } else {
        vec![program.to_owned()]
    };
    let dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|raw| std::env::split_paths(&raw).collect())
        .unwrap_or_default();
    (dirs.iter().filter(|d| d.is_absolute()))
        .any(|dir| names.iter().any(|n| is_executable_file(&dir.join(n))))
}

/// A regular file (a link is followed) that may be executed.
fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_mcp_config_names_its_program_and_a_relative_path_is_never_found() {
        let rows = [
            (
                r#"{"mcpServers": {"art": {"command": " /bin/art "}}}"#,
                Some("/bin/art"),
            ),
            (r#"{"servers": {"art": {"command": "art"}}}"#, Some("art")),
            (r#"{"command": "art", "args": []}"#, Some("art")),
            (r#"{"mcpServers": {"art": {"command": ""}}}"#, None),
            ("not json", None),
        ];
        for (raw, want) in rows {
            assert_eq!(mcp_program(raw, "art").as_deref(), want, "{raw}");
        }
        assert!(!program_found("bin/art") && !program_found("") && !program_found("./art"));
        assert!(!program_found("/nonexistent/prometheon-test/art"));
    }
}
