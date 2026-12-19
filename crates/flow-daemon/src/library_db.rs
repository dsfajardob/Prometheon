//! Persistence for `{FLOW_DATA_DIR}/library-sources.json` and built-in plugin discovery (HC1, HC2, HC8).

use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
};

use flow_contracts::*;
use serde_json::Value;

use crate::{definitions::ensure_no_secret, error::DaemonError};

const LIBRARY_SOURCES_FILE: &str = "library-sources.json";
const PLUGIN_MANIFEST_FILE: &str = "prometheon-plugin.json";

/// Manages `{FLOW_DATA_DIR}/library-sources.json` atomically without creating `state.db` tables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibraryConfigStore {
    data_dir: PathBuf,
    plugins_dir: Option<PathBuf>,
}

impl LibraryConfigStore {
    #[must_use]
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            plugins_dir: None,
        }
    }
    #[must_use]
    pub fn with_plugins_dir(data_dir: impl Into<PathBuf>, plugins: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            plugins_dir: Some(plugins.into()),
        }
    }

    #[must_use]
    pub fn config_path(&self) -> PathBuf {
        self.data_dir.join(LIBRARY_SOURCES_FILE)
    }

    /// Loads `{FLOW_DATA_DIR}/library-sources.json`, returning defaults when absent.
    pub fn load(&self) -> Result<LibrarySourcesConfigFile, DaemonError> {
        let raw = match std::fs::read_to_string(self.config_path()) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
            Err(e) => return Err(e.into()),
        };
        let cfg: LibrarySourcesConfigFile = serde_json::from_str(&raw)?;
        if cfg.schema_version != 1 {
            return Err(DaemonError::Unprocessable(format!(
                "Unsupported schema {}",
                cfg.schema_version
            )));
        }
        Ok(cfg)
    }

    /// Atomically persists `cfg` to `{FLOW_DATA_DIR}/library-sources.json` via a sibling `.tmp` file.
    pub fn save(&self, cfg: &LibrarySourcesConfigFile) -> Result<(), DaemonError> {
        ensure_no_secret(cfg)?;
        std::fs::create_dir_all(&self.data_dir)?;
        let tmp = self.data_dir.join(format!(
            ".{LIBRARY_SOURCES_FILE}.{}.tmp",
            uuid::Uuid::new_v4()
        ));
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        let body = format!("{}\n", serde_json::to_string_pretty(cfg)?);
        let res = f.write_all(body.as_bytes()).and_then(|()| f.sync_all());
        drop(f);
        if let Err(err) = res.and_then(|()| std::fs::rename(&tmp, self.config_path())) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err.into());
        }
        Ok(())
    }

    /// Discovers built-in plugin dirs with `prometheon-plugin.json` (HC1), merging stored `enabled_item_ids`.
    #[must_use]
    pub fn discover_builtin_plugin_sources(&self) -> Vec<(LibrarySourceRecord, PathBuf)> {
        let Some(entries) = self
            .resolve_plugins_dir()
            .and_then(|r| std::fs::read_dir(r).ok())
        else {
            return vec![];
        };
        let stored: BTreeMap<_, _> = self
            .load()
            .unwrap_or_default()
            .sources
            .into_iter()
            .map(|s| (s.id.clone(), s))
            .collect();
        let mut subdirs: Vec<_> = entries
            .filter_map(Result::ok)
            .filter_map(|e| {
                let (p, n) = (e.path(), e.file_name().to_str()?.to_owned());
                (p.is_dir() && p.join(PLUGIN_MANIFEST_FILE).is_file()).then_some((n, p))
            })
            .collect();
        subdirs.sort_by(|a, b| a.0.cmp(&b.0));
        subdirs
            .into_iter()
            .map(|(dir_name, subdir)| {
                let id = LibrarySourceId::new(format!("src_builtin_{dir_name}"));
                let prev = stored.get(&id);
                let rec = LibrarySourceRecord {
                    id,
                    kind: LibrarySourceKind::BuiltinPlugin,
                    location: subdir.to_string_lossy().into_owned(),
                    subpath: None,
                    git_ref: None,
                    pinned_commit: None,
                    enabled_item_ids: prev.map(|s| s.enabled_item_ids.clone()).unwrap_or_default(),
                    added_at_utc_ms: prev.map_or(0, |s| s.added_at_utc_ms),
                };
                (rec, subdir)
            })
            .collect()
    }

    fn resolve_plugins_dir(&self) -> Option<PathBuf> {
        self.plugins_dir
            .clone()
            .filter(|p| p.is_dir())
            .or_else(|| {
                std::env::var_os("FLOW_PLUGINS_DIR")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                    .filter(|p| p.is_dir())
            })
            .or_else(|| {
                let (exe, cwd) = (std::env::current_exe().ok(), std::env::current_dir().ok());
                [
                    exe.as_deref(),
                    cwd.as_deref(),
                    Some(Path::new(env!("CARGO_MANIFEST_DIR"))),
                ]
                .into_iter()
                .flatten()
                .flat_map(Path::ancestors)
                .map(|a| a.join("plugins"))
                .find(|c| {
                    std::fs::read_dir(c)
                        .into_iter()
                        .flatten()
                        .filter_map(Result::ok)
                        .any(|e| e.path().is_dir() && e.path().join(PLUGIN_MANIFEST_FILE).is_file())
                })
            })
    }

    fn mutate<R>(
        &self,
        f: impl FnOnce(&mut LibrarySourcesConfigFile) -> (bool, R),
    ) -> Result<R, DaemonError> {
        let mut cfg = self.load()?;
        let (dirty, out) = f(&mut cfg);
        if dirty {
            self.save(&cfg)?;
        }
        Ok(out)
    }
    pub fn upsert_source(
        &self,
        src: LibrarySourceRecord,
    ) -> Result<LibrarySourcesConfigFile, DaemonError> {
        self.mutate(|c| {
            upsert_by(&mut c.sources, src, |a, b| a.id == b.id);
            (true, c.clone())
        })
    }
    pub fn remove_source(&self, id: &LibrarySourceId) -> Result<bool, DaemonError> {
        self.mutate(|c| {
            let n = c.sources.len();
            c.sources.retain(|s| &s.id != id);
            let d = c.sources.len() != n;
            (d, d)
        })
    }
    pub fn upsert_local_mcp(
        &self,
        mcp: LocalMcpServerConfig,
    ) -> Result<LibrarySourcesConfigFile, DaemonError> {
        self.mutate(|c| {
            upsert_by(&mut c.local_mcp_servers, mcp, |a, b| a.id == b.id);
            (true, c.clone())
        })
    }
    pub fn remove_local_mcp(&self, id: &LibraryItemId) -> Result<bool, DaemonError> {
        self.mutate(|c| {
            let n = c.local_mcp_servers.len();
            c.local_mcp_servers.retain(|m| &m.id != id);
            let d = c.local_mcp_servers.len() != n;
            (d, d)
        })
    }
    /// Records an installed plugin with its source in one write; `false` (nothing written) when
    /// a plugin with the same id is already installed.
    pub fn record_plugin_install(
        &self,
        src: LibrarySourceRecord,
        rec: InstalledPluginRecord,
    ) -> Result<bool, DaemonError> {
        self.mutate(|c| {
            let list = c.installed_plugins.get_or_insert_with(Vec::new);
            if list.iter().any(|p| p.plugin_id == rec.plugin_id) {
                return (false, false);
            }
            list.push(rec);
            upsert_by(&mut c.sources, src, |a, b| a.id == b.id);
            (true, true)
        })
    }
    pub fn set_plugin_settings(
        &self,
        plugin_id: &str,
        settings: Value,
    ) -> Result<LibrarySourcesConfigFile, DaemonError> {
        if plugin_id.trim().is_empty() {
            return Err(FieldValidationError {
                field: "plugin_id".into(),
                code: "invalid_plugin_id".into(),
                message: "Empty plugin id.".into(),
            }
            .into());
        }
        self.mutate(|c| {
            c.plugin_settings.insert(plugin_id.to_owned(), settings);
            (true, c.clone())
        })
    }
}

fn upsert_by<T>(items: &mut Vec<T>, item: T, same: impl Fn(&T, &T) -> bool) {
    if let Some(slot) = items.iter_mut().find(|x| same(x, &item)) {
        *slot = item;
    } else {
        items.push(item);
    }
}
