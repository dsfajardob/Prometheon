import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';

export const MAX_NOTES = 5_000;
export const MAX_FILE_BYTES = 200 * 1024;
const SKIPPED_DIRS = new Set(['.git', 'node_modules', 'target', '.worktrees', '.prometheon']);
const INDEX_STEMS = new Set(['home', 'index', 'start', 'readme', 'contents', 'moc']);
const INDEX_TAGS = new Set(['index', 'moc', 'hub']);
const NON_NOTE_EXTS = new Set(['.png', '.jpg', '.jpeg', '.gif', '.webp', '.svg', '.pdf', '.mp4', '.mov', '.zip', '.tar', '.gz']);

const toPosix = (p) => p.split(path.sep).join('/');
const isInsideRoot = (candidate, root) => candidate === root || candidate.startsWith(root + path.sep);
const stripQuotes = (s) => s.trim().replace(/^(['"])(.*)\1$/, '$2').trim();
const sanitizeRunId = (raw) => String(raw || 'default').trim().replace(/[^A-Za-z0-9._-]/g, '_').replace(/^\.+/, '').slice(0, 120) || 'default';

export function parseSettings(rawJson) {
  const parsed = typeof rawJson === 'string' && rawJson.trim() ? JSON.parse(rawJson) : rawJson && typeof rawJson === 'object' ? rawJson : {};
  const num = Number(parsed.note_limit ?? 15);
  return { noteLimit: Number.isFinite(num) ? Math.min(100, Math.max(1, Math.trunc(num))) : 15, notesSubdir: parsed.notes_subdir == null ? '.' : String(parsed.notes_subdir) };
}

export function validateNotesSubdir(workspaceRootReal, rawSubdir = '.') {
  if (typeof rawSubdir !== 'string' || rawSubdir.includes('\0')) throw new Error('Invalid notes_subdir: expected string.');
  const trimmed = rawSubdir.trim();
  const segments = trimmed.split(/[\\/]+/);
  if (!trimmed || trimmed.startsWith('/') || trimmed.startsWith('\\') || /^[A-Za-z]:/.test(trimmed) || segments.includes('..')) {
    throw new Error(`Invalid notes_subdir "${rawSubdir}": must be a safe workspace-relative path.`);
  }
  const normalizedSubdir = segments.filter((s) => s && s !== '.').join('/') || '.';
  const scanRoot = path.resolve(workspaceRootReal, normalizedSubdir);
  if (!isInsideRoot(scanRoot, workspaceRootReal) || (fs.existsSync(scanRoot) && !isInsideRoot(fs.realpathSync(scanRoot), workspaceRootReal))) {
    throw new Error(`Invalid notes_subdir "${rawSubdir}": escapes workspace root.`);
  }
  return { normalizedSubdir, scanRoot };
}

export function scanWorkspaceFiles(workspaceRootReal, notesSubdir = '.') {
  const { normalizedSubdir, scanRoot } = validateNotesSubdir(workspaceRootReal, notesSubdir);
  const collected = new Map();
  const rejectedSymlinks = [];

  const walk = (dirPath, inDocs, visitedDirs) => {
    if (collected.size >= MAX_NOTES || !fs.existsSync(dirPath)) return;
    let dirReal;
    try { dirReal = fs.realpathSync(dirPath); } catch { return; }
    if (!isInsideRoot(dirReal, workspaceRootReal)) { rejectedSymlinks.push(toPosix(path.relative(workspaceRootReal, dirPath))); return; }
    if (visitedDirs.has(dirReal)) return;
    visitedDirs.add(dirReal);

    for (const entry of fs.readdirSync(dirPath, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
      if (collected.size >= MAX_NOTES) break;
      if (!inDocs && SKIPPED_DIRS.has(entry.name)) continue;
      const fullPath = path.join(dirPath, entry.name);
      const relPosix = toPosix(path.relative(workspaceRootReal, fullPath));
      try {
        if (entry.isSymbolicLink() && !isInsideRoot(path.resolve(dirPath, fs.readlinkSync(fullPath)), workspaceRootReal)) {
          rejectedSymlinks.push(relPosix);
          continue;
        }
        const realPath = fs.realpathSync(fullPath);
        if (!isInsideRoot(realPath, workspaceRootReal)) { rejectedSymlinks.push(relPosix); continue; }
        const stat = fs.statSync(realPath);
        if (stat.isDirectory()) walk(fullPath, inDocs, visitedDirs);
        else if (stat.isFile() && stat.size <= MAX_FILE_BYTES) {
          const ext = path.extname(entry.name).toLowerCase();
          if (ext === '.md' || ext === '.markdown' || (inDocs && ext === '.txt')) {
            collected.set(relPosix, { relPath: relPosix, realPath, size: stat.size, mtimeMs: Math.trunc(stat.mtimeMs), isDocument: inDocs });
          }
        }
      } catch { /* ignore unreadable or broken internal link */ }
    }
  };

  walk(scanRoot, false, new Set());
  const docsDir = path.join(workspaceRootReal, '.prometheon', 'documents');
  if (fs.existsSync(docsDir)) walk(docsDir, true, new Set());

  const files = [...collected.values()].sort((a, b) => a.relPath.localeCompare(b.relPath)).slice(0, MAX_NOTES);
  const hash = crypto.createHash('sha256').update(`v1\0${normalizedSubdir}\n`);
  for (const f of files) hash.update(`${f.relPath}\0${f.size}\0${f.mtimeMs}\n`);
  return { normalizedSubdir, signature: hash.digest('hex'), files, rejectedSymlinks };
}

const parseListValue = (raw) => {
  const inner = raw.trim().replace(/^\[|\]$/g, '');
  return inner ? inner.split(',').map(stripQuotes).filter(Boolean) : [];
};

export function parseMarkdownNote(relPath, rawContent, isDocument = false) {
  const normalized = rawContent.replace(/\r\n/g, '\n');
  const ext = path.posix.extname(relPath);
  const id = ext ? relPath.slice(0, -ext.length) : relPath;
  const [stem, folder, allLines] = [path.posix.basename(id), path.posix.dirname(relPath), normalized.split('\n')];
  let [fmTitle, bodyStart] = ['', 0];
  const [tagsSet, aliasSet] = [new Set(), new Set()];

  if (allLines[0]?.trim() === '---') {
    const endIdx = allLines.findIndex((l, idx) => idx > 0 && (l.trim() === '---' || l.trim() === '...'));
    if (endIdx > 0) {
      bodyStart = endIdx + 1;
      let activeList = null;
      for (let i = 1; i < endIdx; i++) {
        const lm = allLines[i].match(/^\s*-\s+(.+)$/);
        if (lm && activeList) {
          const val = stripQuotes(lm[1]);
          if (val && activeList === 'tags') tagsSet.add(val.replace(/^#+/, '').toLowerCase());
          if (val && activeList === 'aliases') aliasSet.add(val);
          continue;
        }
        const kv = allLines[i].match(/^([A-Za-z0-9_-]+)\s*:\s*(.*)$/);
        activeList = null;
        if (!kv) continue;
        const [key, rest] = [kv[1].toLowerCase(), kv[2].trim()];
        if (key === 'title' && rest) fmTitle = stripQuotes(rest);
        else if ((key === 'tags' || key === 'tag') && rest) parseListValue(rest).forEach((t) => tagsSet.add(t.replace(/^#+/, '').toLowerCase()));
        else if (key === 'tags' || key === 'tag') activeList = 'tags';
        else if ((key === 'aliases' || key === 'alias') && rest) parseListValue(rest).forEach((a) => aliasSet.add(a));
        else if (key === 'aliases' || key === 'alias') activeList = 'aliases';
      }
    }
  }

  let [headingTitle, inFence] = ['', false];
  const rawLinks = [];
  for (let i = bodyStart; i < allLines.length; i++) {
    const [line, trimmed] = [allLines[i], allLines[i].trim()];
    if (/^(```|~~~)/.test(trimmed)) { inFence = !inFence; continue; }
    if (inFence) continue;
    if (!headingTitle) headingTitle = line.match(/^#\s+(.+?)\s*$/)?.[1]?.trim() ?? '';
    for (const tm of line.matchAll(/(?:^|[\s(])#([A-Za-z][A-Za-z0-9_/-]{0,63})\b/g)) tagsSet.add(tm[1].toLowerCase());
    if (isDocument) continue;
    const ctxLine = trimmed.slice(0, 240);

    for (const wm of line.matchAll(/(?<!!)\[\[([^\]]+)\]\]/g)) {
      const [targetAndHeading, displayRaw] = wm[1].split('|');
      const cleanTarget = targetAndHeading.split('#')[0].trim();
      if (cleanTarget) rawLinks.push({ target: cleanTarget, label: (displayRaw ?? cleanTarget).trim(), line: ctxLine });
    }
    for (const mm of line.matchAll(/(?<!!)\[([^\]]+)\]\(([^)]+)\)/g)) {
      const label = mm[1].trim();
      const rawHref = mm[2].trim().replace(/\s+(['"]).*\1$/, '').replace(/^<|>$/g, '').trim();
      if (!rawHref || rawHref.startsWith('#') || rawHref.startsWith('/') || /^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(rawHref)) continue;
      const hrefClean = rawHref.split('#')[0].split('?')[0];
      if (!hrefClean) continue;
      let decoded = hrefClean;
      try { decoded = decodeURIComponent(hrefClean); } catch { /* raw */ }
      if (NON_NOTE_EXTS.has(path.posix.extname(decoded).toLowerCase())) continue;
      const joined = path.posix.normalize(folder === '.' ? decoded : `${folder}/${decoded}`);
      if (!joined.startsWith('..') && !joined.startsWith('/')) rawLinks.push({ target: joined, label: label || joined, line: ctxLine });
    }
  }

  const tags = [...tagsSet].sort((a, b) => a.localeCompare(b));
  return {
    id, stem, title: fmTitle || headingTitle || stem, path: relPath, folder, tags, aliases: [...aliasSet],
    is_index: INDEX_STEMS.has(stem.toLowerCase()) || tags.some((t) => INDEX_TAGS.has(t)),
    is_document: isDocument, content: normalized, body: allLines.slice(bodyStart).join('\n').trim(),
    raw_links: rawLinks, outgoing_links: [], backlinks: [],
  };
}

export function resolveNote(notes, rawQuery) {
  const cleaned = typeof rawQuery === 'string' ? rawQuery.split('#')[0].trim().replace(/\\/g, '/').replace(/^\.\//, '') : '';
  if (!cleaned) return null;
  const [lower, noExt] = [cleaned.toLowerCase(), cleaned.toLowerCase().replace(/\.(md|markdown|txt)$/i, '')];
  return notes.find((n) => n.id.toLowerCase() === noExt) ??
    notes.find((n) => n.path.toLowerCase() === lower || n.path.toLowerCase() === `${noExt}.md`) ??
    notes.find((n) => n.stem.toLowerCase() === noExt) ??
    notes.find((n) => n.title.toLowerCase() === lower || n.title.toLowerCase() === noExt) ??
    notes.find((n) => n.aliases.some((a) => a.toLowerCase() === lower || a.toLowerCase() === noExt)) ?? null;
}

function buildGraphFromFiles(normalizedSubdir, signature, files, rejectedSymlinks) {
  const notes = files.map((f) => parseMarkdownNote(f.relPath, fs.readFileSync(f.realPath, 'utf8'), f.isDocument))
    .sort((a, b) => a.path.length - b.path.length || a.path.localeCompare(b.path));
  for (const src of notes) {
    const seen = new Set();
    for (const link of src.raw_links) {
      const dst = resolveNote(notes, link.target);
      if (!dst || dst.id === src.id || seen.has(dst.id)) continue;
      seen.add(dst.id);
      src.outgoing_links.push({ target_id: dst.id, target_title: dst.title, target_path: dst.path, label: link.label, line: link.line });
      dst.backlinks.push({ source_id: src.id, source_title: src.title, source_path: src.path, label: link.label, line: link.line });
    }
    delete src.raw_links;
  }
  notes.sort((a, b) => a.path.localeCompare(b.path));
  return { schema_version: 1, notes_subdir: normalizedSubdir, signature, built_at_utc_ms: Date.now(), rejected_symlinks: rejectedSymlinks, notes };
}

function writeJsonAtomic(filePath, data) {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  const tmpPath = `${filePath}.tmp.${process.pid}.${crypto.randomUUID()}`;
  fs.writeFileSync(tmpPath, JSON.stringify(data, null, 2), 'utf8');
  fs.renameSync(tmpPath, filePath);
}

function buildExcerpt(note, terms) {
  const lines = note.body.split('\n').map((l) => l.trim()).filter((l) => l && !l.startsWith('#'));
  const hit = terms.length ? lines.find((l) => terms.some((t) => l.toLowerCase().includes(t))) : undefined;
  const text = (hit ?? lines[0] ?? note.title).replace(/\s+/g, ' ').trim();
  return text.length > 160 ? `${text.slice(0, 157)}...` : text;
}

const summarizeNote = (n, extra = {}) => ({ id: n.id, title: n.title, path: n.path, ...extra, in_links: n.backlinks.length, out_links: n.outgoing_links.length, is_index: n.is_index });

export function createKnowledgeSession({ workspaceRoot, pluginDataDir, runId = 'default', settings = {} }) {
  if (!workspaceRoot) throw new Error('PROMETHEON_WORKSPACE_ROOT is required.');
  const workspaceRootReal = fs.realpathSync(workspaceRoot);
  const resolvedDataDir = pluginDataDir ? path.resolve(pluginDataDir) : path.join(workspaceRootReal, '.prometheon', 'plugins', 'knowledge');
  const { noteLimit, notesSubdir } = parseSettings(settings);
  const safeRunId = sanitizeRunId(runId);
  const [indexFile, pathFile] = [path.join(resolvedDataDir, 'index.json'), path.join(resolvedDataDir, 'paths', `${safeRunId}.json`)];
  let [cachedIndex, rebuildCount] = [null, 0];
  const [openedSet, knowledgePath] = [new Set(), []];

  if (fs.existsSync(pathFile)) {
    try {
      for (const step of JSON.parse(fs.readFileSync(pathFile, 'utf8'))?.steps ?? []) {
        if (step?.note_id) { openedSet.add(step.note_id); knowledgePath.push(step); }
      }
    } catch { /* ignore unreadable trace */ }
  }

  const ensureIndex = () => {
    const { normalizedSubdir, signature, files, rejectedSymlinks } = scanWorkspaceFiles(workspaceRootReal, notesSubdir);
    if (cachedIndex?.signature === signature && cachedIndex.notes_subdir === normalizedSubdir) return cachedIndex;
    if (fs.existsSync(indexFile)) {
      try {
        const disk = JSON.parse(fs.readFileSync(indexFile, 'utf8'));
        if (disk?.schema_version === 1 && disk.signature === signature && disk.notes_subdir === normalizedSubdir && Array.isArray(disk.notes)) {
          return (cachedIndex = disk);
        }
      } catch { /* rebuild */ }
    }
    cachedIndex = buildGraphFromFiles(normalizedSubdir, signature, files, rejectedSymlinks);
    rebuildCount += 1;
    writeJsonAtomic(indexFile, cachedIndex);
    return cachedIndex;
  };
  const notesLeft = () => Math.max(0, noteLimit - openedSet.size);

  return {
    getStats: () => ({ rebuildCount, openedCount: openedSet.size, noteLimit, indexFile, pathFile }),
    overview() {
      const index = ensureIndex();
      const [folderCounts, tagCounts] = [new Map(), new Map()];
      let totalLinks = 0;
      for (const n of index.notes) {
        totalLinks += n.outgoing_links.length;
        folderCounts.set(n.folder, (folderCounts.get(n.folder) ?? 0) + 1);
        for (const t of n.tags) tagCounts.set(t, (tagCounts.get(t) ?? 0) + 1);
      }
      const deg = (n) => n.backlinks.length + n.outgoing_links.length;
      return {
        total_notes: index.notes.length,
        total_links: totalLinks,
        index_notes: index.notes.filter((n) => n.is_index).sort((a, b) => deg(b) - deg(a) || a.path.localeCompare(b.path)).slice(0, 20).map((n) => summarizeNote(n)),
        most_linked_notes: [...index.notes].sort((a, b) => b.backlinks.length - a.backlinks.length || b.outgoing_links.length - a.outgoing_links.length || a.path.localeCompare(b.path)).slice(0, 10).map((n) => summarizeNote(n)),
        top_folders: [...folderCounts.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).slice(0, 10).map(([folder, note_count]) => ({ folder, note_count })),
        top_tags: [...tagCounts.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).slice(0, 15).map(([tag, count]) => ({ tag, count })),
      };
    },
    search({ query } = {}) {
      const index = ensureIndex();
      const qLower = String(query ?? '').trim().toLowerCase();
      const split = [...new Set(qLower.split(/[^a-z0-9_-]+/).filter((t) => t.length >= 2 || /^\d+$/.test(t)))];
      const terms = split.length ? split : qLower ? [qLower] : [];
      if (!terms.length) return { query: qLower, results: [] };
      const scored = [];
      for (const n of index.notes) {
        const [titleL, idL, bodyL, aliasesL] = [n.title.toLowerCase(), n.id.toLowerCase(), n.body.toLowerCase(), n.aliases.map((a) => a.toLowerCase())];
        let base = (titleL.includes(qLower) ? 35 : 0) + (aliasesL.some((a) => a.includes(qLower)) ? 28 : 0);
        for (const term of terms) {
          if (titleL.includes(term)) base += 16;
          if (aliasesL.some((a) => a.includes(term)) || idL.includes(term)) base += 12;
          if (n.tags.some((t) => t.includes(term))) base += 14;
          const hits = bodyL.split(term).length - 1;
          if (hits > 0) base += Math.min(hits, 5) * 3;
        }
        if (base > 0) scored.push({ note: n, score: base + Math.min(n.backlinks.length * 1.5 + n.outgoing_links.length * 0.75, 12) + (n.is_index ? 4 : 0) });
      }
      scored.sort((a, b) => b.score - a.score || Number(b.note.is_index) - Number(a.note.is_index) || a.note.path.localeCompare(b.note.path));
      return { query: qLower, results: scored.slice(0, 8).map(({ note }) => summarizeNote(note, { excerpt: buildExcerpt(note, terms) })) };
    },
    open({ note: noteQuery } = {}) {
      const index = ensureIndex();
      const target = resolveNote(index.notes, String(noteQuery ?? ''));
      if (!target) return { error: 'note_not_found', message: `Note not found: "${String(noteQuery ?? '')}".`, notes_left: notesLeft(), knowledge_path: [...knowledgePath] };
      const formatOpen = (extra = {}) => ({
        id: target.id, title: target.title, path: target.path, content: target.content, tags: target.tags, aliases: target.aliases,
        outgoing_links: target.outgoing_links, backlinks: target.backlinks, ...extra, notes_left: notesLeft(), knowledge_path: [...knowledgePath],
      });
      if (openedSet.has(target.id)) return formatOpen({ reopened: true });
      if (openedSet.size >= noteLimit) {
        return {
          error: 'note_budget_exhausted', budget_exhausted: true, notes_left: 0, knowledge_path: [...knowledgePath],
          message: `Note budget exhausted (${noteLimit}/${noteLimit} distinct notes opened). Stop traversal and synthesize your answer from already-read notes.`,
        };
      }
      const byId = new Map(index.notes.map((n) => [n.id, n]));
      let [viaNote, viaLink] = [null, null];
      for (let i = knowledgePath.length - 1; i >= 0; i--) {
        const prev = byId.get(knowledgePath[i].note_id);
        const matched = prev?.outgoing_links.find((l) => l.target_id === target.id) ?? (prev ? target.outgoing_links.find((l) => l.target_id === prev.id) : undefined);
        if (matched && prev) { viaNote = prev.id; viaLink = matched.line || matched.label; break; }
      }
      openedSet.add(target.id);
      knowledgePath.push({ step: knowledgePath.length + 1, note_id: target.id, title: target.title, path: target.path, via_note: viaNote, via_link: viaLink, opened_at_utc_ms: Date.now() });
      writeJsonAtomic(pathFile, {
        schema_version: 1, plugin_id: 'knowledge', run_id: safeRunId, note_limit: noteLimit,
        notes_opened: openedSet.size, notes_left: notesLeft(), updated_at_utc_ms: Date.now(), steps: knowledgePath,
      });
      return formatOpen();
    },
    neighbors({ note: noteQuery, depth = 1 } = {}) {
      const index = ensureIndex();
      const center = resolveNote(index.notes, String(noteQuery ?? ''));
      if (!center) return { error: 'note_not_found', message: `Note not found: "${String(noteQuery ?? '')}".`, notes_left: notesLeft() };
      const clampedDepth = depth === 2 ? 2 : 1;
      const byId = new Map(index.notes.map((n) => [n.id, n]));
      const hop1Map = new Map(center.outgoing_links.map((l) => [l.target_id, 'outgoing']));
      for (const inc of center.backlinks) hop1Map.set(inc.source_id, hop1Map.has(inc.source_id) ? 'bidirectional' : 'incoming');
      const hop1 = [...hop1Map.entries()].map(([id, direction]) => (byId.has(id) ? summarizeNote(byId.get(id), { direction }) : null)).filter(Boolean);
      const hop2 = [];
      if (clampedDepth === 2) {
        const seen = new Set([center.id, ...hop1Map.keys()]);
        for (const h1 of hop1) {
          const n1 = byId.get(h1.id);
          for (const id2 of [...(n1?.outgoing_links ?? []).map((l) => l.target_id), ...(n1?.backlinks ?? []).map((l) => l.source_id)]) {
            if (!seen.has(id2) && byId.has(id2)) { seen.add(id2); hop2.push(summarizeNote(byId.get(id2), { via_note_id: h1.id })); }
          }
        }
      }
      return { note: { id: center.id, title: center.title, path: center.path }, depth: clampedDepth, hop_1: hop1, hop_2: hop2, notes_left: notesLeft() };
    },
  };
}
