# Prometheon build rules

Read this and `STATUS.md` at the start of every session, then the current epic's section of
`IMPLEMENTATION_PLAN.md` by line range. Nothing else until needed.

## Priorities, in order
1. No quota drops faster than its budget (Antigravity weekly and 5-hour; Claude Code session and weekly; Fable; Opus).
2. The hard constraints.
3. Progress. Steady beats fast and stalled.

## Hard constraints (non-negotiable)
1. **Behavior is code; agents and flows are config.** Declarative config files validated by a typed schema; defining or changing an agent or a flow never needs a code change.
2. **No credentials stored locally, ever.** No vaults, KMS, keychains, secret managers or encrypted stores. A feature that needs one is discarded and logged.
3. **The product is mainly a graphical interface for generating AI agent flows.**
4. **Minimalist design language**, with room for user personalization (`DESIGN.md`).
5. **Interface-first.** Main components are interfaces; modules implement them with room for their own particularities (each harness CLI screen and its own command display).
6. **Keep the existing UI component architecture.** The package graph, exactly: `contracts` is the base; `domain` and `ui` depend only on `contracts`; `nodes` and `inspectors` depend on `contracts` and `ui`; only `canvas` depends on all. No new dependency between packages. `nodes`, `ui` and `inspectors` never import `@prometheon/domain`: stores and clients reach them as props from `canvas`; pure rules shared by a form and a store live in `packages/contracts/src/`. Typed `PluginRegistry`.
7. **Mainly functional programming**: pure functions, composition, immutable data, strong typing, little code.
8. **Prometheon stores almost nothing in its own folders.** No code, assets, worktrees or turns. All agent work happens and stays in the target project/workspace folder (`<workspace>/.prometheon/` through `WorkspacePaths`, or the user's own files). The app's data folder holds only minimal configuration: definition files, settings, the list of known workspaces. A feature that keeps agent work, artifacts or history in Prometheon folders is discarded or reworked, and logged.

## Sources and precedence
- `product-decomposition/` (not tracked by Git, 49 MB) is the reference for WHAT must exist: 22 epics, 151 features. Never load it whole: query `epics.jsonl` / `features.jsonl` by script and read one feature or spec file at a time.
- Precedence: hard constraints > `specs/` > epic and feature files > progress files. Every resolution is logged (plan §5 for decisions, §5.1 for per-epic rulings, or here).
- The progress files describe another codebase (`apps/server`, `apps/web`): their "implemented" claims are not evidence. The code of this repository is the truth.
- `IMPLEMENTATION_PLAN.md` is a frozen archive that `brief.py` parses: the §5.1 per-epic rulings table and the §6 task rows (`| **ID** | title | kind | model | files | depends | acceptance |` under `#### <feature> — branch …`). Never read it whole. Edit it only with targeted, asserted replacements that keep that structure, and check one brief afterwards.
- `STATUS.md` is the only live status file (under 5 KB).

## Orchestration tooling (use it; never call `agy` directly; never work around a guard)
- `scripts/orchestration/dispatch.sh <task> [--note …]`: worktree `.worktrees/<task>`, brief, run. It detects fix rounds, downgrades them to `gemini-4-neon:medium` and resumes the conversation.
- `scripts/orchestration/agy-run.sh <name> <tier> <cwd> <brief>`: quota guard (exit 75 = `QUOTA_PAUSED`); tiers `flash-lite | flash | neon-medium | neon | carbon-high`; `--resume-last`; `--timeout`.
- `scripts/orchestration/brief.py <task> --field model|files|branch|kind`; `--fix-round [--include-diff]`.
- `scripts/orchestration/gate.sh <dir> --fast --task <id>` is the sub-agent gate; `gate.sh <dir> [--rust]` is the full merge gate, run once per feature from the shell.
- Always export `AGY_REFUSE_MICRO_FIX=1`.
- Overrides that need a written reason in `STATUS.md` first: `--allow-root-dir`, `--full-gate`, `AGY_RAW_PLAN_MODELS=1`, `GATE_ALLOW_LARGE=1` / `[size-ok]`, `--model` on a fix round, raising `AGY_MIN_5H_PCT`, `AGY_MIN_WEEKLY_PCT` or `AGY_MAX_DAILY_WEEKLY_BURN_PCT` (lowering is always allowed).
- Exploration: `agy-run.sh <name> flash "$PWD/.worktrees/EXPLORE" <brief> [--add-dir "$PWD/product-decomposition"]`. The run writes its full findings to a file in that worktree and replies in at most 15 lines. A script is cheaper than a run whenever the question is about ids, counts or paths.

## Quota rules (updated by user directive on 2026-12-16)
- Do **not** throttle or pause on daily weekly-slice caps (`AGY_MAX_DAILY_WEEKLY_BURN_PCT=100`). Continue implementation non-stop across features and epics.
- **Session / 5-hour window:** only pause to wait for reset if 5-hour usage reaches **90%** (`<= 10%` remaining; `AGY_MIN_5H_PCT=10`).
- **Weekly window:** only pause to wait if weekly usage reaches **95%** (`<= 5%` remaining; `AGY_MIN_WEEKLY_PCT=5`), and **hard stop** only if the weekly quota runs totally dry (`0%` remaining).
- At most 3 runs in parallel. At most 2 runs per task (the first and one fix); after that rewrite the brief or do it yourself.
- A run killed by the timeout is a brief failure: fix the brief, never retry it unchanged.
- Pace on the measured percentage, never on token counts. Record points per task by tier in `STATUS.md`.
- Watch `cache=` on resumed fix rounds; prefer fresh `--fix-round --include-diff` rounds.
- Keep sub-agent returns to 15 lines at most; checkpoint `STATUS.md` after every feature merge.

## Who implements (user directive 2026-12-19: two lines of work)
Two lines run in parallel, as `docs/plan/PARALLEL-PLAN.md` sets out (the split, the file ownership, the handoffs H1-H9 and the checkpoints M1-M6).
- **Line A, Claude Code:** Fable orchestrates and validates; Opus sub-agents implement and review, as described below. Line A keeps the core spine, reviews every Line B delivery before it reaches `dev`, and owns final quality.
- **Line B, a second harness (Antigravity intended):** its strongest model orchestrates and validates; Neon-class models (or Opus where offered) implement through `dispatch.sh` with `LANE_BASE=lane-b`. Its manual is `docs/plan/LANE-B.md`, its status `docs/plan/LANE-B-STATUS.md`. Line A's answers go in `docs/plan/LANE-ANSWERS.md`.
- Each line runs at most 3 sub-agents at once and one full gate at a time; Line B's gates run under `nice -n 10`.

## Who implements in Line A (user directive 2026-12-24; it replaces the 2026-12-21 section below)
The Fable quota is nearly dry: **Opus does all of Line A's work**: contract and pre-flight notes, implementation (the `Agent` tool, `model: opus`, from the brief plus `_line-a-implementer.md`), fix rounds, and the epic gate's review and challenge. No Fable agent is started. The CPU rules of the 2026-12-21 section stay in force; quality is checked once per epic (Review levels).

## Who implements in Line A (user directive 2026-12-21; it ends the 2026-12-20 section below)
Line A is the priority: it is to finish as soon as its quality allows.
- **Opus sub-agents at xhigh effort implement** (the `Agent` tool with `model: opus`, `effort: xhigh`), one task each in its worktree, from the brief plus `.worktrees/_orchestration/briefs/_line-a-implementer.md`. Line A does not call `dispatch.sh` or `agy-run.sh`.
- **Fable challenges, reviews and takes the work that needs the stronger model.** It orchestrates. A Fable agent writes each feature's contract task and its pre-flight notes (`.worktrees/_orchestration/recheck/<FEATURE>.md`, from `_line-a-contract-agent.md`): the re-check against the sources, the frozen contract, binding notes per task, and what can run in parallel. A fresh Fable agent reviews each feature before its merge, and each task that changes core interfaces, the engine or storage.
- **CPU decides how many run, and the measure is the load, not a head count.** Measured on 2026-12-21: an agent spends most of its time thinking, so six agents hold the 16 cores at a load of 3 to 5, and the peaks come from cold Rust builds that start together (three at once with two gates reached 20 for two minutes). So: at most 4 agents that build Rust at once, each one build at a time, 4 jobs, niced; their starts are staggered, and a task that rebuilds `flow-daemon` is not started beside another cold one. TypeScript-only tasks and agents that mostly read (contract and pre-flight agents, reviewers) are light and run beside them. No new launch while the 5-minute load is above 12; above 16 for five minutes, the next Rust task waits for one to finish. The fast-gate lock (two at a time) and the full-gate lock (one) stay the hard bounds. An implementer runs the fast gate itself; the orchestrator runs the full gate once per feature merge.
- **Features run side by side**, each on its own epic branch cut from `dev`. The orchestrator settles the shared lists at each merge (`lib.rs`, `export.rs`, the migration list, `WORKSPACE_SCHEMA_VERSION`) and regenerates the bindings.

## Ended 2026-12-21: who implemented in Line A while the weekly Claude Code quota was short (user directive 2026-12-20)
The weekly Claude Code quota stood at about 90% used. While that lasted, this section replaced the one below:
- **New implementation and new fix runs of Line A go to Antigravity** through `dispatch.sh <task> --note …` (the tier from the row; a fix round with `--fresh --note …`). Up to **4** `agy` sessions at once for Line A, each free to use its own sub-agents. Opus runs that were already in flight finish.
- **Claude is the quality gate only:** the gate from the shell (`gate.sh`, re-run by the orchestrator on every delivery, whatever the run reports), the orchestrator's own read of every diff, an Opus pass only for the engine, storage or core types, and every merge decision. No implementation on Claude beyond a fix under 25 lines across at most 2 files.
- A daemon task's run does not run the whole fast gate itself (four of seven such runs hit the print timeout on 2026-12-20 while a build ran): it formats, runs clippy on its crate and its own test file, commits and stops; the orchestrator runs the fast gate. Such a run goes out with `--timeout 2400`.
- Line B draws on the same Antigravity quota: the quota guard of `agy-run.sh` stays on, and exit 75 pauses Line A's dispatch, not Line B's.

## Shared machine: one full gate, capped builds (user directive 2026-12-20)
The Mac has 16 cores; both lines, their gates and their Antigravity runs build on it.
- **Locks** (in `gate.sh`; kernel file locks under `.worktrees/_orchestration/locks/`): one full gate at a time across Line A and Line B (a second one waits and says for whom); at most two fast gates, and a third while no full gate runs (2026-12-24: queues of seven gates at a load of 5; 4+4+4 threads stay under the 16 cores). Always run the main checkout's `scripts/orchestration/gate.sh`. `GATE_NO_LOCK=1` only to test the script.
- **Thread caps:** a full gate uses half the cores (8), a fast gate a quarter (4): `CARGO_BUILD_JOBS`, `GOMAXPROCS` (tsc, oxlint), vitest `--maxWorkers`, tsc `--checkers`; Rust tests keep 2 threads. One full gate and two fast gates together stay at the core count. An Antigravity run gets 4 build jobs and runs niced (`agy-run.sh`); the orchestrator's gates keep normal priority.
- **Shared compiled crates:** sccache is not installed (`gate.sh` and `agy-run.sh` use it as `RUSTC_WRAPPER` once it is). Until then `target-seed.sh`: a new `target/wt-<name>` starts as an APFS clone of `target/wt-SEED` (compiled third-party crates only). The seed is a snapshot of one green gate's folder, never a mix of folders (a mixed seed held units Cargo called fresh and rustc refused, E0463 on 2026-12-20); a green Rust gate fills it only when it is missing, and never from a folder that was itself cloned. One shared target folder is not used: worktrees would replace each other's test binaries. Remove `target/wt-SEED` after a big dependency update; the next green gate fills it again.
- **A worktree's tests read its own plugins:** the daemon looks for `plugins/` upward from the running binary when nothing names it, and every target folder is under the main checkout, so `gate.sh` and `agy-run.sh` export `FLOW_PLUGINS_DIR=<worktree>/plugins` (the first full gate of Line B's M1 was red without it). A cargo test run by hand in a worktree needs the same variable.
- **A gate runs under a shell that stays alive:** start it from a background command that waits for it, never with `&` from a command that returns. A test of the orphan cleanup reads the leader of its own process group and fails when that shell is gone (seen 2026-12-20 on COMMENT-04's first gate).
- **Every Antigravity brief** carries `scripts/orchestration/agy-shared-machine.md` (`dispatch.sh` adds it): the shared build settings, narrow verification only (its own test files and crates; never `gate.sh` or a workspace-wide command), one build at a time, niced. The orchestrator runs the gate.
- **If builds still pile up** (the 1-minute load stays above 24 for five minutes while a gate runs), Line A drops to 3 Antigravity sessions until it does not.
- **Line B's checkpoint M1** is reviewed in the tab 3 session, not by Line A's orchestrator session; the rest of Line B starts after it.

## Art and asset rows go to Antigravity (user directive 2026-12-24)
Antigravity's quota is free again (2026-12-24 22:40: Gemini weekly and 5-hour 100%, Claude/GPT weekly 46%). The rows of the art and asset features (`ART`, `MEDIA`, `STUDIO`, and what is left of `ASSET`) are implemented by `agy` through `dispatch.sh <task> --note …` (tier from the row, the quota guard on, up to 4 sessions, a daemon row with `--timeout 2400`); the orchestrator reruns the fast gate on every delivery and merges. Contract rows stay with the orchestrator's Opus agents. Every other Line A row stays on Opus (the section below). Fable reviews Line B's work before it merges into `dev`.

## Who implements in Line A (user directive 2026-12-16 08:45, still in force for Line A)
Line A does not use Antigravity: every Line A task is implemented by an **Opus sub-agent** (the `Agent` tool with `model: opus`) working in its task worktree from the brief `brief.py` prints; Fable orchestrates, writes contracts, applies fixes under 25 lines and merges. Worktrees come from `scripts/orchestration/wt-new.sh <task> task/<task> <feature branch>`; `dispatch.sh` and `agy-run.sh` are not called. Reviews stay as below (a different Opus agent reviews a feature than the ones that built it). The routing table that follows is kept for the record.

## Routing (take the tier from `brief.py --field model`; never upgrade it by hand)
| Tier | Use for |
|---|---|
| Orchestrator, direct edit | Any fix under 25 lines across at most 2 files |
| `gemini-3-flash:high` | Config JSON, codebase exploration, screenshot scripts |
| `gemini-4-neon:medium` | Single-file tests and all fix rounds |
| `gemini-4-neon:high` | Default: UI and route wiring. Never xhigh |
| `gemini-4-carbon:high` | Round 1 only: cross-crate engine and concurrency work. Never fix rounds or merge conflicts |

## Architecture and implementation rules
- **Re-check each epic against its sources before starting it**: its plan section against its epic and feature files, the related specs and the progress files. Settle gaps and contradictions before any dispatch; record the rulings in §5.1.
- **Contract first.** Before dispatching a feature the orchestrator writes and freezes its interfaces, wire types and config schema; the exact signatures go into the briefs.
- **Storage boundary in every contract.** A feature that reads or writes files states where. The answer is the workspace folder, with paths from `WorkspacePaths`, never from the app's data folder.
- **Budget up front.** Every task respects the size budget and the file list that `gate.sh --fast` enforces.
- **Split oversized files first.** No task is dispatched into a file over about 800 lines before that file is split.
- Rust: no `unwrap` / `expect` outside tests, no wildcard enum match arms, no `unsafe`. TypeScript: strict, no `any`, no unsafe `as`. Wire types come from Rust through specta; `bindings.ts` is never edited by hand.
- Tests never call a real CLI (fake CLIs in `tests/fixtures/`). No Docker. No new third-party dependency without an orchestrator decision.

## Review levels (user directive 2026-12-24: the quality and challenge gate runs once per epic)
"Ship" means merge. Nothing below the epic gets a review, a challenge pass or a browser check any more.
- **Per task:** the implementer's `gate.sh --fast --task <id>` must exit 0; the orchestrator glances at the diff stat and file list, then `task-merge.sh`. No per-task review, no per-task browser check.
- **Testing strategy (2026-12-27, both lines):** the whole Rust suite (about 100 daemon test programs) runs only in the full gate, once per epic close and once on `dev` before `main`, one at a time on the machine.
  - **Per task:** `gate.sh <wt> --fast --task <id>` and nothing else. `--fast` always wins over `--rust`; Rust checks run on their own when `crates/` changed.
  - **What the quick gate runs:** library crates (contracts, engine, harnesses, git-cas) run their own suites whole, and a `cargo check --workspace --tests` covers everything downstream. `flow-daemon` / `flow-tauri` run their unit tests plus only the integration files the diff touches, the files that name a changed module, the files that read a changed fixture, and `GATE_TESTS="file1 file2"`. A changed migration or Cargo.toml, or more than 12 changed source files, runs that crate whole.
  - **Failures:** a failing test target is retried once, alone; only a second failure fails the gate. Never rerun a whole gate for a timing failure.
  - **While iterating:** run `cargo test -p <crate> --lib <filter>` and `--test <your file>`, never the whole crate.
  - **One gate per agent run**, at the end; on a failure, fix and rerun the gate once.
- **Per feature:** merge `--no-ff` into its epic branch as soon as its last task is in. No review and no full gate; when the merge needed a conflict fix, a `cargo check --workspace` plus `tsc --build` on the merged tip.
- **Per epic close (the quality and challenge gate, before `dev`):** on the epic branch merged with `dev` in a gate worktree: (1) the full `gate.sh --rust`; (2) one Opus review and challenge of the whole epic diff (`git diff dev...epic/<EPIC>`): correctness, security, the eight hard constraints, the storage boundary, the package graph, `DESIGN.md`; (3) one isolated browser check of the epic's screens through `capture.sh`; (4) the coverage audit against `product-decomposition/` (each feature built or explicitly discarded). Findings go to one Opus fix round on the epic branch, then the full gate once more, then `dev`.
- An epic that hands off to Line B mid-way (H4..H9) runs this gate on the part it hands off, at the handoff.
- Sub-agents cannot ask mid-run: briefs pre-answer. A returned question gets one to three lines and its ruling is recorded here or in §5.1.

## Safety
- Work only in this repository, on task, feature and epic branches. Never commit or push to `main`, never force-push or rewrite history, never delete anything outside the repository. Nothing is pushed unless the user asks.
- The user's own instance (ports 3000 and 5173, `/tmp/prometheon-data`) is never used. Screenshots go through `scripts/orchestration/capture.sh` (ports 3917 / 5917 / 9317), followed by an `lsof` check of those ports.
- The user's email and other personal details never go to an outside service or into a fixture.

## Standing rulings (add here or in §5.1 so a question is never asked twice)
- Definition files are the truth for global agents and flows; `state.db` is an index plus the app's own state about a definition; a row from before that rule wins once (D-060).
- A secret is a value, never a variable's bare name; the patterns live in `definitions/secret-patterns.json` and are read by both languages (D-059).
- User text is never a CLI option; every flag a harness class passes is confirmed against that CLI's help (D-058).
- A run never touches the user's branches; it publishes `prometheon/run-<8 hex>[/<node>]` (D-057). A flow file names agents by id and never holds a command line (D-051, D-054).
- Oversized files (over about 800 lines): a task may make a targeted edit there only when its brief names the function and says to read only that function. New routes go into a new module exposing `<name>_router()`, which the orchestrator merges into `routes::build_router` before the dispatch. Anything broader waits for a split task.
- Branch flow: the orchestrator's contract and pre-wiring commits go on the epic branch and are merged into the feature branch before the next dispatch. A task merges into its feature branch after its fast gate; the feature merges into the epic when its last task is in; the epic reaches `dev` after the epic gate (Review levels, 2026-12-24).
- The gate checks `cargo fmt --all -- --check`, and the size budget is measured on formatted code (Rust unit-test modules inside a source file count as tests). A `[size-ok]` mark counts only when the task's row carries it.
- One concern per daemon task (a store with its hooks, OR its routes), at most two screens per UI task: a row that holds more is split before dispatch. Realistic size per task: about 450 lines of formatted non-test code.
- One Opus pass may cover two task diffs when both are due at the same time.
- Fix rounds go out with `dispatch.sh <task> --fresh --note …` (a resumed round cost twelve times a fresh one on 2026-12-15).
- An agent or flow definition file gets no schema version bump and no migration while every new field is optional.
- Workspace stores: reads open read-only and take no lock; only a write takes the folder lock and upgrades the schema. A GET never changes state and never starts a process.
- **Open Plugin Capability & Optional Graph RAG Plugin (D-070; first given 2026-12-16):** Prometheon supports an open, schema-validated plugin format (`prometheon-plugin.json`) that users and the community can author, install via the Library (local folder or Git source), and enable/disable per project or agent (zero overhead when absent or disabled). Plugins declare capabilities (`mcp_tools`, `skills`, `commands`, `settings_schema`, `inspector_trace`), bare `env_names` only (HC2), and store all plugin indexes/caches strictly under `<workspace>/.prometheon/plugins/<plugin_id>/` via `WorkspacePaths::plugin_data_dir` (HC8). Graph RAG (`FTR-GRAPHSEARCH` — linked Markdown/wiki traversal: `graph_rag_overview`, `graph_rag_search` up to 8 entry points, `graph_rag_open` with link/backlink lines, `notes_left` budget, and recorded Knowledge Path, plus `graph_rag_neighbors`) ships as an optional first-party plugin (`plugins/graph-rag/`) built purely on the open plugin contract (zero hardcoded `graph-rag` branches in Rust/TS engine code, HC1/HC5), accompanied by developer & community authoring documentation in `docs/PLUGINS.md`.
