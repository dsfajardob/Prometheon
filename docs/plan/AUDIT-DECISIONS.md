# Product decisions from the closing audit (docs/plan/EPIC-AUDITS-006-015.md)

Asked one by one in the question dialog, as the user chose (2026-12-26). The number is the audit's summary row.

| # | Item | User's decision | Work |
|---|---|---|---|
| 4 | Talk lines from agents inside a flow step to the parent's agents | Build now | Line A task AUD-TALK (L), before main |
| 10 | One integration card per folder | Keep one per round | Ruling only: per-folder QA after 1.0 |
| 24 | Rerun after answers | Resume the CLI session where the CLI supports it (claude, codex); rerun elsewhere | Line A task AUD-RESUME (M) |
| 40 | Picture ceilings | A per-session cap only: a Settings value, default 50; over it the session pauses and asks | Line A task AUD-PICCAP (M) |
| 44 | Studio smoke run on real CLIs | No paid runs | Ruling only |

Also from the user: the 8 risky follow-ups are fixed now (fix/audit-risky), and the ~25 small gaps that need no decision are closed before main.
