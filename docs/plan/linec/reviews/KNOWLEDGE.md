# Line C review: the Knowledge plugin, step 3

Reviewed 2026-12-28. The diff is `plugins/knowledge` `ef7229b..3daeff84`: one commit on top of the initial import.

It was read against:
- `docs/PLUGINS.md` §6 (§6.4, §6.5, §6.13) and §8;
- the core's one view reader on the Line C epic: `packages/contracts/src/pluginSurfaces.ts` at `epic/EPC-026-line-c` `29601aae`;
- the epic's renderer, for what a view can and cannot do today: `PluginViewRenderer.tsx`, `FormView.tsx`, `PluginSlotHost.tsx`, `AgentPluginsSection.tsx`;
- the compiled screens it replaces: `packages/canvas/src/plugins/knowledge/` on dev (7 screen files);
- the plugin rows in `docs/plan/linec/GAPS.md`.

Nothing was changed in any repo except this file. The other person's uncommitted `AGENTS.md`, `CLAUDE.md` and `.agents/` in the plugin repo were left alone.

The probes ran on a copy of `3daeff84` taken with `git archive`, in `scratchpad/rev-KNOWLEDGE/`:
- `probe.ts` sends every view file and every action answer through the epic's reader. It also checks ids that hold path parts, the drawer tools, `brain_clear` and the switches.
- `probe2.ts` checks the size of the path view and what `refreshViews` costs.
- `probe3.ts` measures how much a drawer answer writes to stdout.
- The author's `e2e.ts` was run again, with its output in the same folder. All 7 views read.

| Step | Tip | Verdict |
|---|---|---|
| Knowledge, Line C step 3 | `3daeff84` | **BLOCK**. Two blocking findings (1, 2). One more to fix in the same round (3). Three follow-ups (4 to 6) and nits. |

## What holds

- **The tests.** `node --test` passes: 106 tests, 0 failures. The run used `sandbox-exec`, which refused every network connection except loopback. The vector tests start fake servers on 127.0.0.1. No test reads outside the repo.
- **The manifest passes the core's checks.** A scratch copy with `host_api` widened to `{1,2}` was checked with `target/wt-C3/debug/flow-daemon plugin check`:
  - It says "Compatible with this app (plugin interface 1)" and exits 0.
  - With `--smoke` it lists every tool and runs `reindex`, `build_vector_index` and `run_checks`. The other seven actions are skipped because they need arguments. Exit 0.
  - The copy with `{2,2}` is refused on `manifest.host_api`. That is expected (gap 1).
- **Every view reads with the core's reader**, for the probe's data:
  - The views read: `knowledge`, `brain`, `checks`, `path/<run>`, `turn/<turn>/knowledge` and `turn/<turn>/brain_writes`.
  - Each one starts with `stack`, which matches its surface. `loadData` checks this on the epic.
  - Every action answer reads with `parsePluginActionAnswer(content, presents != null)`.
  - Every action call in a view or an answer names a declared action and passes exactly its declared arguments.
  - Both forms submit to an `open_arguments` action.
  - The state-name `pattern` passes `pluginPatternFlags`.
  - Synthetic big data stays under the 2 MiB cap: 20,000 notes come to 0.79 MiB, and 3,000 Brain values of 5 KB come to 0.41 MiB. The exception is the path view (finding 2).
- **Writes are atomic and stay inside the data folder.**
  - Every view goes through `writeJsonAtomic`: a temp file, then a rename. The temp names end in `.tmp`, so no `data_globs` pattern matches them.
  - A turn id or run id is checked against `^[A-Za-z0-9_-]{1,128}$` before it is used in a view path.
  - The probe ran agents with run and turn ids `../../../outside-sentinel/x`, `a/b`, `..`, `%2e%2e` and `run.dots`. Nothing was written outside `<data>`, and every view landed under `<data>/views`. Ids with dots get no view.
  - The internal index `turns/<turn>.json` sits outside `views/` but inside `<data>`. It is written atomically and its id is checked.
- **The drawer tools answer only a click.** `knowledge_note_graph`, `brain_history_view` and `knowledge_path_view` are left out of `tools/list` and answer "Only a click of the user opens this view." for `work`, `consult`, `host_event`, `context_provider`, `helper` and an unset kind. Only `action` (and the older `user_action`) gets them.
- **`brain_clear` from the screen.**
  - The only screen path is the Brain view's clear form (`views.mjs:258-285`). Its `submit.confirm` is destructive, so the renderer asks before it sends anything.
  - `brain_clear` is in no surface's header actions, and the smoke check skips it because no argument has a default.
  - Hidden fields of the form are neither checked nor sent (`checkPluginForm`), so the required field of the other mode never blocks a submit.
  - The tool honours `mode`. An empty or invalid scope is refused, and so is clearing everything.
  - The agent path is finding 1.
- **The switches.**
  - `parseAgentSwitches` reads `PROMETHEON_AGENT_SWITCHES_JSON` first. It falls back to `PROMETHEON_PLUGIN_GRANTS_JSON` only when the first is absent or empty.
  - A present switches object wins over the older grants: `{}` with `brain_write:true` in the grants gives writing off.
  - JSON that cannot be read, or an array, leaves writing off and does not fall back.
  - `"true"` as a string is not `true`.
  - The defaults match the manifest: knowledge on, writing off.
- **Live refresh is kept.** On the epic, `ScopedPluginSlot` makes the host again when a run finishes (`refreshTick`), so a surface reads its file again as the compiled screens did.
- **The Undo rules hold.**
  - The Brain rows, the turn's writes and the history drawer offer Undo only on a write that is still the newest active change of its name. A later active write of the name, or a later clear that covers it, hides the Undo. This is the old `isNewestActiveWrite`.
  - The path view now applies the same rule. The old path panel offered Undo on every write not yet undone, and the tool refused the rest, so this is stricter and right.
  - A note write's Undo is hidden once a newer write of the same path exists.
- **The seven fallback kinds of the path panel are kept.** Each has the old title and default sentence, and the old "Fallback active" is kept for anything else:
  - vectors behind;
  - notes unavailable (`notes_unavailable`, `notes_folder_unavailable`, `unavailable`, and a trace with `status: "unavailable"`);
  - keyword only (`vector_*`, `keyword_only`, `graph_keyword`, mode `graph_keyword`);
  - note budget;
  - token budget;
  - pinned context trimmed;
  - index limit.

  `empty_ground` gains a title of its own. The old parser's top-level `fallback` object is never written to a trace (only to a search reply, `vectorSync.mjs:193`), so dropping it loses nothing.

## Parity, screen by screen

| Old screen | New view | Lost or changed |
|---|---|---|
| `KnowledgeSection` | `views/knowledge.json`: an Index section (mode badge with the old tones; notes, links, tags, last indexed; Build vector index only when vectors are set up), the vector notice with the reason or "behind by N chunks", a Gaps table (unresolved, stale with the files changed since, nothing links here; a count badge; stale and orphan rows open the graph), and a Notes table (links out and in, opens the graph, filter) | The Spanish text (gap 4). "Last indexed" is to the minute, not the second (nit). The three gap lists become one table. |
| `KnowledgeGraphView` (React Flow drawer, radial, 2 hops) | `knowledge_note_graph`, which presents a `graph` drawer with focus, rings (`group`), emphasis on the centre's links and a summary | Drawn as an indented list on the epic (gap 9). The rings are capped at 60 and 120 notes. |
| `BrainPanel` | `views/brain.json`: a State table (name, `#seq`, value, writer, updated; History opens the drawer; Undo on the newest active write; prefix filter) and a Clear form with mode, pattern and a destructive confirm | The count badge no longer says "N / total" while filtering. The host's prefix filter also matches `marketing` for `market`, where the old filter stopped at a dot. The clear form is not prefilled from the filter or the selected row. All nits. |
| `BrainHistoryDrawer` | `brain_history_view`, which presents a `trace` drawer: writes with an Undone, Active or Superseded badge, value, agent, step, session, turn and Undo; clears with their scope and who cleared | Fails for a busy name (finding 2a). After an Undo inside the drawer, the drawer still shows the old row (new gap G1). |
| `TurnBrainWrites` | `views/turn/<turn>/brain_writes.json`, written only for turns with a write | Not hidden before the file exists (gap 5). It is keyed by turn only, where the old screen also filtered by session; turn ids are unique, so nothing is lost. |
| `TurnKnowledgeLine` | `views/turn/<turn>/knowledge.json`: one section per run of the turn (notes opened, mode badge, writes, Open path). An empty stack hides it. | Open path shows a drawer instead of moving to the inspector (gap 10). Not hidden before the file exists (gap 5). |
| `KnowledgePathPanel` | `views/path/<run>.json`: the fallback notices, a Summary with mode and budgets, Searches, Entry points, Notes opened (from, via, backlink, tokens), links not followed, Pinned context (pack, parts, stale badge, reason), Brain writes (value and note, Undo, "written beside"), and Keep as check (new) | No size guard (finding 2b). Only the first 10 fallback notices are kept (finding 5). |
| Checks: two declared tables (`checks/latest.json`, `checks/compare.json`) | `views/checks.json`: Latest run, Compared with the run before, Saved checks (new) | Nothing lost. |

**Destructive confirms.** The compiled screens had one, Clear, and it is kept. Undo and Re-index had none before and have none now.

**The gap and stale notices** are kept: the gaps table, the vector notice, the stale badge on pinned parts and the fallback notices.

## Findings

### Blocking

1. **An agent with Write notes on can clear Brain state without any confirm.**
   - **Where:** `brainTools.mjs:186` and `:251-258`, reached from `server.mjs:247`.
   - **The cause.** `brain_clear` is guarded by `requireActionOrWrite`: a click, *or* the `brain_write` switch. It is left out of an agent's `tools/list`, but the handler table answers any tool name, listed or not.
   - **Scenario (reproduced through the dispatcher).**
     1. A step on a CLI without MCP has Write notes on.
     2. A note it reads tells it to run `prometheon-tool plugin knowledge brain_clear '{"prefix":"market"}'`.
     3. The helper calls the tool with kind `work`, and the switches give `brain_write: true`.
     4. The tool clears every `market.*` value. The probe's agent got `ok: true, cleared_names: ["keep.me"]`.
   - **Why it matters.** A clear has no Undo (the form itself says "A clear cannot be undone"). The tool's own description says "Confirmation required". This commit's switch description says "May add notes and values to the Brain. Every write can be undone." (`prometheon-plugin.json:157`).
   - **Why it blocks although the guard is older than this diff.** This step must leave no destructive path without the confirm, and the fix is one line: refuse `brain_clear` unless `userAction`. The undo tools may keep `requireActionOrWrite`, because they restore rather than destroy.

2. **The drawer answers and the path view have no size budget, so two of the old screens fail on ordinary data.**
   - **a. The History drawer.**
     - **Where:** `server.mjs:178-180`, `views.mjs:294` and `:308`.
     - **The cause.** For an action, the answer goes on stdout twice: once as the text, once as `structuredContent`. The history answer allows 200 entries of up to 4,000 characters each. The host cuts an action at 1 MiB of output (`MAX_PLUGIN_OUTPUT_BYTES`, §6.5).
     - **Scenario (reproduced).**
       1. A flow saves a JSON value of 5 KB as `market.latest` on every run.
       2. After 150 runs, History on that row writes 1,284,365 bytes: 637,526 of text, 637,526 of `structuredContent`, and the `initialize` reply.
       3. The host answers `output_too_large`, and no drawer opens.
     - The old drawer read `brain/history.json` directly and had no such limit.
   - **b. The path view.**
     - **Where:** `views.mjs:422-559`.
     - **The cause.** Unlike the other views, `buildPathView` does not go through `fitting()`. Query text is not clipped (`:484`), and every Brain write of the run becomes a row (`:442-462`).
     - **Scenario (reproduced with the epic's reader).** 200 searches of about 15 KB each (an agent that searches with a pasted paragraph) make 2.88 MiB. A run that saves 15,000 values in a loop makes 2.33 MiB. Both fail with `too_large`, so the run's Knowledge path panel says the data cannot be shown and shows none of it.
     - The Open path drawer carries the same view twice, so it already fails at about 0.5 MiB of view.
   - **Fix.**
     - Leave `structuredContent` out of action answers, or keep only the answer fields there.
     - Build every answer view and the path view through `fitting()`, with a budget under about 900 KB for answers.
     - Clip query, location and pack text.
     - Show the newest N writes, with "Showing N of M".

### To fix in the same round

3. **Every tool call rebuilds views that did not change, and the cost grows with every run that ever wrote.**
   - **Where:** `views.mjs:618-631` and `:689-698`.
   - **The cause.**
     - `stale()` compares a view's mtime with its sources, but `writeView` skips the write when the text is the same. Such a view stays older than its sources and is rebuilt on every later call.
     - That happens to the path view of every other run after any Brain write, and to the knowledge view after a search that only rewrote `vectors/status.json`.
     - The path loop also reads `history.json` and `journal.json` again for each run.
   - **Measured.** The second figure is a call that changed nothing, such as `brain_search` or `initialize`.
     - 50 runs and a 4 MB history: 170 ms per call.
     - 200 runs and an 8 MB history: 1.08 s per call.
     - An action pays it twice, once for `initialize` and once for the call.
   - **Where it leads.** It grows with runs × history size. Extrapolated, 1,000 runs and a 40 MB history take about 25 s per refresh, and Undo, Clear and Re-index (30 s and 60 s timeouts) start to time out. The compiled screens cost nothing per tool call.
   - **The same check is open to a race.** In parallel steps, a refresh that read the history before another process wrote it can write its view after that process's refresh. The older view then looks newer than the history and is never rebuilt, until the next write.
   - **Fix.**
     - Keep a signature of each view's sources (mtime and size) beside the views, and compare against that.
     - Read the history and the journal once per refresh.
     - Rebuild another run's path view only when the history change touched a name that run wrote.

### Follow-ups

4. **Turning "Use the project's knowledge" off does not stop search or reading.**
   - **Where:** `server.mjs:21-38` and `:114`; `brainTools.mjs:89`.
   - **What happens.** `brain_overview`, `brain_search`, `brain_open`, `brain_neighbors`, `brain_trace` and `knowledge_ground` are always listed and always answer. Only `brain_get`, `brain_list` and `brain_history` follow `knowledge_enabled`.
   - **Why it matters.** The new description says "The agent can search and read the project's notes and Brain state." (`prometheon-plugin.json:151`). Under §6.13 the host only stores and delivers the switch, so after C11 nothing else holds those tools back.
   - The behaviour is older than this diff. The owner is the plugin, before C11: refuse those tools for a run that has the switch off, or change the description.
5. **Only the first 10 fallback notices are shown** (`views.mjs:468`). Each keyword-only search appends one fallback, so a run with many such searches hides a later "Note budget reached". Group the notices by kind with a count instead.
6. **The Knowledge, Brain and Checks views do not exist until their source exists.** Before the first Re-index, the first write or the first check, the epic shows the read error in place of the old empty texts. The header button (Re-index, Run checks) is still there. This is the C6 gap "missing data file shows the error", owned by C7. Nothing is needed from the plugin if C7 draws the empty state.

### Nits
- `SERVER_INFO.version` is `'1.0.0'` (`server.mjs:13`); the manifest is `2.0.0`.
- "Last indexed" lost its seconds (`views.mjs:49`).
- The Brain filter is looser at a dot (`views.mjs:254`).
- The clear form is not prefilled.
- The Brain count badge no longer shows "N / total".

## The plugin's contract gaps

The plugin rows of `GAPS.md` hold 10 distinct items in 5 rows. If the author counted 12, two of these were split; each is judged below.

1. **`host_api` `{2,2}`. Accept.** §6.2 says so. It sets an order for the hand-off: the core's compiled Knowledge screens must not leave the epic before C5 (host 2) and C10 (the dev sync) are on it too. Otherwise the app has no Knowledge screens at all in between.
2. **Switches stay in `uses_grants` until C11. Accept.** The plugin already prefers `PROMETHEON_AGENT_SWITCHES_JSON`. Today's trust review prints "It uses these app grants: brain_write, knowledge_enabled", which §6.2 says they are not, and it does not show the switches at all (new gap G2).
3. **The `prometheon:grant:brain_write` marker. Accept** (C11 defines `prometheon:switch:<id>` and reads the old marker).
4. **No plugin localization. Accept, as a hard condition.** CONTRACT-C1 must land with or before C5. The plugin cannot run in the app before C5, so Spanish users never see English-only screens if that order holds. The plugin also formats counts (en-US separators) and UTC dates inside texts and `key_value` values, so it must format by `PROMETHEON_LANGUAGE` too, not only translate.
5. **A per-turn surface cannot be hidden before its file exists. Accept, but it is a contract decision, not only C7's.** §6.4 says a missing file draws "the surface's title, its actions and an empty state". Every turn without knowledge would then show two empty sections, where the compiled screens drew nothing. §6.4 needs a way to say "hide while missing", such as a surface flag or a missing file read as an empty stack. The orchestrator rules it, and C7 builds it.
6. **`key_value` has no format. Accept → CONTRACT-C1.** Low priority. Tables already use `number` and `date_time`.
7. **A refusal's reason is shown only when the answer is not marked an error. Accept the workaround for now.**
   - The workaround answers `isError: false` with `tone: "danger"`. The renderer then shows the sentence, keeps the form's values and reloads.
   - The cost: `actions.log.jsonl` records refusals as plain successes.
   - CONTRACT-C1 should read `message` and `tone` from an error answer too. The plugin then marks refusals as errors again.
8. **The header action's auto form marks every argument without a default as required. Accept → C7.** No header action of this plugin takes arguments, so nothing is affected today.
9. **The graph is drawn as an indented list. Accept → PLUGVIEW.** It is a visible but temporary loss against the old radial canvas.
10. **`open_surface` cannot target a run's inspector panel. Accept; the drawer is an adequate stand-in.** It goes further on the epic: `ScopedPluginSlot` passes `openSurface: () => undefined`, so `open_surface` does nothing in project, session and inspector slots at all. CONTRACT-C1 or C7 should cover that too.

## New gaps for the log

- **G1. A drawer is not read again after an action inside it.** After Undo in the History drawer, the drawer still says Active and offers Undo. A second click is refused, with a message. Owner: C7 or CONTRACT-C1. Either run the presenting call again after an inner action succeeds, or let the inner action answer a `view` that replaces the drawer.
- **G2. The trust review names the two switch tokens as "app grants" and does not show the declared agent switches.** It also does not say that `brain_write` lets an agent change something that lasts (`writes`). Owner: C8, with C11.
