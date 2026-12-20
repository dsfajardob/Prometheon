import fs from 'node:fs';
import path from 'node:path';
import { withFileLock } from './fileLock.mjs';
import { writeJsonAtomic } from './indexStore.mjs';

/**
 * Brain state storage (`schema_version: "brain-state.v1"`) under `${PROMETHEON_PLUGIN_DATA_DIR}/brain/`:
 * - `state.lock`: lockfile held across sequence allocation, log update and atomic snapshot rebuild.
 * - `history.json`: `{ schema_version: "brain-state.v1", last_seq: number, entries: HistoryEntry[] }`
 *   - write: `{ seq, op: "write", name, value, written_at_utc_ms, actor, undone, replaced_seq?, undone_at_utc_ms?, undone_seq?, undone_by? }`
 *   - clear: `{ seq, op: "clear", scope: { name } | { prefix }, cleared_names: string[], written_at_utc_ms, actor }`
 * - `state.json`: `{ schema_version: "brain-state.v1", last_seq: number, updated_at_utc_ms: number | null, values: Record<string, { value, seq, written_at_utc_ms, actor }> }`
 */
export const BRAIN_STATE_SCHEMA_VERSION = 'brain-state.v1';
export const MAX_VALUE_BYTES = 256 * 1024;
export const MAX_NAME_PARTS = 5;

const STATE_NAME_RE = /^[a-z0-9_]+(?:\.[a-z0-9_]+){0,4}$/;
const ACTOR_FIELDS = ['session_id', 'run_id', 'node_id', 'agent_id', 'turn_id', 'label'];
const cmpText = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
const fail = (error, message, extra = {}) => ({ ok: false, error, message, ...extra });

export function validateStateName(name) {
  return typeof name === 'string' && STATE_NAME_RE.test(name)
    ? { ok: true, name }
    : fail('invalid_name', 'Brain state name must have 1 to 5 dot-separated parts of lowercase letters, digits and underscores.');
}

export function validateStateValue(value) {
  if (value === undefined) return fail('invalid_value', 'Brain state value must be valid JSON.');
  let serialized;
  try { serialized = JSON.stringify(value); } catch { return fail('invalid_value', 'Brain state value must be JSON-serializable.'); }
  if (typeof serialized !== 'string') return fail('invalid_value', 'Brain state value must be valid JSON.');
  const bytes = Buffer.byteLength(serialized, 'utf8');
  if (bytes > MAX_VALUE_BYTES) {
    return fail('value_too_large', `Brain state value is ${bytes} bytes (limit ${MAX_VALUE_BYTES} bytes / 256 KB); a larger value belongs in a file whose path goes into the state.`, { bytes, max_bytes: MAX_VALUE_BYTES });
  }
  return { ok: true, value: JSON.parse(serialized), bytes };
}

export const matchesPrefix = (name, prefix) => typeof name === 'string' && typeof prefix === 'string' && prefix.length > 0 && (name === prefix || name.startsWith(`${prefix}.`));

export function validateClearScope(scope) {
  const emptyMsg = 'Clear requires a non-empty name or prefix; clearing all Brain state is refused.';
  if (!scope || typeof scope !== 'object') return fail('empty_clear_scope', emptyMsg);
  const hasName = scope.name !== undefined && scope.name !== null && !(typeof scope.name === 'string' && scope.name.trim() === '');
  const hasPrefix = scope.prefix !== undefined && scope.prefix !== null && !(typeof scope.prefix === 'string' && scope.prefix.trim() === '');
  if (!hasName && !hasPrefix) return fail('empty_clear_scope', emptyMsg);
  if (hasName && hasPrefix) return fail('ambiguous_clear_scope', 'Specify either name or prefix to clear, not both.');
  const check = validateStateName(hasName ? scope.name : scope.prefix);
  return check.ok ? { ok: true, scope: hasName ? { name: check.name } : { prefix: check.name } } : check;
}

function normalizeActor(raw) {
  if (!raw || typeof raw !== 'object') return { kind: 'user' };
  const hasRun = typeof raw.run_id === 'string' && raw.run_id.length > 0;
  const kind = raw.kind === 'agent' || raw.kind === 'user' || raw.kind === 'system' ? raw.kind : (hasRun ? 'agent' : 'user');
  const actor = { kind };
  for (const key of ACTOR_FIELDS) { if (typeof raw[key] === 'string' && raw[key].length > 0) actor[key] = raw[key]; }
  if (Number.isInteger(raw.attempt) && raw.attempt >= 0) actor.attempt = raw.attempt;
  return actor;
}

const clearAffectsName = (scope, name) => Boolean(scope && typeof scope === 'object') && (
  typeof scope.name === 'string' ? name === scope.name : (typeof scope.prefix === 'string' && matchesPrefix(name, scope.prefix))
);

export const emptyHistory = () => ({ schema_version: BRAIN_STATE_SCHEMA_VERSION, last_seq: 0, entries: [] });

/** Pure fold: derive `brain/state.json` snapshot solely from sequence-ordered history entries. */
export function deriveSnapshot(history) {
  const current = new Map();
  let updatedAt = null;
  const bumpTime = (ts) => { if (typeof ts === 'number') updatedAt = updatedAt === null ? ts : Math.max(updatedAt, ts); };
  for (const entry of [...history.entries].sort((a, b) => a.seq - b.seq)) {
    bumpTime(entry.written_at_utc_ms);
    bumpTime(entry.undone_at_utc_ms);
    if (entry.op === 'write' && !entry.undone) {
      current.set(entry.name, { value: entry.value, seq: entry.seq, written_at_utc_ms: entry.written_at_utc_ms, actor: entry.actor });
    } else if (entry.op === 'clear') {
      for (const key of [...current.keys()]) { if (clearAffectsName(entry.scope, key)) current.delete(key); }
    }
  }
  const values = {};
  for (const key of [...current.keys()].sort(cmpText)) values[key] = current.get(key);
  return { schema_version: BRAIN_STATE_SCHEMA_VERSION, last_seq: history.last_seq, updated_at_utc_ms: updatedAt, values };
}

/** Pure write transition: allocates next `seq` and replaces earlier active write on `(name, run_id, node_id, attempt)`. */
export function applyWrite(history, { name, value, actor: rawActor, nowMs = Date.now() }) {
  const nameCheck = validateStateName(name);
  if (!nameCheck.ok) return nameCheck;
  const valCheck = validateStateValue(value);
  if (!valCheck.ok) return valCheck;

  const actor = normalizeActor(rawActor);
  const seq = history.last_seq + 1;
  const canReplace = typeof actor.run_id === 'string' && typeof actor.node_id === 'string' && Number.isInteger(actor.attempt);
  let replacedSeq = null;
  const kept = [];
  for (const entry of history.entries) {
    if (canReplace && entry.op === 'write' && !entry.undone && entry.name === nameCheck.name
      && entry.actor?.run_id === actor.run_id && entry.actor?.node_id === actor.node_id && entry.actor?.attempt === actor.attempt) {
      replacedSeq = entry.seq;
      continue;
    }
    kept.push(entry);
  }
  const entry = {
    seq, op: 'write', name: nameCheck.name, value: valCheck.value, written_at_utc_ms: Math.trunc(nowMs), actor, undone: false,
    ...(replacedSeq !== null ? { replaced_seq: replacedSeq } : {}),
  };
  const nextHistory = { schema_version: BRAIN_STATE_SCHEMA_VERSION, last_seq: seq, entries: [...kept, entry] };
  return { ok: true, entry, replaced_seq: replacedSeq, history: nextHistory, snapshot: deriveSnapshot(nextHistory) };
}

/** Pure undo transition: marks the newest active write undone; refuses when a newer write or clear exists. */
export function applyUndo(history, { name, seq, actor: rawActor, nowMs = Date.now() } = {}) {
  if (name !== undefined) { const check = validateStateName(name); if (!check.ok) return check; }
  if (seq !== undefined && (!Number.isInteger(seq) || seq <= 0)) return fail('invalid_seq', 'Sequence number must be a positive integer.');
  if (name === undefined && seq === undefined) return fail('missing_target', 'Undo requires a state name or sequence number.');

  let targetIdx = -1;
  if (seq !== undefined) {
    targetIdx = history.entries.findIndex((e) => e.seq === seq && e.op === 'write');
    if (targetIdx === -1 || (name !== undefined && history.entries[targetIdx].name !== name)) return fail('entry_not_found', `Write #${seq} was not found.`);
    if (history.entries[targetIdx].undone) return fail('already_undone', `Write #${seq} is already undone.`);
  } else {
    for (let i = history.entries.length - 1; i >= 0; i -= 1) {
      const e = history.entries[i];
      if (e.op === 'clear' && clearAffectsName(e.scope, name)) return fail('nothing_to_undo', `No active write to undo for "${name}".`);
      if (e.op === 'write' && !e.undone && e.name === name) { targetIdx = i; break; }
    }
    if (targetIdx === -1) return fail('nothing_to_undo', `No active write to undo for "${name}".`);
  }

  const target = history.entries[targetIdx];
  const targetName = target.name;
  for (const e of history.entries) {
    if (e.seq <= target.seq) continue;
    if ((e.op === 'write' && !e.undone && e.name === targetName) || (e.op === 'clear' && clearAffectsName(e.scope, targetName))) {
      return fail('newer_write_exists', `Cannot undo write #${target.seq} for "${targetName}" because a newer change (#${e.seq}) exists.`, { latest_seq: e.seq });
    }
  }

  const undoSeq = history.last_seq + 1;
  const undoneEntry = {
    ...target, undone: true, undone_at_utc_ms: Math.trunc(nowMs), undone_seq: undoSeq,
    ...(rawActor !== undefined ? { undone_by: normalizeActor(rawActor) } : {}),
  };
  const nextHistory = { schema_version: BRAIN_STATE_SCHEMA_VERSION, last_seq: undoSeq, entries: history.entries.map((e, i) => (i === targetIdx ? undoneEntry : e)) };
  const snapshot = deriveSnapshot(nextHistory);
  return { ok: true, name: targetName, undone: undoneEntry, restored: snapshot.values[targetName] ?? null, history: nextHistory, snapshot };
}

/** Pure scoped clear transition: removes one exact name or one non-empty prefix, never everything. */
export function applyClear(history, { name, prefix, actor: rawActor, nowMs = Date.now() } = {}) {
  const scopeCheck = validateClearScope({ name, prefix });
  if (!scopeCheck.ok) return scopeCheck;
  const before = deriveSnapshot(history);
  const clearedNames = Object.keys(before.values).filter((k) => clearAffectsName(scopeCheck.scope, k)).sort(cmpText);
  if (clearedNames.length === 0) return { ok: true, scope: scopeCheck.scope, cleared_names: [], entry: null, history, snapshot: before };

  const seq = history.last_seq + 1;
  const entry = { seq, op: 'clear', scope: scopeCheck.scope, cleared_names: clearedNames, written_at_utc_ms: Math.trunc(nowMs), actor: normalizeActor(rawActor) };
  const nextHistory = { schema_version: BRAIN_STATE_SCHEMA_VERSION, last_seq: seq, entries: [...history.entries, entry] };
  return { ok: true, scope: scopeCheck.scope, cleared_names: clearedNames, entry, history: nextHistory, snapshot: deriveSnapshot(nextHistory) };
}

export function brainStatePaths(pluginDataDir) {
  if (typeof pluginDataDir !== 'string' || pluginDataDir.trim().length === 0) throw new Error('pluginDataDir is required for Brain state storage.');
  const dir = path.join(pluginDataDir, 'brain');
  return { dir, lockFile: path.join(dir, 'state.lock'), historyFile: path.join(dir, 'history.json'), snapshotFile: path.join(dir, 'state.json') };
}

function readHistoryFile(historyFile) {
  let raw;
  try { raw = fs.readFileSync(historyFile, 'utf8'); } catch (err) { if (err?.code === 'ENOENT') return emptyHistory(); throw err; }
  const parsed = JSON.parse(raw);
  if (parsed?.schema_version !== BRAIN_STATE_SCHEMA_VERSION || !Number.isInteger(parsed.last_seq) || !Array.isArray(parsed.entries)) {
    throw new Error(`Invalid Brain state history schema in "${historyFile}".`);
  }
  return parsed;
}

function readSnapshotFile(snapshotFile, historyFile) {
  try {
    const parsed = JSON.parse(fs.readFileSync(snapshotFile, 'utf8'));
    if (parsed?.schema_version === BRAIN_STATE_SCHEMA_VERSION && Number.isInteger(parsed.last_seq) && parsed.values && typeof parsed.values === 'object') return parsed;
  } catch (err) { if (err?.code !== 'ENOENT') throw err; }
  return deriveSnapshot(readHistoryFile(historyFile));
}

export function createBrainStateStore(pluginDataDir, lockOptions = {}) {
  const paths = brainStatePaths(pluginDataDir);
  const persist = (history, snapshot) => { writeJsonAtomic(paths.historyFile, history); writeJsonAtomic(paths.snapshotFile, snapshot); };
  return {
    paths,
    readHistory: () => readHistoryFile(paths.historyFile),
    readSnapshot: () => readSnapshotFile(paths.snapshotFile, paths.historyFile),
    get(name) {
      const check = validateStateName(name);
      if (!check.ok) return check;
      return { ok: true, name: check.name, entry: readSnapshotFile(paths.snapshotFile, paths.historyFile).values[check.name] ?? null };
    },
    list({ prefix } = {}) {
      if (prefix !== undefined) { const check = validateStateName(prefix); if (!check.ok) return check; }
      const snapshot = readSnapshotFile(paths.snapshotFile, paths.historyFile);
      const values = {};
      for (const [k, v] of Object.entries(snapshot.values)) { if (prefix === undefined || matchesPrefix(k, prefix)) values[k] = v; }
      return { ok: true, last_seq: snapshot.last_seq, values };
    },
    write(input) {
      const nameCheck = validateStateName(input?.name);
      if (!nameCheck.ok) return nameCheck;
      const valCheck = validateStateValue(input?.value);
      if (!valCheck.ok) return valCheck;
      return withFileLock(paths.lockFile, () => {
        const res = applyWrite(readHistoryFile(paths.historyFile), input);
        if (res.ok) persist(res.history, res.snapshot);
        return res;
      }, lockOptions);
    },
    undo(input = {}) {
      return withFileLock(paths.lockFile, () => {
        const res = applyUndo(readHistoryFile(paths.historyFile), input);
        if (res.ok) persist(res.history, res.snapshot);
        return res;
      }, lockOptions);
    },
    clear(input = {}) {
      const scopeCheck = validateClearScope(input);
      if (!scopeCheck.ok) return scopeCheck;
      return withFileLock(paths.lockFile, () => {
        const res = applyClear(readHistoryFile(paths.historyFile), input);
        if (res.ok && res.entry) persist(res.history, res.snapshot);
        return res;
      }, lockOptions);
    },
  };
}
