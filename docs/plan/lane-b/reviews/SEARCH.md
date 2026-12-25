# SEARCH review before the dev merge (Line A, Fable, 2026-12-25) — MERGE WITH FOLLOW-UPS

Reviewed lane-b `78fc6a29..b1029ed1` by reading. Merge order: epic 006 reaches dev first (workspace steps 50-53); Line B then syncs dev, renumbers `search_index` to **54**, and Line A trial-merges that sha.

## Take with the dev sync (Line A asks)
1. `search_db.rs:156-184`, `db.rs:41` — a rebuild is one `BEGIN IMMEDIATE` over the whole store; other writers fail after the 5 s busy timeout, so "Rebuild index" during a live run can fail that run's writes. Rebuild in bounded batches (one short IMMEDIATE transaction each); `search_routes.rs:316-317` rebuilds an outdated store twice — once.
3. `search_db.rs:63-64` — chat rows read the session title with `json_extract` without the `json_valid` guard, so one bad session JSON fails the whole rebuild, including the one in the store upgrade (`:148-149`). One-line fix.
11. `tests/search_scale_benchmark.rs:29, 63` — 1 s wall-clock assertions in the normal `cargo test` will flake while agents build in parallel: keep the benchmark but `#[ignore]` the timing asserts (or loosen them ×10) and keep the correctness asserts.

## Follow-ups (Line B)
2. `search_db.rs:85-136` — `CREATE TRIGGER IF NOT EXISTS` never updates existing stores; drop-and-create by a version before the first change to what is indexed.
4. `search_db.rs:96-99`, `search_index.sql:14` — each session write re-tokenizes all its rows even when no text changed (twice when stale gates close, `sessions_db.rs:1038`); the delete walks chat rows on a `session_id`-only index.
5. `search_routes.rs:155-170` — only global agents are searched (`projects_db.rs:717`); project agents never found; a project filter drops flows and agents.
6. `search_routes.rs:208-213` — a bad search cursor reads as the first page instead of 422.
7. `triggers_routes.rs:296, 310` — offset cursor unclamped; a non-numeric one gets the extractor's rejection rather than the 422 `field_err`.
8. `SearchPage.tsx:89-92` failed rebuild is an unhandled rejection and shows nothing; `:116` "behind by 0 changes" on an outdated store; `:83` one-letter queries are sent (the palette needs 2).
9. `VirtualList.tsx:82-84, 101` — `aria-rowcount`/`aria-rowindex` invalid on list roles; the scroller is not focusable; no arrow keys.
10. `GlobalCommandPalette.tsx:152` "Nothing found yet." shows while Go to / Needs you rows match; `:174-177` Cmd/Ctrl-K opens over an open dialog and takes Ctrl-K in Mac text fields; closing keeps the old query (`FlowWorkbench.tsx:1203`).

## Line B's questions — accepted
(a) agent hit opens the Agents page; (b) project document hit opens the project's home (`spec_id` is on the target for a later deep link); (c) `?` skipped while a dialog is open (the shared single-key guard). Deep links are follow-ups.

Passed: one index per workspace, cross-workspace search through read-only `lookup`; a store without the index is skipped and marked stale; only `POST /api/search/rebuild` writes (folder lock + IMMEDIATE); indexed text from masked rows and spec bodies refused at the route when they hold a secret; query words alphanumeric-only and quoted for MATCH; snippets as React text; keysets correct on equal timestamps; 422 on bad session/run/event cursors; limits clamp 1..=50; debounced inputs, newest answer only; `ui` imports contracts only; Rust rules; no CLI in tests; Cmd-K moved off FlowCanvas, `/` kept.

## Fix round (lane-b 07261f7d, with dev synced at 9c851f07; search at step 54) — merged into dev
Items 1 (batched rebuild, each batch its own short IMMEDIATE transaction removing what its own rows indexed; once per outdated store), 3 (json_valid on chat titles, tested) and 11 (benchmark budget ×10, correctness asserts kept) are fixed. New follow-up: the document batches delete by `spec_id` for versions in the window but fill only the current version in the window, so when a spec's current version has a lower rowid than a later version (e.g. reverted to an older version) the later window deletes the doc after the earlier one filled it — the document is missing from the index until its next edit. Window specs by `project_specs.rowid` instead.
