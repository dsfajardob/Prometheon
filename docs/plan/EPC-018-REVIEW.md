# EPC-018 RETENTION review: BLOCK (4)

Reviewed `git diff review/base-018 HEAD` at 864737f9 in `.worktrees/REVIEW-018`. Probes: one Rust
test file (5 tests) and one vitest file (3 tests), both run singly and deleted afterwards; the
vitest file was run again after the module cache was cleared, with the same results. "(probe)"
marks what a run confirmed; the rest is from reading.

## Blocking

1. `crates/flow-daemon/src/sessions_db.rs:1425` (`delete_session`, called by `purge_session` at
   `sessions_routes.rs:2831` and by `purge_expired` at `retention.rs:383`): a purge deletes the
   session rows and a few child tables, but leaves the tree's `invocations`, `events` and
   `prompt_parts` rows (and the other run-keyed tables). The dialog counts exactly those rows as
   "N runs" under "Goes from the app" (`retention.rs:173`, `sessions_db.rs:1049`) and says "gone
   for good". After a purge the invocation's text was still readable in `store.db`, `events` held
   2 rows and `prompt_parts` 1 for the purged session, and `POST /api/storage/gc` removed 0 blobs:
   the blob only those rows name stays for ever, so "Clean up unused files" frees nothing for a
   purged session. This widens the fix-round item on `prompt_parts`: the purge must delete every
   row keyed by the tree's sessions and their runs (invocations, events, prompt parts, run and
   iteration records), keeping only what is kept on purpose (`usage_records` day totals,
   `session_measures`). (probe)

2. `crates/flow-daemon/src/retention.rs:204-205` with `:187` and `:331-332`: for a project, the
   preview and the purge take every branch under `prometheon/` in every Git folder of the
   project, not the branches of that project's own sessions and runs. With two projects in one
   repository (project B's root a folder inside project A's repository; the daemon accepts it),
   B's delete preview listed the branch of A's live session under "Work not delivered", and
   `DELETE /api/retention/purge/project/<B>?delete_branches=true` deleted it with its 1
   undelivered commit while A's session was still `Paused`. `prometheon/run-*` result branches
   of other projects go the same way, and none of them is ever checked out, so nothing skips
   them. The UI does not send the flag today (see Rulings 9), so today the loss is reachable
   through the API only and the dialog only shows the wrong branches; fix-round ruling 1 makes it
   reachable from the dialog. Ruling 1 must also limit the names to branches of the project's own
   sessions and runs, in the preview and at purge. (probe)

3. `packages/canvas/src/settings/DeleteImpactDialog.tsx:91` and `:99`, and
   `packages/canvas/src/settings/RecentlyDeletedPanel.tsx:92`: for a project the dialog says
   "After that it is gone for good", lists its sessions, runs, cards, agents and "assets kept by
   the app" under "Goes from the app", and the purge dialog says "It cannot be restored
   afterwards". Nothing of it is removed: a project purge only forgets the mark
   (`retention.rs:334-335`), and `<folder>/.prometheon/` keeps the store and the blobs. After
   delete and purge, adding the same folder again answered 201 and the purged project's session
   was back whole (`GET /api/sessions/<id>` 200, same title and status). The person is told that
   prompts, outputs and assets are gone while they stay on disk. Either say the truth for a
   project ("Prometheon forgets this project; its sessions and files stay in
   `<folder>/.prometheon` and come back when the folder is added again") or remove the records
   at purge: an orchestrator decision; the wording is the small fix. (probe)

4. `packages/canvas/src/flows/FlowsOverviewPage.tsx:764` with `DeleteImpactDialog.tsx:91`: a
   flow the daemon never had (made in this window, not saved yet) gets the dialog with no client
   and the text "It waits 7 days in Recently Deleted, where you can restore it." It does not: the
   daemon refuses the delete, the flow is dropped from the window at once and no Undo is offered
   (`packages/canvas/src/FlowWorkbench.tsx:800-820`). The dialog already has the `permanent`
   wording for project agents; a flow that is not `inDaemon` needs the same. The same dialog on
   the open flow with unsaved edits does not say that the edits are lost (only the saved copy
   goes to Recently Deleted). (probe)

## Take with the fix round

1. `crates/flow-daemon/src/projects_routes.rs:2136`, `crates/flow-daemon/src/routes.rs:845`,
   `crates/flow-daemon/src/projects_routes.rs:392`: archived agents, flows and projects now leave
   `GET /api/agents`, `/api/flows` and `/api/projects` unless asked, but the UI reads those lists
   once for everything, not only for pickers. `GET /api/agents` no longer held an archived agent
   while `GET /api/agents/<id>` still answered 200 (probe); the roster
   (`packages/domain/src/agentRosterStore.ts:264`) feeds `describeNodeAgent`
   (`packages/contracts/src/projectsAgents.ts:126-138`), so a flow's node
   (`packages/nodes/src/agentNodePlugin.tsx:332`) and its inspector
   (`packages/inspectors/src/NodeInspectorDrawer.tsx:294`) show "Unknown agent <id>" and lose
   the output kind for an agent that exists and still runs (the binder reads agents
   unfiltered); session views are less exposed, they name agents from the session's own turns
   first. `savedFlows`
   (`packages/canvas/src/FlowWorkbench.tsx:409`, `:676`, `:1067`) loses archived flows the same
   way: a step that runs an archived flow is skipped in launch readiness
   (`packages/canvas/src/session/StudioLaunchReadiness.tsx:98`), and the sidebar's own
   "Show archived" (`packages/canvas/src/AppSidebar.tsx:426`, `:849`), which worked for flows in
   the base, never appears because nothing listed is archived any more. Fix with ruling 2: the
   shared stores read with `include_archived=true` and each list or picker hides archived items
   itself, as the base did.

2. `crates/flow-daemon/src/retention.rs:267` and `crates/flow-daemon/src/sessions_db.rs:1000`:
   archive has no status check. A `Paused` session was archived (204) and left
   `GET /api/sessions` (`sessions_routes.rs:1832`), the list behind Running now and the session
   lists, while it had not ended; a running or waiting one goes the same way and keeps running
   unseen. Needs you still names it (`attention_routes.rs:366` does not filter archived), so its
   gates are not lost. Refuse to archive a session that has not ended, or keep such a session in
   the live lists. (probe)

3. `crates/flow-daemon/src/sessions_routes.rs:246-250`: the paged list drops archived sessions
   after the page was read with its limit, so a page that held an archived session comes back
   short and without `next_cursor`. With 3 live sessions and the newest one archived,
   `GET /api/sessions?limit=2` answered 2 items and `next_cursor: null`: the third live session
   is never reached. No screen pages through sessions yet (`listSessionsPage` has no caller).
   Filter in the SQL before the limit. (probe)

4. `packages/canvas/src/workspace/ProjectWorkspaceView.tsx:271-274`: `archivedFlip` is not tied
   to the project, and the view has no `key` in `packages/canvas/src/pages/WorkspacePages.tsx:413`.
   After archiving project Alpha, the next project shown (Beta, never archived) had the
   "Archived" badge and "Unarchive" in its menu. Tie the flip to the project id, as
   `SessionWorkspace.tsx:501` does for sessions. (probe)

## Follow-ups

1. `crates/flow-daemon/src/retention_gc.rs:94-106`: the 5-minute grace counts from the blob's
   write. A picture uploaded with `POST /api/assets` has only an `assets` row, which is not a
   reference; if its text (specification, comment, answer, avatar) is saved more than 5 minutes
   later and a sweep runs in between (daily, or "Clean up unused files"), the blob is gone and
   the text keeps a dead `cas:` line or the avatar save answers 422. A longer grace for blobs
   that only the catalog names (a day) closes it.

2. `crates/flow-daemon/src/retention_gc.rs:139-168` against `crates/flow-git-cas/src/cas.rs:216`
   and its callers: a dedupe hit that touches the blob between the sweep's last check and its
   delete loses a blob whose reference is recorded right after; it needs one lock shared by the
   sweep and the store's writes. The whole reference scan also runs inside `BEGIN IMMEDIATE`
   (live runs wait on a large store), and a `delete_blob` error in the loop rolls back the
   `assets` deletes of blobs already removed from disk.

3. `crates/flow-daemon/src/retention.rs:101`: Recently Deleted hides an item from the moment it
   expires, but the purge runs once a day, so for up to 24 hours it is neither listed nor gone,
   while the older deleted-items drawer still lists it. `sweep_expired_trash` uses `>` where
   `is_soft_delete_expired` uses `>=`.

4. `crates/flow-daemon/src/sessions_routes.rs:2780-2838`: a delete cancels a session that has
   not ended, and a restore brings it back cancelled; the dialog does not say the session stops.
   A purge leaves the session's run folders and logs under `.prometheon/` and any card checkout
   with uncommitted changes, which no screen lists afterwards.

5. `crates/flow-daemon/src/retention.rs:258`: archiving a project that has no `workspace_project`
   row answers 404. `packages/canvas/src/workspace/ProjectWorkspaceView.tsx:554`: when the
   removal fails the dialog closes without a message.

6. `crates/flow-daemon/src/retention.rs:107-155`: the delete preview of a flow does not name the
   flows that run it, so the dialog promises Recently Deleted and the daemon then refuses the
   delete with 409 `flow_in_use_by_flow`; the preview could say so before the person confirms.

## Rulings

1. Scope. `review/base-018` already holds RETENTION-01..03 (48cf915a, 84c58d33, b0003b9d came
   in through epic 016's branch), so the diff is RETENTION-04..07 and the merge resolution. I
   read 01..03 at HEAD as part of the feature and found nothing in them.

2. Merge resolution: passes. `FlowWorkbench.tsx` keeps both clients, `SessionWorkspace.tsx`
   keeps `promptPartsClient` and `pictureHost`, `contracts/src/plugins.ts` keeps `loadPromptParts`
   and `overlay`, `WorkspacePages.tsx` takes dev's reworked dashboard and applies 016's
   `<main>` to `<div>` change to it. No conflict markers at HEAD. The one-main rule holds: only
   `FlowWorkbench.tsx:1401` has `<main>`.

3. Schema step 65: passes. It runs after SEEN's step 64, only adds three columns, each behind a
   column-exists check, so a second run is a no-op; the version goes 64 to 65; `state.db` is not
   changed. The tests that pin the version were moved to 65.

4. GETs: pass. `recently-deleted`, projects, agents, flows, sessions and search only read; the
   read-only test now covers `recently-deleted`; the preview and the cleanup are POST.

5. 016 review item 24: passes. An agent's `avatar_cas_hash` and `cas:` lines in specifications,
   comments, answers, chat, session text and art direction are text columns of the workspace
   store and count as references; the existing GC test covers an avatar and a comment. A global
   agent cannot name a CAS avatar (422). No column of the store is a BLOB, so no reference hides
   from the scan.

6. Workspace storage (AGENTS.md 3.4): passes. Session marks and the project's archive mark are
   in the workspace store; the removed-project mark and the definition trash are app-level in
   `FLOW_DATA_DIR`; the sweep only touches stores that are open and of known, not removed,
   workspaces, and never a store that still needs its upgrade.

7. Secrets: no new surface. A rename goes through the existing writes and their scan; archive
   writes app state only.

8. Accepted deviations checked and left as they are: an expired removed project stays as an
   entry; the preview is a POST; project agents are deleted for good and the dialog says so;
   blobs named only from files are not scanned. The 7-day window means a flow or global agent
   deleted 8 to 30 days ago is purged at the first start after the upgrade; no text at HEAD
   still promises 30 days.

9. Fix-round items, confirmed or corrected. (1) Branch choices: confirmed, the ticks are dropped
   (`SessionWorkspace.tsx:1088` and `ProjectWorkspaceView.tsx:554` ignore them,
   `RecentlyDeletedPanel.tsx:53` never sends `delete_branches`); corrected by Blocking 2 (limit
   to the project's own branches). (2) Show archived on projects and sessions: confirmed, an
   archived session is reachable only through search and no screen lists an archived project;
   corrected by fix-round 1 (the lists must be read whole) and 2. (3) Session rename: confirmed,
   `SessionWorkspace.tsx:620-631` closes the editor and drops the daemon's answer. (4)
   `kept_rounds`: confirmed, the UI (`SettingsGeneralPanel.tsx:249`, "1 or more") and the daemon
   (`settings.rs:283`) both accept 1. (5) `prompt_parts`: confirmed and widened by Blocking 1.

10. Non-code part of the diff (`scripts/orchestration/gate.sh` minus 76 lines, `RULES.md`, the
    plan ticks): the branch never touched these files; `dev` is ahead. A merge keeps dev's.

11. DESIGN.md: passes. The new dialog, panel and rename field use tokens only and no
    `transition-all`; the dialog is three short sections. The native checkbox matches the rest
    of the app (`@prometheon/ui` has no checkbox); the `danger` button variant exists.

## Orchestrator ruling (2026-12-27)
Everything below goes to the fix round on `fix/018-review` (from feature/EPC-018-RETENTION), split in two: daemon (FIX-018-D) and UI (FIX-018-U).
- B1: a purge deletes every row keyed by the tree's sessions and their runs (invocations, events, prompt_parts, run and iteration records, and the other run-keyed tables). It keeps only what is kept on purpose: usage_records day totals and session_measures. Test: after a purge, no row names the session or its runs, and the GC then removes the blob only those rows named.
- B2: preview and purge name only the branches of the project's own sessions and runs (the branch names recorded on them), never every `prometheon/` branch of the repository. With that, fix-round item 1 is built: soft delete takes `delete_branches: [names]` (only names from the preview's list), stored with the trash record. The purge deletes only those, and the dialog and Recently Deleted pass them.
- B3: for now the project dialog tells the truth: Prometheon forgets the project, and its sessions and files stay in `<folder>/.prometheon` and come back if the folder is added again. "Goes from the app" for a project lists only what really goes. Whether a project purge should also remove the records is a product decision put to the user. If it's "remove", it follows as its own task.
- B4: a flow not in the daemon gets the `permanent` wording. On an open flow with unsaved edits, the dialog says the edits are lost.
- Fix 1: the shared stores (agent roster, savedFlows, projects) read with `include_archived=true`, and each list or picker hides archived items itself, as the base did. The sidebar's Show archived works again.
- Fix 2: archiving a session that hasn't ended answers 409 with a plain sentence, and the UI shows it.
- Fix 3: archived sessions are filtered in SQL before the limit.
- Fix 4: archivedFlip is tied to the project id.
- Earlier items: Show archived on the projects and sessions lists (with Fix 1); the session rename shows the daemon's refusal; kept_rounds minimum 2 in the UI and the daemon.
- Follow-ups taken now: F1 (one day of grace for blobs only the catalog names), F3 (`>=` in sweep_expired_trash), F4 (the dialog says an unfinished session stops), F5 (404 for an archive without a workspace_project row becomes a plain refusal; a failed removal shows its message), F6 (the flow preview names the flows that run it, and the dialog says the delete will be refused).
- Left for Line C: F2 (one lock shared by the sweep and the store's writes; scan outside BEGIN IMMEDIATE; a delete_blob error not rolling back earlier deletes).

## Full gate (2026-12-27, 864737f9)
All green: tsc, oxlint, design tokens, definitions, rustfmt, specta, workspace clippy, workspace cargo test, and vitest 2599/2599 (rerun after clearing a stale vitest cache). The fix round gets a fast gate per half, then a fix check.
