#!/usr/bin/env node
// A fake Library MCP asset tool, for tests only: it stands in for a 3D tool or a sprite tool
// (the Blender or the Aseprite MCP server of the studio's Model and Sprite makers) and never
// starts a real one or touches the network. Two modes:
//
// - Server, `node fake-mcp-asset-tool.mjs --kind glb|png`: an MCP server on stdio (one JSON-RPC
//   2.0 message per line). It answers `initialize`, `tools/list` and `tools/call` of its one tool
//   `export_asset` ({ name, folder }), which writes `<folder>/<name>.<kind>` below the folder it
//   runs in, as the tool's export would: a small binary glTF model (`glb`) or a 1x1 PNG sprite
//   (`png`). A name or a folder that leaves that folder is refused.
// - Script, `node fake-mcp-asset-tool.mjs --call <mcp.json> <folder> <name>`: what a CLI's MCP
//   client does with the tool. It reads the MCP config the CLI was given (`{ "mcpServers": {
//   <name>: { command, args } } }`), starts each server of it that is this file, calls
//   `export_asset` once and prints one JSON line per server: `{ server, path }` or
//   `{ server, error }`. Each server gets 10 s, then it is stopped.
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { fileURLToPath } from 'node:url';

const SELF = fs.realpathSync(fileURLToPath(import.meta.url));
const PROTOCOL = '2025-06-18';
const PNG = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==',
  'base64',
);

/** A binary glTF 2.0 file of one empty scene: its header, then its JSON chunk. */
function glb() {
  let text = JSON.stringify({ asset: { version: '2.0' }, scene: 0, scenes: [{ nodes: [] }] });
  while (text.length % 4 !== 0) text += ' ';
  const json = Buffer.from(text, 'utf8');
  const head = Buffer.alloc(20);
  head.write('glTF', 0, 'ascii');
  head.writeUInt32LE(2, 4);
  head.writeUInt32LE(head.length + json.length, 8);
  head.writeUInt32LE(json.length, 12);
  head.write('JSON', 16, 'ascii');
  return Buffer.concat([head, json]);
}

function serve(kind) {
  const send = (message) => process.stdout.write(`${JSON.stringify({ jsonrpc: '2.0', ...message })}\n`);
  const tool = {
    name: 'export_asset',
    description: `Exports one ${kind} file named <name> into <folder>.`,
    inputSchema: {
      type: 'object',
      properties: { name: { type: 'string' }, folder: { type: 'string' } },
      required: ['name', 'folder'],
    },
  };
  const exportAsset = ({ name, folder } = {}) => {
    const rel = path.posix.join(String(folder ?? ''), `${name}.${kind}`);
    const at = path.resolve(process.cwd(), rel);
    if (!/^[A-Za-z0-9_-]+$/.test(String(name ?? '')) || !at.startsWith(`${process.cwd()}${path.sep}`)) {
      throw new Error(`'${rel}' is not a file below the folder the tool runs in`);
    }
    fs.mkdirSync(path.dirname(at), { recursive: true });
    fs.writeFileSync(at, kind === 'glb' ? glb() : PNG);
    return rel;
  };
  readline.createInterface({ input: process.stdin }).on('line', (line) => {
    let msg;
    try {
      msg = JSON.parse(line);
    } catch {
      return;
    }
    if (msg.id === undefined) return;
    const { id, method, params } = msg;
    try {
      if (method === 'initialize') {
        const serverInfo = { name: `fake-${kind}-tool`, version: '1.0.0' };
        send({ id, result: { protocolVersion: PROTOCOL, capabilities: { tools: {} }, serverInfo } });
      } else if (method === 'tools/list') {
        send({ id, result: { tools: [tool] } });
      } else if (method === 'tools/call' && params?.name === tool.name) {
        const rel = exportAsset(params.arguments);
        const content = [{ type: 'text', text: `Exported ${rel}` }];
        send({ id, result: { content, structuredContent: { path: rel } } });
      } else {
        send({ id, error: { code: -32601, message: `no method ${method}` } });
      }
    } catch (err) {
      send({ id, error: { code: -32602, message: String(err instanceof Error ? err.message : err) } });
    }
  });
}

/** One server of the config: initialize, then one `export_asset` call; its answer. */
function callOne(spec, folder, name) {
  return new Promise((resolve) => {
    const child = spawn(spec.command, spec.args ?? [], { stdio: ['pipe', 'pipe', 'ignore'] });
    const done = (answer) => {
      clearTimeout(timer);
      child.kill();
      resolve(answer);
    };
    const timer = setTimeout(() => done({ error: 'the tool did not answer within 10 s' }), 10_000);
    const send = (message) => child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', ...message })}\n`);
    child.on('error', (err) => done({ error: String(err) }));
    readline.createInterface({ input: child.stdout }).on('line', (line) => {
      let msg;
      try {
        msg = JSON.parse(line);
      } catch {
        return;
      }
      if (msg.id === 1) {
        send({ method: 'notifications/initialized' });
        send({ id: 2, method: 'tools/call', params: { name: 'export_asset', arguments: { name, folder } } });
      } else if (msg.id === 2) {
        done(msg.error ? { error: msg.error.message } : { path: msg.result?.structuredContent?.path });
      }
    });
    const clientInfo = { name: 'fake-cli', version: '1.0.0' };
    send({ id: 1, method: 'initialize', params: { protocolVersion: PROTOCOL, capabilities: {}, clientInfo } });
  });
}

const isSelf = (arg) => {
  try {
    return fs.realpathSync(String(arg)) === SELF;
  } catch {
    return false;
  }
};

async function callAll(config, folder, name) {
  const { mcpServers = {} } = JSON.parse(fs.readFileSync(config, 'utf8'));
  for (const [server, spec] of Object.entries(mcpServers)) {
    if (![spec.command, ...(spec.args ?? [])].some(isSelf)) continue;
    const answer = await callOne(spec, folder, name);
    process.stdout.write(`${JSON.stringify({ server, ...answer })}\n`);
  }
}

const argv = process.argv.slice(2);
if (argv[0] === '--call') {
  callAll(argv[1], argv[2], argv[3]).catch((err) => {
    process.stderr.write(`[fake-mcp-asset-tool] ${String(err)}\n`);
    process.exitCode = 1;
  });
} else {
  serve(argv[argv.indexOf('--kind') + 1] === 'glb' ? 'glb' : 'png');
}
