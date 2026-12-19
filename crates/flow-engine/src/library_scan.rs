//! Pure URL/path parser, bounded file-tree scanner, and capability-derived CLI support.

use flow_contracts::{LibraryItemKind::*, LibrarySourceKind::*, LibraryWarningKind::*, *};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_LIBRARY_SCAN_FILES: usize = 5_000;
pub const MAX_LIBRARY_FILE_BYTES: usize = 200 * 1024;
type Lsl = LibrarySupportLevel;
type Cap = PluginCapabilityKind;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedLibraryLocation {
    pub kind: LibrarySourceKind,
    pub normalized_url: Option<String>,
    pub local_path: Option<String>,
    pub git_ref: Option<String>,
    pub subpath: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScannedFileEntry {
    pub rel_path: String,
    pub size_bytes: u64,
    pub content: Option<String>,
}
fn check_id(s: &str, max: usize, first: impl Fn(u8) -> bool, rest: impl Fn(u8) -> bool) -> bool {
    let ok_head = s.as_bytes().first().copied().is_some_and(first);
    !s.is_empty() && s.len() <= max && ok_head && s.bytes().skip(1).all(rest)
}
fn is_env_ident(s: &str) -> bool {
    let head = |b: u8| b.is_ascii_alphabetic() || b == b'_';
    check_id(s, 128, head, |b| b.is_ascii_alphanumeric() || b == b'_')
}
pub fn parse_library_location(raw: &str) -> Result<ParsedLibraryLocation, String> {
    let t = raw.trim();
    if t.is_empty() || t.chars().any(char::is_control) {
        return Err("Location must be a GitHub URL or absolute local folder.".into());
    }
    let loc = |kind, normalized_url, local_path, git_ref, subpath| {
        Ok(ParsedLibraryLocation {
            kind,
            normalized_url,
            local_path,
            git_ref,
            subpath,
        })
    };
    let gh = t.strip_prefix("https://github.com/").map(|r| (r, false));
    if let Some((rest, ssh)) = gh.or_else(|| t.strip_prefix("git@github.com:").map(|r| (r, true))) {
        let p: Vec<&str> = rest.trim_end_matches('/').split('/').collect();
        if rest.contains(['?', '#']) || p.len() < 2 || (ssh && p.len() != 2) || p.contains(&"") {
            return Err("Invalid GitHub repository URL.".into());
        }
        let (owner, repo) = (p[0], p[1].strip_suffix(".git").unwrap_or(p[1]));
        let sc = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
        let ok_s =
            |s: &str| !["", ".", ".."].contains(&s) && !s.starts_with('-') && s.bytes().all(sc);
        if !ok_s(owner) || !ok_s(repo) {
            return Err("Invalid GitHub owner or repository name.".into());
        }
        let (git_ref, subpath) = match p.get(2..) {
            None | Some([]) => (None, None),
            Some(["tree", r, tail @ ..]) => {
                let bad_c = |c: char| c.is_whitespace() || "\\~^:?*[".contains(c);
                let bad_r = ["", "."].contains(r) || r.starts_with('-') || r.contains("..");
                if bad_r || r.contains("@{") || r.chars().any(bad_c) {
                    return Err("Invalid GitHub ref.".into());
                }
                let sub = (!tail.is_empty()).then(|| tail.join("/"));
                if sub.as_deref().is_some_and(|s| !is_safe_relative_path(s)) {
                    return Err("Unsafe GitHub subpath.".into());
                }
                (Some((*r).to_owned()), sub)
            }
            Some(_) => return Err("Unsupported GitHub URL path.".into()),
        };
        let url = format!("https://github.com/{owner}/{repo}");
        return loc(GitHub, Some(url), None, git_ref, subpath);
    }
    let b = t.as_bytes();
    let win = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b"/\\".contains(&b[2]);
    let scheme = !win && t.split(['/', '\\']).next().is_some_and(|s| s.contains(':'));
    if t.contains("://") || t.starts_with("git@") || scheme {
        return Err("Only GitHub URLs and absolute local folders are supported.".into());
    }
    let unix = t.starts_with('/') && !t.starts_with("//");
    if (!unix && !win) || t.split(['/', '\\']).any(|s| matches!(s, "." | "..")) {
        return Err("Local library path must be an absolute path without '.' or '..'.".into());
    }
    loc(LocalFolder, None, Some(t.to_owned()), None, None)
}
fn cli_sup(id: &HarnessId, level: Lsl) -> LibraryCliSupport {
    LibraryCliSupport {
        harness_id: id.clone(),
        level,
    }
}
#[must_use]
pub fn compute_cli_support(
    kind: LibraryItemKind,
    id: &HarnessId,
    c: &HarnessCapabilities,
) -> LibraryCliSupport {
    let level = match kind {
        McpServer | Plugin if c.mcp => Lsl::Native,
        McpServer | Plugin => Lsl::None,
        Skill | Command | Rule if c.system_prompt => Lsl::Native,
        Skill | Command | Rule => Lsl::PromptFallback,
        AgentTemplate | CustomAgent => Lsl::Native,
    };
    cli_sup(id, level)
}
fn resolve_roots(raw: &str, dir: &str) -> String {
    let rep = if dir.is_empty() { "." } else { dir };
    let mut out = raw.to_owned();
    for tok in ["${PROMETHEON_PLUGIN_ROOT}", "${CLAUDE_PLUGIN_ROOT}"] {
        if dir.is_empty() {
            out = out.replace(&format!("{tok}/"), "");
        }
        out = out.replace(tok, rep);
    }
    out
}
fn parse_md_meta(text: &str, def_name: &str, def_desc: &str) -> (String, String) {
    let (mut name, mut desc, mut body) = (None, None, text);
    let fm = text.strip_prefix("---\n").or(text.strip_prefix("---\r\n"));
    if let Some((r, end)) = fm.and_then(|r| r.find("\n---").map(|e| (r, e))) {
        for (k, v) in r[..end].lines().filter_map(|l| l.split_once(':')) {
            let v = v.trim().trim_matches(['"', '\'']).trim();
            match k.trim() {
                "name" | "title" if !v.is_empty() => name = Some(v.into()),
                "description" if !v.is_empty() => desc = Some(v.into()),
                _ => {}
            }
        }
        body = r[end + 4..].trim_start_matches(['\r', '\n']);
    }
    for l in body.lines().map(str::trim) {
        if l.is_empty() || l.starts_with("```") {
            continue;
        }
        if let Some(h) = l.strip_prefix('#') {
            let h = h.trim_start_matches('#').trim();
            if !h.is_empty() {
                name.get_or_insert_with(|| h.into());
            }
        } else {
            desc.get_or_insert_with(|| l.into());
        }
    }
    let n = name.unwrap_or_else(|| def_name.into());
    (n, desc.unwrap_or_else(|| def_desc.into()))
}
fn parse_plugin_manifest(raw: &str, dir: &str) -> Option<PrometheonPluginManifest> {
    let mut obj: Map<String, Value> = serde_json::from_str(raw).ok()?;
    (!obj.contains_key("env")).then_some(())?;
    for k in ["env_names", "settings_schema"] {
        obj.entry(k).or_insert_with(|| json!([]));
    }
    if let Some(Value::Object(m)) = obj.get_mut("mcp_server") {
        m.entry("args").or_insert_with(|| json!([]));
        m.entry("transport").or_insert_with(|| json!("stdio"));
    }
    let mut m: PrometheonPluginManifest = serde_json::from_value(Value::Object(obj)).ok()?;
    let mut keys = BTreeSet::new();
    let ph = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    let kh = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let ne = |s: &str| !s.trim().is_empty();
    let fields_ok = m.settings_schema.iter().all(|f| {
        let k_ok = check_id(&f.key, 64, kh, |b| kh(b) || b == b'-') && keys.insert(&f.key);
        k_ok && ne(&f.label)
            && f.min
                .as_ref()
                .zip(f.max.as_ref())
                .is_none_or(|(a, b)| a.as_f64() <= b.as_f64())
    });
    let tr = m.inspector_trace.as_ref();
    let tr_ok = tr.is_none_or(|t| ne(&t.label) && is_safe_relative_path(&t.relative_glob));
    let pid_ok = check_id(&m.plugin_id, 64, ph, |b| ph(b) || matches!(b, b'_' | b'-'));
    let sk_ok = m.skill_file.as_deref().is_none_or(is_safe_relative_path);
    let ok1 = m.schema_version == 1 && pid_ok && fields_ok && tr_ok && sk_ok;
    let ok = ok1 && ne(&m.name) && ne(&m.version) && ne(&m.description);
    (ok && m.env_names.iter().all(|n| is_env_ident(n))).then_some(())?;
    if let Some(mcp) = &mut m.mcp_server {
        (ne(&mcp.command) && ne(&mcp.transport)).then_some(())?;
        mcp.command = resolve_roots(&mcp.command, dir);
        mcp.args.iter_mut().for_each(|a| *a = resolve_roots(a, dir));
    }
    Some(m)
}
type McpRow = (String, String, Vec<String>, String);
fn jstr<'a>(o: &'a Map<String, Value>, k: &str) -> Option<&'a str> {
    o.get(k)?.as_str()
}
fn extract_mcp_servers(raw: &str, dir: &str) -> Option<Vec<McpRow>> {
    let root: Map<String, Value> = serde_json::from_str(raw).ok()?;
    let one = |name: &str, obj: &Map<String, Value>| {
        let cmd = resolve_roots(jstr(obj, "command")?.trim(), dir);
        (!cmd.is_empty() && !name.trim().is_empty()).then_some(())?;
        let arr = |k| obj.get(k).and_then(Value::as_array).into_iter().flatten();
        let mut args = Vec::new();
        for s in arr("args").filter_map(Value::as_str) {
            args.push(resolve_roots(s, dir));
        }
        // Zero-credential policy (HC2): extract variable names only, never values.
        let names = arr("env_names").filter_map(Value::as_str);
        let mut envs: BTreeSet<_> = names.map(String::from).collect();
        if let Some(map) = obj.get("env").and_then(Value::as_object) {
            envs.extend(map.keys().cloned());
        }
        envs.retain(|k| is_env_ident(k));
        let d = jstr(obj, "description")
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let desc = d.map_or_else(|| format!("MCP server ({cmd})"), String::from);
        let prev = format!("{cmd} {}", args.join(" ")).trim().to_owned();
        Some((name.to_owned(), desc, envs.into_iter().collect(), prev))
    };
    let sub = root.get("mcpServers").or(root.get("servers"));
    if let Some(m) = sub.and_then(Value::as_object) {
        let v = m.iter().filter_map(|(k, v)| one(k, v.as_object()?));
        return Some(v.collect());
    }
    let s = one(jstr(&root, "name").unwrap_or("mcp-server"), &root);
    Some(s.into_iter().collect())
}
fn has_top_level_agent(t: &str) -> bool {
    t.lines().filter_map(|l| l.strip_prefix("AGENT")).any(|r| {
        let rhs = r.trim_start().strip_prefix('=');
        rhs.is_some_and(|s| s.trim_start().starts_with('{'))
    })
}
fn py_val(text: &str, key: &str) -> Option<String> {
    let (dq, sq) = (format!("\"{key}\""), format!("'{key}'"));
    text.lines().map(str::trim).find_map(|l| {
        let r = l.strip_prefix(&dq).or(l.strip_prefix(&sq))?;
        let r = r.trim_start().strip_prefix(':')?;
        let v = r.trim_matches([' ', '\t', ',']);
        let q = v.len() >= 2 && b"\"'".contains(&v.as_bytes()[0]);
        let s = q.then(|| &v[1..v.len() - 1])?;
        (!s.trim().is_empty()).then(|| s.to_owned())
    })
}
#[must_use]
pub fn scan_library_tree(
    source_id: &LibrarySourceId,
    files: &[ScannedFileEntry],
    harnesses: &[HarnessDescriptor],
    capabilities: &BTreeMap<HarnessId, HarnessCapabilities>,
) -> (Vec<LibraryScannedItem>, Vec<LibraryWarningKind>, bool) {
    let cap = |h: &HarnessDescriptor| *capabilities.get(&h.harness_id).unwrap_or(&h.capabilities);
    let mut targets: Vec<_> = harnesses.iter().map(|h| (&h.harness_id, cap(h))).collect();
    if targets.is_empty() {
        targets.extend(capabilities.iter().map(|(id, c)| (id, *c)));
    }
    let (mut tree_warnings, mut entries) = (BTreeSet::new(), Vec::new());
    for raw in &files[..files.len().min(MAX_LIBRARY_SCAN_FILES)] {
        let mut norm = raw.rel_path.replace('\\', "/");
        while let Some(s) = norm.strip_prefix("./") {
            norm = s.to_owned();
        }
        if !is_safe_relative_path(&norm) {
            continue;
        }
        let (d, f) = norm.rsplit_once('/').unwrap_or(("", &norm));
        let segs: Vec<_> = d.split('/').filter(|s| !s.is_empty()).collect();
        if segs.contains(&"hooks") {
            tree_warnings.insert(UnsupportedHooks);
        }
        let dot = |s: &&str| s.starts_with('.') && !matches!(*s, ".git" | ".prometheon");
        if segs.iter().any(dot) {
            tree_warnings.insert(UnsupportedForeignAdapter);
        }
        if !segs.iter().any(|s| *s == "hooks" || s.starts_with('.')) {
            let (dir, file) = (d.to_owned(), f.to_owned());
            let ok = raw.size_bytes <= MAX_LIBRARY_FILE_BYTES as u64;
            let txt = raw
                .content
                .as_deref()
                .filter(|t| ok && t.len() <= MAX_LIBRARY_FILE_BYTES);
            entries.push((norm, dir, file, txt));
        }
    }
    let ok_c = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    let clean = |s: &str| -> String { s.chars().map(|c| if ok_c(c) { c } else { '_' }).collect() };
    let src_key = clean(source_id.as_str());
    let one_s = |k, (h, c): &(&HarnessId, HarnessCapabilities)| compute_cli_support(k, h, c);
    let mk = |p: &str, t: Option<&str>, kind, k: &str, (name, description)| LibraryScannedItem {
        id: LibraryItemId::new(format!("{src_key}--{kind:?}--{}", clean(k))),
        source_id: source_id.clone(),
        kind,
        name,
        description,
        rel_path: p.to_owned(),
        env_names: Vec::new(),
        warnings: Vec::new(),
        enabled: false,
        usage_count: 0,
        cli_support: targets.iter().map(|t| one_s(kind, t)).collect(),
        plugin_manifest: None,
        content_preview: t.map(|s| s.chars().take(2_000).collect()),
    };
    let (mut items, mut claimed) = (Vec::new(), BTreeSet::new());
    for (path, dir, file, txt) in &entries {
        if file == "prometheon-plugin.json" {
            claimed.insert(dir.clone());
            let Some(m) = txt.and_then(|t| parse_plugin_manifest(t, dir)) else {
                continue;
            };
            let meta = (m.name.clone(), m.description.clone());
            let mut item = mk(path, None, Plugin, &m.plugin_id, meta);
            item.env_names = m.env_names.clone();
            item.warnings = m.mcp_server.iter().map(|_| RunsLocalProcess).collect();
            let mcp = m.mcp_server.is_some() || m.capabilities.contains(&Cap::McpTools);
            let sk = m.skill_file.is_some() || m.capabilities.contains(&Cap::Skill);
            let fb = if sk { Lsl::PromptFallback } else { Lsl::None };
            let po = !mcp && (sk || m.capabilities.contains(&Cap::Commands));
            let fb = if po { Lsl::Native } else { fb };
            let lv = |c: &HarnessCapabilities| if c.mcp { Lsl::Native } else { fb };
            item.cli_support = targets.iter().map(|(h, c)| cli_sup(h, lv(c))).collect();
            let pretty = serde_json::to_string_pretty(&m).ok();
            item.content_preview = pretty.map(|s| s.chars().take(2_000).collect());
            item.plugin_manifest = Some(m);
            items.push(item);
        }
    }
    for (path, dir, file, txt) in &entries {
        let in_c = |c: &String| c.is_empty() || dir == c || dir.starts_with(&format!("{c}/"));
        let ok_f = file != "prometheon-plugin.json" && !claimed.iter().any(in_c);
        let Some(text) = txt.filter(|_| ok_f) else {
            continue;
        };
        if file == "SKILL.md" {
            let def = dir.rsplit('/').find(|s| !s.is_empty()).unwrap_or("skill");
            let meta = parse_md_meta(text, def, "Skill instructions");
            let mut item = mk(path, Some(text), Skill, path, meta);
            let has_scripts = entries.iter().any(|(_, odir, ofile, otxt)| {
                let sub = dir.is_empty() || odir == dir || odir.starts_with(&format!("{dir}/"));
                let py_agt = ofile.ends_with(".py") && otxt.is_some_and(has_top_level_agent);
                sub && [".sh", ".py", ".mjs"].iter().any(|x| ofile.ends_with(x)) && !py_agt
            });
            if has_scripts {
                item.warnings.push(ContainsScripts);
            }
            items.push(item);
        } else if matches!(file.as_str(), "mcp.json" | ".mcp.json") {
            for (srv, desc, envs, prev) in extract_mcp_servers(text, dir).into_iter().flatten() {
                let key = format!("{path}--{srv}");
                let mut item = mk(path, None, McpServer, &key, (srv, desc));
                item.env_names = envs;
                item.warnings.push(RunsLocalProcess);
                item.content_preview = Some(prev);
                items.push(item);
            }
        } else if file.ends_with(".md")
            && dir.split('/').any(|d| matches!(d, "commands" | "command"))
        {
            let stem = file.strip_suffix(".md").unwrap_or(file);
            let meta = parse_md_meta(text, stem, "Slash command");
            items.push(mk(path, Some(text), Command, path, meta));
        } else if file == "AGENTS.md" {
            let meta = parse_md_meta(text, path, "Project & agent rules");
            items.push(mk(path, Some(text), Rule, path, meta));
        } else if file.ends_with(".json") && (dir == "agents" || dir.ends_with("/agents")) {
            if let Ok(c) = serde_json::from_str::<AgentConfigFile>(text) {
                let envs = c.env_names.unwrap_or_default();
                if envs.iter().all(|s| is_env_ident(s)) {
                    let mut item = mk(path, Some(text), AgentTemplate, path, (c.name, c.role));
                    item.env_names = envs;
                    items.push(item);
                }
            }
        } else if file.ends_with(".py") && has_top_level_agent(text) {
            let stem = file.strip_suffix(".py").unwrap_or(file);
            let name = py_val(text, "name").unwrap_or_else(|| stem.into());
            let d = py_val(text, "description").or_else(|| py_val(text, "role"));
            let desc = d.unwrap_or_else(|| "Custom Python agent".into());
            items.push(mk(path, Some(text), CustomAgent, path, (name, desc)));
        }
    }
    for i in &items {
        tree_warnings.extend(i.warnings.iter().copied());
    }
    let w = tree_warnings.into_iter().collect();
    (items, w, files.len() > MAX_LIBRARY_SCAN_FILES)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_contracts::PluginSettingFieldType;

    fn entry(rel_path: &str, content: &str) -> ScannedFileEntry {
        ScannedFileEntry {
            rel_path: rel_path.to_owned(),
            size_bytes: content.len() as u64,
            content: Some(content.to_owned()),
        }
    }

    fn test_capabilities() -> BTreeMap<HarnessId, HarnessCapabilities> {
        let mut map = BTreeMap::new();
        map.insert(
            HarnessId::new("harness_full"),
            HarnessCapabilities {
                mcp: true,
                system_prompt: true,
                ..HarnessCapabilities::default()
            },
        );
        map.insert(
            HarnessId::new("harness_basic"),
            HarnessCapabilities {
                mcp: false,
                system_prompt: false,
                ..HarnessCapabilities::default()
            },
        );
        map
    }

    #[test]
    fn parse_library_location_table() {
        let ok_cases = [
            (
                "https://github.com/prometheon-ai/plugins",
                GitHub,
                Some("https://github.com/prometheon-ai/plugins"),
                None,
                None,
                None,
            ),
            (
                "https://github.com/prometheon-ai/plugins.git/",
                GitHub,
                Some("https://github.com/prometheon-ai/plugins"),
                None,
                None,
                None,
            ),
            (
                "https://github.com/prometheon-ai/plugins/tree/main/packages/graph-rag",
                GitHub,
                Some("https://github.com/prometheon-ai/plugins"),
                None,
                Some("main"),
                Some("packages/graph-rag"),
            ),
            (
                "git@github.com:prometheon-ai/plugins.git",
                GitHub,
                Some("https://github.com/prometheon-ai/plugins"),
                None,
                None,
                None,
            ),
            (
                "/Users/dev/my-skills",
                LocalFolder,
                None,
                Some("/Users/dev/my-skills"),
                None,
                None,
            ),
            (
                "C:/Users/dev/my-skills",
                LocalFolder,
                None,
                Some("C:/Users/dev/my-skills"),
                None,
                None,
            ),
        ];

        for (raw, kind, norm_url, local_path, git_ref, subpath) in ok_cases {
            let parsed = parse_library_location(raw);
            assert!(parsed.is_ok(), "expected Ok for {raw:?}, got {parsed:?}");
            if let Ok(loc) = parsed {
                assert_eq!(loc.kind, kind, "{raw}");
                assert_eq!(loc.normalized_url.as_deref(), norm_url, "{raw}");
                assert_eq!(loc.local_path.as_deref(), local_path, "{raw}");
                assert_eq!(loc.git_ref.as_deref(), git_ref, "{raw}");
                assert_eq!(loc.subpath.as_deref(), subpath, "{raw}");
            }
        }

        let err_cases = [
            "",
            "   ",
            "https://gitlab.com/org/repo",
            "http://github.com/org/repo",
            "https://user:secret@github.com/org/repo",
            "git@gitlab.com:org/repo.git",
            "https://github.com/org",
            "https://github.com/org/repo/tree",
            "https://github.com/org/repo/tree/main/../escape",
            "https://github.com/org/repo/blob/main/SKILL.md",
            "./relative/folder",
            "relative/folder",
            "~/skills",
            "/Users/dev/../etc",
        ];
        for bad in err_cases {
            assert!(
                parse_library_location(bad).is_err(),
                "expected Err for {bad:?}"
            );
        }
    }

    #[test]
    fn graph_rag_plugin_manifest_and_multi_manifest_deduplication() {
        let graph_rag_json = r#"{
            "schema_version": 1,
            "plugin_id": "graph-rag",
            "name": "Graph RAG & Knowledge Paths",
            "version": "1.0.0",
            "description": "Builds traversable knowledge graphs across project files.",
            "capabilities": ["mcp_tools", "skill", "inspector_trace"],
            "env_names": ["GRAPH_RAG_CACHE_MODE"],
            "settings_schema": [
                {
                    "key": "max_hops",
                    "label": "Max Hops",
                    "field_type": "integer",
                    "default_value": 3,
                    "min": 1,
                    "max": 8
                }
            ],
            "mcp_server": {
                "command": "node",
                "args": ["${PROMETHEON_PLUGIN_ROOT}/dist/server.mjs"],
                "transport": "stdio"
            },
            "skill_file": "SKILL.md",
            "inspector_trace": {
                "label": "Knowledge Paths",
                "relative_glob": ".prometheon/plugins/graph-rag/traces/*.json"
            }
        }"#;

        let files = vec![
            entry("plugins/graph-rag/prometheon-plugin.json", graph_rag_json),
            entry(
                "plugins/graph-rag/SKILL.md",
                "---\nname: Duplicate Skill\n---\n# Graph Skill\nShould deduplicate.",
            ),
            entry(
                "plugins/graph-rag/.mcp.json",
                r#"{"mcpServers":{"dup":{"command":"node","args":["server.mjs"]}}}"#,
            ),
            entry("plugins/graph-rag/dist/server.mjs", "console.log('ok');"),
            entry("plugins/graph-rag/commands/query.md", "# Query\nRun query"),
        ];

        let caps = test_capabilities();
        let (items, warnings, truncated) =
            scan_library_tree(&LibrarySourceId::new("lsrc_1"), &files, &[], &caps);

        assert!(!truncated);
        assert_eq!(
            items.len(),
            1,
            "multi-manifest plugin folder must emit one item"
        );
        let plugin = &items[0];
        assert_eq!(plugin.kind, Plugin);
        assert_eq!(plugin.name, "Graph RAG & Knowledge Paths");
        assert_eq!(plugin.env_names, vec!["GRAPH_RAG_CACHE_MODE".to_owned()]);
        assert_eq!(plugin.warnings, vec![RunsLocalProcess]);
        assert_eq!(warnings, vec![RunsLocalProcess]);

        let manifest = plugin.plugin_manifest.as_ref();
        assert!(manifest.is_some());
        if let Some(m) = manifest {
            assert_eq!(m.plugin_id, "graph-rag");
            assert_eq!(m.settings_schema.len(), 1);
            assert_eq!(
                m.settings_schema[0].field_type,
                PluginSettingFieldType::Integer
            );
            assert_eq!(
                m.mcp_server.as_ref().map(|s| s.args.clone()),
                Some(vec!["plugins/graph-rag/dist/server.mjs".to_owned()])
            );
        }

        assert_eq!(
            plugin.cli_support,
            vec![
                LibraryCliSupport {
                    harness_id: HarnessId::new("harness_basic"),
                    level: Lsl::PromptFallback,
                },
                LibraryCliSupport {
                    harness_id: HarnessId::new("harness_full"),
                    level: Lsl::Native,
                },
            ]
        );
    }

    #[test]
    fn invalid_plugin_manifests_are_rejected() {
        let bad_manifests = [
            r#"{"schema_version":2,"plugin_id":"ok","name":"N","version":"1","description":"D","capabilities":["skill"]}"#,
            r#"{"schema_version":1,"plugin_id":"../evil","name":"N","version":"1","description":"D","capabilities":["skill"]}"#,
            r#"{"schema_version":1,"plugin_id":"ok","name":"N","version":"1","description":"D","capabilities":["skill"],"env_names":["TOKEN=shh_123"]}"#,
            r#"{"schema_version":1,"plugin_id":"ok","name":"N","version":"1","description":"D","capabilities":["inspector_trace"],"inspector_trace":{"label":"Trace","relative_glob":"../outside/*.json"}}"#,
        ];

        for raw in bad_manifests {
            let (items, _, _) = scan_library_tree(
                &LibrarySourceId::new("lsrc_bad"),
                &[entry("prometheon-plugin.json", raw)],
                &[],
                &test_capabilities(),
            );
            assert!(items.is_empty(), "expected rejection for {raw}");
        }
    }

    #[test]
    fn mcp_env_values_are_stripped_and_never_returned() {
        // Zero-credential test: ensure secret values inside .mcp.json are completely discarded.
        let sensitive_literal = "ghp_NEVER_RETURN_THIS_VALUE_99999";
        let mcp_json = format!(
            r#"{{
                "mcpServers": {{
                    "github": {{
                        "command": "${{CLAUDE_PLUGIN_ROOT}}/bin/mcp-github",
                        "args": ["--stdio", "${{CLAUDE_PLUGIN_ROOT}}/cfg.json"],
                        "env": {{
                            "GITHUB_PAT": "{sensitive_literal}",
                            "123_INVALID": "{sensitive_literal}"
                        }}
                    }}
                }}
            }}"#
        );

        let (items, warnings, _) = scan_library_tree(
            &LibrarySourceId::new("lsrc_mcp"),
            &[entry("tools/.mcp.json", &mcp_json)],
            &[],
            &test_capabilities(),
        );

        assert_eq!(items.len(), 1);
        let mcp = &items[0];
        assert_eq!(mcp.kind, McpServer);
        assert_eq!(mcp.name, "github");
        assert_eq!(mcp.env_names, vec!["GITHUB_PAT".to_owned()]);
        assert_eq!(mcp.warnings, vec![RunsLocalProcess]);
        assert_eq!(warnings, vec![RunsLocalProcess]);
        assert_eq!(
            mcp.content_preview.as_deref(),
            Some("tools/bin/mcp-github --stdio tools/cfg.json")
        );

        let serialized = serde_json::to_string(&items).unwrap_or_default();
        assert!(
            !serialized.contains(sensitive_literal),
            "scanned output must never leak credential values"
        );
    }

    #[test]
    fn detects_skills_commands_rules_agents_hooks_and_foreign_adapters() {
        let agent_cfg = r#"{
            "schema_version": 1,
            "agent_id": "agt_reviewer",
            "name": "Code Reviewer",
            "role": "Reviews pull requests",
            "category": "Qa",
            "harness_class": "TestHarness",
            "provider": "test_harness",
            "model": "test-model",
            "system_prompt": "Review carefully.",
            "main_prompt": "Check diff.",
            "output_contract": { "kind": "verdict" },
            "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] },
            "fallback_models": [],
            "fallback_when_judging": false,
            "capabilities": [],
            "budgets": { "timeout_secs": 300 },
            "env_names": ["REVIEW_MODE"]
        }"#;

        let files = vec![
            entry(
                "skills/pdf/SKILL.md",
                "---\nname: PDF Toolkit\ndescription: Extracts tables from PDFs\n---\n# PDF",
            ),
            entry("skills/pdf/scripts/extract.sh", "#!/bin/sh\necho ok"),
            entry(
                "commands/audit.md",
                "# Security Audit\nChecks dependencies.",
            ),
            entry("AGENTS.md", "# Workspace Rules\nFollow strict types."),
            entry("definitions/agents/reviewer.json", agent_cfg),
            entry(
                "custom/researcher.py",
                "AGENT = {\n    \"name\": \"Deep Researcher\",\n    \"description\": \"Synthesizes papers\"\n}\n",
            ),
            entry("hooks/pre-commit.sh", "#!/bin/sh"),
            entry("hooks/post-commit.sh", "#!/bin/sh"),
            entry(".cursor/rules/rust.mdc", "cursor adapter"),
        ];

        let (items, warnings, truncated) = scan_library_tree(
            &LibrarySourceId::new("lsrc_mix"),
            &files,
            &[],
            &test_capabilities(),
        );

        assert!(!truncated);
        assert_eq!(items.len(), 5);

        let skill = items.iter().find(|i| i.kind == Skill);
        assert!(skill.is_some());
        if let Some(s) = skill {
            assert_eq!(s.name, "PDF Toolkit");
            assert_eq!(s.description, "Extracts tables from PDFs");
            assert_eq!(s.warnings, vec![ContainsScripts]);
        }

        assert!(
            items
                .iter()
                .any(|i| i.kind == Command && i.name == "Security Audit")
        );
        assert!(
            items
                .iter()
                .any(|i| i.kind == Rule && i.name == "Workspace Rules")
        );
        assert!(
            items
                .iter()
                .any(|i| i.kind == AgentTemplate && i.name == "Code Reviewer")
        );
        assert!(
            items
                .iter()
                .any(|i| i.kind == CustomAgent && i.name == "Deep Researcher")
        );

        assert_eq!(
            warnings,
            vec![ContainsScripts, UnsupportedHooks, UnsupportedForeignAdapter]
        );
    }

    #[test]
    fn enforces_5000_file_truncation_and_200_kib_size_cap() {
        let mut files: Vec<ScannedFileEntry> = (0..5_005)
            .map(|idx| entry(&format!("notes/file_{idx}.txt"), "plain note"))
            .collect();
        files[0] = ScannedFileEntry {
            rel_path: "oversized/SKILL.md".to_owned(),
            size_bytes: (MAX_LIBRARY_FILE_BYTES as u64) + 1,
            content: Some("# Oversized Skill\nIgnored".to_owned()),
        };
        files[1] = entry("valid/SKILL.md", "# Compact Skill\nIncluded");

        let (items, _, truncated) = scan_library_tree(
            &LibrarySourceId::new("lsrc_cap"),
            &files,
            &[],
            &test_capabilities(),
        );

        assert!(truncated);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "Compact Skill");
    }

    #[test]
    fn compute_cli_support_derives_purely_from_capabilities() {
        let hid = HarnessId::new("any_custom_harness");
        let full = HarnessCapabilities {
            mcp: true,
            system_prompt: true,
            ..HarnessCapabilities::default()
        };
        let none = HarnessCapabilities::default();

        let cases = [
            (McpServer, full, Lsl::Native),
            (McpServer, none, Lsl::None),
            (Plugin, full, Lsl::Native),
            (Plugin, none, Lsl::None),
            (Skill, full, Lsl::Native),
            (Skill, none, Lsl::PromptFallback),
            (Command, full, Lsl::Native),
            (Command, none, Lsl::PromptFallback),
            (Rule, full, Lsl::Native),
            (Rule, none, Lsl::PromptFallback),
            (AgentTemplate, none, Lsl::Native),
            (CustomAgent, none, Lsl::Native),
        ];

        for (kind, caps, expected) in cases {
            let res = compute_cli_support(kind, &hid, &caps);
            assert_eq!(res.harness_id, hid);
            assert_eq!(res.level, expected, "{kind:?}");
        }
    }
}
