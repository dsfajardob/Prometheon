#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Old rounds keep one line (ROUND-03D). When a round of a session that repeats starts, each
//! round that ended more than `kept_rounds` rounds before it (the app setting,
//! [`DEFAULT_KEPT_ROUNDS`] when it is missing) and still holds its details is reduced to its row
//! in `session_rounds`: the count and the bytes of what its steps returned (the outputs its
//! turns showed) are written there, and its round
//! folder, its runs' folders (logs and scratch), its checkpoints and its runs' events go, except
//! the usage and the starts and ends of rounds. The session keeps the turn items of its last
//! [`SESSION_ITEMS_KEPT_ROUNDS`] rounds only.
//!
//! Never removed: the pins' points, the invocations (the usage), the round rows, the asset
//! store, anything in a Git folder or a branch, anything outside `<workspace>/.prometheon/`.
//! Every path comes from [`WorkspacePaths`] and goes through [`remove_inside`]. The files go
//! first and the records last, with the line, in one transaction: a compaction that stopped
//! half-way leaves the round with its details, and the next round start does it again in full.
//! It runs in the session driver, a writer, never from a GET.

use std::{
    collections::BTreeSet,
    io::ErrorKind,
    num::NonZeroU32,
    path::{Component, Path, PathBuf},
};

use flow_contracts::{
    AppSettings, CardExecutionState, DEFAULT_KEPT_ROUNDS, EventPayload, FlowValue, NodeRunStatus,
    OutputKind, RoundSummary, RunId, SESSION_ITEMS_KEPT_ROUNDS, SessionCheckpoint, SessionEvent,
    SessionId, SessionRoundRecord, SessionTurn, WorkspacePaths,
};
use flow_engine::session_engine::rounds::plan_round_compaction;

use crate::{
    dashboard_recorder::list_round_run_ids, db::WorkspaceDb, error::DaemonError,
    trial_runs::step_value, workspace_stores::WorkspaceStore,
};

/// How many rounds keep their details: the setting, else [`DEFAULT_KEPT_ROUNDS`].
#[must_use]
pub fn kept_rounds(settings: &AppSettings) -> NonZeroU32 {
    (settings
        .kept_rounds
        .or(NonZeroU32::new(DEFAULT_KEPT_ROUNDS)))
    .unwrap_or(NonZeroU32::MIN)
}

/// Reduces each round of `sid` that `latest`, the round that starts, leaves out of the kept
/// ones to its one line, with the settings of `data_dir`. A round that cannot be compacted is
/// logged and left whole for the next time. Answers the time before which the session's turn
/// items go ([`turn_items_cutoff`]).
pub async fn compact_old_rounds(
    store: &WorkspaceStore,
    data_dir: Option<&Path>,
    sid: &SessionId,
    latest: u32,
) -> Result<Option<i64>, DaemonError> {
    let settings = match data_dir {
        Some(dir) => (crate::settings::read_user_settings(dir).await).unwrap_or_else(|err| {
            tracing::warn!(error = ?err, "user settings unreadable; rounds keep the default");
            AppSettings::default()
        }),
        None => AppSettings::default(),
    };
    let rounds = store.db().list_session_rounds(sid).await?;
    let with_details: Vec<NonZeroU32> = (rounds.iter())
        .filter(|r| r.summary.is_none() && r.ended_at_utc_ms.is_some())
        .map(|r| r.number)
        .collect();
    for round in plan_round_compaction(&with_details, latest, kept_rounds(&settings)) {
        if let Err(err) = Box::pin(compact_round(store, sid, round)).await {
            tracing::warn!(session = %sid, round = round.get(), error = %err,
                "an old round keeps its details until the next round starts");
        }
    }
    Ok(turn_items_cutoff(&rounds, latest))
}

/// Leaves `round` of `sid` its one line: its files go first, then its records with the line.
async fn compact_round(
    store: &WorkspaceStore,
    sid: &SessionId,
    round: NonZeroU32,
) -> Result<(), DaemonError> {
    let (db, paths) = (store.db(), store.paths());
    let checkpoints: Vec<_> = (db.list_checkpoints(sid).await?.into_iter())
        .filter(|cp| cp.round == Some(round.get()))
        .collect();
    let mut runs: BTreeSet<RunId> = (list_round_run_ids(db, sid, round.get()).await?)
        .into_iter()
        .collect();
    runs.extend(checkpoints.iter().filter_map(|cp| cp.run_id.clone()));
    // What the round's steps returned, as its turns showed it: one output for each passing
    // attempt that handed one in, and its size, from the run records, which stay.
    let mut summary = RoundSummary {
        outputs: 0,
        output_bytes: 0,
    };
    for (cp, kind) in checkpoints
        .iter()
        .filter_map(|cp| Some((cp, handed_in(cp)?)))
    {
        let bytes = match &cp.run_id {
            Some(run_id) => returned_bytes(db, run_id, kind).await?,
            None => 0,
        };
        summary.outputs = summary.outputs.saturating_add(1);
        summary.output_bytes = summary.output_bytes.saturating_add(bytes);
    }
    let mut doomed: Vec<PathBuf> = paths.session_round_dir(sid, round).into_iter().collect();
    doomed.extend(runs.iter().filter_map(|run| paths.run_dir(run)));
    let owned = paths.clone();
    let removed = tokio::task::spawn_blocking(move || {
        (doomed.iter()).try_for_each(|path| remove_inside(&owned, path))
    });
    (removed.await)
        .map_err(|err| DaemonError::Internal(err.to_string()))?
        .map_err(DaemonError::Internal)?;
    let runs: Vec<RunId> = runs.into_iter().collect();
    db.compact_session_round(sid, round, &runs, summary).await
}

/// The kind of the output a passing step attempt handed in; `None` when it did not pass or
/// handed in nothing (its turn then shows no output for it).
fn handed_in(cp: &SessionCheckpoint) -> Option<OutputKind> {
    let passing = (cp.state == CardExecutionState::Succeeded)
        .then(|| cp.output_validation.iter().rev().find(|r| r.passed))
        .flatten();
    passing.and_then(|r| r.delivered_kind)
}

/// The size of what the step of `run_id` returned: the value of the node its output check read
/// (the run's `session.output_checked` event), else of its last succeeded node with a value.
async fn returned_bytes(
    db: &WorkspaceDb,
    run_id: &RunId,
    kind: OutputKind,
) -> Result<u64, DaemonError> {
    let Some(details) = db.get_run_details(run_id).await? else {
        return Ok(0);
    };
    let checked: Vec<String> = sqlx::query_scalar(
        "SELECT payload_json FROM events WHERE run_id = ?1 AND kind = 'session.output_checked'
         ORDER BY seq DESC",
    )
    .bind(run_id.as_str())
    .fetch_all(db.pool())
    .await?;
    let node_id = checked.iter().find_map(|raw| {
        let payload = serde_json::from_str::<EventPayload>(raw).ok();
        if let Some(EventPayload::Session(SessionEvent::OutputChecked { node_id, .. })) = payload {
            Some(node_id)
        } else {
            None
        }
    });
    let succeeded =
        || (details.nodes.iter().rev()).filter(|n| n.status == NodeRunStatus::Succeeded);
    let value = (node_id.as_ref())
        .and_then(|id| details.nodes.iter().find(|n| &n.node_id == id))
        .and_then(|n| step_value(kind, &n.outputs))
        .or_else(|| succeeded().find_map(|n| step_value(kind, &n.outputs)));
    Ok(value.as_ref().map_or(0, value_bytes))
}

/// The bytes of a returned value as it was handed on: a text's, a file's, the JSON of the rest.
fn value_bytes(value: &FlowValue) -> u64 {
    let len = match value {
        FlowValue::Text(text) => text.len(),
        FlowValue::Asset(file) => return file.size_bytes,
        FlowValue::Json(json) => serde_json::to_vec(json).map_or(0, |b| b.len()),
        FlowValue::Workspace(snapshot) => serde_json::to_vec(snapshot).map_or(0, |b| b.len()),
        FlowValue::Skip => 0,
    };
    u64::try_from(len).unwrap_or(u64::MAX)
}

/// Removes `target`, a file or a folder inside `<workspace>/.prometheon`, never through a link.
/// Refused: a path that does not resolve under that folder (or a folder that resolves outside
/// its workspace), the folder itself, a link, and anything in its worktrees, its asset store or
/// a Git folder. A path that is not there is removed already.
pub fn remove_inside(paths: &WorkspacePaths, target: &Path) -> Result<(), String> {
    let meta = match std::fs::symlink_metadata(target) {
        Ok(meta) => meta,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(format!("could not inspect {}: {err}", target.display())),
    };
    let refused = || format!("{} is not Prometheon's to remove", target.display());
    if meta.file_type().is_symlink() {
        return Err(refused());
    }
    let canon = |p: &Path| {
        std::fs::canonicalize(p).map_err(|err| format!("could not resolve {}: {err}", p.display()))
    };
    let (workspace, root, at) = (
        canon(&paths.workspace_root)?,
        canon(&paths.root)?,
        canon(target)?,
    );
    let below = at.strip_prefix(&root).map_err(|_| refused())?;
    let git = (below.components())
        .any(|c| matches!(c, Component::Normal(n) if n.eq_ignore_ascii_case(".git")));
    let kept = [&paths.worktrees, &paths.assets]
        .into_iter()
        .any(|p| canon(p).is_ok_and(|p| at.starts_with(p)));
    if !root.starts_with(&workspace) || below.as_os_str().is_empty() || git || kept {
        return Err(refused());
    }
    let gone = if meta.is_dir() {
        std::fs::remove_dir_all(&at)
    } else {
        std::fs::remove_file(&at)
    };
    gone.map_err(|err| format!("could not remove {}: {err}", at.display()))
}

/// The start of the first of the last [`SESSION_ITEMS_KEPT_ROUNDS`] rounds when `latest`
/// starts: the session's turn items older than it go. `None` while no round is that old.
#[must_use]
pub fn turn_items_cutoff(rounds: &[SessionRoundRecord], latest: u32) -> Option<i64> {
    let first_kept = latest.checked_sub(SESSION_ITEMS_KEPT_ROUNDS.saturating_sub(1))?;
    (first_kept > 1)
        .then(|| rounds.iter().find(|r| r.number.get() == first_kept))
        .flatten()
        .map(|r| r.started_at_utc_ms)
}

/// Drops the outputs, conversation and activity items of `turns` older than `before_ms`; their
/// tokens and agents (the usage) stay. `true` when anything went.
pub fn trim_turn_items(turns: &mut [SessionTurn], before_ms: i64) -> bool {
    let mut trimmed = false;
    for turn in turns {
        let count = |t: &SessionTurn| t.outputs.len() + t.conversation.len() + t.activity.len();
        let had = count(turn);
        turn.outputs.retain(|o| o.created_at_utc_ms >= before_ms);
        turn.conversation
            .retain(|c| c.timestamp_utc_ms >= before_ms);
        turn.activity.retain(|a| a.timestamp_utc_ms >= before_ms);
        trimmed |= count(turn) != had;
    }
    trimmed
}

#[cfg(test)]
mod tests {
    use flow_contracts::TokenUsage;
    use serde_json::json;

    use super::*;

    type Res = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn rounds_keep_200_when_the_setting_is_missing() {
        assert_eq!(kept_rounds(&AppSettings::default()).get(), 200);
        let two = AppSettings {
            kept_rounds: NonZeroU32::new(2),
            ..AppSettings::default()
        };
        assert_eq!(kept_rounds(&two).get(), 2);
    }

    /// Only what lies in `<workspace>/.prometheon`, out of its worktrees, its asset store and
    /// any Git folder, and never through a link, is removed.
    #[cfg(unix)]
    #[test]
    fn a_path_outside_the_prometheon_folder_is_refused() -> Res {
        let tmp = tempfile::TempDir::new()?;
        let paths = WorkspacePaths::of(tmp.path());
        let outside = tmp.path().join("outside");
        let mine = tmp.path().join("notes.txt");
        let worktree = paths.worktrees.join("runs/run_1/a/main.rs");
        let asset = paths.assets.join("ab/cd");
        let git = paths.root.join("trials/run_1/repo/.git/HEAD");
        let log = paths.runs.join("run_1/logs/a.log");
        for file in [&outside.join("f"), &mine, &worktree, &asset, &git, &log] {
            std::fs::create_dir_all(file.parent().ok_or("no parent")?)?;
            std::fs::write(file, "x")?;
        }
        std::os::unix::fs::symlink(&outside, paths.runs.join("link"))?;
        let cases = [
            (paths.runs.join("run_1"), true),
            (paths.runs.join("run_9"), true),
            (mine.clone(), false),
            (tmp.path().to_path_buf(), false),
            (paths.root.clone(), false),
            (paths.root.join("../notes.txt"), false),
            (paths.worktrees.join("runs"), false),
            (paths.assets.join("ab"), false),
            (paths.root.join("trials/run_1/repo/.git"), false),
            (paths.runs.join("link"), false),
            (paths.runs.join("link/f"), false),
        ];
        for (target, removed) in cases {
            let got = remove_inside(&paths, &target);
            assert_eq!(got.is_ok(), removed, "{} {got:?}", target.display());
        }
        assert!(!paths.runs.join("run_1").exists());
        for file in [&outside.join("f"), &mine, &worktree, &asset, &git] {
            assert!(file.exists(), "{}", file.display());
        }
        Ok(())
    }

    #[test]
    fn the_turn_items_of_the_last_20_rounds_stay() -> Res {
        let rounds: Vec<SessionRoundRecord> = (1..=25)
            .filter_map(NonZeroU32::new)
            .map(|number| SessionRoundRecord {
                number,
                started_at_utc_ms: i64::from(number.get()) * 100,
                ended_at_utc_ms: None,
                ending: None,
                reason: None,
                tokens: TokenUsage::default(),
                summary: None,
            })
            .collect();
        let cut = |latest| turn_items_cutoff(&rounds, latest);
        assert_eq!(
            (cut(1), cut(20), cut(21), cut(25)),
            (None, None, Some(200), Some(600))
        );
        let item = |t: i64| json!({"id": t.to_string(), "speaker": "a", "role": "brief", "text": "x", "timestamp_utc_ms": t});
        let output = json!({"id": "o", "label": "o", "kind": "Text", "summary": "", "created_at_utc_ms": 150});
        let mut turns: Vec<SessionTurn> = vec![serde_json::from_value(json!({
            "id": "trn_a", "session_id": "ses_a", "order_index": 0, "round": 21, "title": "a",
            "requires": "", "output_spec": {"requirement": "Optional", "description": ""},
            "human_gate": false, "status": "Done", "duration_ms": 0,
            "tokens": {"input_tokens": 7, "output_tokens": 3}, "agents": [],
            "outputs": [output], "conversation": [item(199)], "activity": [item(100), item(250)],
        }))?];
        assert!(trim_turn_items(&mut turns, 200));
        let turn = turns.first().ok_or("no turn")?;
        assert_eq!((turn.outputs.len(), turn.conversation.len()), (0, 0));
        assert_eq!(
            turn.activity
                .iter()
                .map(|a| a.timestamp_utc_ms)
                .collect::<Vec<_>>(),
            [250]
        );
        assert_eq!(
            (turn.tokens.input_tokens, turn.tokens.output_tokens),
            (7, 3)
        );
        assert!(!trim_turn_items(&mut turns, 200), "twice changes nothing");
        Ok(())
    }
}
