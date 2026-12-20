#!/usr/bin/env node
import path from 'node:path';
import { BRAIN_NOTE_TOOLS, createBrainNoteToolHandlers, visibleBrainNoteTools } from './brainNotes.mjs';
import { BRAIN_STATE_TOOLS, createBrainToolHandlers, visibleBrainTools } from './brainTools.mjs';
import { CHECK_TOOLS, keepAsCheck, runChecks } from './checks.mjs';
import { createKnowledgeSession } from './graphCore.mjs';
import { DEFAULT_GROUND_BUDGET_TOKENS, groundKnowledge } from './ground.mjs';
import { buildVectorIndex, parseVectorSettings, searchWithVectors } from './vectorSync.mjs';

const SERVER_INFO = { name: 'prometheon-knowledge', version: '1.0.0' };
const DEFAULT_PROTOCOL_VERSION = '2024-11-05';
const defineTool = (name, description, properties, required = []) => ({
  name,
  description,
  inputSchema: { type: 'object', properties, ...(required.length ? { required } : {}), additionalProperties: false },
});

const BASE_MCP_TOOLS = [
  defineTool('knowledge_reindex', 'Rebuild the knowledge index from scratch (Markdown notes, .prometheon/documents/, file pointers) and return counts, duration_ms and any limits_hit.', {}),
  defineTool('knowledge_build_vector_index', 'User-triggered action: embed all missing or changed note chunks into the configured vector database in bounded batches and return counts.', {
    batch_size: { type: 'integer', minimum: 1, maximum: 128, description: 'Optional bounded batch size per embedding request (default 32).' },
  }),
  defineTool('knowledge_ground', 'Build a deterministic pinned context pack by code (no model): top ranked entry points and 1-hop linked sections cut to budget_tokens, every line citing its note path and marking stale notes [stale]. Writes the pack and selection reasons to the run trace.', {
    query: { type: 'string', description: 'Question, brief, or keywords to ground from the knowledge index.' },
    budget_tokens: { type: 'integer', minimum: 1, description: 'Maximum estimated tokens for the context pack (default 2000).' },
    token_budget: { type: 'integer', minimum: 1, description: 'Host alias for budget_tokens.' },
    workspace: { type: 'string', description: 'Optional workspace path passed by the context provider host.' },
  }, ['query']),
  defineTool('brain_overview', 'Summarize the workspace Markdown knowledge graph: total notes/links, index hubs, most-linked notes, top folders, and top tags.', {}),
  defineTool('brain_search', 'Find up to 8 ranked entry points (source, location, excerpt, how_reached, score) using title, alias, tag, rare-word IDF, identifier-splitting keywords, and small hub/index boosts, fused with vector ranks when configured. Never returns full note bodies.', { query: { type: 'string', description: 'Search keywords or phrase.' } }, ['query']),
  defineTool('brain_open', 'Open a note (or a single section via Note#Heading or section) by id, path, title, or alias. Returns content, outline of remaining headings when reading a section, links, notes_left, tokens_left (estimated), and Knowledge Path. Reopening costs 0.', { note: { type: 'string', description: 'Note id, path, title, alias, or Note#Heading.' }, section: { type: 'string', description: 'Optional heading title or slug to read only that section plus an outline of the rest.' } }, ['note']),
  defineTool('brain_neighbors', 'Preview 1-hop and optional 2-hop linked neighbors ordered by how many already-read notes link to each candidate (with overlap_count and reason) without spending budgets.', { note: { type: 'string', description: 'Center note id, path, title, or alias.' }, depth: { type: 'integer', enum: [1, 2] } }, ['note']),
  defineTool('brain_trace', 'Return up to 3 shortest link paths (deterministic BFS) between two notes without spending budgets.', { from: { type: 'string', description: 'Starting note id, path, title, or alias.' }, to: { type: 'string', description: 'Target note id, path, title, or alias.' } }, ['from', 'to']),
  ...CHECK_TOOLS,
];

export const MCP_TOOLS = [...BASE_MCP_TOOLS, ...BRAIN_STATE_TOOLS, ...BRAIN_NOTE_TOOLS];

export function createMcpDispatcher(env = process.env) {
  let session = null;
  const inflight = new Map();
  const rawSettingsJson = env.PROMETHEON_PLUGIN_SETTINGS_JSON || '{}';
  const vectorCfg = parseVectorSettings(rawSettingsJson);
  const getSession = () =>
    (session ??= createKnowledgeSession({
      workspaceRoot: env.PROMETHEON_WORKSPACE_ROOT,
      pluginDataDir: env.PROMETHEON_PLUGIN_DATA_DIR,
      runId: env.PROMETHEON_RUN_ID || 'default',
      settings: rawSettingsJson,
      env,
    }));
  const brainTools = createBrainToolHandlers(env, { onTraceUpdated: () => session?.reconcileTraceFromDisk() });
  const brainNoteTools = createBrainNoteToolHandlers(env, { onTraceUpdated: () => session?.reconcileTraceFromDisk() });
  const advertisedTools = [...BASE_MCP_TOOLS, ...visibleBrainTools(env), ...visibleBrainNoteTools(env)];

  return (msg) => {
    if (!msg || typeof msg !== 'object' || msg.jsonrpc !== '2.0' || typeof msg.method !== 'string') {
      return { jsonrpc: '2.0', id: msg?.id ?? null, error: { code: -32600, message: 'Invalid JSON-RPC 2.0 request.' } };
    }
    if (msg.method === 'notifications/cancelled') {
      const targetId = msg.params?.requestId;
      if (targetId !== undefined) inflight.get(targetId)?.abort();
      return null;
    }
    if (msg.method.startsWith('notifications/')) return null;
    const reply = (result) => (msg.id === undefined ? null : { jsonrpc: '2.0', id: msg.id, result });
    const fail = (code, message) => (msg.id === undefined ? null : { jsonrpc: '2.0', id: msg.id, error: { code, message } });

    if (msg.method === 'initialize') {
      const protocolVersion = typeof msg.params?.protocolVersion === 'string' ? msg.params.protocolVersion : DEFAULT_PROTOCOL_VERSION;
      return reply({ protocolVersion, capabilities: { tools: {} }, serverInfo: SERVER_INFO });
    }
    if (msg.method === 'ping') return reply({});
    if (msg.method === 'tools/list') return reply({ tools: advertisedTools });
    if (msg.method === 'tools/call') {
      const [toolName, args] = [msg.params?.name, msg.params?.arguments ?? {}];
      const formatPayload = (payload) => {
        const isError = payload?.ok === false || payload?.error === 'note_not_found' || payload?.error === 'section_not_found';
        const text = toolName === 'knowledge_ground' && typeof payload?.pack === 'string'
          ? payload.pack
          : payload?.ok === false && typeof payload?.message === 'string'
            ? payload.message
            : JSON.stringify(payload, null, 2);
        return reply({ content: [{ type: 'text', text }], structuredContent: payload, isError });
      };
      const formatError = (err) => {
        if (err?.unavailable) return reply({ content: [{ type: 'text', text: err.message }], structuredContent: { status: 'unavailable', message: err.message }, isError: false });
        return reply({ content: [{ type: 'text', text: JSON.stringify({ error: 'tool_execution_failed', message: err instanceof Error ? err.message : String(err) }) }], isError: true });
      };
      const controller = msg.id !== undefined ? new AbortController() : null;
      try {
        const handlers = {
          knowledge_reindex: () => getSession().reindex(),
          knowledge_build_vector_index: () =>
            buildVectorIndex({
              workspaceRoot: env.PROMETHEON_WORKSPACE_ROOT,
              pluginDataDir: env.PROMETHEON_PLUGIN_DATA_DIR,
              settings: vectorCfg.raw,
              env,
              batchSize: args.batch_size,
              signal: controller?.signal,
            }),
          knowledge_ground: () =>
            groundKnowledge({
              workspaceRoot: env.PROMETHEON_WORKSPACE_ROOT || (typeof args.workspace === 'string' ? args.workspace : undefined),
              pluginDataDir: env.PROMETHEON_PLUGIN_DATA_DIR,
              runId: env.PROMETHEON_RUN_ID || 'default',
              settings: rawSettingsJson,
              query: args.query,
              budgetTokens: args.budget_tokens ?? args.token_budget ?? DEFAULT_GROUND_BUDGET_TOKENS,
            }),
          brain_overview: () => getSession().overview(),
          brain_search: () => {
            const graphRes = getSession().search(args);
            if (vectorCfg.vectorStore === 'none' || graphRes?.status === 'unavailable') return graphRes;
            const stats = getSession().getStats();
            return searchWithVectors({
              workspaceRoot: env.PROMETHEON_WORKSPACE_ROOT,
              pluginDataDir: env.PROMETHEON_PLUGIN_DATA_DIR,
              runId: env.PROMETHEON_RUN_ID || 'default',
              settings: vectorCfg.raw,
              env,
              query: args.query,
              graphResult: graphRes,
              indexFile: stats.indexFile,
              pathFile: stats.pathFile,
            });
          },
          brain_open: () => getSession().open(args),
          brain_neighbors: () => getSession().neighbors(args),
          brain_trace: () => getSession().trace(args),
          brain_get: () => brainTools.brain_get(args),
          brain_list: () => brainTools.brain_list(args),
          brain_history: () => brainTools.brain_history(args),
          brain_set: () => brainTools.brain_set(args),
          brain_undo: () => brainTools.brain_undo(args),
          brain_clear: () => brainTools.brain_clear(args),
          brain_write: () => brainNoteTools.brain_write(args),
          brain_undo_note: () => brainNoteTools.brain_undo_note(args),
          keep_as_check: () =>
            keepAsCheck({
              workspaceRoot: env.PROMETHEON_WORKSPACE_ROOT,
              pluginDataDir: env.PROMETHEON_PLUGIN_DATA_DIR,
              runId: env.PROMETHEON_RUN_ID || 'default',
              args,
            }),
          run_checks: () =>
            runChecks({
              workspaceRoot: env.PROMETHEON_WORKSPACE_ROOT,
              pluginDataDir: env.PROMETHEON_PLUGIN_DATA_DIR,
              settings: rawSettingsJson,
              args,
            }),
        };
        if (!Object.hasOwn(handlers, toolName)) return fail(-32602, `Unknown tool "${String(toolName ?? '')}".`);
        const resultOrPromise = handlers[toolName]();
        if (resultOrPromise && typeof resultOrPromise.then === 'function') {
          if (controller) inflight.set(msg.id, controller);
          return resultOrPromise
            .then((res) => { if (toolName === 'brain_search') getSession().reconcileTraceFromDisk(); return formatPayload(res); })
            .catch((err) => { if (toolName === 'brain_search') getSession().reconcileTraceFromDisk(); return formatError(err); })
            .finally(() => { if (controller) inflight.delete(msg.id); });
        }
        return formatPayload(resultOrPromise);
      } catch (err) {
        return formatError(err);
      }
    }
    return fail(-32601, `Method not found: ${msg.method}`);
  };
}

export function attachStdioServer(input = process.stdin, output = process.stdout, env = process.env) {
  const dispatch = createMcpDispatcher(env);
  let buf = Buffer.alloc(0);
  let writeChain = Promise.resolve();
  const send = (obj, framing) => {
    const json = JSON.stringify(obj);
    const frame = framing === 'content-length' ? `Content-Length: ${Buffer.byteLength(json, 'utf8')}\r\n\r\n${json}` : `${json}\n`;
    writeChain = writeChain.then(() => {
      try { output.write(frame); } catch { /* ignore closed pipe */ }
    });
  };
  const processRaw = (rawJson, framing) => {
    let parsed;
    try { parsed = JSON.parse(rawJson); }
    catch { send({ jsonrpc: '2.0', id: null, error: { code: -32700, message: 'Parse error' } }, framing); return; }
    try {
      const res = dispatch(parsed);
      if (res && typeof res.then === 'function') {
        res.then((resolved) => { if (resolved) send(resolved, framing); })
          .catch(() => send({ jsonrpc: '2.0', id: parsed?.id ?? null, error: { code: -32603, message: 'Internal error' } }, framing));
      } else if (res) {
        send(res, framing);
      }
    } catch {
      send({ jsonrpc: '2.0', id: parsed?.id ?? null, error: { code: -32603, message: 'Internal error' } }, framing);
    }
  };

  input.on('data', (chunk) => {
    buf = Buffer.concat([buf, Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk, 'utf8')]);
    while (buf.length > 0) {
      let lead = 0;
      while (lead < buf.length && (buf[lead] === 0x0d || buf[lead] === 0x0a)) lead += 1;
      if (lead > 0) buf = buf.subarray(lead);
      if (!buf.length) break;
      if (/^content-length:/i.test(buf.subarray(0, Math.min(buf.length, 20)).toString('ascii'))) {
        const [crlf, lf] = [buf.indexOf('\r\n\r\n'), buf.indexOf('\n\n')];
        const [sepIdx, sepLen] = crlf !== -1 && (lf === -1 || crlf < lf) ? [crlf, 4] : lf !== -1 ? [lf, 2] : [-1, 0];
        if (sepIdx === -1) break;
        const m = buf.subarray(0, sepIdx).toString('ascii').match(/content-length:\s*(\d+)/i);
        if (!m) { buf = buf.subarray(sepIdx + sepLen); continue; }
        const [bodyLen, bodyStart] = [Number(m[1]), sepIdx + sepLen];
        if (buf.length < bodyStart + bodyLen) break;
        const rawJson = buf.subarray(bodyStart, bodyStart + bodyLen).toString('utf8');
        buf = buf.subarray(bodyStart + bodyLen);
        processRaw(rawJson, 'content-length');
      } else {
        const nlIdx = buf.indexOf(0x0a);
        if (nlIdx === -1) break;
        const line = buf.subarray(0, nlIdx).toString('utf8').trim();
        buf = buf.subarray(nlIdx + 1);
        if (line) processRaw(line, 'line');
      }
    }
  });
}

if (Boolean(process.argv[1]) && path.basename(process.argv[1]) === 'server.mjs') {
  attachStdioServer();
}
