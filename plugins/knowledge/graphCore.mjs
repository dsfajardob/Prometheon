import fs from 'node:fs';
import path from 'node:path';
import { indexFilePath, loadIndex, refreshEntries, signatureOf, writeJsonAtomic, INDEX_SCHEMA_VERSION } from './indexStore.mjs';

export const MAX_NOTES = 5_000;
export const MAX_FILE_BYTES = 200 * 1024;
const SKIPPED_DIRS = new Set(['.git', 'node_modules', 'target', '.worktrees', '.prometheon']);
const INDEX_STEMS = new Set(['home', 'index', 'start', 'readme', 'contents', 'moc']);
const INDEX_TAGS = new Set(['index', 'moc', 'hub']);
const NON_NOTE_EXTS = new Set(['.png', '.jpg', '.jpeg', '.gif', '.webp', '.svg', '.pdf', '.mp4', '.mov', '.zip', '.tar', '.gz']);

// A path a note mentions: inside backticks, or with at least one slash. Only existing workspace files become pointers.
const MENTION_RE = /`([^`\s]+)`|(?:^|[\s(])((?:\.{1,2}\/)?[\w@.-]+(?:\/[\w@.-]+)+)(?=$|[\s)`,;:!?])/g;
const toPosix = (p) => p.split(path.sep).join('/');
const isInsideRoot = (candidate, root) => candidate === root || candidate.startsWith(root + path.sep);
const stripQuotes = (s) => s.trim().replace(/^(['"])(.*)\1$/, '$2').trim();
const sanitizeRunId = (raw) => String(raw || 'default').trim().replace(/[^A-Za-z0-9._-]/g, '_').replace(/^\.+/, '').slice(0, 120) || 'default';

export function parseSettings(rawJson) {
  const parsed = typeof rawJson === 'string' && rawJson.trim() ? JSON.parse(rawJson) : rawJson && typeof rawJson === 'object' ? rawJson : {};
  const clamp = (raw, fallback, min, max) => { const n = Number(raw ?? fallback); return Number.isFinite(n) ? Math.min(max, Math.max(min, Math.trunc(n))) : fallback; };
  return {
    noteLimit: clamp(parsed.note_limit, 15, 1, 100),
    notesSubdir: parsed.notes_subdir == null ? '.' : String(parsed.notes_subdir),
    ignoreGlobs: String(parsed.ignore_globs ?? ''),
    maxFiles: clamp(parsed.max_files, MAX_NOTES, 1, 50_000),
    maxFileBytes: clamp(parsed.max_file_kb, MAX_FILE_BYTES / 1024, 1, 10_240) * 1024,
  };
}

const globRegex = (glob) => {
  const body = glob.replace(/[.+^$|(){}[\]\\]/g, '\\$&').replace(/\*\*/g, '\0').replace(/\*/g, '[^/]*').replace(/\0/g, '.*').replace(/\?/g, '[^/]');
  return new RegExp(`^${body}$`);
};
/** Gitignore-like: a pattern without a slash matches a name at any depth, one with a slash the whole relative path. */
function makeIgnore(rawGlobs) {
  const rules = String(rawGlobs).split(/[\n,]/).map((g) => g.trim().replace(/^\/+|\/+$/g, '')).filter(Boolean).map((g) => ({ re: globRegex(g), anySlash: g.includes('/') }));
  return (rel, name) => rules.some((r) => r.re.test(r.anySlash ? rel : name));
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

export function scanWorkspaceFiles(workspaceRootReal, notesSubdir = '.', limits = {}) {
  const { maxFiles = MAX_NOTES, maxFileBytes = MAX_FILE_BYTES, ignoreGlobs = '' } = limits;
  const { normalizedSubdir, scanRoot } = validateNotesSubdir(workspaceRootReal, notesSubdir);
  try {
    if (!fs.statSync(scanRoot).isDirectory()) throw new Error('not a folder');
    fs.readdirSync(scanRoot);
  } catch {
    throw new Error(`The knowledge folder "${normalizedSubdir}" is missing or unreadable.`);
  }
  const isIgnored = makeIgnore(ignoreGlobs);
  const collected = new Map();
  const [rejectedSymlinks, oversize] = [[], []];
  let capped = false;

  const walk = (dirPath, inDocs, visitedDirs) => {
    if (capped || !fs.existsSync(dirPath)) return;
    let dirReal;
    try { dirReal = fs.realpathSync(dirPath); } catch { return; }
    if (!isInsideRoot(dirReal, workspaceRootReal)) { rejectedSymlinks.push(toPosix(path.relative(workspaceRootReal, dirPath))); return; }
    if (visitedDirs.has(dirReal)) return;
    visitedDirs.add(dirReal);

    for (const entry of fs.readdirSync(dirPath, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
      if (capped) break;
      if (!inDocs && SKIPPED_DIRS.has(entry.name)) continue;
      const fullPath = path.join(dirPath, entry.name);
      const relPosix = toPosix(path.relative(workspaceRootReal, fullPath));
      if (isIgnored(relPosix, entry.name)) continue;
      try {
        if (entry.isSymbolicLink() && !isInsideRoot(path.resolve(dirPath, fs.readlinkSync(fullPath)), workspaceRootReal)) {
          rejectedSymlinks.push(relPosix);
          continue;
        }
        const realPath = fs.realpathSync(fullPath);
        if (!isInsideRoot(realPath, workspaceRootReal)) { rejectedSymlinks.push(relPosix); continue; }
        const stat = fs.statSync(realPath);
        if (stat.isDirectory()) { walk(fullPath, inDocs, visitedDirs); continue; }
        const ext = path.extname(entry.name).toLowerCase();
        if (!stat.isFile() || !(ext === '.md' || ext === '.markdown' || (inDocs && ext === '.txt'))) continue;
        if (stat.size > maxFileBytes) oversize.push(relPosix);
        else if (collected.size >= maxFiles) capped = true;
        else collected.set(relPosix, { relPath: relPosix, realPath, size: stat.size, mtimeMs: Math.trunc(stat.mtimeMs), isDocument: inDocs });
      } catch { /* ignore unreadable or broken internal link */ }
    }
  };

  walk(scanRoot, false, new Set());
  const docsDir = path.join(workspaceRootReal, '.prometheon', 'documents');
  if (fs.existsSync(docsDir)) walk(docsDir, true, new Set());

  const limitsHit = [];
  if (capped) limitsHit.push({ limit: 'max_files', max: maxFiles, message: `Only the first ${maxFiles} files were indexed; raise max_files to index more.` });
  if (oversize.length) limitsHit.push({ limit: 'max_file_kb', max: Math.trunc(maxFileBytes / 1024), skipped_count: oversize.length, skipped: oversize.slice(0, 20), message: `${oversize.length} file(s) over ${Math.trunc(maxFileBytes / 1024)} KB were not indexed; raise max_file_kb to include them.` });
  const files = [...collected.values()].sort((a, b) => a.relPath.localeCompare(b.relPath));
  return { normalizedSubdir, files, rejectedSymlinks, limitsHit };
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
  const [rawLinks, mentionSet] = [[], new Set()];
  for (let i = bodyStart; i < allLines.length; i++) {
    const [line, trimmed] = [allLines[i], allLines[i].trim()];
    if (/^(```|~~~)/.test(trimmed)) { inFence = !inFence; continue; }
    if (inFence) continue;
    if (!headingTitle) headingTitle = line.match(/^#\s+(.+?)\s*$/)?.[1]?.trim() ?? '';
    for (const tm of line.matchAll(/(?:^|[\s(])#([A-Za-z][A-Za-z0-9_/-]{0,63})\b/g)) tagsSet.add(tm[1].toLowerCase());
    if (isDocument) continue;
    const ctxLine = trimmed.slice(0, 240);
    for (const pm of line.matchAll(MENTION_RE)) mentionSet.add((pm[1] ?? pm[2]).replace(/\.+$/, ''));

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
    raw_links: rawLinks, mentions: [...mentionSet].filter((m) => /\.[A-Za-z0-9]+$/.test(m)).slice(0, 100), outgoing_links: [], backlinks: [],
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

/** Workspace files that the notes mention and that exist, by path (stat only, never read). */
function statPointers(workspaceRootReal, entries) {
  const found = new Map();
  const seen = new Map();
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
  const byNote = new Map();
  for (const [rel, e] of Object.entries(entries)) {
    const folder = path.posix.dirname(rel);
    for (const m of e.note.mentions ?? []) {
      const hit = [folder === '.' ? null : path.posix.join(folder, m), path.posix.normalize(m)].filter(Boolean).map(stat).find(Boolean);
      if (!hit) continue;
      found.set(hit.path, hit);
      byNote.set(rel, [...(byNote.get(rel) ?? []), hit]);
    }
  }
  return { pointers: [...found.values()].sort((a, b) => a.path.localeCompare(b.path)), byNote };
}

function deriveNotes(entries, byNote) {
  const notes = Object.entries(entries).map(([rel, e]) => {
    const { mentions: _mentions, ...note } = e.note;
    const stale = (byNote.get(rel) ?? []).filter((p) => p.mtimeMs > e.mtimeMs);
    if (stale.length) Object.assign(note, { stale: true, stale_since_utc_ms: Math.min(...stale.map((p) => p.mtimeMs)), stale_files: stale.map((p) => ({ path: p.path, changed_at_utc_ms: p.mtimeMs })) });
    return { ...note, outgoing_links: [], backlinks: [] };
  }).sort((a, b) => a.path.length - b.path.length || a.path.localeCompare(b.path));
  for (const src of notes) {
    const seen = new Set();
    for (const link of src.raw_links) {
      const dst = resolveNote(notes, link.target);
      if (!dst || dst.id === src.id || seen.has(dst.id)) continue;
      seen.add(dst.id);
      src.outgoing_links.push({ target_id: dst.id, target_title: dst.title, target_path: dst.path, label: link.label, line: link.line });
      dst.backlinks.push({ source_id: src.id, source_title: src.title, source_path: src.path, label: link.label, line: link.line });
    }
    for (const p of byNote.get(src.path) ?? []) {
      if (!seen.has(`file:${p.path}`)) {
        seen.add(`file:${p.path}`);
        src.outgoing_links.push({ kind: 'documents', target_id: `file:${p.path}`, target_title: p.path, target_path: p.path, label: p.path, line: '' });
      }
    }
    delete src.raw_links;
  }
  return notes.sort((a, b) => a.path.localeCompare(b.path));
}

function buildExcerpt(note, terms) {
  const lines = note.body.split('\n').map((l) => l.trim()).filter((l) => l && !l.startsWith('#'));
  const hit = terms.length ? lines.find((l) => terms.some((t) => l.toLowerCase().includes(t))) : undefined;
  const text = (hit ?? lines[0] ?? note.title).replace(/\s+/g, ' ').trim();
  return text.length > 160 ? `${text.slice(0, 157)}...` : text;
}

const staleOf = (n) => (n.stale ? { stale: true, stale_since_utc_ms: n.stale_since_utc_ms, stale_files: n.stale_files } : {});
const summarizeNote = (n, extra = {}) => ({ id: n.id, title: n.title, path: n.path, ...extra, in_links: n.backlinks.length, out_links: n.outgoing_links.length, is_index: n.is_index, ...staleOf(n) });

const unavailable = (message) => Object.assign(new Error(message), { unavailable: true });

export function createKnowledgeSession({ workspaceRoot, pluginDataDir, runId = 'default', settings = {} }) {
  if (!workspaceRoot) throw new Error('PROMETHEON_WORKSPACE_ROOT is required.');
  let workspaceRootReal;
  try { workspaceRootReal = fs.realpathSync(workspaceRoot); } catch { throw unavailable('The workspace folder is missing or unreadable.'); }
  const resolvedDataDir = pluginDataDir ? path.resolve(pluginDataDir) : path.join(workspaceRootReal, '.prometheon', 'plugins', 'knowledge');
  const { noteLimit, notesSubdir, ...limits } = parseSettings(settings);
  const safeRunId = sanitizeRunId(runId);
  const [indexFile, pathFile] = [indexFilePath(resolvedDataDir, workspaceRootReal), path.join(resolvedDataDir, 'paths', `${safeRunId}.json`)];
  let [state, savedSignature, rebuildCount, parsedCount] = [null, null, 0, 0];
  const [openedSet, knowledgePath] = [new Set(), []];

  if (fs.existsSync(pathFile)) {
    try {
      for (const step of JSON.parse(fs.readFileSync(pathFile, 'utf8'))?.steps ?? []) {
        if (step?.note_id) { openedSet.add(step.note_id); knowledgePath.push(step); }
      }
    } catch { /* ignore unreadable trace */ }
  }

  /** Before every tool call: stat the folder, re-parse only files whose hash changed, drop removed ones. */
  const sync = ({ fresh = false } = {}) => {
    let scan;
    try { scan = scanWorkspaceFiles(workspaceRootReal, notesSubdir, limits); } catch (err) { throw unavailable(err.message); }
    const disk = state || fresh ? null : loadIndex(indexFile, workspaceRootReal);
    if (disk) savedSignature = disk.signature;
    const prevEntries = fresh ? {} : (state?.entries ?? disk?.entries ?? {});
    const { entries, parsed, removed } = refreshEntries(scan.files, prevEntries, parseMarkdownNote);
    const { pointers, byNote } = statPointers(workspaceRootReal, entries);
    const signature = signatureOf(scan.normalizedSubdir, scan.files, pointers);
    parsedCount += parsed;
    if (state && state.signature === signature && !fresh) return state.index;
    const index = {
      notes: deriveNotes(entries, byNote), pointers: pointers.length, limits_hit: scan.limitsHit, rejected_symlinks: scan.rejectedSymlinks,
      stats: { files: scan.files.length, parsed, removed },
    };
    state = { entries, signature, index };
    if (signature !== savedSignature || fresh) {
      rebuildCount += 1;
      savedSignature = signature;
      writeJsonAtomic(indexFile, { schema_version: INDEX_SCHEMA_VERSION, workspace_root: workspaceRootReal, notes_subdir: scan.normalizedSubdir, signature, built_at_utc_ms: Date.now(), entries });
    }
    return index;
  };
  const ensureIndex = () => sync();
  const guard = (fn) => (...args) => {
    try { return fn(...args); } catch (err) { if (err?.unavailable) return { status: 'unavailable', message: err.message }; throw err; }
  };
  const withLimits = (index, payload) => (index.limits_hit.length ? { ...payload, limits_hit: index.limits_hit } : payload);
  const notesLeft = () => Math.max(0, noteLimit - openedSet.size);

  const tools = {
    getStats: () => ({ rebuildCount, parsedCount, openedCount: openedSet.size, noteLimit, indexFile, pathFile }),
    reindex() {
      const started = Date.now();
      const index = sync({ fresh: true });
      const notes = index.notes.filter((n) => !n.is_document);
      return {
        status: 'ok', notes: notes.length, documents: index.notes.length - notes.length, links: notes.reduce((sum, n) => sum + n.outgoing_links.length, 0),
        file_pointers: index.pointers, stale_notes: index.notes.filter((n) => n.stale).length, duration_ms: Date.now() - started, limits_hit: index.limits_hit,
      };
    },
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
      return withLimits(index, {
        total_notes: index.notes.length,
        total_links: totalLinks,
        index_notes: index.notes.filter((n) => n.is_index).sort((a, b) => deg(b) - deg(a) || a.path.localeCompare(b.path)).slice(0, 20).map((n) => summarizeNote(n)),
        most_linked_notes: [...index.notes].sort((a, b) => b.backlinks.length - a.backlinks.length || b.outgoing_links.length - a.outgoing_links.length || a.path.localeCompare(b.path)).slice(0, 10).map((n) => summarizeNote(n)),
        top_folders: [...folderCounts.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).slice(0, 10).map(([folder, note_count]) => ({ folder, note_count })),
        top_tags: [...tagCounts.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).slice(0, 15).map(([tag, count]) => ({ tag, count })),
      });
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
      return withLimits(index, { query: qLower, results: scored.slice(0, 8).map(({ note }) => summarizeNote(note, { excerpt: buildExcerpt(note, terms) })) });
    },
    open({ note: noteQuery } = {}) {
      const index = ensureIndex();
      const target = resolveNote(index.notes, String(noteQuery ?? ''));
      if (!target) return { error: 'note_not_found', message: `Note not found: "${String(noteQuery ?? '')}".`, notes_left: notesLeft(), knowledge_path: [...knowledgePath] };
      const formatOpen = (extra = {}) => ({
        id: target.id, title: target.title, path: target.path, content: target.content, tags: target.tags, aliases: target.aliases,
        outgoing_links: target.outgoing_links, backlinks: target.backlinks, ...staleOf(target), ...extra, notes_left: notesLeft(), knowledge_path: [...knowledgePath],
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
  return Object.fromEntries(Object.entries(tools).map(([name, fn]) => [name, name === 'getStats' ? fn : guard(fn)]));
}
