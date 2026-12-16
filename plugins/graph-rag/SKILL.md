# Graph RAG Knowledge Navigator (`graph-rag`)

Navigate linked Markdown notes and project specifications by following explicit wiki links, relative Markdown links, and incoming backlinks instead of dumping whole directories into context.

## 5-Step Traversal Workflow

1. **Orient (`brain_overview`):**
   Call `brain_overview` once at the start of an unfamiliar question to inspect `total_notes`, `total_links`, `index_notes` (Maps of Content / hubs such as `Home`, `Index`, `README`, `MOC`, or notes tagged `#index` / `#moc` / `#hub`), `most_linked_notes`, `top_folders`, and `top_tags`.
2. **Find Entry Points (`brain_search`):**
   Call `brain_search` with focused keywords. It returns **at most 8 ranked entry points** (`id`, `title`, `path`, `excerpt`, `in_links`, `out_links`, `is_index`) and never dumps full note bodies. If the first query misses, try synonyms or domain terms seen in `top_tags` and `index_notes`.
3. **Read and Follow (`brain_open` + `brain_neighbors`):**
   - Prefer opening **index/hub notes** (`is_index: true` or high link degree) first when a topic spans multiple files.
   - Read each opened note's `outgoing_links` and `backlinks` surrounding-line context to decide which linked note holds the missing detail (answers often sit 1–3 hops away from the initial keyword hit).
   - Use `brain_neighbors` (`depth: 1` or `2`) to preview neighborhood structure without spending `notes_left`.
   - Avoid opening the same note twice; keep track of what you have already traversed.
4. **Stop (`notes_left == 0` or Diminishing Returns):**
   Watch `notes_left` on every `brain_open` response. Stop opening notes immediately when:
   - You have direct, corroborated evidence answering the user's question,
   - New hops no longer add relevant facts (diminishing returns), or
   - `notes_left === 0` (the per-run `note_limit` budget is exhausted).
5. **Synthesize with Citations & Gaps:**
   Synthesize a clear answer grounded strictly in the notes you opened. Cite each traversed note by its `path` (and `title`) along your Knowledge Path, and explicitly state what was **not found** in the knowledge graph rather than guessing.
