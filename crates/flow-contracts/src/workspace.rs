//! Where a workspace keeps what Prometheon writes (IMPLEMENTATION_PLAN.md §2.8, hard
//! constraint 8).
//!
//! Prometheon manages no code, assets or outputs. Agents work inside the target project
//! folder, and everything that records their work lives in a `.prometheon` folder inside it,
//! so a project's history moves with the project. The app's own data folder keeps only
//! definitions, settings and the list of known workspaces.
//!
//! [`WorkspacePaths`] is the only definition of that layout. Nothing else joins these paths.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{RunId, SessionId};

/// Name of the folder Prometheon owns inside a workspace.
pub const WORKSPACE_DIR_NAME: &str = ".prometheon";

/// The line that keeps that folder out of the user's Git status. It goes into
/// `.git/info/exclude`, never into the user's `.gitignore`.
pub const WORKSPACE_GIT_EXCLUDE_LINE: &str = "/.prometheon/";

/// Every place Prometheon writes inside one workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct WorkspacePaths {
    /// The project folder itself: the user's files.
    pub workspace_root: PathBuf,
    /// `<workspace>/.prometheon`
    pub root: PathBuf,
    /// The workspace's SQLite store: sessions, turns, cards, runs and the event log.
    pub store_db: PathBuf,
    /// Project settings (`ProjectSettingsFile`).
    pub settings_file: PathBuf,
    /// Git worktrees agents work in.
    pub worktrees: PathBuf,
    /// One folder per run, holding its scratch folders and logs.
    pub runs: PathBuf,
    /// Content-addressed blobs: logs, pictures, artifacts, flow snapshots.
    pub assets: PathBuf,
    /// Specs and project instructions.
    pub documents: PathBuf,
}

impl WorkspacePaths {
    #[must_use]
    pub fn of(workspace_root: &Path) -> Self {
        let root = workspace_root.join(WORKSPACE_DIR_NAME);
        Self {
            workspace_root: workspace_root.to_path_buf(),
            store_db: root.join("store.db"),
            settings_file: root.join("settings.json"),
            worktrees: root.join("worktrees"),
            runs: root.join("runs"),
            assets: root.join("assets"),
            documents: root.join("documents"),
            root,
        }
    }

    /// The folder of one run: `runs/<run_id>`. Callers pass ids that are safe path segments.
    #[must_use]
    pub fn run_dir(&self, run_id: &RunId) -> PathBuf {
        self.runs.join(run_id.as_str())
    }

    /// Where the worktrees of one session live: `worktrees/<session_id>`.
    #[must_use]
    pub fn session_worktrees(&self, session_id: &SessionId) -> PathBuf {
        self.worktrees.join(session_id.as_str())
    }
}
