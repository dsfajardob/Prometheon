//! Where a workspace keeps what Prometheon writes (IMPLEMENTATION_PLAN.md §2.8, hard
//! constraint 8).
//!
//! Prometheon manages no code, assets or outputs. Agents work inside the target project
//! folder, and everything that records their work lives in a `.prometheon` folder inside it,
//! so a project's history moves with the project. The app's own data folder keeps only
//! definitions, settings and the list of known workspaces.
//!
//! [`WorkspacePaths`] is the only definition of that layout. Nothing else joins these paths.
//! Every path built from an id goes through one check, so an id can never point outside the
//! workspace's own folder.

use std::{
    num::NonZeroU32,
    path::{Component, Path, PathBuf},
};

use serde::Serialize;
use specta::Type;

use crate::{AgentId, CardId, ChangeSetId, LibrarySourceId, NodeId, RunId, SessionId};

/// Name of the folder Prometheon owns inside a workspace.
pub const WORKSPACE_DIR_NAME: &str = ".prometheon";

/// The line that keeps that folder out of the user's Git status. It goes into
/// `.git/info/exclude`, never into the user's `.gitignore`. It is not anchored, so it also
/// works when the workspace is a subfolder of its repository.
pub const WORKSPACE_GIT_EXCLUDE_LINE: &str = ".prometheon/";

/// Every place Prometheon writes inside one workspace. Built only by [`WorkspacePaths::of`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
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

/// Validates that `raw` is a non-empty, cross-platform safe relative path or output glob with at
/// least one normal path segment that stays inside the workspace.
///
/// Rejects empty/whitespace-only strings, NUL bytes, leading `/` or `\`, Windows drive prefixes
/// (`C:...`), any `..` traversal component across both `/` and `\` separators, and
/// current-directory-only paths such as `"."`.
#[must_use]
pub fn is_safe_relative_path(raw: &str) -> bool {
    if raw.contains('\0') {
        return false;
    }

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }

    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return false;
    }

    let bytes = trimmed.as_bytes();
    if let (Some(&first), Some(&second)) = (bytes.first(), bytes.get(1))
        && first.is_ascii_alphabetic()
        && second == b':'
    {
        return false;
    }

    for component in Path::new(trimmed).components() {
        match component {
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
            Component::CurDir | Component::Normal(_) => {}
        }
    }

    let mut has_normal_segment = false;
    for segment in trimmed.split(['/', '\\']) {
        if segment == ".." {
            return false;
        }
        if !segment.is_empty() && segment != "." {
            has_normal_segment = true;
        }
    }

    has_normal_segment
}

/// A node's name in another folder: `<node_id>@<folder>`. With the folder's slug it names the
/// node's worktree there ([`WorkspacePaths::run_folder_worktree`]); with the folder's id, its
/// lease and its hidden refs (`refs/flows/<run>/<node_id>@<folder id>/<tag>_<n>`).
#[must_use]
pub fn folder_worktree_node(node_id: &NodeId, folder: &str) -> NodeId {
    NodeId::from(format!("{node_id}@{folder}"))
}

/// The id as a path segment, or `None` when it is not exactly one plain segment (empty, `..`,
/// or containing a separator).
fn segment(id: &str) -> Option<&str> {
    let mut components = Path::new(id).components();
    let single = matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    );
    single.then_some(id)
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

    /// Where "export the specification to the project" writes: `docs/product-spec.md` among the
    /// user's own files, outside `.prometheon/` on purpose.
    #[must_use]
    pub fn exported_spec_file(&self) -> PathBuf {
        self.workspace_root.join("docs").join("product-spec.md")
    }

    /// `runs/<run_id>`. `None` when the id is not a plain path segment.
    #[must_use]
    pub fn run_dir(&self, run_id: &RunId) -> Option<PathBuf> {
        Some(self.runs.join(segment(run_id.as_str())?))
    }

    /// `agents/.history/<agent_id>`: the earlier versions of a project agent's definition.
    /// `None` when the id is not a plain path segment.
    #[must_use]
    pub fn agent_history_dir(&self, agent_id: &AgentId) -> Option<PathBuf> {
        Some(
            self.root
                .join("agents")
                .join(".history")
                .join(segment(agent_id.as_str())?),
        )
    }

    /// `trials/<run_id>/repo`: the scratch Git repository a trial run works in, instead of the
    /// user's files. `None` when the id is not a plain path segment.
    #[must_use]
    pub fn trial_repo(&self, run_id: &RunId) -> Option<PathBuf> {
        Some(
            self.root
                .join("trials")
                .join(segment(run_id.as_str())?)
                .join("repo"),
        )
    }

    /// `runs/<run_id>/scratch`: the folder of a run's [`Self::run_scratch_dir`]s.
    #[must_use]
    pub fn run_scratch_root(&self, run_id: &RunId) -> Option<PathBuf> {
        Some(self.run_dir(run_id)?.join("scratch"))
    }

    /// `runs/<run_id>/scratch/<node_id>`: the throwaway folder of one node of a run.
    #[must_use]
    pub fn run_scratch_dir(&self, run_id: &RunId, node_id: &NodeId) -> Option<PathBuf> {
        Some(
            self.run_scratch_root(run_id)?
                .join(segment(node_id.as_str())?),
        )
    }

    /// `runs/<run_id>/docs`: a step run's read-only copy of its session's documents.
    #[must_use]
    pub fn run_docs_dir(&self, run_id: &RunId) -> Option<PathBuf> {
        Some(self.run_dir(run_id)?.join("docs"))
    }

    /// `runs/<run_id>/art`: a step run's read-only copies of the art direction's reference
    /// pictures.
    #[must_use]
    pub fn run_art_dir(&self, run_id: &RunId) -> Option<PathBuf> {
        Some(self.run_dir(run_id)?.join("art"))
    }

    /// `runs/<run_id>/logs`.
    #[must_use]
    pub fn run_logs_dir(&self, run_id: &RunId) -> Option<PathBuf> {
        Some(self.run_dir(run_id)?.join("logs"))
    }

    /// `runs/<run_id>/media`: a run's read-only copies of the pictures it reviews.
    #[must_use]
    pub fn run_media_dir(&self, run_id: &RunId) -> Option<PathBuf> {
        Some(self.run_dir(run_id)?.join("media"))
    }

    /// `worktrees/runs/<run_id>/<node_id>`: the checkout one node of a flow run works in.
    #[must_use]
    pub fn run_worktree(&self, run_id: &RunId, node_id: &NodeId) -> Option<PathBuf> {
        Some(
            self.worktrees
                .join("runs")
                .join(segment(run_id.as_str())?)
                .join(segment(node_id.as_str())?),
        )
    }

    /// `worktrees/runs/<run_id>/<node_id>@<folder_slug>`: the checkout one node of a flow run
    /// works in for another writable Git folder of the project, beside its own.
    #[must_use]
    pub fn run_folder_worktree(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
        folder_slug: &str,
    ) -> Option<PathBuf> {
        segment(folder_slug)?;
        self.run_worktree(run_id, &folder_worktree_node(node_id, folder_slug))
    }

    /// `agents/<agent_id>.avatar.<ext>`: the picture of one project agent.
    /// `None` when the id or extension is not a plain path segment.
    #[must_use]
    pub fn agent_avatar_file(&self, agent_id: &AgentId, ext: &str) -> Option<PathBuf> {
        let id = segment(agent_id.as_str())?;
        let ext = segment(ext)?;
        let file_name = format!("{id}.avatar.{ext}");
        let file_name = segment(&file_name)?;
        Some(self.root.join("agents").join(file_name))
    }

    /// `worktrees/sessions/<session_id>/<folder_id>/<card_id>`: the checkout of one card in one
    /// linked folder of the project.
    #[must_use]
    pub fn card_worktree(
        &self,
        session_id: &SessionId,
        folder_id: &str,
        card_id: &CardId,
    ) -> Option<PathBuf> {
        Some(
            self.worktrees
                .join("sessions")
                .join(segment(session_id.as_str())?)
                .join(segment(folder_id)?)
                .join(segment(card_id.as_str())?),
        )
    }

    /// `documents/context`: the bytes of the project's context files (FTR-FILES).
    #[must_use]
    pub fn context_files_dir(&self) -> PathBuf {
        self.documents.join("context")
    }

    /// `sessions`: one folder per session.
    #[must_use]
    pub fn sessions_dir(&self) -> PathBuf {
        self.root.join("sessions")
    }

    /// `sessions/<session_id>/docs`: a session's private documents (DOCUMENTS-04).
    #[must_use]
    pub fn session_docs_dir(&self, session_id: &SessionId) -> Option<PathBuf> {
        let session = self.sessions_dir().join(segment(session_id.as_str())?);
        Some(session.join("docs"))
    }

    /// `sessions/<session_id>/reports`: the shareable reports written for a session.
    #[must_use]
    pub fn session_reports_dir(&self, session_id: &SessionId) -> Option<PathBuf> {
        Some(self.session_docs_dir(session_id)?.with_file_name("reports"))
    }

    /// `sessions/<session_id>/staging`: where a copy to the project is staged.
    #[must_use]
    pub fn session_staging_dir(&self, session_id: &SessionId) -> Option<PathBuf> {
        Some(self.session_docs_dir(session_id)?.with_file_name("staging"))
    }

    /// `sessions/<session_id>/changes`: the stored diffs of a session's change sets.
    #[must_use]
    pub fn session_changes_dir(&self, session_id: &SessionId) -> Option<PathBuf> {
        Some(self.session_docs_dir(session_id)?.with_file_name("changes"))
    }

    /// `sessions/<session_id>/changes/<change_set_id>.json`: one change set's stored diff.
    #[must_use]
    pub fn session_change_file(
        &self,
        session_id: &SessionId,
        change_set_id: &ChangeSetId,
    ) -> Option<PathBuf> {
        let file_name = format!("{}.json", segment(change_set_id.as_str())?);
        Some(self.session_changes_dir(session_id)?.join(file_name))
    }

    /// `sessions/<session_id>/rounds`: the folder of a session's [`Self::session_round_dir`]s.
    #[must_use]
    pub fn session_rounds_dir(&self, session_id: &SessionId) -> Option<PathBuf> {
        Some(self.session_docs_dir(session_id)?.with_file_name("rounds"))
    }

    /// `sessions/<session_id>/rounds/<round>`: what a session's nodes returned in one round.
    #[must_use]
    pub fn session_round_dir(&self, session_id: &SessionId, round: NonZeroU32) -> Option<PathBuf> {
        Some(self.session_rounds_dir(session_id)?.join(round.to_string()))
    }

    /// One node's file in that folder: `<node_id>.json` for data, a verdict or cards,
    /// `<node_id>.md` for text.
    #[must_use]
    pub fn session_round_output_file(
        &self,
        session_id: &SessionId,
        round: NonZeroU32,
        node_id: &NodeId,
        structured: bool,
    ) -> Option<PathBuf> {
        let extension = if structured { "json" } else { "md" };
        let file_name = format!("{}.{extension}", segment(node_id.as_str())?);
        Some(self.session_round_dir(session_id, round)?.join(file_name))
    }

    /// `sessions/<top_session_id>/handover/<child_session_id>`: the files a child session of
    /// the top session's tree handed over beside its code.
    #[must_use]
    pub fn session_handover_assets_dir(
        &self,
        top_session_id: &SessionId,
        child_session_id: &SessionId,
    ) -> Option<PathBuf> {
        let handover = self
            .session_docs_dir(top_session_id)?
            .with_file_name("handover");
        Some(handover.join(segment(child_session_id.as_str())?))
    }

    #[must_use]
    pub fn library_source_dir(&self, source_id: &LibrarySourceId) -> Option<PathBuf> {
        Some(self.root.join("library").join(segment(source_id.as_str())?))
    }

    #[must_use]
    pub fn plugin_data_dir(&self, plugin_id: &str) -> Option<PathBuf> {
        Some(self.root.join("plugins").join(segment(plugin_id)?))
    }

    /// `harness-sessions/<harness_id>`: where a CLI keeps the sessions of its runs in this
    /// workspace, so a later run can resume them. `None` when the id is not a plain path segment.
    #[must_use]
    pub fn harness_sessions_dir(&self, harness_id: &str) -> Option<PathBuf> {
        Some(
            self.root
                .join("harness-sessions")
                .join(segment(harness_id)?),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_cannot_leave_the_workspace_folder() {
        let paths = WorkspacePaths::of(Path::new("/work/shop"));
        assert_eq!(
            paths.run_dir(&RunId::new("run_1")),
            Some(PathBuf::from("/work/shop/.prometheon/runs/run_1"))
        );
        assert_eq!(
            paths.agent_avatar_file(&AgentId::new("agt_1"), "png"),
            Some(PathBuf::from(
                "/work/shop/.prometheon/agents/agt_1.avatar.png"
            ))
        );
        assert_eq!(
            paths.library_source_dir(&LibrarySourceId::new("lsrc_1")),
            Some(PathBuf::from("/work/shop/.prometheon/library/lsrc_1"))
        );
        assert_eq!(
            paths.plugin_data_dir("knowledge"),
            Some(PathBuf::from("/work/shop/.prometheon/plugins/knowledge"))
        );
        assert_eq!(
            paths.run_art_dir(&RunId::new("run_1")),
            Some(PathBuf::from("/work/shop/.prometheon/runs/run_1/art"))
        );
        assert_eq!(
            paths.run_media_dir(&RunId::new("run_1")),
            Some(PathBuf::from("/work/shop/.prometheon/runs/run_1/media"))
        );
        for bad in ["", "..", "../x", "a/b", "/abs", "."] {
            assert_eq!(paths.run_dir(&RunId::new(bad)), None, "{bad:?}");
            assert_eq!(paths.run_art_dir(&RunId::new(bad)), None, "{bad:?}");
            assert_eq!(paths.run_media_dir(&RunId::new(bad)), None, "{bad:?}");
            assert_eq!(
                paths.library_source_dir(&LibrarySourceId::new(bad)),
                None,
                "{bad:?}"
            );
            assert_eq!(paths.plugin_data_dir(bad), None, "{bad:?}");
            assert_eq!(
                paths.session_docs_dir(&SessionId::new(bad)),
                None,
                "{bad:?}"
            );
            assert_eq!(
                paths.agent_avatar_file(&AgentId::new(bad), "png"),
                None,
                "{bad:?}"
            );
            assert_eq!(
                paths.agent_avatar_file(&AgentId::new("agt_1"), bad),
                None,
                "{bad:?}"
            );
            assert_eq!(
                paths.card_worktree(&SessionId::new("ses_1"), bad, &CardId::new("crd_1")),
                None,
                "{bad:?}"
            );
        }
    }

    #[test]
    fn round_files_stay_inside_the_session_folder() {
        let paths = WorkspacePaths::of(Path::new("/work/shop"));
        let (session, node) = (SessionId::new("ses_1"), NodeId::new("agent-qa"));
        let round = NonZeroU32::MIN.saturating_add(2);
        let dir = "/work/shop/.prometheon/sessions/ses_1/rounds/3";
        assert_eq!(
            paths.session_round_dir(&session, round),
            Some(PathBuf::from(dir))
        );
        for (structured, name) in [(true, "agent-qa.json"), (false, "agent-qa.md")] {
            assert_eq!(
                paths.session_round_output_file(&session, round, &node, structured),
                Some(Path::new(dir).join(name))
            );
        }
        for bad in ["", "..", "../x", "a/b", "/abs", "."] {
            assert_eq!(
                paths.session_round_dir(&SessionId::new(bad), round),
                None,
                "{bad:?}"
            );
            for (session_id, node_id) in [(bad, "agent-qa"), ("ses_1", bad)] {
                assert_eq!(
                    paths.session_round_output_file(
                        &SessionId::new(session_id),
                        round,
                        &NodeId::new(node_id),
                        true
                    ),
                    None,
                    "{session_id:?} {node_id:?}"
                );
            }
        }
    }

    #[test]
    fn handover_files_stay_inside_the_top_sessions_folder() {
        let paths = WorkspacePaths::of(Path::new("/work/shop"));
        let (top, child) = (SessionId::new("ses_top"), SessionId::new("ses_kid"));
        assert_eq!(
            paths.session_handover_assets_dir(&top, &child),
            Some(PathBuf::from(
                "/work/shop/.prometheon/sessions/ses_top/handover/ses_kid"
            ))
        );
        for bad in ["", "..", "../x", "a/b", "/abs", ".", "ses_1/../.."] {
            let bad = SessionId::new(bad);
            assert_eq!(
                paths.session_handover_assets_dir(&bad, &child),
                None,
                "{bad}"
            );
            assert_eq!(paths.session_handover_assets_dir(&top, &bad), None, "{bad}");
        }
    }

    #[test]
    fn change_files_stay_inside_the_session_folder() {
        let paths = WorkspacePaths::of(Path::new("/work/shop"));
        let (session, change) = (SessionId::new("ses_1"), ChangeSetId::new("chs_1"));
        let dir = "/work/shop/.prometheon/sessions/ses_1/changes";
        assert_eq!(
            paths.session_changes_dir(&session),
            Some(PathBuf::from(dir))
        );
        assert_eq!(
            paths.session_change_file(&session, &change),
            Some(Path::new(dir).join("chs_1.json"))
        );
        for bad in ["", "..", "../x", "a/b", "/abs", "."] {
            let bad_session = SessionId::new(bad);
            assert_eq!(paths.session_changes_dir(&bad_session), None, "{bad:?}");
            assert_eq!(
                paths.session_change_file(&bad_session, &change),
                None,
                "{bad:?}"
            );
            let bad_change = ChangeSetId::new(bad);
            assert_eq!(
                paths.session_change_file(&session, &bad_change),
                None,
                "{bad:?}"
            );
        }
    }

    #[test]
    fn harness_sessions_stay_inside_the_workspace_folder() {
        let paths = WorkspacePaths::of(Path::new("/work/shop"));
        assert_eq!(
            paths.harness_sessions_dir("Pi"),
            Some(PathBuf::from("/work/shop/.prometheon/harness-sessions/Pi"))
        );
        for bad in ["", "..", "../x", "a/b", "/abs", "."] {
            assert_eq!(paths.harness_sessions_dir(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn output_glob_validation_table() {
        let cases = [
            ("out/*.txt", true),
            ("crates/**/*.rs", true),
            ("**/*", true),
            ("./dist/*.js", true),
            ("docs/v1..2/notes.md", true),
            ("..hidden/file.txt", true),
            ("", false),
            ("   \t ", false),
            (".", false),
            ("./", false),
            ("..", false),
            ("../secret.txt", false),
            ("..\\secret.txt", false),
            ("a/../b", false),
            ("a\\..\\b", false),
            ("a/..", false),
            ("/etc/passwd", false),
            ("\\Windows\\System32\\*", false),
            ("//server/share/*", false),
            ("C:foo", false),
            ("C:/foo/*", false),
            ("C:\\foo\\*", false),
            ("out/bad\0glob", false),
        ];
        for (pattern, expected) in cases {
            assert_eq!(is_safe_relative_path(pattern), expected, "{pattern:?}");
        }
    }
}
