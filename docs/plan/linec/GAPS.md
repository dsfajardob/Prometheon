# Line C gaps and rulings

Merge target for Line C tasks: `epic/EPC-026-line-c` (cut from dev f094c9d5). Only the user merges onward.

| Task | Gap | Ruling / owner |
|---|---|---|
| C1 | ~1,020 non-test lines against the 650 cap | Orchestrator grants [size-ok] (D-040), reviewer confirms no padding |
| C1 | docs/LANGUAGES.md status note still says the routes don't answer | C10 (or the doc pass at the end of Line C) updates it |
| C1 | After C1 merges, any change to packages/ui/src/i18n/en.ts must rerun `node scripts/export-english-catalog.mjs` | Every later Line C and theme task brief says so; C6 must regenerate en.json when it merges after C1 |
| C6 | es.ts edited (new keys), conflicts with C2's removal of es.ts | C2 removes es.ts after C6 merges and moves the keys into the Spanish pack |
| C6 | invocation picker empty (no route lists a project's past runs); definition_setting picker lists only agent prompt/model/effort; data_file placeholders like {run_id} unfilled; a missing data file shows the error, not the empty state | C7 (runs, proposals) owns the run list route and placeholders; picker breadth to C7; empty-state follow-up in C7 |
