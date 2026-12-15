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

### 2.1 Where the code stands (verified 2026-12-14, evidence in `.worktrees/_orchestration/phase1/ARCH-digest.md`)

| Area | Reality |
|---|---|
| **Real** | Flow-graph engine (validator, SCC loops, scheduler, loop-break policies), headless harness runner with usage/quota parsing, provider detection, git worktree driver + hidden refs, BLAKE3 CAS, SQLite (projects, folders, versioned specs, agents, flows, runs, sessions as JSON), definition loader with schema + secret scan, flow/agent/session-template import/export, session cards CRUD with dependency guard, attention derivation. |
| **Facade (UI or a status flag only)** | Session turn start/complete/retry, pause/resume, YOLO, delivery (a counter, no git), timeline/assets/usage of a session (UI-computed; a 670-line hardcoded demo session is the offline fallback), personalized harness commands (canned text; only `--version` runs). |
| **Unused contract** | `NodeExecutor` has zero implementors; the coordinator matches on `NodeKind` directly. |
| **Against HC1 / HC5** | Harness lists hardcoded in 8+ places; a central `match provider` builds CLI args (and the TS copy has drifted); the model catalog, base flow templates, role slots, agent presets (twice), demo sessions, legacy flow graphs and template-order lists live in code. |
| **HC2** | No violation today. |
| **Size hot spots** | `FlowCanvas.tsx` 6,984 lines, `coordinator.rs` 3,821, `AgentProfileForm.tsx` 3,140, `flowGraphStore.ts` 2,398, `SessionGraphView.tsx` 2,254, `flowEngineClass.ts` 2,231. Split by extracting pure helpers when a task touches them; no big-bang rewrites. |

### 2.2 The central design decision: a session is the run of a flow

Today "flow runs" are real and "sessions" are a facade. The target is **one runtime**: a **Session** executes a **Flow**; each flow **Step** becomes a session **Turn**; a turn runs the step's sub-graph through the existing coordinator; gates, cards, loops (Rounds), conversations, delivery and questions are decisions taken by a **pure session engine** and carried out by a thin imperative driver.

```
event (run finished, card approved, user clicked, timer)        functional core (flow-engine, pure)
        │                                                 ┌───────────────────────────────────────┐
        ▼                                                 │ session_engine::apply(state, event)   │
  EventStore.append  ──────────────────────────────────▶  │ session_engine::decide(state, event)  │
  (persist BEFORE broadcast; seq; replay since_seq)       │   → Vec<SessionCommand>               │
        │                                                 └───────────────┬───────────────────────┘
        ▼                                                                 ▼
  WebSocket broadcast → Zustand stores → views            SessionDriver (flow-daemon, imperative shell):
                                                          StartStepRun · OpenGate · DispatchCard · MergeCard ·
                                                          Deliver · AskUser · Notify · PauseRuns · StopAll
```

Everything a user sees live (turn line, board, timeline, usage, live runs, "Needs you") is derived from the durable event log, never fabricated in the client.

### 2.3 Core interfaces

Rust traits live in `crates/flow-contracts/src/traits.rs` (plus the new modules of §2.6). The orchestrator writes the trait and its types first; sub-agents implement.

| Interface | Role | Implementations |
|---|---|---|
| `CliHarnessBackend` (exists; **extended**) | The complete contract of one CLI harness: `descriptor()`, `capabilities() -> HarnessCapabilities` (typed: resume, fork, reasoning stream, mcp, sub-agents, plan windows, list models), `build_invocation(&AgentInvocation) -> HarnessCommandLine`, `parse_stream_line(&str) -> Vec<HarnessStreamEvent>`, `command_invocation(&HarnessCommandSpec, extra) -> Option<HarnessCommandLine>`, `parse_command_output(...) -> HarnessCommandReport`, `clean_run_env()`, `login_probe()`. | One struct per harness in `crates/flow-harnesses/src/classes/<harness>.rs`: `AntigravityHarness`, `ClaudeCodeHarness`, `CodexHarness`, `PiHarness`, `OpenCodeHarness`, `HermesHarness`. **No `match` on a provider anywhere else.** |
| `HarnessRegistry` (new) | `get(&HarnessId)`, `all()`. Built once from the harness classes + harness definition files. Every list of harnesses in Rust comes from here. | `crates/flow-harnesses/src/registry.rs` |
| `HarnessAdapter` (exists) | Runs one invocation as a subprocess and streams events. | `HeadlessHarnessAdapter` (delegates arg building and stream parsing to the harness class) |
| `NodeExecutor` (exists, unused → **adopted**) + `NodeExecutorRegistry` (new) | One executor per node kind; the coordinator dispatches through the registry. | `StartExecutor`, `InputExecutor`, `AgentExecutor`, `LoopControllerExecutor`, then `CodeExecutor`, `GateExecutor`, `RouterExecutor`, `SubFlowExecutor` |
| `OutputCheck` (new) | `check(&OutputCheckContext) -> OutputCheckResult`, one per `OutputKind` (`text`, `code`, `data`, `verdict`, `asset`, `cards`, `any`). | `crates/flow-engine/src/output_checks/` (pure) + thin git/fs probes in the daemon |
| `SessionEngine` (new, pure functions) | `apply(state, event) -> state`, `decide(state, event) -> Vec<SessionCommand>`, `route_of(flow, tag, folder)`, `waves(cards)`, `disabled_effects(flow, disabled)`, `resolve_agent(layers)`. | `crates/flow-engine/src/session_engine/` |
| `SessionCommandRunner` (new) | Executes `SessionCommand`s (the imperative shell). | `SessionDriver` in `crates/flow-daemon/src/session_driver.rs` |
| `DeliveryDriver` (new) | Git delivery: `ensure_session_branch`, `card_worktree`, `diff`, `merge_card` (as the user), `deliver`, `take_back`, `identity`. | `crates/flow-git-cas/src/delivery.rs` |
| `AgentToolService` (new) + `AgentToolTransport` (new) | The tools an agent calls during a run (`ask_agent`, `ask_user`, `submit_output`, `save_artifact`, `get_artifact`, `state_get/set`, `open_context`). Transports: MCP for harnesses whose capabilities say so, a `prometheon-tool` PATH helper otherwise. Run tickets exist in memory only (HC2). | `crates/flow-daemon/src/tool_service.rs`, `crates/flow-harnesses/src/tool_transport/` |
| `EventStore` (new) / `RunEventSink` (exists) | Append-then-broadcast durable events with `seq`; `replay(since_seq)`. | `crates/flow-daemon/src/event_store.rs` |
| `WorktreeDriver`, `AssetStore`, `CliProviderDetector`, `FlowEngineBackend` (exist) | Unchanged roles. | existing |
| `PlatformServices` (new) | Process tree, notifications, open path, keep-awake behind one trait per OS. | `crates/flow-harnesses/src/platform.rs` refactored |

TypeScript extension points live in `packages/contracts/src/plugins.ts`:

| Interface | Role | Implementations |
|---|---|---|
| `NodePlugin`, `InspectorPlugin`, `PluginRegistry` (exist) | Node cards, config editors, lazy inspectors. | `packages/nodes`, `packages/inspectors`, wired in `packages/canvas/src/registry.ts` |
| `HarnessScreenPlugin` (new, HC5) | `{ harnessClass; ScreenComponent; commandDisplays: Record<commandName, CommandDisplayComponent>; DefaultCommandDisplay }`. The shared `HarnessScreenProps` carry the descriptor, detection state, catalog entry and `runCommand(name) -> HarnessCommandReport`. | One file per harness in `packages/canvas/src/harness/` (`ClaudeCodeScreen.tsx`, `CodexScreen.tsx`, `AntigravityScreen.tsx`, `PiScreen.tsx`, `OpenCodeScreen.tsx`, `HermesScreen.tsx`), each with its own command displays (`/usage` for one, `/status` for Codex), on a shared `HarnessScreenShell`. |
| `SessionViewPlugin` (new) | `{ id; label; isAvailable(session); loadComponent }` for the nine session views; Board availability stays contract-driven. | `packages/canvas/src/session/` |
| `OutputRendererPlugin` (new) | Renders an output by `OutputKind` for review and inspection (diff, cards, verdict, data, asset, text). | `packages/inspectors/src/outputs/` |
| `DefinitionRegistry` (exists) | Single client-side source of agents, flows, session templates, **harness descriptors and the model catalog**. | `packages/domain` |

Rule: the TypeScript side never builds CLI arguments. Command previews come from the daemon, so Rust is the only place that knows a CLI's flags.

### 2.4 Config schemas (HC1)

All definitions are JSON with `schema_version`, validated in Rust (authority) and mirrored by generated TypeScript types. Shipped defaults live in `definitions/`; user files in `{FLOW_DATA_DIR}/` override them **key by key**. Loaders scan directories; no filename list or order array in code (ordering comes from an optional `sort_index`). Unknown keys are preserved. Schema changes are additive, with a pure `migrate(vN) -> vN+1` chain.

| File | Purpose | Key fields |
|---|---|---|
| `definitions/harnesses/<harness_id>.json` (**new**) | Everything about a CLI that is data: the model catalog and its personalized commands. | `harness_id`, `harness_class`, `display_name`, `binary_name`, `install_hint`, `checked_versions`, `capabilities`, `commands[] {name, label, description, args[], output_parser, supports_inline_run}`, `models[] {id, label, efforts[], default_effort, price_per_mtok? {input, output, cached}}`, `default_model`, `login_probe`, `clean_run {env, flags}` |
| `definitions/agents/<agent_id>.json` (exists; v1 → v2 additive) | An agent. | existing: `name`, `role`, `category`, `harness_class`, `provider` (becomes an open `HarnessId` checked against the registry), `model`, `effort`, `system_prompt`, `main_prompt`, `output_contract`, `tools`, `fallback_models`, `budgets`. Added, all optional: `runtime_kind` (`cli_harness` \| `custom_program`), `program {language, source_path, timeout_secs}`, `output_contract.data.fields[]`, `context_mode` (`resume` \| `fresh`), `env_names[]` (**names only**), `consult {max_per_run, depth}`, `sub_agents` (`off` \| `allowed`), `brain_write` |
| `definitions/flows/<flow_id>.json` (exists; additive) | A flow. | `steps[] {id, title, output_name, output_kind, conversation_turns, gate {kind}, check_by?, requires[]}`; `nodes[]` of kind `start \| end \| input \| agent \| loop \| code \| gate \| router \| subflow` — an **agent node references `agent_id`** plus a per-step task override, it never embeds a copy of the agent's CLI or prompt; `edges[] {kind: forward \| loop_back, interaction: output_handoff \| conversation \| next_round, handoff_mode: brief \| pass_through, when?}`; `talk[] {between, direction, max_messages, purpose, steps{…}}`; loop `policy`; `settings {yolo {auto_select, auto_approve_cards, auto_approve_fixes, auto_answer}, max_rounds, delivery_timing, card_commits}`; custom flows: `repeat`, `rules[]`, `limits`, `pins[]` |
| `definitions/sessions/<template_id>.json` (exists) | A session template (turns with `None \| Optional \| Required` outputs). | unchanged |
| `{FLOW_DATA_DIR}/projects/<id>/settings.json` (new) | Project-level overrides and settings. | agent overrides, enabled/disabled nodes, delivery defaults, documents folder, env pass-through **names** |

**Scoped overrides** are data too: `Agent definition → Flow node → Project → Session`, each an `AgentOverride` object; the pure function `resolve_agent(layers)` returns the effective agent plus, for each field, the layer it came from.

**Conditions and rules** (`when`, break rules) use one small whitelisted expression evaluator over `{output, card, iteration, context}`; never `eval`.

### 2.5 Module boundaries

| Layer | Owns | Must not |
|---|---|---|
| `crates/flow-contracts` | Branded ids, wire structs, tagged enums, traits, `specta` export. New modules: `harness.rs`, `session_runtime.rs` (events, commands, gates, card lifecycle), `delivery.rs`, `tools.rs`, `catalog.rs`, `overrides.rs`. | contain logic or I/O |
| `crates/flow-engine` | Pure functions only: graph validation, scheduling decisions, loop breaks, `session_engine/`, `output_checks/`, prompt composition with origins, override resolution, estimates, waves. | touch the filesystem, git, SQLite, network or processes |
| `crates/flow-harnesses` | One module per harness class, `registry.rs`, the subprocess adapter, stream coalescing, tool transports, platform services. | know about sessions, cards or HTTP |
| `crates/flow-git-cas` | Worktrees, hidden refs, CAS, `delivery.rs`. | know about harnesses |
| `crates/flow-daemon` | HTTP/WS routes per area, SQLite, `event_store.rs`, `session_driver.rs`, `tool_service.rs`, directory-scan definition loader, lock, backups. | hold decision logic that belongs in `flow-engine` |
| `crates/flow-tauri` | Boot the daemon, inject its origin. | add IPC commands with product logic |
| `packages/contracts` | Generated `bindings.ts`, plugin interfaces. | import from other workspace packages |
| `packages/domain` | Stores, API clients, `DefinitionRegistry`, pure client-side rules (only where the UI needs instant feedback; the daemon stays the authority). | render UI |
| `packages/ui` | Stateless primitives and page scaffolding. | know domain types beyond contracts |
| `packages/nodes`, `packages/inspectors` | Node plugins and agent editors; lazy drawers and output renderers. | fetch directly (use domain clients) |
| `packages/canvas` | Pages, session views, harness screens, flow editor, the registry wiring. | define wire types |

### 2.6 UI component architecture (kept, HC6)

- Page tree: `FlowWorkbench` → `AppSidebar` + (`FlowsOverviewPage` \| `DedicatedFlowGraphView` \| `WorkspacePages` → Home \| `SessionWorkspace` (nine views) \| `ProjectWorkspaceView` (tabs) \| Dashboard \| Watch \| Agents \| Library).
- New screens plug in through the registry and the navigation store: harness screens (`HarnessScreenPlugin`), session views (`SessionViewPlugin`), output renderers, inspectors. Heavy editors, terminals and viewers stay lazy inside `DrawerShell` / `LazyInspectorHost`.
- Every page uses `PageContainer` + `PageHeader` + `SectionHeading`; controls come from `@prometheon/ui`; `DESIGN.md` §2.2 and §6 apply (one primary action per view, secondary actions in an `ActionMenu`, tokens only).
- State lives in Zustand stores in `packages/domain`, one per area (`navigation`, `flowGraph`, `runTelemetry`, `project`, `agentRoster`, `session`); live data arrives as events over WebSocket and is reduced there. Components never fabricate runtime data: the hardcoded starter sessions are removed and replaced by a config-driven demo (FTR-DEMO).
- Personalization (HC4): theme, density, saved view options, user-authored turns/steps/agents/templates — stored in settings, never as per-feature chrome.

### 2.7 Shared types

Ids: `FlowId`, `NodeId`, `PortId`, `RunId`, `AgentId`, `ProjectId`, `SpecId`, `SessionId`, `TurnId`, `CardId`, **`HarnessId`** (new, open string validated against the registry; replaces the closed `CliProviderId` enum on the wire), `Blake3Hash`.
Values and contracts: `FlowValue`, `PortDataType`, `OutputKind`, `OutputContract`, `LoopPolicy`, `BreakReason`, `EdgeKind`, `EdgeInteraction`.
Session runtime (new, `session_runtime.rs`): `SessionEvent` (tagged: turn/card/run/gate/question/delivery/limit events, each with `seq`, `ts`, ids), `SessionCommand`, `GateKind`, `CardColumn`, `CutRunReason`, `PauseReason`.
Harness (new, `harness.rs`): `HarnessDescriptor`, `HarnessCapabilities`, `HarnessCommandSpec`, `HarnessCommandReport`, `HarnessStreamEvent`, `AgentInvocation`, `HarnessCommandLine`.
All of them are `specta` types; TypeScript never redeclares them.

## 3. Reconciled inventory

Verified against this repository on 2026-12-14 by 39 analyst runs (evidence is `path:line` in Prometheon's code). **151 features: 0 done, 66 partial, 54 missing, 31 discarded.** 120 features are built by this plan. The reference catalog's own IMPLEMENTED / VERIFIED claims describe another codebase and are not used.

Status: **partial** = real working pieces exist but the main user outcome is incomplete; **missing** = nothing substantive; **discarded** = see §4. Size is the effort to finish in Prometheon. "Reshape" notes are orchestrator decisions that override the reference behavior. Reference source of every feature: `product-decomposition/features/<Feature name>.md`, its epic page under `product-decomposition/epics/<epic>/`, and `product-decomposition/requirements/<Feature name>/`.

### EPC-001 Workers — T0, active — Define who can act and under which permissions

Kept 7 of 7. Epic page: `product-decomposition/epics/EPC-001 Workers/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-WORKER Agent profiles | T0 | partial | M | `crates/flow-daemon/src/projects_routes.rs:1079`, `crates/flow-engine/src/project_rules.rs:293` | — |
| FTR-LIBRARY Skills and tool library | T2 | missing | XL | `crates/flow-contracts/src/projects_agents.rs:329`, `crates/flow-daemon/src/projects_routes.rs:852` | No secret capture: MCP tools inherit the user's environment and CLI config (HC2). |
| FTR-OVERRIDES Scoped overrides | T2 | missing | XL | `packages/nodes/src/AgentCard.tsx:446`, `packages/canvas/src/workspace/AgentsTab.tsx:1051` | — |
| FTR-PROGRAM Custom agents | T2 | missing | XL | `crates/flow-contracts/src/projects_agents.rs:397`, `crates/flow-engine/src/project_rules.rs:382` | Custom-program agents declare env NAMES only; values come from the user's environment (HC2). The program is referenced from the agent config. |
| FTR-TRIAL Trial runs | T2 | missing | M | `packages/nodes/src/AgentProfileForm.tsx:1244`, `crates/flow-daemon/src/projects_routes.rs:84` | — |
| FTR-VERSIONS Edit history | T2 | partial | L | `crates/flow-daemon/src/db.rs:266`, `packages/domain/src/flowGraphStore.ts:1479` | — |
| FTR-SCORE Worker performance cards | T3 | partial | L | `packages/nodes/src/AgentCard.tsx:159`, `packages/ui/src/IdenticonAvatar.tsx:54` | — |

### EPC-002 Flow authoring — T0, active — Describe reusable work as a validated graph

Kept 7 of 8. Epic page: `product-decomposition/epics/EPC-002 Flow authoring/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-GRAPH Flow definitions | T0 | partial | L | `crates/flow-contracts/src/lib.rs:520`, `crates/flow-engine/src/flow_engine_class.rs:20` | — |
| FTR-VALIDATE Graph validation | T0 | partial | M | `crates/flow-engine/src/validator.rs:16`, `packages/domain/src/validation.ts:78` | — |
| FTR-CANVAS Pipeline editing | T1 | partial | L | `packages/canvas/src/FlowCanvas.tsx:3945`, `packages/canvas/src/flows/FlowUpperTimelineHeader.tsx:222` | — |
| FTR-CODE Code nodes | T2 | missing | L | `crates/flow-contracts/src/lib.rs:320`, `crates/flow-contracts/src/projects_agents.rs:397` | The script is user data inside the flow file; env names only (HC2). |
| FTR-TEMPLATES Starter flows | T2 | partial | M | `definitions/flows/tpl_software_factory.json:1`, `crates/flow-daemon/src/flow_configs.rs:521` | — |
| FTR-YAML Import and export | T2 | partial | M | `crates/flow-daemon/src/flow_configs.rs:645`, `crates/flow-daemon/src/definitions.rs:231` | Schema-validated JSON definitions instead of YAML; no hosted market; env names only. |
| FTR-ASSISTANT Single prompt assistant | T3 | **discarded** | — | — | §4 |
| FTR-BUILDER Builder conversation | T3 | missing | XL | `crates/flow-daemon/src/routes.rs:63`, `packages/canvas/src/AppSidebar.tsx:71` | Builder runs on the configured orchestrator agent; run tickets stay in memory (HC2). |

### EPC-003 Project context — T0, active — Bind sessions to durable user-owned work

Kept 4 of 4. Epic page: `product-decomposition/epics/EPC-003 Project context/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-FOLDER Repository links | T0 | partial | XL | `crates/flow-daemon/src/fs_browse.rs:41`, `packages/ui/src/FolderPickerModal.tsx:95` | Non-Git folders stay allowed for materialized outputs; code delivery needs a Git folder (init on confirm). Ignored files are copied into worktrees only when the user names them. |
| FTR-PROJECT Project lifecycle | T0 | partial | L | `crates/flow-daemon/migrations/0002_projects_agents.sql:1`, `crates/flow-daemon/src/projects_routes.rs:66` | A project keeps a root folder; folderless sessions are allowed only for flows that return no code. |
| FTR-INSTRUCTIONS Project instructions | T1 | partial | M | `crates/flow-contracts/src/projects_agents.rs:17`, `crates/flow-engine/src/project_rules.rs:51` | — |
| FTR-SPEC Project specifications | T1 | partial | L | `crates/flow-daemon/migrations/0002_projects_agents.sql:26`, `crates/flow-daemon/src/projects_routes.rs:72` | — |

### EPC-004 Session control — T0, active — Advance work and preserve recoverable state

Kept 10 of 10. Epic page: `product-decomposition/epics/EPC-004 Session control/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-GATE Human gates | T0 | partial | L | `crates/flow-daemon/src/sessions_db.rs:265`, `crates/flow-daemon/src/sessions_routes.rs:420` | — |
| FTR-PAUSE Pause and resume | T0 | partial | L | `crates/flow-daemon/src/sessions_routes.rs:88`, `packages/canvas/src/session/SessionWorkspace.tsx:644` | — |
| FTR-RECOVERY Crash recovery | T0 | partial | XL | `crates/flow-daemon/src/run_manager.rs:573`, `crates/flow-daemon/src/lib.rs:147` | — |
| FTR-START Session launch | T0 | partial | XL | `crates/flow-daemon/src/sessions_routes.rs:126`, `packages/canvas/src/session/NewSessionModal.tsx:127` | Turns come from the flow's declarative Steps, never five fixed turn kinds (HC1). |
| FTR-STOP Emergency stop | T0 | partial | M | `crates/flow-harnesses/src/platform.rs:110`, `crates/flow-daemon/src/run_manager.rs:922` | Stop everything in under five seconds; the unrelated keys-at-rest clause is dropped. |
| FTR-TURN Turn transitions | T0 | partial | XL | `crates/flow-engine/src/coordinator.rs:97`, `crates/flow-engine/src/flow_engine_class.rs:287` | Declarative Steps and gates (HC1); no remote workers. |
| FTR-AUTO YOLO decisions | T2 | missing | L | `crates/flow-contracts/src/sessions_turns.rs:335`, `crates/flow-daemon/src/sessions_routes.rs:281` | — |
| FTR-QUEUE Concurrency limits | T2 | partial | L | `crates/flow-engine/src/coordinator.rs:120`, `crates/flow-engine/src/coordinator.rs:1109` | — |
| FTR-TRIGGER Trigger starts | T2 | missing | L | `crates/flow-daemon/src/routes.rs:64`, `packages/canvas/src/workspace/ProjectWorkspaceView.tsx:87` | Time, new-file and local-call triggers only; no mail or outside webhooks. |
| FTR-BREAKPOINT Breakpoints | T3 | missing | L | `crates/flow-engine/src/coordinator.rs:327`, `crates/flow-contracts/src/sessions_turns.rs:355` | — |

### EPC-005 Worker runtime — T0, active — Run a node under an explicit contract

Kept 12 of 12. Epic page: `product-decomposition/epics/EPC-005 Worker runtime/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-INVOKE Invocation lifecycle | T0 | partial | L | `crates/flow-harnesses/src/runner.rs:285`, `crates/flow-engine/src/coordinator.rs:1082` | — |
| FTR-OUTPUT Output enforcement | T0 | partial | L | `crates/flow-contracts/src/projects_agents.rs:338`, `crates/flow-engine/src/project_rules.rs:392` | Output contracts are declarative; the check command lives on the linked folder (v2), not on the agent. |
| FTR-PROMPT Prompt composition | T0 | partial | M | `crates/flow-engine/src/project_rules.rs:75`, `crates/flow-engine/src/project_rules.rs:160` | — |
| FTR-TOOLS Run tools | T0 | missing | L | `crates/flow-contracts/src/projects_agents.rs:329`, `crates/flow-daemon/src/projects_routes.rs:852` | Agent tool service in the Rust daemon with in-memory run tickets; MCP transport where the harness supports it, PATH helper otherwise. |
| FTR-ARTIFACTS Artifacts | T1 | partial | M | `crates/flow-git-cas/src/cas.rs:54`, `crates/flow-daemon/src/db.rs:567` | — |
| FTR-PROVIDER CLI adapters | T1 | partial | L | `crates/flow-harnesses/src/provider_detect.rs:52`, `crates/flow-harnesses/src/classes.rs:275` | CLI harness classes behind `CliHarnessBackend` and the registry; direct model APIs are never added (HC2). |
| FTR-TALK Consultations | T1 | partial | XL | `crates/flow-contracts/src/lib.rs:361`, `crates/flow-contracts/src/projects_agents.rs:382` | — |
| FTR-CATALOG Model catalog | T2 | partial | M | `crates/flow-contracts/src/projects_agents.rs:712`, `crates/flow-harnesses/src/provider_detect.rs:146` | — |
| FTR-FALLBACK Fallback and cut runs | T2 | partial | XL | `crates/flow-contracts/src/projects_agents.rs:492`, `packages/nodes/src/AgentProfileForm.tsx:2234` | — |
| FTR-GUARD Loop and stall guard | T2 | missing | L | `packages/nodes/src/AgentProfileForm.tsx:3081`, `crates/flow-contracts/src/projects_agents.rs:521` | — |
| FTR-LOCAL Local models | T2 | missing | M | `crates/flow-harnesses/src/classes.rs:709`, `crates/flow-contracts/src/projects_agents.rs:836` | Local model server is an address only; no stored key (HC2). |
| FTR-PI Pi provider | T2 | partial | M | `crates/flow-harnesses/src/classes.rs:587`, `crates/flow-harnesses/src/provider_detect.rs:464` | — |

### EPC-006 Custom and composite work — T1, active — Pass structured work between reusable turns and teams

Kept 9 of 10. Epic page: `product-decomposition/epics/EPC-006 Custom and composite work/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-CONTEXT Flow data exchange | T0 | partial | M | `crates/flow-engine/src/validator.rs:106`, `crates/flow-engine/src/coordinator.rs:1445` | Output contracts are declared in agent config, never in program source (HC1). |
| FTR-KEYS Replay safety | T0 | missing | M | `crates/flow-daemon/src/run_manager.rs:699`, `crates/flow-harnesses/src/runner.rs:323` | — |
| FTR-CHANGES Change sets | T1 | missing | L | `crates/flow-git-cas/src/worktree.rs:88`, `crates/flow-git-cas/src/worktree.rs:544` | — |
| FTR-CUSTOM Custom turns | T1 | partial | M | `crates/flow-contracts/src/lib.rs:411`, `crates/flow-daemon/src/flow_configs.rs:309` | Declarative steps; local-model key handling dropped (HC2). |
| FTR-HANDOVER Team handovers | T1 | missing | XL | `packages/canvas/src/pages/WorkspacePages.tsx:1097`, `crates/flow-contracts/src/lib.rs:320` | — |
| FTR-MIXED Mixed flows | T1 | missing | L | `definitions/flows/tpl_software_factory.json:26`, `crates/flow-daemon/src/projects_routes.rs:742` | One flow schema already unifies software and custom steps. |
| FTR-NESTED Child sessions | T1 | missing | XL | `crates/flow-contracts/src/lib.rs:320`, `crates/flow-contracts/src/sessions_turns.rs:326` | — |
| FTR-ROUND Repeating rounds | T1 | partial | L | `crates/flow-engine/src/loop_eval.rs:19`, `crates/flow-engine/src/coordinator.rs:623` | Loops stay bounded (`NonZeroU32`); "until stopped" is an explicit high cap the user sets. |
| FTR-TREE Expanded pipelines | T2 | missing | XL | `packages/canvas/src/FlowCanvas.tsx:6949`, `packages/canvas/src/flows/FlowGraphPaletteSidebar.tsx:49` | — |
| FTR-TRADING Trading example | T4 | **discarded** | — | — | §4 |

### EPC-007 Specification and planning — T1, active — Turn intent into scoped work for an accountable team

Kept 6 of 6. Epic page: `product-decomposition/epics/EPC-007 Specification and planning/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-OWNER Owner routing | T0 | missing | L | `crates/flow-contracts/src/sessions_turns.rs:264`, `crates/flow-daemon/src/sessions_routes.rs:587` | — |
| FTR-CHECKED Checked specification | T1 | missing | L | `definitions/flows/tpl_software_factory.json:28`, `definitions/sessions/tpl_session_software_factory.json:12` | `check_by`, retry cap and protected documents are step config (HC1). |
| FTR-PLAN Plan and waves | T1 | partial | L | `crates/flow-daemon/src/sessions_routes.rs:803`, `crates/flow-daemon/src/sessions_routes.rs:663` | — |
| FTR-TEAM Standard product team | T1 | partial | XL | `definitions/flows/tpl_software_factory.json:1`, `definitions/sessions/tpl_session_software_factory.json:1` | One declarative standard team template; the legacy non-runnable base flow is removed (HC1). |
| FTR-ESTIMATE Estimates | T2 | missing | L | `packages/domain/src/sessionRules.ts:137`, `packages/domain/src/sessionRules.ts:731` | Size defaults and prices come from the harness definition files; estimates are labelled ranges (CON-005). |
| FTR-SIZE Appetite and size | T2 | partial | M | `crates/flow-contracts/src/sessions_turns.rs:246`, `crates/flow-daemon/src/sessions_routes.rs:603` | Appetite and size limits are flow/session config; no PM role hardcoding (HC1). |

### EPC-008 Card completion — T1, active — Implement and judge each unit of software

Kept 10 of 10. Epic page: `product-decomposition/epics/EPC-008 Card completion/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-BOARD Card board | T1 | partial | M | `crates/flow-contracts/src/sessions_turns.rs:235`, `crates/flow-daemon/src/sessions_routes.rs:522` | Columns map from runtime state; Board availability stays contract-driven. |
| FTR-DIFF Diff review | T1 | partial | L | `crates/flow-git-cas/src/worktree.rs:544`, `packages/inspectors/src/AssetAndDiffPanel.tsx:116` | — |
| FTR-INTEGRATION Integration checks | T1 | missing | XL | `crates/flow-contracts/src/sessions_turns.rs:118`, `definitions/sessions/tpl_session_software_factory.json:81` | Integration is a step with a verdict output and a fix loop, declared in the flow; no hardcoded roles (HC1). |
| FTR-QA QA feedback loop | T1 | partial | L | `crates/flow-engine/src/loop_eval.rs:19`, `crates/flow-engine/src/coordinator.rs:677` | Loop and iteration caps come from the flow's loop policy; no hardcoded roles (HC1). |
| FTR-REVIEW Review decisions | T1 | partial | L | `crates/flow-daemon/src/sessions_db.rs:318`, `crates/flow-daemon/src/sessions_routes.rs:704` | — |
| FTR-WORK Card work | T1 | missing | XL | `crates/flow-git-cas/src/worktree.rs:316`, `crates/flow-engine/src/coordinator.rs:86` | Card routing uses the flow's routes (`route_of`); no hardcoded tags (HC1). |
| FTR-COMMENT Inline comments | T2 | missing | M | `crates/flow-daemon/migrations/0003_sessions_turns.sql:1`, `packages/inspectors/src/AssetAndDiffPanel.tsx:368` | — |
| FTR-PREVIEW Isolated preview | T2 | missing | L | `crates/flow-contracts/src/projects_agents.rs:155`, `crates/flow-daemon/migrations/0002_projects_agents.sql:12` | Runs the folder's preview command and opens the system browser; no iframe. |
| FTR-RESULTS Test results | T2 | missing | M | `crates/flow-contracts/src/projects_agents.rs:155`, `crates/flow-contracts/src/projects_agents.rs:353` | — |
| FTR-ADVICE Review advisers | T3 | missing | M | `crates/flow-contracts/src/lib.rs:385`, `crates/flow-contracts/src/sessions_turns.rs:254` | — |

### EPC-009 Git delivery — T0, active — Put approved changes into the correct repositories safely

Kept 6 of 6. Epic page: `product-decomposition/epics/EPC-009 Git delivery/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-GIT Workspace isolation | T0 | partial | L | `crates/flow-git-cas/src/worktree.rs:440`, `crates/flow-git-cas/src/leases.rs:73` | Local repositories only; no remote repos or pull requests. |
| FTR-DELIVERY Target delivery | T1 | missing | XL | `packages/canvas/src/session/SessionWorkspace.tsx:279`, `crates/flow-contracts/src/sessions_turns.rs:118` | Local Git only; no hosting-service pull requests; default timing after each card (CON-001). |
| FTR-DOCUMENTS Documents of record | T1 | partial | L | `crates/flow-daemon/migrations/0002_projects_agents.sql:26`, `crates/flow-daemon/src/projects_routes.rs:543` | Project setting, default OFF to keep the clean-repo guarantee; ON behaves as v6 (CON-002). |
| FTR-FIRST First usable version | T2 | missing | M | `crates/flow-contracts/src/sessions_turns.rs:326`, `crates/flow-contracts/src/sessions_turns.rs:272` | — |
| FTR-IDENTITY Commit identity | T2 | missing | M | `crates/flow-daemon/src/folder_probe.rs:154`, `crates/flow-git-cas/src/worktree.rs:577` | — |
| FTR-UNDO Take back delivery | T2 | missing | M | `packages/canvas/src/session/SessionWorkspace.tsx:291`, `packages/canvas/src/session/SessionWorkspace.tsx:610` | — |

### EPC-010 Retrieval and project memory — T1, active — Ground work in the project’s own references and state

Kept 2 of 9. Epic page: `product-decomposition/epics/EPC-010 Retrieval and project memory/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-FILES Context files | T1 | missing | M | `crates/flow-daemon/migrations/0002_projects_agents.sql:26`, `crates/flow-daemon/src/projects_routes.rs:63` | — |
| FTR-SEARCHCTX Context lookup | T1 | **discarded** | — | — | §4 |
| FTR-STATE Brain state | T1 | missing | L | `crates/flow-contracts/src/projects_agents.rs:520`, `packages/nodes/src/AgentProfileForm.tsx:2732` | — |
| FTR-VAULT Vault linking | T1 | **discarded** | — | — | §4 |
| FTR-EMBED Semantic retrieval | T2 | **discarded** | — | — | §4 |
| FTR-GRAPHSEARCH Graph RAG | T2 | **discarded** | — | — | §4 |
| FTR-NOTES Worker notes | T2 | **discarded** | — | — | §4 |
| FTR-PIPELINE User retrieval pipelines | T2 | **discarded** | — | — | §4 |
| FTR-WRITER Brain Writer | T2 | **discarded** | — | — | §4 |

### EPC-011 Human coordination — T1, active — Connect waiting work to the person responsible

Kept 5 of 5. Epic page: `product-decomposition/epics/EPC-011 Human coordination/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-CHAT Session conversation | T1 | partial | L | `crates/flow-contracts/src/sessions_turns.rs:174`, `crates/flow-daemon/src/sessions_routes.rs:434` | Mention targets and the default responder come from the flow definition. |
| FTR-ORCHESTRATOR Orchestrator | T1 | missing | XL | `packages/canvas/src/AppSidebar.tsx:71`, `crates/flow-contracts/src/sessions_turns.rs:335` | A config-defined agent with a declared command set, not a hardcoded built-in (HC1). |
| FTR-QUESTIONS Worker questions | T1 | missing | XL | `crates/flow-contracts/src/sessions_turns.rs:360`, `packages/domain/src/sessionRules.ts:197` | `ask_user` availability comes from the flow/step config, not from fixed roles (HC1). |
| FTR-ATTENTION Needs you | T2 | partial | M | `crates/flow-daemon/src/sessions_routes.rs:85`, `crates/flow-daemon/src/sessions_db.rs:258` | — |
| FTR-SEARCH Global search | T2 | missing | L | `packages/ui/src/ShadcnOverlays.tsx:775`, `packages/canvas/src/FlowCanvas.tsx:5815` | — |

### EPC-012 Run visibility — T1, active — Explain what happened during and after work

Kept 12 of 12. Epic page: `product-decomposition/epics/EPC-012 Run visibility/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-EVENTS Durable events | T0 | partial | XL | `crates/flow-daemon/src/run_manager.rs:248`, `crates/flow-daemon/src/run_manager.rs:415` | Durable local event log; no external telemetry export. |
| FTR-INSPECT Run inspector | T1 | partial | L | `packages/inspectors/src/NodeInspectorDrawer.tsx:262`, `packages/inspectors/src/AssetAndDiffPanel.tsx:542` | — |
| FTR-LIVE Live activity | T1 | partial | L | `crates/flow-harnesses/src/runner.rs:215`, `crates/flow-harnesses/src/parser.rs:16` | — |
| FTR-EXPORT Session export | T2 | partial | L | `packages/canvas/src/session/SummaryView.tsx:50`, `packages/canvas/src/session/sessionFormatters.ts:253` | — |
| FTR-INSIDE Sub-agent tracing | T2 | missing | XL | `crates/flow-harnesses/src/classes.rs:301`, `crates/flow-harnesses/src/parser.rs:16` | — |
| FTR-PINS Round dashboard | T2 | missing | L | `packages/contracts/src/projectsAgents.ts:81`, `crates/flow-daemon/src/sessions_routes.rs:56` | — |
| FTR-PROJECTDASH Project dashboard | T2 | missing | L | `packages/canvas/src/workspace/ProjectWorkspaceView.tsx:87`, `packages/canvas/src/pages/WorkspacePages.tsx:502` | Measures derive from output contracts and events. |
| FTR-SUMMARY Session summary | T2 | partial | L | `packages/canvas/src/session/SummaryView.tsx:22`, `packages/canvas/src/session/SummaryView.tsx:68` | — |
| FTR-TIMELINE Timeline and replay | T2 | partial | L | `packages/canvas/src/session/TimelineView.tsx:88`, `packages/canvas/src/session/ReplayView.tsx:58` | — |
| FTR-CALENDAR Activity calendar | T3 | missing | M | `packages/canvas/src/home/HomeOverviewPage.tsx:951`, `packages/domain/src/sessionRules.ts:410` | — |
| FTR-COMPARE Session comparison | T3 | missing | M | `crates/flow-daemon/src/sessions_routes.rs:56`, `packages/domain/src/navigationStore.ts:5` | — |
| FTR-WALL Watch wall | T3 | partial | M | `packages/canvas/src/pages/WorkspacePages.tsx:632`, `packages/canvas/src/pages/WorkspacePages.tsx:811` | — |

### EPC-013 Consumption — T2, active — Explain resource use and quota constraints

Kept 4 of 4. Epic page: `product-decomposition/epics/EPC-013 Consumption/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-CONSUMPTION Consumption drill-down | T2 | partial | XL | `packages/canvas/src/pages/WorkspacePages.tsx:502`, `packages/domain/src/sessionRules.ts:410` | — |
| FTR-METER Plan windows | T2 | partial | L | `crates/flow-harnesses/src/parser.rs:134`, `crates/flow-engine/src/loop_eval.rs:30` | — |
| FTR-PRICING Cost accounting | T2 | missing | L | `packages/domain/src/sessionRules.ts:137`, `packages/domain/src/sessionRules.ts:951` | Prices live in harness definition files; no billing env injection (HC2). |
| FTR-USAGE Run usage | T2 | partial | L | `crates/flow-harnesses/src/parser.rs:96`, `crates/flow-daemon/src/db.rs:528` | — |

### EPC-014 Team improvement — T3, active — Improve future runs from recorded performance

Kept 2 of 2. Epic page: `product-decomposition/epics/EPC-014 Team improvement/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-COACH Retrospective | T3 | missing | L | `packages/canvas/src/session/SessionWorkspace.tsx:676`, `packages/canvas/src/session/sessionWorkspace.test.tsx:80` | Proposals appear in the Summary view; never a "Retrospective" tab (AGENTS.md). The coach is a config agent. |
| FTR-LAB Prompt lab | T3 | missing | L | `packages/nodes/src/AgentProfileForm.tsx:1659`, `packages/nodes/src/AgentProfileForm.tsx:1244` | — |

### EPC-015 Asset production — T1, active — Make reviewable media alongside code

Kept 5 of 7. Epic page: `product-decomposition/epics/EPC-015 Asset production/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-ASSETPATH Asset collection | T0 | partial | L | `crates/flow-engine/src/project_rules.rs:272`, `crates/flow-daemon/src/projects_routes.rs:1032` | — |
| FTR-ASSET Asset workers | T1 | partial | XL | `crates/flow-contracts/src/projects_agents.rs:356`, `definitions/agents/agt_starter_artist.json:1` | Assets are produced through the agent's own harness; no API-key engines (HC2); no iframes. |
| FTR-ENGINE Picture generation | T1 | **discarded** | — | — | §4 |
| FTR-MEDIA Media review | T1 | partial | L | `crates/flow-daemon/src/routes.rs:314`, `packages/canvas/src/session/AssetsView.tsx:64` | Media review without iframes; viewers stay lazy inspectors. |
| FTR-ART Art direction | T2 | missing | M | `crates/flow-contracts/src/projects_agents.rs:167`, `packages/canvas/src/workspace/ProjectWorkspaceView.tsx:87` | — |
| FTR-ASSETTOOL External art tools | T2 | **discarded** | — | — | §4 |
| FTR-STUDIO Studio examples | T3 | missing | L | `definitions/flows/tpl_nano_banana_studio.json:3`, `crates/flow-contracts/src/lib.rs:320` | Config-only studio templates; no API-key assumptions (HC2). |

### EPC-016 Workspace navigation — T2, active — Navigate work in a usable local interface

Kept 5 of 5. Epic page: `product-decomposition/epics/EPC-016 Workspace navigation/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-ACCESS Keyboard access | T1 | partial | M | `packages/canvas/src/flows/FlowGraphListView.tsx:159`, `packages/canvas/src/session/SessionGraphView.tsx:1944` | Keyboard access; automated checks stay on the single 1440x900 baseline (AGENTS.md s7). |
| FTR-HOME Home and navigation | T2 | partial | M | `packages/canvas/src/home/HomeOverviewPage.tsx:716`, `packages/canvas/src/AppSidebar.tsx:305` | One project list in the sidebar (the two current lists are merged). |
| FTR-LANGUAGE Language selection | T2 | missing | XL | `packages/canvas/index.html:2`, `packages/canvas/src/AppSidebar.tsx:914` | UI strings only (English + Spanish) with a language picker; wire messages stay coded English. |
| FTR-SHELL Adaptive layout | T2 | partial | L | `packages/canvas/index.html:10`, `packages/ui/src/theme.tsx:23` | Themes and layouts from 1024 px up (desktop baseline); light default per DESIGN.md. |
| FTR-HELP Contextual help | T3 | missing | M | `packages/ui/src/ShadcnOverlays.tsx:977`, `packages/canvas/src/FlowWorkbench.tsx:1036` | — |

### EPC-017 Learning — T3, active — Teach local team operation without spending a plan

Kept 1 of 3. Epic page: `product-decomposition/epics/EPC-017 Learning/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-ACADEMY Academy | T3 | **discarded** | — | — | §4 |
| FTR-DEMO Scripted demo | T3 | missing | L | `crates/flow-contracts/src/projects_agents.rs:167-179`, `crates/flow-daemon/src/lib.rs:152-161` | A fake-harness demo defined as config, replacing the hardcoded starter sessions (HC1). |
| FTR-POPUP Startup tour | T4 | **discarded** | — | — | §4 |

### EPC-018 Local trust and durability — T0, active — Preserve user control, secrets and stored work

Kept 8 of 9. Epic page: `product-decomposition/epics/EPC-018 Local trust and durability/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-CONSENT Execution disclaimer | T0 | partial | M | `packages/nodes/src/AgentProfileForm.tsx:2712`, `packages/nodes/src/AgentCard.tsx:337` | — |
| FTR-ENVIRONMENT Run environment | T0 | missing | L | `crates/flow-harnesses/src/runner.rs:318-329`, `crates/flow-engine/src/coordinator.rs:1249-1262` | Filters what agents may see (names shown, never values); no keychain dependency (HC2). |
| FTR-LOCK Single writer | T0 | missing | S | `crates/flow-daemon/src/lib.rs:132-174`, `crates/flow-daemon/src/db.rs:152-172` | — |
| FTR-ORPHANS Process cleanup | T0 | partial | M | `crates/flow-harnesses/src/platform.rs:9`, `crates/flow-harnesses/src/platform.rs:110` | — |
| FTR-SECRET Secret storage | T0 | **discarded** | — | — | §4 |
| FTR-SECURITY Local request boundary | T0 | partial | S | `crates/flow-daemon/src/lib.rs:57`, `crates/flow-tauri/src/lib.rs:170` | Origin-checked local boundary; the wildcard CORS is removed; no accounts. |
| FTR-STORE Storage compatibility | T0 | partial | M | `crates/flow-tauri/src/lib.rs:96-114`, `crates/flow-daemon/src/main.rs:22-23` | — |
| FTR-BACKUP Backup and restore | T2 | missing | L | `crates/flow-daemon/src/db.rs:512`, `crates/flow-daemon/src/routes.rs:64` | Backups never contain env values or keys (HC2). |
| FTR-RETENTION Retention and recovery | T2 | partial | XL | `crates/flow-daemon/src/projects_db.rs:470`, `packages/nodes/src/AgentProfileForm.tsx:1548` | — |

### EPC-019 Distribution and assurance — T2, active — Install and maintain a working local product

Kept 2 of 3. Epic page: `product-decomposition/epics/EPC-019 Distribution and assurance/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-INSTALL Local installation | T2 | partial | L | `crates/flow-daemon/src/routes.rs:63`, `crates/flow-daemon/src/main.rs:20` | Tauri desktop bundles for macOS, Windows and Linux plus an in-app diagnostics page. |
| FTR-QUALITY Model-free verification | T2 | partial | M | `tests/fixtures/fake-harness.mjs:26`, `tests/fixtures/fake-cli-provider.mjs:5` | — |
| FTR-RELEASE Release packaging | T2 | **discarded** | — | — | §4 |

### EPC-020 Runtime portability — T2, proposed — Proposed portable and constrained execution

Kept 1 of 7. Epic page: `product-decomposition/epics/EPC-020 Runtime portability/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-CONTAINER Contained tools | T2 | **discarded** | — | — | §4 |
| FTR-FENCE Fenced commands | T2 | **discarded** | — | — | §4 |
| FTR-PLATFORM Platform services | T2 | partial | L | `crates/flow-harnesses/src/platform.rs:9`, `crates/flow-tauri/src/lib.rs:96` | One `PlatformServices` trait per OS for process tree, notifications, open path, keep-awake; no secrets or container protocols. |
| FTR-STRICT Strict checks | T2 | **discarded** | — | — | §4 |
| FTR-WINDOWS WSL support | T2 | **discarded** | — | — | §4 |
| FTR-IMAGE App image | T3 | **discarded** | — | — | §4 |
| FTR-PACKAGE Container deliverables | T3 | **discarded** | — | — | §4 |

### EPC-021 Connected knowledge — T2, proposed — Proposed time-aware evidence for work

Kept 1 of 6. Epic page: `product-decomposition/epics/EPC-021 Connected knowledge/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-KG Temporal knowledge graph | T2 | **discarded** | — | — | §4 |
| FTR-MEMORY Agent memory | T2 | **discarded** | — | — | §4 |
| FTR-PACK Card context packs | T2 | **discarded** | — | — | §4 |
| FTR-RAG2 Budgeted graph retrieval | T2 | **discarded** | — | — | §4 |
| FTR-PICTURES Picture references | T3 | **discarded** | — | — | §4 |
| FTR-SEEN Context inspection | T3 | missing | M | `crates/flow-contracts/src/projects_agents.rs:683`, `crates/flow-engine/src/project_rules.rs:61` | Prompt-by-source-and-tokens view inside the run inspector. |

### EPC-022 Assisted oversight — T2, proposed — Proposed monitored automation

Kept 1 of 6. Epic page: `product-decomposition/epics/EPC-022 Assisted oversight/`.

| Feature | Tier | Status | Size | Evidence in Prometheon | Note |
|---|---|---|---|---|---|
| FTR-LEARNED Learned decisions | T2 | **discarded** | — | — | §4 |
| FTR-WATCHDOG Watchdog | T2 | **discarded** | — | — | §4 |
| FTR-BREAKER Breaker | T3 | missing | L | `definitions/flows/tpl_software_factory.json:186-268`, `crates/flow-contracts/src/sessions_turns.rs:254-280` | Config-only: a disabled-by-default adversarial tester agent and template step (CON-023); no engine code (HC1). |
| FTR-NIGHT Night shift | T3 | **discarded** | — | — | §4 |
| FTR-POINT Point and tell | T3 | **discarded** | — | — | §4 |
| FTR-VISUAL Visual checks | T3 | **discarded** | — | — | §4 |

## 4. Discarded features

31 features are not built. Each can be revisited only by changing a hard constraint or this section.

| Feature | Epic | Tier | Reason |
|---|---|---|---|
| FTR-ASSISTANT Single prompt assistant | EPC-002 | T3 | Superseded in the reference by the Builder conversation (FTR-BUILDER). |
| FTR-TRADING Trading example | EPC-006 | T4 | T4 example that needs bundled Python programs per flow (HC1); not needed to design or run flows. |
| FTR-EMBED Semantic retrieval | EPC-010 | T2 | Downloadable embedding runtime for retrieval; knowledge-base subsystem, not flow authoring (HC3). |
| FTR-GRAPHSEARCH Graph RAG | EPC-010 | T2 | Graph RAG over the vault; depends on FTR-VAULT (discarded). |
| FTR-NOTES Worker notes | EPC-010 | T2 | Agents writing notes into the vault; depends on FTR-VAULT (discarded). |
| FTR-PIPELINE User retrieval pipelines | EPC-010 | T2 | User retrieval pipelines; depends on the discarded retrieval stack and on stored env values (HC2). |
| FTR-SEARCHCTX Context lookup | EPC-010 | T1 | Chunk search over context files; retrieval subsystem (HC3). Context reaches agents through Input nodes, pinned context files (FTR-FILES) and project instructions. |
| FTR-VAULT Vault linking | EPC-010 | T1 | Obsidian vault linking; knowledge-base subsystem, not flow authoring (HC3). |
| FTR-WRITER Brain Writer | EPC-010 | T2 | Built-in Brain Writer agent and a fixed sixth turn (HC1); depends on FTR-VAULT (discarded). |
| FTR-ASSETTOOL External art tools | EPC-015 | T2 | Cloud art tools that need API keys (HC2). |
| FTR-ENGINE Picture generation | EPC-015 | T1 | Stores Gemini / OpenAI API keys for picture engines (HC2). Pictures come from the agent's own harness (FTR-ASSET). |
| FTR-ACADEMY Academy | EPC-017 | T3 | Lesson tracks and content; does not serve flow design (HC3). First use is covered by FTR-DEMO and FTR-HELP. |
| FTR-POPUP Startup tour | EPC-017 | T4 | Already removed in the reference (superseded by onboarding). |
| FTR-SECRET Secret storage | EPC-018 | T0 | HC2: keychain / secret-file storage is forbidden. Only user-only file permissions (0600/0700) survive, folded into FTR-STORE. |
| FTR-RELEASE Release packaging | EPC-019 | T2 | The reference owner's public-repository publishing process (history rewrite, credits, license) plus keychain migration (HC2); not product behavior. |
| FTR-CONTAINER Contained tools | EPC-020 | T2 | Runs project commands in containers; Docker/containers are banned (AGENTS.md s3). |
| FTR-FENCE Fenced commands | EPC-020 | T2 | OS-level sandboxing of runs (v7 draft, per-OS, XL); not flow authoring (HC3). Isolation stays worktrees + process groups, with the execution disclaimer (FTR-CONSENT). |
| FTR-IMAGE App image | EPC-020 | T3 | Ships the app itself as a container image; containers are banned. |
| FTR-PACKAGE Container deliverables | EPC-020 | T3 | Builds and runs container images as deliverables; containers are banned. |
| FTR-STRICT Strict checks | EPC-020 | T2 | About the reference's Python lint/type tooling; Prometheon's Rust + TypeScript strictness already exceeds it. Boundary validation of CLI output is covered by FTR-PROVIDER. |
| FTR-WINDOWS WSL support | EPC-020 | T2 | WSL2 proposal is superseded: Prometheon targets native Windows (AGENTS.md s1). |
| FTR-KG Temporal knowledge graph | EPC-021 | T2 | v8 draft knowledge-graph database; a knowledge-base subsystem, not flow authoring (HC3). |
| FTR-MEMORY Agent memory | EPC-021 | T2 | Per-agent memory vaults (v8 draft); knowledge-base subsystem, not flow authoring (HC3). |
| FTR-PACK Card context packs | EPC-021 | T2 | Depends on the discarded knowledge graph (v8 draft). |
| FTR-PICTURES Picture references | EPC-021 | T3 | Depends on the discarded knowledge graph and media stack (v8 draft); CON-021 moot. |
| FTR-RAG2 Budgeted graph retrieval | EPC-021 | T2 | Depends on the discarded knowledge graph (v8 draft); not flow authoring (HC3). |
| FTR-LEARNED Learned decisions | EPC-022 | T2 | Learned auto-approval of gates (v8 draft); CON-024 keeps decisions manual. |
| FTR-NIGHT Night shift | EPC-022 | T3 | Unattended maintenance jobs (v8 draft); does not serve flow design (HC3). |
| FTR-POINT Point and tell | EPC-022 | T3 | Needs an embedded preview, browser automation and a code graph (v8 draft); weak fit (HC3). |
| FTR-VISUAL Visual checks | EPC-022 | T3 | Bundles browser automation for screenshots (v8 draft); weak fit (HC3). Agents take pictures with their own tools. |
| FTR-WATCHDOG Watchdog | EPC-022 | T2 | v8 draft that assumes a container sandbox (CON-022) and a built-in special agent (HC1). |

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

| D-010 | **No feature of the catalog is done in Prometheon** (0 done, 67 partial, 84 missing). In particular the session layer is a facade: starting or completing a turn, pause/resume, YOLO and delivery only flip stored fields, and usage/timeline/assets are computed or fabricated in the client. The plan therefore builds one real runtime (§2.2) instead of polishing the facade. | Analyst evidence, `ARCH-digest.md` §5. |
| D-011 | 31 features are discarded (§4): everything that stores credentials (HC2), everything that needs containers, the retrieval / knowledge-base stack and most unscheduled v7–v8 drafts (HC3), and items the reference itself retired. | HC2, HC3, Docker ban. |
| D-012 | Fixed turn kinds of the reference (Spec, Planning, Implementation, Review, Integration, Brain) become **declarative Steps** of a flow with typed outputs, gates and loops. The standard product team is a flow definition, not code. | HC1; `AGENTS.md` §1. |
| D-013 | Agent nodes in a flow reference `agent_id`; they never embed a copy of the agent's CLI, arguments or prompt. Effective settings are resolved at run time through the layers Agent → Flow node → Project → Session. | HC1; today's templates duplicate CLI and prompt fields per node. |
| D-014 | The model catalog, each harness's personalized commands, capabilities, checked versions and prices are data in `definitions/harnesses/<id>.json`. A new CLI is a harness class plus a definition file; a new model is a JSON edit. | HC1, HC5; v1 s10.8 and v5 s8.4 say the same. |
| D-015 | TypeScript never builds CLI arguments. The Rust harness class is the only place that knows a CLI's flags; the UI asks the daemon for a preview. | Rust and TypeScript argument builders have already drifted for every harness. |
| D-016 | Agent tools (`ask_agent`, `ask_user`, `submit_output`, artifacts, state) are served by the Rust daemon. Transport is MCP where the harness supports it and a `prometheon-tool` PATH helper otherwise. Run tickets live in memory only and are never written to disk. | HC2; the reference used a Python MCP server. |
| D-017 | Security gaps found by the analysts are fixed in E00, before feature work: the daemon's wildcard CORS is replaced by an Origin check (FTR-SECURITY) and a single-writer lock is added (FTR-LOCK). | Both are T0; any local page can command the daemon today. |
| D-018 | The hardcoded demo sessions and synthetic quota numbers are deleted (FND-23). "Real numbers only" (v6 principle 4): the UI shows empty states until real events exist. A config-driven demo on the fake harness replaces them (FTR-DEMO). | HC1; v6 s0.1. |
| D-019 | Flow validation never blocks saving a draft: errors are shown and only **running** an invalid flow is refused. | The reference allows work-in-progress saves; Prometheon blocks them today. |
| D-020 | Code delivery needs a Git folder (the app offers `git init` with a preview on confirm). Non-Git folders stay allowed for materialized outputs and assets. A project keeps a root folder; a session without a writable folder is allowed only for flows that return no code. | Reconciles v2 s5.1 with Prometheon's existing non-Git support. |
| D-021 | The check command of `code` outputs lives on the linked folder, not on the agent's output contract. | v2 s3.2 supersedes v1; the agent-level field is unused today. |
| D-022 | Repository rules win over the reference's test and layout matrix: UI tests run at one `1440x900` viewport; layouts are supported from 1024 px; the default theme is light with the user's choice persisted. | `AGENTS.md` §7, `DESIGN.md`. |
| D-023 | The "Retrospective" of the reference is delivered as Coach proposals inside the Summary view; there is no tenth session tab. | `AGENTS.md` §6 fixes the nine views. |
| D-024 | The sidebar's two project lists (folder-backed Workspaces and the legacy local Projects) are merged into one. The legacy non-runnable `Software Team Flow` and the declarative `Software Factory` template become one standard team definition. | Duplicated concepts found in the code. |
| D-025 | Language support is UI strings only (English and Spanish) with a picker; daemon messages stay coded English. | Full wire localization is XL and does not serve flow authoring; a picker is personalization (HC4). |
| D-026 | **CON-001 Delivery timing:** delivery timing is a flow/project setting; the default is **after each Done card** (v6 s6.1), with a delivery bar that says Integration has not checked the round yet. `after_round` and `manual` stay. | Latest closed spec wins; it is config, not code. |
| D-027 | **CON-002 Repository documents:** "documents of record" is a project setting, **off by default** to keep Prometheon's clean-repo guarantee; when on it behaves as v6 s6.2 (committed as the person on the session branch). | Reconciles v6 with the repo's own principle; config, not code. |
| D-028 | **CON-003:** after a restart sessions wait; continuing automatically is an opt-in setting. **CON-004:** the session header always shows Pause or Resume beside the contextual action. **CON-005:** an estimate without history is shown as a labelled rough range from catalog defaults. **CON-006:** YOLO never passes a failed spec check. **CON-007:** agents outside the round's team are dimmed and can still be consulted. **CON-008:** usage of deleted sessions stays under its project. **CON-009:** plan attribution needs a reading no older than seven days. **CON-010:** a pause lets a child session finish its current turn. | The catalog's recommended options, all consistent with v6 and the hard constraints. |
| D-029 | **CON-011, 012, 013, 014, 016, 017, 018, 019, 020, 021, 022, 024** are moot: their features are discarded (§4). **CON-015:** native Windows runtime. **CON-023:** the breaker ships as a disabled config agent. | Follows from §4 and D-007. |
| D-030 | A feature whose hard dependency is built in a later epic is split: the dependent tasks are carried over to that later epic (listed there in §6). | Keeps the stack linear (D-005). |
| D-031 | Antigravity capacity measured in Phase 1: 13 M tokens used 4% of the weekly Gemini quota and 17% of a five-hour window. The build is paced by the five-hour window; the orchestrator checks `agy usage` at every feature merge and pauses dispatch below 15% of a window. | Keeps the unattended run from stalling mid-task. |

## 6. Work breakdown

**27 tasks** across E00 and 0 epics. Not yet broken down: EPC-001, EPC-002, EPC-003, EPC-005, EPC-004, EPC-009, EPC-007, EPC-008, EPC-012, EPC-011, EPC-013, EPC-006, EPC-018, EPC-016, EPC-015, EPC-010, EPC-014, EPC-017, EPC-019, EPC-020, EPC-021, EPC-022.

**Order of the epic stack** (each epic branch starts at the tip of the previous one): `E00` → `EPC-001` → `EPC-002` → `EPC-003` → `EPC-005` → `EPC-004` → `EPC-009` → `EPC-007` → `EPC-008` → `EPC-012` → `EPC-011` → `EPC-013` → `EPC-006` → `EPC-018` → `EPC-016` → `EPC-015` → `EPC-010` → `EPC-014` → `EPC-017` → `EPC-019` → `EPC-020` → `EPC-021` → `EPC-022`.
Rationale: contracts and config-driven foundations first; then who can act (Workers) and what can be drawn (Flow authoring, Project context); then the run of one agent (Worker runtime) before the run of a whole session (Session control); then what software sessions need (Git delivery, Specification and planning, Card completion); then seeing and steering runs (Run visibility, Human coordination, Consumption); then composition (Custom and composite work); then hardening, navigation, assets and the rest.

**Naming.** Epic branch `epic/<EPIC>-<name>`; feature branch `feature/<EPIC>-<FTR short name>`; task branch `task/<task id>` (one worktree per task: `scripts/orchestration/wt-new.sh <task id> task/<task id> <feature branch>`). A task is done when its acceptance items hold, `scripts/orchestration/gate.sh` passes and the review verdict is Ship (§1.6).
**Models.** `neon-xhigh` = `gemini-4-neon-xhigh` (default); `carbon-high` = `gemini-4-carbon-high` (heavy); `orchestrator` = written by Fable.
**Kinds.** contract (wire types, schemas) · engine (pure logic, `crates/flow-engine`) · daemon (routes, SQLite, drivers) · harness (`crates/flow-harnesses`) · git (`crates/flow-git-cas`) · ui · config (definition files) · test.
**Carried-over tasks** are parts of an earlier epic's feature that need something built later; they are listed under the epic where they become possible and get their files and acceptance criteria written when reached.

### E00 Foundation — branch `epic/E00-foundation`

The architecture of plan section 2 exists in code: harnesses, nodes, definitions and session runtime are interface-driven and config-driven, so every later epic adds behavior without hardcoding agents, flows or CLIs.

#### FND-CONTRACTS Core contracts — branch `feature/E00-FND-CONTRACTS`

The orchestrator writes the core traits, shared types, config schema structs and TypeScript plugin interfaces of plan section 2.3, 2.4 and 2.7.

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **FND-01** | Write harness contracts and the extended harness trait | contract | orchestrator | `crates/flow-contracts/src/harness.rs (new)`, `crates/flow-contracts/src/traits.rs`, `crates/flow-contracts/src/lib.rs` | — | CliHarnessBackend gains build_invocation, parse_stream_line, command_invocation, parse_command_output, capabilities as typed struct, clean_run_env and login_probe with default impls that keep the six classes compiling · HarnessRegistry trait exposes get and all · All new types derive specta::Type and serde; cargo clippy passes with -D warnings |
| **FND-02** | Write session runtime, delivery, tool and event contracts | contract | orchestrator | `crates/flow-contracts/src/session_runtime.rs (new)`, `crates/flow-contracts/src/delivery.rs (new)`, `crates/flow-contracts/src/tools.rs (new)`, `crates/flow-contracts/src/traits.rs`, `crates/flow-contracts/src/lib.rs` | FND-01 | Every trait of plan section 2.3 that is marked new exists with documented methods · SessionEvent and SessionCommand are tagged enums with seq, timestamp and ids, exported through specta · No logic and no I/O in flow-contracts; clippy passes |
| **FND-03** | Write the config schema structs for harnesses, agents v2, flows and project settings | contract | orchestrator | `crates/flow-contracts/src/catalog.rs (new)`, `crates/flow-contracts/src/overrides.rs (new)`, `crates/flow-contracts/src/projects_agents.rs`, `crates/flow-contracts/src/lib.rs` | FND-01 | HarnessDefinitionFile models models, efforts, prices, commands, capabilities, checked versions · AgentConfigFile additions are optional with serde default and skip_serializing_if so existing files still load · FlowConfigFile models steps with gate and check_by, the node kinds of plan section 2.4, talk rules and settings; env fields are names only |
| **FND-04** | Write the TypeScript plugin interfaces and regenerate bindings | contract | orchestrator | `packages/contracts/src/plugins.ts`, `packages/contracts/src/bindings.ts`, `packages/contracts/src/index.ts` | FND-01, FND-02, FND-03 | PluginRegistry gains getHarnessScreen, listSessionViews and getOutputRenderer with typed defaults · pnpm run types:verify passes after regenerating bindings.ts · tsc --build and oxlint pass |

#### FND-HARNESS Interface-first harness layer — branch `feature/E00-FND-HARNESS`

Each CLI harness owns its argument building, stream parsing and real personalized commands behind CliHarnessBackend; the model catalog and command lists are data in definitions/harnesses.

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **FND-10** | Move invocation building into each harness class | harness | carbon-high | `crates/flow-harnesses/src/classes.rs`, `crates/flow-harnesses/src/classes/ (new modules, one per harness)`, `crates/flow-harnesses/src/provider_detect.rs`, `crates/flow-harnesses/src/runner.rs`, `crates/flow-daemon/src/projects_routes.rs` | FND-01 | The central build_cli_invocation_args match is deleted; each of the six classes builds its own command line · Existing args per harness are preserved byte for byte (golden tests per harness) · No match on a provider outside crates/flow-harnesses/src/classes/ · cargo test --workspace passes |
| **FND-11** | Move stream parsing behind each harness class | harness | carbon-high | `crates/flow-harnesses/src/parser.rs`, `crates/flow-harnesses/src/classes/`, `crates/flow-harnesses/src/runner.rs`, `tests/fixtures/fake-cli-provider.mjs` | FND-10 | The runner asks the harness class to parse each output line; the generic JSON usage/quota parser is a shared pure helper · Unknown event kinds are counted and reported, never dropped silently · Parser tests run on recorded fixture lines for every harness |
| **FND-12** | Ship harness definition files and load the catalog from them | config | neon-xhigh | `definitions/harnesses/ (new: one JSON per harness)`, `crates/flow-daemon/src/definitions.rs`, `crates/flow-contracts/src/projects_agents.rs`, `scripts/sync-definitions.mjs`, `packages/domain/src/generatedDefinitions.ts`, `packages/domain/src/definitionRegistry.ts` | FND-03 | Six harness files hold models, efforts, default model, personalized commands and capabilities · static_catalog_models and every hardcoded model name or command list in Rust and TypeScript are removed · A user file in {FLOW_DATA_DIR}/harnesses overrides shipped values key by key and unknown keys survive a round trip · Adding a model needs only a JSON edit (test proves it) |
| **FND-13** | Adopt the harness registry and the open HarnessId everywhere | harness | carbon-high | `crates/flow-harnesses/src/registry.rs (new)`, `crates/flow-harnesses/src/classes.rs`, `crates/flow-harnesses/src/provider_detect.rs`, `crates/flow-contracts/src/projects_agents.rs`, `crates/flow-daemon/src/agent_configs.rs`, `crates/flow-daemon/src/projects_routes.rs` | FND-10, FND-12 | ALL_CLI_PROVIDERS, harness_backend_for and every enum match on a provider are replaced by registry lookups · Existing agent files and stored rows still load (wire values unchanged) · An agent naming an unknown harness is rejected with the list of known ones · types:verify, clippy and all tests pass |
| **FND-14** | Run real personalized commands and return structured reports | harness | carbon-high | `crates/flow-harnesses/src/classes/`, `crates/flow-daemon/src/agent_configs.rs`, `crates/flow-daemon/src/routes.rs`, `tests/fixtures/fake-cli-provider.mjs`, `crates/flow-harnesses/tests/` | FND-13 | A personalized command runs the CLI's real subcommand with stdin closed and a bounded timeout, never a canned text · Each harness parses its own output into HarnessCommandReport sections; unparsed output is returned raw and flagged · A command the definition file does not list is refused · Tests use the fake CLI only |
| **FND-15** | Remove TypeScript argument building and duplicated harness lists | ui | neon-xhigh | `packages/domain/src/harnessClasses.ts`, `packages/domain/src/harnessApiClient.ts`, `packages/nodes/src/agentHelpers.ts`, `packages/nodes/src/harnessNodePlugin.tsx`, `packages/canvas/src/workspace/AgentsTab.tsx`, `crates/flow-daemon/src/routes.rs` | FND-13 | TypeScript never builds CLI args: command previews come from a daemon endpoint · Harness display names, binaries, commands and models in the UI come from the registry data, with no per-harness switch outside harness screen files · All existing UI tests pass |

#### FND-DEFINITIONS Definitions as the only source of agents and flows — branch `feature/E00-FND-DEFINITIONS`

Agents, flows, templates and role presets come only from definition files; loaders scan directories; nothing about a specific agent or flow lives in code.

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **FND-20** | Load definitions by directory scan without filename lists | daemon | neon-xhigh | `crates/flow-daemon/src/definitions.rs`, `crates/flow-daemon/build.rs (new)`, `crates/flow-daemon/src/agent_configs.rs`, `crates/flow-daemon/src/flow_configs.rs`, `crates/flow-daemon/src/sessions_routes.rs`, `scripts/sync-definitions.mjs` | FND-03 | EMBEDDED_* filename lists and the CANONICAL_*_ORDER arrays are gone; the embedded fallback is generated from the directory at build time · Order comes from an optional sort_index field, then the id · Dropping a new JSON file into definitions/ or the data dir makes it appear after a restart with no code change (test) |
| **FND-21** | Serve agent presets from definitions and add the Hermes agent | ui | neon-xhigh | `packages/nodes/src/agentHelpers.ts`, `packages/nodes/src/harnessNodePlugin.tsx`, `packages/nodes/src/AgentProfileForm.tsx`, `packages/canvas/src/pages/WorkspacePages.tsx`, `definitions/agents/agt_cli_hermes.json (new)`, `packages/domain/src/generatedDefinitions.ts` | FND-12 | AGENT_BUILDER_PRESETS, HARNESS_PROFILE_PRESETS and AGENT_NODE_ROLE_PRESETS are removed; palettes and the new-agent form list what the definitions hold · A Hermes CLI agent definition exists and validates · No agent name, role or prompt literal remains in packages/ outside tests |
| **FND-22** | Turn code-built flows and base templates into flow definitions | daemon | carbon-high | `packages/domain/src/templates.ts`, `crates/flow-contracts/src/projects_agents.rs`, `crates/flow-daemon/src/projects_routes.rs`, `definitions/flows/`, `packages/canvas/src/workspace/BaseFlowCanvas.tsx`, `packages/canvas/src/workspace/FlowsTab.tsx` | FND-20 | createParallelFanOutFlow, createBoundedLoopFlow, seeded_flow_templates and the FLOW_TEMPLATE_* constants are replaced by JSON flow definitions · run_project_flow runs any flow definition and has no branch on a template id or slot name · The project Flows tab lists flows from definitions and still binds agents to their steps |
| **FND-23** | Delete fabricated runtime data from the client | ui | neon-xhigh | `packages/domain/src/sessionRules.ts`, `packages/domain/src/sessionStore.ts`, `packages/domain/src/definitionRegistry.ts`, `packages/nodes/src/AgentProfileForm.tsx`, `packages/canvas/src/home/HomeOverviewPage.tsx` | — | createStarterSessions and every synthetic quota window, token count or timeline are removed · With no data the screens show their one-line empty states · No number shown to the user is invented client-side (tests assert empty state) |
| **FND-24** | Make flow agent nodes reference agents by id | engine | carbon-high | `crates/flow-contracts/src/lib.rs`, `crates/flow-engine/src/flow_engine_class.rs`, `crates/flow-engine/src/session_engine/resolve_agent.rs (new)`, `crates/flow-daemon/src/flow_configs.rs`, `packages/domain/src/flowEngineClass.ts`, `definitions/flows/` | FND-13, FND-20 | An agent node stores agent_id plus an optional per-step task override and no copy of cli_bin, args or prompt · resolve_agent(layers) is a pure function returning the effective agent and the layer of each field, with tests · The four shipped templates are migrated and run with the fake CLI · Editing an agent definition changes the next run of every flow that uses it |

#### FND-EXECUTORS Node executors — branch `feature/E00-FND-EXECUTORS`

The coordinator dispatches every node through the NodeExecutor registry so new node kinds are added as executors, not as match arms.

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **FND-30** | Adopt the NodeExecutor registry in the coordinator | engine | carbon-high | `crates/flow-engine/src/coordinator.rs`, `crates/flow-engine/src/executors/ (new)`, `crates/flow-contracts/src/traits.rs`, `crates/flow-daemon/src/run_manager.rs` | FND-02 | Start, Input, Agent and LoopController run through executors registered by node kind; coordinator.rs has no execution match on NodeKind · Scheduling decisions stay pure functions; behavior and all existing engine tests are unchanged · An unknown node kind fails validation with a clear error |

#### FND-EVENTS Durable events — branch `feature/E00-FND-EVENTS`

Every runtime event is persisted with a sequence number before it is broadcast, and a reconnecting client replays from the last sequence it saw.

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **FND-40** | Persist events before broadcast and replay by sequence | daemon | carbon-high | `crates/flow-daemon/src/event_store.rs (new)`, `crates/flow-daemon/migrations/ (new migration)`, `crates/flow-daemon/src/run_manager.rs`, `crates/flow-daemon/src/routes.rs`, `crates/flow-daemon/src/db.rs`, `packages/domain/src/apiClient.ts` | FND-02 | An events table stores seq, scope ids, type, timestamp and payload; an event is committed before any subscriber sees it · The WebSocket accepts since_seq and replays without gaps or duplicates (test with a forced reconnect) · node_runs keeps one row per run, node and iteration so loop iterations no longer overwrite each other · High-frequency log deltas stay coalesced and are stored compacted |

#### FND-BOUNDARY Local boundary — branch `feature/E00-FND-BOUNDARY`

Only the app's own page can command the daemon and only one daemon writes a data directory (FTR-SECURITY and FTR-LOCK, both T0, built early).

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **FND-50** | Replace wildcard CORS with an Origin check | daemon | neon-xhigh | `crates/flow-daemon/src/routes.rs`, `crates/flow-daemon/src/lib.rs`, `crates/flow-tauri/src/lib.rs`, `crates/flow-daemon/tests/` | — | HTTP and WebSocket requests whose Origin is not the address they were sent to (or the Tauri app origin, or the configured dev server) are refused · The permissive CORS layer is removed · Tests cover an allowed origin, a foreign local port and a missing Origin on a state-changing route |
| **FND-51** | Add a single-writer lock on the data directory | daemon | neon-xhigh | `crates/flow-daemon/src/lib.rs`, `crates/flow-daemon/src/lock.rs (new)`, `crates/flow-tauri/src/lib.rs`, `crates/flow-daemon/tests/` | — | A second daemon on the same data directory stops at start and names the process that holds the lock · A stale lock left by a dead process is taken over · The lock is released on a clean stop; test covers all three cases |

#### FND-SCREENS Harness screens and plugin-driven views — branch `feature/E00-FND-SCREENS`

Each CLI harness has its own screen with its own command displays behind HarnessScreenPlugin; session views and output renderers register through the plugin registry.

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **FND-60** | Wire harness screens into the registry and navigation | ui | neon-xhigh | `packages/canvas/src/registry.ts`, `packages/canvas/src/harness/HarnessScreenShell.tsx (new)`, `packages/canvas/src/harness/HarnessesPage.tsx (new)`, `packages/canvas/src/harness/DefaultHarnessScreen.tsx (new)`, `packages/canvas/src/pages/WorkspacePages.tsx`, `packages/domain/src/navigationStore.ts` | FND-04, FND-14, FND-15 | The Agents area lists the detected harnesses; opening one renders the screen its plugin provides, or the default screen · The shell shows install state, version, checked-with range, capabilities, models and the command list from the definition file · Built with PageContainer, PageHeader and @prometheon/ui primitives; DESIGN.md token grep is clean |
| **FND-61** | Build the Claude Code screen with its command displays | ui | neon-xhigh | `packages/canvas/src/harness/ClaudeCodeScreen.tsx (new)`, `packages/canvas/src/harness/claudeCommandDisplays.tsx (new)`, `packages/canvas/src/registry.ts`, `packages/canvas/src/harness/harnessScreens.test.tsx (new)` | FND-60 | /usage, /status and /cost each have their own display built from the structured report (plan windows as meters, cost as figures) · Other commands fall back to the default display · A test renders each display from a fixture report |
| **FND-62** | Build the Codex screen with its command displays | ui | neon-xhigh | `packages/canvas/src/harness/CodexScreen.tsx (new)`, `packages/canvas/src/harness/codexCommandDisplays.tsx (new)`, `packages/canvas/src/registry.ts`, `packages/canvas/src/harness/harnessScreens.test.tsx` | FND-60 | /status has Codex's own display (model, approvals, sandbox, usage as reported) and /diff renders as a diff · Other commands fall back to the default display · A test renders each display from a fixture report |
| **FND-63** | Build the Antigravity screen with its command displays | ui | neon-xhigh | `packages/canvas/src/harness/AntigravityScreen.tsx (new)`, `packages/canvas/src/harness/antigravityCommandDisplays.tsx (new)`, `packages/canvas/src/registry.ts`, `packages/canvas/src/harness/harnessScreens.test.tsx` | FND-60 | /usage shows the weekly and five-hour windows as meters with reset times, /status and the model list have their own displays · Other commands fall back to the default display · A test renders each display from a fixture report |
| **FND-64** | Build the Pi, OpenCode and Hermes screens | ui | neon-xhigh | `packages/canvas/src/harness/PiScreen.tsx (new)`, `packages/canvas/src/harness/OpenCodeScreen.tsx (new)`, `packages/canvas/src/harness/HermesScreen.tsx (new)`, `packages/canvas/src/harness/otherCommandDisplays.tsx (new)`, `packages/canvas/src/registry.ts`, `packages/canvas/src/harness/harnessScreens.test.tsx` | FND-60 | Each of the three harnesses has its own screen and at least one harness-specific command display (Pi /session or /tree, OpenCode /models or /sessions, Hermes /doctor) · Capabilities a harness lacks are shown as not available, never hidden silently · A test renders each screen from fixture data |
| **FND-65** | Register the nine session views as plugins | ui | neon-xhigh | `packages/canvas/src/session/SessionWorkspace.tsx`, `packages/canvas/src/session/sessionViews.ts (new)`, `packages/canvas/src/registry.ts`, `packages/canvas/src/session/sessionWorkspace.test.tsx` | FND-04 | The tab bar is built from registered SessionViewPlugins in the fixed order Summary, Turn, Board, Plan, Graph, Usage, Assets, Timeline, Replay · Board availability is decided by its plugin from the output contracts, as today · All session tests pass unchanged |
| **FND-66** | Add output renderers for text, data and verdict | ui | neon-xhigh | `packages/inspectors/src/outputs/ (new)`, `packages/inspectors/src/index.ts`, `packages/canvas/src/registry.ts`, `packages/inspectors/src/inspectors.test.tsx` | FND-04 | getOutputRenderer(kind) returns a renderer for text, data and verdict and a plain fallback for the other kinds · Renderers are lazy-loaded and use only @prometheon/ui primitives and tokens · A test renders one fixture per kind |

#### FND-DOCS Repository rules in step with the plan — branch `feature/E00-FND-DOCS`

AGENTS.md and README describe the operating model, branch model and status of this plan so every coding agent reads the same rules.

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **FND-70** | Update AGENTS.md section 8 and the README status | config | orchestrator | `AGENTS.md`, `README.md` | — | AGENTS.md section 8 states the task > feature > epic branch model, the roles and the merge gate of plan section 1.5 and 1.6, and points to IMPLEMENTATION_PLAN.md · The README status paragraph no longer claims session features that are a facade |

### EPC-001 Workers — branch `epic/EPC-001-workers`

_Task breakdown pending._

### EPC-002 Flow authoring — branch `epic/EPC-002-flow-authoring`

_Task breakdown pending._

### EPC-003 Project context — branch `epic/EPC-003-project-context`

_Task breakdown pending._

### EPC-005 Worker runtime — branch `epic/EPC-005-worker-runtime`

_Task breakdown pending._

### EPC-004 Session control — branch `epic/EPC-004-session-control`

_Task breakdown pending._

### EPC-009 Git delivery — branch `epic/EPC-009-git-delivery`

_Task breakdown pending._

### EPC-007 Specification and planning — branch `epic/EPC-007-specification-and-planning`

_Task breakdown pending._

### EPC-008 Card completion — branch `epic/EPC-008-card-completion`

_Task breakdown pending._

### EPC-012 Run visibility — branch `epic/EPC-012-run-visibility`

_Task breakdown pending._

### EPC-011 Human coordination — branch `epic/EPC-011-human-coordination`

_Task breakdown pending._

### EPC-013 Consumption — branch `epic/EPC-013-consumption`

_Task breakdown pending._

### EPC-006 Custom and composite work — branch `epic/EPC-006-custom-and-composite-work`

_Task breakdown pending._

### EPC-018 Local trust and durability — branch `epic/EPC-018-local-trust-and-durability`

_Task breakdown pending._

### EPC-016 Workspace navigation — branch `epic/EPC-016-workspace-navigation`

_Task breakdown pending._

### EPC-015 Asset production — branch `epic/EPC-015-asset-production`

_Task breakdown pending._

### EPC-010 Retrieval and project memory — branch `epic/EPC-010-retrieval-and-project-memory`

_Task breakdown pending._

### EPC-014 Team improvement — branch `epic/EPC-014-team-improvement`

_Task breakdown pending._

### EPC-017 Learning — branch `epic/EPC-017-learning`

_Task breakdown pending._

### EPC-019 Distribution and assurance — branch `epic/EPC-019-distribution-and-assurance`

_Task breakdown pending._

### EPC-020 Runtime portability — branch `epic/EPC-020-runtime-portability`

_Task breakdown pending._

### EPC-021 Connected knowledge — branch `epic/EPC-021-connected-knowledge`

_Task breakdown pending._

### EPC-022 Assisted oversight — branch `epic/EPC-022-assisted-oversight`

_Task breakdown pending._

---

## 7. Live status tracker and resume notes

### 7.1 Resume notes (update after every merged task; commit with the merge)

- **Phase:** 1 (master plan) — **nearly complete.** §1–§5 are final. §6 holds E00 in full; the per-epic task tables are being generated (stage 2).
- **Branch checked out:** `epic/E00-foundation` (from `feat/002-unified-flow-interactions` @ `47f7323`).
- **Antigravity delegation:** verified on 2026-12-14 (`agy` 1.5.30).
- **Done:** feature extraction for all 151 features (`.worktrees/_orchestration/phase1/all-features.json`), architecture digest (`ARCH-digest.md` beside it), dispositions (`dispositions.py`), E00 task list (`e00-tasks.json`).
- **In progress:** stage 2 — 22 planner runs writing `TASKS-EPC-xxx.json` into `.worktrees/wt-plan-analysis/_plan_extract/`.
- **Waiting for review:** nothing.
- **Open decisions:** none.
- **Exact next step:**
  1. `ls .worktrees/wt-plan-analysis/_plan_extract/ | grep -c TASKS` must be 22. Re-run missing ones with `.worktrees/_orchestration/phase1/fanout-tasks.sh 8` (it skips finished epics).
  2. `python3 .worktrees/_orchestration/phase1/render_plan.py --tracker` to render §3, §4, §6 and the §7.2 tracker. Fix what it reports (unknown or discarded dependencies), answer planner questions in §5.
  3. Mark Phase 1 complete here, commit, remove the analysis worktree (`git worktree remove --force .worktrees/wt-plan-analysis` after copying `_plan_extract/` to `.worktrees/_orchestration/phase1/`).
  4. Phase 2: first task **FND-01** (orchestrator), then the E00 tasks in dependency order.

### 7.2 Epic tracker

Legend: `[ ]` not started · `[~]` in progress (branch exists) · `[r]` in review · `[x]` merged. Update the marks as tasks merge.

| Epic | Branch | Status |
|---|---|---|
| E00 Foundation | `epic/E00-foundation` | in progress |
| EPC-001 Workers | `epic/EPC-001-workers` | not started |
| EPC-002 Flow authoring | `epic/EPC-002-flow-authoring` | not started |
| EPC-003 Project context | `epic/EPC-003-project-context` | not started |
| EPC-005 Worker runtime | `epic/EPC-005-worker-runtime` | not started |
| EPC-004 Session control | `epic/EPC-004-session-control` | not started |
| EPC-009 Git delivery | `epic/EPC-009-git-delivery` | not started |
| EPC-007 Specification and planning | `epic/EPC-007-specification-and-planning` | not started |
| EPC-008 Card completion | `epic/EPC-008-card-completion` | not started |
| EPC-012 Run visibility | `epic/EPC-012-run-visibility` | not started |
| EPC-011 Human coordination | `epic/EPC-011-human-coordination` | not started |
| EPC-013 Consumption | `epic/EPC-013-consumption` | not started |
| EPC-006 Custom and composite work | `epic/EPC-006-custom-and-composite-work` | not started |
| EPC-018 Local trust and durability | `epic/EPC-018-local-trust-and-durability` | not started |
| EPC-016 Workspace navigation | `epic/EPC-016-workspace-navigation` | not started |
| EPC-015 Asset production | `epic/EPC-015-asset-production` | not started |
| EPC-010 Retrieval and project memory | `epic/EPC-010-retrieval-and-project-memory` | not started |
| EPC-014 Team improvement | `epic/EPC-014-team-improvement` | not started |
| EPC-017 Learning | `epic/EPC-017-learning` | not started |
| EPC-019 Distribution and assurance | `epic/EPC-019-distribution-and-assurance` | not started |
| EPC-020 Runtime portability | `epic/EPC-020-runtime-portability` | not started |
| EPC-021 Connected knowledge | `epic/EPC-021-connected-knowledge` | not started |
| EPC-022 Assisted oversight | `epic/EPC-022-assisted-oversight` | not started |

**E00**
- FND-CONTRACTS: [ ]FND-01 [ ]FND-02 [ ]FND-03 [ ]FND-04
- FND-HARNESS: [ ]FND-10 [ ]FND-11 [ ]FND-12 [ ]FND-13 [ ]FND-14 [ ]FND-15
- FND-DEFINITIONS: [ ]FND-20 [ ]FND-21 [ ]FND-22 [ ]FND-23 [ ]FND-24
- FND-EXECUTORS: [ ]FND-30
- FND-EVENTS: [ ]FND-40
- FND-BOUNDARY: [ ]FND-50 [ ]FND-51
- FND-SCREENS: [ ]FND-60 [ ]FND-61 [ ]FND-62 [ ]FND-63 [ ]FND-64 [ ]FND-65 [ ]FND-66
- FND-DOCS: [ ]FND-70

### 7.3 Quota log

| When | Antigravity (Gemini weekly / 5 h remaining) | Note |
|---|---|---|
| 2026-12-14 19:19 | 73% / 96% | Phase 1 extraction running (9 analysts in parallel) |
