#!/usr/bin/env node
// Starter Prometheon plugin: a stdio MCP server with no dependencies (newline-delimited
// JSON-RPC 2.0). Its one tool writes the table the host draws, inside its own data folder only.
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const settings = JSON.parse(process.env.PROMETHEON_PLUGIN_SETTINGS_JSON ?? '{}');
const send = (msg) => process.stdout.write(`${JSON.stringify(msg)}\n`);

const TOOLS = [
  {
    name: 'refresh_table',
    description: 'Writes table.json (a table view) into the plugin data folder.',
    inputSchema: { type: 'object', properties: {} },
  },
];

function refreshTable() {
  const dataDir = process.env.PROMETHEON_PLUGIN_DATA_DIR;
  mkdirSync(dataDir, { recursive: true });
  const table = {
    kind: 'table',
    columns: ['greeting', 'written at'],
    rows: [[settings.greeting ?? 'Hello', new Date().toISOString()]],
  };
  writeFileSync(join(dataDir, 'table.json'), JSON.stringify(table));
  return { content: [{ type: 'text', text: 'table.json written' }], isError: false };
}

function answer(msg) {
  switch (msg.method) {
    case 'initialize':
      return { protocolVersion: msg.params?.protocolVersion ?? '2024-11-05', capabilities: { tools: {} }, serverInfo: { name: 'starter-plugin', version: '0.1.0' } };
    case 'tools/list':
      return { tools: TOOLS };
    case 'tools/call':
      if (msg.params?.name === 'refresh_table') return refreshTable();
      return { content: [{ type: 'text', text: 'unknown tool' }], isError: true };
    default:
      return undefined;
  }
}

let buffer = '';
process.stdin.setEncoding('utf8');
process.stdin.on('data', (chunk) => {
  buffer += chunk;
  for (let nl = buffer.indexOf('\n'); nl >= 0; nl = buffer.indexOf('\n')) {
    const line = buffer.slice(0, nl).trim();
    buffer = buffer.slice(nl + 1);
    if (!line) continue;
    const msg = JSON.parse(line);
    if (msg.id === undefined) continue; // a notification needs no answer
    const result = answer(msg);
    if (result === undefined) send({ jsonrpc: '2.0', id: msg.id, error: { code: -32601, message: 'method not found' } });
    else send({ jsonrpc: '2.0', id: msg.id, result });
  }
});
