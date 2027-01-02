# Prometheon — technical overview

Prometheon is a desktop and web orchestrator for CLI coding agents: `claude`, `codex`, `agy`
(Antigravity), `pi`, `opencode` and `hermes`, plus declarative role agents built on them. It runs
on macOS (primary), Windows, Linux and modern desktop browsers. A Rust daemon runs the agents as
local child processes; a React UI, in the browser or in a thin Tauri v2 window, shows and steers
them. For what the app does from a user's point of view, see [README.md](README.md).

```mermaid
flowchart LR
    UI["UI: React 19 + @xyflow/react, in the browser or a Tauri v2 window"]
    Daemon["flow-daemon: Axum HTTP + WebSocket, definition files, per-workspace stores"]
    Engine["flow-engine: pure graph checks, agent binding, turn and round scheduling"]
    Harnesses["flow-harnesses: one class per CLI, runner, stream and quota parsers"]
    GitCas["flow-git-cas: Git worktrees, hidden-ref checkpoints, BLAKE3 content store"]
    Host["Host: the signed-in CLIs, the project folder, Git"]

    UI <-->|"HTTP + WebSocket on 127.0.0.1"| Daemon
    Daemon --> Engine
    Daemon --> Harnesses
    Daemon --> GitCas
    Harnesses --> Host
    GitCas --> Host
```

## Architecture

### Concepts

- **Flow:** a directed graph of **Steps** between `Start` and `End`, fed by optional entry
  `Inputs`. Each step names a typed output (`spec · Text`, `cards · Cards`, …) and holds one or
  more **Agents**. A step may hold a bounded **Loop** (each pass is a **Round**), run once per
  card (`per_card_loop`), or run a multi-turn **Conversation** between its agents.
- **Agent:** a declarative JSON file that points at a harness class (`ClaudeCodeHarness`,
  `CodexHarness`, `AntigravityHarness`, `PiHarness`, `OpenCodeHarness`, `HermesHarness`) with a
  model, prompts, tool grants and an output contract. A flow names agents by id; the pure binder
  (`crates/flow-engine/src/agent_binding.rs`) turns them into runnable nodes when a run starts, so
  a flow file never holds a command line.
- **Code node:** a step node that runs the person's own program instead of an agent: a file of
  the project, as it is in the folder now (committed or not), or the node's own text, started by
  its runner (`python3`, `uv`, `node`, `sh` or `cmd`, or the file itself) in the run's copy of
  the project, in its own process group, within a time limit (300 s unless set, at most 3600 s).
  Named inputs reach it as one JSON line on stdin (`"in"`) and as `PROMETHEON_IN_<NAME>`
  variables, never as arguments. What it prints is read as one JSON document, or line by line
  (JSON or Python-style objects, `key: value` for a declared field), checked against the node's
  fields, streamed live and masked; a loop can break on those values (`output.total > 0 and output.failed == 0`).
  The shipped examples in `examples/` (each a project, a manifest and an `Example:` template)
  show Code nodes as the source of facts, as a check in a loop and as the caller of a real app.
- **Session:** a flow run on one workspace, turn by turn. The UI shows it in nine views:
  Summary, Turn, Board, Plan, Graph, Usage, Assets, Timeline and Replay.
- **Workspace:** the user's project folder. Everything a run produces and records lives there.

### How a session runs

1. The daemon loads the flow and its agents from definition files, validates the graph (port
   types, cycle rules, visual-only `End`) and binds each agent to its harness class.
2. `TurnRoundFlowEngine` schedules the steps in order. Parallel agents of a step each get a
   detached `git worktree`; they meet by a merge at fan-in, and a conflict fails that node. A
   workspace that is not a Git repository runs its nodes one after another in the folder itself.
3. Each agent runs as a child process of its CLI, in its own process group (a Job Object on
   Windows). The prompt goes after `--`, inside `--flag=value` or on stdin, never as an option.
   The runner parses the CLI's stream for text, tool calls, tokens and quota signals.
4. Agents reach the app through a local tool server with a per-run ticket: `ask_user` puts a
   question in front of the person, `ask_agent` consults a peer along the flow's talk lines, and
   `submit_output` hands the step's output on. A Cards output fills the session's Board.
5. Every loop declares a `LoopPolicy` that breaks deterministically on a data predicate, an
   iteration cap, a wall-clock timeout, a token budget or a CLI quota signal. Iterations
   checkpoint to hidden refs (`refs/flows/<run_id>/<node_id>/iter_<n>`) for rollback.
6. A run never checks out or merges into the user's branches. Work lands on the app's own branch
   (`prometheon/session-<8 hex>`, `prometheon/run-<8 hex>`); delivery squashes it into one commit
   on the target branch, or opens a pull request through the user's own `gh`.

### Where data lives

- `<workspace>/.prometheon/`: everything flow agents produce and everything that records their
  work: worktrees, run folders and logs, assets, sessions, turns, cards, runs, the event log and
  project settings, in one SQLite store per workspace (`store.db`). Paths come only from
  `WorkspacePaths` (`crates/flow-contracts/src/workspace.rs`). The folder is kept out of Git
  status through `.git/info/exclude`.
- `FLOW_DATA_DIR` (`--data-dir`): app-level config only: agent, flow, harness and
  session-template definition files, app settings, the list of known workspaces, and an index
  for screens that span workspaces, rebuildable from the workspaces alone.
- `definitions/`: the shipped defaults (agents, flows, harness descriptors, session templates,
  secret patterns). At start the daemon rebuilds its index from them with the user's files on top.

## Principles

1. **Zero credentials.** No API key inputs, secret vaults, token stores, `.env` loaders or billing
   proxies. CLIs run as the local user and inherit their sign-in, keyring and subscription. A
   key-shaped value is refused (422) wherever an agent or flow is written.
2. **No Docker.** Containers break TTY inheritance, keychain access and CLI subscriptions; all
   isolation is host-native (Git worktrees, process groups, Job Objects).
3. **Instance isolation.** The daemon always honors `--data-dir` and `--port` (including `0`) and
   binds to loopback only.
4. **One type bridge.** Wire types are defined once in `crates/flow-contracts` and generated into
   `packages/contracts/src/bindings.ts` with `specta` v2; hand-written duplicates are forbidden.
5. **Strict types, functional core.** Branded newtypes, `#![forbid(unsafe_code)]` and
   `deny(clippy::unwrap_used, expect_used, wildcard_enum_match_arm)` in Rust; TypeScript 7 with
   `strict`, `noUncheckedIndexedAccess`, `exactOptionalPropertyTypes`, `isolatedDeclarations` and
   no `any`. Graph checks, loop breaking, scheduling decisions and stream parsers are pure
   functions; I/O sits in thin adapters.
6. **Thin desktop shell.** `crates/flow-tauri` holds no orchestration commands: it boots
   `flow-daemon` in-process on `127.0.0.1:0` and renders the same UI over HTTP and WebSocket.
7. **Compile-time modules.** Features are pnpm workspace packages wired through a typed plugin
   registry; no Module Federation, no iframes. Optional plugins are off until enabled and cost no
   process and no prompt tokens while off.

## Repository structure

### Rust crates (`crates/`)

| Crate | Responsibility |
| --- | --- |
| [`flow-contracts`](crates/flow-contracts) | Branded IDs, flow and session wire types, `LoopPolicy`, the boundary traits (`CliHarnessBackend`, `HarnessRegistry`, `FlowEngineBackend`, `NodeExecutor`, `EventStore`, `AssetStore`, `WorktreeDriver`), `WorkspacePaths`, and the `export-types` binary. |
| [`flow-engine`](crates/flow-engine) | Pure graph validation and port typechecking, the agent binder, `evaluate_loop_break()`, and `TurnRoundFlowEngine` (steps, rounds, cards, conversations). |
| [`flow-harnesses`](crates/flow-harnesses) | One class per CLI (`src/classes/`) in `DefaultHarnessRegistry`, CLI detection, the runner, stream, token and quota parsers, and process-tree cleanup. |
| [`flow-git-cas`](crates/flow-git-cas) | Git worktree driver with hidden-ref checkpoints and rollback, and the BLAKE3 / `reflink-copy` content store. |
| [`flow-daemon`](crates/flow-daemon) | Axum HTTP/WebSocket API under `/api`, definition files, the app index and one SQLite store per workspace, the agent tool server, and the `prometheon` CLI (`start`, `stop`, `doctor`, `where`, `update`, `uninstall`, …). |
| [`flow-tauri`](crates/flow-tauri) | Thin Tauri v2 desktop wrapper that embeds `flow-daemon`. |

### TypeScript packages (`packages/`)

| Package | Responsibility |
| --- | --- |
| [`contracts`](packages/contracts) | Generated `specta` bindings and the UI plugin interfaces (`NodePlugin`, `InspectorPlugin`, `HarnessScreenPlugin`, `SessionViewPlugin`, `OutputRendererPlugin`). |
| [`domain`](packages/domain) | Daemon API clients, `DefinitionRegistry`, the offline definitions bundle (for tests) and Zustand stores. |
| [`ui`](packages/ui) | Stateless primitives on `shadcn/ui` and Tailwind CSS v4, theming, icons, i18n. |
| [`nodes`](packages/nodes) | Flow node plugins (`Start`, `Input`, `Agent`, `Loop`, `End`), agent cards and editors. |
| [`inspectors`](packages/inspectors) | Lazy-loaded log terminal (`@xterm/xterm`), asset and diff panels, typed output renderers. |
| [`canvas`](packages/canvas) | The app: Home, Sessions, Flows and the flow editor, Agents and per-CLI screens, Library, Settings, first-party plugin screens. |

### Other folders

| Path | Responsibility |
| --- | --- |
| [`definitions/`](definitions) | Shipped agents, flows, harness descriptors, session templates, theme contract and secret patterns, as JSON. |
| [`examples/`](examples) | Example projects for "Try an example": each folder holds `example.json` (its entry, what it needs, its template and brief), `project/` (the starting files) and, for some, `history/` (commits replayed after "Start"). |
| [`scripts/`](scripts) | `sync-definitions.mjs` (validates `definitions/` and writes the offline bundle), `export-compiled-flows.mjs`, `verify-types.mjs`, `install.sh` / `install.ps1`, `dev/sync-extensions.mjs`, and `orchestration/` (worktrees, the verification gate, isolated UI captures). |
| [`tests/fixtures/`](tests/fixtures) | Deterministic fake CLIs (tokens, quota signals, questions, streams) and the compiled-flow golden files. |

Plugins, language packs and theme packs live in their own repositories next to this one; the core
never reads them, except `scripts/dev/sync-extensions.mjs` for the dev build.

## Build and run

### Prerequisites

- Rust stable (edition 2024) with `clippy`
- Node.js 26 and pnpm (`pnpm@12.29.0`, see `package.json`)
- Git 2.38 or newer on `PATH`
- For the desktop shell only: the Tauri v2 WebView libraries (Xcode Command Line Tools,
  WebView2 or WebKitGTK)

### Make targets

After `pnpm install`:

```bash
make dev           # flow-daemon on 127.0.0.1:8421 + Vite on http://127.0.0.1:5421, syncs sibling extensions
make prod          # build the UI, run the release daemon serving UI and API on 127.0.0.1:8421
make dev-desktop   # Vite + the Tauri v2 window
make prod-desktop  # build the UI, run the release Tauri v2 window
make build         # production UI bundle + release daemon binary
make check         # the full offline verification suite
make help          # every target and its defaults
```

Run isolated instances side by side by overriding the defaults:

```bash
make dev PORT=3001 VITE_PORT=5174 DATA_DIR=/tmp/prometheon-2
```

### The daemon on its own

```bash
pnpm run build
cargo run -p flow-daemon -- --data-dir /tmp/prometheon-dev --port 8421 --static-dir packages/canvas/dist
```

| Flag | Default | Meaning |
| --- | --- | --- |
| `--data-dir <PATH>` (`FLOW_DATA_DIR`) | Prometheon in the OS data home | App-level config folder (see *Where data lives*). |
| `--host <HOST>` | `127.0.0.1` | Loopback only; any other address is refused. |
| `--port <PORT>` | `8421` | `0` picks a free port. |
| `--static-dir <PATH>` | `ui/` next to the binary | Built UI served on the same port as `/api`. |
| `--no-open` | off | Do not open the browser (`FLOW_DISABLE_OS_OPEN` does the same). |
| `--allowed-origin <URL>` | none | Extra browser origin, such as a Vite dev server. |

For hot reload, run the daemon in one terminal and `pnpm run dev` in another; point Vite at a
daemon on another port with `FLOW_DAEMON_ORIGIN=http://127.0.0.1:<port>`.

The desktop shell: `pnpm run build && cargo run -p flow-tauri`. It boots the daemon in-process on
`127.0.0.1:0` and opens its window (1352x780 by default); `FLOW_DATA_DIR` overrides its data
folder.

Releases and installers: [RELEASING.md](RELEASING.md) and
[INSTALL-WITH-AN-AGENT.md](INSTALL-WITH-AN-AGENT.md).

## Develop and test

The gate a change must pass before it merges:

```bash
scripts/orchestration/gate.sh <checkout or worktree>          # TS build, type-aware lint, Vitest, DESIGN.md, secret and bundle checks
scripts/orchestration/gate.sh <checkout or worktree> --rust   # plus Specta sync, workspace clippy and cargo test
```

Use `--rust` whenever the diff touches `crates/` or `packages/contracts/src/bindings.ts`. The
same checks one by one:

```bash
cargo clippy --workspace --all-targets -- -D warnings
pnpm run types:verify                       # bindings.ts matches crates/flow-contracts
pnpm exec tsc --build --checkers 4
pnpm exec oxlint --type-aware
cargo test --workspace
pnpm test                                   # Vitest + happy-dom, 1440x900 baseline
```

- **Fake CLIs only.** Tests never call a real or paid CLI: they use the scripts in
  `tests/fixtures/` (`fake-cli-provider.mjs` and friends), which emit realistic token usage,
  quota signals, questions and streams.
- **After changing a wire type:** `pnpm run types:export`.
- **After changing a shipped definition:** `node scripts/sync-definitions.mjs`, and for a flow
  also `node scripts/export-compiled-flows.mjs` (the golden files pin what each shipped flow
  compiles to).
- **UI work** follows [DESIGN.md](DESIGN.md): semantic OKLCH tokens only, no hardcoded colours,
  no `transition-all`.
- **Coding agents** working on this repository read [AGENTS.md](AGENTS.md) first.

## Documentation

| Document | What it covers |
| --- | --- |
| [AGENTS.md](AGENTS.md) | Architecture rules and invariants for anyone changing the code. |
| [DESIGN.md](DESIGN.md) | The design system: tokens, surfaces, components. |
| [docs/GLOSSARY.md](docs/GLOSSARY.md) | The words the app uses. |
| [docs/PLUGINS.md](docs/PLUGINS.md) | Writing a plugin. |
| [docs/THEMES.md](docs/THEMES.md) | Writing a theme pack. |
| [docs/LANGUAGES.md](docs/LANGUAGES.md) | Writing a language pack. |
| [docs/cli-isolation-limits.md](docs/cli-isolation-limits.md) | What each CLI can and cannot be kept from doing. |
| [docs/KNOWN_ISSUES.md](docs/KNOWN_ISSUES.md) | Open bugs and documented limitations. |
| [RELEASING.md](RELEASING.md) | Building and publishing a release. |
| [INSTALL-WITH-AN-AGENT.md](INSTALL-WITH-AN-AGENT.md) | Installing with a coding agent. |

## License

Licensed under the [Apache License 2.0](LICENSE). How to contribute: [CONTRIBUTING.md](CONTRIBUTING.md);
everyone taking part follows the [Code of Conduct](CODE_OF_CONDUCT.md).
