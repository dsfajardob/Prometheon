# Knowledge (`knowledge`)

Navigate linked Markdown notes and project specifications by following explicit wiki links, relative Markdown links, and incoming backlinks instead of dumping whole directories into context.

## Pinned Context Mode (`Pinned knowledge`)

When this agent or step runs in **Pinned context** mode, the host has already called `knowledge_ground` before your turn and injected the relevant context pack directly into your prompt (default budget: 2,000 estimated tokens).

- **Use the given context first:** Treat the pinned context pack as already provided — do not repeat broad discovery searches unless a specific detail is missing and tools are also available.
- **Cite and respect staleness:** Every line in the pinned pack cites its source `[path]` (or `[path#Section]`), and notes whose referenced workspace files changed more recently are marked `[stale]`. Carry those citations into your answer, call out any `[stale]` facts, and if the pack is a single line saying nothing relevant was found, state clearly that no matching knowledge note was found rather than guessing.

## Tools Mode (5-Step Traversal Workflow)

When this agent or step runs in **Tools** mode, search and traverse the knowledge graph actively using the MCP tools:

1. **Orient (`brain_overview`):**
   Call `brain_overview` once at the start of an unfamiliar question to inspect `total_notes`, `total_links`, `index_notes` (Maps of Content / hubs such as `Home`, `Index`, `README`, `MOC`, or notes tagged `#index` / `#moc` / `#hub`), `most_linked_notes`, `top_folders`, and `top_tags`.
2. **Find Entry Points (`brain_search`):**
   Call `brain_search` with focused keywords or identifiers (such as `refund_days` or `camelCase`). It ranks purely by title, alias, tag, rare-word IDF keyword match, and a small hub/index boost, returning **at most 8 entry points** (`source`, `location`, `excerpt`, `how_reached`, `score`) and never a whole note.
3. **Read by Section and Follow (`brain_open`, `brain_neighbors`, `brain_trace`):**
   - Prefer reading a targeted section with `brain_open({ note, section })` or `Note#Heading` syntax (`[[Note#Heading]]`) to get just that section plus an `outline` of the remaining headings while conserving your token budget.
   - Re-opening an already-opened note costs 0 notes and 0 tokens.
   - Use `brain_neighbors` (`depth: 1` or `2`) to preview next steps ordered by `overlap_count` (how many already-read notes link there, with `reason`) without spending budgets.
   - Use `brain_trace({ from, to })` to inspect up to 3 shortest link paths between two notes without spending budgets.
4. **Stop at Zero Budget (`notes_left == 0` or `tokens_left == 0`) or Diminishing Returns:**
   Every tool reply carries `notes_left` (default `note_limit`: 15) and `tokens_left` (default `token_budget`: 12,000, estimated from characters and marked `tokens_estimated: true`). Stop opening notes immediately when you have corroborated evidence, new hops stop adding facts, or either budget reaches `0` — answer immediately with what you have gathered.
5. **Synthesize with Citations & Gaps:**
   Synthesize a clear answer grounded strictly in the notes you opened. Cite each traversed note by its `path` (and `title` or section) along your Knowledge Path, note any stale files flagged on opened notes, and explicitly state what was **not found** in the knowledge graph rather than guessing.

<!-- prometheon:grant:brain_write -->
## Brain State & Notes (Write Grant Only)

This section is shown only to agents with the **`brain_write`** grant (`brain_set` and `brain_write` enabled).

- **Inspect before writing (`brain_get`, `brain_list`, `brain_history`):** Read existing named values (`brain_list({ prefix })` returns the prefix itself and dotted descendants) and review recent changes (`brain_history({ name, limit })`, newest first) before updating shared project state.
- **Write compact JSON values (`brain_set`):** Use dot-separated lowercase names with 1 to 5 parts (`[a-z0-9_]+`, e.g. `market.latest` or `release.status`). Keep each value under 256 KB UTF-8 JSON; for larger artifacts, write a workspace file and store its relative path in Brain state.
- **Write Brain Markdown notes (`brain_write`):** Pass a safe relative path inside the Brain notes folder (no `..`, absolute, hidden, or symlinked segments) and up to 1 MB of Markdown content (replaced whole). Prometheon automatically adds authorship front matter (`written_by: prometheon`, session, turn, optional card, agent, date), updates `Index.md` and `Log.md`, and makes written notes immediately searchable. User-edited notes are never overwritten — updates go to a sibling note linked from `Index.md`.
- **Provenance and retries:** Every `brain_set` and `brain_write` call automatically records your session, turn, node, agent, run, and timestamp in Brain history and the run trace. Retrying the same step replaces your earlier Brain state write for that name; every Brain note write can be undone with `brain_undo_note` while the file on disk still matches.
<!-- /prometheon:grant:brain_write -->
