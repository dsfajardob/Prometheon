# Product decisions from the closing audit (docs/plan/EPIC-AUDITS-006-015.md)

All 17 asked one by one in the question dialog, as the user chose (2026-12-26). The number is the audit's summary row.

| # | Item | User's decision | Work |
|---|---|---|---|
| 4 | Talk lines from agents inside a flow step to the parent's agents | Build now | Line C task AUD-TALK (L), before main |
| 10 | One integration card per folder | Keep one per round | Ruling only: per-folder QA after 1.0 |
| 24 | Rerun after answers | Resume the CLI session where the CLI supports it (claude, codex); rerun elsewhere | Line C task AUD-RESUME (M) |
| 40 | Picture ceilings | A per-session cap only: a Settings value, default 50; over it the session pauses and asks | Line C task AUD-PICCAP (M) |
| 5 | Break rules on a card flow | Round cap, or every card Done or Blocked, whichever comes first | Line C task AUD-CARDLOOP (S) |
| 6 | Shareable report and the sessions inside | Include them, folded: a short section each, same redaction | Line C task AUD-REPORT (S) |
| 9 | Product screenshots during Integration | Ask in the Integration prompt only; no automatic capture | Line C, small-gaps batch (S) |
| 18 | "Documents from a folder" Knowledge template | Build it | Line C, small-gaps batch (S-M) |
| 16 | Brain state values as Round Dashboard pins | Build now | Line C task AUD-BRAINPIN (M) |
| 14 | Note writes on the turn page and the card Review tab | Both, with Undo per write | Line C task AUD-NOTES (S-M) |
| 20 | The person in chat | Initials circle by default; in Settings the person can generate an identicon (offline) or upload a picture | Line C task AUD-AVATAR (S-M) |
| 31 | Summary "Write it as text" | Keep plain text; no CLI run | Ruling only |
| 30 | Live graph extras | All three: node sparklines, moving chips on edges, stall counters (calm: motion only while Running, respects reduced motion) | Line C task AUD-LIVEGRAPH (M) |
| 34 | CLI version-change line in the Summary | Build it | Line C task AUD-CLIVER (M) |
| 35 | Worker performance cards on the Watch wall | Build them | Line C task AUD-WORKERCARDS (M) |
| 36 | Model and Sprite makers' tool names | A known-tools data file maps tools to what they provide | Line C task AUD-KNOWNTOOLS (M) |
| 39 | Game studio template | Fix both: a failed build stops the round; Launch receives the approved art | Line C, small-gaps batch (S) |
| 44 | Studio smoke run on real CLIs | No paid runs | Ruling only |

Also from the user: the 8 risky follow-ups are fixed now (fix/audit-risky, already running). **Line C** (user, 2026-12-26): every build task above and the ~25 small gaps that need no decision form Line C. It starts only after Line A and Line B are finished; until then Lines A and B have priority.

**Added to Line C's small gaps after the audit (2026-12-27):**
- Antigravity's tool `step_update` yields no ToolCall, ToolResult or Unknown event. QUALITY-01 found it and pins it as an ignored KNOWN test.
- From RETENTION-06, if epic 018's fix round doesn't take them: undelivered-branch choices on soft delete, "Show archived" on the projects and sessions lists, and the session rename refusal.
- From Line B's follow-up review (`docs/plan/lane-b/reviews/LANEB-FOLLOWUPS.md`): USAGE 13 reaches a screen; USAGE 12 runs to the end, not the last edit; the rest of METER N6; USAGE 6 for `agy`.
- From the INSTALL fix round: T9's "unless a flow needs it" (needs a flow-to-harness helper); FU2 (cache headers, 404 for missing assets), FU4 (archives with a top folder), FU5 (::1 opener; open the running instance), FU6, FU7, FU8, FU10. **Compile and run the Windows uninstall/update code on a Windows machine or a CI Windows runner**: it has never been compiled (libsqlite3-sys can't cross-compile here).
- From the QUALITY fix check: delivery leaves `flow checkpoint refs/flows/...` commits on the user's branch; give delivered commits a message that says what the run did.
- From INSTALL-05: Rust comments and tests still say port 5173 (flow-daemon main.rs:54, routes.rs:1471/1473/1529, art_direction_routes.rs:644, asset_catalog_routes.rs:373, tests/daemon_integration.rs:2357; flow-tauri lib.rs:808/816/818); move them to 5421.
- From INSTALL-05: run ci-install on real Windows/Linux runners; fix runas error 87 and the PowerShell 5.1 stderr at install.ps1:59.
- From the LANGUAGE review: the 9 Line C notes in docs/plan/lane-b/reviews/LANGUAGE.md (including counted strings with no singular form).
