import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { PassThrough } from 'node:stream';
import { afterEach, describe, expect, it } from 'vitest';
import { fuseReciprocalRank } from './ranking.mjs';
import { attachStdioServer, createMcpDispatcher } from './server.mjs';
import { buildVectorIndex } from './vectorSync.mjs';
import { collectionName, loadVectorManifest, vectorManifestPath } from './vectorStore.mjs';

const servers: http.Server[] = [];
const tempDirs: string[] = [];
const isRec = (v: unknown): v is Record<string, unknown> => typeof v === 'object' && v !== null && !Array.isArray(v);
const toNums = (v: unknown): number[] => (Array.isArray(v) ? v.filter((x): x is number => typeof x === 'number') : []);
const dot = (a: number[], b: number[]): number => a.reduce((s, v, i) => s + v * (b[i] ?? 0), 0);
const makeDir = (): string => { const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'prometheon-vsync-'))); tempDirs.push(d); return d; };
const writeNote = (root: string, rel: string, text: string): void => { const f = path.join(root, rel); fs.mkdirSync(path.dirname(f), { recursive: true }); fs.writeFileSync(f, text, 'utf8'); };

async function startFakeInfra(initialDims = 3) {
  let [dims, onEmbed]: [number, (() => void) | null] = [initialDims, null];
  const embedCalls: number[] = [];
  const collections = new Map<string, Map<string, { vector: number[]; payload: Record<string, unknown> }>>();
  const vecFor = (t: string): number[] => {
    const low = t.toLowerCase();
    const base = [low.includes('billing') || low.includes('settlement') ? 1 : 0.05, low.includes('semantic') || low.includes('resilience') ? 1 : 0.05, 0.05];
    return Array.from({ length: dims }, (_, i) => base[i] ?? 0.1);
  };
  const server = http.createServer((req, res) => {
    const chunks: Buffer[] = [];
    req.on('data', (c: Buffer) => chunks.push(c));
    req.on('end', () => {
      const raw = Buffer.concat(chunks).toString('utf8');
      const parsed: unknown = raw ? JSON.parse(raw) : {};
      const body = isRec(parsed) ? parsed : {};
      const urlPath = (req.url ?? '').split('?')[0] ?? '';
      const send = (status: number, data: unknown) => { res.writeHead(status, { 'content-type': 'application/json' }); res.end(JSON.stringify(data)); };
      if (urlPath === '/v1/embeddings' && req.method === 'POST') {
        const inputs = Array.isArray(body.input) ? body.input.map(String) : [];
        embedCalls.push(inputs.length);
        onEmbed?.();
        return send(200, { data: inputs.map((t, index) => ({ index, embedding: vecFor(t) })) });
      }
      const col = urlPath.match(/^\/collections\/([^/]+)$/);
      if (col && req.method === 'GET') return collections.has(col[1] ?? '') ? send(200, { result: {} }) : send(404, {});
      if (col && req.method === 'PUT') { collections.set(col[1] ?? '', new Map()); return send(200, { result: true }); }
      const pts = urlPath.match(/^\/collections\/([^/]+)\/points(\/delete|\/search)?$/);
      if (pts) {
        const map = collections.get(pts[1] ?? '');
        if (!map) return send(404, {});
        if (req.method === 'PUT' && Array.isArray(body.points)) {
          for (const p of body.points) if (isRec(p) && typeof p.id === 'string') map.set(p.id, { vector: toNums(p.vector), payload: isRec(p.payload) ? p.payload : {} });
          return send(200, { result: { status: 'completed' } });
        }
        if (pts[2] === '/delete') { for (const id of Array.isArray(body.points) ? body.points.map(String) : []) map.delete(id); return send(200, { result: {} }); }
        const qv = toNums(body.vector);
        return send(200, { result: [...map.entries()].map(([id, r]) => ({ id, score: dot(qv, r.vector), payload: r.payload })).sort((a, b) => b.score - a.score).slice(0, Number(body.limit ?? 10)) });
      }
      send(404, {});
    });
  });
  servers.push(server);
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
  const addr = server.address();
  if (!addr || typeof addr === 'string') throw new Error('Expected TCP address');
  return { baseUrl: `http://127.0.0.1:${addr.port}`, embedCalls, setDims: (d: number) => { dims = d; }, setOnEmbed: (fn: (() => void) | null) => { onEmbed = fn; } };
}

afterEach(async () => {
  for (const s of servers.splice(0)) await new Promise<void>((r) => s.close(() => r()));
  for (const d of tempDirs.splice(0)) fs.rmSync(d, { recursive: true, force: true });
});

describe('KNOW-06 vector sync, RRF fusion, batched build, fallbacks, and model changes', () => {
  it('fuses graph and vector ranks deterministically by RRF and treats vector_store=none as normal mode', () => {
    const fused = fuseReciprocalRank(
      [{ source: 'note', location: 'a.md', excerpt: 'A', how_reached: 'search:title', score: 20, content: 'strip' }, { source: 'note', location: 'b.md', excerpt: 'B', how_reached: 'search:keyword', score: 10 }],
      [{ source: 'note', location: 'b.md', excerpt: 'B1', how_reached: 'search:vector', score: 0.99 }, { source: 'note', location: 'b.md', excerpt: 'B2', how_reached: 'search:vector', score: 0.9 }, { source: 'note', location: 'c.md', excerpt: 'C', how_reached: 'search:vector', score: 0.8 }],
    );
    expect(fused.map((h) => h.location)).toEqual(['b.md', 'a.md', 'c.md']);
    expect(fused[0]?.how_reached).toBe('search:keyword+vector');
    expect('content' in (fused[1] ?? {})).toBe(false);
    expect(fuseReciprocalRank([{ source: 'note', location: 'z.md', excerpt: '', how_reached: 'search:keyword', score: 5 }], [{ source: 'note', location: 'a.md', excerpt: '', how_reached: 'search:vector', score: 0.9 }]).map((h) => h.location)).toEqual(['a.md', 'z.md']);

    const [ws, data] = [makeDir(), makeDir()];
    writeNote(ws, 'Billing.md', '# Billing\nSettlement rules.');
    const syncReply = createMcpDispatcher({ PROMETHEON_WORKSPACE_ROOT: ws, PROMETHEON_PLUGIN_DATA_DIR: data, PROMETHEON_RUN_ID: 'none-run', PROMETHEON_PLUGIN_SETTINGS_JSON: JSON.stringify({ vector_store: 'none' }) })({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'brain_search', arguments: { query: 'settlement' } } });
    expect(syncReply && 'then' in syncReply).toBe(false);
    expect(syncReply?.result?.structuredContent?.fallback).toBeUndefined();
    expect(JSON.parse(fs.readFileSync(path.join(data, 'paths', 'none-run.json'), 'utf8')).fallbacks).toEqual([]);
  });

  it('inline-syncs changed chunks within vector_inline_limit and reports vector_behind_by beyond it', async () => {
    const infra = await startFakeInfra(3);
    const [ws, data] = [makeDir(), makeDir()];
    writeNote(ws, 'Billing.md', '# Billing\nBilling settlement details.');
    writeNote(ws, 'Resilience.md', '# Resilience\nSemantic resilience strategies.');
    const dispatch = createMcpDispatcher({
      PROMETHEON_WORKSPACE_ROOT: ws, PROMETHEON_PLUGIN_DATA_DIR: data, PROMETHEON_RUN_ID: 'inline-run',
      KNOWLEDGE_EMBEDDINGS_URL: `${infra.baseUrl}/v1`, KNOWLEDGE_EMBEDDINGS_MODEL: 'embed-v1', KNOWLEDGE_VECTOR_URL: infra.baseUrl,
      PROMETHEON_PLUGIN_SETTINGS_JSON: JSON.stringify({ vector_store: 'qdrant', vector_inline_limit: 2 }),
    });
    const hybrid = await dispatch({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'brain_search', arguments: { query: 'billing resilience' } } });
    expect(hybrid?.result?.structuredContent).toMatchObject({ search_mode: 'hybrid_rrf' });
    expect(hybrid?.result?.structuredContent?.fallback).toBeUndefined();
    expect(hybrid?.result?.structuredContent?.results.some((r: { how_reached: string }) => r.how_reached.includes('vector'))).toBe(true);
    expect(fs.readFileSync(vectorManifestPath(data, ws), 'utf8')).not.toMatch(/vector|embedding/);

    writeNote(ws, 'Billing.md', '# Billing\nUpdated billing settlement terms.');
    const beforeEdit = infra.embedCalls.length;
    await dispatch({ jsonrpc: '2.0', id: 2, method: 'tools/call', params: { name: 'brain_search', arguments: { query: 'billing' } } });
    expect(infra.embedCalls.slice(beforeEdit)).toEqual([1, 1]);

    for (let i = 1; i <= 3; i++) writeNote(ws, `Extra-${i}.md`, `# Extra ${i}\nAdditional billing note ${i}.`);
    const beforeBehind = infra.embedCalls.length;
    const behind = await dispatch({ jsonrpc: '2.0', id: 3, method: 'tools/call', params: { name: 'brain_search', arguments: { query: 'billing' } } });
    expect(infra.embedCalls.length).toBe(beforeBehind);
    expect(behind?.result?.structuredContent).toMatchObject({ search_mode: 'graph_keyword', vector_behind_by: 3, fallback: { mode: 'graph_keyword', reason: expect.stringContaining('behind by 3') } });
    expect(JSON.parse(fs.readFileSync(path.join(data, 'paths', 'inline-run.json'), 'utf8')).fallbacks).toContainEqual(expect.objectContaining({ kind: 'vector_index_behind', mode: 'graph_keyword' }));
  });

  it('builds in bounded batches, supports cancellation/resume via MCP, and starts a fresh collection on model change', async () => {
    const infra = await startFakeInfra(3);
    const [ws, data] = [makeDir(), makeDir()];
    for (let i = 1; i <= 5; i++) writeNote(ws, `Note-${i}.md`, `# Note ${i}\nBilling content ${i}.`);
    const env: Record<string, string> = {
      PROMETHEON_WORKSPACE_ROOT: ws, PROMETHEON_PLUGIN_DATA_DIR: data, PROMETHEON_PLUGIN_SETTINGS_JSON: JSON.stringify({ vector_store: 'qdrant' }),
      KNOWLEDGE_EMBEDDINGS_URL: `${infra.baseUrl}/v1`, KNOWLEDGE_EMBEDDINGS_MODEL: 'embed-v1', KNOWLEDGE_VECTOR_URL: infra.baseUrl,
    };

    const ac = new AbortController();
    let calls = 0;
    infra.setOnEmbed(() => { if (++calls === 2) ac.abort(); });
    expect(await buildVectorIndex({ workspaceRoot: ws, pluginDataDir: data, settings: { vector_store: 'qdrant' }, env, batchSize: 2, signal: ac.signal })).toMatchObject({ status: 'cancelled', cancelled: true, embedded: 2, skipped: 0, total_chunks: 5 });

    infra.setOnEmbed(null);
    infra.embedCalls.length = 0;
    const dispatch = createMcpDispatcher(env);
    expect(JSON.stringify(dispatch({ jsonrpc: '2.0', id: 1, method: 'tools/list', params: {} })?.result)).toContain('knowledge_build_vector_index');
    const built = (await dispatch({ jsonrpc: '2.0', id: 2, method: 'tools/call', params: { name: 'knowledge_build_vector_index', arguments: { batch_size: 2 } } }))?.result?.structuredContent;
    expect(built).toMatchObject({ status: 'ok', cancelled: false, embedded: 3, deleted: 0, skipped: 2, total_chunks: 5, model: 'embed-v1', dimensions: 3, collection: collectionName(ws, 'embed-v1') });
    expect(infra.embedCalls).toEqual([2, 1]);
    expect(await buildVectorIndex({ workspaceRoot: ws, pluginDataDir: data, settings: { vector_store: 'qdrant' }, env, batchSize: 2 })).toMatchObject({ status: 'ok', embedded: 0, skipped: 5, total_chunks: 5 });

    env.KNOWLEDGE_EMBEDDINGS_MODEL = 'embed-v2';
    infra.setDims(5);
    const switched = await buildVectorIndex({ workspaceRoot: ws, pluginDataDir: data, settings: { vector_store: 'qdrant' }, env, batchSize: 3 });
    expect(switched).toMatchObject({ status: 'ok', embedded: 5, skipped: 0, model: 'embed-v2', dimensions: 5, collection: collectionName(ws, 'embed-v2') });
    expect(switched.collection).not.toBe(built.collection);
    expect(loadVectorManifest(vectorManifestPath(data, ws), ws)).toMatchObject({ model: 'embed-v2', dimensions: 5, collection: switched.collection });
  });

  it.each([
    { label: 'missing env var', envPatch: { KNOWLEDGE_VECTOR_URL: '' }, nextDims: 3, expectedKind: 'vector_env_not_set', reasonMatch: /KNOWLEDGE_VECTOR_URL/ },
    { label: 'unreachable endpoint', envPatch: { KNOWLEDGE_VECTOR_URL: 'http://127.0.0.1:1' }, nextDims: 3, expectedKind: 'vector_endpoint_unreachable', reasonMatch: /could not be reached/i },
    { label: 'dimension mismatch', envPatch: {}, nextDims: 5, expectedKind: 'vector_dimension_mismatch', reasonMatch: /dimension mismatch/i },
  ])('records a stated fallback in reply and trace with no stack trace on $label', async ({ envPatch, nextDims, expectedKind, reasonMatch }) => {
    const infra = await startFakeInfra(3);
    const [ws, data] = [makeDir(), makeDir()];
    writeNote(ws, 'Billing.md', '# Billing\nSettlement policy details.');
    const secret = 'super-secret-token-never-leak';
    const baseEnv: Record<string, string> = {
      PROMETHEON_WORKSPACE_ROOT: ws, PROMETHEON_PLUGIN_DATA_DIR: data, PROMETHEON_RUN_ID: `fb-${expectedKind}`,
      KNOWLEDGE_EMBEDDINGS_URL: `${infra.baseUrl}/v1`, KNOWLEDGE_EMBEDDINGS_MODEL: 'embed-v1', KNOWLEDGE_EMBEDDINGS_API_KEY: secret, KNOWLEDGE_VECTOR_URL: infra.baseUrl,
      PROMETHEON_PLUGIN_SETTINGS_JSON: JSON.stringify({ vector_store: 'qdrant' }),
    };
    await buildVectorIndex({ workspaceRoot: ws, pluginDataDir: data, settings: { vector_store: 'qdrant' }, env: baseEnv });
    infra.setDims(nextDims);
    const reply = await createMcpDispatcher({ ...baseEnv, ...envPatch })({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'brain_search', arguments: { query: 'settlement' } } });
    const sc = reply?.result?.structuredContent;
    expect(sc).toMatchObject({ search_mode: 'graph_keyword', fallback: { mode: 'graph_keyword', reason: expect.stringMatching(reasonMatch) } });
    expect(sc.results[0]?.id).toBe('Billing');
    const serialized = JSON.stringify(reply);
    expect(serialized).not.toContain(secret);
    expect(serialized).not.toMatch(/\bat\s+\S+:\d+/);
    expect(JSON.parse(fs.readFileSync(path.join(data, 'paths', `fb-${expectedKind}.json`), 'utf8')).fallbacks).toContainEqual(expect.objectContaining({ kind: expectedKind, mode: 'graph_keyword', reason: expect.stringMatching(reasonMatch) }));
  });

  it('reconciles fused vector trace across subsequent same-session calls and guards throwing stdio writes', async () => {
    const infra = await startFakeInfra(3);
    const [ws, data] = [makeDir(), makeDir()];
    writeNote(ws, 'Retries.md', '# Retries\nSystem resilience guide for transient failures.');
    const env: Record<string, string> = {
      PROMETHEON_WORKSPACE_ROOT: ws, PROMETHEON_PLUGIN_DATA_DIR: data, PROMETHEON_RUN_ID: 'reconcile-run',
      KNOWLEDGE_EMBEDDINGS_URL: `${infra.baseUrl}/v1`, KNOWLEDGE_EMBEDDINGS_MODEL: 'embed-v1', KNOWLEDGE_VECTOR_URL: infra.baseUrl,
      PROMETHEON_PLUGIN_SETTINGS_JSON: JSON.stringify({ vector_store: 'qdrant' }),
    };
    const dispatch = createMcpDispatcher(env);
    const searchRes = await dispatch({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'brain_search', arguments: { query: 'semantic' } } });
    expect(searchRes?.result?.structuredContent?.results.length).toBeGreaterThan(0);
    dispatch({ jsonrpc: '2.0', id: 2, method: 'tools/call', params: { name: 'brain_open', arguments: { note: 'Retries.md' } } });

    const trace = JSON.parse(fs.readFileSync(path.join(data, 'paths', 'reconcile-run.json'), 'utf8'));
    expect(trace.queries.at(-1)?.result_count).toBeGreaterThan(0);
    expect(trace.entry_points_offered.some((e: { location?: string }) => e.location === 'Retries.md')).toBe(true);
    expect(trace.fallbacks.some((f: { kind?: string }) => f.kind === 'empty_search')).toBe(false);

    const input = new PassThrough();
    const written: string[] = [];
    let failFirst = true;
    const output = {
      write(chunk: string) {
        if (failFirst) { failFirst = false; throw new Error('broken pipe'); }
        written.push(chunk);
        return true;
      },
    };
    attachStdioServer(input, output, env);
    input.write(`${JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'ping' })}\n`);
    input.write(`${JSON.stringify({ jsonrpc: '2.0', id: 2, method: 'ping' })}\n`);
    await new Promise((r) => setTimeout(r, 20));
    expect(written.join('')).toContain('"id":2');
  });

  it('returns structured error for missing workspaceRoot and writes vector status separately from status.json', async () => {
    const missingRes = await buildVectorIndex({
      workspaceRoot: '',
      settings: { vector_store: 'qdrant' },
      env: {},
    });
    expect(missingRes).toMatchObject({ status: 'error', code: 'vector_error' });

    const root = makeDir();
    const data = path.join(root, '.prometheon', 'plugins', 'knowledge');
    writeNote(root, 'Guide.md', '# Guide\nVector status isolation.\n');
    const statusPath = path.join(data, 'status.json');
    const originalStatus = JSON.stringify({ schema_version: 1, notes_count: 42, mode: 'graph_and_vectors', vector_configured: true });
    writeNote(data, 'status.json', originalStatus);

    const errRes = await buildVectorIndex({
      workspaceRoot: root,
      pluginDataDir: data,
      settings: { vector_store: 'qdrant' },
      env: {},
    });
    expect(errRes).toMatchObject({ status: 'error', code: 'env_not_set' });
    expect(fs.readFileSync(statusPath, 'utf8')).toBe(originalStatus);
    const vecStatus = JSON.parse(fs.readFileSync(path.join(data, 'vectors', 'status.json'), 'utf8'));
    expect(vecStatus.vector_status?.ok).toBe(false);
  });
});
