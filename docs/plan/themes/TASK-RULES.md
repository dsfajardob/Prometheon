# Rules for every EPC-025 theme task (read before starting)

- Workspace: `/Users/davsatu313/Documents/Prometheon/`. The core repo is `prometheon/`, on branch dev. Your worktree is `prometheon/.worktrees/<TASK>` on branch `task/<TASK>`. Design proposals are in `/Users/davsatu313/Documents/Prometheon/theme-proposals/<id>/` (read-only). Theme pack repos go in `/Users/davsatu313/Documents/Prometheon/themes/<id>/`.
- Read `prometheon/AGENTS.md`, then `docs/plan/LINE-C-THEMES-BUILD.md`: §F.1 (rules), your task's brief or row (§F.3 / §F.4), and the sections it names. Where the build plan and `docs/plan/LINE-C-THEMES.md` differ, the build plan wins; the user's answers in the appendices of LINE-C-THEMES.md win over both.
- Edit only the files your task owns. Commit only on your task branch. Never merge, switch branches, create worktrees, push, use a bare `git stash`, or `git checkout` in the main checkout.
- Inside the worktree, don't run pnpm; use the root's `node_modules/.bin/{tsc,oxlint,vitest}` and `~/.cargo/bin/cargo`.
- Rust: `CARGO_TARGET_DIR=/Users/davsatu313/Documents/Prometheon/prometheon/target/wt-<TASK>` and `CARGO_BUILD_JOBS=4`.
- Gate: `scripts/orchestration/gate.sh "$PWD" --fast --task <TASK>`, plus `--rust` if you touch `crates/` or `bindings.ts`. It must exit 0; act on the exit status. Before any heavy command, check `uptime`: if the 5-minute load is above 12, wait.
- No real paid CLIs, no network fetches, no credentials, no personal data in fixtures. Never touch ports 3000/5173/8421/5421, `/tmp/prometheon-data` or `~/Library/Application Support/*prometheon*`. Captures use only the ports `scripts/orchestration/capture.sh` gives.
- The UI must be PERFECT: follow DESIGN.md's token discipline, keep layouts stable and accessible, and attach before/after captures for `[visual]` tasks.
- When you find a contract gap, don't invent around it. Report it to the orchestrator in your final report.
- Final report, short: the commit tip, what was done, the gate exit, anything left or blocked, and any contract gap.
- Privacy: some proposal pictures (`screens/03-harness-*.jpg` of kiln, bitfire, ink_2) show a local folder path of this machine. Never copy proposal pictures into a theme pack, a fixture or any repo; packs carry only their own assets.
- More privacy: `05-live` pictures of ink and ink_2 show an account name, and all six proposals' `html/03-harness.html` hold a local path. Never copy proposal html or pictures anywhere; captures must show only the stand-in identity and stand-in paths.
- Scratch: use only a folder named after your own task and role (e.g. `scratchpad/rev-PARTS-01/`, `scratchpad/PARTS-01/`); never `rm -rf` or write into a scratch folder you did not create.
- Keep every `data-testid` the capture driver relies on (list in GAPS.md, KIT-01 fix row); renaming one breaks the screen captures.
- Privacy, more: galley and faceplate `screens/03-harness-light` also show a local account path. Same rule: never copy proposal pictures.
- Captures: always run the MAIN checkout's `/Users/davsatu313/Documents/Prometheon/prometheon/scripts/orchestration/capture.sh <your worktree> <out> <driver>` without CAPTURE_PORTS: it takes a port-set lock and picks a free set, so parallel captures never stop each other. Never kill processes on capture ports yourself.
- Scratch lives only under /private/tmp/claude-501/s/168256980452/scratchpad/<your task>-<role>/, never inside the repo or a worktree (no `scratchpad/` folder in the checkout).
