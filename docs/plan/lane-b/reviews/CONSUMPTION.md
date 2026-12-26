# CONSUMPTION (EPC-013, Line B) — rulings given during the build (Line A, 2026-12-26)

Written before the Fable review so the reviewer checks against them.

- **Storage (HC8 strict):** no usage figure in `state.db`. The one state.db change is the
  known-projects list's removed mark (`workspaces.removed_at_utc_ms`, daemon step 2). Usage lives
  in each workspace store: nullable `usage_records.folder_id` and `trigger_id` plus an index, and
  `usage_kept`, in one workspace step, 63.
- **Removed projects:** `DELETE /api/projects/{id}` marks the entry removed instead of deleting it.
  Projects, pickers, Home, search, triggers and plugins see only live entries; the dashboard reads
  removed ones from their own store, read-only. If a removed project's folder is gone, its totals
  are gone and one quiet line says so (`StoreMissing`). "Forget for good"
  (`POST /api/projects/{id}/forget`) sits behind a confirmation and deletes the entry. Adding the
  same folder again clears the mark and keeps the id.
- **Unreadable live project:** never dropped without a word. `OmittedRunReason::StoreUnavailable`
  counts it, and the screen says its usage is not in the totals.
- **Folder attribution:** `folder_id` is the card worktree's folder; every other invocation is
  NULL and shown as "Shared work", never split or guessed. The screen says that per-folder totals
  cover card work only. Follow-up: carry the folder id from where run_manager makes a
  `<node>@<slug>` worktree.
- **Running counts** come from runs with status Running, not from usage records. `trigger_id`
  comes from the session's trigger attribution at write time.
- **Session delete:** the tree's finished non-demo usage is summed into `usage_kept` inside the
  same BEGIN IMMEDIATE transaction as the delete, and those records are deleted; demo records are
  only deleted. `remove_kept_usage_for_entity` was dropped (no restore path, so no caller).
  RETENTION's later soft delete must not call `keep_tree_usage`; only the purge does.
- **Size:** CONSUMPTION-03 was allowed up to 1100 non-test lines (one query path; user approved
  the gate run). Conditions: nothing speculative (no helper or option without a caller and a
  test), no second copy of a rule that `usage_db` or the engine already has.
- **Dashboard page:** replaces the older dashboard at `dashboard` (testid `page-dashboard`). The old
  session tree and active-run card are its "Sessions" section, Compare sessions is a secondary
  header action, the old stat tiles are gone. Home gets only the recent-usage row and "Open the
  dashboard".
- **Sub-agents (06B):** optional `SessionUsageReport.sub_agents`, summed with the one existing
  accounting rule (`reconcile_sub_agent_usage`), never by N requests from the UI. A CLI that
  doesn't report reads "not reported", never 0.
