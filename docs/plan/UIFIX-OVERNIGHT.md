# UIFIX overnight run (2026-12-30 18:15 → 2026-12-31 ~09:30)

User request (2026-12-30): every UI button works (e.g. the session header "…" between Delivered and Chat
did nothing); fix visual bugs (the delete-project popup opened far away); make failures obvious (what
happened, why); visible sub-agent activity; a closable, useful graph-node Inspect side bar; all of it in
every theme; behavior tests for real runs (tools, MCP, landing pages, Blender, sprites) that no quality
gate runs until the user says so; improve the product where possible, with Fable research of similar
products, a spec and challenge rounds before implementing. Hourly status tables.

## Branches
- `wip/2026-12-30-snapshot` = `epic/UIFIX-overnight` base (c9b1dcc3): `dev` 8d71cb00 plus a snapshot of
  195 uncommitted files found in the main checkout at session start (made with a temporary index; `dev`,
  its index and the working tree were not touched; the user's RTK edits to AGENTS.md/CLAUDE.md excluded).
- Tasks branch from the epic and merge back `--no-ff` after the orchestrator's check:
  `task/UIFIX-{OVERLAYS,ERRORS,ENGINE,INSPECT,SUBAGENTS}`.
- Schema: workspace step 68 reserved for ERRORS, 69 for SUBAGENTS (renumbered in landing order).

## Overrides (RULES.md asks for a written reason)
- `GATE_ALLOW_LARGE=1` on the tasks' fast gates: each task is one user-reported problem across several
  screens and is larger than the D-040 cap; the epic gets the full gate and one review before `dev`.

## Workstreams
| id | scope | owner |
|---|---|---|
| OVERLAYS | session "…" menu, project remove/delete confirmations, overlay primitives, button sweep | Opus |
| ERRORS | failure record + plain-words catalog + where failures show | Opus |
| ENGINE | ask→rerun from main bug (user's Pepito session), never-started agents not Failed | Opus |
| INSPECT | closable, structured inspect drawers | Opus |
| SUBAGENTS | helper (sub-agent) parsing, storage, panel, badges | Opus |
| BEHAVIOR | real-CLI behavior suite in ~/Documents/behavior_tests (never in a gate) | Opus |
| SPEC | research of similar products → IMPROVEMENTS-SPEC, then a challenge round | Fable |

## Root cause found at intake (user's failed session)
Run 1: the PM asked two questions; an empty checkpoint `…/ask_1` was put on the session branch. Run 2
(after the answers) started from `main`, so its commits did not descend from the session branch and the
integration refused them ("The run's work does not follow prometheon/session-…"); QA never ran but showed
Failed; the session ended Failed with no reason on screen.
