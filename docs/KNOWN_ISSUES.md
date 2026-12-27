# Known issues

Open bugs and documented limitations, kept by the independent quality check (FTR-QUALITY).
Sources: the epic audit `docs/plan/EPIC-AUDITS-006-015.md` (on `dev`, 2026-12-26), the Line B
reviews in `docs/plan/lane-b/reviews/`, and the QUALITY tasks. An entry leaves this file in the
commit that fixes it.

**Timing** says whether the issue, or the test that shows it, depends on machine load or on
the order in which concurrent work ends. Timing-sensitive tests never run in `make check`;
they run alone in `make check-timing`.

## Open bugs

| # | Subsystem | Issue | Rationale and source | Timing |
|---|---|---|---|---|
| 1 | Harness parsing (Antigravity) | A `step_update` of step type `tool` (ACTIVE, then DONE) yields no ToolCall, no ToolResult and no Unknown event. | Recorded stream `tests/fixtures/recordings/Antigravity/tool.expect.json`; ignored test `known_gaps_still_fail_against_the_spec` in `crates/flow-harnesses/tests/recorded_streams_replay.rs` fails until it is fixed (QUALITY-01). | no |
| 2 | Card review gates | A decision on a gate from an earlier round is applied to the current round. | Audit EPC-008 follow-ups. | no |
| 3 | Card review gates | `word_approval` reads a reply that starts "Ok, ..." as approval. | Audit EPC-008 follow-ups. | no |
| 4 | Cards and specs | Revising a spec deletes cards behind the session driver's back; a card returned before it started is kept only in memory and is lost on restart. | Audit EPC-008 follow-ups. | no |
| 5 | Cards and Git | Nothing stops two card codes from mapping to one branch. | Audit EPC-008 follow-ups. | no |
| 6 | Harness command line (Codex, OpenCode, Antigravity, Hermes) | Long prompts go on argv with no stdin path and no total length bound; they can pass Linux's 128 KB per-argument and Windows' 32 K command-line limits. | FILES review #9; audit EPC-008 and EPC-010 follow-ups. Only the pinned context part is cut (`context_files.rs`). | no |
| 7 | Nested flows | Any uncommitted change in a read-only folder refuses the child flow's work, even one made before the child ran. | Audit EPC-006 follow-ups (`subflow_driver.rs`). | no |
| 8 | Session export | UTF-16 text is zipped without redaction and git bundle bytes are not scanned. | Audit EPC-012 item 28. | no |
| 9 | Shareable report | Pictures are saved as `text/plain`, so a real session's report embeds none and shows an empty "What it looks like" heading. | Audit item 29; SUMMARY review. | no |
| 10 | Session Summary | "Files and lines changed" is always empty although change sets are on `dev`. | Audit item 32. | no |
| 11 | Activity calendar | A deleted session's deliveries still count in its day. | Audit EPC-012 (CALENDAR #1). | no |
| 12 | Session measures | Tokens, time and cost are measured at the finish event, before runs still going are cut or end, so a session ended by Finish, Stop or Cancel under-counts them. | PROJECTDASH review #5 (not re-verified). | yes |
| 13 | Live session view | Two WebSockets are opened per open session (`/api/sessions/{id}/ws` and `/ws/sessions/{id}`). | Audit EPC-012 (STATUS backlog, LIVE-06). | no |
| 14 | Preview | The browser opens right after the preview server spawns, with no wait for its port; a preview in use is stopped 30 minutes after its last Open. | B4-merge review #4 and #5 (not re-verified). | yes |
| 15 | Replay | `project_replay` silently skips a new `SessionEvent` variant instead of failing to compile. | TIMELINE review fix check. | no |
| 16 | Asset tools library | The Library creates tools as `local-mcp-<name>`, but the shipped Model and Sprite makers need `blender-mcp` and `aseprite-mcp`, so they stay off. | Audit item 36. | no |
| 17 | Command palette | "Nothing found yet." shows while Go to or Needs you rows match; Cmd/Ctrl-K opens over an open dialog. | Audit EPC-011 (SEARCH #10). | no |
| 18 | Coordinator chat tests | `a_plain_message_is_answered…` in `coordinator_chat_integration` is on the flaky list. | Audit EPC-011 follow-ups; needs a test run on `dev`. | yes |
| 26 | Diagnostics | `GET /api/diagnostics` answers 404 on `feature/EPC-019-QUALITY`: the route and the Diagnostics page come with `feature/EPC-019-INSTALL` (INSTALL-02/03). | Ignored test `diagnostics_report_names_each_prerequisite_and_its_fix` in `crates/flow-daemon/tests/acceptance_diagnostics_integration.rs` (QUALITY-02); un-ignore it once INSTALL is merged. | no |

## Documented limitations

| # | Subsystem | Limitation | Rationale and source | Timing |
|---|---|---|---|---|
| 19 | Test suite | Five timing tests are `#[ignore]`d and run only by `make check-timing`: `timing_log_burst_coalesces_into_few_frames`, `timing_cancellation_cleans_up_within_two_seconds`, `timing_sigkill_escalation_follows_the_grace_period_closely` (flow-harnesses `harness_e2e`), `timing_cancel_active_run_kills_grandchild_within_2s`, `timing_burst_logs_are_stored_compacted` (flow-daemon `daemon_integration`). | Their bounds depend on machine load, so they can fail on a loaded shared machine or CI runner (QUALITY-01). Run them on an idle machine. | yes |
| 20 | Desktop launcher | In the desktop app, `prometheon stop` cannot shut down the daemon embedded in the app process. | The embedded daemon runs inside the Tauri app process; open until INSTALL-04 lands. Quit the app instead. | no |
| 21 | Uninstall (Windows) | Uninstall cannot delete the running `prometheon` binary. | Windows does not let a running executable be deleted; delete the file by hand after it exits. | no |
| 22 | Acceptance coverage | No browser end-to-end tests. | EPC-019 ruling: coverage is the daemon integration tests plus the UI tests; no new dependency (Playwright) is added. The acceptance stories run as daemon tests (`acceptance_stories_integration`, `acceptance_diagnostics_integration`) over `tests/acceptance/fixtures/acceptance-flow.json` (QUALITY-02). | no |
| 23 | Reference benchmark | `scripts/benchmark-reference.mjs` runs only with `--authorized` and never in tests or CI. A run on a plan whose CLI reports no cost scores the cost check as failed (cost unknown). | It runs real CLIs and may cost money; a missing cost is never taken as zero. | no |
| 24 | Sub-agent tracing | Pi and Hermes do not report sub-agents, so none are shown for them. | Their streams carry no sub-agent lines (audit EPC-012). | no |
| 25 | CI (Linux) | The Linux job installs Tauri's system libraries with `apt-get` before `make check`. | `cargo clippy --workspace` builds `flow-tauri`, which links WebKitGTK. | no |
