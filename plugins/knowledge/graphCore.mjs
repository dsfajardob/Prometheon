import fs from 'node:fs';
import path from 'node:path';
import { chunkMarkdown } from './chunking.mjs';
import { DEFAULT_EMBEDDINGS_ENV, readEnvValue, resolveEnvVarName } from './embeddingsClient.mjs';
import { indexFilePath, loadIndex, refreshEntries, signatureOf, writeJsonAtomic, INDEX_SCHEMA_VERSION } from './indexStore.mjs';
import { estimateTokens, findShortestPaths, rankNeighbors, rankSearch, readNoteSection } from './ranking.mjs';
import { collectionName, DEFAULT_VECTOR_URL_ENV, loadVectorManifest, vectorManifestPath } from './vectorStore.mjs';

export const MAX_NOTES = 5_000;
export const MAX_FILE_BYTES = 200 * 1024;
export const DEFAULT_TOKEN_BUDGET = 12_000;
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
    tokenBudget: clamp(parsed.token_budget, DEFAULT_TOKEN_BUDGET, 500, 200_000),
    notesSubdir: parsed.notes_subdir == null ? '.' : String(parsed.notes_subdir),
    brainNotesDir: parsed.brain_notes_dir == null ? '' : String(parsed.brain_notes_dir).trim(),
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
  const { maxFiles = MAX_NOTES, maxFileBytes = MAX_FILE_BYTES, ignoreGlobs = '', brainNotesDir = '', pluginDataDir = null } = limits;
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

  const walk = (dirPath, inDocs, visitedDirs, boundaryReal = workspaceRootReal, relBase = null) => {
    if (capped || !fs.existsSync(dirPath)) return;
    let dirReal;
    try { dirReal = fs.realpathSync(dirPath); } catch { return; }
    if (!isInsideRoot(dirReal, boundaryReal)) { rejectedSymlinks.push(toPosix(path.relative(workspaceRootReal, dirPath))); return; }
    if (visitedDirs.has(dirReal)) return;
    visitedDirs.add(dirReal);

    for (const entry of fs.readdirSync(dirPath, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
      if (capped) break;
      if (!inDocs && SKIPPED_DIRS.has(entry.name)) continue;
      const fullPath = path.join(dirPath, entry.name);
      const relPosix = relBase
        ? toPosix(path.posix.join(relBase, toPosix(path.relative(boundaryReal, fullPath))))
        : toPosix(path.relative(workspaceRootReal, fullPath));
      if (isIgnored(relPosix, entry.name)) continue;
      try {
        if (entry.isSymbolicLink() && !isInsideRoot(path.resolve(dirPath, fs.readlinkSync(fullPath)), boundaryReal)) {
          rejectedSymlinks.push(relPosix);
          continue;
        }
        const realPath = fs.realpathSync(fullPath);
        if (!isInsideRoot(realPath, boundaryReal)) { rejectedSymlinks.push(relPosix); continue; }
        const stat = fs.statSync(realPath);
        if (stat.isDirectory()) { walk(fullPath, inDocs, visitedDirs, boundaryReal, relBase); continue; }
        const ext = path.extname(entry.name).toLowerCase();
        if (!stat.isFile() || !(ext === '.md' || ext === '.markdown' || (inDocs && ext === '.txt'))) continue;
        if (stat.size > maxFileBytes) oversize.push(relPosix);
        else if (collected.size >= maxFiles) capped = true;
        else collected.set(relPosix, { relPath: relPosix, realPath, size: stat.size, mtimeMs: Math.trunc(stat.mtimeMs), isDocument: inDocs });
      } catch { /* ignore unreadable or broken internal link */ }
    }
  };

  const visited = new Set();
  walk(scanRoot, false, visited);
  const docsDir = path.join(workspaceRootReal, '.prometheon', 'documents');
  if (fs.existsSync(docsDir)) walk(docsDir, true, new Set());
  const rawBrain = typeof brainNotesDir === 'string' ? brainNotesDir.trim() : '';
  if (rawBrain) {
    const segs = rawBrain.replace(/[/\\]+$/, '').split(/[/\\]/);
    let hasCtrl = false;
    for (let i = 0; i < rawBrain.length; i += 1) if (rawBrain.charCodeAt(i) < 32) hasCtrl = true;
    const safe = !hasCtrl && !rawBrain.startsWith('/') && !rawBrain.startsWith('\\') && !/^[A-Za-z]:/.test(rawBrain)
      && segs.length > 0 && segs.every((s) => s && s !== '.' && s !== '..' && !s.startsWith('.'));
    if (safe) {
      const brainDir = path.join(workspaceRootReal, ...segs);
      if (fs.existsSync(brainDir)) walk(brainDir, false, visited);
    }
  } else {
    const defaultBrainDir = pluginDataDir
      ? path.join(path.resolve(pluginDataDir), 'notes')
      : path.join(workspaceRootReal, '.prometheon', 'plugins', 'knowledge', 'notes');
    if (fs.existsSync(defaultBrainDir)) {
      try {
        if (fs.lstatSync(defaultBrainDir).isSymbolicLink()) {
          rejectedSymlinks.push('.prometheon/plugins/knowledge/notes');
        } else {
          const brainReal = fs.realpathSync(defaultBrainDir);
          if (isInsideRoot(brainReal, workspaceRootReal)) walk(defaultBrainDir, false, visited);
          else walk(defaultBrainDir, false, visited, brainReal, '.prometheon/plugins/knowledge/notes');
        }
      } catch { /* ignore unreadable brain notes dir */ }
    }
  }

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
      const [cleanRaw, headingRaw] = targetAndHeading.split('#');
      const cleanTarget = cleanRaw.trim();
      const section = headingRaw?.trim() || undefined;
      if (cleanTarget) rawLinks.push({ target: cleanTarget, ...(section ? { section } : {}), label: (displayRaw ?? cleanTarget).trim(), line: ctxLine });
    }
    for (const mm of line.matchAll(/(?<!!)\[([^\]]+)\]\(([^)]+)\)/g)) {
      const label = mm[1].trim();
      const rawHref = mm[2].trim().replace(/\s+(['"]).*\1$/, '').replace(/^<|>$/g, '').trim();
      if (!rawHref || rawHref.startsWith('#') || rawHref.startsWith('/') || /^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(rawHref)) continue;
      const [hrefNoHash, hashRaw] = rawHref.split('#');
      const hrefClean = hrefNoHash.split('?')[0];
      const section = hashRaw?.trim() || undefined;
      if (!hrefClean) continue;
      let decoded = hrefClean;
      try { decoded = decodeURIComponent(hrefClean); } catch { /* raw */ }
      if (NON_NOTE_EXTS.has(path.posix.extname(decoded).toLowerCase())) continue;
      const joined = path.posix.normalize(folder === '.' ? decoded : `${folder}/${decoded}`);
      if (!joined.startsWith('..') && !joined.startsWith('/')) rawLinks.push({ target: joined, ...(section ? { section } : {}), label: label || joined, line: ctxLine });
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
  const unresolvedLinks = [];
  for (const src of notes) {
    const seen = new Set();
    const seenUnresolved = new Set();
    const pointerPaths = new Set((byNote.get(src.path) ?? []).map((p) => p.path));
    for (const link of src.raw_links) {
      const dst = resolveNote(notes, link.target);
      if (!dst) {
        if (!pointerPaths.has(link.target) && !seenUnresolved.has(link.target)) {
          seenUnresolved.add(link.target);
          unresolvedLinks.push({ from_path: src.path, target: link.target });
        }
        continue;
      }
      if (dst.id === src.id || seen.has(dst.id)) continue;
      seen.add(dst.id);
      src.outgoing_links.push({ target_id: dst.id, target_title: dst.title, target_path: dst.path, ...(link.section ? { target_section: link.section } : {}), label: link.label, line: link.line });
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
  unresolvedLinks.sort((a, b) => a.from_path.localeCompare(b.from_path) || a.target.localeCompare(b.target));
  return { notes: notes.sort((a, b) => a.path.localeCompare(b.path)), unresolvedLinks };
}

function computeVectorStatus(workspaceRootReal, dataDir, rawSettings, entries, env) {
  const raw = typeof rawSettings === 'string' && rawSettings.trim() ? (() => { try { return JSON.parse(rawSettings); } catch { return {}; } })() : (rawSettings && typeof rawSettings === 'object' ? rawSettings : {});
  const vectorConfigured = raw.vector_store === 'qdrant' || raw.vector_store === 'chroma';
  if (!vectorConfigured) return { mode: 'graph', vector_configured: false, vector_status: { ok: true } };
  const urlVar = resolveEnvVarName(raw.embeddings_url_env, DEFAULT_EMBEDDINGS_ENV.url);
  if (!urlVar || !readEnvValue(env, urlVar)) return { mode: 'graph_and_vectors', vector_configured: true, vector_status: { ok: false, reason: `Environment variable ${urlVar || 'embeddings_url_env'} is not set.` } };
  const modelVar = resolveEnvVarName(raw.embeddings_model_env, DEFAULT_EMBEDDINGS_ENV.model);
  const model = modelVar ? readEnvValue(env, modelVar) : '';
  if (!modelVar || !model) return { mode: 'graph_and_vectors', vector_configured: true, vector_status: { ok: false, reason: `Environment variable ${modelVar || 'embeddings_model_env'} is not set.` } };
  const vecVar = resolveEnvVarName(raw.vector_url_env, DEFAULT_VECTOR_URL_ENV);
  if (!vecVar || !readEnvValue(env, vecVar)) return { mode: 'graph_and_vectors', vector_configured: true, vector_status: { ok: false, reason: `Environment variable ${vecVar || 'vector_url_env'} is not set.` } };
  const manifest = loadVectorManifest(vectorManifestPath(dataDir, workspaceRootReal), workspaceRootReal);
  const col = collectionName(workspaceRootReal, model);
  const baseChunks = !manifest || manifest.model !== model || manifest.collection !== col ? {} : manifest.chunks;
  let behindBy = 0;
  for (const relPath of Object.keys(entries)) {
    const note = entries[relPath]?.note;
    if (!note) continue;
    for (const c of chunkMarkdown(relPath, note.content ?? note.body ?? '')) {
      if (baseChunks[c.chunk_id]?.content_hash !== c.content_hash) behindBy += 1;
    }
  }
  if (behindBy > 0) {
    return { mode: 'graph_and_vectors', vector_configured: true, vector_status: { ok: false, reason: `Vector index is behind by ${behindBy} ${behindBy === 1 ? 'chunk' : 'chunks'}.`, behind_by: behindBy } };
  }
  const vecStatusFile = path.join(dataDir, 'vectors', 'status.json');
  if (fs.existsSync(vecStatusFile)) {
    try {
      const rt = JSON.parse(fs.readFileSync(vecStatusFile, 'utf8'));
      const sameTarget = (!rt?.workspace_root || rt.workspace_root === workspaceRootReal)
        && (!rt?.model || rt.model === model)
        && (!rt?.collection || rt.collection === col);
      if (sameTarget && rt?.vector_status?.ok === false) {
        return {
          mode: 'graph_and_vectors',
          vector_configured: true,
          vector_status: {
            ok: false,
            reason: typeof rt.vector_status.reason === 'string' && rt.vector_status.reason ? rt.vector_status.reason : 'Vector search is currently unavailable.',
            behind_by: 0,
          },
        };
      }
    } catch { /* ignore unreadable vector runtime status */ }
  }
  return { mode: 'graph_and_vectors', vector_configured: true, vector_status: { ok: true, behind_by: 0 } };
}

function buildStatusSummary(index, indexedAt, vectorInfo) {
  const tags = new Set();
  let linksCount = 0;
  for (const n of index.notes) {
    linksCount += n.outgoing_links.length;
    for (const t of n.tags) tags.add(t);
  }
  return {
    schema_version: 1,
    indexed_at_utc_ms: indexedAt,
    notes_count: index.notes.length,
    links_count: linksCount,
    tags_count: tags.size,
    ...vectorInfo,
    unresolved_links: index.unresolved_links,
    orphan_notes: index.notes.filter((n) => !n.is_document && !n.is_index && n.backlinks.length === 0).map((n) => ({ id: n.id, title: n.title, path: n.path })),
    stale_notes: index.notes.filter((n) => n.stale).map((n) => ({ id: n.id, title: n.title, path: n.path, stale_files: n.stale_files ?? [] })),
    notes: index.notes.map((n) => ({
      id: n.id, title: n.title, path: n.path, tags: n.tags,
      outgoing_links: n.outgoing_links.map((l) => ({ target_id: l.target_id, target_title: l.target_title, target_path: l.target_path, ...(l.kind ? { kind: l.kind } : {}), label: l.label })),
      backlinks: n.backlinks.map((l) => ({ source_id: l.source_id, source_title: l.source_title, source_path: l.source_path, label: l.label })),
    })),
  };
}

export function splitNoteAndSection(noteQuery, explicitSection) {
  const raw = String(noteQuery ?? '').trim();
  const hashIdx = raw.indexOf('#');
  const notePart = hashIdx === -1 ? raw : raw.slice(0, hashIdx).trim();
  const hashSection = hashIdx === -1 ? '' : raw.slice(hashIdx + 1).trim();
  const section = explicitSection != null && String(explicitSection).trim() ? String(explicitSection).trim() : (hashSection || null);
  return { notePart, section };
}

const staleOf = (n) => (n.stale ? { stale: true, stale_since_utc_ms: n.stale_since_utc_ms, stale_files: n.stale_files } : {});
const summarizeNote = (n, extra = {}) => ({ id: n.id, title: n.title, path: n.path, ...extra, in_links: n.backlinks.length, out_links: n.outgoing_links.length, is_index: n.is_index, ...staleOf(n) });
const describeEdge = (a, b) => {
  const out = a.outgoing_links.some((l) => l.target_id === b.id);
  const inc = b.outgoing_links.some((l) => l.target_id === a.id);
  return out && inc ? 'bidirectional' : out ? 'outgoing' : 'incoming';
};

const unavailable = (message) => Object.assign(new Error(message), { unavailable: true });

export function createKnowledgeSession({ workspaceRoot, pluginDataDir, runId = 'default', settings = {}, env = process.env }) {
  if (!workspaceRoot) throw new Error('PROMETHEON_WORKSPACE_ROOT is required.');
  let workspaceRootReal;
  try { workspaceRootReal = fs.realpathSync(workspaceRoot); } catch { throw unavailable('The workspace folder is missing or unreadable.'); }
  const resolvedDataDir = pluginDataDir ? path.resolve(pluginDataDir) : path.join(workspaceRootReal, '.prometheon', 'plugins', 'knowledge');
  const { noteLimit, tokenBudget, notesSubdir, ...limits } = parseSettings(settings);
  const safeRunId = sanitizeRunId(runId);
  const [indexFile, statusFile, pathFile] = [indexFilePath(resolvedDataDir, workspaceRootReal), path.join(resolvedDataDir, 'status.json'), path.join(resolvedDataDir, 'paths', `${safeRunId}.json`)];
  let [state, savedSignature, rebuildCount, parsedCount, tokensUsed] = [null, null, 0, 0, 0];
  const [openedSet, knowledgePath, queries, entryPointsOffered, offeredLinks, fallbacks, recordedLimits] = [new Set(), [], [], [], new Map(), [], new Set()];

  if (fs.existsSync(pathFile)) {
    try {
      const saved = JSON.parse(fs.readFileSync(pathFile, 'utf8'));
      for (const step of saved?.steps ?? []) {
        if (step?.note_id) { openedSet.add(step.note_id); knowledgePath.push(step); }
      }
      if (Number.isFinite(saved?.budget_used?.tokens_used)) tokensUsed = saved.budget_used.tokens_used;
      else if (Number.isFinite(saved?.tokens_used)) tokensUsed = saved.tokens_used;
      for (const q of saved?.queries ?? []) queries.push(q);
      for (const ep of saved?.entry_points_offered ?? []) entryPointsOffered.push(ep);
      for (const l of saved?.links_offered_not_followed ?? []) if (l?.from_note && l?.to_note) offeredLinks.set(`${l.from_note}->${l.to_note}`, l);
      for (const fb of saved?.fallbacks ?? []) fallbacks.push(fb);
    } catch { /* ignore unreadable trace */ }
  }

  /** Before every tool call: stat the folder, re-parse only files whose hash changed, drop removed ones. */
  const sync = ({ fresh = false } = {}) => {
    let scan;
    try { scan = scanWorkspaceFiles(workspaceRootReal, notesSubdir, { ...limits, pluginDataDir: resolvedDataDir }); } catch (err) { throw unavailable(err.message); }
    const disk = state || fresh ? null : loadIndex(indexFile, workspaceRootReal);
    if (disk) savedSignature = disk.signature;
    const prevEntries = fresh ? {} : (state?.entries ?? disk?.entries ?? {});
    const { entries, parsed, removed } = refreshEntries(scan.files, prevEntries, parseMarkdownNote);
    const { pointers, byNote } = statPointers(workspaceRootReal, entries);
    const signature = signatureOf(scan.normalizedSubdir, scan.files, pointers);
    parsedCount += parsed;
    if (state && state.signature === signature && !fresh) return state.index;
    const { notes, unresolvedLinks } = deriveNotes(entries, byNote);
    const index = {
      notes, unresolved_links: unresolvedLinks, pointers: pointers.length, limits_hit: scan.limitsHit, rejected_symlinks: scan.rejectedSymlinks,
      stats: { files: scan.files.length, parsed, removed },
    };
    state = { entries, signature, index };
    const builtAt = Date.now();
    if (signature !== savedSignature || fresh) {
      rebuildCount += 1;
      savedSignature = signature;
      writeJsonAtomic(indexFile, { schema_version: INDEX_SCHEMA_VERSION, workspace_root: workspaceRootReal, notes_subdir: scan.normalizedSubdir, signature, built_at_utc_ms: builtAt, entries });
      writeJsonAtomic(statusFile, buildStatusSummary(index, builtAt, computeVectorStatus(workspaceRootReal, resolvedDataDir, settings, entries, env)));
    } else if (!fs.existsSync(statusFile)) {
      writeJsonAtomic(statusFile, buildStatusSummary(index, builtAt, computeVectorStatus(workspaceRootReal, resolvedDataDir, settings, entries, env)));
    }
    return index;
  };
  const ensureIndex = () => sync();
  const guard = (fn) => (...args) => {
    try { return fn(...args); } catch (err) { if (err?.unavailable) return { status: 'unavailable', message: err.message }; throw err; }
  };
  const withLimits = (index, payload) => (index.limits_hit.length ? { ...payload, limits_hit: index.limits_hit } : payload);
  const notesLeft = () => Math.max(0, noteLimit - openedSet.size);
  const tokensLeft = () => Math.max(0, tokenBudget - tokensUsed);
  const budgetFields = () => ({ notes_left: notesLeft(), tokens_left: tokensLeft(), tokens_estimated: true });
  const recordFallback = (kind, reason, detail = null) => {
    fallbacks.push({ kind, reason, ...(detail ? { detail } : {}), at_utc_ms: Date.now() });
  };
  const recordIndexLimits = (index) => {
    for (const lim of index.limits_hit) {
      if (!recordedLimits.has(lim.limit)) {
        recordedLimits.add(lim.limit);
        recordFallback('index_limit', lim.message, { limit: lim.limit, max: lim.max });
      }
    }
  };
  const recordOfferedLink = (fromNote, toNote, toPath, label) => {
    const key = `${fromNote}->${toNote}`;
    if (!offeredLinks.has(key)) offeredLinks.set(key, { from_note: fromNote, to_note: toNote, to_path: toPath, label });
  };
  const saveTrace = () => {
    let disk = null;
    if (fs.existsSync(pathFile)) {
      try { disk = JSON.parse(fs.readFileSync(pathFile, 'utf8')); } catch { disk = null; }
    }
    const mergedFallbacks = [...fallbacks];
    const seenFb = new Set(mergedFallbacks.map((fb) => `${fb?.kind}|${fb?.reason}|${fb?.at_utc_ms}`));
    for (const fb of Array.isArray(disk?.fallbacks) ? disk.fallbacks : []) {
      const k = `${fb?.kind}|${fb?.reason}|${fb?.at_utc_ms}`;
      if (!seenFb.has(k)) { seenFb.add(k); mergedFallbacks.push(fb); }
    }
    const unfollowed = [...offeredLinks.values()]
      .filter((l) => !openedSet.has(l.to_note))
      .sort((a, b) => a.from_note.localeCompare(b.from_note) || a.to_note.localeCompare(b.to_note));
    writeJsonAtomic(pathFile, {
      schema_version: 1, plugin_id: 'knowledge', run_id: safeRunId, note_limit: noteLimit, token_budget: tokenBudget,
      notes_opened: openedSet.size, notes_left: notesLeft(), tokens_used: tokensUsed, tokens_left: tokensLeft(), tokens_estimated: true,
      updated_at_utc_ms: Date.now(), queries, entry_points_offered: entryPointsOffered, steps: knowledgePath,
      links_offered_not_followed: unfollowed,
      budget_used: {
        notes_used: openedSet.size, note_limit: noteLimit, notes_left: notesLeft(),
        tokens_used: tokensUsed, token_budget: tokenBudget, tokens_left: tokensLeft(), tokens_estimated: true,
      },
      ...(disk?.pinned_context !== undefined ? { pinned_context: disk.pinned_context } : {}),
      ...(Array.isArray(disk?.pinned_contexts) ? { pinned_contexts: disk.pinned_contexts } : {}),
      ...(Array.isArray(disk?.brain_writes) ? { brain_writes: disk.brain_writes } : {}),
      ...(Array.isArray(disk?.brain_note_writes) ? { brain_note_writes: disk.brain_note_writes } : {}),
      fallbacks: mergedFallbacks,
    });
  };

  const tools = {
    getStats: () => ({ rebuildCount, parsedCount, openedCount: openedSet.size, noteLimit, tokensUsed, tokenBudget, indexFile, pathFile }),
    reconcileTraceFromDisk() {
      if (!fs.existsSync(pathFile)) return;
      try {
        const saved = JSON.parse(fs.readFileSync(pathFile, 'utf8'));
        if (Array.isArray(saved?.queries)) { queries.length = 0; queries.push(...saved.queries); }
        if (Array.isArray(saved?.entry_points_offered)) { entryPointsOffered.length = 0; entryPointsOffered.push(...saved.entry_points_offered); }
        if (Array.isArray(saved?.fallbacks)) { fallbacks.length = 0; fallbacks.push(...saved.fallbacks); }
      } catch { /* ignore unreadable trace */ }
    },
    reindex() {
      const started = Date.now();
      const index = sync({ fresh: true });
      const notes = index.notes.filter((n) => !n.is_document);
      return {
        status: 'ok', notes: notes.length, documents: index.notes.length - notes.length, links: notes.reduce((sum, n) => sum + n.outgoing_links.length, 0),
        file_pointers: index.pointers, stale_notes: index.notes.filter((n) => n.stale).length, duration_ms: Date.now() - started, limits_hit: index.limits_hit, ...budgetFields(),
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
        ...budgetFields(),
      });
    },
    search({ query } = {}) {
      const index = ensureIndex();
      const qLower = String(query ?? '').trim().toLowerCase();
      const results = rankSearch(index.notes, query, 8);
      if (qLower) {
        queries.push({ query: qLower, result_count: results.length, at_utc_ms: Date.now() });
        for (const r of results) entryPointsOffered.push({ query: qLower, id: r.id, location: r.location, score: r.score, how_reached: r.how_reached });
        if (!results.length) recordFallback('empty_search', `No notes matched "${qLower}".`, { query: qLower });
        recordIndexLimits(index);
        saveTrace();
      }
      return withLimits(index, { query: qLower, results, ...budgetFields() });
    },
    open({ note: noteQuery, section: sectionArg } = {}) {
      const index = ensureIndex();
      const { notePart, section } = splitNoteAndSection(noteQuery, sectionArg);
      const target = resolveNote(index.notes, notePart);
      if (!target) {
        recordFallback('note_not_found', `Note not found: "${String(noteQuery ?? '')}".`, { note: String(noteQuery ?? '') });
        saveTrace();
        return { error: 'note_not_found', message: `Note not found: "${String(noteQuery ?? '')}".`, ...budgetFields(), knowledge_path: [...knowledgePath] };
      }
      let sec = null;
      if (section) {
        sec = readNoteSection(target.content, section);
        if (!sec.found) {
          recordFallback('section_not_found', `Section "${section}" not found in "${target.path}".`, { note: target.id, section });
          saveTrace();
          return {
            error: 'section_not_found', message: `Section "${section}" not found in "${target.path}".`, id: target.id, title: target.title, path: target.path,
            available_sections: sec.available_sections, ...budgetFields(), knowledge_path: [...knowledgePath],
          };
        }
      }
      const bodyContent = sec ? sec.content : target.content;
      const sectionFields = sec ? { section: sec.section, section_level: sec.section_level, section_line: sec.section_line, outline: sec.outline } : {};
      const formatOpen = (extra = {}) => ({
        id: target.id, title: target.title, path: target.path, content: bodyContent, ...sectionFields, tags: target.tags, aliases: target.aliases,
        outgoing_links: target.outgoing_links, backlinks: target.backlinks, ...staleOf(target), ...extra,
        ...(notesLeft() === 0 || tokensLeft() === 0 ? { budget_notice: 'Budget is at zero. Answer now with what you have gathered and state what was not found.' } : {}),
        ...budgetFields(), knowledge_path: [...knowledgePath],
      });
      if (openedSet.has(target.id)) return formatOpen({ reopened: true, tokens_cost: 0 });
      if (notesLeft() <= 0) {
        recordFallback('note_budget_exhausted', `Note budget exhausted (${noteLimit}/${noteLimit}).`, { requested_note: target.id });
        saveTrace();
        return {
          error: 'note_budget_exhausted', budget_exhausted: true, exhausted_budget: 'notes', ...budgetFields(), knowledge_path: [...knowledgePath],
          message: `Note budget exhausted (${noteLimit}/${noteLimit} distinct notes opened). Answer now with what you have gathered and state what was not found.`,
        };
      }
      if (tokensLeft() <= 0) {
        recordFallback('token_budget_exhausted', `Estimated token budget exhausted (${tokensUsed}/${tokenBudget}).`, { requested_note: target.id });
        saveTrace();
        return {
          error: 'token_budget_exhausted', budget_exhausted: true, exhausted_budget: 'tokens', ...budgetFields(), knowledge_path: [...knowledgePath],
          message: `Estimated token budget exhausted (${tokensUsed}/${tokenBudget} estimated tokens used). Answer now with what you have gathered and state what was not found.`,
        };
      }
      const byId = new Map(index.notes.map((n) => [n.id, n]));
      let [viaNote, viaLink] = [null, null];
      for (let i = knowledgePath.length - 1; i >= 0; i--) {
        const prev = byId.get(knowledgePath[i].note_id);
        const matched = prev?.outgoing_links.find((l) => l.target_id === target.id) ?? (prev ? target.outgoing_links.find((l) => l.target_id === prev.id) : undefined);
        if (matched && prev) { viaNote = prev.id; viaLink = matched.line || matched.label; break; }
      }
      const tokenCost = estimateTokens(bodyContent);
      openedSet.add(target.id);
      tokensUsed += tokenCost;
      knowledgePath.push({
        step: knowledgePath.length + 1, note_id: target.id, title: target.title, path: target.path,
        ...(sec ? { section: sec.section } : {}), via_note: viaNote, via_link: viaLink, tokens_cost: tokenCost, opened_at_utc_ms: Date.now(),
      });
      for (const l of target.outgoing_links) if (byId.has(l.target_id)) recordOfferedLink(target.id, l.target_id, l.target_path, l.label);
      recordIndexLimits(index);
      saveTrace();
      return formatOpen({ tokens_cost: tokenCost });
    },
    neighbors({ note: noteQuery, depth = 1 } = {}) {
      const index = ensureIndex();
      const center = resolveNote(index.notes, String(noteQuery ?? ''));
      if (!center) {
        recordFallback('note_not_found', `Note not found: "${String(noteQuery ?? '')}".`, { note: String(noteQuery ?? '') });
        saveTrace();
        return { error: 'note_not_found', message: `Note not found: "${String(noteQuery ?? '')}".`, ...budgetFields() };
      }
      const clampedDepth = depth === 2 ? 2 : 1;
      const { hop_1, hop_2 } = rankNeighbors(index.notes, center, openedSet, clampedDepth);
      for (const h of hop_1) recordOfferedLink(center.id, h.id, h.path, h.reason);
      saveTrace();
      return { note: { id: center.id, title: center.title, path: center.path }, depth: clampedDepth, hop_1, hop_2, ...budgetFields() };
    },
    trace({ from, to } = {}) {
      const index = ensureIndex();
      const [fromNote, toNote] = [resolveNote(index.notes, String(from ?? '')), resolveNote(index.notes, String(to ?? ''))];
      if (!fromNote || !toNote) {
        const missing = !fromNote ? String(from ?? '') : String(to ?? '');
        recordFallback('note_not_found', `Note not found: "${missing}".`, { from: String(from ?? ''), to: String(to ?? '') });
        saveTrace();
        return { error: 'note_not_found', message: `Note not found: "${missing}".`, ...budgetFields() };
      }
      const byId = new Map(index.notes.map((n) => [n.id, n]));
      const rawPaths = findShortestPaths(index.notes, fromNote.id, toNote.id, 3);
      if (!rawPaths.length) {
        recordFallback('no_path_found', `No link path between "${fromNote.id}" and "${toNote.id}".`, { from: fromNote.id, to: toNote.id });
        saveTrace();
      }
      const paths = rawPaths.map((ids) => ids.map((id, i) => {
        const n = byId.get(id);
        return { id: n.id, title: n.title, path: n.path, ...(i > 0 ? { via: describeEdge(byId.get(ids[i - 1]), n) } : {}) };
      }));
      return {
        from: { id: fromNote.id, title: fromNote.title, path: fromNote.path },
        to: { id: toNote.id, title: toNote.title, path: toNote.path },
        shortest_hops: rawPaths.length ? rawPaths[0].length - 1 : null,
        paths,
        ...budgetFields(),
      };
    },
  };
  return Object.fromEntries(Object.entries(tools).map(([name, fn]) => [name, name === 'getStats' ? fn : guard(fn)]));
}
