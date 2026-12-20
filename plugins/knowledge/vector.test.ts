import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { chunkMarkdown, MAX_CHUNK_CHARS } from './chunking.mjs';
import { createEmbeddingsClient } from './embeddingsClient.mjs';
import { collectionName, createVectorStore, loadVectorManifest, saveVectorManifest, vectorManifestPath } from './vectorStore.mjs';

const servers: http.Server[] = [];
const tempDirs: string[] = [];
const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === 'object' && v !== null && !Array.isArray(v);
const toStrings = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : []);
const toNumVec = (v: unknown): number[] => (Array.isArray(v) ? v.filter((x): x is number => typeof x === 'number') : []);
const dot = (a: number[], b: number[]): number => a.reduce((s, v, i) => s + v * (b[i] ?? 0), 0);
const makeTempDir = (): string => { const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'prometheon-vec-'))); tempDirs.push(d); return d; };

async function startFakeServer(handler: (req: http.IncomingMessage, res: http.ServerResponse, body: Record<string, unknown>) => void): Promise<string> {
  const server = http.createServer((req, res) => {
    const chunks: Buffer[] = [];
    req.on('data', (c: Buffer) => chunks.push(c));
    req.on('end', () => {
      const raw = Buffer.concat(chunks).toString('utf8');
      const parsed: unknown = raw ? JSON.parse(raw) : {};
      handler(req, res, isRecord(parsed) ? parsed : {});
    });
  });
  servers.push(server);
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const addr = server.address();
  if (!addr || typeof addr === 'string') throw new Error('Expected TCP address');
  return `http://127.0.0.1:${addr.port}`;
}

afterEach(async () => {
  for (const s of servers.splice(0)) await new Promise<void>((r) => s.close(() => r()));
  for (const d of tempDirs.splice(0)) fs.rmSync(d, { recursive: true, force: true });
});

describe('KNOW-05 chunking, embeddings client, and vector store adapters', () => {
  it('chunks Markdown purely within 1,500 chars without crossing headings, embedding file and heading trail', () => {
    const doc = [
      '---', 'title: Guide', '---',
      '# Payments', 'Intro text.', '```md', '# Not a heading inside fence', '```',
      '## Retries', 'token '.repeat(300).trim(), '', 'Second paragraph under retries.',
      '### Backoff', 'x'.repeat(1800),
    ].join('\n');
    const chunks = chunkMarkdown('guides/Billing.md', doc);
    expect(chunks.length).toBeGreaterThanOrEqual(5);
    expect(chunks).toEqual(chunkMarkdown('guides/Billing.md', doc));
    for (const c of chunks) {
      expect(c.text.length).toBeLessThanOrEqual(MAX_CHUNK_CHARS);
      expect(c.file).toBe('guides/Billing.md');
      expect(c.start_line).toBeGreaterThanOrEqual(4);
      expect(c.end_line).toBeGreaterThanOrEqual(c.start_line);
      expect(c.embed_text.startsWith('guides/Billing.md')).toBe(true);
      for (const h of c.heading_trail) expect(c.embed_text).toContain(h);
      expect(['# Payments', '## Retries', '### Backoff'].filter((h) => c.text.includes(h)).length).toBeLessThanOrEqual(1);
    }
    expect(chunks.some((c) => c.heading_trail.join('/') === 'Payments' && c.text.includes('# Not a heading inside fence'))).toBe(true);
    expect(chunks.some((c) => c.heading_trail.join('/') === 'Payments/Retries' && c.text.includes('Second paragraph'))).toBe(true);
    expect(chunks.some((c) => c.heading_trail.join('/') === 'Payments/Retries/Backoff')).toBe(true);
  });

  it('calls OpenAI-compatible embeddings reading env vars at call time and never leaking secrets in errors', async () => {
    const seen: Array<{ url: string; auth: string | undefined; model: unknown }> = [];
    let mode: 'ok' | 'http_err' | 'bad_json' = 'ok';
    const baseUrl = await startFakeServer((req, res, body) => {
      seen.push({ url: req.url ?? '', auth: req.headers.authorization, model: body.model });
      if (mode === 'http_err') { res.writeHead(401); res.end(`echo ${String(req.headers.authorization ?? '')}`); return; }
      if (mode === 'bad_json') { res.writeHead(200); res.end(JSON.stringify({ data: 'broken' })); return; }
      const inputs = Array.isArray(body.input) ? body.input : [];
      res.writeHead(200, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ data: inputs.map((_, i) => ({ index: i, embedding: [i + 1, 0.5] })) }));
    });

    const env: Record<string, string> = {};
    const client = createEmbeddingsClient({ env });
    expect(await client.embed(['hello'])).toMatchObject({ ok: false, code: 'env_not_set', env_var: 'KNOWLEDGE_EMBEDDINGS_URL' });

    const secret = 'fake-bearer-token-never-leak-9999';
    env.KNOWLEDGE_EMBEDDINGS_URL = `${baseUrl}/v1`;
    env.KNOWLEDGE_EMBEDDINGS_MODEL = 'embed-v1';
    env.KNOWLEDGE_EMBEDDINGS_API_KEY = secret;
    expect(await client.embed(['a', 'b'])).toEqual({ ok: true, embeddings: [[1, 0.5], [2, 0.5]], dimensions: 2 });

    env.KNOWLEDGE_EMBEDDINGS_MODEL = 'embed-v2';
    delete env.KNOWLEDGE_EMBEDDINGS_API_KEY;
    expect(await client.embed(['c'])).toEqual({ ok: true, embeddings: [[1, 0.5]], dimensions: 2 });
    expect(seen).toEqual([
      { url: '/v1/embeddings', auth: `Bearer ${secret}`, model: 'embed-v1' },
      { url: '/v1/embeddings', auth: undefined, model: 'embed-v2' },
    ]);

    env.KNOWLEDGE_EMBEDDINGS_API_KEY = secret;
    mode = 'http_err';
    const httpErr = await client.embed(['x']);
    expect(httpErr).toMatchObject({ ok: false, code: 'http_error', status: 401 });
    expect(JSON.stringify(httpErr)).not.toContain(secret);
    expect(JSON.stringify(httpErr)).not.toContain(baseUrl);
    mode = 'bad_json';
    expect(await client.embed(['x'])).toMatchObject({ ok: false, code: 'invalid_response' });
    env.KNOWLEDGE_EMBEDDINGS_URL = 'not-a-url';
    expect(await client.embed(['x'])).toMatchObject({ ok: false, code: 'endpoint_unreachable' });
  });

  it.each(['qdrant', 'chroma'] as const)('runs ensureCollection, upsert, query, delete over plain HTTP for %s and isolates model changes', async (adapter) => {
    const ws = makeTempDir();
    type Rec = { vector: number[]; payload: Record<string, unknown> };
    const cols = new Map<string, { id: string; points: Map<string, Rec> }>();
    const byId = new Map<string, Map<string, Rec>>();
    const baseUrl = await startFakeServer((req, res, body) => {
      const urlPath = (req.url ?? '').split('?')[0] ?? '';
      const send = (s: number, d: unknown) => { res.writeHead(s, { 'content-type': 'application/json' }); res.end(JSON.stringify(d)); };
      const qCol = urlPath.match(/^\/collections\/([^/]+)$/);
      if (qCol && req.method === 'GET') return cols.has(qCol[1] ?? '') ? send(200, { result: {} }) : send(404, {});
      if (qCol && req.method === 'PUT') { cols.set(qCol[1] ?? '', { id: qCol[1] ?? '', points: new Map() }); return send(200, { result: true }); }
      const qPts = urlPath.match(/^\/collections\/([^/]+)\/points(\/delete|\/search)?$/);
      if (qPts) {
        const pts = cols.get(qPts[1] ?? '')?.points;
        if (!pts) return send(404, {});
        if (req.method === 'PUT' && Array.isArray(body.points)) {
          for (const p of body.points) if (isRecord(p) && typeof p.id === 'string') pts.set(p.id, { vector: toNumVec(p.vector), payload: isRecord(p.payload) ? p.payload : {} });
          return send(200, { result: { status: 'completed' } });
        }
        if (qPts[2] === '/delete') { for (const id of toStrings(body.points)) pts.delete(id); return send(200, { result: {} }); }
        const qv = toNumVec(body.vector);
        const ranked = [...pts.entries()].map(([id, r]) => ({ id, score: dot(qv, r.vector), payload: r.payload })).sort((a, b) => b.score - a.score).slice(0, Number(body.limit ?? 10));
        return send(200, { result: ranked });
      }
      if (urlPath.endsWith('/collections') && req.method === 'POST') {
        const name = typeof body.name === 'string' ? body.name : '';
        const col = cols.get(name) ?? { id: `cid-${cols.size + 1}`, points: new Map() };
        cols.set(name, col); byId.set(col.id, col.points);
        return send(200, { id: col.id, name });
      }
      const cOp = urlPath.match(/\/collections\/([^/]+)\/(upsert|delete|query)$/);
      if (cOp) {
        const pts = byId.get(cOp[1] ?? '');
        if (!pts) return send(404, {});
        if (cOp[2] === 'upsert') {
          const [ids, vecs, metas] = [toStrings(body.ids), Array.isArray(body.embeddings) ? body.embeddings : [], Array.isArray(body.metadatas) ? body.metadatas : []];
          ids.forEach((id, i) => pts.set(id, { vector: toNumVec(vecs[i]), payload: isRecord(metas[i]) ? metas[i] : {} }));
          return send(200, true);
        }
        if (cOp[2] === 'delete') { for (const id of toStrings(body.ids)) pts.delete(id); return send(200, true); }
        const qv = Array.isArray(body.query_embeddings) ? toNumVec(body.query_embeddings[0]) : [];
        const ranked = [...pts.entries()].map(([id, r]) => ({ id, dist: 1 - dot(qv, r.vector), meta: r.payload })).sort((a, b) => a.dist - b.dist).slice(0, Number(body.n_results ?? 10));
        return send(200, { ids: [ranked.map((r) => r.id)], distances: [ranked.map((r) => r.dist)], metadatas: [ranked.map((r) => r.meta)] });
      }
      send(404, {});
    });

    const env: Record<string, string> = { KNOWLEDGE_VECTOR_URL: baseUrl, KNOWLEDGE_EMBEDDINGS_MODEL: 'text-embedding-a' };
    expect(await createVectorStore({ workspaceRoot: ws, env }).ensureCollection(2)).toMatchObject({ ok: false, code: 'disabled' });
    const store = createVectorStore({ workspaceRoot: ws, settings: { vector_store: adapter }, env });
    const colA = collectionName(ws, 'text-embedding-a');
    expect(await store.ensureCollection(2)).toMatchObject({ ok: true, collection: colA });
    expect(await store.upsert([
      { id: 'c1', vector: [1, 0], payload: { file: 'a.md', heading_trail: ['H1'], start_line: 1, end_line: 3, content_hash: 'h1' } },
      { id: 'c2', vector: [0, 1], payload: { file: 'b.md', heading_trail: ['H2'], start_line: 1, end_line: 2, content_hash: 'h2' } },
    ])).toEqual({ ok: true, upserted: 2 });
    expect(await store.query([1, 0], 1)).toEqual({ ok: true, hits: [{ id: 'c1', score: 1, payload: { file: 'a.md', heading_trail: ['H1'], start_line: 1, end_line: 3, content_hash: 'h1' } }] });
    expect(await store.delete(['c1'])).toEqual({ ok: true, deleted: 1 });
    expect(await store.query([1, 0], 5)).toMatchObject({ ok: true, hits: [{ id: 'c2' }] });
    env.KNOWLEDGE_EMBEDDINGS_MODEL = 'text-embedding-b';
    const colB = collectionName(ws, 'text-embedding-b');
    expect(colB).not.toBe(colA);
    expect(await store.ensureCollection(2)).toMatchObject({ ok: true, collection: colB });
    expect(await store.query([1, 0], 5)).toEqual({ ok: true, hits: [] });
  });

  it('stores only chunk metadata in the local vector manifest and never writes vectors to disk', () => {
    const [ws, dataDir] = [makeTempDir(), makeTempDir()];
    const manifestFile = vectorManifestPath(dataDir, ws);
    saveVectorManifest(manifestFile, {
      workspace_root: ws, model: 'embed-v1', dimensions: 3, collection: collectionName(ws, 'embed-v1'),
      chunks: { c1: { file: 'a.md', heading_trail: ['Top'], start_line: 1, end_line: 4, content_hash: 'abc', vector: [0.1, 0.2, 0.3], embedding: [0.9], text: 'secret body' } },
    });
    const raw = fs.readFileSync(manifestFile, 'utf8');
    expect(raw).not.toMatch(/vector|embedding|0\.1|secret body/);
    expect(loadVectorManifest(manifestFile, ws)).toEqual({
      schema_version: 1, workspace_root: ws, model: 'embed-v1', dimensions: 3, collection: collectionName(ws, 'embed-v1'),
      chunks: { c1: { file: 'a.md', heading_trail: ['Top'], start_line: 1, end_line: 4, content_hash: 'abc' } },
    });
  });
});
