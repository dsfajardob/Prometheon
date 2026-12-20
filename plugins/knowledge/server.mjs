#!/usr/bin/env node
import path from 'node:path';
import { createKnowledgeSession } from './graphCore.mjs';

const SERVER_INFO = { name: 'prometheon-knowledge', version: '1.0.0' };
const DEFAULT_PROTOCOL_VERSION = '2024-11-05';
const defineTool = (name, description, properties, required = []) => ({
  name,
  description,
  inputSchema: { type: 'object', properties, ...(required.length ? { required } : {}), additionalProperties: false },
});

export const MCP_TOOLS = [
  defineTool('knowledge_reindex', 'Rebuild the knowledge index from scratch (Markdown notes, .prometheon/documents/, file pointers) and return counts, duration_ms and any limits_hit.', {}),
  defineTool('brain_overview', 'Summarize the workspace Markdown knowledge graph: total notes/links, index hubs, most-linked notes, top folders, and top tags.', {}),
  defineTool('brain_search', 'Find up to 8 ranked entry points (source, location, excerpt, how_reached, score) using title, alias, tag, rare-word IDF, identifier-splitting keywords, and small hub/index boosts. Never returns full note bodies.', { query: { type: 'string', description: 'Search keywords or phrase.' } }, ['query']),
  defineTool('brain_open', 'Open a note (or a single section via Note#Heading or section) by id, path, title, or alias. Returns content, outline of remaining headings when reading a section, links, notes_left, tokens_left (estimated), and Knowledge Path. Reopening costs 0.', { note: { type: 'string', description: 'Note id, path, title, alias, or Note#Heading.' }, section: { type: 'string', description: 'Optional heading title or slug to read only that section plus an outline of the rest.' } }, ['note']),
  defineTool('brain_neighbors', 'Preview 1-hop and optional 2-hop linked neighbors ordered by how many already-read notes link to each candidate (with overlap_count and reason) without spending budgets.', { note: { type: 'string', description: 'Center note id, path, title, or alias.' }, depth: { type: 'integer', enum: [1, 2] } }, ['note']),
  defineTool('brain_trace', 'Return up to 3 shortest link paths (deterministic BFS) between two notes without spending budgets.', { from: { type: 'string', description: 'Starting note id, path, title, or alias.' }, to: { type: 'string', description: 'Target note id, path, title, or alias.' } }, ['from', 'to']),
];

export function createMcpDispatcher(env = process.env) {
  let session = null;
  const getSession = () =>
    (session ??= createKnowledgeSession({
      workspaceRoot: env.PROMETHEON_WORKSPACE_ROOT,
      pluginDataDir: env.PROMETHEON_PLUGIN_DATA_DIR,
      runId: env.PROMETHEON_RUN_ID || 'default',
      settings: env.PROMETHEON_PLUGIN_SETTINGS_JSON || '{}',
    }));

  return (msg) => {
    if (!msg || typeof msg !== 'object' || msg.jsonrpc !== '2.0' || typeof msg.method !== 'string') {
      return { jsonrpc: '2.0', id: msg?.id ?? null, error: { code: -32600, message: 'Invalid JSON-RPC 2.0 request.' } };
    }
    if (msg.method.startsWith('notifications/')) return null;
    const reply = (result) => (msg.id === undefined ? null : { jsonrpc: '2.0', id: msg.id, result });
    const fail = (code, message) => (msg.id === undefined ? null : { jsonrpc: '2.0', id: msg.id, error: { code, message } });

    if (msg.method === 'initialize') {
      const protocolVersion = typeof msg.params?.protocolVersion === 'string' ? msg.params.protocolVersion : DEFAULT_PROTOCOL_VERSION;
      return reply({ protocolVersion, capabilities: { tools: {} }, serverInfo: SERVER_INFO });
    }
    if (msg.method === 'ping') return reply({});
    if (msg.method === 'tools/list') return reply({ tools: MCP_TOOLS });
    if (msg.method === 'tools/call') {
      const [toolName, args] = [msg.params?.name, msg.params?.arguments ?? {}];
      try {
        const active = getSession();
        const handlers = {
          knowledge_reindex: () => active.reindex(),
          brain_overview: () => active.overview(),
          brain_search: () => active.search(args),
          brain_open: () => active.open(args),
          brain_neighbors: () => active.neighbors(args),
          brain_trace: () => active.trace(args),
        };
        if (!Object.hasOwn(handlers, toolName)) return fail(-32602, `Unknown tool "${String(toolName ?? '')}".`);
        const payload = handlers[toolName]();
        return reply({ content: [{ type: 'text', text: JSON.stringify(payload, null, 2) }], structuredContent: payload, isError: payload?.error === 'note_not_found' || payload?.error === 'section_not_found' });
      } catch (err) {
        if (err?.unavailable) return reply({ content: [{ type: 'text', text: err.message }], structuredContent: { status: 'unavailable', message: err.message }, isError: false });
        return reply({ content: [{ type: 'text', text: JSON.stringify({ error: 'tool_execution_failed', message: err instanceof Error ? err.message : String(err) }) }], isError: true });
      }
    }
    return fail(-32601, `Method not found: ${msg.method}`);
  };
}

export function attachStdioServer(input = process.stdin, output = process.stdout, env = process.env) {
  const dispatch = createMcpDispatcher(env);
  let buf = Buffer.alloc(0);
  const send = (obj, framing) => {
    const json = JSON.stringify(obj);
    output.write(framing === 'content-length' ? `Content-Length: ${Buffer.byteLength(json, 'utf8')}\r\n\r\n${json}` : `${json}\n`);
  };
  const processRaw = (rawJson, framing) => {
    try { const res = dispatch(JSON.parse(rawJson)); if (res) send(res, framing); }
    catch { send({ jsonrpc: '2.0', id: null, error: { code: -32700, message: 'Parse error' } }, framing); }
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
