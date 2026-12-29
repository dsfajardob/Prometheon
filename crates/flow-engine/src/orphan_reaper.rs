//! Pure orphan-process sweep classification over [`TrackedProcessRecord`] and [`OsProcessIdentity`].

use std::collections::BTreeSet;

use flow_contracts::{
    OrphanSweepDecision, OsProcessIdentity, RunId, TrackedProcessRecord, TrackedProcessState,
};

/// Extracts the non-empty executable basename from a POSIX or Windows path.
#[must_use]
pub fn command_basename(raw: &str) -> Option<&str> {
    let trimmed = raw.trim().trim_end_matches(['/', '\\']);
    let base = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed).trim();
    (!base.is_empty() && base != "." && base != "..").then_some(base)
}

fn non_empty_trimmed(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

fn verify_identity(
    expected_pid: u32,
    record: &TrackedProcessRecord,
    live: &OsProcessIdentity,
) -> Result<u32, String> {
    if expected_pid <= 1 {
        return Err(format!("reserved pid {expected_pid} cannot be terminated"));
    }
    let recorded = record
        .os_identity
        .as_ref()
        .ok_or_else(|| "missing recorded OS process identity".to_owned())?;
    if recorded.pid != expected_pid || live.pid != expected_pid {
        return Err(format!(
            "pid mismatch: expected {expected_pid}, recorded {}, live {}",
            recorded.pid, live.pid
        ));
    }
    let rec_tok = non_empty_trimmed(recorded.start_token.as_deref())
        .ok_or_else(|| "missing recorded start_token".to_owned())?;
    let live_tok = non_empty_trimmed(live.start_token.as_deref())
        .ok_or_else(|| "missing live start_token".to_owned())?;
    if rec_tok != live_tok {
        return Err(format!(
            "start_token mismatch: recorded '{rec_tok}', live '{live_tok}'"
        ));
    }
    if let (Some(rec_ms), Some(live_ms)) = (recorded.started_at_utc_ms, live.started_at_utc_ms)
        && rec_ms != live_ms
    {
        return Err(format!(
            "started_at_utc_ms mismatch: recorded {rec_ms}, live {live_ms}"
        ));
    }
    let rec_cmd = recorded
        .executable
        .as_deref()
        .and_then(command_basename)
        .ok_or_else(|| "missing recorded command basename".to_owned())?;
    let live_cmd = live
        .executable
        .as_deref()
        .and_then(command_basename)
        .ok_or_else(|| "missing live command basename".to_owned())?;
    if rec_cmd != live_cmd {
        return Err(format!(
            "command basename mismatch: recorded '{rec_cmd}', live '{live_cmd}'"
        ));
    }
    let rec_pgid = recorded
        .pgid
        .ok_or_else(|| "missing recorded pgid".to_owned())?;
    let live_pgid = live.pgid.ok_or_else(|| "missing live pgid".to_owned())?;
    if record.pgid.is_some_and(|pgid| pgid != expected_pid)
        || rec_pgid != expected_pid
        || live_pgid != expected_pid
    {
        return Err(format!(
            "process-group leadership mismatch for pid {expected_pid}: recorded pgid {rec_pgid}, live pgid {live_pgid}"
        ));
    }
    Ok(live_pgid)
}

/// Pure classification of one [`TrackedProcessRecord`] against a freshly queried
/// [`OsProcessIdentity`] during a startup or periodic sweep.
#[must_use]
pub fn classify_tracked_process(
    record: &TrackedProcessRecord,
    live_identity: Option<&OsProcessIdentity>,
    current_daemon_pid: u32,
    active_run_ids: &BTreeSet<RunId>,
) -> OrphanSweepDecision {
    if !record.state.is_open() {
        return OrphanSweepDecision::RetireAlreadyExited;
    }
    if record.daemon_pid == current_daemon_pid
        && (record.state == TrackedProcessState::Launching
            || record
                .run_id
                .as_ref()
                .is_some_and(|id| active_run_ids.contains(id)))
    {
        return OrphanSweepDecision::KeepActive;
    }
    let (Some(expected_pid), Some(live)) = (record.pid, live_identity) else {
        return OrphanSweepDecision::RetireAlreadyExited;
    };
    let live_pgid = match verify_identity(expected_pid, record, live) {
        Ok(pgid) => pgid,
        Err(reason) => return OrphanSweepDecision::RetireIdentityMismatch { reason },
    };
    let reason = if record.daemon_pid == current_daemon_pid {
        "verified leftover process group without an active run".to_owned()
    } else {
        format!(
            "verified leftover process group from exited daemon {}",
            record.daemon_pid
        )
    };
    OrphanSweepDecision::TerminateOrphan {
        pid: expected_pid,
        pgid: Some(live_pgid),
        reason,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_identity() -> OsProcessIdentity {
        OsProcessIdentity {
            pid: 4242,
            pgid: Some(4242),
            start_token: Some("1797749625.000123".to_owned()),
            started_at_utc_ms: Some(1_797_749_625_000),
            executable: Some("/bin/sh".to_owned()),
        }
    }

    fn sample_record() -> TrackedProcessRecord {
        TrackedProcessRecord {
            id: "prc_test_01".to_owned(),
            daemon_pid: 1001,
            executable: "sh".to_owned(),
            state: TrackedProcessState::Running,
            pid: Some(4242),
            pgid: Some(4242),
            os_identity: Some(sample_identity()),
            working_dir: Some("/tmp/ws".to_owned()),
            run_id: Some(RunId::new("run_orphan")),
            session_id: None,
            turn_id: None,
            card_id: None,
            node_id: None,
            agent_id: None,
            harness_id: None,
            invocation_id: None,
            registered_at_utc_ms: 1_797_749_624_900,
            spawned_at_utc_ms: Some(1_797_749_625_000),
            finished_at_utc_ms: None,
            resolution_note: None,
        }
    }

    #[test]
    fn classify_tracked_process_terminates_only_on_full_identity_and_group_leader_match() {
        let active_runs = BTreeSet::from([RunId::new("run_live")]);

        #[derive(Debug)]
        enum Expected {
            KeepActive,
            RetireExited,
            Mismatch(&'static str),
            Terminate(u32, u32),
        }

        let cases = [
            (
                "exact match with normalized basename from crashed daemon",
                sample_record(),
                Some(OsProcessIdentity {
                    executable: Some("sh".to_owned()),
                    ..sample_identity()
                }),
                2002,
                Expected::Terminate(4242, 4242),
            ),
            (
                "exact match in current daemon after owning run ended",
                sample_record(),
                Some(sample_identity()),
                1001,
                Expected::Terminate(4242, 4242),
            ),
            (
                "active run in current daemon is kept active",
                TrackedProcessRecord {
                    run_id: Some(RunId::new("run_live")),
                    ..sample_record()
                },
                Some(sample_identity()),
                1001,
                Expected::KeepActive,
            ),
            (
                "mid-launch row in current daemon is kept active",
                TrackedProcessRecord {
                    state: TrackedProcessState::Launching,
                    pid: None,
                    pgid: None,
                    os_identity: None,
                    ..sample_record()
                },
                None,
                1001,
                Expected::KeepActive,
            ),
            (
                "unspawned row from crashed daemon retires as exited",
                TrackedProcessRecord {
                    state: TrackedProcessState::Launching,
                    pid: None,
                    pgid: None,
                    os_identity: None,
                    ..sample_record()
                },
                None,
                2002,
                Expected::RetireExited,
            ),
            (
                "missing live OS process retires as exited",
                sample_record(),
                None,
                2002,
                Expected::RetireExited,
            ),
            (
                "missing recorded os_identity skips with mismatch",
                TrackedProcessRecord {
                    os_identity: None,
                    ..sample_record()
                },
                Some(sample_identity()),
                2002,
                Expected::Mismatch("missing recorded OS process identity"),
            ),
            (
                "pid mismatch skips with mismatch",
                sample_record(),
                Some(OsProcessIdentity {
                    pid: 9999,
                    ..sample_identity()
                }),
                2002,
                Expected::Mismatch("pid mismatch"),
            ),
            (
                "start_token mismatch skips with mismatch",
                sample_record(),
                Some(OsProcessIdentity {
                    start_token: Some("1797749999.000000".to_owned()),
                    ..sample_identity()
                }),
                2002,
                Expected::Mismatch("start_token mismatch"),
            ),
            (
                "missing live start_token skips with mismatch",
                sample_record(),
                Some(OsProcessIdentity {
                    start_token: None,
                    ..sample_identity()
                }),
                2002,
                Expected::Mismatch("missing live start_token"),
            ),
            (
                "started_at_utc_ms mismatch skips with mismatch",
                sample_record(),
                Some(OsProcessIdentity {
                    started_at_utc_ms: Some(1_797_750_000_000),
                    ..sample_identity()
                }),
                2002,
                Expected::Mismatch("started_at_utc_ms mismatch"),
            ),
            (
                "command basename mismatch skips with mismatch",
                sample_record(),
                Some(OsProcessIdentity {
                    executable: Some("/usr/bin/python3".to_owned()),
                    ..sample_identity()
                }),
                2002,
                Expected::Mismatch("command basename mismatch"),
            ),
            (
                "missing live executable skips with mismatch",
                sample_record(),
                Some(OsProcessIdentity {
                    executable: None,
                    ..sample_identity()
                }),
                2002,
                Expected::Mismatch("missing live command basename"),
            ),
            (
                "live pgid mismatch skips with mismatch",
                sample_record(),
                Some(OsProcessIdentity {
                    pgid: Some(1001),
                    ..sample_identity()
                }),
                2002,
                Expected::Mismatch("process-group leadership mismatch"),
            ),
            (
                "matching pgid that is not group leader skips with mismatch",
                TrackedProcessRecord {
                    pgid: Some(1001),
                    os_identity: Some(OsProcessIdentity {
                        pgid: Some(1001),
                        ..sample_identity()
                    }),
                    ..sample_record()
                },
                Some(OsProcessIdentity {
                    pgid: Some(1001),
                    ..sample_identity()
                }),
                2002,
                Expected::Mismatch("process-group leadership mismatch"),
            ),
            (
                "missing pgid skips with mismatch",
                sample_record(),
                Some(OsProcessIdentity {
                    pgid: None,
                    ..sample_identity()
                }),
                2002,
                Expected::Mismatch("missing live pgid"),
            ),
        ];

        for (label, record, live, daemon_pid, expected) in cases {
            let decision =
                classify_tracked_process(&record, live.as_ref(), daemon_pid, &active_runs);
            match (expected, decision) {
                (Expected::KeepActive, OrphanSweepDecision::KeepActive)
                | (Expected::RetireExited, OrphanSweepDecision::RetireAlreadyExited) => {}
                (
                    Expected::Mismatch(needle),
                    OrphanSweepDecision::RetireIdentityMismatch { reason },
                ) => assert!(reason.contains(needle), "case '{label}': got '{reason}'"),
                (
                    Expected::Terminate(pid, pgid),
                    OrphanSweepDecision::TerminateOrphan {
                        pid: got_pid,
                        pgid: got_pgid,
                        reason,
                    },
                ) => {
                    assert_eq!((got_pid, got_pgid), (pid, Some(pgid)), "case '{label}'");
                    assert!(!reason.is_empty(), "case '{label}'");
                }
                (exp, got) => panic!("case '{label}': expected {exp:?}, got {got:?}"),
            }
        }
    }
}
