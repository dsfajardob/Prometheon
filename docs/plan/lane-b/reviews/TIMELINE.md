# TIMELINE review before the dev merge (Line A, Fable, 2026-12-24) — BLOCK narrowly

Reviewed lane-b `10479acf..485da40b` by reading.

## Blocking (Line A fixes on `fix/lane-b-timeline`)
1. `flow-engine/src/timeline.rs:276`, `timeline_replay.rs:54`: `match Some(session) { … _ => … }` wraps `&SessionEvent` in `Some` only to get a wildcard arm past `deny(clippy::wildcard_enum_match_arm)`; a new variant is silently ignored.

## Taken in the same fix round
2. `TimelineView.tsx:192`: re-reads GET /timeline on every `session.updated_at_utc_ms` change, with no throttle or in-flight guard.
6. `timeline_replay.rs:259,263` + `ReplayView.tsx:236`: pruned-round lines share `seq: 0` and "Round N" (duplicate React keys, "Round 2 · Round 2").

## Follow-ups (Line B, not blocking)
3. `timeline_routes.rs:50-74`: `session_events` uncapped (export caps at 500,000); all four GETs hold the full log; /replay has no limit or `since`; /turn-line reads the full log for progress and gates.
4. `timeline_routes.rs:135,181`: `read_invocations(Session)` runs one usage query per invocation and selects reasoning/prompt/agent snapshots the projections never use; the card route loads the whole session's set.
5. `SessionTurnLine.tsx:52,296`: the progress ring's done/total is read only when a turn starts; `TurnProgress` events trigger no read.
7. `sessionRules.ts:1162-1179` + `ReplayView.tsx:103`: `replayStateAt` rescans every frame per 100 ms tick and uses `unshift` (quadratic).
8. `timeline_routes.rs:165-177`: the card timeline deserialises every session of every workspace to find a card (same as `test_results_db.rs:463`).
9. `ReplayView.tsx:209` raw node ids and `CardDetailDrawer.tsx:250` raw agent ids although /turn-line returns `agent_names`; the drawer's card timeline is read once per open (stale on a live card).

Checked clean: GETs read-only (`for_write=false`), no process, listed in the GET audit; no paths outside the store; timeline/replay text masked at rest; no unwrap/expect; domain imported only from canvas; DESIGN tokens, tabular-nums, 8px dots; no new shortcuts; tests use no real CLI.

## Fix round (Line A, `fix/lane-b-timeline` d9ddb2b9 + b8c69e92) — Fable check: MERGE
Findings 1, 2 and 6 fixed: all 79 `SessionEvent` variants are named in each of the three matches (turn line, session timeline, card timeline), behaviour unchanged; TimelineView reads through a hook (one in flight, one waiting, ≥1 s apart, cleared on unmount); pruned replay lines keyed by round with "Round N" once. `timeline::wire_name` unchanged. New follow-ups for Line B:
- `timeline_replay.rs:303` (`_ if summarized…`) and `:333` (`EventPayload::Session(_) => continue`) in `project_replay` still ignore a new `SessionEvent` silently (same class as finding 1).
- The API client's fetch has no timeout, so a timeline GET that never settles blocks later re-reads until unmount or a session change (`TimelineView.tsx:214-216`).
- (Line A, INSIDE-08 ruling 2026-12-25) Replay shows sub-agents from the stored sub_runs (`GET /api/invocations/{id}/inside`), because `project_replay` drops `SubagentStarted`/`SubagentEnded` and `ReplayFrameKind` has no sub-agent kind. Follow-up for Line B: add sub-agent frame kinds (with an optional `sub_run`) to `project_replay` and `replayStateAt`, then Replay can switch to them.
