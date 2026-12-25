# SUMMARY review before the dev merge (Line A, Fable, 2026-12-25) — BLOCK on two findings

Reviewed lane-b `485da40b..1f4aed38` by reading. `ROUTES` = `crates/flow-daemon/src/session_summary_routes.rs`.

## Blocking (Line A fixes on `fix/lane-b-summary`)
1. `ROUTES:371-377` (also 239-246, 470): `image_mime` accepts `image/svg+xml`, and `.svg` outputs are Image artifacts, so an SVG's text is base64-embedded in the shareable report with no redaction (a home path, env value or key ships). The export redacts SVG as text (`session_export.rs:241,378`).
2. `ROUTES:183-209`: "What changed" uses the newest `code_diff` artifact per card, but the daemon stores as `code_diff` only the patch of a cut run whose folder is then reset (`invocation_runner.rs:1678-1712`, `recovery.rs:75-76`) and captured source/JSON files. A normal session lists no changes; a session with a cut run shows discarded edits. **Ruling (Line A):** drop the `code_diff`-derived "What changed" from the summary and the report now; the per-card change comes from the change sets of EPC-006 CHANGES once they reach dev (follow-up for Line B then).

## Follow-ups (Line B)
3. `ROUTES:226-246`: `gather` reads and redacts every document artifact and every screenshot blob for the GET, which uses neither; `artifact_bytes` (130-138) is uncapped; the per-card loop (162-170) re-searches workspaces and re-reads the session per card.
4. `SummaryView.tsx:248-260`: re-fetch on every `updated_at_utc_ms` change, no throttle (use TIMELINE's hook pattern).
5. `ROUTES:226-246, 380-477`: no size cap on the report (export caps at 256 MB); every POST keeps a new `report-<ms>.html`, never pruned.
6. `ROUTES:164-169`: errors from `card_advice`/`card_reviews` are dropped silently.
7. `ROUTES:119-123`: `diff_stats` skips hunk lines starting `+++`/`---` (an added `++i;`).
8. `ROUTES:305-312`: the preview gives 0 B for Timeline and Replay; other sizes are before escaping/base64.
9. `ROUTES:219-223`: redaction over the typed report can hit wire names (an env value equal to `Running` makes the GET a 500).
10. `SummaryView.tsx:416` Copy/Save fall back to unsanitized local Markdown when the GET failed; `ShareableReportModal.tsx:42,58` a failed preview's error stays after reopening; `:59` names `report-<session>.html` while the file is `report-<ms>.html`.
- Also raster EXIF/tEXt metadata is embedded untouched (as in the export); and the UTF-16 gap Line B already listed.

Passed: the GET is read-only (no git, no process, in the GET audit); the report path comes from `WorkspacePaths::session_reports_dir` with a clock-made name; every other text is redacted then escaped under a `default-src 'none'` CSP; no unwrap/expect/wildcard or `match Some` dodge; no domain import in nodes/ui/inspectors; tokens clean; no real CLI in tests.

## Fix round (Line A, `fix/lane-b-summary` ee8986bd) — Fable check: MERGE
Both blockers fixed: SVG bytes are redacted in `gather` before they enter the image list (the only source of the embed and the preview size); parameterised or uppercase SVG mimes are redacted then refused, an empty mime is never embedded; the `http://www.w3.org/` namespace allow-list pins the host. The code_diff "What changed" is gone from the GET, the report, the preview and the UI with no empty heading; `changes` stays (always empty) and `ShareableReportPart::Diffs` still deserializes. New follow-ups for Line B:
- (unreachable today) text stored under a non-SVG `image/*` mime is embedded raw (`ROUTES:403`); apply the export's content rule (redact anything that reads as UTF-8, `session_export.rs:292-307`).
- (older, real) the only production writer of Image rows is `save_artifact` with mime `text/plain`, which `image_mime` refuses: a real session's report embeds no picture, leaves an empty "What it looks like" heading (`ROUTES:402-403`), and the preview still counts those pictures (`ROUTES:248-249`). Sniff the picture's type from its bytes.
- `clean` (`ROUTES:88-92`) misses `HTTP://` and `//host` forms.
- Tests: the "What changed" assertion cannot fail (the heading is "Changes"); no test posts `exclude: ["diffs"]` any more.
