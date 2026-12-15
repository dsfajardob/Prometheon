# IMPLEMENTATION_PLAN.md — Prometheon

> **START HERE, every session:** read **§7 Live status tracker and resume notes** first. It names what is in progress, the branch, what waits for review, and the exact next step. Then read only the sections that step points to. Do not redo Phase 1 if §7 says it is complete.

This file is the single source of truth for building Prometheon end to end. The orchestrator (Fable) owns it. Sub-agents get self-contained briefs derived from it and need no other context.

---

## 1. Product philosophy and hard constraints

### 1.1 What the product is

Prometheon is a **graphical interface for designing and running AI-agent flows** on top of CLI harnesses the user already has (`claude`, `codex`, `agy`, `pi`, `opencode`, `hermes`). A person draws a team as a graph, runs it step by step, and decides what reaches their own repositories. It runs locally as a desktop app (Tauri v2) and in a browser against the same local daemon.

The target feature set comes from `product-decomposition/`, a catalog of the **reference product "Black Goo"** (22 epics, 151 features, 8 spec versions). That catalog describes a *different codebase* (Python/FastAPI/LangGraph). Prometheon re-implements the product on its own stack (Rust daemon + React 19) under the constraints below.

### 1.2 Hard constraints (non-negotiable; they override the decomposition, the specs and anything else)

| # | Constraint | What it means for every task | How a reviewer checks it |
|---|---|---|---|
| HC1 | **Behavior is code; agents and flows are config.** | Defining or changing an agent or a flow never needs a code change. They are declarative JSON files validated by a typed schema (`definitions/{agents,flows,sessions}/*.json`, `{FLOW_DATA_DIR}/...`). Code implements *kinds* of behavior (a harness class, a node executor, a validation rule); config picks and parameterizes them. | No agent name, flow id, role, prompt, model list or flow-specific branch in Rust/TS source. New agent/flow = new JSON only. Schema validation exists for every new config field, in Rust and TS. |
| HC2 | **No credentials stored locally, ever.** | No vaults, KMS, keychains, secret managers, encrypted stores, `.env` key loaders, or fields that capture a key/token/password. CLIs run as the local user and inherit their own logins. Where the reference product stores a secret, Prometheon stores **a name only** and reads the value from the user's environment at run time, or drops the feature. | `scripts/orchestration/gate.sh` credential grep shows no new hits; no input of type password; no column/field holding a secret; exports and logs never contain values. |
| HC3 | **The product is mainly a graphical interface for generating AI agent flows.** | Features that do not serve designing, running, observing or improving agent flows are discarded or reshaped (see §4). | Each feature in §3 states how it serves the flow GUI. |
| HC4 | **Minimalist design language, with room for user personalization.** | Follow `DESIGN.md` (calm-surface rules, one primary action per view, tokens only). Personalization = themes, layout density, user-authored turns/steps/agents, saved views — never per-feature chrome. | DESIGN.md §6 token grep = 0; reviewer applies the frontend design skills (§1.6). |
| HC5 | **Interface-first.** | Main components are interfaces; sub-components implement them and keep room for their own particularities. Each harness CLI gets **its own screen** implementing the shared harness-screen interface, including that harness's own command display (`/usage` in one, `/status` in Codex). Building those command displays is in scope. | New extension points are declared as a trait/interface in `crates/flow-contracts` or `packages/contracts` *before* implementations. No `match`/`switch` on a concrete harness or node kind outside its implementing class or a registry. |
| HC6 | **Keep the existing UI component architecture.** | pnpm workspace packages `contracts → domain → ui → nodes/inspectors → canvas`, typed `PluginRegistry` (`NodePlugin`, `InspectorPlugin`, `PortSchema`), Zustand stores in `domain`, shared primitives in `@prometheon/ui`, lazy inspectors. New screens plug into this; no new framework, no micro-frontends, no iframes. | Imports respect the package direction; new UI is built from `@prometheon/ui` primitives. |
| HC7 | **Mainly functional programming.** | Pure functions, composition, immutable data, strong typing. Aim for little code; let types and architecture carry the structure. Mutable I/O stays in thin boundary adapters (functional core, imperative shell). | Decision logic is pure and unit-tested; no `any`/`as` in TS, no `unwrap`/`expect`/wildcard match arms in Rust engine/contract crates. |

### 1.3 Standing rules of this repository (from `AGENTS.md` and `DESIGN.md`; still binding)

- **No Docker / containers.** Isolation is host-native: one `git worktree` per parallel branch, hidden refs for loop snapshots, process groups / Job Objects.
- **Instance isolation:** the daemon always honors `--data-dir` and `--port`; nothing hardcodes global paths or ports.
- **Type bridge:** Rust structs in `crates/flow-contracts` generate TypeScript through `specta`; never hand-write duplicate wire types. Evolve wire structs non-destructively (`Option<T>` with `serde(default, skip_serializing_if)`).
- **Targets:** macOS (primary), Windows, Linux, desktop browsers.
- **Tests:** never call real paid CLIs; use `tests/fixtures/` fakes; one `1440x900` viewport for UI tests; no redundant permutation tests.
- **UI vocabulary:** workflow terms (Step, Round, Turn, Conversation), never scheduler jargon. Session views are exactly: Summary, Turn, Board, Plan, Graph, Usage, Assets, Timeline, Replay.

### 1.4 Sources and precedence

When sources conflict: **hard constraints (§1.2) > specs > epic and feature files > progress files.** Every resolution is logged in §5.

| Source | Role |
|---|---|
| `product-decomposition/specs/v1..v6/spec.md` | Closed reference specs: WHAT must exist. v6 wins over earlier ones where they disagree. |
| `product-decomposition/specs/v7,v8/spec.md` | Drafts (proposed): adopted only where §3 says so. |
| `product-decomposition/{epics,features,requirements}/`, `*.jsonl` | Catalog derived from the specs: features, requirements, dependencies, open conflicts. |
| `product-decomposition/progress.json`, `specs/*/PROGRESS.md`, `implementation-*.{csv,jsonl}` | Claims about the **reference codebase**. Not true for this repo. Status in §3 comes from Prometheon's code only. |
| `AGENTS.md`, `DESIGN.md`, `dev_docs/`, `docs/` | Prometheon's own rules, design system and earlier specs. |

### 1.5 Operating model

| Work | Who | How |
|---|---|---|
| Orchestration, this plan, core interfaces, config schemas, shared types, final decisions | **Orchestrator (Fable)** | Writes only those files. Reads review reports and gate output, not full diffs. |
| Default implementation | **Antigravity, `gemini-4-neon-xhigh`** | `scripts/orchestration/agy-run.sh <name> gemini-4-neon-xhigh <worktree> <brief.md>` |
| Heavy implementation (cross-crate engine work, large refactors, tricky concurrency) | **Antigravity, `gemini-4-carbon-high`** | same script, other model id |
| Audit and review before every merge | **Opus sub-agent** | Reads and follows `~/.claude/plugins/cache/ponytail/ponytail/5.3.3/skills/ponytail-review/SKILL.md` on the task diff (and `ponytail-audit/SKILL.md` at epic close). The plugin is not loaded in this project, so the skill file is read directly. |
| UI quality | **Opus reviewer + frontend design skills** | For any UI diff the reviewer also applies `/Users/davsatu313/Documents/Prometheon/.agents/skills/gemini-frontend-design/SKILL.md`, `.agents/skills/shadcn/SKILL.md` and `DESIGN.md` §2.2 + §6. |

Tooling (committed under `scripts/orchestration/`):

- `wt-new.sh <slug> <new-branch> <base-ref>` — creates `.worktrees/<slug>` and links dependencies offline (no `pnpm` inside worktrees).
- `agy-run.sh <name> <model> <cwd> <brief-file>` — runs one Antigravity sub-agent headless (`agy --print … --mode auto --output-format json`), logs to `.worktrees/_orchestration/logs/`.
- `gate.sh <dir> [--rust]` — typecheck, lint, tests, design-token grep, credential grep; `--rust` adds the Specta check, clippy and `cargo test`.
- Briefs live in `.worktrees/_orchestration/briefs/<task-id>.md`, review reports in `.worktrees/_orchestration/reviews/<task-id>.md` (untracked, durable on disk).
- `agy usage` shows Antigravity quota. Claude quota cannot be read from inside a session: see §1.8.

### 1.6 Branching and merge gate

```
feat/002-unified-flow-interactions   (base; never committed to directly, never main)
└─ epic/E00-foundation               (plan, orchestration tooling, core contracts)
   └─ epic/<next epic> …             (STACK: each epic branch starts at the tip of the previous one)
      ├─ feature/<EPIC>-<FTR>        (from its epic branch)
      │  └─ task/<FTR>-<nn>-<slug>   (from its feature branch, one worktree per task)
```

- **Stacked epics.** Epics are built in the order of §6. Each epic branch is created from the tip of the previous epic branch, so later epics build on earlier ones and the whole build is one linear, reviewable sequence. The main checkout always sits on the current (latest) epic branch, which therefore always carries the newest version of this file.
- A feature whose hard dependency lives in a later epic is scheduled inside that later epic's branch window and merged there; §3 records the re-homing.
- **Merge gate, task → feature** (orchestrator decides):
  1. `gate.sh <worktree>` passes (`--rust` when Rust changed).
  2. Opus review with `ponytail-review` on `git diff <feature-branch>...<task-branch>`; hard constraints HC1–HC7 checked explicitly.
  3. UI diff: frontend design skills applied (§1.5), with before/after screenshots when a screen changed.
  4. Findings go back to the same Antigravity model as a fix brief. Only what changed is re-reviewed.
  5. `git merge --no-ff` into the feature branch; delete the task branch and its worktree.
- **Feature → epic:** all tasks merged, `gate.sh` on the feature branch, then `git merge --no-ff` into the epic branch. Update §7 and commit this file.
- **Epic close:** `ponytail-audit` on the packages/crates the epic touched, full `gate.sh --rust`, fix or log findings, then create the next epic branch from this tip.
- Never force-push, never rewrite history, never touch `main`, never delete anything outside the repo.

### 1.7 Task briefs and returns

Every brief is self-contained and has exactly these parts:

1. **Goal** — one paragraph, user-visible outcome.
2. **Plan section** — the §6 task id it comes from.
3. **Files in scope** — exact paths; nothing else may change.
4. **Interfaces to implement or respect** — names and paths of the traits / types / schemas (from §2).
5. **Constraints** — the hard constraints that apply, plus repo rules (strict types, tokens, tests with fake CLIs, no pnpm in worktrees).
6. **Acceptance criteria** — checkable statements, including which tests must exist and pass.
7. **How to verify** — `scripts/orchestration/gate.sh <worktree> [--rust]`.
8. **Return format** — at most 15 lines: files changed, tests run with results, open questions. No long reports. Commit on the task branch; never merge.

Sub-agents check this plan before asking; they batch questions. The orchestrator answers in one to three lines pointing at a plan section, and fixes the plan when a question exposes a gap.

### 1.8 Quota discipline

- Claude Code quota (session, overall, Fable) is the scarce resource; Antigravity quota is abundant. Push every token possible to Antigravity.
- The orchestrator keeps its context lean: summaries and reports, never file dumps or full diffs.
- Opus is used only at merge gates and epic audits.
- At every feature merge: run `agy usage`; record the numbers in §7.
- Claude quota has no in-session readout. Proxy rule: when a usage-limit warning or error appears, or the harness has compacted the conversation twice in one session, bring §7 up to date, commit, and stop cleanly.

---

## 2. Architecture

_Phase 1 in progress — written after the architecture digest (`.worktrees/wt-plan-analysis/_plan_extract/ARCH-digest.md`) is reviewed. Will cover: core interfaces, module boundaries, the config schema for agents and flows, the UI component architecture, shared types._

## 3. Reconciled inventory

_Phase 1 in progress — one row per epic and feature with status (done / partial / missing / discarded) and source files, generated from the verified extraction (`_plan_extract/EPC-*.json`)._

## 4. Discarded features

_Phase 1 in progress._

## 5. Decision log

| # | Decision | Why |
|---|---|---|
| D-001 | The decomposition describes the reference product "Black Goo" at commit `502f07c`, which is not in this repository. Its IMPLEMENTED / VERIFIED claims are ignored; every feature's status is re-verified against Prometheon's code with `path:line` evidence. | "The code is the truth." The claimed codebase is a different one. |
| D-002 | The reference stack (Python, FastAPI, LangGraph, YAML factories, MCP tool server) is not adopted. Prometheon keeps its stack (`AGENTS.md` §2). "YAML import/export" becomes schema-validated JSON definitions. | Repo rules + HC1/HC6. |
| D-003 | Vocabulary mapping: factory → **Flow**; turn (graph) → **Step**; loop group → **Loop** (iterations are **Rounds**); worker → **Agent**; talk line → **Conversation / Talk-Line** edge; session turn stays **Turn**. The session has nine views and never a "Retrospective" tab. | `AGENTS.md` §1 and §6 are Prometheon's product language. |
| D-004 | Review skill: `ponytail-review` at every merge gate, `ponytail-audit` at each epic close, both read from the plugin cache path because the plugin is installed for another project only. | The requested skill is not loadable in this project. |
| D-005 | Branch model is a **stack of epic branches** (§1.6) starting at `epic/E00-foundation` from `feat/002-unified-flow-interactions`. | Features depend across epics (149 hard edges); independent epic branches could not build on each other, and `main` must not be touched. |
| D-006 | Specs read first-hand by the orchestrator: v1 in full; v2 s0–s8, s10, s12, s13, s16; v3 s1, s2, s4, s6, s11; v4 s1, s2, s19–s21; v5 s1, s8; v6 s0–s10; the summary tables of v7 and v8; `conflicts.jsonl` and `gaps.jsonl` in full. The remaining clauses were read by per-feature analyst sub-agents that flag anything touching the hard constraints; flagged clauses are then read first-hand. | Quota discipline versus "read the specs yourself": the decision-bearing parts were read directly. |
| D-007 | Prometheon targets native Windows as well as macOS and Linux. The reference non-goal "no Windows" and the v7 "Windows through WSL2" proposal do not apply. | `AGENTS.md` §1. |
| D-008 | Every secret-storage clause of the reference is discarded: v2 s13.2 step 5 (tool secrets stored locally), v3 s4.2 (env *values* set in the agent form), v3 s6.1 (local model server key), v4 s19.5 (keys at rest in the system keychain), v4 s19.2 (keys in backups). Replacement: configs hold **names only**; values come from the user's own environment; a local model server is an address only. | HC2. |
| D-009 | Container-based parts of v7 are discarded: contained tools, container deliverables, the app as an image. | Docker/containers are banned (`AGENTS.md` §3). |

_More decisions (CON-001 … CON-024 and reconciliation findings) are added when Phase 1 completes._

## 6. Work breakdown

_Phase 1 in progress — epic > feature > task with dependencies, order, branch name, assigned model and acceptance criteria._

---

## 7. Live status tracker and resume notes

### 7.1 Resume notes (update after every merged task; commit with the merge)

- **Phase:** 1 (master plan) — **IN PROGRESS. This file is incomplete: §2, §3, §4, §6 are placeholders.**
- **Branch checked out:** `epic/E00-foundation` (created 2026-12-14 from `feat/002-unified-flow-interactions` @ `47f7323`).
- **Antigravity delegation:** verified working on 2026-12-14 (`agy` 1.5.30, trivial task, 13 s).
- **In progress:** feature extraction by Antigravity analysts — 39 chunks covering all 151 features, each writing `EPC-xxx-pN.json` into `.worktrees/wt-plan-analysis/_plan_extract/` (detached analysis worktree). Plus `ARCH-digest.md` in the same folder.
- **Waiting for review:** nothing.
- **Open decisions:** CON-001 … CON-024 (decide in §5 once extraction is in).
- **Exact next step:**
  1. Check `ls .worktrees/wt-plan-analysis/_plan_extract/ | wc -l` (expect 39 `EPC-*.json` + `ARCH-digest.md`). Re-run missing chunks with the brief template in `.worktrees/_orchestration/phase1/make_briefs.py` and `scripts/orchestration/agy-run.sh`.
  2. `python3 .worktrees/_orchestration/phase1/merge_extract.py <out.json> --digest` to merge and read the digest.
  3. Decide discards and conflicts; write §2–§6; mark Phase 1 complete here; commit.
  4. Start Phase 2 at the first task of §6.

### 7.2 Epic tracker

_Filled when §6 exists._

### 7.3 Quota log

| When | Antigravity (Gemini weekly / 5 h remaining) | Note |
|---|---|---|
| 2026-12-14 19:19 | 73% / 96% | Phase 1 extraction running (9 analysts in parallel) |
