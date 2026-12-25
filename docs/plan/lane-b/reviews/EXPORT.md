# EXPORT review (Line A, Fable, 2026-12-24) — BLOCK until a fix round

Reviewed on the trial merge `merge/lane-b-into-dev` (dev + lane-b `10479acf`). RESULTS and PREVIEW are reviewed separately; this blocks EXPORT only.

Rulings confirmed: POST is right (GET answers 405; the handler only spawns git and reads the store read-only). No new crate; the stored-zip layout and CRC32 are correct. Env values are never stored or logged.

## Blocking (fix before EXPORT merges into dev)
1. `session_export.rs:240-248` with `:378-395`: redaction is gated on mime. Chat attachments outside the 9 allow-listed mimes are stored as `application/octet-stream` (`chat_routes.rs:207`, `artifact_rules.rs:19-29`), so an attached `.env`, `.yaml`, `.log` or source file is zipped verbatim, with no key masking or home/env removal; a text mime with one invalid UTF-8 byte takes the same path. Breaks HC2. Fix: redact whenever the bytes decode as UTF-8 (lossy otherwise), whatever the mime.
2. `export_bundle.rs:92-109`, `:132-134` (called at `session_export.rs:303-308`): "session created the repo" is inferred from root commit time >= session creation, then `git bundle create --all`, which ships `refs/stash`, tags, every user branch and HEAD. A folder git-initialised after the session started (`git_init_routes.rs:97` commits the user's existing files as the root), or a repo the user keeps working in, is exported whole; with no folder bindings every linked folder is a candidate. Fix: bundle only the session's refs in this mode too, or require a recorded creation fact.
3. `export_bundle.rs:179-196`: the cut is `--not` the current local branch tips only. After the user amends, rebases or deletes the base branch, their old commits are bundled as session commits; remote-tracking refs, tags and the fork point are not excluded. Fix: add `--remotes --tags` now; a recorded fork point can follow.

## Follow-ups (not blocking)
4. `session_export.rs:341-344`, `:139`, `SummaryView.tsx:356`: bundle bytes are not scanned, yet the manifest and banner say keys and home folders are removed. Scan the bundled range with the secret patterns, or say bundles are not redacted.
5. `session_export.rs:372-376` with `sanitize.rs:46-55`: every daemon env value of 6+ chars is replaced as a substring (`/bin/zsh`, `en_US.UTF-8`, `xterm-256color`, `production`), mangling shebangs, prose and JSON. Limit needles to declared `env_names` plus key-named variables.
6. `session_export.rs:465-467`, `:502`: sizes/offsets clamp to u32::MAX and the entry count saturates at 65,535 silently (corrupt zip). Events (500k, no byte cap) and bundles (no cap, read into RAM) are uncapped. Fail or omit with a reason.
7. `session_export.rs:307-317`: the bundle temp file goes to the OS temp dir, not under `.prometheon/` via WorkspacePaths, is left behind if the request is dropped, and `git bundle create` has no timeout.
8. `flow_configs.rs:1897-1909`: a file whose `flow_id` already exists still overwrites that flow instead of becoming "Name 2"; `FlowImportModal.tsx:321-322` infers a rename from any name difference. Low.

Checked clean: the rename cannot collide (trimmed, case-insensitive, under the definition write lock); no zip import; entry names go through `safe_name`; git arguments are validated refs after fixed flags; no unwrap/expect/wildcard arms; UI in canvas and domain only with DESIGN tokens; tests use git and no CLI.

## Fix round (Line A, `fix/lane-b-review` 614de7ce) — Fable check: MERGE
All five blocking findings (B4-merge #1-2, EXPORT #1-3) are fixed on every reachable path, each with a test that fails without the fix. Binaries holding something to remove are left out with a reason (fail closed), judged right. New follow-ups for Line B:
- **High:** UTF-16 text (with or without a BOM) is zipped verbatim with `redacted: false` (`session_export.rs:292-306`; PowerShell 5.1 `>` writes such files): decode UTF-16 (BOM or NUL-interleaved) as text, or skip it with a reason.
- `export_bundle.rs:168-171`: the manifest lists the refs passed in, not the `list-heads` readback (a card branch merged into `main` is dropped by git but still listed).
- `export_bundle.rs:173`: once the session branch is pushed or tagged, `--not --remotes --tags` excludes its own commits and the bundle is omitted with the misleading reason "The session's branches hold no commit of their own."
- `preview_routes.rs:95`: unreadable settings refuse static previews too (no environment applies); the 422 path is untested.
- `session_export.rs:300-304`: lossy decode + redaction scan over every binary artifact (≤256 MB) runs inline in the async handler: move it to `spawn_blocking`.
- The binary-skip branch (`session_export.rs:308`) is untested.
