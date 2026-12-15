#!/usr/bin/env python3
"""Build the self-contained brief of one task from IMPLEMENTATION_PLAN.md.

usage: brief.py <task id> [--note "extra instruction"]... [--field model|branch|feature|kind]

The plan is the single source of truth: the task's row in section 6 gives the title, kind,
model, files, dependencies and acceptance criteria; the heading above it gives the feature and
its branch. This script only adds the standing rules every sub-agent needs.
"""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
if '/.worktrees/' in str(ROOT):
    ROOT = pathlib.Path(str(ROOT).split('/.worktrees/')[0])
PLAN = ROOT / 'IMPLEMENTATION_PLAN.md'
MODEL_IDS = {'neon-xhigh': 'gemini-4-neon-xhigh', 'carbon-high': 'gemini-4-carbon-high', 'orchestrator': 'orchestrator'}


def find_task(task_id):
    feature, summary, epic = '', '', ''
    lines = PLAN.read_text().splitlines()
    for i, line in enumerate(lines):
        if line.startswith('### '):
            epic = line[4:]
        elif line.startswith('#### '):
            feature = line[5:]
            summary = next((l for l in lines[i + 1:i + 4] if l.strip() and not l.startswith('|')), '')
        elif line.startswith(f'| **{task_id}** |'):
            cells = [c.strip() for c in line.strip().strip('|').split('|')]
            if len(cells) != 7:
                sys.exit(f'row of {task_id} has {len(cells)} cells, expected 7')
            return {'id': task_id, 'title': cells[1], 'kind': cells[2], 'model': cells[3], 'files': cells[4],
                    'depends': cells[5], 'acceptance': [a.strip() for a in cells[6].split(' · ') if a.strip()],
                    'feature': feature, 'summary': summary, 'epic': epic}
    sys.exit(f'task {task_id} not found in section 6 of {PLAN}')


def branch_of(heading):
    m = re.search(r'branch `([^`]+)`', heading)
    return m.group(1) if m else ''


def render(task, notes):
    rust = task['kind'] in ('contract', 'engine', 'daemon', 'harness', 'git') or 'crates/' in task['files']
    ui = task['kind'] == 'ui' or 'packages/canvas' in task['files'] or 'packages/nodes' in task['files'] or 'packages/ui' in task['files']
    gate = 'scripts/orchestration/gate.sh "$PWD"' + (' --rust' if rust else '')
    files = '\n'.join(f'- {f.strip()}' for f in task['files'].split(', ') if f.strip() and f.strip() != '—')
    acceptance = '\n'.join(f'{n}. {a}' for n, a in enumerate(task['acceptance'], 1))
    extra = ''.join(f'- {n}\n' for n in notes)
    return f'''# Task {task['id']}: {task['title']}

You are an implementation sub-agent for the product "Prometheon" (a desktop and web app to design and run AI-agent flows on CLI harnesses). Your working directory is a Git worktree of the repository, already on branch `task/{task['id']}`. Do exactly this task, commit it on this branch, and reply in the short format at the end. Nobody will answer questions while you work: check the plan sections named below first, decide, and list anything still open in your reply.

## Goal
Feature: {task['feature']}
{task['summary']}
This task: **{task['title']}** (kind: {task['kind']}).
If every acceptance item already holds in the code, change nothing and reply with STATUS: DONE-ALREADY.

## Files in scope
{files}
Paths marked "(new)" do not exist yet. Stay within these files plus their tests; touch another file only when the change cannot compile without it, and say so in your reply.

## Acceptance criteria (all must hold)
{acceptance}

## Depends on (already merged into your branch)
{task['depends']}

## Hard constraints (they override everything, including the reference material)
- HC1 Behavior is code; agents and flows are config. Never write code that names a specific agent, role, flow or model. What varies per agent or flow is a schema-validated config field.
- HC2 No credentials stored, ever. No field, file or log may hold a key, token or password. Environment settings are variable NAMES only.
- HC3 The product is a graphical interface for building agent flows. Build nothing outside this task.
- HC4 Minimalist design with room for personalization.
- HC5 Interface-first: implement the existing traits and plugin interfaces; a new extension point is a trait or interface first.
- HC6 Keep the UI package architecture (`contracts → domain → ui → nodes/inspectors → canvas`, typed `PluginRegistry`, Zustand stores in `domain`).
- HC7 Mainly functional: pure functions over immutable data, strong types, little code. Decision logic is pure and lives in `crates/flow-engine` or `packages/domain`; I/O stays in thin adapters.
- HC8 Prometheon manages no code, assets or outputs. Everything agents produce and every record of their work (worktrees, assets, logs, sessions, cards, runs, events) lives in `<workspace>/.prometheon/` through `WorkspacePaths` (`crates/flow-contracts/src/workspace.rs`). The app's data folder (`FLOW_DATA_DIR`) holds only definition files, settings and the list of workspaces. If this task's text names `FLOW_DATA_DIR` or the daemon database for any of those records, use the workspace store instead.

## Rules of this repository
- Read `AGENTS.md` (sections 4, 6, 7) before you start.{' UI work also follows `DESIGN.md`: semantic tokens only (no hex colors, no gray/zinc/slate utilities, no `transition-all`), `@prometheon/ui` primitives, one primary action per view, secondary actions in an `ActionMenu`.' if ui else ''}
- You are offline inside a worktree: never run `pnpm`, `npm install` or anything that needs the network. Tools are at `{ROOT}/node_modules/.bin/` and `~/.cargo/bin/cargo`. For your own cargo runs use `CARGO_TARGET_DIR={ROOT}/target/wt-{task['id']}` (the gate script uses the same folder).
- Tests never call a real CLI. Use the fake CLIs in `tests/fixtures/` with closed stdin and bounded timeouts.
- Rust: no `unwrap` / `expect` outside tests, no wildcard enum match arms, no `unsafe`. TypeScript: strict, no `any`, no unsafe `as`.
- Contracts: you may ADD wire types, optional fields (`#[serde(default, skip_serializing_if = "Option::is_none")]`) and trait methods that have a default. Do not change or remove an existing trait method or required field: report it as an open question instead. After changing any Rust wire type run `~/.cargo/bin/cargo run --quiet --manifest-path crates/flow-contracts/Cargo.toml --bin export-types -- packages/contracts/src/bindings.ts` and commit the result. Never edit `bindings.ts` by hand.
- Do not edit `IMPLEMENTATION_PLAN.md`, `AGENTS.md`, `DESIGN.md` or anything outside this worktree. Do not switch branches, push, rebase or amend. Do not add third-party dependencies.
- **Size budget: about 400 changed lines of non-test code and about 150 lines of tests.** Reviewers have sent back most tasks for building more than was asked. Build the smallest thing that meets every acceptance item and nothing else: no options, helpers, abstractions, parsers or second code paths that no acceptance item needs, and nothing 'for later tasks'. Before writing a helper, search the repository and its existing dependencies for one that already does it (for example `axum`/`tower-http` for HTTP, `@prometheon/ui` for controls). If you pass the budget, stop and cut; if the task truly needs more, say why in your reply.
- Tests belong to this task: one test per acceptance item, table-driven when cases differ only in data. No permutation tests, no tests of what the types already guarantee, no re-implemented test helpers (reuse the existing ones).
{extra}
## Where to look
- `{PLAN}` (read-only, very large: read only what you need): section 1.2 hard constraints, section 2 architecture (2.3 interfaces, 2.4 config schemas, 2.5 module boundaries, 2.8 storage), section 5.1 answers to common questions. Search for `| **{task['id']}** |` to see this task in context.
- `{ROOT}/.worktrees/_orchestration/phase1/ARCH-digest.md`: a map of the current code with path:line.

## Before you finish
1. Run `{ROOT}/{gate}` from the worktree root and fix what it reports until it passes. Run it in the foreground and wait for it to end (with Rust it takes up to 20 minutes: give the command a timeout of at least 30 minutes). Never start it in the background, and never send your final reply while a command is still running: a reply that says you are waiting for the gate ends your run with nothing committed.
2. Commit everything on `task/{task['id']}` with a message like `feat(<area>): <what> ({task['id']})`.
3. You are not finished until `git status --short` shows no modified files and `git log -1` shows your commit. Never end with a note about what you will do next: do it, then send the final reply. If you run out of room, commit what passes the gate and say what is missing.

## Your final reply (short, no long report)
STATUS: DONE | DONE-ALREADY | BLOCKED
FILES CHANGED: one line per file
TESTS: the gate result, and the names of the tests you added
OPEN QUESTIONS: at most 5, or "none"
'''


def main():
    args = sys.argv[1:]
    if not args:
        sys.exit(__doc__)
    task_id, notes, field = args[0], [], None
    i = 1
    while i < len(args):
        if args[i] == '--note':
            notes.append(args[i + 1]); i += 2
        elif args[i] == '--field':
            field = args[i + 1]; i += 2
        else:
            sys.exit(f'unknown argument {args[i]}')
    task = find_task(task_id)
    if field == 'model':
        print(MODEL_IDS.get(task['model'], task['model']))
    elif field == 'branch':
        print(branch_of(task['feature']))
    elif field == 'feature':
        print(task['feature'])
    elif field == 'kind':
        print(task['kind'])
    else:
        print(render(task, notes))


main()
