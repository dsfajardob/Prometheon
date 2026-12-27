# Product decisions from the closing audit (docs/plan/EPIC-AUDITS-006-015.md)

All 17 asked one by one in the question dialog, as the user chose (2026-12-26). The number is the audit's summary row.

| # | Item | User's decision | Work |
|---|---|---|---|
| 4 | Talk lines from agents inside a flow step to the parent's agents | Build now | Line A task AUD-TALK (L), before main |
| 10 | One integration card per folder | Keep one per round | Ruling only: per-folder QA after 1.0 |
| 24 | Rerun after answers | Resume the CLI session where the CLI supports it (claude, codex); rerun elsewhere | Line A task AUD-RESUME (M) |
| 40 | Picture ceilings | A per-session cap only: a Settings value, default 50; over it the session pauses and asks | Line A task AUD-PICCAP (M) |
| 5 | Break rules on a card flow | Round cap, or every card Done or Blocked, whichever comes first | Line A task AUD-CARDLOOP (S) |
| 6 | Shareable report and the sessions inside | Include them, folded: a short section each, same redaction | Line A task AUD-REPORT (S) |
| 9 | Product screenshots during Integration | Ask in the Integration prompt only; no automatic capture | Line A, small-gaps batch (S) |
| 18 | "Documents from a folder" Knowledge template | Build it | Line A, small-gaps batch (S-M) |
| 16 | Brain state values as Round Dashboard pins | Build now | Line A task AUD-BRAINPIN (M) |
| 14 | Note writes on the turn page and the card Review tab | Both, with Undo per write | Line A task AUD-NOTES (S-M) |
| 20 | The person in chat | Initials circle by default; in Settings the person can generate an identicon (offline) or upload a picture | Line A task AUD-AVATAR (S-M) |
| 31 | Summary "Write it as text" | Keep plain text; no CLI run | Ruling only |
| 30 | Live graph extras | All three: node sparklines, moving chips on edges, stall counters (calm: motion only while Running, respects reduced motion) | Line A task AUD-LIVEGRAPH (M) |
| 34 | CLI version-change line in the Summary | Build it | Line A task AUD-CLIVER (M) |
| 35 | Worker performance cards on the Watch wall | Build them | Line A task AUD-WORKERCARDS (M) |
| 36 | Model and Sprite makers' tool names | A known-tools data file maps tools to what they provide | Line A task AUD-KNOWNTOOLS (M) |
| 39 | Game studio template | Fix both: a failed build stops the round; Launch receives the approved art | Line A, small-gaps batch (S) |
| 44 | Studio smoke run on real CLIs | No paid runs | Ruling only |

Also from the user: the 8 risky follow-ups are fixed now (fix/audit-risky), and the ~25 small gaps that need no decision are closed before main.
