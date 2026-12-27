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

## Fix check (2026-12-27)

**BLOCK (1).** Checked `fix/018-review` at `abc36e53` against `feature/EPC-018-RETENTION` (five
commits, 46 files). Every ruled item is built as ruled. The branch choice the fix built deletes
more than was ticked when a project has two Git folders (finding 1). Five smaller findings
follow; none of them blocks.

"(probe)" marks what was run: a daemon test file with four cases and a UI test file with two,
both deleted afterwards, and the fix's own `retention_recovery_integration` (5 passed). The rest
was read.

### Ruled items

- B1: fixed (probe). After a purge no row names the session, the sessions inside it or their
  runs. Usage day totals and `session_measures` stay; limit records stay with their links
  cleared. The rows of a second session in the same 43 tables were unchanged. A failure forced
  between the drop of the `session_gate_decisions` trigger and its return answered 500 and
  rolled back whole: both triggers and every row were still there, and the next purge worked
  (`sessions_db.rs:1484`, `:1572`).
- B2: fixed, except for finding 1. The preview and the purge name only the branches of the
  project's own sessions and runs (`retention.rs:280`). A name that is not on the preview's list
  answers 422 on `delete_branches` (`retention.rs:226`). The names are checked against that list
  again at the purge, so a foreign branch is never deleted. The choice is kept with the trash
  record and a restore clears it. The dialog and Recently Deleted pass and show it.
- B3: fixed. The project dialog says the project is forgotten and that its sessions and files
  stay in `<folder>/.prometheon`; "Goes from the app" lists only the project
  (`DeleteImpactDialog.tsx:43`, `:122`).
- B4: fixed. A flow the daemon does not have gets the `permanent` wording
  (`FlowsOverviewPage.tsx:757`); an open flow with unsaved edits says they are lost
  (`DeleteImpactDialog.tsx:112`).
- Fix 1: fixed, with the gap in finding 4. The three stores read with `include_archived=true`
  (`agentRosterStore.ts:265`, `projectStore.ts:302`, `FlowWorkbench.tsx:409`). The sidebar's
  Show archived works for projects and flows. Home, the Flows page, the Agents tab and the
  project picker of the new-session form hide archived items.
- Fix 2: fixed. An unended session answers 409 with a sentence (`retention.rs:358`) and the
  session screen shows it.
- Fix 3: fixed. `archived_at_utc_ms IS NULL` is in the SQL, before the limit
  (`sessions_db.rs:925`).
- Fix 4: fixed. The flip carries the project id (`ProjectWorkspaceView.tsx:278`).
- Earlier items: fixed. Show archived is on the sessions list (`ProjectSessionsTab.tsx:137`,
  `:248`) and the projects list (sidebar). A refused rename stays open with the daemon's
  sentence (`SessionWorkspace.tsx:633`). `kept_rounds` below 2 is refused in the UI
  (`SettingsGeneralPanel.tsx:190`) and the daemon (`settings.rs:317`); see finding 2.
- F1: fixed. One day of grace for blobs only the catalog names, in the plan and in the recheck
  inside the transaction (`retention_rules.rs:20`).
- F3: fixed (`definition_trash.rs:262`).
- F4: fixed (`DeleteImpactDialog.tsx:114`).
- F5: fixed. A project without saved settings answers 409 with a sentence (`retention.rs:339`);
  a failed removal shows its message in the dialog.
- F6: fixed. The preview carries `used_by_flows` (`retention.rs:136`) and the dialog says the
  delete is refused (`DeleteImpactDialog.tsx:166`).

Also asked: the new `workspaces.removed_delete_branches_json` column is safe on an existing
state.db (probe). It is added once, the removed project's row is intact, and a second start
changes nothing and keeps the stored value.

### New findings

1. **Blocking (probe).** A tick on one folder's branch deletes the branch of the same name in
   every folder. A session uses one branch name in all of a project's Git folders, so a project
   with two Git folders gets two rows with the same text in the dialog (the folder is only a
   tooltip). The dialog keys its boxes by folder and branch (`DeleteImpactDialog.tsx:38`) but
   the callers send names only (`SessionWorkspace.tsx:513`, `ProjectWorkspaceView.tsx:560`),
   `SoftDeleteRequest.delete_branches` holds names only (`flow-contracts/src/storage.rs:338`),
   and `delete_chosen` matches a name in every folder (`retention.rs:260-275`). Probe: two
   linked repositories, each with `prometheon/session-<hash>` and undelivered commits; the
   delete sent that name once; the purge deleted the branch in both. The unticked row's commits
   are gone, against "These branches stay unless you tick them." Fix: send and keep folder and
   branch together, or show one box per name that names every folder it deletes from. The two
   rows also share one `data-testid` (`DeleteImpactDialog.tsx:149`).

2. Non-blocking (probe). A settings file that already holds `kept_rounds: 1` (the app accepted
   1 until this fix) makes every later settings write answer 422 "Keep at least 2 rounds.", also
   a write of another field, because the merged file is checked (`settings.rs:317-323`; the
   set-aside at `:410` only catches values that do not parse). Compaction still keeps 1 round
   meanwhile (`round_compaction.rs:45`). Reading a stored 1 as 2 would close it.

3. Non-blocking (probe). The new state.db step is numbered 3 in its comment (`db.rs:1329`) but
   `DAEMON_SCHEMA_VERSION` is still 2 (`db.rs:155`), though its doc says to raise it with each
   numbered step. So `user_version` stays 2, no backup is made before the column is added, and
   the note at `db.rs:1350` still ends at step 2. The upgrade itself is safe.

4. Non-blocking. Archived agents are offered again where the feature branch hid them, because
   the roster now holds them and these pickers do not filter: "Add agent" in the new-session
   form (`NewSessionModal.tsx:1696`, fed by `FlowWorkbench.tsx:1517`), and the agent pickers at
   `OrchestratorSection.tsx:126`, `ProjectEnvironmentPanel.tsx:211` and `BuilderPage.tsx:411`.
   The base showed them there too, so this is "as the base did", but the ruling asks each
   picker to hide them. Settings > Projects lists archived projects with no mark
   (`ProjectsSection.tsx:84`). Home and the new-session project picker are clean.

5. Non-blocking. The branches ticked at a project's removal are deleted only by "Delete now" in
   Recently Deleted (`retention.rs:425`). Nothing purges a removed project by itself (accepted
   deviation 8), and the Dashboard's "Forget for good" forgets the project without reading the
   choice (`projects_routes.rs:926-937`). A store that cannot be opened at the purge also skips
   them. The branches stay in each case, so nothing is lost, but the dialog had said they go.

6. Non-blocking. `RetentionApiClient.purge` still sends `delete_branches` and its comment says
   the branches named are deleted (`retentionApiClient.ts:27`, `:92`;
   `RecentlyDeletedPanel.tsx:54`). The daemon ignores that body and uses the stored choice.

## Orchestrator ruling on the fix check (2026-12-27)
One last fix task, FIX-018-E, on fix/018-review. Take all six:
- **1, blocking:** a branch choice is the pair (folder, branch), from the preview's own list. It is stored and matched as that pair, and the purge deletes the branch only in that folder. The dialog keys the ticks by folder+branch. Wire: `delete_branches` items become `{ folder, branch }` objects, or a `folder\tbranch` form if an object breaks compatibility; keep it optional. Test: two Git folders with the same branch name; ticking one deletes only that one.
- **2:** a stored kept_rounds below 2 is read as 2. Writes that don't touch it never answer 422 because of the stored value.
- **3:** raise DAEMON_SCHEMA_VERSION for the new state.db step, and fix the numbering in its comment and test, as the existing steps do.
- **4:** archived agents are hidden in every picker, as the feature branch did: the four the check names, including "Add agent" in the new-session form.
- **5:** the 7-day purge of a removed project deletes its ticked branches too, not only "Delete now".
- **6:** the daemon's purge honours the body's `delete_branches` only for names stored at delete. Otherwise the client stops sending it. Choose one, and keep the comment true.

## Last fix (2026-12-27)
FIX-018-E a34d3cdd: branch choices are (folder, branch) pairs end to end (ChosenBranch), a stored kept_rounds of 1 reads as 2, DAEMON_SCHEMA_VERSION 3 for the app step, archived agents hidden in the four pickers, the 7-day purge (and Forget for good) deletes a removed project's ticked branches, the client purge sends no body. Fast gate exit 0 (vitest 2610). Accepted by the orchestrator: the blocking item has its two-folders test.

## User decision on B3 (2026-12-27)
A deleted project's records in `<folder>/.prometheon/` are **kept** when Prometheon purges it after its 7 days (Prometheon only forgets it). They are deleted only when the user asks for that in the UI (an explicit "also delete its records" choice, confirmed, listing what goes), or when the user removes the folder themselves. Task FIX-018-RECORDS adds the explicit choice.
