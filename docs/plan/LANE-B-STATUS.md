# Line B status

Live status of Line B (`docs/plan/LANE-B.md`). Line B keeps this file on branch `lane-b`; the copy
on `dev` is what Line A last merged. Under 6 KB.

## Now
- B0 in progress (`B0-00`, `B0-01`, `B0-06`, `B0-02`, `B0-04` done; `B0-05` ready to gate; next: `dev` sync, `B0-03`, then B1 EPC-010).
- No sub-agents running.

## Done on lane-b
- `B0-00` — Fixed 4 pre-existing `oxlint 1.97.0` warnings on `dev@52294eaa` (`--fast` gate exit 0; `7ecf11c7`).
- `B0-01` — Dropped unconfirmed `--allowed-tools` from `AntigravityHarness`, set `checked_versions: "1.6.1"` (`--fast` gate exit 0; `ffafd716`).
- `B0-06` — Clear error naming `settings.json` path and recovery steps when corrupt on resume (`--fast` gate exit 0; `12695bd0`).
- `B0-02` — Fixed test-side races in 3 flaky tests (`wait_completed`, POSIX `sleep 10` shim, orphan reap poll); `--fast` gate exit 0 + 15/15 stress runs passed (`90fece8b`).
- `B0-04` — Added Tauri `on_download` handler (pure URL/path guards + unit tests) and deferred blob URL revoke in `DataStorageSection.tsx` (`--fast` gate exit 0 incl. `flow-tauri`; merged in this commit).

## Ready for Line A review
- `B0-00` (pre-existing `oxlint 1.97.0` fixes, 1 line each): `packages/canvas/src/session/{sessionBreakpoints.test.tsx,SessionGraphView.tsx,NewSessionModal.tsx}`, `packages/domain/src/desktopNotifications.test.ts`.
- `B0-01` (hook edit in Line A harness class): `crates/flow-harnesses/src/classes/antigravity.rs`, `definitions/harnesses/Antigravity.json` (`checked_versions: "1.6.1"`).
- Next checkpoint: M1, after B0-B3.

## Questions for Line A
- **Q1 (`B0-00`, `oxlint 1.97.0` baseline on `dev@52294eaa`):** Clean `lane-b` (cut from `dev@52294eaa`) failed `gate.sh` with 4 pre-existing `oxlint 1.97.0` warnings (`sessionBreakpoints.test.tsx:108`, `desktopNotifications.test.ts:93`, `SessionGraphView.tsx:161`, `NewSessionModal.tsx:779`). We fixed them with zero behavior change in `B0-00` so every Line B gate exits 0 honestly. Nothing blocked; confirm at M1 or cherry-pick to `dev`.

## Follow-ups
- (none yet)

## Line B features (`PROGRESS.md` §4)

| Order | Epic | Feature | Rows | Done | % | State | Starts when | Updated |
|---|---|---|---|---|---|---|---|---|
| B0 | — | Setup, flaky tests, backlog | ~11 | 5 | 45% | in progress | now | 2026-12-19 |
| B1 | 010 | Knowledge plugin (5 features) | 16 | 0 | 0% | queued | now | 2026-12-19 |
| B2 | 018 | ORPHANS, BACKUP | 7 | 0 | 0% | queued | now | 2026-12-19 |
| B3 | 012 | PINS | 4 | 0 | 0% | queued | now | 2026-12-19 |
| B4 | 008 | PREVIEW, RESULTS | 7 | 0 | 0% | waiting | H2 | |
| B5 | 012 | EXPORT, TIMELINE, SUMMARY, PROJECTDASH, CALENDAR, COMPARE, WALL | 25 | 0 | 0% | waiting | H3 | |
| B6 | 011 | SEARCH | 5 | 0 | 0% | waiting | H4 | |
| B7 | 010 | FILES | 3 | 0 | 0% | waiting | H4 | |
| B8 | 013 | USAGE, PRICING, METER, CONSUMPTION | 20 | 0 | 0% | waiting | H6 | |
| B9 | 016 | SHELL, HOME, ACCESS, HELP | 14 | 0 | 0% | waiting | A4, B8, B2 | |
| B10 | 018 | RETENTION | 7 | 0 | 0% | waiting | H8 | |
| B11 | 021 | SEEN | 3 | 0 | 0% | waiting | B7, B8 | |
| B12 | 016 | LANGUAGE | 8 | 0 | 0% | waiting | H9 | |
| B13 | 019 | INSTALL, QUALITY | 8 | 0 | 0% | waiting | B12 | |
| B14 | 020 | PLATFORM | 5 | 0 | 0% | waiting | B13 | |
| B15 | 022 | BREAKER | 3 | 0 | 0% | waiting | B13 | |

## Tasks in flight (`PROGRESS.md` §6)

| Task | Line | Stage | Gate | Review | Branch / worktree | Updated |
|---|---|---|---|---|---|---|
| B0-05 | B | gate | — | — | task/B0-05 | 2026-12-19 |

## Ledger
- 2026-12-19 18:34 -05 (`agy usage`): Gemini Weekly 6% rem (resets 20:32 -05), 5h 99% rem; Claude/GPT Weekly 100% rem, 5h 100% rem.
- Runs per task: none yet (direct edits under 25 non-test lines per `RULES.md` Routing for B0-01/02/06).
