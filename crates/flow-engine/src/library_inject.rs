//! Pure library & open-plugin injection assembly for agent runs (LIBRARY-05, D-061, HC1/HC2/HC8).

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use flow_contracts::{
    EnvChanges, HarnessCapabilities, LibraryItemKind, LibraryScannedItem, LibrarySourceId,
    LocalMcpServerConfig, McpServerSpec, NodeId, PluginSettingField, RunId, ScratchFile,
    ToolPermissions, WorkspacePaths,
};
use serde_json::{Map, Value};

const PLUGIN_ENV_KEYS: [&str; 5] = [
    "PROMETHEON_PLUGIN_ROOT",
    "PROMETHEON_WORKSPACE_ROOT",
    "PROMETHEON_PLUGIN_DATA_DIR",
    "PROMETHEON_RUN_ID",
    "PROMETHEON_PLUGIN_SETTINGS_JSON",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibraryInjectionItem {
    pub item: LibraryScannedItem,
    pub resolved_content: Option<String>,
    pub resolved_root_dir: Option<PathBuf>,
    pub mcp_def: Option<McpServerSpec>,
    pub plugin_settings: Option<Value>,
}

impl LibraryInjectionItem {
    #[must_use]
    pub fn from_local_mcp(m: &LocalMcpServerConfig) -> Self {
        let mut item = LibraryScannedItem {
            id: m.id.clone(),
            source_id: LibrarySourceId::new("local_mcp"),
            kind: LibraryItemKind::McpServer,
            name: m.name.clone(),
            description: String::new(),
            rel_path: String::new(),
            env_names: m.env_names.clone(),
            warnings: Vec::new(),
            enabled: m.enabled,
            usage_count: 0,
            cli_support: Vec::new(),
            plugin_manifest: None,
            content_preview: None,
        };
        item.enabled = m.enabled;
        let spec = McpServerSpec {
            name: m.name.clone(),
            command: m.command.clone(),
            args: m.args.clone(),
            env_names: m.env_names.clone(),
        };
        Self {
            item,
            resolved_content: None,
            resolved_root_dir: None,
            mcp_def: Some(spec),
            plugin_settings: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssembledLibraryInjection {
    pub permissions: ToolPermissions,
    pub system_prompt_append: String,
    pub task_prompt_prepend: String,
    pub mcp_servers: Vec<McpServerSpec>,
    pub env: EnvChanges,
    pub scratch_files: Vec<ScratchFile>,
}

fn is_env_ident(raw: &str) -> bool {
    let b = raw.as_bytes();
    !b.is_empty()
        && b.len() <= 128
        && (b[0].is_ascii_alphabetic() || b[0] == b'_')
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

fn safe_seg(raw: &str) -> String {
    let s: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let t = s.trim_matches('.');
    if t.is_empty() {
        "item".into()
    } else {
        t.into()
    }
}

fn sub_root(raw: &str, root: Option<&Path>) -> String {
    let Some(dir) = root else {
        return raw.to_owned();
    };
    let d = dir.to_string_lossy();
    raw.replace("${PROMETHEON_PLUGIN_ROOT}", &d)
        .replace("${CLAUDE_PLUGIN_ROOT}", &d)
}

fn settings_json(schema: &[PluginSettingField], ov: Option<&Value>) -> String {
    let mut map: Map<String, Value> = schema
        .iter()
        .filter_map(|f| Some((f.key.clone(), f.default_value.clone()?)))
        .collect();
    if let Some(Value::Object(o)) = ov {
        map.extend(o.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    Value::Object(map).to_string()
}

fn build_mcp(
    name: String,
    cmd: &str,
    args: &[String],
    envs: &[String],
    root: Option<&Path>,
) -> McpServerSpec {
    let env_names: BTreeSet<String> = envs.iter().filter(|n| is_env_ident(n)).cloned().collect();
    McpServerSpec {
        name,
        command: sub_root(cmd, root),
        args: args.iter().map(|a| sub_root(a, root)).collect(),
        env_names: env_names.into_iter().collect(),
    }
}

/// Purely assembles effective permissions, prompts, MCP specs, plugin env vars, and scratch files.
#[must_use]
pub fn assemble_library_injection(
    base_permissions: &ToolPermissions,
    attached_items: &[LibraryInjectionItem],
    harness_capabilities: &HarnessCapabilities,
    workspace_paths: &WorkspacePaths,
    run_id: &RunId,
    node_id: &NodeId,
    is_consult: bool,
) -> AssembledLibraryInjection {
    let mut permissions = base_permissions.clone();
    if is_consult {
        permissions.edit = false;
        permissions.shell = false;
    }

    let has_scratch = workspace_paths.run_scratch_dir(run_id, node_id).is_some();
    let (mut sections, mut mcp_servers) = (Vec::new(), Vec::new());
    let (mut env, mut scratch_files) = (EnvChanges::default(), Vec::new());
    let (mut seen_sf, mut seen_mcp) = (BTreeSet::new(), BTreeSet::new());

    let mut add_skill = |id: &str, name: &str, text: &str, secs: &mut Vec<String>| {
        if has_scratch {
            let rel = format!("skills/{}/SKILL.md", safe_seg(id));
            if seen_sf.insert(rel.clone()) {
                scratch_files.push(ScratchFile {
                    relative_path: rel,
                    contents: text.to_owned(),
                });
            }
        }
        secs.push(format!("Skill \"{name}\":\n{text}"));
    };
    let mut add_mcp = |spec: McpServerSpec| {
        if !spec.name.trim().is_empty()
            && !spec.command.trim().is_empty()
            && seen_mcp.insert(spec.name.clone())
        {
            mcp_servers.push(spec);
        }
    };

    for entry in attached_items.iter().filter(|e| e.item.enabled) {
        let root = entry.resolved_root_dir.as_deref();
        let body = entry
            .resolved_content
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match entry.item.kind {
            LibraryItemKind::Command | LibraryItemKind::Rule => {
                if let Some(c) = body {
                    let k = if entry.item.kind == LibraryItemKind::Command {
                        "Command"
                    } else {
                        "Rule"
                    };
                    sections.push(format!("{k} \"{}\":\n{c}", entry.item.name));
                }
            }
            LibraryItemKind::Skill => {
                if let Some(c) = body {
                    add_skill(entry.item.id.as_str(), &entry.item.name, c, &mut sections);
                }
            }
            LibraryItemKind::McpServer if !is_consult && harness_capabilities.mcp => {
                if let Some(r) = &entry.mcp_def {
                    add_mcp(build_mcp(
                        r.name.clone(),
                        &r.command,
                        &r.args,
                        &r.env_names,
                        root,
                    ));
                }
            }
            LibraryItemKind::Plugin => {
                let Some(m) = entry.item.plugin_manifest.as_ref() else {
                    continue;
                };
                if !is_consult
                    && harness_capabilities.mcp
                    && let Some(mcp) = &m.mcp_server
                {
                    let envs: Vec<_> = m
                        .env_names
                        .iter()
                        .cloned()
                        .chain(PLUGIN_ENV_KEYS.iter().map(|s| (*s).into()))
                        .collect();
                    add_mcp(build_mcp(
                        m.plugin_id.clone(),
                        &mcp.command,
                        &mcp.args,
                        &envs,
                        root,
                    ));
                    if let Some(d) = root {
                        env.set
                            .insert("PROMETHEON_PLUGIN_ROOT".into(), d.to_string_lossy().into());
                    }
                    env.set.insert(
                        "PROMETHEON_WORKSPACE_ROOT".into(),
                        workspace_paths.workspace_root.to_string_lossy().into(),
                    );
                    if let Some(d) = workspace_paths.plugin_data_dir(&m.plugin_id) {
                        env.set.insert(
                            "PROMETHEON_PLUGIN_DATA_DIR".into(),
                            d.to_string_lossy().into(),
                        );
                    }
                    env.set
                        .insert("PROMETHEON_RUN_ID".into(), run_id.as_str().into());
                    env.set.insert(
                        "PROMETHEON_PLUGIN_SETTINGS_JSON".into(),
                        settings_json(&m.settings_schema, entry.plugin_settings.as_ref()),
                    );
                }
                if let Some(c) = body {
                    add_skill(&m.plugin_id, &entry.item.name, c, &mut sections);
                }
            }
            LibraryItemKind::McpServer
            | LibraryItemKind::AgentTemplate
            | LibraryItemKind::CustomAgent => {}
        }
    }

    let joined = sections.join("\n\n");
    let (system_prompt_append, task_prompt_prepend) = if harness_capabilities.system_prompt {
        (joined, String::new())
    } else {
        (String::new(), joined)
    };
    AssembledLibraryInjection {
        permissions,
        system_prompt_append,
        task_prompt_prepend,
        mcp_servers,
        env,
        scratch_files,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_contracts::{LibraryItemId, LibrarySourceId, PrometheonPluginManifest};
    use serde_json::json;

    fn base_item(id: &str, kind: LibraryItemKind, name: &str, enabled: bool) -> LibraryScannedItem {
        LibraryScannedItem {
            id: LibraryItemId::new(id),
            source_id: LibrarySourceId::new("src_1"),
            kind,
            name: name.to_owned(),
            description: String::new(),
            rel_path: "item".to_owned(),
            env_names: Vec::new(),
            warnings: Vec::new(),
            enabled,
            usage_count: 0,
            cli_support: Vec::new(),
            plugin_manifest: None,
            content_preview: None,
        }
    }

    fn base_perms() -> ToolPermissions {
        ToolPermissions {
            read: true,
            edit: true,
            shell: true,
            web: true,
            library_item_ids: vec!["s1".to_owned()],
        }
    }

    #[test]
    fn assembles_commands_rules_skills_mcp_and_skips_disabled_or_missing() {
        let ws = WorkspacePaths::of(Path::new("/work/app"));
        let run_id = RunId::new("run-1");
        let node_id = NodeId::from("n1");
        let caps = HarnessCapabilities {
            system_prompt: true,
            mcp: true,
            ..HarnessCapabilities::default()
        };

        let items = vec![
            LibraryInjectionItem {
                item: base_item("cmd1", LibraryItemKind::Command, "audit", true),
                resolved_content: Some("Run security checks.".to_owned()),
                resolved_root_dir: None,
                mcp_def: None,
                plugin_settings: None,
            },
            LibraryInjectionItem {
                item: base_item("rule1", LibraryItemKind::Rule, "AGENTS.md", true),
                resolved_content: Some("Keep functions pure.".to_owned()),
                resolved_root_dir: None,
                mcp_def: None,
                plugin_settings: None,
            },
            LibraryInjectionItem {
                item: base_item("skill1", LibraryItemKind::Skill, "Rust Skill", true),
                resolved_content: Some("Use Result everywhere.".to_owned()),
                resolved_root_dir: None,
                mcp_def: None,
                plugin_settings: None,
            },
            LibraryInjectionItem {
                item: base_item("mcp1", LibraryItemKind::McpServer, "docs", true),
                resolved_content: None,
                resolved_root_dir: Some(PathBuf::from("/opt/docs")),
                mcp_def: Some(McpServerSpec {
                    name: "docs".to_owned(),
                    command: "node".to_owned(),
                    args: vec!["${PROMETHEON_PLUGIN_ROOT}/srv.mjs".to_owned()],
                    env_names: vec!["VALID_VAR".to_owned(), "BAD=SECRET".to_owned()],
                }),
                plugin_settings: None,
            },
            LibraryInjectionItem {
                item: base_item("disabled", LibraryItemKind::Rule, "Ignored", false),
                resolved_content: Some("Should not appear".to_owned()),
                resolved_root_dir: None,
                mcp_def: None,
                plugin_settings: None,
            },
            LibraryInjectionItem {
                item: base_item("missing_content", LibraryItemKind::Skill, "Empty", true),
                resolved_content: None,
                resolved_root_dir: None,
                mcp_def: None,
                plugin_settings: None,
            },
        ];

        let out =
            assemble_library_injection(&base_perms(), &items, &caps, &ws, &run_id, &node_id, false);
        assert!(out.permissions.edit && out.permissions.shell);
        assert!(
            out.system_prompt_append
                .contains("Command \"audit\":\nRun security checks.")
        );
        assert!(out.system_prompt_append.contains("Keep functions pure."));
        assert!(
            out.system_prompt_append
                .contains("Skill \"Rust Skill\":\nUse Result everywhere.")
        );
        assert!(!out.system_prompt_append.contains("Should not appear"));
        assert!(out.task_prompt_prepend.is_empty());
        assert_eq!(out.scratch_files.len(), 1);
        assert_eq!(out.scratch_files[0].relative_path, "skills/skill1/SKILL.md");
        assert_eq!(out.mcp_servers.len(), 1);
        assert_eq!(out.mcp_servers[0].args, vec!["/opt/docs/srv.mjs"]);
        assert_eq!(out.mcp_servers[0].env_names, vec!["VALID_VAR"]);
    }

    #[test]
    fn prompt_fallback_routes_rules_skills_commands_to_task_prompt_and_consult_strips_writes() {
        let ws = WorkspacePaths::of(Path::new("/work/app"));
        let run_id = RunId::new("run-2");
        let node_id = NodeId::from("n2");
        let caps = HarnessCapabilities {
            system_prompt: false,
            mcp: true,
            ..HarnessCapabilities::default()
        };

        let manifest: PrometheonPluginManifest = serde_json::from_str(include_str!(
            "../../../plugins/graph-rag/prometheon-plugin.json"
        ))
        .unwrap_or_else(|e| panic!("invalid plugin manifest: {e}"));
        let skill_md = include_str!("../../../plugins/graph-rag/SKILL.md");

        let mut plugin_item =
            base_item("plug_graph", LibraryItemKind::Plugin, &manifest.name, true);
        plugin_item.plugin_manifest = Some(manifest);

        let items = vec![
            LibraryInjectionItem {
                item: plugin_item,
                resolved_content: Some(skill_md.to_owned()),
                resolved_root_dir: Some(PathBuf::from("/app/plugins/graph-rag")),
                mcp_def: None,
                plugin_settings: Some(json!({ "note_limit": 25 })),
            },
            LibraryInjectionItem {
                item: base_item("mcp_only", LibraryItemKind::McpServer, "srv", true),
                resolved_content: None,
                resolved_root_dir: None,
                mcp_def: Some(McpServerSpec {
                    name: "srv".to_owned(),
                    command: "node".to_owned(),
                    args: vec![],
                    env_names: vec![],
                }),
                plugin_settings: None,
            },
        ];

        // Normal mode with PromptFallback (system_prompt: false, mcp: true)
        let normal =
            assemble_library_injection(&base_perms(), &items, &caps, &ws, &run_id, &node_id, false);
        assert!(normal.system_prompt_append.is_empty());
        assert!(
            normal
                .task_prompt_prepend
                .contains("Graph RAG Knowledge Navigator")
        );
        assert_eq!(
            normal.scratch_files[0].relative_path,
            "skills/graph-rag/SKILL.md"
        );
        assert_eq!(normal.mcp_servers.len(), 2);
        assert_eq!(
            normal.mcp_servers[0].args,
            vec!["/app/plugins/graph-rag/server.mjs"]
        );
        assert_eq!(
            normal
                .env
                .set
                .get("PROMETHEON_PLUGIN_DATA_DIR")
                .map(String::as_str),
            Some("/work/app/.prometheon/plugins/graph-rag")
        );
        assert_eq!(
            normal
                .env
                .set
                .get("PROMETHEON_WORKSPACE_ROOT")
                .map(String::as_str),
            Some("/work/app")
        );
        let settings_val: Value = serde_json::from_str(
            normal
                .env
                .set
                .get("PROMETHEON_PLUGIN_SETTINGS_JSON")
                .map(String::as_str)
                .unwrap_or("{}"),
        )
        .unwrap_or(Value::Null);
        assert_eq!(settings_val["note_limit"], 25);
        assert_eq!(settings_val["notes_subdir"], ".");

        // Consult mode strips edit, shell, mcp_servers, and plugin MCP env
        let consult =
            assemble_library_injection(&base_perms(), &items, &caps, &ws, &run_id, &node_id, true);
        assert!(consult.permissions.read);
        assert!(consult.permissions.web);
        assert!(!consult.permissions.edit);
        assert!(!consult.permissions.shell);
        assert!(consult.mcp_servers.is_empty());
        assert!(consult.env.set.is_empty());
        assert!(
            consult
                .task_prompt_prepend
                .contains("Graph RAG Knowledge Navigator")
        );
    }
}
