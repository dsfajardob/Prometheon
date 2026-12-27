# Line B follow-up batch, review before the dev merge (2026-12-27) — PASS, three small fixes to take with the merge

Reviewed `lane-b` `8c179eee..fc45b5d6` (39 files, +590/-119; the merges METER-FIX, METER-PARSERS, USAGE-FOLLOWUPS, LANEB-SMALL, LANEB-BACKLOG) by reading the whole diff and the code around each change, against the wording of each item in `docs/plan/lane-b/reviews/{METER,PRICING,USAGE}.md`.

Run in a scratch worktree at `fc45b5d6` (removed, with `target/wt-REVIEW-LB`): the engine's `plan_meter` (3) and `pricing` (4) tests; the harness crate's unit tests (99, 1 ignored), `subagent_parsers` (28), `live_telemetry_e2e` (5); the daemon's `db`, `usage_routes`, `ws_routes`, `plans` and `definitions` unit tests (82), `plans_integration` (5), `usage_integration` (2), `consultations_integration` (9), `usage_records_integration` (4), `inside_store_integration` (6), `get_readonly_integration` (3), `pricing_integration` (3); the five UI test files the batch touches (29 tests). All pass. A trial merge with `dev` (`45d70ad3`; `dev` has since moved by one docs commit, the conflicts are the same) was built and tested there too: see finding 3.

"Probe" marks a reviewer's probe (none kept): one through the runner and `GET /api/plans` with four Claude refusal shapes, one that upgrades a store at dev's 65, one in vitest around the app's clock. Not run: clippy, the TypeScript build, oxlint, the Specta check and the whole suites (the gate's).

## Blocking
None.

## Take with the fix
Each is a few lines. None makes anything worse than `dev` is today except 2, which is new with this batch.

1. **A Claude refusal that names no window still holds nothing, and is listed under a window called "rate limit" (probe).** Follow-up 11's last point is where it was, with another word.
   - What the code does: `claude.rs:569-571` now gives such a hit the kind `rate_limit` where it gave `rejected`. `invocation_runner.rs:641` keeps every kind as the hit's window and `:1014` stores it. `plans_routes.rs:193` holds the CLI only for a hit whose window is NULL.
   - Probe, the line `{"type":"rate_limit_event","rate_limit_info":{"status":"rejected"}}` through the runner: the stored hit is `(ClaudeCode, "rate_limit")`; `GET /api/plans` answers `windows: []` and no `at_limit_until_utc_ms`; the timeline prints "rate limit" as the window (`PlansPage.tsx:109`). No ring, no bar.
   - What says otherwise: commit `10deb86d` and the comment at `claude.rs:568` say it "holds the CLI"; the test under `claude.rs:1051` checks only the word.
   - The same gap for a named window: N2's fix covers the form without `unifiedWindows` only. Probe: `rateLimitType: seven_day_opus` beside `unifiedWindows: {five_hour}` keeps a hit on a window with no reading, and nothing turns red.
   - Fix: the runner keeps no window for the kind that names none (one constant in `flow-contracts` that `claude.rs:570` and `invocation_runner.rs:641` share), and `plans_routes.rs:193` also takes a hit whose window has no reading of that CLI. One line in `plans_integration.rs` that reads `at_limit_until_utc_ms` after such a run. Otherwise keep 11's last point and the rest of N2 open in the status.

2. **After a time with nothing to weigh, the first windows are weighed at the time the app started, for up to a minute (probe; new with N6).**
   - What the code does: `PlanMeterStrip.tsx:17` takes `now` once. `:21-22` now starts the interval only when there is a window or a CLI at its limit, and `now` moves only on its ticks. Before, the clock ran from the first read, so `now` was never more than a minute old.
   - Probe (the app's hook around `PlansPage`): the app is up four hours with no window, then the overview brings a 5-hour window that resets in one hour and a 7-day window whose reset passed an hour ago. The page reads "resets in 5h 00m" and "7 days, 30% used, resets in 3h 00m". After the first tick it reads "resets in 59m" and "not reported, reset 1h 01m ago".
   - Who sees it: the first reading of a new installation, and a project with older readings added to a running app. The strip and the rings read the same view (`PlansPage.tsx:179-180`, `planWindows.ts:45-53`), so a window that has reset is drawn as live for that minute.
   - Fix: take `now` again when the clock starts (one line in the effect at `:20-24`), and one assertion for it in `plansPage.test.tsx:154`.

3. **The merge into `dev` needs three things done by hand, or its tests fail.** `git merge-tree dev fc45b5d6` conflicts in `flow-contracts/src/export.rs`, `flow-daemon/src/db.rs`, `flow-daemon/src/usage_db.rs` and the version pins of `inside_store_integration.rs` and `usage_records_integration.rs`.
   - `usage_db.rs:94` binds the consult's conversation as `?29`. Dev's `usage_db.rs:92` already binds the card's folder as `?29`. The asker's sub-select becomes `?30` and its `.bind` (`:128-132`) goes after dev's `card_worktree_folder` bind (dev `:126`).
   - Dev's `a_store_at_61_…` and `a_store_at_62_…` (dev `db.rs:4215`, `:4280`) make their older store by dropping `folder_id` and `trigger_id` (dev `:4231-4232`, `:4296-4297`). With step 66 they must drop `asker_agent_id` too. Without it the upgraded store has its `usage_records` columns in another order than a new store and both tests fail on `store_shape`. Trial merge: 64 of 66 `db::` tests pass and these two fail; with the two drops all pass, and so do the six integration files above.
   - The step list keeps dev's 63-65 before 66, and every `(65, 65)` becomes `(66, 66)`. Two of them (dev `db.rs:4313`, `:4378`) are in tests only dev has, outside the conflicts.

## Follow-ups (Line C)
- **USAGE 13 reaches no screen.** `usageApiClient.ts:151-154` keeps only `totals` of the answer, so `stores_left_out` is dropped and the figure of the last 30 days is still short without a word. Carry the count and say it where the figure is shown.
- **USAGE 12 stops at the last change, not at the end.** `usage_routes.rs:216` takes `updated_at_utc_ms`, which every later edit of the session moves (`sessions_routes.rs:2687`): renaming an ended session a week later adds a week to "Done" and to an open gate. Take the time of the event that ended the session.
- **N1's case now contradicts itself on the Plans page.** A held window whose reading has reset reads "100% used" with "reset 2m ago: not known until the CLI runs again" under it (`planWindows.ts:95`). For an exhausted window say until when the limit holds (`exhausted_until_utc_ms`).
- **N6 is partly done.** Done: the count, the clock (with finding 2), the migration header. Open: two reads of `GET /api/plans` at start; the 15 minutes and the level rule in two languages with nothing that pins them equal; a store whose token sum fails is logged, not counted; a known folder that is gone counts as "could not be read" for good.
- **USAGE 6 is still open for `agy`,** against the aside in commit `60c07c02`. `invocation_runner.rs:1115-1117` passes `structured_stream`, which is true for `agy` though its parser yields no tool call, so its records store 0 tool calls, not "not reported".
- **The plan meter has the fault LANEB-SMALL fixed on the wall.** `plansStore.ts:354-360` skips the first `connected` whatever the socket was doing: a strip mounted while the daemon cannot be reached does not read when it comes up. Same fix as `watchWallStore.ts:212-228`.

## The claimed items
| Item | State | Where |
|---|---|---|
| METER N1 | done | `planWindows.ts:85-89`, `plan_meter.rs:102-103`; `planMeterRing.test.tsx:67-71` |
| METER N3 | done | `claude.rs:573-576` (seconds or milliseconds, 0 is no time), `plan_meter.rs:48-52` |
| METER 11 | done, but its last point (finding 1) | Claude without `unifiedWindows` `plan_windows.rs:70-83`; `resets_in_seconds` `:128-133`; two slots `:121-126`; "30 days" `:90-99` |
| METER N2 | done for the form without `unifiedWindows` (probe: `five_hour` reads `exhausted`); not for a window `unifiedWindows` leaves out (finding 1) | `plan_windows.rs:70-83` |
| USAGE 12 | done, to the last change (follow-up) | `usage_routes.rs:216`, `:234-242` |
| USAGE 13 | done in the daemon (`lookup` never returns an error, so no store fails the answer); on no screen (follow-up) | `usage_routes.rs:120-174`; `usage_integration.rs:392` |
| LANEB-SMALL | done, all three | `SummaryView.tsx:301`, `ws_routes.rs:208-210`, `watchWallStore.ts:210-228` |
| METER N4 | done | `plans_routes.rs:186-197`; the test would read two hours, not one, without it (`plans_integration.rs:443-450`) |
| METER N5 | done | `plans.rs:165-188`, `ws_routes.rs:848`, `eventStreamClient.ts:250-260`; `plans_integration.rs:615` on a real socket, subscribed before the upgrade (`ws_routes.rs:770`) |
| METER N6 | partly (follow-up); the clock change brings finding 2 | `plans_routes.rs:208`, `PlanMeterStrip.tsx:18-24` |
| PRICING 15 | done | lock `plans_routes.rs:259-261` (nothing under it takes it again; this route is the only writer of `harnesses/*.json`), `definitions.rs:836-839`, list `PlansPricesSection.tsx:365-368` |
| PRICING 17, 18, 20 | done as asked (words and two secondary Saves) | `pricing.rs:197`, `flow-engine/src/pricing.rs:96-99`, `estimates.rs:17`, `PlansPricesSection.tsx:246`, `:334` |
| USAGE 14 | done | `usage_db.rs:47`, `:86-94`, `:128-132`, `:457-464`; `consultations_integration.rs:377-386`, `usage_integration.rs:372-386` |

## Schema step 66
- **Nothing else claims 66.** `STATUS.md:15` gives it to this follow-up. No other local branch is above 65 and none adds a migration file against `dev` (checked on the 30 most recent branches).
- **It applies after 65 on an existing store (probe, on the trial merge).** A store at 65 with a usage record and a consult written before the step goes to 66 with its rows, `asker_agent_id` NULL on both, the shape of a new store, and a second pass changes nothing. Its old consult is still read through the asker's record (`agt_a` asked `agt_b`, 1).
- **A GET never reads the column where it is missing.** A read-only open of the 65 store by the 66 build answers "outdated", so the store is left out until a write upgrades it.
- **The step is one `ALTER TABLE … ADD COLUMN`,** skipped when the column is there (`db.rs:1540-1542`, `apply_additive_migration`).
- **Not supported, as ruled for 62:** a store a `lane-b` build took to 66 has no step 63-65 and opens read-only as current after the merge. Recreate Line B's own stores.

## Passed
- **A GET never changes state:** the three changed GETs only read, and the read-only audit passes.
- **Zero credentials:** nothing stored; the price file is still scanned for secrets before it is written.
- **HC1:** no agent, flow or model name in new non-test source.
- **Arithmetic:** the one new float cast is bounded (`plan_windows.rs:128-133`); counts saturate; no money sum changes (PRICING 18 is words only).
- **Rust rules:** no `unwrap`, `expect` or wildcard arm in new non-test code.
- **Wire types:** every new field is optional with a default.
- **The asker is the right end:** a talk line joins two nodes and its conversation row is written before the consult starts, so the other end is the asker whichever side opened it. A chat reply (no parent) gets none and stays out of the matrix, as before.
- **Tests assert what they say,** except the one named in finding 1.
- **The main checkout was not touched.**

## Orchestrator ruling (2026-12-27)
PASS. Line B takes Take 1-3 on lane-b before the batch merges to dev:
- **Take 1:** a refusal that names no window turns the CLI red as a whole, not as a window called `rate_limit`. The test checks the state the strip shows.
- **Take 2:** the first windows are weighed at the time they arrive, not at app start. Test the reset wording against a window that resets in 1h.
- **Take 3:** in the dev merge, keep both `usage_db.rs` binds, renumbered, and drop `asker_agent_id` in dev's `a_store_at_61_…` and `a_store_at_62_…` tests. Then run the full `db::` tests and a full gate on the dev merge.
The review's follow-ups (USAGE 13 on a screen, USAGE 12 to the end, the rest of N6, USAGE 6 for agy) go to Line C in docs/plan/AUDIT-DECISIONS.md.
