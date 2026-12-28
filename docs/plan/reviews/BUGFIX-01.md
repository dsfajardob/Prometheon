# BUGFIX-01 review (reviewer, Fable, 2026-12-27) — PASS

`GET /api/invocations/<id>/prompt-parts` answered 404 while a run was live. Reviewed `dev...task/BUGFIX-01` (30abc2f4, one commit, 5 files, +185/-56).

Nothing blocks the merge. Two small findings are worth a few lines each (1 and 2); the other three are notes.

## What I read and ran

I read the whole diff with the code around each change at the tip, against `AGENTS.md` §3 (stores) and the six checks asked for.

Run with `target/wt-BUGFIX-01`:

- `prompt_parts_integration` in the task worktree: 2 passed.
- The same test file against the sources from before the fix (a scratch copy of the branch with `event_store.rs`, `invocation_runner.rs` and `invocations_routes.rs` as they are on `dev`). `a_live_invocation_answers_its_prompt_parts_and_never_404` fails at its first read while the CLI is held: `404 … invocation 'inv_live' not found`, 200 wanted. The older test still passes.
- Four probes against the branch's sources. "Probe" below marks a reviewer's test in the scratch copy; none is kept.
- Three related suites in the task worktree, all passing: `fallback_cut_run_integration` (6), `limit_holds_integration` (5) and `get_readonly_integration` (3).
- A trial merge of `dev` into the tip (`git merge-tree`): clean. `dev` has not touched the five files since the branch point.

Not run: clippy, the whole `cargo test`, the TypeScript build and the UI suite (the gate does those). The branch changes no UI file, so I read the UI path and its existing test instead of running it.

Not checked: the commit message also says the second reported bug (terminal output in red) comes from the capture kit and needs no change. That claim is outside this diff.

The scratch builds left their outputs in `target/wt-BUGFIX-01` under their own unit hashes; the scratch copy itself is gone. The worktree's tests ran last, and I confirmed that `debug/flow-daemon` is the branch's build.

## The six checks

### 1. The start write cannot race the end write or a read, and it writes under the folder lock

- Both writes are awaited in the same future, one after the other (`invocation_runner.rs:956`, `:1230`). Invocation ids are made per call (`agent_executor.rs:1594`, `consultations.rs:301`, `coordinator_runner.rs:1088`, `coordinator_tools.rs:928`), so no two `run` calls share one.
- `record_prompt_parts` is one transaction whose first statement is the `DELETE` (`prompt_parts_db.rs:77-110`). It takes the write lock at once, waits for another writer up to the 5 s busy timeout (`db.rs:42`), and a reader on the other connection sees the rows from before it or after it, never between. A failed write only logs (`invocation_runner.rs:2097`).
- Probe: 30 runs in groups of 6, half of them in a session, while three readers asked the three routes without pause. The invocation route gave 32 answers with all 5 parts and 23 answers of 404 (asked before the run started), no partial set and no `recorded: false`. The run route never listed an invocation with fewer than 5 parts. The summary's total was always one run's total times the runs it counted. Each invocation ended with exactly 5 rows.
- The older test still pins that the two writes do not add up: 20 rows for 4 runs (`prompt_parts_integration.rs:505`).
- The folder lock: the write goes through the store `run` was handed, the one its events go to. That store was opened for writing and holds the folder lock for as long as it is open (`workspace_stores.rs:880-937`). The change opens no store. The route reads through `lookup` (`workspace_stores.rs:616`), which hands out the cached store (`:838`). For a workspace with a live run that is the writable one, so `is_running` reads the list the runner fills.

### 2. A run that fails before it begins, and a quota or rollback break

- The start write comes before the first event and only logs when it fails, so it cannot fail a run. Probe: with every insert into `prompt_parts` refused by a trigger, a run in a session and a run outside one both ended with no error.
- Held at start (`Moves::held_at_start`, `invocation_runner.rs:1924`). Probe: with the CLI held for quota the run ends as `RateLimit`, "nothing was started", with 5 part rows, one invocation row, nothing left in the running list, and the route answers 200. These are the rows the end write already kept for such a run before the fix.
- A quota cut, a move to a fallback and a wait for the CLI (`invocation_runner.rs:997-1102`) touch no prompt part, and `fallback_cut_run_integration` and `limit_holds_integration` pass on the branch. `cut_back` (`:1944`) keeps a patch and resets the folder; it writes nothing to `prompt_parts`. While the run waits or moves, the route answers the parts counted for the model it started on. The end write replaces them for the model it ended on (`:1230`, after `switch_to` changed the plan).
- A loop's rollback is Git only. The one place that deletes a run's rows is the session purge, and it already takes `prompt_parts` by session, run and invocation (`sessions_db.rs:1548`, `:1568`, `:1626`).
- A stop cancels by token and the engine waits for its tasks (`coordinator.rs:749-758`), so a cancelled run still reaches the end write. Only a daemon that dies leaves start rows behind (note 3).

### 3. The GET stays free of side effects

The route adds one read of a map under a mutex (`event_store.rs:1011-1015`) to its two `SELECT`s. It writes nothing, starts nothing and opens no store for writing. `get_readonly_integration`, which lists this route (`:1451`), passes on the branch.

### 4. `is_running` across daemon restarts

The list is memory only. A stored `invocation_started` adds to it (`event_store.rs:953-978`); the end of the stream, `invocation_finished` and the drop guard in `run` take away from it (`invocation_runner.rs:933-950`). A new process starts with an empty list, so it can never call a left-behind run live.

Probe: two held runs in a session, one with its parts deleted, both dropped where they stood, then the daemon started again on the same data folder.

| After the restart | Parts kept | Parts not kept |
|---|---|---|
| `GET /api/invocations/<id>/prompt-parts` | 200, `recorded: true`, 5 parts | 404 |
| `GET /api/invocations/<id>` | 404 | 404 |
| `GET /api/sessions/<id>/invocations/running` | `[]` | `[]` |

No answer claims a run that is gone. Note 3 says what I make of the first two rows.

### 5. The test fails before the fix

Yes, as run above. The test drives the real router and store. It holds the fake CLI with a `Notify`, which keeps a permit, so no wake-up is lost. Its last assertion proves the end write, because the rows were deleted in between (`prompt_parts_integration.rs:569-580`).

### 6. The UI handles `recorded: false`

No UI change was needed. `PromptPartsBreakdown` shows "No prompt parts are recorded for this run yet." for `recorded: false`, for an answer with no parts and for a read that failed (`PromptSourcesPanel.tsx:176-184`, tested at `promptPartsPanel.test.tsx:105-110`). `usePromptParts` reads again when the run's state changes (`PromptSourcesPanel.tsx:218-229`, called with the live state at `InvocationInspectorDrawer.tsx:218` and the node's status at `NodeInspectorDrawer.tsx:491`), so the end count replaces the live one. The client accepts the answer without `tokenizer` (`wireHelpers.ts:86-92`).

## Findings

None blocks. Take 1 and 2 with the next change to these files, or now if a fix round opens for another reason.

1. **`recorded: false` for a live run holds only inside a session** (`invocations_routes.rs:84`, `event_store.rs:953-978`).
   - **Why:** only a stored session `invocation_started` puts an invocation in the running list, and the runner emits it only when the plan has a session (`invocation_runner.rs:963-988`). A flow node outside a session has none (`agent_executor.rs:1616`).
   - **Failing case (probe):** a run with no session whose start write fails. While its CLI runs the route answers `404 invocation 'inv_nosess' not found`. The same run in a session answers `200 recorded: false`.
   - **What it breaks:** little today. The engine's node events for flow nodes carry no invocation id (`coordinator.rs:983`), so as far as I traced the UI has no id to ask with while such a run is live. It is the route's comment and `docs/api-reference.md:1292` that promise more than the code does.
   - **Fix:** say "a live invocation of a session" in both places. Making the list hold runs without a session is a bigger change (its entries carry a session, `event_store.rs:342`) and nothing needs it today.

2. **The route looks for the invocation row before it reads the running list** (`invocations_routes.rs:80-84`).
   - **Failing case:** a live invocation with no parts kept ends between the two reads. Its row is written and it leaves the list (`invocation_runner.rs:2134-2163`) after the `SELECT` found no row and before `is_running` is read. The route answers 404 for an invocation the store knows.
   - **What it breaks:** one wrong 404, only when the start write failed. The inspector reads again when the run's state changes, so it corrects itself.
   - **Fix:** read `is_running` before the `SELECT`. An invocation that was live at the first read then answers `recorded: false`, and one that had ended has its row.

## Notes (no change asked)

3. **Part rows can now exist without an invocation row.** Before the fix both were written at the end. A daemon that dies mid-run now leaves the start rows. The probe in check 4 shows the result: the prompt-parts route answers them, `GET /api/invocations/<id>` is 404, and the summary counts the run (`invocations: 1`). That is defensible, because the prompt was sent. The session purge removes them with the rest. With its parts not kept, the left-behind run is 404 on both routes although two stored events name it (`invocation_started`, `node_state_changed`); the two routes agree, so I would leave it.
4. **A consult is named before its run starts.** `ConsultAsked` carries `consult_invocation_id` (`consultations.rs:306-317`) and `run` starts at `:426`, after a store read and a `mkdir`. A request in that gap answers 404. No person is that fast, but the comment at `invocation_runner.rs:954` ("before anything names the invocation") is not exact.
5. **The end write comes after `invocation_finished`** (`persist` at `invocation_runner.rs:1220`, the write at `:1230`). A client that reads on that event can get the start rows a moment before the end rows replace them. They differ only when the run moved to another model, and no tokenizer is registered today. This was already so before the fix, when that read got `recorded: false`. `NodeStateChanged` for the end comes after the write (`:1245`).

Also: the wire field's comment still says `recorded` is "False for a run from before prompt parts were counted" (`crates/flow-contracts/src/prompt_parts.rs:88`). That file is the orchestrator's.
