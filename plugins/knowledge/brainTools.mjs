import fs from 'node:fs';
import path from 'node:path';
import { brainStatePaths, createBrainStateStore, matchesPrefix, validateStateName } from './brainState.mjs';
import { writeJsonAtomic } from './indexStore.mjs';

export const BRAIN_WRITE_DENIED_MESSAGE = 'This agent may not write to the Brain.';
export const KNOWLEDGE_DISABLED_MESSAGE = 'Knowledge access is disabled for this agent.';

const defineTool = (name, description, properties, required = []) => ({
  name,
  description,
  inputSchema: { type: 'object', properties, ...(required.length ? { required } : {}), additionalProperties: false },
});

export const BRAIN_READ_TOOLS = [
  defineTool('brain_get', 'Read one named JSON value from the workspace Brain state.', {
    name: { type: 'string', description: 'Dot-separated Brain state name (1 to 5 lowercase/digit/underscore parts).' },
  }, ['name']),
  defineTool('brain_list', 'List current Brain state values, optionally filtered by a dot-separated prefix (matches the prefix itself and names beneath it).', {
    prefix: { type: 'string', description: 'Optional dot-separated prefix; matches the prefix itself and dotted descendants.' },
  }),
  defineTool('brain_history', 'Read Brain state change history newest first, optionally filtered by name or prefix and capped by limit.', {
    name: { type: 'string', description: 'Optional exact Brain state name to filter history.' },
    prefix: { type: 'string', description: 'Optional dot-separated prefix to filter history (includes the prefix itself).' },
    limit: { type: 'integer', minimum: 1, maximum: 500, description: 'Optional maximum number of entries to return (newest first).' },
  }),
];

export const BRAIN_WRITE_TOOLS = [
  defineTool('brain_set', 'Write a named JSON value (up to 256 KB UTF-8) to the workspace Brain state. Requires the brain_write grant.', {
    name: { type: 'string', description: 'Dot-separated Brain state name (1 to 5 lowercase/digit/underscore parts).' },
    value: { description: 'JSON value to store (at most 256 KB UTF-8).' },
  }, ['name', 'value']),
];

export const BRAIN_ACTION_TOOLS = [
  defineTool('brain_undo', 'Undo the newest active Brain state write for a name or sequence number; refused when a newer change exists.', {
    name: { type: 'string', description: 'Optional Brain state name whose newest active write to undo.' },
    seq: { type: 'integer', minimum: 1, description: 'Optional positive sequence number of the write to undo.' },
  }),
  defineTool('brain_clear', 'Clear Brain state values matching one exact name or one non-empty prefix (clearing all state is refused). Confirmation required.', {
    name: { type: 'string', description: 'Optional exact Brain state name to clear.' },
    prefix: { type: 'string', description: 'Optional non-empty dot-separated prefix to clear (includes the prefix itself).' },
  }),
];

export const BRAIN_STATE_TOOLS = [...BRAIN_READ_TOOLS, ...BRAIN_WRITE_TOOLS, ...BRAIN_ACTION_TOOLS];

const sanitizeRunId = (raw) => String(raw || 'default').trim().replace(/[^A-Za-z0-9._-]/g, '_').replace(/^\.+/, '').slice(0, 120) || 'default';
const trimOrNull = (raw) => (typeof raw === 'string' && raw.trim().length > 0 ? raw.trim() : null);

export function parsePluginGrants(env = process.env) {
  const raw = env?.PROMETHEON_PLUGIN_GRANTS_JSON;
  if (typeof raw !== 'string' || !raw.trim()) return { knowledge_enabled: true, brain_write: false };
  try {
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return { knowledge_enabled: true, brain_write: false };
    return { knowledge_enabled: parsed.knowledge_enabled !== false, brain_write: parsed.brain_write === true };
  } catch {
    return { knowledge_enabled: true, brain_write: false };
  }
}

export function isUserActionInvocation(env = process.env) {
  const kind = trimOrNull(env?.PROMETHEON_INVOCATION_KIND);
  return kind === 'user_action' || kind === 'action';
}

export function visibleBrainTools(env = process.env) {
  const grants = parsePluginGrants(env);
  const userAction = isUserActionInvocation(env);
  const tools = [];
  if (grants.knowledge_enabled) tools.push(...BRAIN_READ_TOOLS);
  if (grants.brain_write) tools.push(...BRAIN_WRITE_TOOLS);
  if (userAction) tools.push(...BRAIN_ACTION_TOOLS);
  return tools;
}

export function resolvePluginDataDir(env = process.env) {
  const explicit = trimOrNull(env?.PROMETHEON_PLUGIN_DATA_DIR);
  if (explicit) return path.resolve(explicit);
  const ws = trimOrNull(env?.PROMETHEON_WORKSPACE_ROOT);
  if (ws) {
    let realWs = path.resolve(ws);
    try { realWs = fs.realpathSync(ws); } catch { /* fall back to resolved path */ }
    return path.join(realWs, '.prometheon', 'plugins', 'knowledge');
  }
  throw new Error('PROMETHEON_PLUGIN_DATA_DIR or PROMETHEON_WORKSPACE_ROOT is required for Brain state.');
}

export function actorFromEnv(env = process.env, { defaultKind = 'agent' } = {}) {
  const actor = { kind: isUserActionInvocation(env) ? 'user' : defaultKind };
  const map = [
    ['session_id', 'PROMETHEON_SESSION_ID'],
    ['turn_id', 'PROMETHEON_TURN_ID'],
    ['node_id', 'PROMETHEON_NODE_ID'],
    ['agent_id', 'PROMETHEON_AGENT_ID'],
    ['run_id', 'PROMETHEON_RUN_ID'],
  ];
  for (const [field, envKey] of map) {
    const val = trimOrNull(env?.[envKey]);
    if (val) actor[field] = val;
  }
  const rawAttempt = trimOrNull(env?.PROMETHEON_ATTEMPT);
  if (rawAttempt && /^\d+$/.test(rawAttempt)) actor.attempt = Number.parseInt(rawAttempt, 10);
  return actor;
}

function appendBrainWriteTrace(pluginDataDir, runId, entry, replacedSeq) {
  const safeRunId = sanitizeRunId(runId);
  const tracePath = path.join(pluginDataDir, 'paths', `${safeRunId}.json`);
  let existing = null;
  if (fs.existsSync(tracePath)) {
    try {
      const parsed = JSON.parse(fs.readFileSync(tracePath, 'utf8'));
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) existing = parsed;
    } catch { /* recreate cleanly on corrupt trace */ }
  }
  const base = existing ?? {
    schema_version: 1,
    plugin_id: 'knowledge',
    run_id: safeRunId,
    queries: [],
    entry_points_offered: [],
    steps: [],
    links_offered_not_followed: [],
    fallbacks: [],
  };
  const a = entry.actor ?? {};
  const writeSummary = {
    seq: entry.seq,
    name: entry.name,
    at_utc_ms: entry.written_at_utc_ms,
    ...(replacedSeq !== null ? { replaced_seq: replacedSeq } : {}),
    ...(a.session_id ? { session_id: a.session_id } : {}),
    ...(a.turn_id ? { turn_id: a.turn_id } : {}),
    ...(a.node_id ? { node_id: a.node_id } : {}),
    ...(a.agent_id ? { agent_id: a.agent_id } : {}),
    ...(a.run_id ? { run_id: a.run_id } : {}),
    ...(a.attempt !== undefined ? { attempt: a.attempt } : {}),
    actor: a,
  };
  const prevWrites = Array.isArray(base.brain_writes) ? base.brain_writes : [];
  writeJsonAtomic(tracePath, { ...base, updated_at_utc_ms: entry.written_at_utc_ms, brain_writes: [...prevWrites, writeSummary] });
}

const entryMatchesName = (e, name) => (e.op === 'write'
  ? e.name === name
  : e.op === 'clear' && (e.scope?.name === name || (typeof e.scope?.prefix === 'string' && matchesPrefix(name, e.scope.prefix)) || (Array.isArray(e.cleared_names) && e.cleared_names.includes(name))));

const entryMatchesPrefix = (e, prefix) => (e.op === 'write'
  ? matchesPrefix(e.name, prefix)
  : e.op === 'clear' && (Array.isArray(e.cleared_names) && e.cleared_names.some((n) => matchesPrefix(n, prefix))));

export function createBrainToolHandlers(env = process.env, { onTraceUpdated } = {}) {
  const grants = parsePluginGrants(env);
  const userAction = isUserActionInvocation(env);
  let store = null;
  let dataDir = null;
  const getStore = () => {
    if (!store) {
      dataDir = resolvePluginDataDir(env);
      brainStatePaths(dataDir);
      store = createBrainStateStore(dataDir);
    }
    return store;
  };
  const requireRead = () => (grants.knowledge_enabled || userAction ? null : { ok: false, error: 'knowledge_disabled', message: KNOWLEDGE_DISABLED_MESSAGE });
  const requireWrite = () => (grants.brain_write ? null : { ok: false, error: 'brain_write_denied', message: BRAIN_WRITE_DENIED_MESSAGE });
  const requireActionOrWrite = () => (userAction || grants.brain_write ? null : { ok: false, error: 'brain_write_denied', message: BRAIN_WRITE_DENIED_MESSAGE });

  return {
    brain_get(args = {}) {
      const denied = requireRead();
      if (denied) return denied;
      const res = getStore().get(args.name);
      if (!res.ok) return res;
      if (!res.entry) return { ok: true, name: res.name, found: false, value: null };
      return {
        ok: true, name: res.name, found: true, value: res.entry.value,
        seq: res.entry.seq, written_at_utc_ms: res.entry.written_at_utc_ms, actor: res.entry.actor,
      };
    },
    brain_list(args = {}) {
      const denied = requireRead();
      if (denied) return denied;
      const prefix = args.prefix === undefined || args.prefix === null || args.prefix === '' ? undefined : args.prefix;
      const res = getStore().list({ prefix });
      if (!res.ok) return res;
      const items = Object.entries(res.values).map(([name, e]) => ({
        name, value: e.value, seq: e.seq, written_at_utc_ms: e.written_at_utc_ms, actor: e.actor,
      }));
      return { ok: true, ...(prefix !== undefined ? { prefix } : {}), last_seq: res.last_seq, count: items.length, items, values: res.values };
    },
    brain_history(args = {}) {
      const denied = requireRead();
      if (denied) return denied;
      const name = args.name === undefined || args.name === null || args.name === '' ? undefined : args.name;
      const prefix = args.prefix === undefined || args.prefix === null || args.prefix === '' ? undefined : args.prefix;
      if (name !== undefined) { const check = validateStateName(name); if (!check.ok) return check; }
      if (prefix !== undefined) { const check = validateStateName(prefix); if (!check.ok) return check; }
      if (args.limit !== undefined && (!Number.isInteger(args.limit) || args.limit < 1)) {
        return { ok: false, error: 'invalid_limit', message: 'limit must be a positive integer.' };
      }
      const history = getStore().readHistory();
      const filtered = [...history.entries]
        .filter((e) => (name === undefined || entryMatchesName(e, name)) && (prefix === undefined || entryMatchesPrefix(e, prefix)))
        .sort((a, b) => b.seq - a.seq);
      const entries = args.limit !== undefined ? filtered.slice(0, args.limit) : filtered;
      return { ok: true, last_seq: history.last_seq, total: filtered.length, entries };
    },
    brain_set(args = {}) {
      const denied = requireWrite();
      if (denied) return denied;
      const res = getStore().write({ name: args.name, value: args.value, actor: actorFromEnv(env), nowMs: Date.now() });
      if (!res.ok) return res;
      appendBrainWriteTrace(dataDir, env?.PROMETHEON_RUN_ID || 'default', res.entry, res.replaced_seq);
      onTraceUpdated?.();
      return {
        ok: true, name: res.entry.name, value: res.entry.value, seq: res.entry.seq,
        written_at_utc_ms: res.entry.written_at_utc_ms, actor: res.entry.actor,
        ...(res.replaced_seq !== null ? { replaced_seq: res.replaced_seq } : {}),
      };
    },
    brain_undo(args = {}) {
      const denied = requireActionOrWrite();
      if (denied) return denied;
      const name = args.name === undefined || args.name === null || args.name === '' ? undefined : args.name;
      const seq = args.seq === undefined || args.seq === null ? undefined : args.seq;
      const actor = actorFromEnv(env, { defaultKind: userAction ? 'user' : 'agent' });
      const res = getStore().undo({ ...(name !== undefined ? { name } : {}), ...(seq !== undefined ? { seq } : {}), actor, nowMs: Date.now() });
      if (!res.ok) return res;
      return { ok: true, name: res.name, undone: res.undone, restored: res.restored, last_seq: res.snapshot.last_seq };
    },
    brain_clear(args = {}) {
      const denied = requireActionOrWrite();
      if (denied) return denied;
      const actor = actorFromEnv(env, { defaultKind: userAction ? 'user' : 'agent' });
      const res = getStore().clear({ name: args.name, prefix: args.prefix, actor, nowMs: Date.now() });
      if (!res.ok) return res;
      return {
        ok: true, scope: res.scope, cleared_names: res.cleared_names, cleared_count: res.cleared_names.length,
        seq: res.entry?.seq ?? null, last_seq: res.snapshot.last_seq,
      };
    },
  };
}
