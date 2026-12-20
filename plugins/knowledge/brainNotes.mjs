import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { BRAIN_WRITE_DENIED_MESSAGE, actorFromEnv, isUserActionInvocation, parsePluginGrants, resolvePluginDataDir } from './brainTools.mjs';
import { withFileLock } from './fileLock.mjs';
import { writeJsonAtomic } from './indexStore.mjs';

export const BRAIN_NOTES_SCHEMA_VERSION = 'brain-notes.v1';
export const MAX_NOTE_BYTES = 1024 * 1024;
const [INDEX_START, INDEX_END] = ['<!-- prometheon:brain-index:start -->', '<!-- prometheon:brain-index:end -->'];
const PROVENANCE_KEYS = new Set(['written_by', 'session', 'turn', 'card', 'agent', 'date']);

const defineTool = (name, description, properties, required = []) => ({
  name,
  description,
  inputSchema: { type: 'object', properties, ...(required.length ? { required } : {}), additionalProperties: false },
});

export const BRAIN_NOTE_WRITE_TOOLS = [
  defineTool('brain_write', 'Write or replace a Markdown note (at most 1 MB) inside the Brain notes folder with Prometheon front matter. Requires brain_write grant; never overwrites a user-edited note.', {
    path: { type: 'string', description: 'Safe relative Markdown path inside the Brain notes folder (no .., absolute, hidden, or symlinked segments).' },
    content: { type: 'string', description: 'Full Markdown note content (at most 1 MB UTF-8, replaced whole).' },
    card: { type: 'string', description: 'Optional card id recorded in note front matter when present.' },
  }, ['path', 'content']),
];

export const BRAIN_NOTE_ACTION_TOOLS = [
  defineTool('brain_undo_note', 'Restore the newest write of a Brain note only while the file on disk still matches what that write left.', {
    path: { type: 'string', description: 'Optional relative path of the Brain note whose newest write to undo.' },
    seq: { type: 'integer', minimum: 1, description: 'Optional positive sequence number of the Brain note write to undo.' },
  }),
];

export const BRAIN_NOTE_TOOLS = [...BRAIN_NOTE_WRITE_TOOLS, ...BRAIN_NOTE_ACTION_TOOLS];

export function visibleBrainNoteTools(env = process.env) {
  const grants = parsePluginGrants(env);
  return [...(grants.brain_write ? BRAIN_NOTE_WRITE_TOOLS : []), ...(isUserActionInvocation(env) ? BRAIN_NOTE_ACTION_TOOLS : [])];
}

const sha256 = (data) => crypto.createHash('sha256').update(data).digest('hex');
const fail = (error, message, extra = {}) => ({ ok: false, error, message, ...extra });
const isInsideRoot = (candidate, root) => candidate === root || candidate.startsWith(root + path.sep);
const sanitizeRunId = (raw) => String(raw || 'default').trim().replace(/[^A-Za-z0-9._-]/g, '_').replace(/^\.+/, '').slice(0, 120) || 'default';
const trimOrNull = (raw) => (typeof raw === 'string' && raw.trim().length > 0 ? raw.trim() : null);
const lstatOrNull = (p) => { try { return fs.lstatSync(p); } catch (err) { if (err?.code === 'ENOENT') return null; throw err; } };
const hasControlChar = (s) => { for (let i = 0; i < s.length; i += 1) if (s.charCodeAt(i) < 32) return true; return false; };
const diskHashOf = (p) => { const st = lstatOrNull(p); return st?.isFile() && !st.isSymbolicLink() ? sha256(fs.readFileSync(p)) : null; };

function writeTextAtomic(filePath, text) {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  const tmpPath = `${filePath}.${process.pid}.${crypto.randomBytes(6).toString('hex')}.tmp`;
  try { fs.writeFileSync(tmpPath, text, 'utf8'); fs.renameSync(tmpPath, filePath); }
  catch (err) { fs.rmSync(tmpPath, { force: true }); throw err; }
}

function checkNoSymlinks(baseDir, segments, allowFileLeaf = true) {
  const baseStat = lstatOrNull(baseDir);
  if (baseStat?.isSymbolicLink()) return fail('symlink_path', 'Brain notes directory may not be a symlink.');
  if (baseStat && !baseStat.isDirectory()) return fail('not_a_directory', 'Brain notes directory path is not a folder.');
  let [cur, deepestExisting] = [baseDir, baseStat ? baseDir : null];
  for (let i = 0; i < segments.length; i += 1) {
    cur = path.join(cur, segments[i]);
    const st = lstatOrNull(cur);
    if (!st) continue;
    if (st.isSymbolicLink()) return fail('symlink_path', `Refusing symlinked path segment "${segments.slice(0, i + 1).join('/')}".`);
    const isLeaf = i === segments.length - 1;
    if ((!isLeaf || !allowFileLeaf) && !st.isDirectory()) return fail('not_a_directory', `"${segments.slice(0, i + 1).join('/')}" is not a directory.`);
    if (isLeaf && allowFileLeaf && st.isDirectory()) return fail('is_a_directory', `Target "${segments.join('/')}" is a directory.`);
    deepestExisting = cur;
  }
  if (baseStat && deepestExisting && !isInsideRoot(fs.realpathSync(deepestExisting), fs.realpathSync(baseDir))) {
    return fail('symlink_path', 'Resolved Brain note path escapes the Brain notes folder.');
  }
  return { ok: true, fullPath: cur };
}

export function validateBrainNotePath(rawPath) {
  if (typeof rawPath !== 'string' || hasControlChar(rawPath)) return fail('invalid_path', 'Note path must be a plain relative path without control characters.');
  const trimmed = rawPath.trim();
  if (!trimmed) return fail('invalid_path', 'Note path is required.');
  if (trimmed.startsWith('/') || trimmed.startsWith('\\') || /^[A-Za-z]:/.test(trimmed)) return fail('absolute_path', `Refusing absolute note path "${rawPath}".`);
  const segments = trimmed.split(/[/\\]/);
  for (const seg of segments) {
    if (!seg) return fail('invalid_path', `Invalid empty segment in note path "${rawPath}".`);
    if (seg === '..') return fail('dotdot_path', `Refusing parent traversal ".." in note path "${rawPath}".`);
    if (seg === '.' || seg.startsWith('.')) return fail('hidden_path', `Refusing hidden path segment "${seg}" in note path "${rawPath}".`);
  }
  const last = segments[segments.length - 1];
  const ext = path.posix.extname(last).toLowerCase();
  if (ext === '') segments[segments.length - 1] = `${last}.md`;
  else if (ext !== '.md' && ext !== '.markdown') return fail('invalid_extension', `Brain notes must be Markdown (.md or .markdown), got "${ext}".`);
  return { ok: true, relPath: segments.join('/'), segments };
}

export function resolveBrainNotesDir({ workspaceRoot, pluginDataDir, brainNotesDir = '' } = {}) {
  const dataDir = path.resolve(pluginDataDir || path.join(workspaceRoot || '.', '.prometheon', 'plugins', 'knowledge'));
  const raw = typeof brainNotesDir === 'string' ? brainNotesDir.trim() : '';
  if (!raw) {
    const defaultDir = path.join(dataDir, 'notes');
    const st = lstatOrNull(defaultDir);
    if (st?.isSymbolicLink()) return fail('symlink_path', 'Default Brain notes folder may not be a symlink.');
    if (st && !st.isDirectory()) return fail('not_a_directory', 'Default Brain notes path is not a folder.');
    return { ok: true, notesRoot: defaultDir, relativeToWorkspace: null, isCustom: false };
  }
  if (hasControlChar(raw) || raw.startsWith('/') || raw.startsWith('\\') || /^[A-Za-z]:/.test(raw)) {
    return fail('invalid_brain_notes_dir', `Invalid brain_notes_dir "${brainNotesDir}": must be a safe workspace-relative folder.`);
  }
  const segments = raw.replace(/[/\\]+$/, '').split(/[/\\]/);
  if (!segments.length || segments.some((s) => !s || s === '.' || s === '..' || s.startsWith('.'))) {
    return fail('invalid_brain_notes_dir', `Invalid brain_notes_dir "${brainNotesDir}": dot, dot-dot, empty, and hidden segments are refused.`);
  }
  if (!workspaceRoot) return fail('missing_workspace', 'PROMETHEON_WORKSPACE_ROOT is required when brain_notes_dir is set.');
  let wsReal;
  try { wsReal = fs.realpathSync(workspaceRoot); } catch { return fail('missing_workspace', 'Workspace folder is missing or unreadable.'); }
  const check = checkNoSymlinks(wsReal, segments, false);
  return check.ok ? { ok: true, notesRoot: check.fullPath, relativeToWorkspace: segments.join('/'), isCustom: true } : fail('invalid_brain_notes_dir', check.message);
}

const yamlScalar = (val) => {
  const clean = String(val).replace(/[\r\n]+/g, ' ').trim();
  return /[:#[\]{}&*!|>'"%@`,?]|^\s|\s$/.test(clean) || clean === '' ? JSON.stringify(clean) : clean;
};

export function renderNoteWithFrontmatter(rawContent, { session, turn, card, agent, date }) {
  const lines = String(rawContent).replace(/\r\n/g, '\n').split('\n');
  let bodyStart = 0;
  const preservedFm = [];
  if (lines[0]?.trim() === '---') {
    const endIdx = lines.findIndex((l, idx) => idx > 0 && (l.trim() === '---' || l.trim() === '...'));
    if (endIdx > 0) {
      bodyStart = endIdx + 1;
      let skip = false;
      for (let i = 1; i < endIdx; i += 1) {
        const kv = lines[i].match(/^([A-Za-z0-9_-]+)\s*:/);
        if (kv) { skip = PROVENANCE_KEYS.has(kv[1].toLowerCase()); if (!skip) preservedFm.push(lines[i]); }
        else if (!skip) preservedFm.push(lines[i]);
      }
    }
  }
  const fm = [
    '---', 'written_by: prometheon', `session: ${yamlScalar(session || 'unknown')}`, `turn: ${yamlScalar(turn || 'unknown')}`,
    ...(card ? [`card: ${yamlScalar(card)}`] : []), `agent: ${yamlScalar(agent || 'unknown')}`, `date: ${date}`, ...preservedFm, '---',
  ];
  const body = lines.slice(bodyStart).join('\n').replace(/^\n+/, '');
  return `${fm.join('\n')}\n\n${body}${body.endsWith('\n') || !body ? '' : '\n'}`;
}

const emptyJournal = () => ({ schema_version: BRAIN_NOTES_SCHEMA_VERSION, last_seq: 0, entries: [] });

function readJournalFile(journalFile) {
  let raw;
  try { raw = fs.readFileSync(journalFile, 'utf8'); } catch (err) { if (err?.code === 'ENOENT') return emptyJournal(); throw err; }
  const parsed = JSON.parse(raw);
  if (parsed?.schema_version !== BRAIN_NOTES_SCHEMA_VERSION || !Number.isInteger(parsed.last_seq) || !Array.isArray(parsed.entries)) {
    throw new Error(`Invalid Brain notes journal schema in "${journalFile}".`);
  }
  return parsed;
}

const latestActiveEntry = (entries, relPath) => {
  for (let i = entries.length - 1; i >= 0; i -= 1) if (entries[i].status === 'committed' && !entries[i].undone && entries[i].path === relPath) return entries[i];
  return null;
};

const extractNoteTitle = (relPath, content) => {
  const m = String(content).match(/^title\s*:\s*(.+)$/m) ?? String(content).match(/^#\s+(.+?)\s*$/m);
  return m ? m[1].trim().replace(/^(['"])(.*)\1$/, '$2') : path.posix.basename(relPath, path.posix.extname(relPath));
};

function allocateSiblingPath(notesRoot, relPath) {
  const [dir, ext] = [path.posix.dirname(relPath), path.posix.extname(relPath)];
  const stem = path.posix.basename(relPath, ext);
  for (let n = 1; n <= 10_000; n += 1) {
    const candidateRel = dir === '.' ? `${stem}-update-${n}${ext}` : `${dir}/${stem}-update-${n}${ext}`;
    const candidateAbs = path.join(notesRoot, ...candidateRel.split('/'));
    if (lstatOrNull(candidateAbs) === null) return { relPath: candidateRel, absPath: candidateAbs };
  }
  throw new Error(`Could not allocate sibling note path beside "${relPath}".`);
}

function updateIndexAndLog(notesRoot, journal, event, isoDate) {
  const [indexPath, logPath] = [path.join(notesRoot, 'Index.md'), path.join(notesRoot, 'Log.md')];
  const [idxStat, logStat] = [lstatOrNull(indexPath), lstatOrNull(logPath)];
  if (idxStat?.isSymbolicLink() || logStat?.isSymbolicLink()) return;

  const activeByPath = new Map();
  for (const e of journal.entries) if (e.status === 'committed' && !e.undone) activeByPath.set(e.path, e);
  const listLines = [...activeByPath.values()].sort((a, b) => a.path.localeCompare(b.path)).map((e) => {
    const link = `[${e.title || e.path}](${e.path})`;
    return e.redirected_from ? `- ${link} — update beside [${e.redirected_from}](${e.redirected_from})` : `- ${link}`;
  });
  const block = `${INDEX_START}\n${listLines.length ? listLines.join('\n') : '_No Brain notes yet._'}\n${INDEX_END}`;
  if (!idxStat) {
    writeTextAtomic(indexPath, `---\nwritten_by: prometheon\ntitle: Brain Index\ntags: [index]\ndate: ${isoDate}\n---\n\n# Brain Index\n\n${block}\n`);
  } else if (idxStat.isFile()) {
    const prev = fs.readFileSync(indexPath, 'utf8');
    const [sIdx, eIdx] = [prev.indexOf(INDEX_START), prev.indexOf(INDEX_END)];
    writeTextAtomic(indexPath, sIdx !== -1 && eIdx > sIdx ? `${prev.slice(0, sIdx)}${block}${prev.slice(eIdx + INDEX_END.length)}` : `${prev.trimEnd()}\n\n${block}\n`);
  }

  const line = event.op === 'write'
    ? `- ${isoDate} — write [${event.entry.path}](${event.entry.path})${event.entry.redirected_from ? ` (beside ${event.entry.redirected_from})` : ''} · seq=#${event.entry.seq} session=${event.entry.provenance.session} turn=${event.entry.provenance.turn}${event.entry.provenance.card ? ` card=${event.entry.provenance.card}` : ''} agent=${event.entry.provenance.agent}`
    : `- ${isoDate} — undo [${event.entry.path}](${event.entry.path}) · seq=#${event.entry.seq}`;
  if (!logStat) writeTextAtomic(logPath, `---\nwritten_by: prometheon\ntitle: Brain Log\ndate: ${isoDate}\n---\n\n# Brain Log\n\n${line}\n`);
  else if (logStat.isFile()) writeTextAtomic(logPath, `${fs.readFileSync(logPath, 'utf8').trimEnd()}\n${line}\n`);
}

function reconcilePendingEntries(journal, notesRoot, nowMs) {
  let changed = false;
  const entries = journal.entries.map((entry) => {
    if (entry.status === 'pending') {
      changed = true;
      const hash = diskHashOf(path.join(notesRoot, ...entry.path.split('/')));
      return hash === entry.content_hash
        ? { ...entry, status: 'committed', committed_at_utc_ms: nowMs, recovered: true }
        : { ...entry, status: 'aborted', aborted_at_utc_ms: nowMs, abort_reason: 'crash_before_rename' };
    }
    if (entry.undo_pending) {
      changed = true;
      const abs = path.join(notesRoot, ...entry.path.split('/'));
      const landed = entry.existed_before ? diskHashOf(abs) === entry.previous_hash : lstatOrNull(abs) === null;
      const { undo_pending: _drop, ...rest } = entry;
      return landed ? { ...rest, undone: true, undone_at_utc_ms: nowMs, recovered: true } : rest;
    }
    return entry;
  });
  return { changed, journal: changed ? { ...journal, entries } : journal };
}

function appendNoteWriteTrace(pluginDataDir, runId, entry) {
  const safeRunId = sanitizeRunId(runId);
  const tracePath = path.join(pluginDataDir, 'paths', `${safeRunId}.json`);
  let base = null;
  if (fs.existsSync(tracePath)) {
    try { const parsed = JSON.parse(fs.readFileSync(tracePath, 'utf8')); if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) base = parsed; } catch { /* ignore */ }
  }
  base ??= { schema_version: 1, plugin_id: 'knowledge', run_id: safeRunId, queries: [], entry_points_offered: [], steps: [], links_offered_not_followed: [], fallbacks: [] };
  const summary = {
    seq: entry.seq, path: entry.path, requested_path: entry.requested_path,
    ...(entry.redirected_from ? { redirected_from: entry.redirected_from } : {}),
    content_hash: entry.content_hash, at_utc_ms: entry.written_at_utc_ms, provenance: entry.provenance, actor: entry.actor,
  };
  writeJsonAtomic(tracePath, { ...base, updated_at_utc_ms: entry.written_at_utc_ms, brain_note_writes: [...(Array.isArray(base.brain_note_writes) ? base.brain_note_writes : []), summary] });
}

export function createBrainNotesStore({ workspaceRoot, pluginDataDir, brainNotesDir = '', lockOptions = {} } = {}) {
  const dataDir = path.resolve(pluginDataDir || path.join(workspaceRoot || '.', '.prometheon', 'plugins', 'knowledge'));
  const journalDir = path.join(dataDir, 'notes');
  const paths = { journalDir, journalFile: path.join(journalDir, 'journal.json'), lockFile: path.join(journalDir, 'notes.lock') };
  const resolveDir = () => resolveBrainNotesDir({ workspaceRoot, pluginDataDir: dataDir, brainNotesDir });

  return {
    paths,
    resolveDir,
    readJournal: () => readJournalFile(paths.journalFile),
    writeNote({ path: rawPath, content, card, actor = { kind: 'agent' }, nowMs = Date.now(), hooks } = {}) {
      if (typeof content !== 'string') return fail('invalid_content', 'Note content must be a string.');
      const rawBytes = Buffer.byteLength(content, 'utf8');
      if (rawBytes > MAX_NOTE_BYTES) return fail('note_too_large', `Note content is ${rawBytes} bytes (limit ${MAX_NOTE_BYTES} bytes / 1 MB).`, { bytes: rawBytes, max_bytes: MAX_NOTE_BYTES });
      const pathCheck = validateBrainNotePath(rawPath);
      if (!pathCheck.ok) return pathCheck;
      const dirRes = resolveDir();
      if (!dirRes.ok) return dirRes;

      return withFileLock(paths.lockFile, () => {
        const rec = reconcilePendingEntries(readJournalFile(paths.journalFile), dirRes.notesRoot, nowMs);
        const journal = rec.journal;
        if (rec.changed) writeJsonAtomic(paths.journalFile, journal);
        const symCheck = checkNoSymlinks(dirRes.notesRoot, pathCheck.segments, true);
        if (!symCheck.ok) return symCheck;

        let [targetRel, targetAbs, redirectedFrom, existedBefore, previousHash, previousContent] = [pathCheck.relPath, symCheck.fullPath, null, false, null, null];
        if (lstatOrNull(targetAbs)) {
          const diskBytes = fs.readFileSync(targetAbs);
          const diskHash = sha256(diskBytes);
          const latest = latestActiveEntry(journal.entries, targetRel);
          if (latest && latest.content_hash === diskHash) {
            [existedBefore, previousHash, previousContent] = [true, diskHash, diskBytes.toString('utf8')];
          } else {
            const sib = allocateSiblingPath(dirRes.notesRoot, targetRel);
            [redirectedFrom, targetRel, targetAbs] = [targetRel, sib.relPath, sib.absPath];
          }
        }

        const isoDate = new Date(Math.trunc(nowMs)).toISOString();
        const provenance = {
          written_by: 'prometheon', session: trimOrNull(actor?.session_id) || 'unknown', turn: trimOrNull(actor?.turn_id) || 'unknown',
          ...(trimOrNull(card) ? { card: trimOrNull(card) } : {}), agent: trimOrNull(actor?.agent_id) || 'unknown', date: isoDate,
        };
        const rendered = renderNoteWithFrontmatter(content, provenance);
        const bytes = Buffer.byteLength(rendered, 'utf8');
        if (bytes > MAX_NOTE_BYTES) return fail('note_too_large', `Rendered note is ${bytes} bytes (limit ${MAX_NOTE_BYTES} bytes / 1 MB).`, { bytes, max_bytes: MAX_NOTE_BYTES });

        const seq = journal.last_seq + 1;
        const entry = {
          seq, status: 'pending', path: targetRel, requested_path: pathCheck.relPath, redirected_from: redirectedFrom,
          title: extractNoteTitle(targetRel, rendered), content_hash: sha256(Buffer.from(rendered, 'utf8')), bytes,
          existed_before: existedBefore, previous_hash: previousHash, previous_content: previousContent,
          written_at_utc_ms: Math.trunc(nowMs), provenance, actor, undone: false,
        };

        writeJsonAtomic(paths.journalFile, { schema_version: BRAIN_NOTES_SCHEMA_VERSION, last_seq: seq, entries: [...journal.entries, entry] });
        hooks?.afterRecordIntent?.(entry);
        writeTextAtomic(targetAbs, rendered);
        hooks?.afterRename?.(entry);
        const committed = { ...entry, status: 'committed', committed_at_utc_ms: Math.trunc(nowMs) };
        const committedJournal = { schema_version: BRAIN_NOTES_SCHEMA_VERSION, last_seq: seq, entries: [...journal.entries, committed] };
        writeJsonAtomic(paths.journalFile, committedJournal);
        updateIndexAndLog(dirRes.notesRoot, committedJournal, { op: 'write', entry: committed }, isoDate);
        return { ok: true, entry: committed, notes_root: dirRes.notesRoot, redirected: redirectedFrom !== null, ...(redirectedFrom ? { reason: 'user_edited' } : {}) };
      }, lockOptions);
    },
    undoNote({ path: rawPath, seq, actor = { kind: 'user' }, nowMs = Date.now(), hooks } = {}) {
      if (rawPath === undefined && seq === undefined) return fail('missing_target', 'Undo requires a note path or sequence number.');
      let normPath;
      if (rawPath !== undefined) { const check = validateBrainNotePath(rawPath); if (!check.ok) return check; normPath = check.relPath; }
      if (seq !== undefined && (!Number.isInteger(seq) || seq <= 0)) return fail('invalid_seq', 'Sequence number must be a positive integer.');
      const dirRes = resolveDir();
      if (!dirRes.ok) return dirRes;

      return withFileLock(paths.lockFile, () => {
        const rec = reconcilePendingEntries(readJournalFile(paths.journalFile), dirRes.notesRoot, nowMs);
        const journal = rec.journal;
        if (rec.changed) writeJsonAtomic(paths.journalFile, journal);

        let targetIdx = -1;
        if (seq !== undefined) {
          targetIdx = journal.entries.findIndex((e) => e.seq === seq && e.status === 'committed');
          if (targetIdx === -1 || (normPath !== undefined && journal.entries[targetIdx].path !== normPath)) return fail('entry_not_found', `Brain note write #${seq} was not found.`);
          if (journal.entries[targetIdx].undone) return fail('already_undone', `Brain note write #${seq} is already undone.`);
        } else {
          for (let i = journal.entries.length - 1; i >= 0; i -= 1) if (journal.entries[i].status === 'committed' && !journal.entries[i].undone && journal.entries[i].path === normPath) { targetIdx = i; break; }
          if (targetIdx === -1) return fail('nothing_to_undo', `No active Brain note write to undo for "${normPath}".`);
        }

        const target = journal.entries[targetIdx];
        const newer = journal.entries.find((e) => e.seq > target.seq && e.status === 'committed' && !e.undone && e.path === target.path);
        if (newer) return fail('newer_write_exists', `Cannot undo write #${target.seq} for "${target.path}" because a newer write (#${newer.seq}) exists.`, { latest_seq: newer.seq });

        const symCheck = checkNoSymlinks(dirRes.notesRoot, target.path.split('/'), true);
        if (!symCheck.ok) return symCheck;
        if (diskHashOf(symCheck.fullPath) !== target.content_hash) {
          return fail('note_modified_externally', `Cannot undo "${target.path}" because the file on disk no longer matches what write #${target.seq} left.`);
        }

        const isoDate = new Date(Math.trunc(nowMs)).toISOString();
        writeJsonAtomic(paths.journalFile, { ...journal, entries: journal.entries.map((e, i) => (i === targetIdx ? { ...e, undo_pending: true } : e)) });
        hooks?.afterRecordUndoIntent?.(target);
        if (target.existed_before && typeof target.previous_content === 'string') writeTextAtomic(symCheck.fullPath, target.previous_content);
        else fs.unlinkSync(symCheck.fullPath);
        const undoSeq = journal.last_seq + 1;
        const undoneEntry = { ...target, undone: true, undone_at_utc_ms: Math.trunc(nowMs), undone_seq: undoSeq, undone_by: actor };
        const committedJournal = { schema_version: BRAIN_NOTES_SCHEMA_VERSION, last_seq: undoSeq, entries: journal.entries.map((e, i) => (i === targetIdx ? undoneEntry : e)) };
        writeJsonAtomic(paths.journalFile, committedJournal);
        updateIndexAndLog(dirRes.notesRoot, committedJournal, { op: 'undo', entry: undoneEntry }, isoDate);
        return { ok: true, path: target.path, seq: target.seq, undone_seq: undoSeq, restored_previous: target.existed_before, removed: !target.existed_before };
      }, lockOptions);
    },
  };
}

export function createBrainNoteToolHandlers(env = process.env, { onTraceUpdated } = {}) {
  const [grants, userAction] = [parsePluginGrants(env), isUserActionInvocation(env)];
  let [store, dataDir] = [null, null];
  const getStore = () => {
    if (!store) {
      dataDir = resolvePluginDataDir(env);
      let brainNotesDir = '';
      try { brainNotesDir = String(JSON.parse(env?.PROMETHEON_PLUGIN_SETTINGS_JSON || '{}')?.brain_notes_dir ?? '').trim(); } catch { /* ignore */ }
      store = createBrainNotesStore({ workspaceRoot: env?.PROMETHEON_WORKSPACE_ROOT, pluginDataDir: dataDir, brainNotesDir });
    }
    return store;
  };
  const deniedWrite = () => (grants.brain_write ? null : fail('brain_write_denied', BRAIN_WRITE_DENIED_MESSAGE));
  const deniedUndo = () => (userAction || grants.brain_write ? null : fail('brain_write_denied', BRAIN_WRITE_DENIED_MESSAGE));

  return {
    brain_write(args = {}) {
      const denied = deniedWrite();
      if (denied) return denied;
      const res = getStore().writeNote({ path: args.path, content: args.content, card: trimOrNull(args.card) ?? trimOrNull(env?.PROMETHEON_CARD_ID), actor: actorFromEnv(env), nowMs: Date.now() });
      if (!res.ok) return res;
      appendNoteWriteTrace(dataDir, env?.PROMETHEON_RUN_ID || 'default', res.entry);
      onTraceUpdated?.();
      return {
        ok: true, path: res.entry.path, requested_path: res.entry.requested_path, seq: res.entry.seq,
        content_hash: res.entry.content_hash, bytes: res.entry.bytes, provenance: res.entry.provenance,
        redirected: res.redirected, ...(res.redirected ? { reason: res.reason } : {}),
      };
    },
    brain_undo_note(args = {}) {
      const denied = deniedUndo();
      if (denied) return denied;
      const notePath = args.path == null || args.path === '' ? undefined : args.path;
      const seq = args.seq == null ? undefined : args.seq;
      return getStore().undoNote({ ...(notePath !== undefined ? { path: notePath } : {}), ...(seq !== undefined ? { seq } : {}), actor: actorFromEnv(env, { defaultKind: userAction ? 'user' : 'agent' }), nowMs: Date.now() });
    },
  };
}
