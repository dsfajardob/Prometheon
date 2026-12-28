#!/usr/bin/env node
// Host API probe (Line C, C4): a plugin that calls `POST /api/plugin-host` the way docs/PLUGINS.md
// §7.3 shows, from an action (`host_call`) and from its host listener (`on_host_event`). The
// listener records each event it hears in `events.jsonl` of its data folder, then makes the calls
// `plan.json` there names for that event and records each answer in `calls.jsonl`. It records
// whether it held a ticket, never the ticket.
import http from 'node:http';
import { appendFileSync, existsSync, mkdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';

const send = (msg) => process.stdout.write(`${JSON.stringify(msg)}\n`);
const text = (value, isError = false) => ({ content: [{ type: 'text', text: JSON.stringify(value) }], isError });
const dataDir = () => {
  const dir = process.env.PROMETHEON_PLUGIN_DATA_DIR;
  mkdirSync(dir, { recursive: true });
  return dir;
};
const record = (file, value) => appendFileSync(join(dataDir(), file), `${JSON.stringify(value)}\n`);

function host(call) {
  return new Promise((resolve) => {
    if (!process.env.PROMETHEON_HOST_URL) return resolve({ answer: 'no_host_url' });
    const url = new URL(process.env.PROMETHEON_HOST_URL);
    const body = JSON.stringify(call);
    const headers = { 'content-type': 'application/json', 'content-length': Buffer.byteLength(body) };
    if (process.env.PROMETHEON_HOST_TICKET) headers.authorization = `Bearer ${process.env.PROMETHEON_HOST_TICKET}`;
    const req = http.request({ hostname: url.hostname, port: url.port, path: url.pathname, method: 'POST', headers }, (res) => {
      let data = '';
      res.on('data', (c) => { data += c; });
      res.on('end', () => {
        try { resolve({ status: res.statusCode, ...JSON.parse(data) }); } catch { resolve({ answer: 'unreadable', status: res.statusCode }); }
      });
    });
    req.on('error', (e) => resolve({ answer: 'unreachable', error: String(e) }));
    req.end(body);
  });
}

const scope = () => Object.fromEntries(['RUN_ID', 'NODE_ID', 'SESSION_ID', 'TURN_ID', 'AGENT_ID', 'INVOCATION_KIND']
  .map((k) => [k.toLowerCase(), process.env[`PROMETHEON_${k}`] ?? null]));

const tools = {
  // The call in `call`, made with this action's ticket; the answer as the host wrote it.
  host_call: async (args) => text({ has_ticket: Boolean(process.env.PROMETHEON_HOST_TICKET), answer: await host(args.call ?? {}) }),
  // What a form's submit sent, and where the click happened.
  echo_form: async (args) => text({ arguments: args, scope: scope(), has_ticket: Boolean(process.env.PROMETHEON_HOST_TICKET) }),
  on_host_event: async (event) => {
    const key = event.run?.key ?? null;
    const batch = event.batch?.batch_id ?? event.batch_id ?? null;
    record('events.jsonl', {
      event: event.event, batch_id: batch, key, state: event.run?.state ?? event.batch?.state ?? event.proposal?.status ?? null,
      output: event.output?.text ?? null, has_ticket: Boolean(process.env.PROMETHEON_HOST_TICKET), kind: process.env.PROMETHEON_INVOCATION_KIND ?? null,
    });
    const planFile = join(dataDir(), 'plan.json');
    const plan = existsSync(planFile) ? JSON.parse(readFileSync(planFile, 'utf8')) : {};
    const calls = (event.event === 'run_ended' ? plan.run_ended?.[key] : plan[event.event]) ?? [];
    for (const call of calls) {
      const answer = await host(call);
      record('calls.jsonl', { after: event.event, key, method: call.method, answer });
    }
    return text({ heard: event.event });
  },
};

let buffer = '';
process.stdin.on('data', (chunk) => {
  buffer += chunk;
  for (let nl = buffer.indexOf('\n'); nl >= 0; nl = buffer.indexOf('\n')) {
    const line = buffer.slice(0, nl).trim();
    buffer = buffer.slice(nl + 1);
    if (!line) continue;
    const msg = JSON.parse(line);
    if (msg.method === 'initialize') {
      const result = { protocolVersion: msg.params?.protocolVersion ?? '2024-11-05', capabilities: { tools: {} }, serverInfo: { name: 'host-api-probe', version: '1.0.0' } };
      send({ jsonrpc: '2.0', id: msg.id, result });
    } else if (msg.method === 'tools/call') {
      const tool = tools[msg.params?.name];
      if (!tool) send({ jsonrpc: '2.0', id: msg.id, error: { code: -32602, message: 'unknown tool' } });
      else {
        const done = (result) => send({ jsonrpc: '2.0', id: msg.id, result });
        const failed = (e) => send({ jsonrpc: '2.0', id: msg.id, error: { code: -32603, message: String(e) } });
        void Promise.resolve(tool(msg.params.arguments ?? {})).then(done, failed);
      }
    }
  }
});
