# SEEN review (reviewer, Fable, 2026-12-26) — BLOCK (1 fix)

## What I read and ran

Reviewed `dev...662eb121` (feature/EPC-021-SEEN: SEEN-01, 02, 02B, 03; 47 files, +1900/-58) by reading the whole diff, with the code around each change at the tip, against the briefs of SEEN-01, 02 and 03, `RULES.md`, `DESIGN.md` §2 and the rulings given. `brief.py` has no row for SEEN-02B, so I checked it against the orchestrator's ruling (origin `PluginSkill`, source `<plugin>/<skill>`, prompt bytes unchanged).

Run in a scratch worktree at `662eb121` (removed, with `target/wt-SEEN-REVIEW`), all passing:
- `prompt_parts_integration` (1) and `get_readonly_integration` (3).
- The engine's `prompt_accounting` (3) and `library_inject` (6) unit tests.
- The daemon's unit tests `a_store_at_49_from_dev…`, `…_56…`, `…_61…`, `…_62…`, `an_off_plugin_leaves…byte_identical` and `plugin_skill_labels…bytes_unchanged` (6).
- The Specta check (`export-types … --check`) and `sync-definitions.mjs --check`.
- `promptPartsPanel.test.tsx`, `promptSourcesPanel.test.tsx` and `usageView.test.tsx`.
- A trial merge of `dev` into the tip (`git merge-tree`): clean.

"Probe" marks a reviewer's probe test (not kept). There were eight: a full flow run with fake CLIs (a Claude agent and a Codex agent), three against the store and routes, one engine unit test, one store upgrade from 63, one against the TypeScript client and one against the two panels.

Not run: clippy, the TypeScript build, oxlint, the whole UI suite and a browser check (the gate and the epic check do those).

## Blocking

1. **With Codex, OpenCode or Antigravity, every attached skill, rule and plugin skill is counted twice, the second time as "Flow step".**
   - **Failing case (probe):** one agent with a library skill and a rule attached, a one-step flow whose template is `Execute {{brief}}`, run once as a Claude agent and once as a Codex agent. The CLI received the skill's text once in both runs.

     | Row on screen | Claude | Codex |
     |---|---|---|
     | Agent | 9 | 9 |
     | Project (two rows) | 9 + 128 | 9 + 128 |
     | Library skill `no-secrets` | 13 | 13 |
     | Library skill `rust-discipline` | 26 | 26 |
     | Flow step | 4 | 55 |
     | Total | 189 | 240 |

     The Codex run's stored `MainTemplate` part reads `Rule "no-secrets": … Skill "rust-discipline": … Execute {{brief}}`. Flow step reads 23% of the prompt where the step's own text is 2%.
   - **Why:** these three CLIs have no system prompt (`codex.rs:70`, `opencode.rs:62`, `antigravity.rs:70`).
     - The injection puts the skill sections into `task_prompt_prepend` (`library_inject.rs:673`), and `run_manager.rs:4721-4726` puts that in front of the node's template.
     - `refresh_main_parts` copies the template, with that text, into the `MainTemplate` part (`agent_executor.rs:317`, called at `run_manager.rs:2387`).
     - The composed system parts still list every skill (`run_manager.rs:4554`, `:4571-4573`, set into the plan at `:2499`), although the system prompt that is sent leaves them out (`exec_skills`, `:4607`).
     - `measure_prompt_bundle` counts both (`prompt_accounting.rs:53-74`).
   - **What it breaks:** on `dev` this was a text shown twice in the inspector. SEEN makes it the numbers. The total is too high by the size of the skills. A plugin's skill shows its cost under "Plugin skill" and again inside "Flow step", so D-086 ("the cost of a plugin is visible") does not hold for half the CLIs. The session's "Prompt sources" in Usage sums the same rows, and session step runs take the same path (`run_manager.rs:2387-2499`).
   - **Fix:** each text is in the record once. Keep the skill parts with their labels and keep the injected text out of the `MainTemplate` part. This touches the record only; the command line stays as it is.
   - **Test to add:** a fake CLI of a class without a system prompt, with one library skill and one plugin skill. The skill's text is in the recorded parts once, and the total equals that of a Claude-class run of the same agent.

## Take with the fix round

2. **`runParts` fails on every answer the daemon gives** (`promptPartsClient.ts:97-100`).
   - `GET /api/runs/{id}/prompt-parts` answers an array (`invocations_routes.rs:105-130`); the client parses it as one record.
   - Probe: a fetch that answers `[one]` rejects with "Expected object for prompt_parts".
   - It has no caller and no test, and its comment ("the node's latest invocation in the run") says something the route does not do.
   - Acceptance 1 of SEEN-03 names this route, so parse the array and return the last one, with a test. Otherwise remove the method.

3. **`prompt_parts.model` is stored unmasked** (`prompt_parts_db.rs:97`).
   - Probe: a plan whose model is a key-shaped string. `prompt_parts.model` holds the key; `usage_records.model` of the same run holds `[secret removed]`. `invocation_usage.model`, `meant_model` and the agent snapshot are masked too.
   - A model like that is refused when an agent or an override is written, so I found no way to cause it through the API. It is a gap in the second line of defence, not a leak I could cause.
   - Fix: `.bind(w.model.map(mask_secrets))`. The feature's "no key in any row" check concatenates `model` but never puts a key there; add one.

4. **The node drawer shows "Prompt by source" on every node, also one that can have no prompt** (`NodeInspectorDrawer.tsx:789`).
   - `LazyInspectorHost.tsx:611` always passes a loader.
   - Probe: a Start node in a flow that never ran shows the panel with "No prompt parts are recorded for this run yet."
   - Fix: show it for agent nodes only, as `ToolCallsPanel` just above it is.

5. **"Estimated" is said sixteen times for a prompt of eight parts, in the warning tone** (`PromptSourcesPanel.tsx:123-125`, `:142`, `:161`, `:173`).
   - No tokenizer is registered in the product: the only `impl PromptTokenizer` are in tests, `DefaultHarnessRegistry` keeps the default `prompt_tokenizer`, and no shipped definition names one. So every row of every prompt is estimated.
   - Probe: eight estimated parts render 15 badges plus the total line.
   - An estimate is not a warning, and `DESIGN.md` §2.2 asks for calm surfaces.
   - Fix: say it once, on the total line (it already does). Put a badge on a row only when rows differ, in the neutral tone. In Usage, add "estimated" to the section's total line (`UsageView.tsx:101-103`) and drop the row badges the same way.
   - This needs the orchestrator's yes: acceptance 2 of SEEN-03 asks for a badge on every part.

6. **The summary reads the whole table into memory, and three of its four indexes serve no query** (`prompt_parts_db.rs:155-179`, `invocations_routes.rs:142-178`, `epc021_prompt_parts.sql:27-29`).
   - Each filter is written `(?N IS NULL OR column = ?N)`. `EXPLAIN QUERY PLAN` gives `SCAN p USING INDEX sqlite_autoindex_prompt_parts_1` whatever is asked. `idx_prompt_parts_session`, `_agent` and `_created` are never used; only `idx_prompt_parts_run` is.
   - Every matching row becomes a Rust value, and the rows of all stores are held together before they are summed.
   - Usage asks with `session_id` only (`UsageView.tsx:85`), so each re-read scans the store of every known project.
   - Probe (debug build, one store, 1,000,000 rows from 100,000 runs, 235 MB):

     | Request | Time |
     |---|---|
     | Summary, no filter | 6.5 s |
     | Summary by agent | 6.5 s |
     | Summary of one session of 1,000 runs | 255 ms |
     | Summary with `days=30`, nothing in range | 195 ms |
     | Run route | 2.9 ms |

   - No screen asks without a session today, so this does not block.
   - Fix: sum in SQL (`GROUP BY source, origin_item`), build the `WHERE` from the filters that are present (or drop the three indexes), and send `project_id` from Usage.

7. **Two plugins whose skills share a name are both labelled with the first plugin** (`library_inject.rs:389`).
   - The owner is looked up by name.
   - Probe: skills named "Notes" of `plugin-a` and `plugin-b` come out as `plugin-a/Notes` twice, so `plugin-b`'s cost is shown under `plugin-a`.
   - Rare, but it is the attribution D-086 is about.
   - Fix: carry the owner with the skill instead of finding it by name.

## Follow-ups

8. **In a plain flow run, "Flow step" counts the template with its slots, not the text sent.** Probe: the stored part is `Execute {{brief}}` (4 tokens); the CLI received the Input node's text in its place, and that text is in no part. This is how the record was before SEEN, and the count inherits it. A long spec handed in through a slot would be the largest part of the prompt and is not on the screen. In a session run the brief, the card, pinned files and plugin context are parts of their own (`agent_executor.rs:1019-1113`), but text handed through a slot (`with_handed_text_slot`, `:1006`) may not be. I did not measure a session run; check it with one.

9. **Two panels and three sets of words for the same parts (needs a ruling).**
   - The run inspector lists the parts in "Prompt parts" with their texts, then again in "Prompt by source" with their tokens (`InvocationInspectorDrawer.tsx:332-339`). The node drawer does the same with "Prompt sources" (`NodeInspectorDrawer.tsx:788-789`).
   - The same part is "Main template" in the first panel and "Flow step" in the second; "Skills & rules" becomes "Library skill"; "Runtime footer" becomes "Runtime context".
   - "Prompt sources" means texts in the node drawer and token shares in Usage.
   - Calmer: keep the shares as the new panel and put each part's tokens on its row in the existing one. Acceptance 2 of SEEN-03 asked for the second list, so this is the orchestrator's call.
   - In Usage the list has one row per source and item (each agent twice, each skill, each file), which is not compact in a session with many agents. Group by source there and keep items only for the two plugin sources.

10. **The screen does not say what the count covers.** It covers what Prometheon put in the prompt. The CLI adds its own instructions, tools and the files it reads, so the total sits beside a much larger "input tokens" that the CLI reported, with nothing to tell the two apart. One quiet line under the total would do.

11. **For Line A (RETENTION):** deleting a session leaves its `prompt_parts` rows, as it leaves its `invocations` rows. Probe: 5 rows left, and the summary by agent still counts the run. The purge must delete `prompt_parts` with the invocations. A row without an invocation counts as "not a demo run" for good (`LEFT JOIN`, `prompt_parts_db.rs:161-162`).

12. **Code without a caller, and columns nobody reads.**
   - The `Counted` path, `HarnessModelDef::tokenizer`, `HarnessRegistry::prompt_tokenizer` and `tokenizer_id` have no caller in the product. The ruling on SEEN-01 accepts this; it is listed so it is not forgotten.
   - `project_id`, `model` and `char_count` are written and never read.
   - `sync-definitions.mjs` does not check the type of `tokenizer`, and `parseHarnessModelDef` drops it.
   - A registry that returns a tokenizer whose `id()` differs from the name asked for would store "counted by X" on parts that were estimated (`invocation_runner.rs:2079-2084`).

13. **The "Plugin tools" paragraph** (a CLI without MCP, `library_inject.rs:670`) has no owner, so it stays a "Library skill" named "Plugin tools". It is plugin cost shown under the library.

14. **Small things.**
   - The empty line "No prompt parts are recorded for this run yet." is also what an old run (`recorded: false`) and a failed read show (`PromptSourcesPanel.tsx:157`, `:197`). For an old run "yet" is wrong.
   - Agent and project names are set in `font-mono` (`:138`, `:171`); `DESIGN.md` §2.1 keeps mono for ids, slugs and paths.
   - The shares use `toLocaleString()` while the line above them in Usage uses `formatTokensInteger`.
   - `created_at_ms` is the wall clock (`invocation_runner.rs:2090`) while `days` is cut with the trigger clock (`invocations_routes.rs:148`).
   - The watch wall's run drawer gets no loader, so the panel is left out there.
   - No test is named for the step from 63 to 64. The tests of older stores cover it by shape and my probe passed; ten lines would pin it.

## Passed

- **Storage (HC8).** The table is made only by `run_workspace_migrations` (`db.rs:1551-1553`). Nothing goes to `state.db` or to `FLOW_DATA_DIR`.
- **Migration.** Step 64 is one additive `CREATE TABLE` with its indexes; no comment line holds `;` or `ADD COLUMN`. Probe: a store at 63 with a row of its own reaches 64, has the shape of a new store, keeps its row, and a second pass changes nothing. The upgrade tests from 49, 56, 61 and 62 end at 64 in the new shape. No other branch claims 64 yet (RETENTION is at 63); the second to land takes 65.
- **A GET never writes.** The three routes are in the GET audit and it passes. They open stores through `WorkspaceStores::lookup`, which opens read-only (`workspace_stores.rs:616-648`). Probe: a read-only open of a store at 63 is refused as outdated and leaves the file's bytes unchanged.
- **Privacy.** A row holds labels and counts; no part's text is copied. Labels are masked (`prompt_parts_db.rs:101`). The feature's test puts a key in a pinned file's name and text and finds it in no row. The texts themselves stay where `dev` already keeps them, masked, in the invocation row. The one gap is item 3.
- **Size.** About ten small rows a run and no text, so storage grows with the number of runs, as `invocations` does. The run route took 2.9 ms in a store of a million rows. The summary is item 6.
- **Prompt bytes.** Recording reads `&InvocationPlan` after the CLI has ended (`invocation_runner.rs:1225`), so it cannot change what was sent. `label_plugin_skill_parts` changes `origin` and `source` only; the test compares the joined texts and `rendered` before and after. Nothing on the way to the CLI reads the skill origin: its only readers are the composers that set it, the labeller and the UI's label maps.
- **Honesty.** Every estimated row says so, and the total line says "estimated" or names the tokenizer. The estimate is the one existing rule (`estimate_token_count`, `project_rules.rs:75`), not a second copy. Items 1, 8 and 10 are about what is counted, not about this label.
- **Rules.** No dependency or lock file changed. `inspectors` imports nothing from `domain`; the client reaches the drawers as a prop from `canvas`. No `unwrap`, `expect` or `panic!` outside tests. The gate's colour and `transition-all` pattern finds nothing in the three changed UI files. Counts use `tabular-nums`. Bindings are in sync.
- **The four files outside SEEN-03's brief are needed.**
  - `SessionWorkspace.tsx` (3 lines): the session's run drawer is mounted there (`:1268`), not in `LazyInspectorHost`.
  - `UsageView.tsx`: acceptance 4 is about this file and the brief's list left it out.
  - `spec003ApiClient.ts`: it exports the existing origin parser, which avoids a third copy of the list.
  - `inspectors/index.ts`: one export line, so Usage reuses the shares list.
- **The two deviations of SEEN-01 are sound.** `HarnessModelDef` is where a harness definition lists its models, so the lookup stays data, and an optional `loadPromptParts` keeps every other host of the drawers unchanged.
- **Duplication.** There is no overlap with CONSUMPTION: `usage_records` holds what the CLI reported, `prompt_parts` holds what Prometheon wrote. The invocation row already keeps each part's origin, label and size (`prompt_records_json`); the new table repeats the two labels and adds the count. That is acceptable, because a count by a tokenizer needs the unmasked text at write time and a session's sum needs rows.
- **For the merge.** The diff carries `docs/plan/LANE-B-STATUS.md` from two `docs(lane-b)` commits; decide whose copy `dev` keeps.

## Orchestrator ruling (Line A, 2026-12-26)
One fix round on feature/EPC-021-SEEN, then an orchestrator check against the named tests (no second Fable round unless something new turns up), then the merge.
- **Blocking 1:** the record holds each piece of text once. For CLIs with no system prompt the injected skill, rule and plugin-skill text is kept out of the `MainTemplate` part (the command line is untouched). Test: the same agent with the same attachments gives equal part totals as a Claude agent and as a Codex agent, and the Usage section sums each once.
- **Take with the round:**
  - `runParts` parses the run route's array; a test with a real answer.
  - `prompt_parts.model` is masked like `usage_records.model`.
  - "Prompt by source" shows only for a node that ran (an invocation exists).
  - **Estimates (ruling, replaces SEEN-03 acceptance 2's badge per part):** when every part is estimated, one muted "Estimated" note per prompt, not in the warning tone; a per-part mark only where parts differ (some reported, some estimated). Calm UI, DESIGN.md §2.2.
  - The summary aggregates in SQL over the indexes that serve its queries; drop the indexes no query uses; the unfiltered summary is bounded.
  - Two plugins with a same-named skill are each labelled with their own plugin.
  - Follow-up taken now: "Flow step" counts the text sent, not the template with its `{{brief}}` slot, and the handed-in text is its own part (an additive origin if needed).
  - Follow-up taken now: both inspector panels use the same words for each source.
  - Follow-up taken now: one line on the screen says the count covers what Prometheon wrote, not what the CLI adds.
  - A test for step 63 → 64 keeping rows.
- **For Line A (RETENTION):** the permanent purge deletes `prompt_parts` rows with their invocations.

### Orchestrator check of the fix round (Line A, 2026-12-26) — PASS
Fix range 662eb121..a44382b7 (feature tip ccc36e7c); fast gate --rust green (vitest 2494, clippy, cargo test, specta). Every ruled item has its named test. Answers: (a) yes, the shared words per family ("Project", "Handoff") are what was ruled, with the source badges naming the exact origin; (b) yes, a plain run's brief is handed-in text and counts as Handoff; (c) review items 12-14 go to Line B's backlog. Deviation accepted: no index dropped, since each now serves a query and a test pins it. Merged into dev.
