# EPC-005 worker runtime: verification before a merge to `main`

Branch `epic/EPC-005-worker-runtime`, checked on 2026-12-17 at commit `0bc367b`. Every feature
passed `scripts/orchestration/gate.sh <dir> --rust` (exit 0) before it merged. A human merges to `main`;
agents never do.

| # | Check (`AGENTS.md` section 8) | Result |
|---|---|---|
| 1 | Strict Rust compile and lint: `cargo clippy --workspace --all-targets -- -D warnings` | ok |
| 2 | Specta sync, TypeScript 7 build and lint: `node scripts/verify-types.mjs`, `tsc --build --checkers 4`, `oxlint --type-aware` | ok, ok, ok |
| 3 | Backend tests: `cargo test --workspace` | 542 passed, 0 failed |
| 4 | Frontend tests and `DESIGN.md` tokens: `vitest run` at 1440x900; token grep | 493 passed; 0 matches |
| 5 | Diff against `main`: `git log --oneline main..epic/EPC-005-worker-runtime`, `git diff --shortstat main...epic/EPC-005-worker-runtime` | 942 commits; 615 files, +265,182 / -8,401 |

Also checked: the definitions bundle equals `definitions/` (`sync-definitions.mjs --check`); the credential
grep lists 12 lines, all secret-detection code, environment variable names, Pi's `authType` parser or fake
values in tests that prove a secret is refused. The vitest setup refuses any request to ports 3000/5173, so
no test can reach the user's own instance.

The diff in row 5 covers the whole stack: `epic/E00-foundation`, `EPC-001`, `EPC-002` and `EPC-003` are not
on `main` yet and each epic starts at the tip of the one before, so merging this branch brings all five.

What the epic holds: 46 tasks in 12 features (PROVIDER, PROMPT, OUTPUT, ARTIFACTS, CATALOG, LOCAL, TOOLS, PI,
INVOKE, TALK, FALLBACK, GUARD). Each feature passed the full gate, an Opus review and a fix round before
its merge; a final audit of the seams between features found no blocker and its 7 fixes are merged
(AUDIT-FIX). Reviews: `.worktrees/_orchestration/reviews/`. Implemented by Claude Code with Opus sub-agents
only. Workspace schema version: 18.

Built but not used by flow runs yet (listed in `STATUS.md`, each needs its own task):
- Flow nodes run with no agent tools: nothing grants tools or registers talk lines, so agents in a flow
  cannot ask each other; talk lines, step overrides and "May change" paths are saved but not read at run time.
- Waiting out a limit, cut-run patches and switch-model run only for session work; flow nodes use the
  engine's quota break and rollback.
- The node fallback badge infers the model from `GET /api/limits`; the daemon should return each move's
  target. Shipped harness descriptors list no polling tools yet (none confirmed from the CLIs).

Behavior to know: when a CLI is held by a usage limit, the daemon checks it by running one tiny real prompt
("Reply with OK.", read-only, in a throwaway folder in the workspace's `.prometheon`) per held CLI per try.

Not covered here: nothing was run against a real paid CLI (fake CLIs only, by rule; flags confirmed against
each CLI's `--help`); Windows and Linux were not exercised.
