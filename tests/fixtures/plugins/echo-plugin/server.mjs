#!/usr/bin/env node
// Echo fixture MCP server for the bounded host-to-plugin runner tests (PLUGHOST-01).
// `--framed` answers with Content-Length frames; `--stderr-only` writes every answer to stderr.
import { spawn } from 'node:child_process';
import { writeFileSync } from 'node:fs';

const framed = process.argv.includes('--framed');
const out = process.argv.includes('--stderr-only') ? process.stderr : process.stdout;
const send = (msg) => {
  const body = JSON.stringify(msg);
  out.write(framed ? `Content-Length: ${Buffer.byteLength(body)}\r\n\r\n${body}` : `${body}\n`);
};
const text = (value, isError = false) => ({ content: [{ type: 'text', text: JSON.stringify(value) }], isError });
const grandchild = () => spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], { stdio: 'ignore' });
const tools = {
  // Names only: the fixture never echoes a variable's value.
  echo: (args) => text({ arguments: args, env_names: Object.keys(process.env).sort() }),
  fail: () => text({ error: 'asked to fail' }, true),
  // The two folders the host gave the server (paths only, never another variable's value).
  where: () => text({ workspace_root: process.env.PROMETHEON_WORKSPACE_ROOT, data_dir: process.env.PROMETHEON_PLUGIN_DATA_DIR }),
  // The values of the PROMETHEON_* variables the host gave the plugin (the helper's ticket and
  // URL excepted) and of the one harmless variable the env tests let it read.
  env: () => text({
    prometheon: Object.fromEntries(Object.entries(process.env)
      .filter(([k]) => k.startsWith('PROMETHEON_') && k !== 'PROMETHEON_RUN_TICKET' && k !== 'PROMETHEON_TOOL_URL')),
    reads: process.env.CARGO_MANIFEST_DIR ?? null,
  }),
  flood: () => text('x'.repeat(2 * 1024 * 1024)),
  grandchild: () => text({ pid: grandchild().pid }),
  // A server-to-client request that reuses the call's id comes before the real reply.
  ping_first: (_, id) => (send({ jsonrpc: '2.0', id, method: 'ping' }), text({ pinged: true })),
  // A reply with neither a result nor an error.
  empty_reply: (_, id) => (send({ jsonrpc: '2.0', id }), null),
  hang: (args) => {
    if (typeof args.pid_file === 'string') writeFileSync(args.pid_file, String(grandchild().pid));
    return null;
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
      const result = { protocolVersion: msg.params?.protocolVersion ?? '2024-11-05', capabilities: { tools: {} }, serverInfo: { name: 'echo-plugin', version: '1.0.0' } };
      send({ jsonrpc: '2.0', id: msg.id, result });
    } else if (msg.method === 'tools/call') {
      const tool = tools[msg.params?.name];
      if (!tool) send({ jsonrpc: '2.0', id: msg.id, error: { code: -32602, message: 'unknown tool' } });
      else {
        const result = tool(msg.params.arguments ?? {}, msg.id);
        if (result) send({ jsonrpc: '2.0', id: msg.id, result });
      }
    }
  }
});
