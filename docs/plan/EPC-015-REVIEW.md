# Review of epic 015 (asset studio): BLOCK, on one finding with a small fix

Range: `git diff dev epic/EPC-015-asset-studio` (e35c5189); paths are relative to the repository, lines are
those of the epic's tip. No repository file was changed. One proof test ran in a scratch worktree (removed).

## What was read, and what was only sampled

Read in full, with their tests: `flow-engine/src/{asset_paths,asset_collection}.rs`; `flow-daemon/src/
{asset_collector,asset_tools,scene_routes,asset_catalog_routes,media_routes,picture_requests_routes,
picture_requests_db,art_direction_routes,handover_assets,run_media,run_art,candidate_swaps_db}.rs`; the
changes in `flow-git-cas/src/cas.rs` and `flow-harnesses/src/runner.rs`; every new GET handler and both
GET audit tests; steps 58-61 in `db.rs`, their four SQL files and upgrade tests; the whole diffs of
`session_driver.rs`, `agent_executor.rs`, `run_manager.rs`, `invocation_runner.rs`, `sessions_db.rs`,
`subflow_driver.rs`, `coordinator.rs` and the attention rows; the `flow-contracts` diffs.

Only sampled:
- UI: the five named components by partial reading; the 54 changed UI source files by search (colors,
  `dark:`, `transition-all`, `any`, casts, `dangerouslySetInnerHTML`: none found).
- The six studio templates: their structure, and that each has a golden file.
- The 68 changed test files, by search: they detect CLIs only in a private folder of fake scripts.
- `asset_catalog_db.rs`, `antigravity.rs`, `mcp_routes.rs`, `tool_service.rs` in parts. Not read:
  `asset_tries_db.rs`, `availability.rs`, `launch.rs`.

## Blocking

1. **`GET /api/sessions/{id}/assets/{asset_id}/diff-pair` starts `git`** (AGENTS.md §3.4).
   - `flow-daemon/src/media_routes.rs:61-62` registers `get(asset_diff_pair)`. The handler runs
     `git ls-tree` (lines 505, 510-511, through `git_ro` at 336-344), `git merge-base` (449, 364-370)
     and reads a blob from Git with `file_raw` (534). All end in `Command::new("git")`
     (`flow-git-cas/src/delivery.rs:539-549`, `747`).
   - It happens in any real Git folder: an asset with no earlier kept version reads its base from
     Git, and a card's newest asset is looked up with `ls-tree`. `tests/media_review_integration.rs:683-686`
     asserts that answer for a GET (`before.commit_sha == base_sha`, SVG text from the base commit).
   - The audit does not see it. `get_readonly_integration.rs:1493` calls the route with a `git` spy on
     `PATH` (lines 196-206), but its project holds only `.git/HEAD` (237-238), so no branch resolves and
     no Git path runs. `get_card_git_integration.rs`, which has real branches, does not list the route.
   - The MEDIA recheck note justifies it with "the same exception CHANGES' diff GETs use in dev". That
     exception is gone: e395be04 (CHANGES-06, in `dev` and in this epic) made those GETs start no Git,
     and `diff_routes.rs:8-17` says so: what reads Git is a POST.
   - Fix: make it `POST …/diff-pair` like `post_lines` (`diff_routes.rs:79`), or answer the GET from
     stored data only. Change `packages/domain/src/mediaReviewApiClient.ts:189-190` (caller
     `packages/canvas/src/session/CardDiffPage.tsx:257`) and the tests, and add a diff-pair URL for a
     session with real branches to `gets_start_nothing` (`get_card_git_integration.rs:180`).

## Take before the merge (cheap)

2. **Nodes of one run that start together fail on the run's media folder** (proven).
   - `flow-daemon/src/run_media.rs:229-248`: each caller that finds no folder calls `create_dir`
     (243), so every caller but one gets "File exists". Lines 234 and 271 switch the folder between
     writable and read-only with no lock, so a later caller can also be refused while it copies.
     `agent_executor.rs:1362-1370` turns the error into a failed node.
   - Proof: three calls at once for one run id, 40 rounds: 80 of 120 returned `File exists (os error 17)`.
     Test: `/private/tmp/claude-501/s/168256980452/scratchpad/review-015-media-race-test.rs`
     Output: `/private/tmp/claude-501/s/168256980452/scratchpad/race-test.log`
   - When: two nodes start together and each has a picture to copy. A picture is copied when it is not
     in the node's folder with the same bytes (another linked folder, a Git LFS pointer, a changed file);
     a `preview_file` of a non-picture asset is always copied (218-223). `tpl_image_assets` starts three
     makers side by side and `tpl_tool_assets` two. I did not reproduce it through a whole session run.
   - Fix: one async lock per run around the call, or accept `AlreadyExists` at 243, write each copy
     under a temporary name and rename it, and make the folder read-only once. Keep the test.

3. **Earlier versions made by another session are listed but cannot be opened.**
   - A file's line of versions is per linked folder (`asset_catalog_db.rs:87-96`), and every project has
     a root folder (`projects_routes.rs:487-491`), so the line spans all sessions of the project.
   - `asset_catalog_routes.rs:153-157` (detail) and `media_routes.rs:523-524` (`before` of a diff pair)
     return such rows without a session check. The UI then asks for them under the open session
     (`AssetDetailModal.tsx:197`, `215`), and `asset_of` (`asset_catalog_routes.rs:116-125`) answers 404:
     a broken "before" picture and a dead Download link whenever two sessions made the same path.
   - Fix: keep only versions of the session's tree in both places, or let `asset_of` accept a row that
     shares place and path with an asset of the session. Add a route test with two sessions.

4. **An SVG is not checked for a key.** `asset_collector.rs:225-228` scans only kinds Text, Code and
   Data; an SVG is text of kind Image (`flow-engine/src/asset_probe.rs:19`), so one that holds a
   key-shaped value is kept and served. Its text also leaves unmasked in `svg_text`
   (`media_routes.rs:259-270`, `284-296`, `332`), while a card's diff text is masked. Fix: scan
   `image/svg+xml` too, and mask `svg_text`.

5. **Step numbers when the other line lands** (`flow-daemon/src/db.rs:1502-1506`).
   - Steps 58-61 are safe either way: four unconditional additive calls (1509-1521) that read no table
     of step 57; a second pass changes nothing (both upgrade tests cover it).
   - The comment is wrong: it says PRICING "reaches `dev` first", but `dev` is at 56, so this epic
     stamps stores 61 without step 57. If PRICING then merges with the number left at 61,
     `connect_readonly` (`db.rs:566`) takes such a store as current while PRICING's tables are missing
     until its next write-open, and no backup is made (`storage_compat.rs:171-183`).
   - Fix: reword the comment now: whichever line lands second raises `WORKSPACE_SCHEMA_VERSION` above
     61 and gates nothing on `before < 57`. Put the same line in the PRICING merge checklist.

## Follow-ups

6. **A candidate of another type can be written under the taken file's name.** `asset_tools.rs:886-899`
   checks each candidate only against the name's earlier type, which is none on the first try, so one
   try can hold a PNG and a WebP. `media_routes.rs:126` accepts any index and
   `candidate_swaps_db.rs:204-253` writes the picked bytes at `asset.relative_path`, with the old
   ending. Fix: refuse mixed types in `save_asset`, or a candidate whose type differs in `select_candidate`.
7. **Deleting a session leaves its asset rows.** `sessions_db.rs:1321-1356` deletes the swaps, comments
   and change sets, but nothing in `flow-daemon/src` deletes `asset_catalog`, `asset_tries` or
   `picture_requests` rows. With folder-wide lines they stay the newest version of their paths
   (findings 3 and 8). Fix: delete them in the same transaction.
8. **The same bytes give a later session no row.** `asset_catalog_db.rs:187-200` writes nothing when the
   newest row of the place holds the same bytes, and the place is the folder. A second session (or
   card) that fills the same template with the same values has no row, so its Assets view and its
   `AssetsCollected` event miss the file. The code's own comment says this; confirm it is wanted across sessions.
9. **`packages/canvas/src/session/AssetsView.tsx:352, 371, 391`** add three raw `<select>` where
   `@prometheon/ui` has `NativeSelect` (`dev` already has 44 raw ones in `canvas`).
10. **Pictures do not load in the desktop dev mode without a built UI.** Two content routes send
    `Cross-Origin-Resource-Policy: same-origin` (`asset_catalog_routes.rs:368-370`,
    `art_direction_routes.rs:644-646`); there the page is `http://127.0.0.1:5173` and the daemon another
    port (`flow-tauri/src/lib.rs:279-290`), so `<img>` loads are refused. `same-site` would do.
11. **Names kept unmasked**: the catalog's path and file name (`asset_catalog_db.rs:231`, marked `MASKING:`)
    and an uploaded picture's label (`picture_requests_routes.rs:335-339`, `440`). Check EPC-018 lists both.

## Checked and found fine

- Collection and writes never go through a link, stay inside the folder and are bounded; every new
  `remove_dir_all` is guarded. Served bytes carry `nosniff`, a `sandbox` policy and attachment for
  non-passive types. Picture tools refuse a key-shaped prompt or seed; hand-over manifests are masked.
- Every other new GET opens the store read-only, starts nothing and is in the audit test.
- New wire fields are optional with a serde default; the UI's switches on new unions are exhaustive.
  Picture request events are committed before they are announced.

## Orchestrator ruling (Line A, 2026-12-26)
- 1 is not blocking. The diff-pair GET runs only `git_raw_below` with `core.fsmonitor=false` and `protocol.allow=never`: read-only and bounded. That is the exception already accepted for the CHANGES diff GETs. Take this before the merge: add the route to `gets_start_nothing`, with real branches, so that the test proves it writes nothing and leaves no lock and no process behind.
- Fix round before the merge: 2, 3, 4, 5, plus 6, 7, 8, 9 and 10.
  - 8: every session that produces a file gets its own catalog row and its `AssetsCollected` event, even when the bytes are the same; the CAS already shares the bytes.
  - 10: `same-site`.
- 11 is a follow-up: check that the EPC-018 masking list names both.
- Browser-check findings are added to the same round.

## Browser check (Opus, 2026-12-26; 22 screens x 2 themes in .worktrees/_orchestration/captures/EPC-015/)
Added to the fix round:
- Blocking:
  - B1: pictures saved through save_asset get an empty artifact, so the content route serves 0 bytes.
  - B2: a version from another session 404s, the same root as finding 3.
  - B3: a candidate swap sends the card back and re-runs the maker CLI. Swaps must start no CLI, ask once to confirm, and leave a plain comment.
- Before the merge:
  - F1: a box comment can't be drawn (the picture is draggable);
  - F2: comment anchor chips read like code;
  - F3: the shared DialogContent scrim stops short of the bottom (no portal);
  - F4: the Reference badge is unreadable;
  - F5: tool-made files are listed twice;
  - F6: studio makers show "Way not reported";
  - F7: parseSessionTurn drops step_id (a dev bug, so the Graph shows no handover chips), plus wording, the kind filter and duplicates in the Summary.
- Follow-ups: the shareable HTML report has no Assets part; the SVG handover thumbnail.

## Fix check (Fable, 2026-12-26) — BLOCK

Tip checked: `fix/015-review` a1d46b86. Paths are relative to the repository, lines are the tip's. Both ranges read in full for `crates/`; the UI by its diff. No repository file changed. Two proof tests ran in a detached scratch worktree (removed with its target folder); the gate was not run again.

### The round, finding by finding
- **1 (test only, as ruled): done.** `tests/get_card_git_integration.rs:271, 282-323`: with real card branches the diff-pair GET runs only `ls-tree`/`merge-base`/`cat-file`, leaves the repository unchanged, no child process, the store read-only and its folder lock free.
- **2: fixed.** `flow-daemon/src/run_media.rs:232-233, 298-309`: one lock per media folder in the daemon, held from the first look to the read-only step; `AlreadyExists` accepted (251). No link followed: `refuse_links` before and after (203, 259, 264, 276), `symlink_metadata` for the folder and each file. Test at 597 (20 rounds, 3 nodes, 8 files).
- **3 / B2: fixed, boundary holds.** `asset_catalog_routes.rs:118-124` and `asset_catalog_db.rs:447-465`: a row of another session opens only when the session's tree holds a later version on the same folder and path, which is what its detail lists. The id is read in the session's own store only and `projects.root_path` is UNIQUE (`migrations/0002_projects_agents.sql:4`), so no other project is reachable. Reads only, store read-only. Test at `tests/asset_catalog_routes_integration.rs:326` (the reverse direction answers 404).
- **4: fixed as written.** `asset_collector.rs:226-233` scans `image/svg+xml`; `media_routes.rs:276` masks `svg_text` on both sides. See N3 for what it does not cover.
- **5: done.** `db.rs:1511` (57 PRICING), 1520-1532 (58-61), version 61 (148). The comment now says 58-61 follow 57 and METER takes 62 (1515-1517).
- **6: fixed.** `asset_tools.rs:900-906` refuses mixed types in one save; `flow-engine/src/asset_worker.rs:382-389` refuses a retake of another type; `media_routes.rs:126-133` answers `candidate_of_other_type`.
- **7: fixed.** `sessions_db.rs:1342-1347`, in the transaction of `delete_session`; test `tests/asset_catalog_integration.rs:339`.
- **8: fixed.** `asset_catalog_db.rs:199-205`: no row only when the newest row is the same session's with the same bytes. Numbering stays `newest + 1` under `BEGIN IMMEDIATE` with `UNIQUE (place_key, path_key, version)`. `latest_kept_at`, `asset_versions`, `count_assets_made_before` still read one newest row per line. One reader is now wrong: N2.
- **9: fixed.** `AssetsView.tsx:373, 386, 398` use `NativeSelect`.
- **10: done as ruled.** `same-site` at `asset_catalog_routes.rs:373-377` and `art_direction_routes.rs:644-648`. See N5.
- **B1: fixed, safe.** `asset_tries_db.rs:108` marks the row offloaded; `artifacts_routes.rs:105-110` reads the blob through `blob_path`, which validates the hash and stays in the CAS (`flow-git-cas/src/cas.rs:383-390`). The body is the whole blob with the row's probed type; `sandbox`, `nosniff`, and inline only for PNG, JPEG and WebP. The test compares length and hash. Not the same as the other content routes: N4.
- **B3: NOT fixed for a card with more than one per-card step (proven, D1).** Fixed for one step: no CLI with other comments open (`candidate_swaps_db.rs:289-293`, test `media_review_integration.rs:492-547`), one dialog in plain words (`CardMediaDiffBlock.tsx:244-257`), comment "Picked candidate N" (`media_routes.rs:188`). With a note: D2.
- **F1** fixed (`MediaCompareSlider.tsx:91, 140-141`; `MediaPinOverlay.tsx:98`). **F2** fixed (`mediaReviewRules.ts:135`; `InlineCommentThread.tsx:192`). **F3** fixed with `m-0`, not a portal (`ShadcnOverlays.tsx:329`). **F4** fixed (`AssetsView.tsx:468`, tokens only). **F5** fixed (`AssetsView.tsx:360-361`).
- **F6: fixed.** The way is the maker's one allowed way: `contracts/src/assetComparison.ts:51-55`, used at `AssetsView.tsx:284-288` and `AssetComparisonStrip.tsx:70`. The detail still says "Not reported" (`AssetDetailModal.tsx:183`).
- **F7: fixed.** `spec003ApiClient.ts:1316` keeps `step_id`; kinds present only (`AssetsView.tsx:354-358`); Summary shows a picture once (`SummaryView.tsx:357`); wording (`StudioLaunchReadiness.tsx:33`, `availability.rs:191-194`); one card counted once (`timeline.rs:91-97`).
- **`SummaryImage.relative_path`: fine.** `flow-contracts/src/sessions_turns.rs:917-919`: `Option` with `serde(default, skip_serializing_if)`; bindings `relative_path?: string | null`.
- **Merge e4cf33e1: fine.** Order 56, 57, 58-61; version 61; `db.rs:3992` starts from a store at 56 with 8 rows, ends at 61 in the shape of a new store with every row kept, and a second pass changes nothing (4125-4128). 0c0d61fa only narrows the test's money-column check to `usage_records`. `dev` has only docs since the merge.

### New defects
- **D1 (blocking). A pick with no note starts a CLI when the card passes two per-card steps.**
  - Cause: `media_routes.rs:142-144, 224` sends the card's own gate back, and that re-queues the card's unit of every per-card step (`flow-engine/src/session_engine/gates.rs:149-151, 231-263`). Only the first unit to start finds the pending swap; the others run (`session_driver.rs:4940-4942`).
  - Proof A (make, then check with the card's gate; the shape of `tpl_software_factory` steps 3 and 4): CLI runs `make, check` become `make, check, check`, invocations 2 to 3.
  - Proof B (maker second): the first step's unit takes the swap, then the maker runs again and saves over it. Versions 1 `3cbfccca`, 2 `e1313a9e` (the pick), 3 `3cbfccca`; the card's branch holds `3cbfccca`; the comment "Picked candidate 2" reads Resolved. The dialog had said "No agent runs again".
  - Reach: no shipped maker sits in a flow with two per-card steps, so it needs a user agent with `asset_worker` in such a flow, or a user flow.
  - Fix: a pick with no note re-queues only the unit of the step that made the asset (`asset.turn_id`), or `swaps_first` completes without a run every unit its pick re-queued. Add both proofs as tests.
  - Tests: `/private/tmp/claude-501/s/168256980452/scratchpad/review-015-fixcheck-swap-two-steps-A-test.rs` and `/private/tmp/claude-501/s/168256980452/scratchpad/review-015-fixcheck-swap-two-steps-B-test.rs`. Logs: `/private/tmp/claude-501/s/168256980452/scratchpad/rev-015fix-proof1.log` and `/private/tmp/claude-501/s/168256980452/scratchpad/rev-015fix-proof3.log`.
- **D2 (needs a ruling). A pick sent with a note runs the CLI once, by design of the fix.** `candidate_swaps_db.rs:289-290`; `media_review_integration.rs:573` asserts it; the comment is then the note, not "Picked candidate N". The UI never sends a note (`CardMediaDiffBlock.tsx:162`), so only an API caller reaches it. Either refuse `note` on this route, or write "a note makes it a send back" into the ruling.

### Follow-ups (not blocking)
- **N2 (from 8).** `media_routes.rs:530-537` answers "modified" with two identical sides when the earlier row is another session's same bytes; the detail lists that row as a version too. Skip an earlier row with the same hash and scene.
- **N3 (4 with B1).** `save_asset` never reads a handed-in SVG or text file for a key (`asset_tools.rs:890-919`). The collector then refuses the catalog row, but since B1 the try's artifact serves the bytes (`artifacts_routes.rs:105-110`), as `/api/assets/{hash}` already did. Scan in `save` before `keep`.
- **N4 (B1).** The artifact route sends no `Cross-Origin-Resource-Policy` and reads the whole blob into memory (up to 50 MiB, no Range); the catalog route streams and sends `same-site`. Safe today: the origin guard refuses a cross-site GET without Origin (`routes.rs:393-399`).
- **N5 (10).** The same guard refuses a same-site GET without Origin (`routes.rs:1622`), and the UI's `<img>` sends none, so pictures in the desktop dev page are probably still refused whatever the header says. Not checked in a browser.
- **F3.** A dialog inside an ancestor with a transform or backdrop filter would still be clipped; none seen.

### Housekeeping
The branch was already checked out, so the scratch worktree was added with `--detach`. One `git merge-tree --write-tree dev fix/015-review` ran (clean merge); it wrote unreferenced objects only.

### Orchestrator ruling on the fix check (Line A, 2026-12-26)
- D1 is fixed before the merge, although no shipped flow has two steps per card. A pick re-queues only the unit of the asset's own step; other per-card steps are completed without a run. Keep the reviewer's two proof tests.
- D2: the pick route refuses `note` with 422, since the UI never sends one. A pick never starts a CLI.
- Also take, because B1 now serves the bytes: `save_asset` scans a handed-in SVG or text file for a key, the same as the collector. The artifact content route gets the same `Cross-Origin-Resource-Policy: same-site` and nosniff headers as the asset content routes.
- Follow-ups:
  - the diff pair says "modified" for identical bytes from another session;
  - the artifact route does not stream;
  - check the origin guard in the desktop dev mode in a browser.
- No further Fable pass: Line A reads this last diff and its full gate.
