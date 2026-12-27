# Closing coverage audit: EPC-006, 008, 010, 011, 012, 015 (on `dev`, 2026-12-26)

Read-only audit. Every plan row of the six epics is ticked on `dev`. The gaps below are rows handed between epics with no task, acceptance that was narrowed with no ruling, or questions left open. Counts are built / discarded / partial / missing: 006 54/7/3/3 · 008 59/4/6/0 · 010 34/5/4/4 · 011 35/9/5/4 · 012 48/4/4/8 · 015 36/4/5/6. Items that two epics share are listed once, under every epic that names them. Spot-checked in code by the coordinator: picture mime `text/plain` (tool_service.rs:1602), `PROMETHEON_ATTEMPT` never set by the host, `set_review_comment_answer` called only from a test (sessions_db.rs:2630), and tool ids `local-mcp-<name>` (LibraryPage.tsx:107) against `blender-mcp`.

## Summary: partial and missing only

Size: S, M or L. **D** means it needs a product decision from the user.

| # | Epic | Item | State | Size | D? |
|---|---|---|---|---|---|
| 1 | 006, 010 | A retried run does not replace its own Brain write: the host never sets `PROMETHEON_ATTEMPT` or passes the run key; a round's writes are not grouped in the Turn view | partial | S | no |
| 2 | 006 | Turn page does not show each node's inputs and output against its contract (deferred to a row that does not exist) | missing | S-M | no |
| 3 | 006 | Round selector on the session turn line (`?round=`) (deferred to a backlog row that does not exist) | missing | S-M | no |
| 4 | 006 | Talk lines from agents inside a flow step to the parent's agents (validation refuses them) | missing | L | **D** |
| 5 | 006 | Break rules on a card flow and the editor rules for software steps (M11-08) never ruled | partial | S | **D** |
| 6 | 006 | The daemon's shareable report leaves out the sessions inside (TREE-06 b) | partial | S | **D** |
| 7 | 008 | Full-page diff has no URL of its own (DIFF-05) | partial | S | no |
| 8 | 008 | The developer cannot answer each inline comment: no agent channel calls `set_review_comment_answer` | partial | M | no |
| 9 | 008, 015 | Product screenshots during Integration: the prompt never asks for them and nothing captures them automatically | partial / missing | S (prompt) to M-L (auto) | **D** for auto |
| 10 | 008 | One integration card per round, not per folder; multi-folder QA rules never ruled | partial | L | **D** |
| 11 | 008 | Preview: nothing lets an agent propose a preview command (only the settings PUT writes it) | partial | S-M | no |
| 12 | 008, 012 | Test results: no link from a failure to its run inspector (TestResultsPanel.tsx:126) | partial | S | no |
| 13 | 010 | Specs are not searchable through the Knowledge plugin (it never reads store.db or `sessions/<id>/docs`) | partial | M | no |
| 14 | 010 | Note writes are not listed with Undo on the turn page or the card Review tab | partial | S-M | small **D** (card tab) |
| 15 | 010 | Turn view "Knowledge used" line: no `runId`, so it reads `default.json`; the click is a no-op | partial | S | no |
| 16 | 010, 012 | Brain state values as Round Dashboard pins | missing | M | **D** (still wanted?) |
| 17 | 010 | Brain state and pinned context files in global search | missing | M | no |
| 18 | 010 | "Documents from a folder" starter template from the plugin | missing | S-M | **D** (confirm) |
| 19 | 011, 012 | Live worker state, elapsed time and last action in the Session Chat header | missing | S-M | no |
| 20 | 011 | Chat shows "You" and no display name or identicon avatar (from EPC-023) | missing | S | **D** (avatar look) |
| 21 | 011 | Orchestrator chat replies get no project instructions or folders block (coordinator_runner.rs:970-1080) | missing | S | no |
| 22 | 011 | "Stop everything" missing from Cmd-K | missing | S | no |
| 23 | 011 | Assets view has no chat filter (backend `chat_id` exists) | partial | S | no |
| 24 | 011 | Rerun after answers restarts the node instead of resuming the CLI session (narrowed, no ruling) | partial | M | **D** |
| 25 | 011 | 50-row pages: sessionStore still reads whole lists; search hits not grouped by month | partial | S-M | no |
| 26 | 011 | Global search misses project agents; a project filter drops agents and flows | partial | S | no |
| 27 | 012 | Plan share on the Activity calendar always reads "not reported": no daily value from the daemon | partial | M | no |
| 28 | 012 | Export redaction: UTF-16 text is not redacted and git bundle bytes are not scanned | partial | S | no |
| 29 | 012, 015 | Shareable report: pictures saved as `text/plain` so none are embedded; it has no Assets part | partial | S-M | no |
| 30 | 012 | Live graph extras (sparklines, moving chips, stall counters) not built; consult trails are | partial | M | **D** (drop or keep) |
| 31 | 012 | Summary "Write it as text" in orchestrator prose (today it only toggles plain text) | missing | M | **D** |
| 32 | 012 | Files and lines changed in the Summary: `changes` always empty though change sets are on dev | missing | M | no |
| 33 | 012 | "Decided without agreement" marker on card timelines | missing | S-M | no |
| 34 | 012 | CLI version-change lines in the Summary | missing | M | **D** (still wanted?) |
| 35 | 012 | Worker performance cards on the Watch wall | missing | M | **D** (still wanted?) |
| 36 | 015 | Library names tools `local-mcp-<name>`, so the Model and Sprite makers (which need `blender-mcp` and `aseprite-mcp`) stay off | partial | M | **D** (known-tools list) |
| 37 | 015 | The "one run at a time" setting is never set by the Library screen | partial | S | no |
| 38 | 015 | Handover drawer shows no SVG thumbnail | partial | S | no |
| 39 | 015 | Game studio template: no "build stopped" rule; Launch step gets no art | partial | S | small **D** (accept deviation?) |
| 40 | 015 | Picture ceilings per session and per day (open question never answered) | missing | M | **D** |
| 41 | 015 | "Show in folder" on asset detail (deferred to EPC-020, no PLATFORM row names it) | missing | S | no |
| 42 | 015 | Pasted screenshots in preview comments get a made-up `/api/assets/<hash>` link (`uploadAttachment` not passed) | missing | S | no |
| 43 | 015 | Dashboard asset counts by way (carried from CONSUMPTION, not covered) | missing | S-M | no |
| 44 | 015 | Opt-in smoke run of the studio on real CLIs | missing | S | **D** (paid runs) |

Also found: the core RAG strategy catalog (`project_rules.rs:1598`, the `rag_strategy` column, `projectStore.ragStrategies`) goes against D-081 and is dead code (S, remove). Stale docs: IMPLEMENTATION_PLAN.md:397-407 (the EPC-010 table) and docs/plan/PROGRESS.md:98 (B5 at 0%).

Review follow-ups that still hold and risk wrong behaviour (each epic section has the full list): 008: a decision on a gate from an earlier round is applied to the current round; `word_approval` reads "Ok, ..." as approval; revising a spec deletes cards behind the driver's back; a card returned before it started is remembered only in memory; Codex and OpenCode put long prompts on argv, not stdin (also flagged in 010); no check stops two card codes from mapping to one branch. 006: any uncommitted change in a read-only folder refuses the child's work (subflow_driver.rs:418). 012: the export UTF-16 gap.

---

## EPC-006 Custom and composite work

Plan state: every EPC-006 plan row is ticked (`IMPLEMENTATION_PLAN.md:3374-3383`). The epic was merged into `dev` in `a81d73fa` after a Fable epic review (BLOCK, then fix rounds 006-close, 006-last and 006-stop, then MERGE). Follow-up rounds `fix/006-after` (`1e6d5a8a`) and `fix/006-tail` (`66024eca`) are also on dev. STATUS.md still lists 006 as "in progress", and handoff H9 ("all of 006" to Line B) is still waiting (`docs/plan/PROGRESS.md:122`). Paths are relative to the repo root.

| Feature / capability | Status | Evidence |
|---|---|---|
| **Flow data exchange (CONTEXT)** | | |
| Data contract on the agent (field list: 6 types, required flag, description); fields on a code node | built | `packages/ui/src/DataFieldsEditor.tsx`, `crates/flow-contracts/src/flow_context.rs`, `packages/inspectors/src/CodeNodeInspector.tsx` |
| Agent is told its fields; a wrong field gets one repair; a second wrong answer fails the step with Retry turn; extra fields are kept; a code node fails | built | `flow_context_integration::agent_data_field_repairs_once_keeps_extra_fields…`, `::second_wrong_data_answer_fails_step_without_third_call…`, `::code_node_data_fields_fail_once…` |
| Names of the flow context (`input`, `round`, `node.field`, verdict/findings/text, `previous.*`); an unknown name is refused | built | `crates/flow-engine/src/flow_context.rs`, `packages/contracts/src/contextNames.ts`, shared fixture `tests/fixtures/context-name-cases.json` |
| Each node's output kept as `rounds/<n>/<node>.json\|.md` | built | `crates/flow-daemon/src/round_outputs.rs`; `::round_files_write_only_after_check_passes…`, `::multi_round_card_session_keeps_round_1…` |
| Each node shows what it takes and returns; field mark on cards | built | `packages/canvas/src/flows/FlowGraphListView.tsx:784` ("Takes"), `:321` ("From the round before"); `DataFieldsEditor.tsx:27` ("any fields") |
| Turn page shows each node's inputs and output against its contract (CR-V3-0216-03) | missing | Deferred in `recheck/CONTEXT.md:289` to a "session views polish row" that is not in the plan. `TurnView.tsx` has no such section |
| **Replay safety (KEYS)** | | |
| Run key per unit of work, the same on retry; `PROMETHEON_RUN_KEY` given to CLIs and code nodes | built | `replay_safety_integration::every_try_of_a_unit_runs_under_its_key…` |
| Retry or resume reuses recorded outputs (same run key and handoff hash); a changed brief or a disabled node runs again | built | `crates/flow-engine/src/replay_keys.rs`; `::a_retried_step_runs_only_what_was_left…`, `::a_changed_brief_or_a_lost_commit…` |
| Input over 12,000 characters handed over as a file | built | `replay_keys.rs:24` `HANDOFF_INLINE_MAX_CHARS` |
| Warning when disabling a node breaks a step's output | built | `crates/flow-engine/src/disabled_effects.rs:185` `BreaksFlow` |
| A repeated Brain write replaces its own (by run key) | partial | Carried to EPC-010 STATE (`IMPLEMENTATION_PLAN.md:2963`). The Brain replaces by `(name, run_id, node_id, attempt)` (`plugins/knowledge/brainState.mjs:89-103`), and no run key reaches the plugin (no `RUN_KEY` anywhere in `plugins/knowledge`). A retried run has a new run_id |
| **Custom turns (CUSTOM)** | | |
| Step names (40 characters, allowed characters, unique), an id that survives a rename, reserved ids | built | `crates/flow-engine/src/custom_turns.rs`, `packages/contracts/src/stepRules.ts` (the name rule was made a warning by ruling) |
| Steps run in order; Move earlier/later and Alt+Arrow; delete without asking, with Undo | built | `StepInspectorDrawer.tsx:786-789`; `custom_turns_integration::a_hand_made_flow_runs_its_steps_in_order…` |
| Drag to reorder steps | discarded | Accepted deviation (keyboard moves instead): `recheck/CUSTOM.md:169` |
| Step inputs: whole / some fields / none; default is the previous step | built | Same test (`…each_takes_only_what_it_asks_for`); field pick list in `StepInspectorDrawer.tsx` |
| Wait for me in every round; YOLO never skips it; Continue / Stop here | built | `session_engine/yolo.rs:129,407`; `::wait_for_me_asks_in_every_round_also_after_a_restart…` |
| A step's value is its last node by the graph; Retry turn | built | `step_value_integration::every_shipped_flows_step_value_node_is_pinned…`; Retry turn in `TurnView.tsx` |
| Flow without code: "Folders its agents may read" | built | `NewSessionModal.tsx:1410` |
| Round selector on the turn line, one round at a time (`?round=`) | missing | Deferred in `recheck/ROUND.md:339` to a backlog row that does not exist. `SessionTurnLine.tsx` only folds older rounds |
| Local model server and key, re-embedding, notes from the source app | discarded | HC2 note at `IMPLEMENTATION_PLAN.md:340`; `recheck/CUSTOM.md:169` |
| **Repeating rounds (ROUND)** | | |
| Once / N rounds / until stopped with a cap (`NonZeroU32`); Repeat drawer | built | `crates/flow-contracts/src/repeat.rs`, `FlowRepeatDrawer.tsx`; `repeating_rounds_integration::a_flow_that_repeats_runs_and_records_each_round…` |
| Wait between rounds, Between rounds state, Start now, Stop after this round / Stop now | built | `sessions_routes.rs:394-395`; `::the_next_round_waits_its_time…`, `::start_now_starts…`, `::stop_now_cuts_the_run…` |
| Break rules and token/time limits after each step; Stopped / StoppedAtLimit kept apart from Failed; masked reason | built | `crates/flow-engine/src/break_rules.rs`; `::a_limit_or_a_rule_after_a_step_ends_the_session…`, `::the_trading_rules_end_round_two…` |
| A failed step: go on with the next round, or wait | built | `::with_go_on_a_failed_step_fails_its_round_and_the_next_round_runs` |
| Pause, emergency stop and restart between rounds | built | `::a_pause_or_an_emergency_stop_between_rounds…`, `::a_restart_between_rounds_pauses…` |
| Rounds past 200 (Settings) keep one line | built | `round_compaction.rs`; `round_compaction_integration::old_rounds_keep_one_line…`; H8 R1 fixed (`session_engine/rounds.rs:315` `keep.max(2)`) |
| Start check names the rounds and the agents; start dialog repeat section | built | `::the_start_check_names_the_rounds_and_the_agents…`; `RepeatLaunchSection.tsx` |
| Round N of M, countdown, why it stopped; Summary rounds list; project lists | built | `SessionRoundsBar.tsx` (mounted `SessionWorkspace.tsx:1094`), `RoundsList` (`SummaryView.tsx:774`) |
| A token or time limit cuts the running step | discarded | Ruled (a), checked between steps: `recheck/ROUND.md:290` |
| **Change sets (CHANGES)** | | |
| A step without cards that changes code records a change set on the session branch, with a masked diff | built | `change_sets_integration::a_step_that_commits_a_file_leaves_one_change_set_with_its_masked_diff` |
| List and diff routes; removed with the session | built | `change_sets_routes.rs:42`; `::a_session_reads_its_change_sets_and_deleting_it_removes_them` |
| Review panel in the Turn view, open the diff | built | `ChangeSetReviewPanel.tsx` (mounted in `TurnView.tsx`) |
| Line comments; Send back with comments; the rerun receives them | built | `step_comments_integration::a_steps_gate_sends_its_comments_back_and_they_follow_their_lines` |
| Delivery timings, Manual, an open review holds the delivery, a conflict is settled in Git; delivery bar | built | `change_sets_delivery_integration` (3 tests); `DeliveryStatusBar.tsx:67` |
| A later step reads `<node>.summary/files/lines/commit` | built | `flow_context_integration::a_code_step_s_change_set_is_its_round_file_and_its_value_by_name` |
| A session's runs leave no `prometheon/run-*` branch | built | `session_branches_integration::a_session_s_runs_leave_no_run_branch…` |
| "More lines", large files and pictures in a change set; Discard; keep the first of two agents' conflicting edits | discarded | Ruled reversibly: `recheck/CHANGES.md:17`, `:254` |
| **Mixed flows (MIXED)** | | |
| Steps before the cards (once), after each round, and at session end | built | `mixed_flows_integration::before_runs_once_after_steps_follow_each_delivered_round_and_the_session_end` |
| Misplaced segments refused at start; Rust and TS twins | built | `crates/flow-engine/src/mixed_flow.rs`, `packages/contracts/src/mixedFlowRules.ts` |
| Masked round report (finished cards, deliveries) given to after steps, also to a flow step | built | `session_engine/mixed.rs`; `custom_turns_integration::an_after_step_is_told_its_delivered_round…` |
| Editor control "When this step runs"; turn line groups Before / Round N / After | built | `StepInspectorDrawer.tsx:129-160`; `SessionTurnLine.tsx:217-223` |
| Two mixed templates | built | `definitions/flows/tpl_research_then_build.json:41`, `tpl_build_then_release_notes.json:99`; `mixed_templates_integration` (2 tests) |
| A Next round edge crosses rounds (not counted as a cycle); plain Run refuses back edges | built | MIXED-01C plus fix/006-after B(1) and fix/006-tail (ii) |
| Break rules on a card flow; editor rules M11-08 (software steps cannot be renamed, moved or deleted) | partial | "Not yet looked at (no ruling)": `recheck/MIXED.md:77`. ROUND refuses `repeat` on card flows, so a card flow has no place for break rules |
| **Child sessions (NESTED)** | | |
| Flow step node, settings drawer, version pin, step switch that forbids nesting | built | `packages/nodes/src/subflowNodePlugin.tsx`, `packages/inspectors/src/SubFlowNodeInspector.tsx` |
| Checks: a flow running itself, cycles, depth at most 3, given names, output kind | built | `crates/flow-engine/src/subflow_validation.rs`, `packages/contracts/src/subflowRules.ts` |
| One child per run key; folds onto the parent branch; survives a restart; one child per card | built | `child_sessions_integration::a_flow_step_runs_one_child_that_folds_onto_the_parent_branch_across_a_restart`, `::a_flow_step_per_card_runs_a_child_per_card…` |
| Pause, stop, cancel, emergency stop and delete reach the whole tree (CON-010); a failed pass pauses its children | built | `::a_parent_pause_waits_for_its_child…`, `::stop_now_cancel_and_the_emergency_stop…`, `::deleting_a_top_session_stops_its_whole_tree…`, `::a_failed_pass_pauses_the_session_inside…` |
| Start it again (attempt 2) | built | `::a_retry_fails_at_once_on_a_cancelled_child_and_start_it_again_runs_attempt_two` |
| Tree route; top sessions with "N inside"; breadcrumb; path in Needs you; launch preview; Usage sums | built | `subflow_routes.rs:47`; `ProjectSessionsTab.tsx:197`; `SessionTreeBreadcrumb.tsx`; `NeedsYouSection.tsx:313`; `SubFlowLaunchPreview.tsx`; `UsageView.tsx:308` |
| Talk lines from agents inside a flow step to the parent's agents | missing | Carried into FTR-NESTED (`IMPLEMENTATION_PLAN.md:2395`). Deferred to a "post-core row" (decision 2b, `recheck/NESTED.md:177`) that does not exist. Today such a line is refused (`subflow_validation.rs:41`) |
| **Team handovers (HANDOVER)** | | |
| Takes & returns editor for a flow; `given.<name>` | built | `FlowInterfaceEditorDrawer.tsx`; `contextNames.ts:19` |
| Handover over four channels (values, branch heads, assets, note) | built | `team_handovers_integration::a_chain_of_three_flows_hands_a_given_value_an_asset_path_and_planned_cards_on` |
| Child result checked; a changed read-only folder is refused | built | `subflow_driver.rs:411` `read_only_kept` (see follow-up 7) |
| Bounded loop across flow steps with feedback | built | `::a_loop_of_two_flow_steps_keeps_the_children_of_both_passes` |
| Used by and breakage check before a save; a bad step reference stops the launch | built | `handovers_routes.rs:47`; `DedicatedFlowGraphView.tsx:793-796`; `::a_flow_step_names_an_earlier_step…` |
| Handover drawer from the exit arrow; "Write it as text" | built | `HandoverDrawer.tsx`; `handovers_routes::write_it_as_text_keeps_the_scrubbed_prose…` |
| Spanish strings ("Relevo") | deferred | EPC-016 LANGUAGE (`IMPLEMENTATION_PLAN.md:2603`) |
| **Expanded pipelines (TREE)** | | |
| Frames open inline; fold; Open all / Fold all; focus path; double click opens the child | built | `packages/nodes/src/SubFlowFrameNode.tsx`; `WorkbenchToolbar.tsx:342-346` |
| Limited edits in place (pinned steps read-only); palette Flow picker; From flows wizard | built | `InPlaceSubFlowEditDrawer.tsx` (mounted `DedicatedFlowGraphView.tsx:1054`); `FromFlowsWizardModal.tsx` in `NewFlowModal.tsx` |
| Uses / Used by badges; delete refused (409); archive | built | `FlowsOverviewPage.tsx:591-596`; `flow_tree_routes_integration::use_counts_guard_delete_and_archive…` |
| Export and import a tree as a bundle (pins kept) | built | `::a_bundle_exports_its_tree_and_imports_all_or_nothing`; `expanded_pipeline_api_integration::a_bundle_whose_step_pins_its_flow_imports_again` (no longer ignored) |
| Live nested progress in the session Graph; pipeline route | built | `session_pipeline_routes.rs:37`; `useLiveNestedPipeline.ts`; `::the_pipeline_reads_the_same_from_any_session_of_its_tree` |
| Child flows in Summary/Turn; All boards; Timeline and Replay lanes; Home strip | built | `ChildFlowsPanel.tsx`; `NestedFlowSteps.tsx` (`TimelineView.tsx:724`, `ReplayView.tsx:20`); `home/SessionsInside.tsx` |
| Shareable (daemon-built) report includes the sessions inside | partial | Only the client Markdown has "## Sessions inside" (`ChildFlowsPanel.tsx:23`). `session_summary_routes.rs` has no child sessions. Open "decide" item in `recheck/TREE.md` (TREE-06 b) |
| GAP-TREE-V5 extras: focused-frame round selector, sidebar tree, per-flow start plans, watch-wall tile path | discarded | `IMPLEMENTATION_PLAN.md:739` |
| **Trading example (TRADING)** | discarded | `IMPLEMENTATION_PLAN.md:345, 588` (needs bundled Python programs, HC1). Only the test fixture `the_trading_rules_end_round_two…` uses it |

Counts: built 54, discarded or deferred 7, partial 3, missing 3.

### Open follow-ups

Sources: the Fable epic review (`recheck/TREE.md:59-63`), the H8 review (`reviews/EPC-006-H8-epic.md`) and the recheck notes. Paths under `.worktrees/_orchestration/`.

| Item | Still holds? | Evidence |
|---|---|---|
| H8 R1: kept_rounds = 1 erases `previous.*` | no (fixed) | `session_engine/rounds.rs:315` `keep.max(2)` |
| H8 R2: deferrals not recorded (Brain, round selector, drag, trading, source-app notes) | recorded, mostly unscheduled | `recheck/ROUND.md:339`, `CONTEXT.md:289`, `CUSTOM.md:169`, `KEYS.md:172`. Round selector and turn inputs view have no plan row |
| (7) A read-only folder with any changes from before the child started refuses the child's work | yes | `subflow_driver.rs:418-419`: any `git status --porcelain` output refuses, whoever made it |
| (12) Pipeline route makes ~7 reads per session on every 2 s poll, on a 2-connection pool | yes | `session_pipeline_routes.rs` unchanged since TREE-01D (`d957389a`) |
| (14) TREE-01C (2): bundle import ignores `include_quarantine` | yes | `flow_configs.rs:2030-2031` takes the bundle branch before quarantine handling |
| (14) TREE-01C (3): use counts and the delete guard see only valid flows | yes | `flow_tree_routes.rs:58,67` `list_valid_flow_configs` |
| (14) Timeline skips the four 006 events | yes | `crates/flow-engine/src/timeline.rs:240-243, 530-533` (`=> {}`) |
| (14) ⌘S in list view skips the breakage check and the draft sync | yes | `DedicatedFlowGraphView.tsx:373-375` calls `onSave()`, not `handleEffectiveSave` (`:793-796`) |
| (14) Duplicated "flow checkpoint" prefix | yes | `flow-engine/src/flow_context.rs:47` vs `flow-git-cas/src/worktree.rs:1430` |
| (14) Browser checks of TREE-03/06/06B (frames, Summary/Turn/Board, lanes) | yes | `captures/EPC-006/` holds only H8 shots (rounds, custom, context). No frame or tree captures |
| (14) Worktree reuse in loops | unclear | `1608c08c` reworked run worktrees per folder; not re-checked |
| Ruling (6): Compare pickers list top sessions only; Watch wall names the path to a child | yes (Line B) | `SessionComparePage.tsx:49` filters by flow_id only; no caller passes `top: true` |
| TREE-06 (b): daemon shareable report without sessions inside, "decide" | yes, needs a decision | `session_summary_routes.rs` |
| TREE-06 (a) and HANDOVER-05B: tree rows lack round and card | no (fixed) | `sessionRules.ts:1236-1255`; `session_tree_routes_integration::each_session_inside_says_its_round_and_card_a_retry_too` |
| MIXED-unruled: break rules on card flows; editor rules M11-08 | yes, needs a decision | `recheck/MIXED.md:77` |
| Brain run key (KEYS to EPC-010 STATE) | yes | `plugins/knowledge/brainState.mjs:98-103` keys on run_id, not on the run key |
| H9 handoff of all of 006 to Line B | waiting | `docs/plan/PROGRESS.md:122` |

## EPC-008 Card completion

All 10 features are on `dev`. Line A merged them at `ff6bede5` (schema 35). Line B's RESULTS and PREVIEW came in at `ca1bf954`, with Line A's fix round `614de7ce`. The plan's audit table (IMPLEMENTATION_PLAN.md:367-380) still shows the pre-build statuses; PROGRESS.md:48 and 65-72 shows 75 rows, all done.

| Feature / capability | Status | Evidence |
|---|---|---|
| **BOARD** Fixed columns incl. Blocked, mapped from runtime state | built | `BoardColumn` crates/flow-contracts/src/sessions_turns.rs:330; packages/canvas/src/session/BoardView.tsx:131-145; cards_board_integration (10 tests) |
| BOARD Manual cards: add / edit / delete only while the run does not hold the card; dependencies add/remove | built | sessions_routes.rs:375-404 (`POST /sessions/{id}/cards`, PATCH/DELETE, `/dependencies`); CardEditDialog.tsx; tests `a_waiting_card_is_edited_and_waits_for_its_new_dependency_a_working_one_is_not`, `dependency_edits_sent_together_to_one_card_all_hold` |
| BOARD Selection gate: checkboxes, "implement selected", warning for a prerequisite that was not chosen | built | BoardView.tsx:485-502, 722-857; `POST /sessions/{id}/gates/{gate_id}/select-cards`; card_progress_integration::the_read_shows_the_cards_at_work_and_the_select_gate_wants_their_prerequisites |
| BOARD Drag to Backlog returns a card; other drags refused with a toast; Done stays Done | built | BoardView.tsx:589-601, 835; `POST .../cards/{card_id}/return`; test `a_chosen_card_that_has_not_started_is_returned_out_of_the_round_and_then_edited` |
| BOARD Card face: code, tag, Loop i/max, QA not passed, Sent back N, integration/regression kind, folder only when there are several folders | built | BoardView.tsx:132, 399, 817, 823, 910; packages/domain/src/cardKinds.ts:11 |
| BOARD Filters by agent, tag and round; search by title | built | BoardView.tsx:405-408, 562-583, 611-676 |
| BOARD Live animated moves; every move recorded with reason and actor | built | BoardView.tsx:360-361; `CardMoveReason` session_runtime.rs:257; `GET /cards/{id}/timeline`; test `a_finished_then_requeued_card_has_both_moves_in_its_history` |
| BOARD 200-card workload | built (render only) | sessionKanbanEnhancements.test.tsx:1149 renders and filters 200 cards; no frame-time check (the rule leaves smoothness unspecified) |
| BOARD Custom columns / swimlanes | discarded | Catalog: Proposed and Superseded; "Fixed columns survive" (EPC-008 Changes and decisions) |
| BOARD Auto-group a card on its first follow-up (V2-M1-18) | discarded | IMPLEMENTATION_PLAN.md:741 "automatic grouping is off" |
| **WORK** One branch and worktree per card; parallel up to a limit (default 2) | built | delivery.rs:74 `card_branch_name`; `"max_parallel_cards": 2` in tpl_software_factory.json; git_isolation_integration::parallel_cards_work_on_their_own_branches_and_never_touch_the_checkout |
| WORK Routing by the flow's routes (no hardcoded tags) | built | crates/flow-engine/src/session_engine/routing.rs; ownerRouting.test.tsx |
| WORK Card moves In Progress / To Test as its work runs; a failure goes to Blocked | built | card_work_integration::a_cards_column_follows_its_unit_its_rounds_and_its_failure |
| WORK Selection missing a prerequisite refused (409); a card whose prerequisite is Blocked or gone is Blocked | built | card_progress_integration (both tests); gates_routes.rs:25 `unchosen_prerequisite` |
| WORK Node lights, counts, Implementation progress | built | WORK-03/04; card_progress_integration; SessionGraphView.tsx |
| WORK Developer consults peers along talk lines | built | card_consult_integration::card_developer_consults_cross_step_architect_and_disabled_peer_grants_nothing |
| WORK Implementation ends once every selected card has left the loop | built | standard_team_review_integration::standard_team_reviews_each_card_individually_and_completes |
| **QA** Bounded developer-to-QA loop per card, cap from the LoopPolicy | built | session_engine/card_loop.rs; loop_feedback_integration::the_teams_card_loop_ends_at_its_limit_when_qa_never_approves |
| QA Findings reach the same developer in the next round | built | loop_feedback_integration::a_checkers_rejection_reaches_the_owner_in_the_next_round_of_a_per_card_loop, `the_developers_second_round_reads_what_the_check_found` |
| QA Pass goes to Human Review; exhausted goes to Human Review flagged "QA not passed" (survives a restart) | built | card_work_integration::a_card_qa_never_approves_is_not_passed_and_stays_so_after_a_restart |
| QA Two checkers: the loop ends only when both approve | built | loop_feedback_integration::a_per_card_loop_with_two_checkers_ends_only_when_both_approve |
| QA Integration fix routed to a disabled agent becomes a Blocked regression card | built | integration_round_integration.rs:1070-1100 |
| **REVIEW** Each card waits at its own Human Review gate and can be reviewed while others still run | built | REVIEW-01; standard_team_review_integration |
| REVIEW Approve merges and moves to Done; Send back with a note becomes the brief, the card returns to In Progress and its iteration resets | built | card_review_integration::an_approval_merges_and_delivers_and_a_send_back_carries_the_note; iteration asserted `(1,3)` at card_review_integration.rs:398 |
| REVIEW Conflict goes back to the developer once, then Blocked; retry merge | built | `a_conflict_at_approval_retries_once_and_merges_on_second_approval`, `a_second_conflict_blocks_without_repeat_events_and_send_back_clears_retry`; `POST .../retry-merge` |
| REVIEW Decision history kept | built | `GET /sessions/{id}/cards/{card_id}/reviews` card_reviews_routes.rs:37; card_review_history_integration |
| REVIEW UI: "Merge as <name>" / Send back beside the diff, history, keyboard queue | built | CardReviewPanel.tsx:117-329 |
| REVIEW YOLO approves only QA-passed cards (human review default + QA exception) | built | card_work_integration::yolo_approves_what_qa_approved_and_holds_what_it_did_not_in_the_loops_rounds |
| **DIFF** Per-file diff against the session base; fallback after merge; merged and reviewed commits recorded | built | diff_routes.rs:73-86; card_diff_integration::driver_records_merged_reviewed_two_folders_and_clears_on_requeue |
| DIFF File tree with marks, counts and filter; summary of files and +/- | built | packages/inspectors/src/diff/CardDiffViewer.tsx:649-677 |
| DIFF Sticky file header, collapse, copy path | built | CardDiffViewer.tsx (header `sticky top-0`, Collapse/Expand, Copy path) |
| DIFF Unified/split, highlighting, show more lines, "Load diff" for large or generated files, binary and images | built | CardDiffViewer.tsx:27, 410, 545, 608-615; `diff/lines`, `diff/raw`; card_diff_integration::one_large_or_generated_file_of_a_cards_diff_loads_by_path |
| DIFF Viewed box (patch hash), "N of M viewed", j/k keys | built | CardDiffViewer.tsx:354, 650; `PUT .../viewed-files` |
| DIFF Changes since my last review | built | diff_routes.rs:91, 209-275; CardDiffViewer.tsx "Changes since my last review" |
| DIFF Drawer width remembered; Expand to a full page with its own address; Collapse | partial | Width: CardDiffPage.tsx:19. Expand/Collapse is store state only (sessionStore.ts:2164); navigationStore.ts:77-95 writes only `?turn=`. DIFF-05's acceptance asked for a dedicated URL |
| **COMMENT** Comment on a line or range, bound to commit, path, side and text; drafts until Send back | built | card_comments_routes.rs:54-60; inline_comments_integration::inline_comment_lifecycle_reanchor_send_back_approval_and_errors; ruling at plan:741. New side only (leftover) |
| COMMENT Re-anchored by text; "on a line that changed" with the old lines; never moves to other text | built | flow-engine/src/review_comments.rs; InlineCommentThread.tsx:195 |
| COMMENT Open/Resolved; approving with open comments asks once | built | InlineCommentThread.tsx:176-238; CardReviewPanel.tsx:103 |
| COMMENT Open comments go into the developer's next brief | built | agent_executor.rs:872-897 (`open_comments_brief`) |
| COMMENT Developer says what it did for each comment (`resolved_comments`) | partial | `set_review_comment_answer` is called only from a test (sessions_db.rs:2630); no channel (plan:1832 (a)) |
| COMMENT Keys: c on a line, Cmd/Ctrl-Enter to add | built | CardDiffViewer.tsx:342; InlineCommentThread.tsx:99 |
| COMMENT Comments in other diffs (change sets, media) | built | changeSetComments.test.tsx; inline_comments_integration::media_review_comments_reanchor_and_raw_media_probing |
| **ADVICE** Verdict adviser runs per card pass; its verdict and findings shown beside the diff | built | `GET .../advice` card_reviews_routes.rs:38, 186-232; inspectors/src/diff/ReviewAdvicePanel.tsx |
| ADVICE Decides nothing; the user approves or sends back | built | card_review_integration::a_verdict_of_the_gated_step_only_advises_and_a_send_back_reaches_the_build |
| ADVICE `stops_yolo` (on by default): YOLO holds a card the adviser failed | built | review_advisers_integration (2 tests); LazyInspectorHost.tsx:576; domain/reviewAdvisers.ts:76-94 |
| ADVICE A factory (nested flow) as adviser | discarded (deferred) | Moved to EPC-006 FTR-NESTED (plan:2401) |
| **INTEGRATION** Integration step after the round's cards settle, on an integration branch; a pass with no fixes closes the round | built | integration_round_integration::clean_integration_round_creates_one_card_opens_no_gate_and_delivers |
| INTEGRATION Fix loop (QA and the owning developer, max 3); fixes on an integration card in Human Review, Approve or Send back | built | integration_fixes_review_diff_send_back_restart_conflict_and_round_two |
| INTEGRATION Exhausted loop gives a regression card in the Backlog, keeps its branch, built in round 2 | built | unfixed_integration_leaves_regression_card_survives_restart_builds_in_round_two_and_scrubs_or_blocks |
| INTEGRATION Next round, or Finish session | built | `POST /sessions/{id}/finish` sessions_routes.rs:414; round-two tests |
| INTEGRATION A finding outside the criteria becomes a follow-up Backlog card (deduplicated) and does not fail the round | built | follow_ups_land_in_backlog_once_never_hold_round_and_yolo_approves_fixes; text_integration_verdict_adds_follow_ups_once_and_skips_active_duplicates_in_round_two |
| INTEGRATION Summary: "What it looks like", "Decided for you", estimate beside actual | built | SummaryView.tsx:73, 371, 662 |
| INTEGRATION QA saves pictures of the product (v6) | partial | The shipped Integration prompt never asks for pictures (0 matches in definitions/flows/tpl_software_factory.json); asset tools are granted in sessions (run_manager `grant_asset_tools`) |
| INTEGRATION / QA multi-folder rules (one integration card per folder, integration worktrees per folder; the catalog's "Uncertain" rows) | partial | One integration card per round (session_engine/integration.rs:351-370). Carry-over EPC-003 FTR-FOLDER (plan ~1784); planner question at plan:1853 not answered in section 5 (plan:741) |
| **PREVIEW** Per-folder preview command and path, `PORT` injected | built | preview_routes.rs:32-37; preview_integration::preview_accept_warning_port_logs_open_and_origin_boundary |
| PREVIEW Nothing starts unread; first start warns that it runs with your permissions | built | flow-engine/src/preview_policy.rs; same test; FoldersTab.tsx:497-508 |
| PREVIEW The user accepts a command that an agent proposed | partial | `proposed_preview_command` and the accept route exist (preview_routes.rs:118), but only the folder PUT writes a proposal (projects_routes.rs:1018); no agent or tool proposes one |
| PREVIEW Start from a card or session worktree in review and in Integration | built | CardReviewPanel.tsx:20; TurnView.tsx:1034 |
| PREVIEW 1 per worktree, 3 at once, 30-minute idle stop, stopped when the app stops | built | preview_policy.rs:8-10; preview_integration::preview_caps_idle_sweep_and_shutdown_teardown |
| PREVIEW Folder without a server: the file itself | built | static_preview_opens_folder_directly_without_http_server_and_blocks_escape; plan:741 |
| PREVIEW Shown in a frame beside the diff | discarded | Reshape "opens the system browser; no iframe" (plan:378) |
| PREVIEW A page on another local port is refused the event stream and every command | built | preview_integration (origin boundary); a_preview_command_inherits_only_what_the_preview_rules_pass |
| **RESULTS** Parse JUnit XML, pytest, vitest/jest, go test, cargo test | built | flow-engine/src/test_results.rs:175-424 |
| RESULTS Each test with state, time and message; failures first | built | inspectors/src/outputs/TestResultsPanel.tsx:43-79 |
| RESULTS Change since the previous iteration ("2 fixed, 1 broke") | built | test_results.rs:45-62; TestResultsPanel.tsx:13-14 |
| RESULTS Unreadable output shown as it is; passed means exit code 0 | built | TestResultsPanel.tsx:72, 102-151 |
| RESULTS Custom JUnit report path per folder | built | test_results_integration::junit_report_path_persists_and_rejects_unsafe_or_secret_values |
| RESULTS Shown on the card, in review, in Integration and in the summary | built | used in BoardView, CardDetailDrawer, CardReviewPanel, TurnView, SummaryView; routes test_results_db.rs:62-67 |
| RESULTS Open the run a failure came from | partial | The run id is plain text (TestResultsPanel.tsx:126); there is no link to open the run |

Counts: 59 built, 4 discarded or deferred, 6 partial, 0 missing.

### Open follow-ups

The leftovers carried into EPC-008 (IMPLEMENTATION_PLAN.md:1776-1852) and the Lane B review notes. No commit after `ff6bede5` targets any of them.

| Item | Still holds? | Evidence |
|---|---|---|
| WORK: answer-only peer answers without the composed consult parts | yes | consult parts are set only on `planned` (run_manager.rs:2500-2503); answer-only peers get only question parts (:2320) |
| WORK: a card Blocked by its prerequisite comes back by itself | yes | no such reason in `CardMoveReason` (session_runtime.rs:257-287) |
| WORK: one fold of the round's selection for the driver and the read | yes (refactor) | no fix commit |
| WORK: three leftovers of the wait over Blocked cards; leftovers of the feature review | yes | no fix commit |
| WORK: an agent with a talk line cannot be turned off for a session | yes | `invalid_talk_line_endpoint` still refuses (flow_validation.rs:786) |
| WORK: revising a spec removes cards behind a running session's back | yes | `session.cards.retain(...)` directly in the route (sessions_routes.rs:~6797), not through the driver |
| WORK: stack-guard split of `exec` | dormant (only when the alarm trips) | n/a |
| DIFF: `K 1` and `K-1` give one branch name | yes | no collision check where a card is created or its code edited (`card_branch_name` used only in diff and media routes) |
| DIFF: Expand/Collapse remounts the viewer; a raw `diff_changed` shows a broken image; Escape on the Viewed box | yes (not rechecked in detail) | no fix commit |
| DIFF: "No newline at end of file" marker dropped | yes | flow-git-cas/src/diff.rs:828 skips the line |
| DIFF: no hidden ref per merged card (a squashed card's diff 409s after gc) | yes | no `refs/.../merged` anywhere |
| BOARD: card returned before it started is remembered only in memory | yes | `SessionDrivers::unselected` map (session_driver.rs:157, 286) |
| BOARD: a card added mid-round skips a completed per-card step (`sat_out`) | yes | no `sat_out` in flow-engine |
| BOARD: feature-review leftovers (sync-cards rewrites held cards, delete order, 422 vs 404, Board shown without a Cards contract) | yes | `isKanbanBoardAvailable` returns true for any session with cards (kanbanRules.ts:169-170) |
| BOARD: dialog and Home leftovers (Escape closes stacked dialogs, refused-action sentence on Home) | not rechecked | no fix commit |
| REVIEW: a decision on a gate of an earlier round is applied to the current round | yes | no round guard in the decide route (gates_routes.rs) |
| REVIEW: a held merge hides another card's failure | yes | no fix commit |
| REVIEW: history pairs approval and merge by clock, not log order | yes | no fix commit |
| REVIEW: conflict-retry leftovers; send-back rules (a)-(c); review bar (arrow scope, agent id instead of name); YOLO send-back-once rule lives in the driver | yes | no fix commit |
| QA: a plain run whose loop hit its cap says nothing | yes | no such sentence in canvas |
| QA: `until_data` cannot read a CLI checker's answer | yes | loop_eval.rs has no verdict reader |
| QA: `word_approval` takes the first word of any text | yes | output_checks/verdict_data.rs:83-89 |
| QA: `clear_qa` leaves `qa_not_passed_flag` set | yes | session_driver.rs:7442-7460 clears `qa_passed` only |
| QA: where a card leaves its line is not a pure rule (`leaving_move`) | yes | no `fn leaving_move` |
| QA: a card back for the next round brings no finding | yes | no fix commit |
| QA: a daemon restart during the review step leaves no gate | unverified (seen once) | no test added |
| QA: a long prompt goes on the command line, not stdin (Codex/OpenCode); no length guard | yes | no stdin or length guard in classes/codex.rs or opencode.rs |
| QA: `{{requirement}}` in a session is an earlier output, not the brief | yes | agent_executor.rs never sets `requirement` |
| QA: a YOLO test uses a fixed 1.5 s sleep (flaky) | yes | yolo_decisions_integration.rs:513 |
| COMMENT: developer's answer has no channel | yes | `set_review_comment_answer` is called only from a test (sessions_db.rs:2630) |
| COMMENT: PATCH of a comment has no version check; new side only; Tab stop on every line | yes | no `expected_*` in card_comments_routes.rs |
| ADVICE: an unreadable adviser verdict counts as a rejection | fixed | ADVICE-04 ("a failed read is no rejection"), review_advisers_integration::code_adviser_stops_yolo_and_unreadable_last_adviser_or_failed_read_spends_no_repair |
| ADVICE: during a rerun the advice route shows the earlier attempt | yes | latest finished attempt only (card_reviews_routes.rs:224-232) |
| RESULTS: review drawer does not refresh across iterations | yes | effect deps `[client, session.id, card.id, adviceKey]` (CardReviewPanel.tsx:204) |
| RESULTS: TurnView fetches on Pending turns; stale JUnit XML after a compile failure | likely yes | no fix commit |
| PREVIEW: Stopped/Failed preview entries never pruned (256 KiB logs each) | yes | no retain or prune in preview_manager.rs |
| PREVIEW: `uploadAttachment` not passed until FTR-MEDIA; leading hairline | likely yes | Lane B review notes |

## EPC-010 Retrieval and project memory

Plan name: "Knowledge plugin: Graph RAG and Brain" (IMPLEMENTATION_PLAN.md:393, :2884; D-081..D-085 at :702-706). All 19 rows are on `dev`: B1 (GRAPHSEARCH, EMBED, STATE, NOTES, KNOWUI; `1beae42a`, `dbfeff27`, `d876843a` are ancestors of dev) and FILES (`8ff804e9`). The epic table at plan :397-407 still says "missing/partial". It was written before the build and is stale. The plugin lives in `plugins/knowledge/`, and its screens in `packages/canvas/src/plugins/knowledge/`.

| Feature / capability | Status | Evidence |
|---|---|---|
| **FILES (core)**: attach md/text/PDF/code/CSV/JSON up to 20 MB, per project, bytes kept in `.prometheon/documents/context/` | built | `crates/flow-daemon/src/context_files.rs:39` router (`/projects/{id}/context-files`), `crates/flow-engine/src/context_files.rs:11`, `crates/flow-contracts/src/workspace.rs:268`; test `context_files_integration.rs:129` |
| FILES: list (name, type, size, text status), pin, remove, "Pinned X KB / 200 KB" readout | built | `packages/canvas/src/workspace/ContextFilesSection.tsx:82-135`, mounted `InstructionTab.tsx:352` |
| FILES: pinned files open each worker's main prompt; skipped for trials and knowledge-off agents | built (reshaped: 200 KB kept, 96 KB / 24 KB on Windows per prompt) | `run_manager.rs:2589-2610`, `flow-engine/src/context_files.rs:99`; tests `flow_node_tools_integration.rs:574`, `plugin_context_integration.rs:325` |
| FILES: a same-name upload replaces the file and keeps its id and pin; a pin over the cap gets 422 | built | `context_files.rs:349` upload, `:499` update; test `context_files_are_kept_read_capped_replaced_and_served` |
| FILES: `open_context(name)` serves unpinned files and non-archived specs; "Project specs as context" defaults to on | built | `context_files.rs:585`, `tool_service.rs:846`, `projects_agents.rs:305-315`, `ContextFilesSection.tsx:159` |
| FILES/plugin: context files and **specs** searched as notes without links when the plugin is on | partial | Context files are indexed (`plugins/knowledge/graphCore.mjs:113`, `.prometheon/documents/`). Specs are never indexed: project specs live in store.db (`projects_db.rs:1065`) and session specs in `sessions/<id>/docs` (`sessions_routes.rs:561`). No spec file sits under `documents/`, and the plugin has no spec source. |
| **SEARCHCTX** Context lookup (strategy selector, `search_context`, knowledge_queries, install retrieval) | discarded | Plan :590 (HC3, D-081). A core leftover remains: `list_rag_strategies` (`flow-engine/src/project_rules.rs:1598`, ids none/fts/embeddings/graph_rag), `projects_db.rs:864` `rag_strategy` column and `projectStore.ts:85` `ragStrategies`. No UI or route uses them. |
| **VAULT** Vault linking (Obsidian detection, create/link a vault, shared-vault confirmation) | discarded | Plan :591. Replacement built: the plugin indexes any workspace Markdown folder (`prometheon-plugin.json` setting `notes_subdir`) |
| **GRAPHSEARCH**: `brain_overview` / `brain_search` (at most 8 entry points) / `brain_open` (links, backlinks, sections) / `brain_neighbors` / `brain_trace` | built | `plugins/knowledge/server.mjs:29-33`, `ranking.mjs:69,175,205`; `ranking.test.ts` |
| GRAPH: per-question note budget (15) and token budget (12k); `notes_left` / `tokens_left` on every reply; opening a note again is free | built (nit: section, then whole note, skips the token cost) | `graphCore.mjs:467,596,621` |
| GRAPH: recorded Knowledge path (each note opened and the link that led to it) | built | `graphCore.mjs:420`, trace `paths/<run>.json`; shown by `KnowledgePathPanel.tsx`, mounted at `LazyInspectorHost.tsx:187` (runId passed, :178) |
| GRAPH: no watcher; incremental re-index by content hash; stale marks on notes that name a changed file | built | `indexStore.mjs:36-59`, `graphCore.mjs:278`; `indexStore.test.ts` |
| GRAPH: index notes (Home/Index/MOC/hub); limits reported rather than silent cuts | built | `graphCore.mjs:445,464,547`; SKILL.md |
| GRAPH: pinned knowledge context provider (`knowledge_ground`, deterministic, model-free pack) | built | `ground.mjs:129,284`, manifest `context_providers` :204; `ground.test.ts` |
| GRAPH: tools reach every CLI (MCP or helper) and Code nodes; reading follows the `knowledge_enabled` grant | built | `crates/flow-harnesses/src/bin/prometheon_tool.rs`, `tests/plugin_helper_integration.rs`, `brainTools.mjs:168` |
| **EMBED**: pure chunking (at most 1,500 chars, never across a heading, heading trail) | built | `chunking.mjs:63`; `vector.test.ts` |
| EMBED: the user's OpenAI-compatible embeddings endpoint plus Qdrant/Chroma over HTTP, reached through env var NAMES | built | `embeddingsClient.mjs:67`, `vectorStore.mjs:73`, manifest `env_names` :10 |
| EMBED: RRF fusion of graph/keyword with vectors; graph-only is the normal mode, not a fallback | built | `ranking.mjs:129`, `vectorSync.mjs:178,243` |
| EMBED: inline sync of up to 64 changed chunks; beyond that, says `behind_by` | built | `vectorSync.mjs:207` |
| EMBED: user-started, cancellable `build_vector_index`; a model change gets its own collection | built | `vectorSync.mjs:250`, `vectorStore.mjs:15`, manifest action :147 |
| EMBED: bundled or downloadable models and the install-component screen | discarded | D-082 (plan :703) |
| **STATE**: named JSON values (dot names of at most 5 parts, 256 kB); log plus snapshot; seq under a lock, so concurrent writes all land | built | `brainState.mjs`, `fileLock.mjs`; `brainState.test.ts:26,51` |
| STATE: every write records session, turn, node, agent, run and time; history newest first | built | `brainTools.mjs:95-105`; `brainTools.test.ts:76` |
| STATE: a retried run replaces its own earlier write | partial | Logic keyed on `attempt` (`brainState.mjs:98`), but the host never sets `PROMETHEON_ATTEMPT` (`flow-engine/src/library_inject.rs:25` PLUGIN_ENV_KEYS) and the run key (`run_keys.rs:29`) is not passed to plugins. Replacement never happens in a real run, yet SKILL.md says it does. |
| STATE: `brain_get` / `brain_list` / `brain_history`; `brain_set` only with `brain_write`; exact refusal sentence | built | `brainTools.mjs:16-41,168-170`; `brainTools.test.ts:49` |
| STATE: host resolves layered grants; never writes on consult, trial, lab or unapproved import | built | `library_inject.rs` (`resolve_host_grants`); `plugin_grants_integration.rs:165` |
| STATE: Brain panel (latest values, writer, prefix filter, history drawer, Undo on the newest write, scoped Clear with confirmation, no clear-all) | built | `BrainPanel.tsx:78-119`, `BrainHistoryDrawer.tsx`, slot `ProjectSettingsTab.tsx:230`; `brainPanel.test.tsx:208-333` |
| STATE: a turn's page shows what the turn wrote to state | built | `TurnBrainWrites.tsx`, slot `SessionWorkspace.tsx:1203`; `brainPanel.test.tsx:363` |
| STATE: "May write to the Brain" (off) and "Project knowledge" (on) toggles appear only while a plugin uses them | built | `packages/canvas/src/plugins/pluginGrants.test.tsx`, `AgentProfileForm.tsx` (STATE-05) |
| **NOTES**: `brain_write` only with the grant, only inside the Brain folder; path, symlink and 1 MB checks | built | `brainNotes.mjs:18,70,87`; `brainNotes.test.ts:33,60` |
| NOTES: authorship frontmatter; a note the user edited is never overwritten (sibling note, Index.md/Log.md) | built | `brainNotes.mjs:113,162`; `brainNotes.test.ts:79` |
| NOTES: each write keeps the replaced text; undo of the newest write while the disk still matches; crash-safe order | built | `brainNotes.mjs:216`; `brainNotes.test.ts:104` |
| NOTES: written at once and searchable at once | built | `brainNotes.test.ts:129` |
| NOTES: written notes listed on the turn page (and the card's Review tab) with "Undo this change" | partial | Listed with Undo only in the inspector Knowledge path (`KnowledgePathPanel.tsx:215`). `TurnBrainWrites.tsx:28` reads `brain/history.json` (state only). Nothing on the card Review tab. |
| NOTES: Brain Writer as a contributed agent plus an optional closing step | built | `plugins/knowledge/definitions/agents/agt_knowledge_writer.json`, `definitions/flows/tpl_knowledge_notes.json` |
| **WRITER** fixed Brain turn / 6th pipeline box, per-project Brain Writer agent | discarded | Plan :592, D-083 (replaced by the row above) |
| **PIPELINE** user retrieval pipelines (three-command contract, "Custom: name") | discarded | Plan :589 (D-080/D-081: a plugin on the open contract) |
| **KNOWUI**: Knowledge section (counts, last indexed, mode in words, vector reason); Re-index and Build vector index | built | `KnowledgeSection.tsx`, slot `ProjectSettingsTab.tsx:230`; `knowledgeSection.test.tsx:88,128` |
| KNOWUI: gaps (unresolved links, orphan notes, stale notes with the changed file) | built | `KnowledgeSection.tsx:10-24,62-79`; test :102 |
| KNOWUI: read-only 2-hop note graph | built | `KnowledgeGraphView.tsx`; test :112 |
| KNOWUI: Knowledge path in the inspector (queries, entry points, path, links not followed, budget, pinned pack, fallbacks, writes with Undo) | built | `KnowledgePathPanel.tsx`; `knowledgePath.test.tsx:79,115` |
| KNOWUI: "Knowledge used" line in the Turn view that opens the panel | partial | The session scope has no `runId` (`SessionWorkspace.tsx:447-455`), so `traceFileForScope` falls back to `paths/default.json` (`KnowledgePathPanel.tsx:50-54`). `ScopedPluginSlot` passes a no-op `openSurface` (`AgentPluginsSection.tsx:109`), so clicking the line does nothing. |
| KNOWUI: model-free checks (`keep_as_check`, `run_checks`, latest and compare tables as declared surfaces) | built (no "Keep as check" button in the path panel; action only) | `checks.mjs:99-196`, manifest surfaces; `checks.test.ts:45-147` |
| Carried-over: Brain state values as pin sources on the Round Dashboard | missing | No Brain reference in session/pins code; no plan task row (only plan :2960) |
| Carried-over: Brain state, and pinned context files, in global search | missing | `search_db.rs` and `search_routes.rs` have no brain/context_file; plan :2961-2962, no task row |
| Carried-over: group a round's Brain writes in the Turn view; run key as the Brain write's attempt key | missing | `TurnBrainWrites` filters by turn only; plan :2963-2964 |
| Carried-over: "Documents from a folder" starter template contributed by the plugin | missing | Only `tpl_knowledge_notes.json` exists; plan :2956 |

Count: built 34, discarded 5, partial 4, missing 4 (carried-over integrations).

### Open follow-ups

| Item | Still holds? | Evidence |
|---|---|---|
| FILES: bound the whole argv prompt (system + template + brief + card) for codex/agy/opencode on Linux and Windows (LANE-B-STATUS "first") | yes | Only the pinned part is cut (`flow-engine/src/context_files.rs:99`); no total argv bound in `flow-harnesses` |
| FILES: `open_context` lists a cut pinned file as "(pinned, already in your prompt)" | yes | `context_files.rs:616` |
| FILES: `locate()` skips outdated stores (no `WorkspaceStores::search(for_write)`) | yes | `context_files.rs:474-480` |
| FILES: picker list and daemon list of types drift (two lists) | yes | `packages/domain/src/contextFilesApiClient.ts:11` separate from the daemon's list |
| FILES: PDF dictionary matching, token cap discards text, large allocation before the cap, stray `.tmp_*` never swept, NOCASE folds ASCII only (review 6, 7, 12) | likely yes (not re-reviewed) | `reviews/FILES.md`; no sweep code in `context_files.rs` |
| GRAPH: `ground.mjs` duplicates `statPointers` / `deriveNotes` (also in `checks.mjs`) | yes | `ground.mjs:15,43`, `graphCore.mjs:245,275`, `checks.mjs:80` |
| GRAPH: `limits_hit` missing on `brain_open` / `brain_neighbors` / `brain_trace` | yes | `withLimits(` only at `graphCore.mjs:544,565` |
| GRAPH: section open, then full open, skips the token budget (`openedSet` by note id) | yes | `graphCore.mjs:596,621` |
| GRAPH: `docs/PLUGINS.md` still says `plugins/graph-rag`; core `graph_rag` strategy leftover | yes | `docs/PLUGINS.md:82,84`; `project_rules.rs:1598-1606` |
| EMBED: Qdrant dimension mismatch reported as an http error; Chroma always `created: true`; no AbortSignal in the embeddings client | yes | `vectorStore.mjs:117,123` (no `vectors.size` probe); no signal in `embeddingsClient.mjs:18` |
| STATE: `PROMETHEON_ATTEMPT` never emitted, so retry replacement never runs | yes | `library_inject.rs:25` |
| STATE: agents with `brain_write` may call `brain_undo` / `brain_clear` by name | yes | `brainTools.mjs:170` |
| STATE: overrides view gating, NewSessionModal provenance layers, `requested_brain_write_node_ids` on future approvals | not re-checked | `reviews/STATE.md` 4-6 |
| NOTES: vector search indexes Brain notes | fixed | `vectorSync.mjs:55` passes `brainNotesDir` and `pluginDataDir` |
| NOTES: reserve root Index.md/Log.md; journal `previous_content` grows; Index/Log after crash recovery | yes (no reservation in `validateBrainNotePath`) | `brainNotes.mjs:70,162` |
| NOTES: template's implementer uses `crates/**` / `packages/**` output globs | yes | `tpl_knowledge_notes.json:110-111` |
| KNOWUI: session scope lacks `runId`; `openSurface` is a no-op | yes | `SessionWorkspace.tsx:447-455`, `AgentPluginsSection.tsx:109` |
| KNOWUI: `undone: true` not saved in the trace; checks lack symlink `lstat`; no "Keep as check" button | yes | no `lstat` in `checks.mjs`; no `keep_as_check` in `KnowledgePathPanel.tsx` |
| PROGRESS.md row "FILES is B7, 0%" | stale (FILES is on dev, `8ff804e9`) | `docs/plan/PROGRESS.md:51,100` |

## EPC-011 Human coordination

All 44 plan rows are ticked (`IMPLEMENTATION_PLAN.md:3361-3366`). CHAT, ORCHESTRATOR, QUESTIONS and ATTENTION reached dev in `51a698eb` (H4, after epic review R1/R2 `11b2611c`). SEARCH reached dev in `79335b95` (Line B, review `docs/plan/lane-b/reviews/SEARCH.md`). Every status below was checked against the code on `dev`. Routes are under `/api`.

| Feature / capability | Status | Evidence |
|---|---|---|
| **Session conversation** | | |
| Threads that persist per session: a default thread made the first time chats are listed, more threads can be added, everything survives a restart | built | `chat_routes.rs:62-67`; test `chat_integration::threads_and_messages_survive_a_restart_and_listing_stores_nothing`; thread switcher in `SessionChatDrawer.tsx` |
| A message needs words or a file, with at most 10 files and 20,000 characters; files are artifacts of the thread; secrets are refused | built | tests `limits_answer_400_…`, `attachments_are_artifacts_of_the_thread_and_bad_files_answer_400`, `a_secret_in_a_message_or_a_title_is_refused…` |
| A leading @name or @node_id (any letter case, longest name wins) goes to that flow agent; an unknown @ gets a note that lists the agents; only agents that are on can be mentioned | built | `flow-engine/src/chat_rules.rs`; tests `only_the_agents_on_in_the_session_can_be_mentioned`, `an_unknown_mention_gets_a_note…`, `coordinator_chat_integration::leading_mention_forks_active_card_session_in_base_workspace…` |
| The flow names who answers by default (`default_responder_agent_id`) | built | test `a_flows_default_responder_answers_only_on_a_cli_that_holds_its_limits` (ORCHESTRATOR-05B) |
| Command results show inline as System notes | built | test `coordinator_tools_integration::the_commands_act_as_the_user_and_each_change_leaves_one_note` |
| A live `chat.message` event, committed before it is broadcast | built | test `limits_answer_400_and_a_message_event_is_committed_before_it_is_broadcast` |
| A 384 px drawer in every view; Enter sends, Shift+Enter breaks the line, Escape closes | built | `SessionChatDrawer.tsx:531` (`defaultWidth={384}`); `sessionChatDrawer.test.tsx` |
| Carried in from EPC-023: the user's display name and identicon avatar on their own messages | **missing** | `SessionChatDrawer.tsx:43,111` always label the user "You"; `PersonalSection.tsx:84-109` has a display name only, with no avatar or seed |
| Carried in from EPC-012 FTR-LIVE: live worker state, elapsed time and last action in the chat header | **missing** | the drawer header has only thread actions and attribution; no LIVE task covers chat (plan `:2132`, LIVE-01..07) |
| Carried in from EPC-005: a chat filter for chat-made artifacts | **partial** | the backend has `ArtifactFilter.chat_id` (`flow-contracts/src/lib.rs:536`); `AssetsView.tsx:122` filters by kind only |
| Voice, stand-ups | not promised | marked Proposed in the source pages; no plan row (not counted below) |
| **Orchestrator** | | |
| A config-defined coordinator agent with a declared command set, which a data-dir override can narrow | built | `definitions/agents/agt_coordinator.json`; test `shipped_agt_coordinator_works_out_of_the_box_and_data_dir_override_narrows_commands` |
| An isolated tool server `/api/orchestrator/mcp`, given only to the coordinator's own runs (per-run tickets) | built | `coordinator_tools.rs:171,250`; test `tickets_are_refused_on_each_others_endpoint_and_only_declared_commands_are_offered` |
| Commands: session_state, read_artifact, pause, create card (the user is its author; it waits as a draft until accepted), return to Backlog (confirmed while running), ask the cards step for more cards | built | `flow-contracts/src/coordinator.rs:43-59`; tests `request_cards_step_discovers_by_contract…`, `chat_draft_waits_for_accept_before_driver_or_yolo_runs…` |
| `resume_session` from chat | discarded | ruling "only the user resumes a session" (`STATUS.md:31`); `coordinator_tools.rs:532` `RESUME_REFUSED` |
| Refuses forbidden (select, approve, merge) and undeclared commands and says where in the app they are done; starts no CLI in a paused or ended session | built | tests `forbidden_and_undeclared_commands_are_refused_with_where_the_user_does_them`, `a_session_paused_for_a_reason_or_ended_starts_no_cli` |
| Stateless: the prompt holds the last 20 messages | built | `COORDINATOR_CHAT_HISTORY_MAX = 20` (`coordinator.rs:26`); `coordinator_rules.rs:392` |
| Settings > Orchestrator: CLI, model, effort and fallbacks (GET/PATCH `/api/settings/orchestrator`) | built | `coordinator_settings.rs:24`; `OrchestratorSection.tsx`; test `coordinator_settings_are_checked_stored_whole_and_read_fresh` |
| Builder chat runs on the orchestrator setting | discarded | D-064 (plan `:685`, `:744`): Builder runs on the default CLI instead |
| Attribution "Agent · CLI · Model" linking to Settings, YOLO help, a Usage row for chat spend | built | `SessionChatDrawer.tsx:127`; `YoloSwitchesPopover.tsx`; `sessionChatDrawer.test.tsx:569` |
| A fallback answer names the CLI that answered; Stop now, cancel and Emergency stop cut a reply; time cap; Codex only read-only | built | tests `a_reply_that_moved_names_the_fallback_that_answered`, `stop_now_cuts_a_reply_in_flight`, `an_emergency_stop_cuts_a_reply_in_flight`, `a_reply_over_its_time_is_cut_with_one_note`, `a_coordinator_on_antigravity_is_refused_while_codex_answers…` |
| Carried in from EPC-003 FTR-INSTRUCTIONS: the project instruction and folders block in orchestrator runs | **missing** (chat replies) | `coordinator_runner.rs:970-983` builds the reply prompt from history, state and commands only, and `run_reply` (`:1050-1080`) prepends only the agent's own system prompt; only the cards-step run composes with the project (`coordinator_tools.rs:885-900`) |
| Handover prose and Summary "Write it as text" written by the coordinator | built | `handovers_routes.rs:11-40,125`; `SummaryView.tsx:705` |
| "Orchestrator" term in the glossary | discarded here (moved to EPC-016 HELP) | built on `epic/EPC-016-workspace-navigation` (`packages/ui/src/glossary.ts:149`), not on dev yet |
| Coordinator spend in the global Consumption view | discarded here (moved to EPC-013 CONSUMPTION) | plan `:2214`; the CONSUMPTION rows are unticked (`:3371`) |
| **Worker questions** | | |
| `ask_user` comes from the flow or step policy (never, when unclear, always); consults, advisers and checkers do not get it | built | `question_rules.rs:28,43`; `StepInspectorDrawer.tsx:1074`; tests `tools_list_includes_ask_user_schema…`, `grant_and_prompt_agree_across_policies_app_tools_checker_adviser_consult…`; QUESTIONS-08 templates |
| A limit per asking (5 by default) and at most 2 rounds; a dedup key; a known question is not asked again; an asking of only known questions fails the card | built | `question_rules.rs:65,90`; tests `ask_user_records_questions_enforces_caps_dedups_known_answers…`, `pending_question_survives_daemon_restart_and_only_known_asking_fails_without_output` |
| Asking ends the run and the card waits: its slot is freed, other cards go on, the worktree is kept, nothing times out | built | test `card_asking_ends_without_repair_or_downstream_frees_slot_preserves_worktree…` |
| A turn's own questions hold the turn; a second round only after "Ask me more" | built | test `turn_level_questions_respect_paused_sessions_and_gate_second_round_on_ask_more` |
| The asking node runs again with the answers: in its CLI session where the CLI can resume, else from the start | **partial** | only the from-start path is built (`agent_executor.rs:1081`, `answers_part`, fenced); QUESTIONS-04B narrowed it to "runs again from the start", and no CLI-session resume exists |
| Answering: a turn panel and the card drawer (reason, choices, default, "You decide"), "Waits for your answer" on the board, a banner with the count and a jump, keyboard use | built | `AnswerGatePanel.tsx:159`; `BoardView.tsx:905`; `SessionWorkspace.tsx:1089`; `CardDetailDrawer.tsx`; `workerQuestions.test.tsx` |
| Question, card-question and decision routes; answers are all or nothing | built | `questions_routes.rs:47-58`; test `answers_are_all_or_nothing_and_announced_in_order_after_commit` |
| YOLO auto-answer: the orchestrator answers with a reason and posts it in chat; the rest goes to the person; defaults are the fallback; with the switch off it waits | built | `questions_yolo_integration`: `auto_answer_answers_all_posts_chat_summary_with_attribution…`, `partial_auto_answer…`, `fallback_to_defaults_on_error…`, `a_person_answering_mid_run_keeps_the_agents_other_answers` (R1) |
| Summary: "Decided for you", "Agent decisions & assumptions", the switch "Answer the agents' questions" | built | `SummaryView.tsx:73-74`; `YoloSwitchesPopover.tsx:25` |
| A child session's question shown at its top session | built (by EPC-006 NESTED) | `AttentionItem.top_session_id` and `session_path_titles` (`sessions_turns.rs:1602`); NESTED-05B/06D ticked |
| **Needs you** | | |
| One derivation in `flow-engine`; `GET /api/attention` reads every workspace read-only | built | `attention_routes.rs:63`; `flow-engine/src/attention.rs`; test `one_read_lists_every_workspace_in_one_order…writes_nothing` |
| Every wait kind: gates, select, approve, questions, failed turn, blocked card, paused session, delivery waiting, CLI hold, unread program or code node, blocked trigger, breakpoint, model removed, picture wanted | built | `AttentionKind` (`sessions_turns.rs:1512-1552`); `attention_integration.rs` (11 tests) |
| Change-set review waits | discarded here (moved to EPC-006 CHANGES, ticked) | plan `:2407` |
| One `attention.changed` frame on the global stream keeps every tab current | built | `attention_stream_integration.rs` (10 tests) |
| Home "Needs you" and "What happened" (3 days), a count on the sidebar and the tab title; each item's button opens its place | built | `home/NeedsYouSection.tsx`, `WhatHappenedSection.tsx`; `FlowWorkbench.tsx:438`; test `what_happened_lists_recent_events_of_the_last_three_days_only` |
| Opt-in desktop notifications: asked once after a session runs over 60 s, per kind, a click opens the place, no sound | built | `NotificationPrompt.tsx`, `settings/NotificationsSection.tsx`; `notificationPrompt.test.tsx` |
| **Global search** | | |
| An FTS5 index per workspace, kept by triggers and rebuildable; `GET /api/search`, `POST /api/search/rebuild` | built | `search_routes.rs:33-34`; test `search_finds_every_kind_follows_writes_filters_and_rebuilds` |
| Search page: project, kind and time filters, snippets, a stale-index banner with Rebuild | built | `search/SearchPage.tsx:103-119`; `searchPage.test.tsx` |
| Cmd-K palette: pages, new session, Needs you items, settings, entity hits; the `?` shortcuts modal | built | `GlobalCommandPalette.tsx:105-120,179`; `KeyboardShortcutsModal.tsx`; `globalSearchPalette.test.tsx` |
| 50-row cursor pages with months; usable within 1 s at 5,000 sessions | **partial** | test `search_pages_by_fifty_behind_a_cursor`; benchmark `five_thousand_sessions_page_and_search_in_under_a_second` (budget ×10). Open: `sessionStore` reads sessions whole, search hits are not grouped by month (lane-b `LANE-B-STATUS.md:26`) |
| Virtualized long lists | built | `packages/ui/src/VirtualList.tsx` (accessibility gaps under follow-ups) |
| Carried in from EPC-004 FTR-STOP: "Stop everything" in Cmd-K | **missing** | plan `:2127`; there is no stop row in `GlobalCommandPalette.tsx:105-152`; Stop everything exists only in `AppSidebar.tsx:1067` |
| Search finds agents | **partial** | only global agents are searched (`search_routes.rs:156`); project agents are never found, and a project filter drops agents and flows (SEARCH review #5) |
| Brain notes and values, pinned context files in search | discarded here (moved to EPC-010 STATE and FILES) | plan `:2961-2962`; there is no such kind in `SearchEntityKind` (`flow-contracts/src/search.rs:21-35`); FILES is on dev without indexing |
| Lessons in the palette and search | discarded | D-061 (EPC-017 dropped) |

**Counts:** 35 built, 9 discarded or moved to another epic, 5 partial, 4 missing.

### Open follow-ups

| Item | Still holds? | Evidence |
|---|---|---|
| STATUS polish: questions of one asking are sorted by ULID, not by server seq | yes | `domain/src/questionStore.ts:63-64` sorts by `asked_at_utc_ms`, then id |
| STATUS polish: the Turn view says "No question … exchanged" while questions wait | yes | `TurnView.tsx:1143-1145` checks only `turn.conversation.length === 0` |
| STATUS polish: too many actions on a waiting Turn | likely (not checkable by grep) | no commit on `TurnView.tsx` or `AnswerGatePanel.tsx` fixes it since the check |
| STATUS polish: native radios white in dark | likely | `AnswerGatePanel.tsx:11` `accent-primary` is unchanged since it was written (`2028fd87`), and the browser check still saw white |
| SEARCH #2: `CREATE TRIGGER IF NOT EXISTS` never updates existing stores | yes | `search_db.rs:85-101`, no version or drop |
| SEARCH #4: every session write re-tokenizes all its rows | yes (not re-read in depth) | no change to the `search_db.rs` triggers |
| SEARCH #5: project agents are not searched | yes | `search_routes.rs:156` `state.db.list_agents()` (global only) |
| SEARCH #6: a bad cursor reads as the first page instead of 422 | yes | `search_routes.rs:208-213` `.parse().ok().unwrap_or(0)` |
| SEARCH #7: the triggers cursor is unclamped and gets no 422 | yes | `triggers_routes.rs:296,310` `cursor: Option<u32>`, `unwrap_or(0)` |
| SEARCH #8: a failed rebuild is an unhandled rejection; "behind by 0"; one-letter queries are sent | yes | `SearchPage.tsx:89-91` has try/finally with no catch; `:116` shows any `behind_count`; `:83` checks only for an empty query |
| SEARCH #9: VirtualList `aria-rowcount`/`aria-rowindex` on list roles; not focusable; no arrow keys | yes | `VirtualList.tsx:84,101` |
| SEARCH #10: "Nothing found yet." while Go to or Needs you rows match; Cmd-K opens over a dialog | yes (part) | `GlobalCommandPalette.tsx:152` ignores page and wait rows; `:162` has no dialog guard. Clearing the query on close is fixed (`:101`) |
| SEARCH fix round: a document goes missing when its current spec version has a lower rowid | fixed | `1fc3d8ce` "search spec windows" (on dev) |
| Lane B: `coordinator_chat_integration` 4-7 of 27 fail on lane-b; check on dev | unknown | needs a test run (not run here); `a_plain_message_is_answered…` is on the STATUS flaky list |
| Epic review R1 (keep the agent's answers when the person answers mid-run) and R2 ("Asked a question" badge) | fixed | `11b2611c`; test `a_person_answering_mid_run_keeps_the_agents_other_answers` |

## EPC-012 Run visibility

Plan state: all 85 EPC-012 rows are ticked (`IMPLEMENTATION_PLAN.md:3347-3359`). Every Line B feature is merged into `dev` (TIMELINE `0ab9abdc`, EXPORT `ca1bf954`, SUMMARY `fde24b4a`, PROJECTDASH `1f310f35`, CALENDAR `ddd92114`, COMPARE `579753f6`, WALL `74ea0678`, PINS in M1 `a1bccaea`). The INSIDE second cut is in `874bf027`, and the epic review R1-R3 is in `adbf24f3`. `docs/plan/PROGRESS.md:98` still shows B5 at 0%, which is stale (`LANE-B-STATUS.md:41` on lane-b says 100%).

| Feature / capability | Status | Evidence |
|---|---|---|
| **Durable events**: ordered events, written to the store before broadcast, monotonic seq | built | `crates/flow-daemon/src/event_store.rs:947` (broadcast after commit), test `append_commits_before_broadcast_and_replays_run_and_session_events` :1176 |
| `/ws/sessions/{id}?since_seq` replays then streams live; follow/unfollow of deltas | built | `ws_routes.rs:199`, `:431-452` |
| `/ws/global` and `/ws/invocations/{id}` | built | `ws_routes.rs:200-201` |
| Lag cutoff 1013 and client reconnect from lastSeq | built | `ws_routes.rs:204-205`, `packages/domain/src/eventStreamClient.ts:15,287` |
| Ephemeral deltas not stored (seq 0); v4/v5 kinds stored (subagent, inside, handover) | built | `event_store.rs:499,553` (`ephemeral_tx`); EVENTS-01..05 |
| OpenTelemetry/Langfuse/LangSmith export | discarded | Reshape `IMPLEMENTATION_PLAN.md:428,1860`; EVENTS-03 acceptance |
| OpenAPI-generated client and event types | discarded (replaced) | Specta bindings are the type bridge (AGENTS.md §2) |
| **Run inspector**: `GET /api/invocations/{id}` with prompt parts labelled by origin, CLI/model/effort, output check | built | `invocations_routes.rs:37`; `packages/inspectors/src/InvocationInspectorDrawer.tsx:77-90` |
| Immutable `agent_definition_snapshot` per invocation | built | `migrations/epc012_invocations.sql:1` |
| Tool calls linked to consults; 64 KB truncation with CAS download | built | `invocations_routes.rs:236`; drawer `:74-75` |
| Live graph: talk line animates during a consult; asked/answered counters | built | `packages/canvas/src/session/SessionGraphView.tsx:231-251` (INSPECT-05) |
| Carried in (EPC-008 RESULTS): jump from a failing test result to the Inspector | **missing** | `packages/inspectors/src/outputs/TestResultsPanel.tsx:4-8` takes no invocation link or callback |
| **Live activity**: state word, elapsed time and last action on graph, Turn and Board | built | `crates/flow-contracts/src/live.rs:46`; `LiveActivityLine` used in TurnView, BoardView and SessionGraphView |
| Tokens so far as Reported / NotReportedUntilEnd / Unreported / Incomplete; per-CLI extraction; a cut run keeps partial tokens | built | `live.rs:133-148`; LIVE-02 |
| `invocation.progress` at most 2 Hz, not stored; `task_progress` tool | built | `live_progress.rs:318`; `tool_service.rs:623` |
| A page follows at most 12 runs; a view opened mid-run is live at once | built | `packages/domain/src/liveProgress.ts:17`; `invocations_routes.rs:34` (`/sessions/{id}/invocations/running`) |
| Live state in the Session Chat header (carried to EPC-011 CHAT) | **missing** | `SessionChatDrawer.tsx` has no live line; no CHAT row covers it (`IMPLEMENTATION_PLAN.md:2132`) |
| Carried in (EPC-002 CANVAS): moving chips, consult trails, sparklines, loop-guard counters | **partial** | Consult trails are built; there is no sparkline or stall counter in `SessionGraphView.tsx` (`sparkline` appears only in HomeOverviewPage) |
| **Timeline and replay**: turn line (circles, rings, facts, gates, collapsed rounds, Back to live, `?turn=`) | built | `SessionTurnLine.tsx:436`; `timeline_routes.rs:43` |
| Card detail drawer with 5 tabs and card timeline | built | `CardDetailDrawer.tsx:33-39`; `timeline_routes.rs:46` |
| Timeline tab: lanes, span kinds (GateWait, Retry, Fallback, Stuck, CodeNode), arrows, a click opens the run | built | `TimelineView.tsx:117,173`; `timeline_routes.rs:44` |
| Replay at 1/5/20/100x from stored events, starting nothing; pruned rounds show as one line | built | `ReplayView.tsx:5,307`; `timeline_routes.rs:45` |
| Sub-agents in Timeline lanes and in Replay | built (with follow-up) | `ReplayView.tsx:67-87` reads `/inside`, not events (INSIDE-08 ruling) |
| Carried in (EPC-005 TALK): "decided without agreement" markers on card timelines | **missing** | `CardTimelineEntryKind` (`flow-contracts/src/sessions_turns.rs:721-731`) has no such kind; nothing found by grep |
| **Session export**: zip with `session.json`, `events.jsonl`, artifacts and a scoped git bundle; the user's repo history is refused | built | `session_export.rs:58` (POST by ruling, EXPORT.md); `export_bundle.rs` |
| Redaction of home paths, env values and keys from every text | **partial** | Content-based redaction is built; UTF-16 text is still zipped verbatim and bundle bytes are not scanned (no utf-16 handling in `session_export.rs`) |
| Flow import as "Name 2", with notice | built | `flow-engine/src/sanitize.rs:85`; `FlowImportModal.tsx:477` |
| Export takes sub-flows along | built | TREE-01C `5cc0752a`, TREE-04B `d5a031b9` |
| **Session summary**: deterministic sections (brief, built/returned, disagreements, send-backs, fallbacks, tokens/time/reported cost by agent, unfinished, deliveries, sub-agents, left-running processes) | built | `sessions_turns.rs:925-964`; `flow-engine/src/session_summary.rs:104,196,424` |
| Files and lines changed | **missing** | Dropped by ruling until EPC-006 CHANGES reached dev (SUMMARY.md blocker 2). CHANGES is now on dev (`a81d73fa`), but `changes` is still always empty (`session_summary_routes.rs:11`) |
| "Write it as text" (prose from the orchestrator, marked as an agent's) | **missing** | Carried to EPC-011 ORCHESTRATOR (`:2133`) with no task. `SummaryView.tsx:627` only toggles a deterministic plain-text view; prose exists only for handovers (`handovers_routes.rs:40`) |
| Copy as Markdown, save as a file | built | SUMMARY-03; `SummaryView.tsx` |
| Shareable offline HTML report, parts can be left out, redacted | built | `session_summary_routes.rs:61-66`; `ShareableReportModal.tsx` |
| Pictures ("What it looks like") on the card review, the Summary and the report | **partial** | Shown in the UI. The report embeds none from the real writer: `tool_service.rs:1602` stores `text/plain` and `image_mime` (`session_summary_routes.rs:469`) refuses it, so the heading is empty and the preview still counts them (`:349`) |
| Carried in (EPC-005 PROVIDER): CLI version-change lines in the Summary | **missing** | No version-change data in `session_summary.rs` or SummaryView |
| **Round dashboard**: per-session pinned values, a line for numbers, a list otherwise | built | Mounted as a section in Summary (`SummaryView.tsx:777`, ruling G2 in §5.1); `RoundDashboardView.tsx` |
| Pin sources: output-contract fields, `report_kpi`, round tokens/seconds | built | `flow-engine/src/dashboard_pins.rs:126`; `tool_service.rs:1725` |
| Flow default pins; a session pins and unpins | built | `FlowDefaultPinsDialog.tsx`; `dashboard_routes.rs:54-55` |
| Pinned values kept for every round, unpinned for the last 20, backfill on a later pin | built | `dashboard_pins.rs:19,221,265` (+ test :604) |
| Brain state values as pins while the plugin is on (carried to EPC-010 STATE) | **missing** | STATE-01..05 has no pin task (`:2960`); no brain reference in RoundDashboardView or dashboard routes |
| **Project dashboard**: user tiles (pinned name or built-in measure) as BigNumber/Line/Bars/Table, cap 24 | built | `dashboard_routes.rs:357-376`; `ProjectDashboardTab.tsx` |
| Built-in measures incl. software ones and reported cost | built | `flow-engine/src/project_dashboard.rs:67,209` |
| Series split by kind/unit/version; a session's pins kept after unpin | built | `project_dashboard.rs:29,231`; session_measures |
| Filters by flow, trigger and time; CSV | built | `ProjectDashboardTab.tsx:326-340`; `/projects/{id}/dashboard/csv` |
| Home 30-day strip | built | `HomeOverviewPage.tsx:168-181`; `/dashboard/home-strip` |
| **Activity calendar**: multi-month heatmap on Home, metric switch (sessions, cards, tokens) | built | `ActivityCalendarSection.tsx`; `dashboard_routes.rs:700` |
| A day opens its list | built | `dashboard_routes.rs:701` |
| Companion table | built | `ActivityCalendarSection.tsx:191-195` |
| Plan share by day (carried to EPC-013 METER) | **partial** | The UI switch exists (`:21,51`), but no daemon code produces `ActivityFactKind::PlanShare` (grep finds 0 in flow-daemon), so it always reads "not reported", although METER is on dev |
| **Session comparison**: settings snapshot at launch, computed by the run path | built | `flow-engine/src/session_compare.rs:280-330`; `sessions_routes.rs:2138` |
| `GET /api/sessions/compare` for two sessions of the same flow | built | `sessions_routes.rs:340` |
| Compare page side by side; reachable from Home, sidebar and palette | built | `SessionComparePage.tsx`; `HomeOverviewPage.tsx:600`; `AppSidebar.tsx:161` |
| **Watch wall**: `/api/watch/active`, 12 tiles and an overflow list, live through `/ws/global` | built | `ws_routes.rs:79`; `watchWallStore.ts:9` |
| A tile opens its inspector | built | WALL fix `0c0ddc32` |
| Second screen: fullscreen, browser wake lock, Esc | built | `WatchWallPage.tsx:168-206` |
| Native OS keep-awake in Tauri | discarded (deferred) | Carried to EPC-020 PLATFORM, a proposed epic (`:3079`) |
| Sub-agent counts on tiles and in the header | built | INSIDE-08C `80f96d07` |
| Carried in (EPC-001 SCORE): performance cards on the wall | **missing** | No performance or score reference in `WatchWallPage.tsx` or `watchWallStore.ts` |
| **Sub-agent tracing**: per-CLI readers built from recorded streams (Claude, OpenCode, Codex, Antigravity); Pi and Hermes say they do not report | built | `flow-harnesses/src/classes/{claude,opencode,codex,antigravity}.rs` `parse_sub_agent_line`; `tests/fixtures/subagents/` |
| Custom agents report through `task_sub_started` / `task_sub_ended`; tokens counted once | built | `tool_service.rs:639-649`; INSIDE-02/06C |
| Process watch (2 s / 5 s / 200 settings, program name only); command line read on request | built | `process_command_routes.rs:74`; `insideApiClient.ts:44` |
| Storing the command line (cut at 300 characters) | discarded | Ruling: program name only (`STATUS.md:31`); INSIDE-05C/06G read it on request |
| Left-running processes marked, named in the Summary, ended by the orphans pass | built | `orphan_reaper.rs:242,778`; `sessions_turns.rs:952` |
| Views: graph count and frame, Inspector Inside tab, Timeline lanes, Replay, card history, wall | built | `InsideNodeFrame.tsx`, `InsideTabPanel.tsx`, `TimelineView.tsx`, `CardDetailDrawer.tsx`, `WatchWallPage.tsx` |

Count: 48 built, 4 discarded or deferred, 4 partial, 8 missing. 9 of the 12 open items are carry-overs or carry-ins between epics with no task row.

### Open follow-ups

| Item | Still holds? | Evidence |
|---|---|---|
| TIMELINE: `project_replay` silently ignores new SessionEvent variants | yes | `flow-engine/src/timeline_replay.rs:310,340` |
| TIMELINE: no replay frame kind for sub-agents; Replay reads `/inside` instead | yes | `timeline_replay.rs:248-249`; `ReplayView.tsx:67` |
| TIMELINE #3: timeline GETs read the whole event log with no cap | yes | `timeline_routes.rs:50-65` (loops through every page) |
| TIMELINE #5: TurnProgress events trigger no read of the ring | yes | no TurnProgress in SessionTurnLine or sessionStore |
| EXPORT (high): UTF-16 text zipped without redaction | yes | no UTF-16 or BOM handling in `session_export.rs` |
| EXPORT #5: every daemon env value used as a redaction needle | yes | `session_export.rs:404` `vars_os()` |
| EXPORT #6/#7: u32 clamp on zip sizes; bundle in the OS temp dir, no timeout, no `spawn_blocking` | yes | `session_export.rs:497`, `:338` |
| SUMMARY: pictures saved as `text/plain` never embedded in the report; empty heading | yes | `tool_service.rs:1602`; `session_summary_routes.rs:469,557` |
| SUMMARY: "What changed" from change sets now that CHANGES is on dev | yes | `session_summary_routes.rs:11` |
| SUMMARY: `clean` misses `HTTP://` and `//host`; modal names `report-<session>.html` | yes | `session_summary_routes.rs:95-99`; `ShareableReportModal.tsx:59` |
| SUMMARY: `aria-label` on Button is dropped (LANE-B-STATUS) | yes | `SummaryView.tsx:301` |
| COMPARE #7/#9: labels lack a start time, `onOpenSession` unused; clearing "With" keeps the old result | yes | `SessionComparePage.tsx:14,58-68` |
| COMPARE fix-check: shared repeat helper, swallowed errors, last-wins map | fixed | `session_compare.rs:285-320` (`planned_rounds`, `ok()?` leads to `settings_unknown`) |
| WALL: `connectedOnce` swallows the first connect | yes | `watchWallStore.ts:210-225` |
| WALL: comment says "ids only" although `output_summary` is carried | yes | `ws_routes.rs:207-208` |
| WALL: thinner live view (no reasoning, no follow for the 13th+ drawer) | yes | `watchWallStore.ts:103` ignores reasoning |
| PROJECTDASH: tile-cap race (count and insert are separate statements) | yes | `dashboard_routes.rs:544` |
| PROJECTDASH #9: Remove on every tile with no confirmation | yes | `ProjectDashboardTab.tsx:246,371` |
| PROJECTDASH #10 / CALENDAR #3: one failing store makes the strip or calendar answer 500 | yes | `dashboard_routes.rs:796-798` (`?` per store) |
| CALENDAR #1: a deleted session's deliveries still count in the day | yes | `deliveries` not cleared in `sessions_db.rs` `delete_session` (:1324-1348) |
| PINS: `default_pins` byte caps not aligned in flow_configs | yes | `flow_configs.rs` `validate_default_pins` has no byte caps |
| PINS: `AGENT_TOOL_NAMES` as an exhaustive mapped record | fixed | `invocationsApiClient.ts:18` |
| STATUS backlog: two open-session WebSockets (LIVE-06) | yes | `spec003ApiClient.ts:880` (`/api/sessions/{id}/ws`) and `eventStreamClient.ts:449` (`/ws/sessions/{id}`) |
| STATUS backlog: Claude repeated per-block usage; Codex resumed token baseline (INSIDE-03); live activity on standalone workbench runs | open (not re-verified) | `STATUS.md:39` |
| CONSUMPTION review BLOCK (4) items touching 012 (06B two queries per invocation; partial sub-agents not counted as not reported) | not on dev yet | On `feature/EPC-013-CONSUMPTION`; the fix round is pending (`reviews/CONSUMPTION.md`, ruling 2026-12-26) |
| Carry-overs with no task: summary prose (ORCHESTRATOR), chat live header (CHAT), plan share (METER), Brain pins (STATE), catalog cost in Summary, Project dashboard and sub-agents (PRICING) | yes | `IMPLEMENTATION_PLAN.md:2132-2133, 2208-2212, 2960`; no matching code |

## EPC-015 Asset production

On `dev` since `474d0a95` (merge of `epic/EPC-015-asset-studio`; fix round `1fd15876`). Tracker: all 74 rows of ASSET, ASSETPATH, ART, MEDIA and STUDIO are ticked (IMPLEMENTATION_PLAN.md:3404-3408). FTR-ENGINE and FTR-ASSETTOOL are discarded as features (§4, IMPLEMENTATION_PLAN.md:593-594). §5 (l.748) rules that scenes open in their own browser tab, that local picture generators outside the harnesses are out of scope, and that local Library MCP tools stay in scope. Paths are relative to the repo.

| Feature / capability | Status | Evidence |
|---|---|---|
| **Asset workers (FTR-ASSET)** | | |
| Asset worker is a kind of CLI agent, fixed once saved | built | `flow-contracts/src/assets.rs:232` AssetWorkerConfig; `flow-engine/src/asset_worker.rs:49` immutable_agent_kind, called at `flow-daemon/src/projects_routes.rs:2123`; `packages/nodes/src/AssetWorkerFormSection.tsx` |
| Ways (template, code, picture, tool, by hand); output path required to save | built | `assets.rs:60` AssetWay; `assets.rs:236` output_path is not an Option; `AssetWays::new` refuses an empty list (`assets.rs:77`) |
| Asset tools go only to asset workers (list/fill_template, make_picture, ask_for_picture, save_asset) | built | `asset_worker.rs:150` asset_tool_grants, used at `agent_executor.rs:429`; `tools.rs:479-483`; `tests/asset_tools_integration.rs` |
| Tries (3 by default), up to 4 candidates, director takes one, others kept | built | `assets.rs:105` CandidateCount; `asset_worker.rs:298-389` TryDecision/choose/retake; `asset_tries_db.rs` |
| Five shipped templates plus the user's own; palette fills colour fields | built | `definitions/asset-templates/{icon,button,tile,banner,sprite_sheet}.json`; `flow-daemon/src/asset_templates.rs`; `asset_tools.rs:445` bind_template_palette |
| Code-made scene shown live (reshaped: opens in a sandboxed tab of its own) | built | `scene_routes.rs:48` `/sessions/{id}/assets/{asset_id}/scene/{*path}`; `AssetsView.tsx:147` |
| Picture way through the agent's own CLI (Antigravity/Nano Banana) | built | `flow-harnesses/src/classes/antigravity.rs:75` asset_generation; `asset_tools.rs:494-546` make_picture |
| Node/card show the asset-worker mark, the ways and an asset count | built | `packages/nodes/src/AgentCard.tsx`; `SessionGraphView.tsx:2620` assetCount |
| Engine edits a picture from a pinned comment | discarded | needs an engine (FTR-ENGINE, §4) |
| **Asset collection (FTR-ASSETPATH)** | | |
| Output path with {way}/{card}/{round}/{agent}; tools write below it only | built | `flow-engine/src/asset_paths.rs:151-155`; `asset_tools.rs:349` OutsideOutputPath |
| A file left outside the output path is a bad output and gets one retry | built | `flow-engine/src/asset_collection.rs:195`; `output_checks/mod.rs:1251` |
| Override layers (agent form, flow node, project, session start); start dialog shows the path | built | commit 513d6d6b (ASSETPATH-05D); `NewSessionModal.tsx:1276` AssetOutputPathOverride; `StepInspectorDrawer.tsx` |
| Folder asset paths and largest file (50 MB unless in LFS); "outside asset paths, Add to asset paths" | built | `asset_catalog.rs:143-153` FolderAssetRules; `asset_collector.rs:253,368` LFS limit; `OutputPathField.tsx:121-134` |
| New binary file outside the asset paths stops the card's merge | built | `session_driver.rs:12599` stray_asset_findings; `tests/asset_rules_integration.rs` |
| Metadata: kind from bytes, measures read by the app, line, how it was made, versions, candidates, source/preview | built | `flow-engine/src/asset_probe.rs`, `asset_measures.rs`; `asset_catalog_db.rs`; `asset_catalog.rs:136-139` |
| Next agent's brief lists the files the agents before it made | built | `agent_executor.rs:1389` assets_brief_part (ASSETPATH-04I) |
| `assets` field type in contracts | built | `DataFieldType::Assets` (`flow-contracts/src/studio.rs:141`) |
| Choice between two binary versions in a waiting delivery | discarded | epic "Changes and decisions": REMOVE, cut in M9 |
| **Picture generation (FTR-ENGINE)** | | |
| Settings ▸ Asset engines (Gemini/OpenAI/A1111/command), Try it, "what leaves the machine", engine prices | discarded | §4 IMPLEMENTATION_PLAN.md:594 (HC2); §5 l.748: no local generators outside the harnesses |
| By hand: "Make this picture" in Needs you, watched folder, upload/pick, run waits (also under YOLO), "by hand" with prompt | built | `picture_requests_routes.rs:60-74`; `PictureRequestDialog.tsx`; `home/pictureWantedRow.test.tsx`; `tests/picture_requests_runtime_integration.rs:215-228` (YOLO on) |
| No way to make pictures: start dialog names the maker and turns it off | built | `session_engine/availability.rs:41` NoPictureMaker; `sessions_routes.rs:1373` |
| Picture ceilings (per session, per day) | missing | carried over from PRICING (IMPLEMENTATION_PLAN.md:2803) with no row; nothing in `crates/` or `packages/`; the §5 question at l.2217 has no answer |
| **Media review (FTR-MEDIA)** | | |
| Before/after with a slider; new and removed files marked; sound and video play | built | `inspectors/src/outputs/MediaCompareSlider.tsx`; `media_routes.rs:61` diff-pair (Added/Modified/Removed); MEDIA-03C Range routes |
| Comments pinned to a point or box, or to a moment of sound/video; the send-back brief carries the place | built | `flow-engine/src/media_review.rs:111-253`; `MediaPinOverlay.tsx`; `CardMediaDiffBlock.tsx` |
| Take another candidate with no regeneration (no CLI, no note) | built | `media_routes.rs:53,96-100` (`pick_takes_no_note`); `session_driver.rs:4922` swaps_first; `tests/media_swap_two_steps_integration.rs` (D1) |
| Assets tab: tile wall (group, kind filter, whole tree), detail with versions, candidates, usages, "Use as reference" | built | `AssetsView.tsx`; `AssetDetailModal.tsx:167`; `asset_catalog_routes.rs:53-56` |
| Thumbnails on card history (with prompt), node panel, Summary, frame "N assets", handover drawer | partial | `CardReviewPanel.tsx:45,220`; `NodeAssetThumbnails.tsx`; `HandoverDrawer.tsx:124` draws raster only, **no SVG thumbnail** |
| Shareable report has small pictures and names large files it leaves out | partial | manifest route `media_routes.rs:57`, used only in the Summary's markdown (`SummaryView.tsx:247`); `ShareableReportPart` (`sessions_turns.rs:1159`) has **no Assets part** |
| Vision: warning at save and in the start dialog; agent gets pictures as readable paths | built | `flow_validation.rs` / `launch.rs` reviewer_model_lacks_vision; `run_media.rs` `runs/<id>/media/` |
| "Show in folder" on asset detail and review | missing | deferred to EPC-020 PLATFORM (IMPLEMENTATION_PLAN.md:3081), but no PLATFORM-01..05 row names it; nothing in `AssetDetailModal.tsx` |
| Pasted screenshots in preview comments go to the store (EPC-008 said this "waits for FTR-MEDIA", l.741) | missing | `PreviewControlsPanel.tsx:164`: neither caller (`TurnView.tsx:1034`, `CardReviewPanel.tsx:377`) passes `uploadAttachment`, so the link is a made-up `/api/assets/<hash>` (lane-b B4-merge #8) |
| **Art direction (FTR-ART)** | | |
| Project ▸ Art direction: style, ordered palette, avoid, sizes, references; empty by default | built | `canvas/src/workspace/ArtDirectionTab.tsx`; `art_direction_routes.rs:63-80`; `flow-engine/src/art_direction.rs:55` |
| Every asset agent gets it in its brief; a session keeps the version it started with | built | `art_direction.rs:260` art_direction_part; `session_driver.rs:617,1981` |
| References reach pictures and runs (`runs/<id>/art/` read-only); palette goes to templates | built | `art_direction.rs:429` references_for_picture (used at `asset_tools.rs:527`); `run_art.rs`; `asset_tools.rs:445` |
| "Use as reference" from the Assets tab | built | `AssetDetailModal.tsx:167`; route `…/references/from-asset` |
| A later change says how many assets were made before it | built | `art_direction_routes.rs:396-402`; `ArtDirectionTab.tsx:239` |
| **External art tools (FTR-ASSETTOOL)** | | |
| Cloud art tools that need keys; costs; "what it may do" and safer-mode notes on the Library card | discarded | §4 IMPLEMENTATION_PLAN.md:593 |
| Tool way: director drives a local Library MCP tool; save_asset with source and preview; send back starts from the source | built | `asset_tools.rs` save_asset; `asset_catalog.rs:136-139` source_path/preview_file; `tests/studio_templates_integration.rs:564` |
| One run at a time per tool; time in line is not run time | partial | engine and daemon built (`concurrency_queue.rs:14-17,241`; `run_manager.rs:4321`; `tests/concurrency_limits_integration.rs`), but **the Library UI cannot set it**: `LibraryPage.tsx:106-110` never writes `one_at_a_time` |
| Known asset tools (Blender, Aseprite) listed and added from the Library | partial | the shipped makers need ids `blender-mcp`/`aseprite-mcp` (`agt_studio_model_maker.json:27-28`), but the Library UI creates `local-mcp-<name>` (`LibraryPage.tsx:107`) and no catalog entry ships, so Tool assets stays off unless settings JSON is edited (the test sets ids through the API, `studio_templates_integration.rs:308`) |
| Start checks that the tool's program is there | built (reshaped) | `library_probe.rs:1-3,56-100`: checks for the executable and never starts it, which falls short of the spec's "tool answers" |
| **Studio examples (FTR-STUDIO)** | | |
| Image assets: three makers side by side, router by way, default "all", PNG copy when a renderer exists | built | `definitions/flows/tpl_image_assets.json:7,90-93`; `tests/studio_templates_integration.rs:470` |
| Tool assets (Model maker on Blender, Sprite maker on Aseprite) | built | `tpl_tool_assets.json`; test `:564`, with a fake MCP (see the Library-id gap above) |
| Game dev: art cards by tag go to Image assets, QA send back, Tool assets node | built | `tpl_game_dev.json:106,230`; test `:587` |
| Game studio chain (Art, Game, Launch) and the loop version (2 passes max) | partial | `tpl_game_studio.json:80-125`, `tpl_game_studio_loop.json:61`; tests `:651`, `:695`. Missing from the spec: the break rule `dev.status == "stopped"`, and Launch does not get the art pictures (only `{team-game.handover}`, l.120) |
| Start dialog: given values, readiness of each way, nodes turned off with a reason, unreachable starts refused | built | `availability.rs:35,165`; `StudioLaunchReadiness.tsx` |
| Compare two sessions' assets side by side (way, measures, time, cost) | built | `AssetComparisonStrip.tsx`; `pages/SessionComparePage.tsx` |
| Handover exports tree assets; files outside the repo are staged under `handover/<child>/` | built | `handover_assets.rs`; `tests/studio_handover_integration.rs` |
| Opt-in "real-assets" smoke run on real CLIs | missing | §5 question (IMPLEMENTATION_PLAN.md:2806) has no answer; no target in the repo |
| **Carried over into EPC-015** | | |
| Dashboard asset counts by way (from CONSUMPTION) | missing | IMPLEMENTATION_PLAN.md:2802; no asset term in `consumption_db.rs`/`consumption_routes.rs` on `feature/EPC-013-CONSUMPTION` |
| Automatic product screenshots during Integration (from EPC-008) | missing | IMPLEMENTATION_PLAN.md:2801; no capture code in `crates/flow-daemon/src` |
| Candidates and pins across nested trees (from NESTED) | built | MEDIA-03C `?tree=true`; `nestedMediaAssets.test.tsx` |

### Open follow-ups

| Item | Still holds? | Evidence |
|---|---|---|
| Review 11: catalog path/file name and upload label kept unmasked; check that the EPC-018 list names them | yes | `asset_catalog_db.rs:236` `MASKING:`; `picture_requests_routes.rs:333-340`; the comment at `asset_catalog_db.rs:117` still waits for MASKING, which is merged (tracker l.3392) |
| N2: diff pair says "modified" with identical bytes from another session | yes | `media_routes.rs:537-544`: no hash compare against `previous_asset_version` |
| N4: artifact route does not stream (reads the whole blob, no Range) | yes | `artifacts_routes.rs:106-110` `tokio::fs::read`; the CORP/nosniff half is fixed (`:134-141`) |
| N5: origin guard probably refuses `<img>` in desktop dev mode; check in a browser | yes (not checked) | `routes.rs:1622` case "same-site GET without Origin" refused |
| Browser check: shareable HTML report has no Assets part | yes | `sessions_turns.rs:1159-1166` |
| Browser check: SVG thumbnail in the handover | yes | `HandoverDrawer.tsx:124` raster only |
| F6 note: the detail still says "Not reported" | yes | `AssetDetailModal.tsx:183` |
| F3: a dialog inside a transformed ancestor would be clipped | yes (none seen) | fixed with `m-0`, not a portal (`ShadcnOverlays.tsx:329`) |
| D1/D2/N3 and review 1-10, B1-B3, F1-F7 | fixed | commits 9f185aad, e906324d, 77242aad, fbdfb644 and the round in `1fd15876` |
| STATUS backlog: untaken CAS sweep (never-taken candidate blobs) | yes | STATUS.md "Small Line A backlog" |

## fix/audit-risky review
# fix/audit-risky review (reviewer, Fable, 2026-12-26) — BLOCK (1)

Branch `fix/audit-risky` at cff7c37e against `dev` (merge base f1bc108c), 44 files, +599/-230.
Seven of the eight items do what the rulings ask. Item 3 leaves its defect reachable in an
ordinary state, shown by a run.

## Blocking (1)

### B1. Item 3: the guard reads the session's status, and a round that is running often reads `NeedsYou`

- `crates/flow-daemon/src/sessions_routes.rs:6713` (`refuse_while_running`, called at :6599 and :6657)
  refuses only `Running | Pausing`.
- `crates/flow-daemon/src/sessions_db.rs:290-299` (`compute_session_status`) returns `NeedsYou` as
  soon as one card is in Human review or Blocked, or one turn waits for the user, before it looks
  for a running turn. So with two cards in a round and a human review gate (the standard team flow
  without YOLO), the session reads `NeedsYou` from the moment the first card reaches its gate,
  while the second card's CLI still runs.
- `packages/canvas/src/session/TurnView.tsx:160` offers "Revise spec" whatever the status.

Failing case, run on the branch (fake CLIs, a session linked to a spec, `cards_by: user`, cards A
and B chosen for round 1, card C in Backlog written by the Product Manager and depending on B):

| State | `POST /api/sessions/{id}/spec/revise` `{reset_cards: true}` |
|---|---|
| A and B both at work, status `Running` | 409 `session_running` (as wanted) |
| A at its gate (Human review), B In progress, turn "3 Implementation" `Running`, status `NeedsYou` | **200**, `replaced_card_ids: [C]`, all five turns reopened, spec version 1 to 2 |

Right after the 200, with B's run still live: C is gone from the session, every turn is `Pending`.
Then the driver ran "1 Spec" and "2 Planning" again while "3 Implementation" still held A and B;
Planning made K-1, K-2, K-3, and three gates were open at once (two card gates and the card
selection). This is the defect the audit named (cards removed and turns reopened behind a round
that is running), in the state a user is most likely to act in, because the session is asking for
them. The ruling says "while the session's driver is running a round", not "while the status is
Running".

What a fix needs: refuse while the driver still has card or step work that has not settled,
whatever the status says. In the probe the signs were a turn in `Running` and a card in
In progress or To test under `NeedsYou`; `BlockedNeedsYou` (YOLO holding cards) reads the same
way and was not probed. Take care that a paused session and a session waiting only at gates stay
revisable (the test `a_spec_revision_is_refused_while_the_session_runs_and_taken_when_paused`
must keep passing). Add the case above as a test.

The probe source is at `/private/tmp/claude-501/s/168256980452/scratchpad/risky-review-probe.rs`
(trimmed of its event dump after the run; it appends to `card_review_integration.rs`).

## Per item

1. **Gate round (PASS).** `gates_routes.rs:109-129`: a `round` that differs from
   `session.current_round` answers 409 `gate_round_stale` with nothing changed; absent, not
   checked. `sessionStore.ts:2140` treats it as `stale`, then reloads gates and session, so a
   refusal cannot repeat. Test `an_approval_is_taken_once_and_stop_here_ends_the_session` passes.
2. **Verdict words (PASS, as ruled; see follow-ups 1 and 2).** `verdict_data.rs:86`. Read:
   "Approved.", "approved!", "APPROVED", "LGTM!" with reasons on later lines, "Approved:" alone on
   line 1. No verdict now: "APPROVED - looks good", "Approved: all good", "Approved, with notes",
   "Rejected: X" (all four were read on dev). "**Approved**" is no verdict on dev and on the
   branch. I found no answer that flips from approval to rejection or back. The no-verdict path
   does not stall: a session verdict step gets one repair and then fails as invalid output; a
   loop goes on to its cap (3 or 5 in the shipped flows) and ends not passed; an approval router
   takes its false branch. Every shipped prompt in `definitions/` asks for "the bare word approved
   or rejected on its own line" (the starter reviewer asks for JSON), so shipped flows comply.
3. **Spec revision while running (BLOCK, B1).** The single `remove_cards`
   (`session_driver.rs:9566`) is used by all three callers, as ruled.
4. **Returned before it started (PASS).** `session_driver.rs:3604`: `CardMoved` Backlog to
   Backlog, reason Returned; no schema step. Readers checked: the driver's rebuild (fix notes,
   moved this round, returned set), `retry_merge`, the merges reader, `stored_round`,
   `column_durations`, `round_selection`, timeline and replay, and `BoardView.slideIn` (already
   skips a move with `from === to`). None breaks; the timeline gains one "moved to Backlog" entry.
   The test covers a daemon restart.
5. **Long prompt as a file (PASS on the three points).** `replay_keys.rs:301`, called at
   `executors/agent.rs:424`. The prompt is replaced only when it is the operand right after `--`
   and there is no stdin; the short line stays that operand and starts with "Your task is long",
   so it is never an option. The file name is the constant `task-prompt.md` under the run's
   scratch folder from `WorkspacePaths`, staged by the runner's existing path check. The daemon's
   later edits of the prompt (assets made before, asset worker) also reach scratch file contents.
6. **Branch name taken (PASS, limit acceptable).** `sessions_routes.rs:4148-4157`, 422
   `card_branch_taken` naming the other card, nothing stored. A card's code cannot be edited
   (`UpdateSessionCardRequest` has no code), so creation is the only user path.
7. **Read-only folder status (PASS, limit acceptable).** `subflow_driver.rs:412`, `:612-663`,
   `:818`. Only a moved head or a changed set of porcelain lines refuses. Optional field, old
   links still read.
8. **`clear_qa` (PASS).** `session_driver.rs:7391`: both flags cleared; test passes.

Across the batch: no GET handler changed; no `Cargo.toml`, `package.json` or lock file in the
diff; no `unwrap`, `expect`, wildcard arm or `unsafe` in added source lines; bindings in sync.

## Checks run (scratch worktree, fake CLIs only)

| Check | Result |
|---|---|
| `cargo test -p flow-engine --lib` (verdict, card loop, long prompt, replay keys filters) | 26 passed |
| `cargo test -p flow-daemon`: `card_review_integration` (send-back filter), `human_gates_integration` (approval filter), `card_routes_conflict_integration` (all), `cards_board_integration` (two new tests), `team_handovers_integration` (read-only filter) | all passed |
| `cargo clippy -p flow-contracts -p flow-engine -p flow-harnesses -p flow-daemon --all-targets -- -D warnings` | exit 0 |
| `export-types --check` (Specta) and `sync-definitions.mjs --check` | exit 0 |
| `tsc --build` | exit 0 |
| `oxlint --type-aware` | exit 0, no findings |
| `vitest run` on the seven changed test files | 77 passed |

Not run: the full `cargo test --workspace`, the full UI suite, `gate.sh`, any real CLI.

## Follow-ups (not blocking)

1. **Item 2, the engine's own words do not state the rule.** The repair message "The verdict
   could not be read: answer approved or rejected first." (`session_engine/state.rs:1096`,
   `card_reviews_routes.rs:523`) and the composed line "a verdict: pass or fail, with the reasons"
   (`prompt_composer.rs:415`) both invite "Pass: the change meets the criteria" or "Approved. All
   good." on one line, which dev read and the branch does not. A user's own checker that relies on
   these lines then fails its step after the repair. Say "the single word approved or rejected on
   the first line, reasons below" in both. Small enough to ride with the B1 fix.
2. **Item 2, loops have no repair.** An unread approval ("APPROVED - looks good") sends the
   builder back with the approving text as its finding, up to the cap, then the card is not
   passed. Consider one repair of the checker, or a finding that says the verdict was unreadable.
3. **Item 5, what the limit leaves.** `--prompt=` (agy) and `--query=` (hermes) still carry a
   long prompt in the argument; so do the coordinator and builder runners and consults. The
   12,000 characters count the whole prompt (role, pinned context up to 96 KiB, task), so for
   Codex and OpenCode the file is now the usual route with pinned context. The same scratch
   folder already carries long handoffs, but one real run of each CLI (with the user's yes) should
   confirm both read the file, OpenCode in particular since the file is outside its folder.
4. **Item 6, what is not checked.** Cards an agent syncs (`apply_card_drafts`,
   `sessions_routes.rs:5490`). Codes that differ only by case (`K-1`, `k-1`) on a file system
   that ignores case. An issued code: after a typed `C 5`, the create without a code that reaches
   `C-5` answers 422 on a field the user left empty, and as I read `next_card_code`
   (`sessions_db.rs:496`) so does each one after it; let it skip a candidate whose branch is taken.
5. **Item 7, what the limit leaves.** A child that edits a file already modified or untracked at
   its start is not seen (the line is the same). A restart copies the link (`subflow_driver.rs:738`),
   so attempt 2 is compared with attempt 1's start: right for a stray change attempt 1 left, but
   the user's own edit between attempts is blamed on the child. The lines are kept in the session
   JSON and go out on the wire; a folder with many untracked files makes every session read
   larger. A digest per line would do.
6. **Item 1.** The UI sends the round its store holds at the click, so the guard catches a client
   whose store is behind, and a client behind the other way sees one "stale" notice and recovers.
   Fine as a server contract; say so in the field's doc.
7. **Item 3.** The check inside the retry loop (`:6657`) comes after the new spec version is
   written (`:6646`), so a 409 from there leaves a spec version the session never took.
8. **Item 4.** The doc comment on `return_card` (`session_driver.rs:3551-3552`) still says "no
   column change and no `CardMoved`".

Ruling: one fix round, .worktrees/_orchestration/briefs/AUDIT-RISKY-2.md (B1 by the driver's state, the check before the version write, verdict words strong/weak, the repair wording, case-insensitive branch codes incl. agent-synced, the doc comment).
