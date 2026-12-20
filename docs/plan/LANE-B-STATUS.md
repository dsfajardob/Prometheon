# Line B status

Live status of Line B (`docs/plan/LANE-B.md`). Line B keeps this file on branch `lane-b`; the copy
on `dev` is what Line A last merged. Under 6 KB.

## Now
- B0 complete (9/9). EPC-010 `GRAPHSEARCH`: `KNOW-01` merged on feature; dispatching `KNOW-02`.
- Sub-agent: `KNOW-02` (`claude-sonnet-5-5-high` while Gemini Weekly < 10%).

## Done on lane-b
- `B0-00` — Fixed 4 pre-existing `oxlint 1.97.0` warnings on `dev@52294eaa` (`--fast` gate exit 0; `7ecf11c7`).
- `B0-01` — Dropped unconfirmed `--allowed-tools` from `AntigravityHarness`, set `checked_versions: "1.6.1"` (`--fast` gate exit 0; `ffafd716`).
- `B0-06` — Clear error naming `settings.json` path and recovery steps when corrupt on resume (`--fast` gate exit 0; `12695bd0`).
- `B0-02` — Fixed test-side races in 3 flaky tests (`wait_completed`, POSIX `sleep 10` shim, orphan reap poll); `--fast` gate exit 0 + 15/15 stress runs passed (`90fece8b`).
- `B0-04` — Added Tauri `on_download` handler (pure URL/path guards + unit tests) and deferred blob URL revoke in `DataStorageSection.tsx` (`--fast` gate exit 0 incl. `flow-tauri`; `66221955`).
- `B0-05` — Trigger follow-ups: `day_zones` boundary inheritance, 7-day chunked bounded `missed_slots` offset probes, `preexisting_files` metadata-only `ctime` guard + Unix test, `SessionWorkspace` dropped-attachment toast + test (spring-forward test already existed on `dev`); `--fast` gate exit 0 (`e5159dd6`).
- `B0-03A` — Prompt Lab backend: `PluginRefusal::PluginUninstalling`, fenced judge prompt outputs, `PUT /limits` + `labApiClient.putLimits`, label-only rename keeps outputs, `adopt` `before: null` when history write did not record a new revision, global agent `Original` baseline recorded only after save succeeds (`--fast` gate exit 0 incl. Specta; `51ab6a06`).
- `B0-03B` — Prompt Lab backend integration tests covering plugin-off during limit hold, `put_mark` 409/`no_such_cell`, label-only rename & `PUT /limits`, `plugin_uninstalling` 409, `adopt` `before: null`, and failed global save writing no baseline (`--fast` gate exit 0; `1dfd4642`).
- `B0-03C` — Prompt Lab UI: editable limits, mono unknown judge id, `AlertDialog` guard before rubric save drops verdicts, separate loading/error lines + em dash for zero counts + newest-response-wins guard (`--fast` gate exit 0; merged in this commit).

## Ready for Line A review
- `B0-01` (hook edit in Line A harness class): `crates/flow-harnesses/src/classes/antigravity.rs`, `definitions/harnesses/Antigravity.json` (`checked_versions: "1.6.1"`).
- `B0-04` (`flow-tauri` `on_download` + `DataStorageSection.tsx` deferred blob revoke).
- `B0-03A` (additive contract + Line A file hooks): `PluginRefusal::PluginUninstalling` (`crates/flow-contracts/src/plugins.rs`, `bindings.ts`), `crates/flow-daemon/src/{agent_configs.rs,projects_routes.rs,flow_configs.rs,plugin_host_routes.rs}`.
- Next checkpoint: M1, after B0-B3.

## Questions for Line A
- (none open; Q1 answered 2026-12-19 and cherry-picked to `dev` as `dca8105a`.)

## Follow-ups
- `library_db.rs::resolve_plugins_dir` prefers `exe.ancestors()` over `CARGO_MANIFEST_DIR`, so worktree tests using `target/wt-*` under the main checkout need `FLOW_PLUGINS_DIR="$WT/plugins"`.
- `crates/flow-engine/src/project_rules.rs:1329` keeps retrieval-mode id `graph_rag` (not a plugin id; noted for Line A review).

## Line B features (`PROGRESS.md` §4)

| Order | Epic | Feature | Rows | Done | % | State | Starts when | Updated |
|---|---|---|---|---|---|---|---|---|
| B0 | — | Setup, flaky tests, backlog | 9 | 9 | 100% | done on lane-b | now | 2026-12-19 |
| B1 | 010 | Knowledge plugin (5 features) | 16 | 0 | 0% | in progress | now | 2026-12-19 |
| B2 | 018 | ORPHANS, BACKUP | 7 | 0 | 0% | queued | now | 2026-12-19 |
| B3 | 012 | PINS | 4 | 0 | 0% | queued | now | 2026-12-19 |
| B4 | 008 | PREVIEW, RESULTS | 7 | 0 | 0% | waiting | H2 | |
| B5 | 012 | EXPORT, TIMELINE, SUMMARY, PROJECTDASH, CALENDAR, COMPARE, WALL | 25 | 0 | 0% | waiting | H3 | |
| B6 | 011 | SEARCH | 5 | 0 | 0% | waiting | H4 | |
| B7 | 010 | FILES | 3 | 0 | 0% | waiting | H4 | |
| B8 | 013 | USAGE, PRICING, METER, CONSUMPTION | 20 | 0 | 0% | waiting | H6 | |
| B9 | 016 | SHELL, HOME, ACCESS, HELP | 14 | 0 | 0% | waiting | A4, B8, B2 | |
| B10 | 018 | RETENTION | 7 | 0 | 0% | waiting | H8 | |
| B11 | 021 | SEEN | 3 | 0 | 0% | waiting | B7, B8 | |
| B12 | 016 | LANGUAGE | 8 | 0 | 0% | waiting | H9 | |
| B13 | 019 | INSTALL, QUALITY | 8 | 0 | 0% | waiting | B12 | |
| B14 | 020 | PLATFORM | 5 | 0 | 0% | waiting | B13 | |
| B15 | 022 | BREAKER | 3 | 0 | 0% | waiting | B13 | |

## Tasks in flight (`PROGRESS.md` §6)

| Task | Line | Stage | Gate | Review | Branch / worktree | Updated |
|---|---|---|---|---|---|---|
| KNOW-02 | B | implementing | — | — | task/KNOW-02 | 2026-12-19 |

## Ledger
- 2026-12-19 18:34 -05 (`agy usage`): Gemini Weekly 6% rem (resets 20:32 -05), 5h 99% rem; Claude/GPT Weekly 100% rem, 5h 100% rem.
- 2026-12-19 19:50 -05 (`agy usage`): Gemini Weekly 3% rem (resets 20:32 -05), 5h 97% rem; Claude/GPT Weekly 100% rem, 5h 100% rem.
- 2026-12-19 20:01 -05 (`agy usage`): Gemini Weekly 3% rem (resets 20:32 -05), 5h 96% rem; Claude/GPT Weekly 100% rem, 5h 100% rem.
- 2026-12-19 20:26 -05 (`agy usage`): Gemini Weekly 3% rem (resets 20:32 -05), 5h 95% rem; Claude/GPT Weekly 98% rem, 5h 96% rem.
- Runs per task: `KNOW-01` 1 run (claude-sonnet-5-5-high; `--fast` gate exit 0 with `FLOW_PLUGINS_DIR`, smoke exit 0, merged to `feature/EPC-010-GRAPHSEARCH`).
