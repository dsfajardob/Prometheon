# QUALITY review (feature/EPC-019-QUALITY at a85afbc4): BLOCK (2)

Reviewed each task's own change (`git diff M^1 M` for 698eab10, 0274901c, a85afbc4) in `.worktrees/REVIEW-Q` (detached at a85afbc4). The suite is honest where it runs: fake CLIs only, port 0, temporary folders, no fixed sleeps in the new files, every ignored test has a ledger row, and `make check` runs what it says and stops on the first failure. Two things block: the story named "local Git delivery" never delivers, and the benchmark cannot start a run at all.

"(probe)" means confirmed by running; "(by reading)" means not run. The probes were temporary edits inside `.worktrees/REVIEW-Q` only, each reverted; no real CLI ran, nothing left loopback, and no port or folder of the user's instance was used. The worktree is removed. The build folder `target/wt-REVIEW-Q` (11 GB) is left for the fix check; delete it if none follows.

What ran green (probe): `acceptance_stories_integration` (7), `acceptance_diagnostics_integration` (2 + 1 ignored), `recorded_replay_integration` (1), `recorded_streams_replay` (3 + 1 ignored), `harness_e2e` (8 + 3 ignored), the six `daemon_integration` tests whose waits QUALITY-01 changed, `turn_transitions_integration::new_sessions_take_cards_at_once…`, `node --test scripts/benchmark-reference.test.mjs` (5), `make check-design`, `make check-credentials`, `sync-definitions --check`. The two acceptance programs were then run 6 times each, 4 programs at once, at a 1-minute load of 12 to 17: 24 of 24 green. The whole `make check` and the timing tests were not run (targeted tests only).

## Blocking

1. `crates/flow-daemon/tests/acceptance_stories_integration.rs:610-695`, `tests/acceptance/fixtures/acceptance-flow.json:124`. **The "local Git delivery" story never delivers.** It launches with `"delivery_policy": "Manual"`, never calls `POST /api/sessions/{id}/deliver`, and asserts only that the work sits on a `prometheon/` branch, that a plain run publishes `prometheon/run-<8 hex>`, and that the person's repository is unchanged (`:680-684`). That is Git isolation, which Line A already tests. Delivery, the one operation that writes the person's branch, has no independent check, although QUALITY-02's acceptance item 2 lists it.
   - Scenario: `DeliveryDriver::deliver` writes the wrong ref, or nothing, or the default timing stops firing. Every acceptance story stays green.
   - It is also the independence rule broken in spirit: the implementer met what looked like a mismatch (see the Delivery question) and changed the scenario so the question never arises, instead of asserting what the spec says.
   - Fix (probe: works on this tip): keep the Manual part as the "nothing moves until asked" half, then `POST /api/sessions/{id}/deliver` and assert 200 with one result whose outcome is `delivered` and whose `previous_head` is the person's head from before; `main:out.txt` holds the content and `rev-parse main` is `delivered_head`; HEAD is still `refs/heads/main`; `git status --porcelain` is empty; no remote; `GET /api/sessions/{id}/deliveries` lists one record. Add a second pass with no `delivery_policy` that reaches the same end state with no request (the ruled default). Expected values go in the fixture. If one of these fails, it becomes a `KNOWN` test plus a ledger row.

2. `scripts/benchmark-reference.mjs:124-128`, `:153-157`, `:165`. **An authorized benchmark run fails at its first request.** `api()` sends no `Origin` header, Node's `fetch` adds none (probe, Node 26.15: a POST arrives with no `Origin`), and the daemon refuses every state-changing request without one (`crates/flow-daemon/src/routes.rs:382-392`; probe: the same request shape to a test daemon answers `403 ORIGIN_FORBIDDEN "State-changing requests require an allowed Origin header"`). So `--authorized --daemon … --workspace …` always ends with exit 2 before any run starts; the cancel call at `:165` would fail the same way. Nothing caught it because the run path has no test: `benchmark-reference.test.mjs` covers the refusal and the pure functions only.
   - Fix: send `origin: new URL(daemon).origin` on every request (probe: Node sends an explicit `Origin`), and add an offline test that drives `main` against a stub server on `127.0.0.1:0` which answers 403 to a POST without `Origin` and a canned finished run otherwise. Still no CLI and no daemon.

## Take with the fix

1. `tests/acceptance/fixtures/acceptance-flow.json:16`. The fake CLI's commit reads the developer's own global Git config: the daemon's sandbox (`IdentityEnv::Sandbox`) covers the daemon's Git calls, not a CLI's. With `commit.gpgsign = true` in the home folder's config and a signer that fails, `story_local_git_delivery` fails: the step ends "Uncommitted changes are left in the working folder", session `Failed` (probe: `HOME` pointed at a folder with such a config). With a working signer it would open a passphrase prompt on the developer's screen. A global `core.hooksPath` runs too. Fix (probe: green under the same `HOME`): `-c commit.gpgsign=false commit -q --no-verify -m 'Add out.txt'`, as Line A's fake does at `crates/flow-daemon/tests/change_sets_delivery_integration.rs:214`.

2. `tests/acceptance/fixtures/acceptance-flow.json` (its location). The quick gate knows `tests/fixtures/*` only (main checkout `scripts/orchestration/gate.sh:330`, `:473-477`), so a diff that touches only this file runs no Rust test and no TypeScript check and exits 0 (by reading, plus a run of the script's `case` on the path: no arm matches). Every expected number of the acceptance stories lives in that file. Scenario: a fix round edits an `expect` value or a marker and breaks a story; the task gate is green and it shows only at the epic's full gate. Fix: move it to `tests/fixtures/acceptance/acceptance-flow.json` (the gate then selects both acceptance test files by the file name; AGENTS.md §5 names `tests/fixtures/` as the place), and update the two `include_str!` paths, the fixture's `about`, the module docs and `docs/KNOWN_ISSUES.md` row 22.

3. `scripts/benchmark-reference.test.mjs:60-62` (by reading; no Windows here). The report test passes `baselineDir: '/b'` and expects `file:///b/home.png`. On Windows `pathToFileURL(path.join('/b', 'home.png'))` resolves against the current drive (`file:///D:/b/home.png`), so the last step of `make check` fails on `windows-latest`. Fix: build the expected `href` in the test with the same `pathToFileURL(path.join(…))`.

4. `tests/fixtures/recordings/OpenCode/usage.expect.json`. The one recorded usage case with no `output_tokens`, so neither replay test (`recorded_streams_replay.rs:201-208`, `recorded_replay_integration.rs:319-326`) checks OpenCode's output count, though the README (`tests/fixtures/recordings/README.md:10-11`) says both counts are what the adapter must report. The recording says 136 + 41 + 21. Fix: add `"output_tokens": 198` (probe: both the value and the test hold).

5. `crates/flow-daemon/tests/acceptance_stories_integration.rs:419-421`, `:451-461`. The card story's doc says each card reaches the per-card agent "(its own prompt names it)", and nothing asserts it: the checks are two `BUILD_CARD` calls and one succeeded unit per card. A driver that handed both runs the same card's brief would pass. Fix: have the fake log the `ACC_BUILD_CARD` prompts (as `spec.prompts` does) and assert one names each card's title, or drop the claim.

## Follow-ups (Line C)

1. At the merge that brings INSTALL and QUALITY together: un-ignore `diagnostics_report_names_each_prerequisite_and_its_fix` (`crates/flow-daemon/tests/acceptance_diagnostics_integration.rs:364`) and delete ledger row 26 in the same commit. Heads-up (by reading `task/FIX-INSTALL` at 6ebdfb8b): it will fail at `:402-405`. The test expects the harness item's `subject` to be the harness id, as the contract comment says (`crates/flow-contracts/src/diagnostics.rs:39-40`: "a harness id"), and the rule now sets the program name (`crates/flow-engine/src/diagnostics_rules.rs:201`, `hermes` for `Hermes`). Decide in INSTALL which one is the contract; the test is doing its job.
2. AGENTS.md §3.3 (`:41`) and `docs/plan/RULES.md:122` state only the run half of D-057. One sentence would stop the next reader from asking the Delivery question again: in a session only Delivery writes the person's target branch, under the session's timing, and the default is after each card. An orchestrator edit.
3. `scripts/orchestration/gate.sh` never runs `node --test scripts/benchmark-reference.test.mjs`; only `make check` and CI do, and nothing here runs those before a push. `make check` has no `cargo fmt --all -- --check` and no `sync-definitions --self-test`, both of which the gate has (the workflow installs `rustfmt` and never uses it). The workflow itself has never run (nothing is pushed): watch its first run, Windows above all.
4. Short bounds left in files QUALITY-01 called isolated from load (none failed here): `crates/flow-daemon/tests/daemon_integration.rs:3667-3683` (10 s and 15 s socket bounds, a fixed 70 ms sleep), `:3261` (10 s) and `:3287-3303` (a 1 s retry loop).
5. `crates/flow-daemon/tests/acceptance_diagnostics_integration.rs:464-467` asserts contiguous sequence numbers on a session socket. Numbers are per workspace store, so this holds only while the session is alone in its workspace; `joined == whole` (`:459-463`) is the real "no gap, no repeat" check.

## Delivery question

**It is a ruled exception.** The implementer's premise is right in fact; the conclusion drawn from it is Blocking 1.

What the default really does (probe: the story's own fixture with `delivery_policy` removed): at the end of the round the session's work is delivered into the person's `main` by fast-forward in their checkout. `main` moved from `8e3981e3` to `bce3f3cd`, the index and working tree gained `out.txt`, `git status` stayed clean, HEAD stayed `refs/heads/main`, and no other ref of theirs changed. Line A's own test asserts the same (`crates/flow-daemon/tests/change_sets_delivery_integration.rs:274-305`). For a step without cards the rule is `crates/flow-engine/src/session_engine/delivery.rs:157-186`: under `AfterEachCard` an undelivered change set goes at a clean end of round.

The rulings:
- `IMPLEMENTATION_PLAN.md:678` (D-057): "nothing is checked out or merged into the user's branch: the user decides, and in sessions the Delivery step of the session engine does it under the session's delivery policy."
- `IMPLEMENTATION_PLAN.md:742` (§5.1, EPC-009, R1): "Session runs publish no `prometheon/run-*` branches; plain flow runs stay as D-057. Only Delivery writes a user branch, under `DeliveryPolicy`, via merge-tree + commit-tree, then `ff-only` in a clean checkout that has the target open, else a compare-and-swap `update-ref`." And R5: "`DeliveryPolicy::AfterEachCard` is the `#[default]`; the other values stay, without aliases."
- `IMPLEMENTATION_PLAN.md:387` (FTR-DELIVERY): "default timing after each card (CON-001)."
- The contract says it too, `crates/flow-contracts/src/sessions_turns.rs:155-156`: "When a session's work is delivered into the user's target branch. Only a delivery writes a user branch; until then the work stays on the session branch."

AGENTS.md §3.3 speaks of a run, and a plain run does behave as written (the story proves that half). So there is no violation, and the story should assert the ruled behaviour instead of stepping around it: Manual moves nothing until asked, then a delivery moves the target branch and only that; the default does the same with no request.

## Orchestrator ruling (2026-12-27)
BLOCK(2) accepted. The delivery answer stands: delivering onto the user's branch is the ruled exception (D-057; EPC-009 R1/R5). Line A does one fix round, FIX-QUALITY, on task/FIX-QUALITY from a85afbc4:
- **B1:** the delivery story asks for the delivery and asserts that the user's branch carries the work. Add a pass with the default timing (`AfterEachCard`) that checks the same at round end, and keep the isolation checks for the run's own branches.
- **B2:** the benchmark sends the daemon's own Origin on every request, with a stub-server test of the run path that fails without it.
- **Take now, all five:**
  - the fixture's commits use a repo-local identity and never read the global Git config (no signing);
  - the quick gate watches tests/acceptance/fixtures;
  - the benchmark test runs on Windows;
  - OpenCode output tokens are pinned;
  - the card-story claim gets its assertion.

## Fix check (2026-12-27): BLOCK (1)

Commit `cafce422` on `task/FIX-QUALITY` (`git diff a85afbc4 cafce422`), checked in a detached worktree that is now removed together with its target folder. One point is left; everything else is done and proven.

**What ran, all exit 0:** `acceptance_stories_integration` 8 passed; both delivery stories 12 more times in pairs (24 story runs, load 12 to 14), none failed; `acceptance_diagnostics_integration` 2 passed, 1 ignored as before; `recorded_streams_replay` 3 passed, 1 ignored; `recorded_replay_integration` 1 passed; `node --test scripts/benchmark-reference.test.mjs` 6 passed.

### Blocking

1. **The plain-run half of `story_local_git_delivery` now runs on an empty change** (`acceptance_stories_integration.rs:739-782`) (probe). The ruling said to keep the isolation checks for the run's own branches, and the commit message says they stay. The lines stay, but the plain run now starts after the delivery, on a `main` that already holds `out.txt` = `work`. The fake CLI writes the same file, so its commit has nothing to commit: the run's published commit has the same tree as the delivered head (`git diff --stat <delivered head> <run commit>` is empty). So:
   - `git show <run branch>:out.txt == "work"` (`:775-776`) holds because of what `main` already had. It no longer shows that a run's work lands on its own branch (AGENTS.md §3.3).
   - "a plain run leaves the person's repository as it was" (`:778-782`) is checked on a run that had no file to put anywhere. A moved `main` or a switched HEAD would still be caught; a run that wrote its files into the person's index or working tree would not.
   - At a85afbc4 this half was real: the run added `out.txt` on an untouched `main`.

   **Fix, tried and green:** move the plain-run block (`:739-776`) before the `POST …/deliver` call (`:708`), right after the "nothing moves until the delivery is asked for" assertions, and compare the person's view with `before` there. In my probe I also asserted `git diff --name-only <user head> <run commit> == out.txt`, so the run's own commit has to bring the file; the delivery after it passed every assertion unchanged. The other way is to let `ACC_COMMIT` write new content on each call.

### Done and proven

- **B1, on request.** Under `Manual` the story asserts that nothing moved and that there is no delivery record. `POST /deliver` answers 200 `delivered` with `previous_head` equal to the old head. Then `main` is at the delivered head, `main:out.txt` is `work`, HEAD is `refs/heads/main`, the status is empty, there is no remote, and there is exactly one record `(main, old head, delivered head)`. These assertions prove the claim.
- **B1, default timing.** `story_local_git_delivery_at_the_default_timing` (`:794`) sends no policy and no request, waits for the record and ends in the same state through the same `assert_delivered`, plus one record with `target_branch` `main` and `previous_head` the old head. A record exists only for a delivery that reached the branch (`flow-contracts/src/delivery.rs:464`).
- **B2.** `api()` adds `origin: new URL(daemon).origin` to every request (`benchmark-reference.mjs:127`), and it holds the script's only `fetch`. The stub refuses a POST without Origin, or with another one, with 403 as the daemon does, and the test checks that every request carried it. With the header removed in my copy the test fails: `POST /api/flows/tpl_software_factory/runs: 403 … ORIGIN_FORBIDDEN` (probe). The daemon accepts its bound address as Origin (`routes.rs:1492`, "bound address POST").
- **Take 1, Git identity: real** (probe). The fake CLI exports `GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1` and commits with `-c commit.gpgsign=false … --no-verify`; the bench gives the repository its own identity. With `HOME` and `XDG_CONFIG_HOME` on a folder whose `.gitconfig` forces signing through `/usr/bin/false` and points `core.hooksPath` at failing `pre-commit` and `commit-msg` hooks, all 8 stories pass. The same config makes an ordinary commit fail ("hostile hook ran", exit 1), so the probe bites. The commits that reach `main` are authored `Acceptance <acceptance@prometheon.invalid>` and unsigned.
- **Take 2, quick gate.** On dev (`3567f3f1`) `gate.sh:330` and `:473` match `tests/*/fixtures/*`; for this fixture the selection finds both acceptance test files (simulated).
- **Take 3, Windows.** The expected links are built with `pathToFileURL(path.join(dir, 'home.png'))`, as the script builds them (`benchmark-reference.mjs:99`) (by reading; no Windows machine here).
- **Take 4, OpenCode tokens.** `output_tokens: 198` is pinned and compared: with 199 the replay fails with `OpenCode/usage: output_tokens "198", expected "199"` (probe). The daemon replay reads the same file and passes.
- **Take 5, card story.** Each build prompt is logged. With the plan step's whole output set aside, each prompt names exactly one card and the two prompts name both cards (`:466-481`). The logged prompts show why the output is set aside: the handoff lists both cards, then comes `## Card ACC-1: Login form` (probe). A wrong routing, or a prompt without its card, fails the assertion (by reading).

### Seen, not judged

- The delivery puts the engine's checkpoint commit on the person's branch: after it, `main` reads `flow checkpoint refs/flows/<run>/n_code/iter_1` on top of `Add out.txt` (probe). This is Line A's delivery and outside this fix; whether that subject line belongs on a person's branch is theirs to rule.


## Orchestrator ruling on the fix check (2026-12-27)
BLOCK(1) accepted. Move the plain-run block before `POST /deliver`, compare with `before`, and assert that the run's own commit brings `out.txt`. No further fix check; the orchestrator checks the test.
The `flow checkpoint refs/flows/...` commit message that delivery leaves on the user's branch is existing DELIVERY behaviour. It goes to Line C: the delivered commits should carry a message that says what the run did.
