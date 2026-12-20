import fs from 'node:fs';
import path from 'node:path';
import { parseMarkdownNote, parseSettings, resolveNote, scanWorkspaceFiles } from './graphCore.mjs';
import { INDEX_SCHEMA_VERSION, indexFilePath, loadIndex, refreshEntries, signatureOf, writeJsonAtomic } from './indexStore.mjs';
import { estimateTokens, extractSections, rankSearch, readNoteSection, slugifyHeading, tokenize, tokenizeQuery } from './ranking.mjs';

export const DEFAULT_GROUND_BUDGET_TOKENS = 2_000;
const SKIPPED_DIRS = new Set(['.git', 'node_modules', 'target', '.worktrees', '.prometheon']);
const cmpStr = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
const round2 = (n) => Math.round(n * 100) / 100;
const isInsideRoot = (candidate, root) => candidate === root || candidate.startsWith(root + path.sep);
const sanitizeRunId = (raw) => String(raw || 'default').trim().replace(/[^A-Za-z0-9._-]/g, '_').replace(/^\.+/, '').slice(0, 120) || 'default';
const unavailable = (message) => Object.assign(new Error(message), { unavailable: true });

function statPointers(workspaceRootReal, entries) {
  const [found, seen, byNote] = [new Map(), new Map(), new Map()];
  const stat = (rel) => {
    if (!seen.has(rel)) {
      let hit = null;
      try {
        if (!rel.startsWith('..') && !path.posix.isAbsolute(rel) && !SKIPPED_DIRS.has(rel.split('/')[0]) && !/\.(md|markdown|txt)$/i.test(rel) && !entries[rel]) {
          const real = fs.realpathSync(path.join(workspaceRootReal, rel));
          const st = fs.statSync(real);
          if (isInsideRoot(real, workspaceRootReal) && st.isFile()) hit = { path: rel, size: st.size, mtimeMs: Math.trunc(st.mtimeMs) };
        }
      } catch { /* missing or unreadable: not a pointer */ }
      seen.set(rel, hit);
    }
    return seen.get(rel);
  };
  for (const [rel, e] of Object.entries(entries)) {
    const folder = path.posix.dirname(rel);
    for (const m of e.note.mentions ?? []) {
      const hit = [folder === '.' ? null : path.posix.join(folder, m), path.posix.normalize(m)].filter(Boolean).map(stat).find(Boolean);
      if (!hit) continue;
      found.set(hit.path, hit);
      byNote.set(rel, [...(byNote.get(rel) ?? []), hit]);
    }
  }
  return { pointers: [...found.values()].sort((a, b) => cmpStr(a.path, b.path)), byNote };
}

function deriveNotes(entries, byNote) {
  const notes = Object.entries(entries).map(([rel, e]) => {
    const { mentions: _mentions, ...note } = e.note;
    const stale = (byNote.get(rel) ?? []).filter((p) => p.mtimeMs > e.mtimeMs);
    if (stale.length) {
      Object.assign(note, {
        stale: true,
        stale_since_utc_ms: Math.min(...stale.map((p) => p.mtimeMs)),
        stale_files: stale.map((p) => ({ path: p.path, changed_at_utc_ms: p.mtimeMs })),
      });
    }
    return { ...note, outgoing_links: [], backlinks: [] };
  }).sort((a, b) => a.path.length - b.path.length || cmpStr(a.path, b.path));
  for (const src of notes) {
    const seen = new Set();
    for (const link of src.raw_links) {
      const dst = resolveNote(notes, link.target);
      if (!dst || dst.id === src.id || seen.has(dst.id)) continue;
      seen.add(dst.id);
      src.outgoing_links.push({ target_id: dst.id, target_title: dst.title, target_path: dst.path, ...(link.section ? { target_section: link.section } : {}), label: link.label, line: link.line });
      dst.backlinks.push({ source_id: src.id, source_title: src.title, source_path: src.path, label: link.label, line: link.line });
    }
    delete src.raw_links;
  }
  return notes.sort((a, b) => cmpStr(a.path, b.path));
}

function cleanLines(rawLines, skipHeading = null) {
  const out = [];
  let inFence = false;
  for (const raw of rawLines) {
    const trimmed = raw.trim();
    if (!trimmed || /^(-{3,}|\*{3,}|_{3,})$/.test(trimmed)) continue;
    if (/^(```|~~~)/.test(trimmed)) { inFence = !inFence; continue; }
    if (!inFence && skipHeading && trimmed.replace(/^#{1,6}\s+/, '').replace(/\s*#*\s*$/, '').toLowerCase() === skipHeading.toLowerCase()) continue;
    out.push(trimmed.replace(/\s+/g, ' '));
  }
  return out;
}

function extractOwnSections(note) {
  const { lines, headings } = extractSections(note.content ?? note.body ?? '');
  let bodyStart = 0;
  if (lines[0]?.trim() === '---') {
    const endFm = lines.findIndex((l, i) => i > 0 && (l.trim() === '---' || l.trim() === '...'));
    if (endFm > 0) bodyStart = endFm + 1;
  }
  const blocks = [];
  const leadEnd = headings.length ? headings[0].startLine : lines.length;
  const leadLines = cleanLines(lines.slice(bodyStart, leadEnd));
  if (leadLines.length) blocks.push({ section: null, section_line: bodyStart + 1, heading: note.title, bodyLines: leadLines });

  for (let i = 0; i < headings.length; i++) {
    const h = headings[i];
    const nextStart = headings[i + 1]?.startLine ?? lines.length;
    const isTopTitle = i === 0 && h.level === 1;
    const bodyLines = cleanLines(lines.slice(h.startLine + 1, nextStart));
    if (bodyLines.length) blocks.push({ section: isTopTitle ? null : h.heading, section_line: h.line, heading: h.heading, bodyLines });
  }
  return blocks.length ? blocks : [{ section: null, section_line: 1, heading: note.title, bodyLines: [note.title] }];
}

function scoreSection(sec, terms) {
  if (!terms.length) return 0;
  const headingToks = new Set(tokenize(sec.heading));
  const bodyToks = new Set(tokenize(sec.bodyLines.join(' ')));
  let score = 0;
  for (const t of terms) {
    if (headingToks.has(t)) score += 3;
    if (bodyToks.has(t)) score += 1.5;
  }
  return score;
}

function pickBestSection(note, terms) {
  const blocks = extractOwnSections(note);
  let best = blocks[0];
  let bestScore = scoreSection(best, terms);
  for (let i = 1; i < blocks.length; i++) {
    const s = scoreSection(blocks[i], terms);
    if (s > bestScore) { best = blocks[i]; bestScore = s; }
  }
  return best;
}

/** Pure deterministic builder: ranks entry points + 1-hop linked sections and cuts strictly to budget_tokens. */
export function buildGroundPack(notes, rawQuery, rawBudgetTokens) {
  const query = String(rawQuery ?? '').trim();
  const parsed = Number(rawBudgetTokens ?? DEFAULT_GROUND_BUDGET_TOKENS);
  const budgetTokens = Number.isFinite(parsed) && parsed >= 1 ? Math.trunc(parsed) : DEFAULT_GROUND_BUDGET_TOKENS;
  const maxChars = budgetTokens * 4;
  const entryHits = rankSearch(notes, query, 8);

  if (!entryHits.length) {
    const flat = query.replace(/\s+/g, ' ');
    const qShort = flat.length > 80 ? `${flat.slice(0, 77)}...` : flat;
    let pack = qShort ? `No relevant knowledge notes found for "${qShort}".` : 'No relevant knowledge notes found.';
    if (pack.length > maxChars) pack = pack.slice(0, maxChars);
    return { query, pack, budget_tokens: budgetTokens, tokens_used: estimateTokens(pack), tokens_estimated: true, truncated: false, empty: true, parts: [], omitted_count: 0 };
  }

  const [terms, byId, entryIds] = [tokenizeQuery(query), new Map(notes.map((n) => [n.id, n])), new Set(entryHits.map((h) => h.id))];
  const candidatesByKey = new Map();
  const putCandidate = (key, cand) => {
    const prev = candidatesByKey.get(key);
    if (!prev || cand.score > prev.score || (cand.score === prev.score && cand.hop < prev.hop)) candidatesByKey.set(key, cand);
  };

  for (const hit of entryHits) {
    const note = byId.get(hit.id);
    if (!note) continue;
    const blocks = extractOwnSections(note).map((b) => ({ ...b, match: scoreSection(b, terms) }));
    const maxMatch = Math.max(0, ...blocks.map((b) => b.match));
    blocks.forEach((b, idx) => {
      const score = blocks.length === 1 ? hit.score
        : b.match > 0 ? round2(hit.score + Math.min(b.match, 6) - (b.match < maxMatch ? 1 : 0))
        : idx === 0 ? round2(hit.score * 0.85) : round2(hit.score * 0.45);
      const secKey = b.section ? slugifyHeading(b.section) : '';
      putCandidate(`${note.id}::${secKey}`, {
        note_id: note.id, path: note.path, section: b.section, section_line: b.section_line, hop: 0, score,
        stale: Boolean(note.stale), ...(note.stale_files ? { stale_files: note.stale_files } : {}),
        reason: `entry point (${hit.how_reached}, score ${hit.score})${b.section ? ` — section "${b.section}"` : ''}`,
        bodyLines: b.bodyLines,
      });
    });
  }

  const hop1Acc = new Map();
  const addHop1 = (dst, sec, explicitSection, direction, fromPath, parentScore) => {
    const secKey = sec.section ? slugifyHeading(sec.section) : '';
    const key = `${dst.id}::${secKey}`;
    const prev = hop1Acc.get(key);
    if (!prev) {
      hop1Acc.set(key, { dst, sec, explicitSection, direction, fromPaths: new Set([fromPath]), parentScore });
      return;
    }
    prev.fromPaths.add(fromPath);
    if (parentScore > prev.parentScore) prev.parentScore = parentScore;
    if (explicitSection) prev.explicitSection = true;
    if (direction === 'outgoing') prev.direction = 'outgoing';
  };

  for (const hit of entryHits) {
    const src = byId.get(hit.id);
    if (!src) continue;
    for (const link of src.outgoing_links) {
      const dst = byId.get(link.target_id);
      if (!dst) continue;
      if (link.target_section) {
        const sec = readNoteSection(dst.content, link.target_section);
        if (sec.found) {
          const bodyLines = cleanLines(sec.content.split('\n'), sec.section);
          addHop1(dst, { section: sec.section, section_line: sec.section_line, heading: sec.section, bodyLines: bodyLines.length ? bodyLines : [sec.section] }, true, 'outgoing', src.path, hit.score);
          continue;
        }
      }
      if (!entryIds.has(dst.id)) addHop1(dst, pickBestSection(dst, terms), false, 'outgoing', src.path, hit.score);
    }
    for (const bl of src.backlinks) {
      const dst = byId.get(bl.source_id);
      if (!dst || entryIds.has(dst.id)) continue;
      addHop1(dst, pickBestSection(dst, terms), false, 'incoming', src.path, hit.score);
    }
  }

  for (const [key, item] of hop1Acc.entries()) {
    const fromPaths = [...item.fromPaths].sort(cmpStr);
    const match = scoreSection(item.sec, terms);
    const overlap = Math.min((fromPaths.length - 1) * 3, 9);
    const rawScore = item.parentScore * (item.direction === 'outgoing' ? 0.62 : 0.55) + (item.explicitSection ? 4 : 0) + Math.min(match, 5) + overlap;
    const score = round2(Math.min(rawScore, Math.max(0.01, item.parentScore - 0.01)));
    const reason = item.explicitSection
      ? `1-hop linked section (#${item.sec.section}) from ${fromPaths.join(', ')}`
      : item.direction === 'outgoing'
        ? `1-hop linked from ${fromPaths.join(', ')}${item.sec.section ? ` (section "${item.sec.section}")` : ''}`
        : `1-hop backlink to ${fromPaths.join(', ')}${item.sec.section ? ` (section "${item.sec.section}")` : ''}`;
    putCandidate(key, {
      note_id: item.dst.id, path: item.dst.path, section: item.sec.section, section_line: item.sec.section_line, hop: 1, score,
      stale: Boolean(item.dst.stale), ...(item.dst.stale_files ? { stale_files: item.dst.stale_files } : {}),
      reason, bodyLines: item.sec.bodyLines,
    });
  }

  const ordered = [...candidatesByKey.values()].sort(
    (a, b) => b.score - a.score || a.hop - b.hop || cmpStr(a.path, b.path) || a.section_line - b.section_line,
  );

  const [emittedLines, parts, seenText] = [[], [], new Set()];
  let [currentChars, truncated, omittedCount] = [0, false, 0];

  for (let i = 0; i < ordered.length; i++) {
    const c = ordered[i];
    const loc = c.section ? `${c.path}#${c.section}` : c.path;
    const prefix = c.stale ? `[${loc}] [stale] ` : `[${loc}] `;
    const uniqueLines = c.bodyLines.filter((l) => !seenText.has(`${c.path}\0${l}`));
    if (!uniqueLines.length) continue;

    const partLines = [];
    let partTruncated = false;
    for (const rawLine of uniqueLines) {
      const formatted = `${prefix}${rawLine}`;
      const sep = emittedLines.length > 0 ? 1 : 0;
      if (currentChars + sep + formatted.length <= maxChars) {
        emittedLines.push(formatted);
        partLines.push(formatted);
        currentChars += sep + formatted.length;
        seenText.add(`${c.path}\0${rawLine}`);
      } else {
        truncated = true;
        const avail = maxChars - currentChars - sep;
        if (avail >= prefix.length + 12 || (emittedLines.length === 0 && avail > 0)) {
          const clipped = avail > prefix.length + 3 ? `${formatted.slice(0, avail - 3).trimEnd()}...` : formatted.slice(0, avail);
          emittedLines.push(clipped);
          partLines.push(clipped);
          currentChars += sep + clipped.length;
          partTruncated = true;
        }
        break;
      }
    }

    if (partLines.length) {
      parts.push({
        note_id: c.note_id, path: c.path, ...(c.section ? { section: c.section } : {}), hop: c.hop, score: c.score,
        stale: c.stale, ...(c.stale_files ? { stale_files: c.stale_files } : {}), reason: c.reason,
        lines: partLines.length, tokens: estimateTokens(partLines.join('\n')), ...(partTruncated ? { truncated: true } : {}),
      });
    } else {
      omittedCount += 1;
    }
    if (truncated) {
      omittedCount += ordered.length - i - 1;
      break;
    }
  }

  const pack = emittedLines.join('\n');
  return { query, pack, budget_tokens: budgetTokens, tokens_used: estimateTokens(pack), tokens_estimated: true, truncated, empty: false, parts, omitted_count: omittedCount };
}

/** Imperative shell: syncs workspace index, builds pinned context pack, and writes pack + selection reasons to run trace. */
export function groundKnowledge({ workspaceRoot, pluginDataDir, runId = 'default', settings = {}, query = '', budgetTokens = DEFAULT_GROUND_BUDGET_TOKENS }) {
  if (!workspaceRoot) throw new Error('PROMETHEON_WORKSPACE_ROOT is required.');
  let workspaceRootReal;
  try { workspaceRootReal = fs.realpathSync(workspaceRoot); } catch { throw unavailable('The workspace folder is missing or unreadable.'); }
  const resolvedDataDir = pluginDataDir ? path.resolve(pluginDataDir) : path.join(workspaceRootReal, '.prometheon', 'plugins', 'knowledge');
  const { noteLimit, tokenBudget, notesSubdir, ...limits } = parseSettings(settings);
  const safeRunId = sanitizeRunId(runId);
  const [indexFile, pathFile] = [indexFilePath(resolvedDataDir, workspaceRootReal), path.join(resolvedDataDir, 'paths', `${safeRunId}.json`)];

  let scan;
  try { scan = scanWorkspaceFiles(workspaceRootReal, notesSubdir, { ...limits, pluginDataDir: resolvedDataDir }); } catch (err) { throw unavailable(err.message); }
  const disk = loadIndex(indexFile, workspaceRootReal);
  const { entries } = refreshEntries(scan.files, disk?.entries ?? {}, parseMarkdownNote);
  const { pointers, byNote } = statPointers(workspaceRootReal, entries);
  const signature = signatureOf(scan.normalizedSubdir, scan.files, pointers);
  if (signature !== disk?.signature) {
    writeJsonAtomic(indexFile, { schema_version: INDEX_SCHEMA_VERSION, workspace_root: workspaceRootReal, notes_subdir: scan.normalizedSubdir, signature, built_at_utc_ms: Date.now(), entries });
  }

  const notes = deriveNotes(entries, byNote);
  const result = buildGroundPack(notes, query, budgetTokens);

  let existing = {};
  if (fs.existsSync(pathFile)) {
    try { existing = JSON.parse(fs.readFileSync(pathFile, 'utf8')) ?? {}; } catch { existing = {}; }
  }
  const now = Date.now();
  const groundRecord = { ...result, at_utc_ms: now };
  const fallbacks = Array.isArray(existing.fallbacks) ? [...existing.fallbacks] : [];
  if (result.empty) fallbacks.push({ kind: 'empty_ground', reason: result.pack, detail: { query: result.query }, at_utc_ms: now });
  if (result.truncated) fallbacks.push({ kind: 'ground_budget_cut', reason: `Context pack cut to ${result.budget_tokens} estimated tokens (${result.omitted_count} lower-ranked part(s) omitted).`, detail: { budget_tokens: result.budget_tokens, omitted_count: result.omitted_count }, at_utc_ms: now });
  const seenLimits = new Set(fallbacks.filter((fb) => fb?.kind === 'index_limit' && fb?.detail?.limit).map((fb) => fb.detail.limit));
  for (const lim of scan.limitsHit) {
    if (!seenLimits.has(lim.limit)) {
      seenLimits.add(lim.limit);
      fallbacks.push({ kind: 'index_limit', reason: lim.message, detail: { limit: lim.limit, max: lim.max }, at_utc_ms: now });
    }
  }

  const pinnedHistory = Array.isArray(existing.pinned_contexts) ? [...existing.pinned_contexts, groundRecord] : [groundRecord];
  writeJsonAtomic(pathFile, {
    schema_version: 1, plugin_id: 'knowledge', run_id: safeRunId, note_limit: noteLimit, token_budget: tokenBudget,
    notes_opened: existing.notes_opened ?? 0, notes_left: existing.notes_left ?? noteLimit,
    tokens_used: existing.tokens_used ?? 0, tokens_left: existing.tokens_left ?? tokenBudget, tokens_estimated: true,
    updated_at_utc_ms: now,
    queries: Array.isArray(existing.queries) ? existing.queries : [],
    entry_points_offered: Array.isArray(existing.entry_points_offered) ? existing.entry_points_offered : [],
    steps: Array.isArray(existing.steps) ? existing.steps : [],
    links_offered_not_followed: Array.isArray(existing.links_offered_not_followed) ? existing.links_offered_not_followed : [],
    budget_used: existing.budget_used ?? {
      notes_used: 0, note_limit: noteLimit, notes_left: noteLimit,
      tokens_used: 0, token_budget: tokenBudget, tokens_left: tokenBudget, tokens_estimated: true,
    },
    pinned_context: groundRecord,
    pinned_contexts: pinnedHistory,
    ...(Array.isArray(existing.brain_writes) ? { brain_writes: existing.brain_writes } : {}),
    ...(Array.isArray(existing.brain_note_writes) ? { brain_note_writes: existing.brain_note_writes } : {}),
    fallbacks,
  });

  return scan.limitsHit.length ? { ...result, limits_hit: scan.limitsHit } : result;
}
