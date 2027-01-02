#!/usr/bin/env python3
"""Build the self-contained brief of one task (or compact fix round) from IMPLEMENTATION_PLAN.md.

usage:
  brief.py <task id> [--note "extra instruction"]... [options]
  brief.py <task id> --field model|branch|feature|kind|files

options:
  --fix-round           Render a compact review/fix-round delta brief (~2 KB vs ~16 KB)
  --include-diff        Embed git diff against --base-ref in a fresh fix-round brief
  --base-ref <branch>   Base git ref for fix-round commit log and diff stat
  --worktree <path>     Task worktree path for git status / diff inspection
  --full-gate           Instruct sub-agent to run full `gate.sh [--rust]` instead of `--fast`

Quota optimizations built in:
  1. 4-tier model routing (`config` -> gemini-3-flash:high, `test` -> gemini-4-neon:medium,
     `neon-xhigh` -> gemini-4-neon:high dropping 64% xhigh thinking bloat, `carbon-high` ->
     gemini-4-carbon:high for Round 1 only; set AGY_RAW_PLAN_MODELS=1 for legacy raw IDs).
  2. Inlines sibling feature tasks and §5.1 epic rulings directly into the brief and forbids
     sub-agents from opening the 770 KB `IMPLEMENTATION_PLAN.md`.
  3. Defaults sub-agents to `gate.sh "$PWD" --fast --task <id>` (30-90s targeted checks +
     D-040 size/scope guard) so full 20-minute workspace Rust runs stay outside the LLM loop.
"""
import os
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
if '/.worktrees/' in str(ROOT):
    ROOT = pathlib.Path(str(ROOT).split('/.worktrees/')[0])
PLAN = ROOT / 'IMPLEMENTATION_PLAN.md'

RAW_MODEL_IDS = {
    'neon-xhigh': 'gemini-4-neon-xhigh',
    'carbon-high': 'gemini-4-carbon-high',
    'orchestrator': 'orchestrator',
}


def resolve_tiered_model(task):
    raw = task['model']
    if raw == 'orchestrator':
        return 'orchestrator'
    if os.environ.get('AGY_RAW_PLAN_MODELS') == '1':
        return RAW_MODEL_IDS.get(raw, raw)
    kind = task['kind'].lower()
    if kind == 'config':
        return 'gemini-3-flash:high'
    if kind == 'test' and raw != 'carbon-high':
        return 'gemini-4-neon:medium'
    if raw == 'carbon-high':
        return 'gemini-4-carbon:high'
    if raw == 'neon-xhigh':
        return 'gemini-4-neon:high'
    return RAW_MODEL_IDS.get(raw, raw)


def parse_scoped_files(files_cell):
    out = []
    for item in files_cell.split(', '):
        unquoted = item.strip().strip('`').strip()
        cleaned = re.sub(r'\s*\(new\)\s*$', '', unquoted).strip().rstrip('/')
        if cleaned and cleaned != '—':
            out.append(cleaned)
    return out


def find_task(task_id):
    lines = PLAN.read_text().splitlines()
    feature, summary, epic = '', '', ''
    epic_rulings = {}
    in_epic_answers = False

    # Pass 1: collect §5.1 per-epic rulings table and locate the target task + sibling rows.
    found = None
    feature_start_idx = 0
    for i, line in enumerate(lines):
        if line.startswith('By epic, where a general ruling does not settle it:'):
            in_epic_answers = True
            continue
        if in_epic_answers:
            if line.startswith('---') or line.startswith('## '):
                in_epic_answers = False
            elif line.startswith('| EPC-'):
                cells = [c.strip() for c in line.strip().strip('|').split('|')]
                if len(cells) >= 2:
                    epic_rulings[cells[0]] = cells[1]

        if line.startswith('### '):
            epic = line[4:]
        elif line.startswith('#### '):
            feature = line[5:]
            feature_start_idx = i
            summary = next(
                (l for l in lines[i + 1 : i + 4] if l.strip() and not l.startswith('|')),
                '',
            )
        elif line.startswith(f'| **{task_id}** |'):
            cells = [c.strip() for c in line.strip().strip('|').split('|')]
            if len(cells) != 7:
                sys.exit(f'row of {task_id} has {len(cells)} cells, expected 7')
            found = {
                'id': task_id,
                'title': cells[1],
                'kind': cells[2],
                'model': cells[3],
                'files': cells[4],
                'depends': cells[5],
                'acceptance': [a.strip() for a in cells[6].split(' · ') if a.strip()],
                'feature': feature,
                'summary': summary,
                'epic': epic,
                'feature_start_idx': feature_start_idx,
            }
            break

    if not found:
        sys.exit(f'task {task_id} not found in section 6 of {PLAN}')

    # Extract sibling task rows in the same feature so the sub-agent knows sibling boundaries.
    siblings = []
    for j in range(found['feature_start_idx'] + 1, min(len(lines), found['feature_start_idx'] + 35)):
        l = lines[j]
        if l.startswith('#### ') or l.startswith('### ') or l.startswith('## '):
            break
        if l.startswith('| **'):
            cells = [c.strip() for c in l.strip().strip('|').split('|')]
            if len(cells) == 7:
                sid = cells[0].strip('*').strip()
                marker = ' (THIS TASK)' if sid == task_id else ' (sibling — do NOT implement here)'
                siblings.append(f'- **{sid}**{marker}: {cells[1]} [files: {cells[4]}]')

    epic_code_match = re.match(r'^(EPC-\d+|E00)\b', found['epic'])
    epic_code = epic_code_match.group(1) if epic_code_match else ''
    found['siblings'] = siblings
    found['epic_ruling'] = epic_rulings.get(epic_code, '')
    return found


def branch_of(heading):
    m = re.search(r'branch `([^`]+)`', heading)
    return m.group(1) if m else ''


def git_capture(wt, args, max_bytes=14000):
    if not wt or not os.path.isdir(wt):
        return ''
    try:
        out = subprocess.check_output(
            ['git', '-C', wt] + args,
            stderr=subprocess.DEVNULL,
            text=True,
        ).strip()
        if len(out) > max_bytes:
            return out[:max_bytes] + f'\n... [truncated at {max_bytes} bytes]'
        return out
    except Exception:
        return ''


def gate_command_for(task, full_gate):
    rust = (
        task['kind'] in ('contract', 'engine', 'daemon', 'harness', 'git')
        or 'crates/' in task['files']
    )
    if full_gate:
        return f'{ROOT}/scripts/orchestration/gate.sh "$PWD"' + (' --rust' if rust else '')
    return f'{ROOT}/scripts/orchestration/gate.sh "$PWD" --fast --task {task["id"]}'


def render_initial(task, notes, full_gate=False):
    ui = (
        task['kind'] == 'ui'
        or 'packages/canvas' in task['files']
        or 'packages/nodes' in task['files']
        or 'packages/ui' in task['files']
        or 'packages/inspectors' in task['files']
    )
    gate_cmd = gate_command_for(task, full_gate)
    files = '\n'.join(
        f'- {f.strip()}' for f in task['files'].split(', ') if f.strip() and f.strip() != '—'
    )
    acceptance = '\n'.join(f'{n}. {a}' for n, a in enumerate(task['acceptance'], 1))
    siblings_block = '\n'.join(task['siblings']) if task['siblings'] else '- (single-task feature)'
    ruling_line = (
        f'\n- Epic ruling ({task["epic"].split()[0]}): {task["epic_ruling"]}'
        if task['epic_ruling']
        else ''
    )
    extra = ('\n## Additional orchestrator notes\n' + ''.join(f'- {n}\n' for n in notes)) if notes else ''

    return f'''# Task {task['id']}: {task['title']}

You are an implementation sub-agent for "Prometheon" (desktop & web orchestrator for AI-agent flows on CLI harnesses). Your working directory is an isolated Git worktree already on branch `task/{task['id']}`. Do ONLY this task, commit on this branch, run the fast verification gate once, and reply in the short format at the end.

## Goal & Feature Boundary
Epic: {task['epic']}
Feature: {task['feature']}
{task['summary']}
This task: **{task['title']}** (kind: {task['kind']}, depends on: {task['depends']}).
If every acceptance item already holds in the code, change nothing and reply with `STATUS: DONE-ALREADY`.

### Feature task map (build ONLY `{task['id']}`, never sibling tasks)
{siblings_block}

## Files in scope
{files}
Paths marked "(new)" do not exist yet. Stay strictly within these files plus their direct unit/integration tests; touch another file ONLY if compilation fails without it, and name it in your reply.

## Acceptance criteria (all must hold)
{acceptance}

## Hard constraints & Inlined Plan Rulings (override everything)
- **Do NOT open or grep `IMPLEMENTATION_PLAN.md` (770 KB)** — everything from the plan needed for this task is already inlined here.
- **HC1 Config vs Code:** Behavior is code; agents and flows are config. Never hardcode specific agent names, role names, flow IDs, or model lists in Rust/TS source. After editing `definitions/*.json`, run `node scripts/sync-definitions.mjs`.
- **HC2 Zero Credentials:** Never store, accept, or log API keys, tokens, or secret values. Environment fields hold variable **NAMES** only (`env_names`).
- **HC5 Interface-First:** Respect traits in `crates/flow-contracts` and plugin interfaces in `packages/contracts`; no `match`/`switch` on concrete harnesses outside their class or registry.
- **HC6 Package Graph (keep it exactly):** `contracts` is the base; `domain` and `ui` depend only on `contracts`; `nodes` and `inspectors` depend on `contracts` and `ui`; only `canvas` depends on all of them. Never add a dependency between packages (no `package.json` or `tsconfig.json` reference edits). `nodes`, `ui` and `inspectors` never import `@prometheon/domain`: stores and API clients reach them as props from `canvas`, and pure rules that a form and a store share live in `packages/contracts/src/`.
- **HC7 Functional Core, Imperative Shell:** Pure decision logic in `crates/flow-engine` / `packages/domain`; thin I/O adapters in `flow-daemon` / `flow-harnesses` / `flow-git-cas`. Rust: `#![forbid(unsafe_code)]`, zero `unwrap`/`expect`/wildcard enum match arms outside tests. TS: strict, zero `any` or unsafe `as`.
- **HC8 Workspace Storage:** Runtime records, worktrees, logs, assets, sessions, cards, runs, and events live in `<workspace>/.prometheon/` via `WorkspacePaths` (`crates/flow-contracts/src/workspace.rs`). `FLOW_DATA_DIR` holds only definitions, app settings, and the known-workspaces list. If acceptance text mentions `{'{FLOW_DATA_DIR}'}` or the daemon DB for runtime records, use the workspace store instead.
- **Standing rulings:** Definition/settings files are authority (SQLite indexes them); 9 fixed session views (never "Retrospective" — use "Coach proposals"); single sectioned `SettingsPage.tsx`; zero new third-party dependencies.{ruling_line}

## Repository & Token-Efficiency Rules
- Read only the scoped target files (and `AGENTS.md` §4/§6 if unsure).{' UI work MUST follow `DESIGN.md`: semantic OKLCH tokens only (zero hex colors, zero `zinc`/`slate`/`gray`/`neutral`/`black`/`white` utilities, zero `transition-all`), `@prometheon/ui` primitives, `tabular-nums` on metrics, one primary action per view.' if ui else ''}
- **Offline worktree:** Never run `pnpm` or `npm`. Use `{ROOT}/node_modules/.bin/{{tsc,oxlint,vitest}}` and `~/.cargo/bin/cargo` with `CARGO_TARGET_DIR={ROOT}/target/wt-{task['id']}`.
- **Fake CLIs only:** Never invoke real paid CLIs (`claude`, `codex`, `agy`, etc.) in tests; use `tests/fixtures/` with closed stdin and bounded timeouts.
- **Contracts:** You may ADD wire types, optional fields (`#[serde(default, skip_serializing_if = "Option::is_none")]`), and default trait methods. Never alter/remove existing trait methods or required fields (report as an open question). After changing Rust wire types, regenerate bindings: `~/.cargo/bin/cargo run --quiet --manifest-path crates/flow-contracts/Cargo.toml --bin export-types -- packages/contracts/src/bindings.ts`.
- **Strict size budget (~400 non-test lines, ~150 test lines):** Build the minimal code that satisfies every acceptance criterion—no extra abstractions, options, fallback paths, or helpers "for later tasks". Reuse existing workspace helpers first. One table-driven test per acceptance item.{extra}

## Verification & Commit Protocol
1. Keep cargo checks targeted while iterating (`CARGO_TARGET_DIR={ROOT}/target/wt-{task['id']} ~/.cargo/bin/cargo test -p <touched-crate>`).
2. Commit on `task/{task['id']}` (`feat(<area>): <summary> ({task['id']})`) as soon as your code compiles and your new tests pass.
3. Run `{gate_cmd}` once from the worktree root (targeted fast gate + scope/size check). Fix any reported failure and make a new commit (never amend, rebase, switch branches, or merge).

## Final Reply Format (max 15 lines, no long prose)
STATUS: DONE | DONE-ALREADY | BLOCKED
FILES CHANGED: one line per file
TESTS: gate exit status + added test names
OPEN QUESTIONS: at most 5, or "none"
'''


def render_fix_round(task, notes, base_ref='', worktree='', include_diff=False, full_gate=False):
    gate_cmd = gate_command_for(task, full_gate)
    files = ', '.join(parse_scoped_files(task['files']))
    notes_text = '\n\n'.join(notes) if notes else '(See review instructions above.)'
    commits = git_capture(worktree, ['log', '--oneline', f'{base_ref}..HEAD']) if base_ref else ''
    diff_stat = git_capture(worktree, ['diff', '--stat', f'{base_ref}..HEAD']) if base_ref else ''
    status_short = git_capture(worktree, ['status', '--short'])

    diff_section = ''
    if include_diff and base_ref:
        patch = git_capture(
            worktree,
            [
                'diff',
                f'{base_ref}..HEAD',
                '--',
                '.',
                ':!packages/contracts/src/bindings.ts',
                ':!packages/domain/src/generatedDefinitions.ts',
                ':!Cargo.lock',
            ],
            max_bytes=16000,
        )
        if patch:
            diff_section = f'\n## Current Branch Diff (excluding generated files)\n```diff\n{patch}\n```\n'

    return f'''# Fix Round — Task {task['id']}: {task['title']}

Your working directory is `.worktrees/{task['id']}` on branch `task/{task['id']}`. The initial implementation is already committed on this branch. Apply **ONLY** the requested fixes below—do NOT re-explore unrelated packages, do NOT open `IMPLEMENTATION_PLAN.md`, and do NOT add unrequested refactors.

## Scoped Files for {task['id']}
{files}

## Branch State (`{base_ref or 'base'}..HEAD`)
Commits:
{commits or '(none)'}

Diff stat:
{diff_stat or '(clean)'}
{f'Working tree: {status_short}' if status_short else ''}
{diff_section}
## Required Fixes
{notes_text}

## Verification & Commit
1. Apply the exact changes above (respecting HC1–HC8, `DESIGN.md` tokens, zero `unwrap`/`expect`/`any`/unsafe `as`). If Rust wire types change, regenerate `packages/contracts/src/bindings.ts`; if `definitions/*.json` change, run `node scripts/sync-definitions.mjs`.
2. Commit as a new commit on `task/{task['id']}` (never amend or merge).
3. Run `{gate_cmd}` once and fix anything it flags.

## Final Reply Format (max 12 lines)
STATUS: DONE | BLOCKED
FILES CHANGED: one line per modified file
TESTS: gate exit status + any updated test names
OPEN QUESTIONS: "none" or blockers only
'''


def main():
    args = sys.argv[1:]
    if not args:
        sys.exit(__doc__)
    task_id = args[0]
    notes = []
    field = None
    fix_round = False
    include_diff = False
    full_gate = False
    base_ref = ''
    worktree = ''

    i = 1
    while i < len(args):
        a = args[i]
        if a == '--note':
            notes.append(args[i + 1]); i += 2
        elif a == '--field':
            field = args[i + 1]; i += 2
        elif a == '--fix-round':
            fix_round = True; i += 1
        elif a == '--include-diff':
            include_diff = True; i += 1
        elif a == '--full-gate':
            full_gate = True; i += 1
        elif a == '--base-ref':
            base_ref = args[i + 1]; i += 2
        elif a == '--worktree':
            worktree = args[i + 1]; i += 2
        else:
            sys.exit(f'unknown argument {a}')

    task = find_task(task_id)
    if field == 'model':
        print(resolve_tiered_model(task))
    elif field == 'branch':
        print(branch_of(task['feature']))
    elif field == 'feature':
        print(task['feature'])
    elif field == 'kind':
        print(task['kind'])
    elif field == 'files':
        for f in parse_scoped_files(task['files']):
            print(f)
    elif field is not None:
        sys.exit(f'unknown --field {field}')
    elif fix_round:
        print(
            render_fix_round(
                task,
                notes,
                base_ref=base_ref,
                worktree=worktree,
                include_diff=include_diff,
                full_gate=full_gate,
            )
        )
    else:
        print(render_initial(task, notes, full_gate=full_gate))


if __name__ == '__main__':
    main()
