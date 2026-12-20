export const estimateTokens = (text) => Math.ceil(String(text ?? '').length / 4);

/** Split identifiers (camelCase, PascalCase, snake_case, kebab-case, acronyms) into lowercase tokens. */
export function tokenize(text) {
  return String(text ?? '')
    .replace(/([a-z0-9])([A-Z])/g, '$1 $2')
    .replace(/([A-Z]+)([A-Z][a-z])/g, '$1 $2')
    .toLowerCase()
    .split(/[^a-z0-9]+/)
    .filter((t) => t.length >= 2 || /^\d+$/.test(t));
}

export function tokenizeQuery(rawQuery) {
  const qLower = String(rawQuery ?? '').trim().toLowerCase();
  if (!qLower) return [];
  const uniq = [...new Set(tokenize(rawQuery))];
  return uniq.length ? uniq : [qLower];
}

export const slugifyHeading = (text) =>
  String(text ?? '').trim().toLowerCase().replace(/[^a-z0-9\s-]/g, '').replace(/\s+/g, '-').replace(/-+/g, '-').replace(/^-|-$/g, '');

export function extractSections(content) {
  const lines = String(content ?? '').replace(/\r\n/g, '\n').split('\n');
  let start = 0;
  if (lines[0]?.trim() === '---') {
    const endFm = lines.findIndex((l, i) => i > 0 && (l.trim() === '---' || l.trim() === '...'));
    if (endFm > 0) start = endFm + 1;
  }
  const headings = [];
  let inFence = false;
  for (let i = start; i < lines.length; i++) {
    if (/^(```|~~~)/.test(lines[i].trim())) { inFence = !inFence; continue; }
    if (inFence) continue;
    const m = lines[i].match(/^(#{1,6})\s+(.+?)\s*#*\s*$/);
    if (m) headings.push({ heading: m[2].trim(), level: m[1].length, slug: slugifyHeading(m[2]), line: i + 1, startLine: i, endLine: lines.length });
  }
  for (let i = 0; i < headings.length; i++) {
    const next = headings.findIndex((h, j) => j > i && h.level <= headings[i].level);
    if (next !== -1) headings[i].endLine = headings[next].startLine;
  }
  return { lines, headings };
}

const outlineOf = (headings) => headings.map(({ heading, level, slug, line }) => ({ heading, level, slug, line }));

export function readNoteSection(content, requestedSection) {
  const { lines, headings } = extractSections(content);
  const [req, reqSlug] = [String(requestedSection ?? '').trim().toLowerCase(), slugifyHeading(requestedSection)];
  const hit = headings.find((h) => h.heading.toLowerCase() === req) ??
    (reqSlug ? headings.find((h) => h.slug === reqSlug) : undefined) ??
    headings.find((h) => h.heading.toLowerCase().includes(req) || (reqSlug && h.slug.includes(reqSlug)));
  if (!hit) return { found: false, available_sections: outlineOf(headings) };
  const remaining = headings.filter((h) => h.startLine < hit.startLine || h.startLine >= hit.endLine);
  return { found: true, section: hit.heading, section_level: hit.level, section_line: hit.line, content: lines.slice(hit.startLine, hit.endLine).join('\n').trimEnd(), outline: outlineOf(remaining) };
}

export function buildExcerpt(note, terms) {
  const lines = String(note.body ?? '').split('\n').map((l) => l.trim()).filter((l) => l && !l.startsWith('#'));
  const hit = terms.length ? lines.find((l) => { const low = l.toLowerCase(); const toks = new Set(tokenize(l)); return terms.some((t) => toks.has(t) || low.includes(t)); }) : undefined;
  const text = (hit ?? lines[0] ?? note.title).replace(/\s+/g, ' ').trim();
  return text.length > 160 ? `${text.slice(0, 157)}...` : text;
}

const round2 = (n) => Math.round(n * 100) / 100;
const staleOf = (n) => (n.stale ? { stale: true, stale_since_utc_ms: n.stale_since_utc_ms, stale_files: n.stale_files } : {});

/** Pure corpus-IDF + title/alias/tag/identifier ranking with small hub/index boost, capped at 8. */
export function rankSearch(notes, rawQuery, limit = 8) {
  const [qLower, terms] = [String(rawQuery ?? '').trim().toLowerCase(), tokenizeQuery(rawQuery)];
  if (!terms.length || !notes.length) return [];

  const df = new Map();
  const prepared = notes.map((note) => {
    const titleTokens = new Set(tokenize(note.title));
    const aliasTokens = new Set((note.aliases ?? []).flatMap(tokenize));
    const idTokens = new Set(tokenize(note.id));
    const tagExact = new Set((note.tags ?? []).map((t) => t.toLowerCase()));
    const tagTokens = new Set((note.tags ?? []).flatMap(tokenize));
    const bodyTf = new Map();
    for (const tok of tokenize(note.body)) bodyTf.set(tok, (bodyTf.get(tok) ?? 0) + 1);
    for (const t of new Set([...titleTokens, ...aliasTokens, ...idTokens, ...tagExact, ...tagTokens, ...bodyTf.keys()])) df.set(t, (df.get(t) ?? 0) + 1);
    return { note, titleTokens, aliasTokens, idTokens, tagExact, tagTokens, bodyTf };
  });

  const idf = (t) => Math.log((notes.length + 1) / ((df.get(t) ?? 0) + 1)) + 1;
  const scored = [];
  for (const { note, titleTokens, aliasTokens, idTokens, tagExact, tagTokens, bodyTf } of prepared) {
    let titleScore = note.title.toLowerCase().includes(qLower) ? 20 : 0;
    let aliasScore = (note.aliases ?? []).some((a) => a.toLowerCase().includes(qLower)) ? 18 : 0;
    let tagScore = tagExact.has(qLower) ? 14 * idf(qLower) : 0;
    let bodyScore = terms.length > 1 && note.body.toLowerCase().includes(qLower) ? 8 : 0;
    let matchedTerms = 0;

    for (const t of terms) {
      const w = idf(t);
      let hit = false;
      if (titleTokens.has(t)) { titleScore += 14 * w; hit = true; }
      if (aliasTokens.has(t)) { aliasScore += 12 * w; hit = true; }
      else if (idTokens.has(t)) { aliasScore += 10 * w; hit = true; }
      if (tagExact.has(t)) { tagScore += 13 * w; hit = true; }
      else if (tagTokens.has(t)) { tagScore += 9 * w; hit = true; }
      const tf = bodyTf.get(t) ?? 0;
      if (tf > 0) { bodyScore += ((tf * 2.2) / (tf + 1.2)) * 6 * w; hit = true; }
      if (hit) matchedTerms += 1;
    }

    const base = titleScore + aliasScore + tagScore + bodyScore + (terms.length > 1 && matchedTerms === terms.length ? 6 : 0);
    if (base <= 0) continue;
    const hubBoost = Math.min(note.backlinks.length * 0.6 + note.outgoing_links.length * 0.3, 3);
    const reasons = [
      titleScore > 0 && 'title', aliasScore > 0 && 'alias', tagScore > 0 && 'tag', bodyScore > 0 && 'keyword',
      hubBoost >= 1.2 && 'hub', note.is_index && 'index',
    ].filter(Boolean);
    scored.push({ note, score: round2(base + hubBoost + (note.is_index ? 1.5 : 0)), reasons });
  }

  scored.sort((a, b) => b.score - a.score || a.note.path.localeCompare(b.note.path));
  return scored.slice(0, Math.min(limit, 8)).map(({ note, score, reasons }) => ({
    source: note.is_document ? 'document' : 'note', location: note.path, excerpt: buildExcerpt(note, terms), how_reached: `search:${reasons.join(',')}`,
    score, id: note.id, title: note.title, path: note.path, in_links: note.backlinks.length, out_links: note.outgoing_links.length, is_index: note.is_index, ...staleOf(note),
  }));
}

const round6 = (n) => Math.round(n * 1e6) / 1e6;
const hitKey = (hit) => String(hit?.location ?? hit?.path ?? hit?.id ?? '');

/** Pure Reciprocal Rank Fusion over graph+keyword hits and vector hits, with deterministic tie-break. */
export function fuseReciprocalRank(graphHits = [], vectorHits = [], k = 60, limit = 8) {
  const kVal = Number.isFinite(k) && k > 0 ? k : 60;
  const maxResults = Number.isInteger(limit) && limit >= 0 ? limit : 8;
  if (maxResults === 0) return [];

  const merged = new Map();
  const addList = (list, kind) => {
    const seen = new Set();
    let rank = 0;
    for (const hit of Array.isArray(list) ? list : []) {
      const key = hitKey(hit);
      if (!key || seen.has(key)) continue;
      seen.add(key);
      rank += 1;
      const entry = merged.get(key) ?? { key, rrf: 0, graph: null, vector: null };
      entry.rrf += 1 / (kVal + rank);
      entry[kind] = hit;
      merged.set(key, entry);
    }
  };

  addList(graphHits, 'graph');
  addList(vectorHits, 'vector');

  return [...merged.values()]
    .map((e) => ({ ...e, score: round6(e.rrf) }))
    .sort((a, b) => b.score - a.score || a.key.localeCompare(b.key))
    .slice(0, maxResults)
    .map(({ key, score, graph, vector }) => {
      const base = graph ?? vector;
      const howReached = graph && vector
        ? (graph.how_reached ? `${graph.how_reached}+vector` : 'search:graph+vector')
        : (base.how_reached ?? (graph ? 'search:graph' : 'search:vector'));
      const { content: _c, body: _b, ...rest } = base;
      return {
        ...rest,
        source: base.source ?? 'note',
        location: base.location ?? base.path ?? key,
        excerpt: base.excerpt ?? '',
        how_reached: howReached,
        score,
      };
    });
}

/** Order 1-hop and optional 2-hop neighbors by count of already-read notes linking to each candidate. */
export function rankNeighbors(notes, center, openedIds, depth = 1) {
  const byId = new Map(notes.map((n) => [n.id, n]));
  const summarize = (n, extra) => {
    const read = n.backlinks.map((b) => b.source_id).filter((id) => openedIds.has(id)).sort((a, b) => a.localeCompare(b));
    const { fallbackReason, ...rest } = extra;
    const reason = read.length ? `Linked from ${read.length} already-read note${read.length === 1 ? '' : 's'} (${read.join(', ')})` : fallbackReason;
    return { id: n.id, title: n.title, path: n.path, ...rest, overlap_count: read.length, reason, in_links: n.backlinks.length, out_links: n.outgoing_links.length, is_index: n.is_index, ...staleOf(n) };
  };

  const hop1Map = new Map(center.outgoing_links.filter((l) => byId.has(l.target_id)).map((l) => [l.target_id, 'outgoing']));
  for (const inc of center.backlinks) if (byId.has(inc.source_id)) hop1Map.set(inc.source_id, hop1Map.has(inc.source_id) ? 'bidirectional' : 'incoming');
  const dirReason = (d) => (d === 'outgoing' ? `Linked from ${center.id}` : d === 'bidirectional' ? `Mutually linked with ${center.id}` : `Links to ${center.id}`);
  const byRank = (a, b) => b.overlap_count - a.overlap_count || a.path.localeCompare(b.path);

  const hop_1 = [...hop1Map.entries()].map(([id, direction]) => summarize(byId.get(id), { direction, fallbackReason: dirReason(direction) })).sort(byRank);
  const hop_2 = [];
  if (depth === 2) {
    const seen = new Set([center.id, ...hop1Map.keys()]);
    for (const h1 of hop_1) {
      const n1 = byId.get(h1.id);
      const nextIds = [...new Set([...(n1?.outgoing_links ?? []).map((l) => l.target_id), ...(n1?.backlinks ?? []).map((l) => l.source_id)])]
        .filter((id2) => !seen.has(id2) && byId.has(id2)).sort((a, b) => byId.get(a).path.localeCompare(byId.get(b).path));
      for (const id2 of nextIds) { seen.add(id2); hop_2.push(summarize(byId.get(id2), { via_note_id: h1.id, fallbackReason: `2 hops from ${center.id} via ${h1.id}` })); }
    }
    hop_2.sort(byRank);
  }
  return { hop_1, hop_2 };
}

/** Deterministic BFS returning at most `maxPaths` (default 3) shortest undirected paths between two notes. */
export function findShortestPaths(notes, fromId, toId, maxPaths = 3) {
  const byId = new Map(notes.map((n) => [n.id, n]));
  if (!byId.has(fromId) || !byId.has(toId)) return [];
  if (fromId === toId) return [[fromId]];

  const adj = new Map(notes.map((n) => [
    n.id,
    [...new Set([...n.outgoing_links.map((l) => l.target_id), ...n.backlinks.map((b) => b.source_id)].filter((id) => byId.has(id)))]
      .sort((a, b) => byId.get(a).path.localeCompare(byId.get(b).path)),
  ]));

  const dist = new Map([[toId, 0]]);
  const queue = [toId];
  let [head, stopDist] = [0, Infinity];
  while (head < queue.length) {
    const curr = queue[head++];
    const d = dist.get(curr);
    if (d >= stopDist) continue;
    for (const prev of adj.get(curr) ?? []) {
      if (!dist.has(prev)) { dist.set(prev, d + 1); if (prev === fromId) stopDist = d + 1; else queue.push(prev); }
    }
  }
  if (!dist.has(fromId)) return [];

  const paths = [];
  const dfs = (curr, trail) => {
    if (paths.length >= maxPaths) return;
    if (curr === toId) { paths.push([...trail]); return; }
    for (const next of adj.get(curr) ?? []) {
      if (dist.get(next) === dist.get(curr) - 1) { trail.push(next); dfs(next, trail); trail.pop(); if (paths.length >= maxPaths) return; }
    }
  };
  dfs(fromId, [fromId]);
  return paths;
}
