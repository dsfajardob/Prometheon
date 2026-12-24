//! The coach's reviews and their proposals (FTR-COACH), kept in the lab's own file
//! ([`LabStore`], tables `reviews` and `proposals`, created by the first write): each record is
//! the contract's JSON under its id, its first column what it rests on (`ses:<session id>` or
//! `exp:<experiment id>`). One write path per record kind: a review is kept when it starts and is
//! finished once, together with all of its proposals in one transaction; a proposal is settled only
//! from the status its caller read, so of two clicks one wins. Each review write first marks as
//! failed the reviews a stopped daemon left running (every running one not in `live`, the reviews
//! this daemon runs), as a workspace store's write open fails the runs a stopped daemon left; a
//! read opens the file read-only, takes no lock and creates nothing. Record text is bound, never
//! formatted into SQL, a log line or an error: an error names the record's id, and it is stored
//! with every key-shaped value replaced by `[secret removed]` (as the lab's other records are).
//! Nothing here emits an event: each write answers what its caller logs.

use std::collections::HashSet;

use flow_contracts::{
    LabProposalId, LabReview, LabReviewId, LabReviewSource, LabReviewStatus, Proposal,
    ProposalStatus, now_utc_ms,
};
use flow_engine::mask_secrets;
use serde::{Serialize, de::DeserializeOwned};
use sqlx::{Connection, SqliteConnection};

use super::{routes::safe_id, store::LabStore};
use crate::error::{DaemonError, Spec002ApiError};

type ApiResult<T> = Result<T, Spec002ApiError>;

/// The `detail` of a review that a stopped daemon or turning off the plugin left running.
pub const LEFT_RUNNING: &str =
    "This review did not finish: the daemon stopped, or the plugin was turned off, while it ran.";

/// A record's JSON as it is stored: key-shaped values masked (the mark keeps the JSON valid).
fn stored_json(record: &impl Serialize) -> serde_json::Result<String> {
    Ok(mask_secrets(&serde_json::to_string(record)?).into_owned())
}

/// What a record rests on, as its first column.
fn source_key(source: &LabReviewSource) -> ApiResult<String> {
    let (field, kind, id) = match source {
        LabReviewSource::Session { session_id } => ("session_id", "ses", session_id.as_str()),
        LabReviewSource::Experiment { experiment_id } => {
            ("experiment_id", "exp", experiment_id.as_str())
        }
    };
    safe_id(&format!("source.{field}"), id)?;
    Ok(format!("{kind}:{id}"))
}

/// The records of `table` resting on `source` (all without it), or the one keyed `id`. A row
/// that does not decode is refused by its id, never by its content.
async fn read<T: DeserializeOwned>(
    store: &LabStore,
    table: &str,
    (source, id): (Option<&LabReviewSource>, Option<&str>),
) -> ApiResult<Vec<T>> {
    let at = source.map(source_key).transpose()?;
    let rows = store.list_all(table).await?.into_iter();
    rows.filter(|(on, k, _)| {
        at.as_ref().is_none_or(|at| at == on) && id.is_none_or(|id| id == k.as_str())
    })
    .map(|(_, k, json)| {
        serde_json::from_str(&json).map_err(|_| {
            Spec002ApiError::internal(format!("The lab's record '{k}' could not be read"))
        })
    })
    .collect()
}

/// The reviews resting on `source`, or every one of the workspace (the inbox); newest first.
pub async fn reviews(
    store: &LabStore,
    source: Option<&LabReviewSource>,
) -> ApiResult<Vec<LabReview>> {
    let mut all: Vec<LabReview> = read(store, "reviews", (source, None)).await?;
    all.sort_by_key(|r| std::cmp::Reverse((r.requested_at_utc_ms, r.review_id.clone())));
    Ok(all)
}

/// The proposals resting on `source`, or every one of the workspace; newest first.
pub async fn proposals(
    store: &LabStore,
    source: Option<&LabReviewSource>,
) -> ApiResult<Vec<Proposal>> {
    let mut all: Vec<Proposal> = read(store, "proposals", (source, None)).await?;
    all.sort_by_key(|p| std::cmp::Reverse((p.created_at_utc_ms, p.proposal_id.clone())));
    Ok(all)
}

/// One proposal by its id; `None` when it is not kept.
pub async fn proposal(store: &LabStore, id: &LabProposalId) -> ApiResult<Option<Proposal>> {
    safe_id("proposal_id", id.as_str())?;
    let found = read(store, "proposals", (None, Some(id.as_str()))).await?;
    Ok(found.into_iter().next())
}

/// Marks every running review but `own` and those in `live` as failed: the daemon that ran it
/// stopped.
async fn fail_left_running(
    conn: &mut SqliteConnection,
    (live, own): (&HashSet<LabReviewId>, &LabReviewId),
) -> Result<(), DaemonError> {
    let keep: HashSet<_> = live.iter().chain([own]).collect();
    sqlx::query(
        "UPDATE reviews SET json = json_set(json, '$.status', 'failed', '$.detail', ?1, \
         '$.finished_at_utc_ms', ?2) WHERE k NOT IN (SELECT value FROM json_each(?3)) \
         AND CASE WHEN json_valid(json) THEN json_extract(json, '$.status') END = 'running'",
    )
    .bind(LEFT_RUNNING)
    .bind(now_utc_ms())
    .bind(serde_json::to_string(&keep)?)
    .execute(conn)
    .await?;
    Ok(())
}

/// Keeps a review that starts: `running`, or `failed` when its run could not start. `live`: every
/// review this daemon runs in this workspace now. Refused when its id is already kept for the
/// same source. A review that never ran marks no other one: the daemon that keeps it may not be
/// the one that holds the folder.
pub async fn save_review(
    store: &LabStore,
    review: &LabReview,
    live: &HashSet<LabReviewId>,
) -> ApiResult<LabReview> {
    let id = &review.review_id;
    safe_id("review_id", id.as_str())?;
    let key = source_key(&review.source)?;
    let write = async {
        let mut conn = store.write().await?;
        let mut tx = conn.begin().await?;
        if review.status == LabReviewStatus::Running {
            fail_left_running(&mut tx, (live, id)).await?;
        }
        sqlx::query("INSERT INTO reviews (experiment_id, k, json) VALUES (?1, ?2, ?3)")
            .bind(key)
            .bind(id.as_str())
            .bind(stored_json(review)?)
            .execute(&mut *tx)
            .await?;
        Ok::<_, DaemonError>(tx.commit().await?)
    };
    write.await?;
    Ok(review.clone())
}

/// Finishes a running review with its outcome (`review`, its proposal count set here) and keeps
/// its pending proposals, all in one transaction: either all of it lands or none. 409 when the
/// review finished already. A review that another write marked as left by a stopped daemon is
/// still finished here: only the daemon that runs a review ever finishes it, so the mark was
/// wrong, and its result is kept.
pub async fn finish_review(
    store: &LabStore,
    review: &LabReview,
    proposals: &[Proposal],
    live: &HashSet<LabReviewId>,
) -> ApiResult<LabReview> {
    let id = &review.review_id;
    safe_id("review_id", id.as_str())?;
    let key = source_key(&review.source)?;
    let foreign = |p: &Proposal| &p.review_id != id || p.status != ProposalStatus::Pending;
    if review.status == LabReviewStatus::Running || proposals.iter().any(foreign) {
        let msg = format!("Review '{id}' finishes with an outcome and its own pending proposals");
        return Err(Spec002ApiError::internal(msg));
    }
    for p in proposals {
        safe_id("proposal_id", p.proposal_id.as_str())?;
    }
    let mut done = review.clone();
    done.proposals = u32::try_from(proposals.len()).unwrap_or(u32::MAX);
    let write = async {
        let mut conn = store.write().await?;
        let mut tx = conn.begin().await?;
        fail_left_running(&mut tx, (live, id)).await?;
        let updated = sqlx::query(
            "UPDATE reviews SET json = ?1 WHERE experiment_id = ?2 AND k = ?3 \
             AND (json_extract(json, '$.status') = 'running' \
             OR (json_extract(json, '$.status') = 'failed' \
             AND json_extract(json, '$.detail') = ?4))",
        )
        .bind(stored_json(&done)?)
        .bind(&key)
        .bind(id.as_str())
        .bind(LEFT_RUNNING)
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() == 0 {
            return Ok(false);
        }
        for p in proposals {
            sqlx::query("INSERT INTO proposals (experiment_id, k, json) VALUES (?1, ?2, ?3)")
                .bind(&key)
                .bind(p.proposal_id.as_str())
                .bind(stored_json(p)?)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok::<_, DaemonError>(true)
    };
    if !write.await? {
        let msg = format!("Review '{id}' is not running");
        return Err(Spec002ApiError::conflict(msg, Vec::new()));
    }
    Ok(done)
}

/// Settles a proposal (accepted, accepted after an edit, refused or undone) only while it still
/// has the status `from` its caller read: `None` when another write settled it first.
pub async fn settle_proposal(
    store: &LabStore,
    settled: &Proposal,
    from: ProposalStatus,
) -> ApiResult<Option<Proposal>> {
    let id = &settled.proposal_id;
    safe_id("proposal_id", id.as_str())?;
    if settled.status == ProposalStatus::Pending {
        let msg = format!("Proposal '{id}' is settled to accepted, refused or undone");
        return Err(Spec002ApiError::internal(msg));
    }
    let write = async {
        let mut conn = store.write().await?;
        let sql = "UPDATE proposals SET json = ?1 WHERE k = ?2 \
                   AND json_extract(json, '$.status') = ?3";
        let done = sqlx::query(sql)
            .bind(stored_json(settled)?)
            .bind(id.as_str())
            .bind(serde_json::to_value(from)?.as_str().map(str::to_owned))
            .execute(&mut conn)
            .await?;
        Ok::<_, DaemonError>(done.rows_affected() == 1)
    };
    Ok(write.await?.then(|| settled.clone()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::path::Path;

    use flow_contracts::{PluginId, WorkspacePaths};
    use serde_json::json;

    use super::*;

    fn lab(root: &Path) -> LabStore {
        LabStore::of(root, &PluginId::new("prompt-lab")).unwrap()
    }

    fn review(id: &str) -> LabReview {
        serde_json::from_value(
            json!({"review_id": id, "agent_id": "agt_c", "status": "running",
            "source": {"kind": "session", "session_id": "ses_1"}, "proposals": 0,
            "requested_at_utc_ms": 1}),
        )
        .unwrap()
    }

    fn done(id: &str) -> LabReview {
        let mut r = review(id);
        (r.status, r.finished_at_utc_ms) = (LabReviewStatus::Succeeded, Some(9));
        r
    }

    fn pending(id: &str, at: i64) -> Proposal {
        serde_json::from_value(json!({"proposal_id": id, "review_id": "rev_1",
            "target": {"kind": "agent_effort", "agent_id": "agt_1"}, "proposed": "high",
            "diff": "+high", "reason": "Two loops ran out.", "author_agent_id": "agt_c",
            "evidence": {"kind": "session", "session_id": "ses_1", "run_ids": []},
            "status": "pending", "created_at_utc_ms": at}))
        .unwrap()
    }

    fn ses() -> LabReviewSource {
        LabReviewSource::Session {
            session_id: "ses_1".into(),
        }
    }

    /// Every file below `dir` with its bytes.
    fn tree(dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                tree(&path, out);
            } else {
                out.push((path.display().to_string(), std::fs::read(&path).unwrap()));
            }
        }
        out.sort();
    }

    #[tokio::test]
    async fn a_review_and_its_proposals_survive_a_restart() {
        let tmp = tempfile::TempDir::new().unwrap();
        let none = HashSet::new();
        save_review(&lab(tmp.path()), &review("rev_1"), &none)
            .await
            .unwrap();
        // One transaction: a proposal that fails to land leaves the review running, with none.
        let twice = [pending("p_1", 2), pending("p_1", 2)];
        let store = lab(tmp.path());
        assert!(
            finish_review(&store, &done("rev_1"), &twice, &none)
                .await
                .is_err()
        );
        assert_eq!(reviews(&store, None).await.unwrap(), [review("rev_1")]);
        assert!(proposals(&store, None).await.unwrap().is_empty());
        let both = [pending("p_1", 2), pending("p_2", 3)];
        let finished = finish_review(&store, &done("rev_1"), &both, &none).await;
        assert_eq!(finished.unwrap().proposals, 2);
        let again = finish_review(&store, &done("rev_1"), &[], &none).await;
        assert_eq!(again.map_err(|e| e.0.status), Err(409));
        drop(store);
        let store = lab(tmp.path());
        let mut kept = done("rev_1");
        kept.proposals = 2;
        assert_eq!(reviews(&store, Some(&ses())).await.unwrap(), [kept]);
        let newest_first = [pending("p_2", 3), pending("p_1", 2)];
        assert_eq!(proposals(&store, Some(&ses())).await.unwrap(), newest_first);
        let one = proposal(&store, &LabProposalId::new("p_1")).await.unwrap();
        assert_eq!(one, Some(pending("p_1", 2)));
        let other = LabReviewSource::Experiment {
            experiment_id: "lab_1".into(),
        };
        assert!(reviews(&store, Some(&other)).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_read_creates_nothing() {
        let tmp = tempfile::TempDir::new().unwrap();
        let store = lab(tmp.path());
        let id = LabProposalId::new("p_1");
        for older in [false, true] {
            if older {
                // A file from before the two tables.
                let dir = WorkspacePaths::of(tmp.path());
                let file = dir.plugin_data_dir("prompt-lab").unwrap().join("lab.db");
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                let opts = sqlx::sqlite::SqliteConnectOptions::new().filename(&file);
                let mut conn = sqlx::ConnectOptions::connect(&opts.create_if_missing(true))
                    .await
                    .unwrap();
                sqlx::raw_sql("CREATE TABLE experiments (experiment_id TEXT, k TEXT, json TEXT)")
                    .execute(&mut conn)
                    .await
                    .unwrap();
                conn.close().await.unwrap();
            }
            let mut before = Vec::new();
            tree(tmp.path(), &mut before);
            assert!(reviews(&store, None).await.unwrap().is_empty());
            assert!(proposals(&store, Some(&ses())).await.unwrap().is_empty());
            assert_eq!(proposal(&store, &id).await.unwrap(), None);
            let mut after = Vec::new();
            tree(tmp.path(), &mut after);
            assert_eq!((older, before), (older, after));
        }
    }

    #[tokio::test]
    async fn of_two_clicks_one_wins() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (store, none) = (lab(tmp.path()), HashSet::new());
        save_review(&store, &review("rev_1"), &none).await.unwrap();
        let one = [pending("p_1", 2)];
        finish_review(&store, &done("rev_1"), &one, &none)
            .await
            .unwrap();
        let (mut accepted, mut refused) = (pending("p_1", 2), pending("p_1", 2));
        (accepted.status, refused.status) = (ProposalStatus::Accepted, ProposalStatus::Refused);
        let (other, from) = (lab(tmp.path()), ProposalStatus::Pending);
        let (a, b) = tokio::join!(
            settle_proposal(&store, &accepted, from),
            settle_proposal(&other, &refused, from)
        );
        let won: Vec<_> = [a.unwrap(), b.unwrap()].into_iter().flatten().collect();
        assert_eq!(won.len(), 1);
        let id = LabProposalId::new("p_1");
        assert_eq!(proposal(&store, &id).await.unwrap().as_ref(), won.first());
    }

    #[tokio::test]
    async fn a_review_left_running_by_a_stopped_daemon_fails_on_the_next_write() {
        let tmp = tempfile::TempDir::new().unwrap();
        let none = HashSet::new();
        save_review(&lab(tmp.path()), &review("rev_1"), &none)
            .await
            .unwrap();
        // After a restart a read leaves it running; the next write fails it, and a later one
        // leaves `rev_0`, which this daemon runs, as it is.
        let store = lab(tmp.path());
        let all = reviews(&store, None).await.unwrap();
        assert_eq!(
            all.first().map(|r| r.status),
            Some(LabReviewStatus::Running)
        );
        save_review(&store, &review("rev_0"), &none).await.unwrap();
        let live = HashSet::from([LabReviewId::new("rev_0")]);
        save_review(&store, &review("rev_2"), &live).await.unwrap();
        let all = reviews(&store, None).await.unwrap();
        let seen: Vec<_> = (all.iter())
            .map(|r| (r.review_id.as_str(), r.status, r.detail.as_deref()))
            .collect();
        let running = LabReviewStatus::Running;
        let failed = (LabReviewStatus::Failed, Some(LEFT_RUNNING));
        assert_eq!(
            seen,
            [
                ("rev_2", running, None),
                ("rev_1", failed.0, failed.1),
                ("rev_0", running, None)
            ]
        );
        assert!(
            all.iter()
                .all(|r| (r.status == running) != r.finished_at_utc_ms.is_some())
        );
        // A review that never ran marks nothing: `rev_0` and `rev_2` stay running.
        let mut unstarted = review("rev_3");
        (unstarted.status, unstarted.finished_at_utc_ms) = (LabReviewStatus::Failed, Some(5));
        save_review(&store, &unstarted, &none).await.unwrap();
        let all = reviews(&store, None).await.unwrap();
        let still: Vec<_> = (all.iter().filter(|r| r.status == running))
            .map(|r| r.review_id.as_str())
            .collect();
        assert_eq!(still, ["rev_2", "rev_0"]);
        // The mark was wrong when the review's own daemon finishes it: its result is kept.
        let one = [pending("p_1", 2)];
        let kept = finish_review(&store, &done("rev_1"), &one, &live).await;
        assert_eq!(kept.unwrap().status, LabReviewStatus::Succeeded);
        assert_eq!(proposals(&store, None).await.unwrap(), one);
        // A review that finished is not finished twice.
        assert!(
            finish_review(&store, &done("rev_1"), &[], &live)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_corrupt_row_is_refused_by_its_id_not_its_content() {
        let tmp = tempfile::TempDir::new().unwrap();
        let store = lab(tmp.path());
        let mut conn = store.write().await.unwrap();
        sqlx::query(
            "INSERT INTO reviews (experiment_id, k, json) VALUES ('ses:ses_1', 'rev_9', ?1)",
        )
        .bind(r#"{"review_id": "rev_9", "detail": "private words"#)
        .execute(&mut conn)
        .await
        .unwrap();
        drop(conn);
        let err = reviews(&store, None).await.unwrap_err().0.detail;
        assert!(err.contains("rev_9") && !err.contains("private"), "{err}");
    }
}
