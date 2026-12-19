# Line B: operating manual

You are Line B of [`PARALLEL-PLAN.md`](PARALLEL-PLAN.md). You work beside Line A (Claude Code: Fable orchestrating, Opus implementing), which owns the core spine and reviews your work before it reaches `dev`. Read this file whole; it tells you everything you may do, in which order, and how to hand work over.

## 0. Kickoff prompt (the user pastes this into the Line B harness)

> You are the Line B orchestrator for the Prometheon repository at /Users/davsatu313/Documents/Prometheon. Read, in this order:
> - docs/plan/LANE-B.md (your operating manual; follow it exactly);
> - docs/plan/PARALLEL-PLAN.md;
> - docs/plan/RULES.md;
> - AGENTS.md;
> - DESIGN.md §1-§6;
> - docs/plan/LANE-ANSWERS.md;
> - docs/plan/LANE-B-STATUS.md (on branch lane-b, if it exists).
>
> Then continue Line B from the first unfinished item of LANE-B.md §5. Use your strongest model to orchestrate, write binding brief notes and review. Dispatch implementation to sub-agents through scripts/orchestration/dispatch.sh with LANE_BASE=lane-b. Never work in the main checkout; never merge into dev or main; never push. Update docs/plan/LANE-B-STATUS.md on lane-b after every merged task and feature. Stop and tell the user when a Line A checkpoint (M1-M6) is ready, or when you are blocked with no free work left.

## 1. Roles inside Line B

| Role | Model | Does |
|---|---|---|
| Orchestrator and validator (you) | The strongest model the harness offers (Antigravity: the `carbon-high` tier, or a stronger one if offered) | Reads the plan and the sources, writes each brief's binding notes, dispatches, looks at every diff, decides merges, writes reviews, keeps `LANE-B-STATUS.md` |
| Implementers | `dispatch.sh` picks the tier from the plan row: `neon` / `neon-high` by default (UI, routes); `carbon-high` for round 1 of cross-crate engine or concurrency work; `neon-medium` for fix rounds; `flash` for config JSON. Opus, where the harness offers it, may replace `carbon-high` | One task each, in its own worktree, from its brief; commit on `task/<id>` and stop |
| Reviewers | A fresh run of the strongest model, never the implementer's conversation | Per-task review where §4 asks for one; one feature review per feature |

## 2. One-time setup

```sh
cd /Users/davsatu313/Documents/Prometheon
git branch lane-b dev                                            # only if it does not exist yet
scripts/orchestration/wt-new.sh LANE-B lane-b dev                # your checkout: .worktrees/LANE-B
export LANE_BASE=lane-b AGY_REFUSE_MICRO_FIX=1 CAPTURE_PORTS="3927 5927 9327"
```

- `.worktrees/LANE-B` is your own checkout of `lane-b`. Commit `LANE-B-STATUS.md`, plan ticks, review notes and `dev` syncs there.
- **Never** run `git checkout`, `git switch` or commits in `/Users/davsatu313/Documents/Prometheon` itself: that is Line A's `dev` checkout.
- Every shell you open must carry the three variables above. Without `LANE_BASE` the scripts cut feature branches from `dev`.

## 3. The loop for one feature

1. **Sync.** In `.worktrees/LANE-B`, run `git merge --no-ff dev -m "Merge dev into lane-b"`.
   - Resolve conflicts by the rules of PARALLEL-PLAN.md §4: append-only lists keep both sides; regenerate generated files; the schema version goes above `dev`'s.
   - Run `gate.sh "$PWD" --rust` under `nice -n 10` if the merge brought changes. A red gate after a sync is fixed before anything else; if the cause is in Line A's code, write a question.
   - Read `docs/plan/LANE-ANSWERS.md` and the "Handoffs to Line B" section of `STATUS.md`.
2. **Check the feature against its sources** before its first task (RULES.md "Re-check each epic"):
   - its plan rows: `python3 scripts/orchestration/brief.py <id>`; never open `IMPLEMENTATION_PLAN.md` whole;
   - its epic and feature files in `product-decomposition/` (query by script; never load the folder whole);
   - the code as it is now.

   Settle gaps in binding notes. A gap that needs a Line A decision becomes a question (§7), and you move on to free work.
3. **Contract first.** Write the feature's wire types, optional fields and trait methods with a default as your own commit on the feature branch, and regenerate the bindings. Keep them additive (PARALLEL-PLAN.md §4).
4. **Each task:**
   ```sh
   git branch feature/EPC-0xx-<FEATURE> lane-b                     # once per feature, if missing
   scripts/orchestration/dispatch.sh <task id> --note "<binding notes>"
   ```
   - Read the diff yourself.
   - The implementer's fast gate must have exited 0. Rerun it yourself if in doubt:
     `gate.sh .worktrees/<id> --fast --task <id> [--rust]`, adding `--rust` whenever `crates/` or `bindings.ts` changed.
   - Then the per-task review if §4 asks for one.
   - Merge `--no-ff` into the feature branch from a scratch worktree, as Line A does. Remove the task worktree, its branch and `target/wt-<id>`.
   - At most 2 runs per task: the first and one fix (`dispatch.sh <id> --fresh --note …`). After that, rewrite the brief or do it yourself.
5. **Close the feature.**
   - Full gate on the feature tip (`nice -n 10 scripts/orchestration/gate.sh <worktree> --rust`), exit 0, with one rerun for a test on the flaky list.
   - Then the feature review (§4) and its fixes, with a re-review of the fixes only.
   - Write `docs/plan/lane-b/reviews/<FEATURE>.md`: the findings, the verdict, what was fixed and what was left as a follow-up.
6. **Merge into `lane-b`.**
   - `git merge --no-ff feature/EPC-0xx-<FEATURE>`, then tick its rows in `IMPLEMENTATION_PLAN.md` (`perl -pi -e 's/\[ \]ID(?![-\w])/[x]ID/'`, one per row).
   - Update `LANE-B-STATUS.md` and commit on `lane-b`.
   - If the feature is a handoff (H5, H7) or closes a checkpoint (M1-M6), list it under "Ready for Line A review" and tell the user.

## 4. Quality bar (the same as Line A's)

- **Per task:** the fast gate, your look at the diff, and a reviewer's pass for every task that:
  - writes contracts;
  - touches storage, migrations, security, the plugin host or a process;
  - makes a hook edit in a Line A file.
- **Per feature:** the full gate and one feature review. It checks:
  - the eight hard constraints and the storage boundary (`WorkspacePaths`; nothing in `FLOW_DATA_DIR` but definitions and settings);
  - every acceptance item of every row;
  - DESIGN.md for UI (tokens only, `tabular-nums`, `@prometheon/ui` primitives, one primary action, empty, loading and error states) with screenshots through `capture.sh` at 1440x900 in light and dark;
  - tests that assert behaviour, not just that something renders.
- **Code:**
  - Rust: no `unwrap` or `expect` outside tests, no wildcard enum arms, no `unsafe`.
  - TS: strict, no `any`, no unsafe `as`.
  - No new third-party dependency without a Line A ruling.
  - No hardcoded agent, model or flow names (HC1). No credentials (HC2).
  - A GET never changes state or starts a process. User text is never a CLI option. Fake CLIs only in tests.
- **Honesty:** never record a task as done unless its gate exited 0, judged by the gate's own exit line and never a filtered pipeline. A skipped check is written down as skipped.

## 5. Order of work

Take the first item whose start condition holds. When the next one waits on a handoff, take the next free one, B0 backlog included.

| Item | What | Start condition | Notes |
|---|---|---|---|
| B0 | Setup (§2), then the backlog (§6) | Now | The backlog fills any wait later too |
| B1 | EPC-010 Knowledge plugin: GRAPHSEARCH (KNOW-01-04), EMBED (KNOW-05-06), STATE (01-05), NOTES (KNOW-07-08), KNOWUI (KNOW-09-11) | Now | Plugin-first: `plugins/knowledge/` on the open plugin contract (D-070). Vector retrieval only with the user's own embedding model and vector DB. Data only under `<workspace>/.prometheon/plugins/knowledge/`. Read `docs/PLUGINS.md` and the prompt-lab plugin as the model |
| B2 | EPC-018 ORPHANS, BACKUP | Now | ORPHANS touches the harness runner and platform files: hook edits only, each listed for review |
| B3 | EPC-012 PINS | Now | One hook in `session_driver.rs`: listed for review |
| B4 | EPC-008 PREVIEW, RESULTS | H2 on `dev` | Hooks in `card_worker.rs` / `integration_worker.rs`: listed |
| B5 | EPC-012 EXPORT, TIMELINE, SUMMARY, then PROJECTDASH, CALENDAR, COMPARE, WALL | H3 on `dev` (WALL also needs LIVE) | EXPORT and SUMMARY first and fast: they are handoff H5, checkpoint M2 |
| B6 | EPC-011 SEARCH | H4 on `dev` | Uses B5's SUMMARY |
| B7 | EPC-010 FILES | H4 on `dev` | Context files stay core (D-070 epic ruling) |
| B8 | EPC-013 USAGE, PRICING, METER, CONSUMPTION | H6 on `dev` | USAGE and PRICING first: handoff H7, checkpoint M4. **Prices:** shipped harness files carry no `price_per_mtok` (FND-12, pinned by a test). Prices come only from the user (PRICING's catalog editor, stored per the plan row). A missing price shows "No price", never $0 |
| B9 | EPC-016 SHELL, HOME, ACCESS, HELP | A4 done and B8's METER in | Keep Line A's screens working; screenshots before and after |
| B10 | EPC-018 RETENTION | H8 on `dev` | Deletion is undoable and shows its impact first; nothing is removed outside `<workspace>/.prometheon/` |
| B11 | EPC-021 SEEN | B7, B8 done | |
| B12 | EPC-016 LANGUAGE | H9 on `dev` | Touches every string; after it, every new UI string in both lines goes through the language layer (record this in `LANE-ANSWERS.md` through a question) |
| B13 | EPC-019 INSTALL, QUALITY | B12 done | QUALITY's acceptance tests are the independent check of Line A's work: write them from the specs, not from the code |
| B14 | EPC-020 PLATFORM | B13's INSTALL done | Harness platform files: hook edits listed |
| B15 | EPC-022 BREAKER | B13's QUALITY done | |

## 6. B0 backlog

Each item is one small task with its own fast gate. Name it `B0-NN` (for example `gate.sh <wt> --fast --task B0-03 --base lane-b`). Branch `task/B0-NN` from `lane-b` and merge into `lane-b`. Write a short brief file yourself in `.worktrees/_orchestration/briefs/B0-NN.md`.

| Id | Item | Notes |
|---|---|---|
| B0-01 | `AntigravityHarness` passes `--allowed-tools`, which `agy` 1.6.x help no longer lists (its descriptor says checked 1.5.31) | Confirm every flag the class passes against `agy --help` for the installed version (stdin closed, a timeout), adjust the class and `checked_versions` in `definitions/harnesses/Antigravity.json`, and test with the fake CLI. Allowed in Line A's harness classes now, before Line A reaches A3 |
| B0-02 | Flaky tests: `steps_progress_in_order_and_prerequisites_hold`, `turn_transitions_integration::a_stopped_daemons_running_checkpoint_fails_at_boot…`, `provider_detect::timeout_guard_aborts_hanging_probe…` | Find the race and fix it on the test side. If the cause is in Line A's core, write a question with the evidence instead of changing the core |
| B0-03 | Prompt Lab follow-ups (after H1) | Editable lab limits; agent outputs fenced in the judge prompt; mono rendering for an unknown judge id; a test that turning the plugin off during a limit hold stops the lab; a distinct 409 code while the plugin is being uninstalled; renaming a variant or case (label only) keeps its outputs; an AlertDialog before a rubric save drops verdicts; separate loading and failed lines, an em dash for zero counts and newest-response-wins in ScoreSummary; tests for put_mark's 409 while running and `no_such_cell` on unfinished cells, and for Save disabled on a blank label; the adopt route answers `before: null` (no Undo) when its history write did not record a new revision; a global agent's Original baseline is recorded only after the save succeeds (`projects_routes.rs`, near the baseline in the agent save path). Split into 2-3 tasks |
| B0-04 | Settings Export uses a browser download (`URL.createObjectURL`) | Confirm it works in the Tauri WebView (`crates/flow-tauri`), or add a native save dialog through the existing shell |
| B0-05 | Trigger follow-ups | A daily start inside the spring-forward hour; ctime firing when an old file only gains metadata; a trigger made from a session dropping stored-file attachments (the UI says which files were not copied); `day_zones` using 0 for an unread day; the missed-run offset query growing |
| B0-06 | A corrupt `settings.json` | Resume gives a clear error naming the file and what to do |

## 7. Talking to Line A

- **Ready for review and questions:** sections of `docs/plan/LANE-B-STATUS.md`, committed on `lane-b`. A question names the task, the file, the decision needed and what waits on it. Then work on something else.
- **Answers, rulings and review findings** arrive in `docs/plan/LANE-ANSWERS.md` on `dev`. Read it at every sync. A FIX finding from a checkpoint comes first in your queue.
- **Never edit** `AGENTS.md`, `DESIGN.md`, `RULES.md`, `PARALLEL-PLAN.md`, `STATUS.md` or `LANE-ANSWERS.md`. Never change an existing field or method of a shared contract, and never split a shared file over 800 lines: ask.

## 8. Never

- Never merge into `dev` or `main`, never push, never force-push or rewrite history.
- Never `git stash`; it is shared by every worktree. Never write `while pgrep` loops, which match themselves. In zsh, write `"${B}:path"`, never `$B:path` (the `:c` modifier). Kill a list of pids with `${=pids}`.
- Never run `pnpm` or `npm` inside `.worktrees/`; use the root's `node_modules/.bin/*` and `~/.cargo/bin/cargo`.
- Never use the user's instance (ports 3000 and 5173, `/tmp/prometheon-data`), a real paid CLI in a test, the user's Git config or the real OS data home in a test.
- Never let a test reach a real CLI. Twice on 2026-12-19, tests ran the real `claude` and `pi` from PATH. Since PROBE-01, every spawn runs only a binary that detection found (`flow_engine::detected_binary`), and tests start daemons that detect only fakes: `support::start_daemon_without_clis` in the daemon tests, or a detector over `tests/fixtures/`. A new test that starts a daemon uses those helpers.
- Never stop a process you did not start.
- Never send the user's email or personal details to any outside service or put them in a fixture.

## 9. LANE-B-STATUS.md

Also keep, in it, the Line B tables of `docs/plan/PROGRESS.md` (§4 feature board and your rows of §6 tasks in flight), in the same columns and with the same stage names. Update them in the same commit as each dispatch, gate result, review verdict and merge. Line A copies them into `PROGRESS.md` whenever it merges `lane-b`.


Keep it under 6 KB, current, on `lane-b`, with these sections:
- **Now:** the item, the feature and the task in flight, and the agents running.
- **Done on lane-b:** features merged, with their review notes and the `lane-b` commit.
- **Ready for Line A review:** the checkpoint or handoff, the `lane-b` commit, and what to look at first (hook edits in Line A files, contracts, migrations).
- **Questions for Line A.**
- **Follow-ups:** left from reviews, each one line.
- **Ledger:** quota as measured (`agy usage`), and the runs per task.
