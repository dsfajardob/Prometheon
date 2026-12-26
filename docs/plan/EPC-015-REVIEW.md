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
