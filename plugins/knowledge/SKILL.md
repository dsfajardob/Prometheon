# Knowledge (`knowledge`)

Navigate linked Markdown notes and project specifications by following explicit wiki links, relative Markdown links, and incoming backlinks instead of dumping whole directories into context.

## 5-Step Traversal Workflow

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
