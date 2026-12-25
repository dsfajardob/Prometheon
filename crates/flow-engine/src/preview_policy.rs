//! Pure preview admission, cap enforcement, command-proposal acceptance, and idle-timeout rules
//! (FTR-PREVIEW). No I/O, no clock, and no process spawning.

use flow_contracts::{
    LinkedFolder, PreviewInstance, PreviewStatus, WORKSPACE_DIR_NAME, is_safe_relative_path,
};

pub const MAX_PREVIEWS_PER_WORKTREE: usize = 1;
pub const MAX_ACTIVE_PREVIEWS_TOTAL: usize = 3;
/// Idle duration (30 minutes) after which an active preview is eligible for shutdown.
pub const PREVIEW_IDLE_TIMEOUT_MS: i64 = 30 * 60 * 1000;

/// Returns `true` when `status` counts as an active preview (`Starting` or `Running`).
#[must_use]
pub const fn is_preview_active(status: PreviewStatus) -> bool {
    match status {
        PreviewStatus::Starting | PreviewStatus::Running => true,
        PreviewStatus::Stopped | PreviewStatus::Failed => false,
    }
}

/// Why starting a preview or accepting a proposed preview command was refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PreviewRefusal {
    #[error("preview worktree key must not be empty")]
    EmptyWorktreeKey,
    #[error("proposed preview command must be reviewed and accepted before starting")]
    ProposedCommandPending,
    #[error("preview command must be reviewed and accepted before starting")]
    CommandUnread,
    #[error("first-start host permissions warning must be acknowledged for command: {command}")]
    FirstStartWarningRequired { command: String },
    #[error("preview path is invalid or unsafe")]
    InvalidPreviewPath,
    #[error("worktree '{worktree_key}' already has active preview '{existing_preview_id}'")]
    WorktreeCapReached {
        existing_preview_id: String,
        worktree_key: String,
    },
    #[error("active preview limit reached ({active_count}/{max_total})")]
    TotalCapReached {
        active_count: usize,
        max_total: usize,
    },
}

/// Pure admission decision returned by [`validate_preview_start`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewStartDecision {
    Command {
        command: String,
        normalized_url_path: String,
        record_first_start_warning: bool,
    },
    StaticFiles {
        relative_path: Option<String>,
    },
}

/// Validates whether a preview may start for `folder` on `worktree_key`.
///
/// # Errors
/// Returns a [`PreviewRefusal`] explaining why the preview cannot start.
pub fn validate_preview_start(
    folder: &LinkedFolder,
    worktree_key: &str,
    active_previews: &[PreviewInstance],
    acknowledged_first_start_warning: bool,
) -> Result<PreviewStartDecision, PreviewRefusal> {
    let trimmed_key = worktree_key.trim();
    if trimmed_key.is_empty() {
        return Err(PreviewRefusal::EmptyWorktreeKey);
    }
    if non_empty_trimmed(folder.proposed_preview_command.as_deref()).is_some() {
        return Err(PreviewRefusal::ProposedCommandPending);
    }

    match non_empty_trimmed(folder.preview_command.as_deref()) {
        Some(cmd) => {
            if folder.preview_command_read_at_utc_ms.is_none() {
                return Err(PreviewRefusal::CommandUnread);
            }
            let normalized_url_path = normalize_command_url_path(folder.preview_path.as_deref())?;
            if folder.preview_first_start_warned_at_utc_ms.is_none()
                && !acknowledged_first_start_warning
            {
                return Err(PreviewRefusal::FirstStartWarningRequired {
                    command: cmd.to_owned(),
                });
            }
            check_active_preview_caps(trimmed_key, active_previews)?;
            Ok(PreviewStartDecision::Command {
                command: cmd.to_owned(),
                normalized_url_path,
                record_first_start_warning: folder.preview_first_start_warned_at_utc_ms.is_none(),
            })
        }
        None => {
            let relative_path = normalize_static_relative_path(folder.preview_path.as_deref())?;
            check_active_preview_caps(trimmed_key, active_previews)?;
            Ok(PreviewStartDecision::StaticFiles { relative_path })
        }
    }
}

/// Returns IDs of active previews idle for at least [`PREVIEW_IDLE_TIMEOUT_MS`] at `now_utc_ms`.
#[must_use]
pub fn expired_preview_ids(previews: &[PreviewInstance], now_utc_ms: i64) -> Vec<String> {
    previews
        .iter()
        .filter(|p| {
            is_preview_active(p.status)
                && now_utc_ms.saturating_sub(p.last_active_utc_ms) >= PREVIEW_IDLE_TIMEOUT_MS
        })
        .map(|p| p.id.clone())
        .collect()
}

/// Promotes `proposed_preview_command` to `preview_command`, marks it read at `now_utc_ms`, and
/// clears `preview_first_start_warned_at_utc_ms` if the command changed.
///
/// # Errors
/// Returns [`PreviewRefusal::CommandUnread`] when no non-empty proposed command is pending.
pub fn accept_proposed_preview_command(
    folder: &mut LinkedFolder,
    now_utc_ms: i64,
) -> Result<String, PreviewRefusal> {
    let Some(accepted) =
        non_empty_trimmed(folder.proposed_preview_command.as_deref()).map(str::to_owned)
    else {
        return Err(PreviewRefusal::CommandUnread);
    };

    let changed = folder.preview_command.as_deref().map(str::trim) != Some(accepted.as_str());
    folder.preview_command = Some(accepted.clone());
    folder.proposed_preview_command = None;
    folder.preview_command_read_at_utc_ms = Some(now_utc_ms);
    if changed {
        folder.preview_first_start_warned_at_utc_ms = None;
    }
    Ok(accepted)
}

/// Formats `http://127.0.0.1:{port}{path}`, ensuring `path` starts with `'/'`.
#[must_use]
pub fn build_loopback_preview_url(port: u16, normalized_url_path: &str) -> String {
    let trimmed = normalized_url_path.trim();
    if trimmed.is_empty() {
        format!("http://127.0.0.1:{port}/")
    } else if trimmed.starts_with('/') {
        format!("http://127.0.0.1:{port}{trimmed}")
    } else {
        format!("http://127.0.0.1:{port}/{trimmed}")
    }
}

fn non_empty_trimmed(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|value| !value.is_empty())
}

fn check_active_preview_caps(
    worktree_key: &str,
    active_previews: &[PreviewInstance],
) -> Result<(), PreviewRefusal> {
    let (mut active_count, mut worktree_count, mut first_id) = (0usize, 0usize, None);
    for p in active_previews
        .iter()
        .filter(|p| is_preview_active(p.status))
    {
        active_count += 1;
        if p.worktree_key == worktree_key {
            worktree_count += 1;
            first_id.get_or_insert(p.id.as_str());
        }
    }
    if worktree_count >= MAX_PREVIEWS_PER_WORKTREE
        && let Some(id) = first_id
    {
        return Err(PreviewRefusal::WorktreeCapReached {
            existing_preview_id: id.to_owned(),
            worktree_key: worktree_key.to_owned(),
        });
    }
    if active_count >= MAX_ACTIVE_PREVIEWS_TOTAL {
        return Err(PreviewRefusal::TotalCapReached {
            active_count,
            max_total: MAX_ACTIVE_PREVIEWS_TOTAL,
        });
    }
    Ok(())
}

fn normalize_command_url_path(raw: Option<&str>) -> Result<String, PreviewRefusal> {
    let Some(raw) = raw else {
        return Ok("/".to_owned());
    };
    if raw.chars().any(char::is_control) {
        return Err(PreviewRefusal::InvalidPreviewPath);
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok("/".to_owned());
    }
    let path_part = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    if trimmed.chars().any(char::is_whitespace)
        || trimmed.contains('\\')
        || trimmed.contains("://")
        || trimmed.starts_with("//")
        || path_part.split('/').any(|seg| seg == "..")
    {
        return Err(PreviewRefusal::InvalidPreviewPath);
    }
    Ok(if trimmed.starts_with('/') {
        trimmed.to_owned()
    } else {
        format!("/{trimmed}")
    })
}

fn normalize_static_relative_path(raw: Option<&str>) -> Result<Option<String>, PreviewRefusal> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    if raw.chars().any(char::is_control) {
        return Err(PreviewRefusal::InvalidPreviewPath);
    }
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix('/').unwrap_or(trimmed);
    if stripped.is_empty() {
        return Ok(None);
    }
    let has_forbidden = stripped.split(['/', '\\']).any(|seg| {
        seg.eq_ignore_ascii_case(".git") || seg.eq_ignore_ascii_case(WORKSPACE_DIR_NAME)
    });
    if stripped != stripped.trim() || !is_safe_relative_path(stripped) || has_forbidden {
        return Err(PreviewRefusal::InvalidPreviewPath);
    }
    Ok(Some(stripped.to_owned()))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use flow_contracts::{FolderAccessMode, PreviewMode};

    use super::*;

    fn folder(cmd: Option<&str>, read: Option<i64>, warned: Option<i64>) -> LinkedFolder {
        LinkedFolder {
            id: "fld_1".to_owned(),
            path: PathBuf::from("/workspace/app"),
            label: "app".to_owned(),
            is_primary_output: true,
            access: FolderAccessMode::ReadWrite,
            is_writable_on_disk: true,
            git_branch: Some("main".to_owned()),
            description: String::new(),
            default_target_branch: None,
            check_command: None,
            junit_report_path: None,
            preview_command: cmd.map(str::to_owned),
            preview_path: None,
            proposed_preview_command: None,
            preview_command_read_at_utc_ms: read,
            preview_first_start_warned_at_utc_ms: warned,
            hooks_enabled: None,
            allow_submodule_commits: None,
            ignored_files_to_copy: None,
            is_git_repo: Some(true),
            link_status: None,
            asset_rules: None,
        }
    }

    fn preview(id: &str, key: &str, status: PreviewStatus, last_active: i64) -> PreviewInstance {
        PreviewInstance {
            id: id.to_owned(),
            folder_id: "fld_1".to_owned(),
            session_id: None,
            card_id: None,
            worktree_key: key.to_owned(),
            url: "http://127.0.0.1:4173/".to_owned(),
            port: Some(4173),
            mode: PreviewMode::Command,
            started_at_utc_ms: 1_000,
            last_active_utc_ms: last_active,
            status,
            exit_code: None,
            error: None,
        }
    }

    #[test]
    fn refuses_empty_worktree_unread_command_and_pending_proposal() {
        let mut f = folder(Some("vite --port $PORT"), None, None);
        assert_eq!(
            validate_preview_start(&f, "  ", &[], true),
            Err(PreviewRefusal::EmptyWorktreeKey)
        );
        assert_eq!(
            validate_preview_start(&f, "wt-1", &[], true),
            Err(PreviewRefusal::CommandUnread)
        );

        f.preview_command_read_at_utc_ms = Some(100);
        f.preview_first_start_warned_at_utc_ms = Some(200);
        f.proposed_preview_command = Some("npm run dev".to_owned());
        assert_eq!(
            validate_preview_start(&f, "wt-1", &[], true),
            Err(PreviewRefusal::ProposedCommandPending)
        );

        let mut static_f = folder(None, None, None);
        static_f.proposed_preview_command = Some("npm run dev".to_owned());
        assert_eq!(
            validate_preview_start(&static_f, "wt-1", &[], true),
            Err(PreviewRefusal::ProposedCommandPending)
        );
    }

    #[test]
    fn accept_proposed_preview_command_promotes_and_resets_warning_on_change() {
        let mut f = folder(None, None, None);
        assert_eq!(
            accept_proposed_preview_command(&mut f, 500),
            Err(PreviewRefusal::CommandUnread)
        );
        f.proposed_preview_command = Some("  ".to_owned());
        assert_eq!(
            accept_proposed_preview_command(&mut f, 500),
            Err(PreviewRefusal::CommandUnread)
        );

        let mut f = folder(Some("npm run dev"), Some(100), Some(200));
        f.proposed_preview_command = Some("  npm run dev  ".to_owned());
        assert_eq!(
            accept_proposed_preview_command(&mut f, 300),
            Ok("npm run dev".to_owned())
        );
        assert_eq!(f.proposed_preview_command, None);
        assert_eq!(f.preview_command_read_at_utc_ms, Some(300));
        assert_eq!(f.preview_first_start_warned_at_utc_ms, Some(200));

        f.proposed_preview_command = Some("vite --port $PORT".to_owned());
        assert_eq!(
            accept_proposed_preview_command(&mut f, 400),
            Ok("vite --port $PORT".to_owned())
        );
        assert_eq!(f.preview_command.as_deref(), Some("vite --port $PORT"));
        assert_eq!(f.proposed_preview_command, None);
        assert_eq!(f.preview_command_read_at_utc_ms, Some(400));
        assert_eq!(f.preview_first_start_warned_at_utc_ms, None);
    }

    #[test]
    fn first_start_warning_required_acknowledged_and_already_warned() {
        let mut f = folder(Some("  vite --port $PORT  "), Some(100), None);
        assert_eq!(
            validate_preview_start(&f, "wt-1", &[], false),
            Err(PreviewRefusal::FirstStartWarningRequired {
                command: "vite --port $PORT".to_owned(),
            })
        );
        assert_eq!(
            validate_preview_start(&f, "wt-1", &[], true),
            Ok(PreviewStartDecision::Command {
                command: "vite --port $PORT".to_owned(),
                normalized_url_path: "/".to_owned(),
                record_first_start_warning: true,
            })
        );
        f.preview_first_start_warned_at_utc_ms = Some(200);
        for ack in [false, true] {
            assert_eq!(
                validate_preview_start(&f, "wt-1", &[], ack),
                Ok(PreviewStartDecision::Command {
                    command: "vite --port $PORT".to_owned(),
                    normalized_url_path: "/".to_owned(),
                    record_first_start_warning: false,
                })
            );
        }
    }

    #[test]
    fn enforces_per_worktree_and_total_caps_ignoring_inactive_previews() {
        let f = folder(Some("npm run dev"), Some(100), Some(200));
        let inactive = [
            preview("p1", "wt-1", PreviewStatus::Stopped, 10),
            preview("p2", "wt-1", PreviewStatus::Failed, 20),
            preview("p3", "wt-2", PreviewStatus::Stopped, 30),
            preview("p4", "wt-3", PreviewStatus::Failed, 40),
        ];
        assert!(validate_preview_start(&f, "wt-1", &inactive, false).is_ok());

        let three = [
            preview("p1", "wt-1", PreviewStatus::Running, 10),
            preview("p2", "wt-2", PreviewStatus::Starting, 20),
            preview("p3", "wt-3", PreviewStatus::Running, 30),
        ];
        assert_eq!(
            validate_preview_start(&f, " wt-2 ", &three, false),
            Err(PreviewRefusal::WorktreeCapReached {
                existing_preview_id: "p2".to_owned(),
                worktree_key: "wt-2".to_owned(),
            })
        );
        for target in [&f, &folder(None, None, None)] {
            assert_eq!(
                validate_preview_start(target, "wt-4", &three, false),
                Err(PreviewRefusal::TotalCapReached {
                    active_count: 3,
                    max_total: MAX_ACTIVE_PREVIEWS_TOTAL,
                })
            );
        }
    }

    #[test]
    fn validates_command_urls_static_paths_and_loopback_builder() {
        let mut cmd = folder(Some("npm run dev"), Some(100), Some(200));
        for (raw, expected) in [
            (None, "/"),
            (Some(""), "/"),
            (Some("   "), "/"),
            (Some("/"), "/"),
            (Some("dashboard"), "/dashboard"),
            (Some("/app?x=1"), "/app?x=1"),
            (Some("/docs/v1..2"), "/docs/v1..2"),
        ] {
            cmd.preview_path = raw.map(str::to_owned);
            assert_eq!(
                validate_preview_start(&cmd, "wt-1", &[], false),
                Ok(PreviewStartDecision::Command {
                    command: "npm run dev".to_owned(),
                    normalized_url_path: expected.to_owned(),
                    record_first_start_warning: false,
                }),
                "{raw:?}"
            );
        }
        for bad in [
            "//evil.com",
            "///evil.com",
            "http://evil.com",
            "/\\evil.com",
            "../secret",
            "/a/../b",
            "/a/..?q=1",
            "/foo bar",
            "/foo\nbar",
            "/foo\0",
        ] {
            cmd.preview_path = Some(bad.to_owned());
            assert_eq!(
                validate_preview_start(&cmd, "wt-1", &[], false),
                Err(PreviewRefusal::InvalidPreviewPath),
                "{bad:?}"
            );
        }

        let mut static_f = folder(None, None, None);
        for (raw, expected) in [
            (None, None),
            (Some(""), None),
            (Some("   "), None),
            (Some("/"), None),
            (Some("/index.html"), Some("index.html")),
            (Some("dist/index.html"), Some("dist/index.html")),
        ] {
            static_f.preview_path = raw.map(str::to_owned);
            assert_eq!(
                validate_preview_start(&static_f, "wt-1", &[], false),
                Ok(PreviewStartDecision::StaticFiles {
                    relative_path: expected.map(str::to_owned),
                }),
                "{raw:?}"
            );
        }
        for bad in [
            "//evil.com",
            "../secret",
            "/../secret",
            ".git/config",
            "sub/.GIT/HEAD",
            ".prometheon/store.db",
            "index.html\0",
            "index.html\n",
        ] {
            static_f.preview_path = Some(bad.to_owned());
            assert_eq!(
                validate_preview_start(&static_f, "wt-1", &[], false),
                Err(PreviewRefusal::InvalidPreviewPath),
                "{bad:?}"
            );
        }

        for (path, expected) in [
            ("", "http://127.0.0.1:4173/"),
            ("/", "http://127.0.0.1:4173/"),
            ("dashboard", "http://127.0.0.1:4173/dashboard"),
            ("/app?x=1", "http://127.0.0.1:4173/app?x=1"),
        ] {
            assert_eq!(build_loopback_preview_url(4173, path), expected);
        }
    }

    #[test]
    fn idle_expiry_boundary_is_exact_30_minutes_for_active_previews_only() {
        let now = 5_000_000;
        let previews = [
            preview(
                "keep_1ms_under",
                "wt-1",
                PreviewStatus::Running,
                now - 1_799_999,
            ),
            preview(
                "expire_exact",
                "wt-2",
                PreviewStatus::Running,
                now - 1_800_000,
            ),
            preview(
                "expire_starting",
                "wt-3",
                PreviewStatus::Starting,
                now - 2_500_000,
            ),
            preview("keep_future", "wt-4", PreviewStatus::Running, now + 10_000),
            preview(
                "ignore_stopped",
                "wt-5",
                PreviewStatus::Stopped,
                now - 3_000_000,
            ),
            preview(
                "ignore_failed",
                "wt-6",
                PreviewStatus::Failed,
                now - 3_000_000,
            ),
        ];
        assert_eq!(PREVIEW_IDLE_TIMEOUT_MS, 1_800_000);
        assert_eq!(
            expired_preview_ids(&previews, now),
            vec!["expire_exact".to_owned(), "expire_starting".to_owned()]
        );
    }
}
