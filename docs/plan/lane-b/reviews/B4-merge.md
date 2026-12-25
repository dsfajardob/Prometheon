# RESULTS + PREVIEW review before the dev merge (Line A, Fable, 2026-12-24) — BLOCK narrowly

Reviewed on the trial merge `merge/lane-b-into-dev` (dev + lane-b `10479acf`), by reading. Two findings break guarantees dev already enforces (EPC-018 environment filter and masking); once fixed: MERGE WITH FOLLOW-UPS.

## Blocking
1. `preview_manager.rs:245-254`: the preview command is spawned with the daemon's whole environment (no `env_clear`, no `workspace_process_env`), so dev's `EnvScope::Preview` filter and the project's `environment.preview` rules are never applied; agent-written code gets the secret variables agents and checks are denied. (The 2026-12-24 sync fixed this for the check command only.)
2. `test_results_db.rs:260,271,322,333-336`: check-command output is stored unmasked (the 64 KB preview in `test_runs`, test names and messages in `test_results`, the full log in the CAS) and served by the GETs; dev masks every other stored run text with `mask_secrets`.

## Follow-ups (not blocking)
3. `preview_manager.rs:225-232,391`, `preview_policy.rs:98-101`: static mode hands the target to `open`/`xdg-open`/`rundll32` with no accept gate, warning or file-type limit (a `.command`/`.app`/`.bat`, or an `index.html` symlinked to one, runs agent code on "Start preview").
4. `preview_manager.rs:299`: the browser opens right after spawn with no wait for the port; `Starting` is never set.
5. `preview_manager.rs:318`: `last_active_utc_ms` moves only on "Open", so a preview in use is killed 30 minutes after the last Open.
6. `lib.rs:298`: a preview is not stopped when its card worktree, session or folder is removed, and is not in the EPC-018 process registry (a daemon crash leaves it running).
7. `preview_routes.rs:86`: a card whose worktree is gone silently previews the user's own folder.
8. `PreviewControlsPanel.tsx:164-165`: `uploadAttachment` is never passed; a pasted screenshot gets a made-up `/api/assets/<sha256>` link. Hide the paste affordance until MEDIA lands.
9. `test_results_db.rs:43-48,344-427`: the session list is unbounded and loads every run's entries plus up to 512 KiB CAS per unparsed run; Board/Turn/Summary refetch it on every `updated_at_utc_ms` change.
10. `preview_manager.rs:100-103`: `spawn_open` never waits on the opener child (one zombie per open).

Checked clean: migrations 47/48 above dev's 46 and idempotent; GETs read-only and registered; WorkspacePaths only; own process group/Job with teardown; Origin layer covers the routes; JUnit and static paths guarded; no CLI-option injection; additive contracts; inspectors don't import domain; DESIGN tokens; fake CLIs only. The six follow-ups in RESULTS.md and PREVIEW.md stay open.
