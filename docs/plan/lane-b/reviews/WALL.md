# WALL review before the dev merge (Line A, Fable, 2026-12-25) — BLOCK: the wall does not stay live and its inspector cannot open a running agent

Reviewed lane-b `a13dd37e..fb740631` by reading. Line B takes the fix round.

## Blocking
1. `watchWallStore.ts:140-145` with `ws_routes.rs:49-52, 690, 722` — the store waits for `invocation_started` / `invocation_finished` on `/ws/global`, but that stream forwards only `GLOBAL_SESSION_KINDS`, which holds neither: a finished agent keeps its tile and a new one never appears until a reconnect. The test injects frames by hand. **Ruling (Line A):** add `invocation_started` and `invocation_finished` to the global stream's kinds (additive; they are small and carry no text), with a daemon test that a real run's start and end reach `/ws/global`; do not poll.
2. `WatchWallPage.tsx:215-222` — the drawer gets no `live` prop, so it calls `GET /api/invocations/{id}`, which answers 404 for a running invocation (the row is written at the end, `invocations_routes.rs:450, 475-477`; `InvocationInspectorDrawer.tsx:24, 215-219`). Pass the live props the session views pass.
3. `WatchWallPage.tsx:213-224` — the drawer is mounted without the `fixed inset-y-0 right-0 z-40 flex` host every other caller uses (`SessionWorkspace.tsx:1200`), so it takes the wall's place instead of sliding over it.
4. `watchWallStore.ts:143-149` — no throttle or coalescing (one GET per start, two at mount, each loading every running session); use the one-in-flight / one-waiting / ≥1 s pattern (TimelineView's hook).
5. `watchWallStore.ts:115, 140-142` — a read in flight when `invocation_finished` arrives is applied and puts the ended agent back; bump a mark on pushed frames as `attentionStore.ts` does.

## Follow-ups (Line B)
6. `WatchWallPage.tsx:109-116` — no keydown Esc where fullscreen is refused or missing; no `visibilitychange` re-request of a dropped wake lock; `FlowWorkbench.tsx:266-267` never clears the flag on unmount.
7. `watchWallStore.ts:93-94, 48-53` — `text_so_far` catch-up ignored (empty tile mid-run); every delta re-renders the whole wall; a line with no newline grows without bound.
8. `WatchWallPage.tsx:74` — the dot is always running-coloured and pulsing, also for `stuck` and `waiting_answer`.
9. `ws_routes.rs:108-113` runs `list_project_agents` once per running invocation; `watchWallStore.ts:65-67` blanks card code and title on a card change with no re-read.

Passed: the GET is read-only (`lookup` takes no lock, upgrades or creates nothing; `watch_running` takes two std mutexes one after the other, never nested or across an await) and is in the GET audit; tail text masked by `StreamMask` before broadcast, progress by `mask_progress`; subscriptions capped at 12, dropped on tile change and unmount, no double-subscribe on reconnect; no unwrap/expect/wildcard; boundaries untouched; tokens, tabular-nums, `ariaPressed`, native buttons with a focus ring; no CLI started in tests.
