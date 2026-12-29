#!/usr/bin/env node
// Fake MCP server for the view-gallery fixture plugin (PLUGVIEW-02).
// Speaks JSON-RPC 2.0 over stdio (newline-delimited and Content-Length framed).
// Writes only inside PROMETHEON_PLUGIN_DATA_DIR/gallery/; never spawns processes or uses network.
import { mkdirSync, realpathSync, writeFileSync } from 'node:fs';
import { join, sep } from 'node:path';
import { ERROR_MESSAGE, buildViewFiles, getViewByKey } from './views.mjs';

let useContentLength = false;

function send(msg) {
  const body = JSON.stringify(msg);
  if (useContentLength) {
    process.stdout.write(`Content-Length: ${Buffer.byteLength(body)}\r\n\r\n${body}`);
  } else {
    process.stdout.write(`${body}\n`);
  }
}

function textResult(value, isError = false) {
  const text = typeof value === 'string' ? value : JSON.stringify(value);
  return { content: [{ type: 'text', text }], isError };
}

function writeGallery(mode) {
  const dataDir = process.env.PROMETHEON_PLUGIN_DATA_DIR;
  if (!dataDir) {
    return textResult({ error: 'PROMETHEON_PLUGIN_DATA_DIR is not set.' }, true);
  }
  mkdirSync(dataDir, { recursive: true });
  const rootReal = realpathSync(dataDir);
  const galleryDir = join(rootReal, 'gallery');
  mkdirSync(galleryDir, { recursive: true });
  const galleryReal = realpathSync(galleryDir);
  if (galleryReal !== rootReal && !galleryReal.startsWith(rootReal + sep)) {
    return textResult({ error: 'Refusing to write outside PROMETHEON_PLUGIN_DATA_DIR.' }, true);
  }
  const files = buildViewFiles(mode);
  const written = [];
  for (const [fileName, payload] of Object.entries(files)) {
    if (!fileName || fileName.includes('/') || fileName.includes('\\') || fileName.includes('..')) {
      return textResult({ error: `Refusing unsafe filename: ${fileName}` }, true);
    }
    const target = join(galleryReal, fileName);
    writeFileSync(target, `${JSON.stringify(payload, null, 2)}\n`, 'utf8');
    written.push(`gallery/${fileName}`);
  }
  return textResult({ mode, written });
}

const TOOL_DEFS = [
  {
    name: 'gallery_seed',
    description: 'Writes all fixed full and empty view-gallery JSON payloads into PROMETHEON_PLUGIN_DATA_DIR/gallery/.',
    inputSchema: { type: 'object', properties: {}, additionalProperties: false },
  },
  {
    name: 'gallery_set_mode',
    description: 'Writes either full awkward-content views or empty-list views into PROMETHEON_PLUGIN_DATA_DIR/gallery/.',
    inputSchema: {
      type: 'object',
      properties: { mode: { type: 'string', enum: ['full', 'empty'], default: 'full' } },
      additionalProperties: false,
    },
  },
  {
    name: 'gallery_fail',
    description: 'Returns a deterministic tool error for error-display testing.',
    inputSchema: { type: 'object', properties: {}, additionalProperties: false },
  },
  {
    name: 'gallery_submit_form',
    description: 'Accepts gallery form submissions and answers with a confirmation message.',
    inputSchema: { type: 'object', properties: {}, additionalProperties: true },
  },
  {
    name: 'gallery_get_view',
    description: 'Returns a single view-gallery payload without writing files.',
    inputSchema: {
      type: 'object',
      properties: {
        kind: {
          type: 'string',
          enum: [
            'table',
            'key_value',
            'cards',
            'text',
            'diff',
            'trace',
            'graph',
            'form',
            'matrix',
            'stack',
            'runs',
            'proposals',
            'empty_table',
            'empty_cards',
            'empty_trace',
            'empty_graph',
            'empty_matrix',
            'empty_stack',
          ],
          default: 'table',
        },
      },
      additionalProperties: false,
    },
  },
];

const TOOL_HANDLERS = {
  gallery_seed: () => writeGallery('full'),
  gallery_set_mode: (args) => {
    const mode = args.mode === 'empty' ? 'empty' : args.mode === 'full' || args.mode === undefined ? 'full' : null;
    if (mode === null) {
      return textResult({ error: `Unsupported mode: ${String(args.mode)}` }, true);
    }
    return writeGallery(mode);
  },
  gallery_fail: () => textResult({ error: ERROR_MESSAGE }, true),
  gallery_submit_form: (args) => textResult({ message: 'Saved gallery sample.', tone: 'success', received: Object.keys(args).sort() }),
  gallery_get_view: (args) => {
    const kind = args.kind === undefined ? 'table' : String(args.kind);
    const payload = getViewByKey(kind);
    if (payload === null) {
      return textResult({ error: `Unknown gallery view kind: ${kind}` }, true);
    }
    return textResult(payload);
  },
};

function handleMessage(msg) {
  if (!msg || typeof msg !== 'object') return;
  if (msg.id === undefined || msg.id === null) return; // notifications need no reply
  if (msg.method === 'initialize') {
    send({
      jsonrpc: '2.0',
      id: msg.id,
      result: {
        protocolVersion: msg.params?.protocolVersion ?? '2024-11-05',
        capabilities: { tools: {} },
        serverInfo: { name: 'view-gallery', version: '1.0.0' },
      },
    });
  } else if (msg.method === 'tools/list') {
    send({ jsonrpc: '2.0', id: msg.id, result: { tools: TOOL_DEFS } });
  } else if (msg.method === 'tools/call') {
    const name = msg.params?.name;
    const handler = typeof name === 'string' ? TOOL_HANDLERS[name] : undefined;
    if (!handler) {
      send({ jsonrpc: '2.0', id: msg.id, error: { code: -32602, message: `Unknown tool: ${String(name)}` } });
      return;
    }
    const args = msg.params?.arguments && typeof msg.params.arguments === 'object' ? msg.params.arguments : {};
    send({ jsonrpc: '2.0', id: msg.id, result: handler(args) });
  } else {
    send({ jsonrpc: '2.0', id: msg.id, error: { code: -32601, message: `Method not found: ${String(msg.method)}` } });
  }
}

let buffer = Buffer.alloc(0);

function drain() {
  while (buffer.length > 0) {
    let start = 0;
    while (
      start < buffer.length &&
      (buffer[start] === 0x20 || buffer[start] === 0x09 || buffer[start] === 0x0d || buffer[start] === 0x0a)
    ) {
      start += 1;
    }
    if (start >= buffer.length) {
      buffer = Buffer.alloc(0);
      return;
    }
    if (start > 0) {
      buffer = buffer.subarray(start);
    }
    const prefix = buffer.subarray(0, 15).toString('ascii').toLowerCase();
    if (prefix === 'content-length:') {
      const sepIdx = buffer.indexOf('\r\n\r\n');
      if (sepIdx < 0) return;
      const header = buffer.subarray(0, sepIdx).toString('utf8');
      const match = /Content-Length:\s*(\d+)/i.exec(header);
      if (!match) {
        buffer = buffer.subarray(sepIdx + 4);
        continue;
      }
      const length = Number(match[1]);
      const bodyStart = sepIdx + 4;
      if (buffer.length < bodyStart + length) return;
      useContentLength = true;
      const body = buffer.subarray(bodyStart, bodyStart + length).toString('utf8');
      buffer = buffer.subarray(bodyStart + length);
      handleMessage(JSON.parse(body));
    } else {
      const nl = buffer.indexOf('\n');
      if (nl < 0) return;
      const line = buffer.subarray(0, nl).toString('utf8').trim();
      buffer = buffer.subarray(nl + 1);
      if (!line) continue;
      handleMessage(JSON.parse(line));
    }
  }
}

process.stdin.on('data', (chunk) => {
  buffer = Buffer.concat([buffer, chunk]);
  try {
    drain();
  } catch (err) {
    send({
      jsonrpc: '2.0',
      id: null,
      error: { code: -32700, message: err instanceof Error ? err.message : String(err) },
    });
  }
});
