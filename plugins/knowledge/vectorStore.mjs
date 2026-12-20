import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { DEFAULT_EMBEDDINGS_ENV, httpRequest, readEnvValue, resolveEnvVarName } from './embeddingsClient.mjs';
import { writeJsonAtomic } from './indexStore.mjs';

export const DEFAULT_VECTOR_URL_ENV = 'KNOWLEDGE_VECTOR_URL';
export const VECTOR_MANIFEST_SCHEMA_VERSION = 1;
const CHROMA_BASE = '/api/v2/tenants/default_tenant/databases/default_database/collections';

const sha256 = (data) => crypto.createHash('sha256').update(data).digest('hex');
const realRoot = (ws) => { try { return fs.realpathSync(ws); } catch { return path.resolve(ws); } };

/** Deterministic collection name from workspace root + model, valid in Qdrant and Chroma (3..63 chars). */
export function collectionName(workspaceRoot, model) {
  const clean = String(model ?? '').trim();
  const safe = clean.toLowerCase().replace(/[^a-z0-9]+/g, '_').replace(/^_+|_+$/g, '').slice(0, 24) || 'model';
  return `prom_${sha256(realRoot(workspaceRoot)).slice(0, 12)}_${safe}_${sha256(clean).slice(0, 8)}`;
}

export const vectorManifestPath = (dataDir, workspaceRoot) =>
  path.join(dataDir, 'vectors', `${sha256(realRoot(workspaceRoot))}.json`);

export function loadVectorManifest(filePath, workspaceRoot) {
  const root = realRoot(workspaceRoot);
  try {
    const disk = JSON.parse(fs.readFileSync(filePath, 'utf8'));
    if (disk?.schema_version === VECTOR_MANIFEST_SCHEMA_VERSION && disk.workspace_root === root && disk.chunks && typeof disk.chunks === 'object') return disk;
  } catch { /* missing or unreadable */ }
  return null;
}

/** Writes ONLY chunk metadata (never vectors or note text) atomically via temp+rename. */
export function saveVectorManifest(filePath, manifest) {
  const chunks = {};
  for (const [id, e] of Object.entries(manifest?.chunks ?? {})) {
    if (!e || typeof e !== 'object') continue;
    chunks[id] = {
      file: String(e.file ?? ''),
      heading_trail: Array.isArray(e.heading_trail) ? e.heading_trail.map(String) : [],
      start_line: Number(e.start_line ?? 0),
      end_line: Number(e.end_line ?? 0),
      content_hash: String(e.content_hash ?? ''),
    };
  }
  const clean = {
    schema_version: VECTOR_MANIFEST_SCHEMA_VERSION,
    workspace_root: realRoot(manifest.workspace_root),
    model: String(manifest.model ?? ''),
    dimensions: Number(manifest.dimensions ?? 0),
    collection: String(manifest.collection ?? ''),
    chunks,
  };
  writeJsonAtomic(filePath, clean);
  return clean;
}

function normalizeBaseUrl(rawUrl) {
  try { const p = new URL(rawUrl); return p.protocol === 'http:' || p.protocol === 'https:' ? p.toString().replace(/\/+$/, '') : null; }
  catch { return null; }
}

async function httpJson(url, opts = {}) {
  const res = await httpRequest(url, opts);
  if (!res.ok) return { ok: false, code: 'endpoint_unreachable', message: 'Vector store endpoint could not be reached.' };
  const okStatus = res.status >= 200 && res.status < 300;
  let data = null;
  if (res.text) {
    try { data = JSON.parse(res.text); } catch { if (okStatus) return { ok: false, code: 'invalid_response', message: 'Vector store returned non-JSON data.' }; }
  }
  return okStatus ? { ok: true, status: res.status, data } : { ok: false, code: 'http_error', status: res.status, message: `Vector store returned HTTP ${res.status}.` };
}

const encodeChromaMeta = (payload) => Object.fromEntries(
  Object.entries(payload ?? {}).flatMap(([k, v]) =>
    k === 'heading_trail' && Array.isArray(v) ? [[k, JSON.stringify(v)]]
      : typeof v === 'string' || typeof v === 'number' || typeof v === 'boolean' ? [[k, v]] : []),
);

function decodeChromaMeta(meta) {
  if (!meta || typeof meta !== 'object') return {};
  const out = { ...meta };
  if (typeof out.heading_trail === 'string') {
    try { const parsed = JSON.parse(out.heading_trail); if (Array.isArray(parsed)) out.heading_trail = parsed; } catch { /* keep raw */ }
  }
  return out;
}

/** Single vector store interface (ensureCollection, upsert, delete, query) for none | qdrant | chroma. */
export function createVectorStore({ workspaceRoot, settings = {}, env = process.env, model, timeoutMs = 15_000 } = {}) {
  const kind = settings.vector_store === 'qdrant' || settings.vector_store === 'chroma' ? settings.vector_store : 'none';
  const urlVar = resolveEnvVarName(settings.vector_url_env, DEFAULT_VECTOR_URL_ENV);
  const modelVar = resolveEnvVarName(settings.embeddings_model_env, DEFAULT_EMBEDDINGS_ENV.model);
  const chromaIds = new Map();

  const activeModel = () => (typeof model === 'string' && model.trim() ? model.trim() : readEnvValue(env, modelVar));
  const resolveContext = () => {
    if (kind === 'none') return { ok: false, code: 'disabled', message: 'Vector store is disabled.' };
    if (!urlVar) return { ok: false, code: 'env_not_set', env_var: 'vector_url_env', message: 'Invalid vector URL environment variable name.' };
    const rawUrl = readEnvValue(env, urlVar);
    if (!rawUrl) return { ok: false, code: 'env_not_set', env_var: urlVar, message: `Environment variable ${urlVar} is not set.` };
    const baseUrl = normalizeBaseUrl(rawUrl);
    if (!baseUrl) return { ok: false, code: 'endpoint_unreachable', message: 'Vector store URL is invalid or unreachable.' };
    const m = activeModel();
    if (!m) return { ok: false, code: 'env_not_set', env_var: modelVar ?? 'embeddings_model_env', message: `Environment variable ${modelVar ?? 'embeddings_model_env'} is not set.` };
    return { ok: true, baseUrl, collection: collectionName(workspaceRoot, m) };
  };

  const chromaIdOf = async (baseUrl, col) => {
    const key = `${baseUrl}\0${col}`;
    if (chromaIds.has(key)) return { ok: true, id: chromaIds.get(key) };
    const got = await httpJson(`${baseUrl}${CHROMA_BASE}/${encodeURIComponent(col)}`, { timeoutMs });
    if (!got.ok) return got;
    if (typeof got.data?.id !== 'string' || !got.data.id) return { ok: false, code: 'invalid_response', message: 'Chroma did not return a collection id.' };
    chromaIds.set(key, got.data.id);
    return { ok: true, id: got.data.id };
  };

  return {
    kind,
    collectionName: () => { const m = activeModel(); return m ? collectionName(workspaceRoot, m) : null; },

    async ensureCollection(dims) {
      const ctx = resolveContext();
      if (!ctx.ok) return ctx;
      if (!Number.isInteger(dims) || dims <= 0) return { ok: false, code: 'invalid_response', message: 'Vector dimensions must be a positive integer.' };
      if (kind === 'qdrant') {
        const colUrl = `${ctx.baseUrl}/collections/${encodeURIComponent(ctx.collection)}`;
        const probe = await httpJson(colUrl, { timeoutMs });
        if (probe.ok) return { ok: true, collection: ctx.collection, created: false };
        if (probe.code !== 'http_error' || probe.status !== 404) return probe;
        const created = await httpJson(colUrl, { method: 'PUT', body: { vectors: { size: dims, distance: 'Cosine' } }, timeoutMs });
        return created.ok ? { ok: true, collection: ctx.collection, created: true } : created;
      }
      const res = await httpJson(`${ctx.baseUrl}${CHROMA_BASE}`, {
        method: 'POST', body: { name: ctx.collection, get_or_create: true, metadata: { 'hnsw:space': 'cosine', dimensions: dims } }, timeoutMs,
      });
      if (!res.ok) return res;
      if (typeof res.data?.id !== 'string' || !res.data.id) return { ok: false, code: 'invalid_response', message: 'Chroma did not return a collection id.' };
      chromaIds.set(`${ctx.baseUrl}\0${ctx.collection}`, res.data.id);
      return { ok: true, collection: ctx.collection, created: true };
    },

    async upsert(points) {
      const ctx = resolveContext();
      if (!ctx.ok) return ctx;
      if (!Array.isArray(points) || points.length === 0) return { ok: true, upserted: 0 };
      if (kind === 'qdrant') {
        const res = await httpJson(`${ctx.baseUrl}/collections/${encodeURIComponent(ctx.collection)}/points?wait=true`, {
          method: 'PUT', body: { points: points.map((p) => ({ id: p.id, vector: p.vector, payload: p.payload ?? {} })) }, timeoutMs,
        });
        return res.ok ? { ok: true, upserted: points.length } : res;
      }
      const cid = await chromaIdOf(ctx.baseUrl, ctx.collection);
      if (!cid.ok) return cid;
      const res = await httpJson(`${ctx.baseUrl}${CHROMA_BASE}/${encodeURIComponent(cid.id)}/upsert`, {
        method: 'POST',
        body: { ids: points.map((p) => String(p.id)), embeddings: points.map((p) => p.vector), metadatas: points.map((p) => encodeChromaMeta(p.payload)) },
        timeoutMs,
      });
      return res.ok ? { ok: true, upserted: points.length } : res;
    },

    async delete(ids) {
      const ctx = resolveContext();
      if (!ctx.ok) return ctx;
      if (!Array.isArray(ids) || ids.length === 0) return { ok: true, deleted: 0 };
      if (kind === 'qdrant') {
        const res = await httpJson(`${ctx.baseUrl}/collections/${encodeURIComponent(ctx.collection)}/points/delete?wait=true`, {
          method: 'POST', body: { points: ids }, timeoutMs,
        });
        return res.ok ? { ok: true, deleted: ids.length } : res;
      }
      const cid = await chromaIdOf(ctx.baseUrl, ctx.collection);
      if (!cid.ok) return cid;
      const res = await httpJson(`${ctx.baseUrl}${CHROMA_BASE}/${encodeURIComponent(cid.id)}/delete`, { method: 'POST', body: { ids: ids.map(String) }, timeoutMs });
      return res.ok ? { ok: true, deleted: ids.length } : res;
    },

    async query(vector, topK = 10) {
      const ctx = resolveContext();
      if (!ctx.ok) return ctx;
      if (kind === 'qdrant') {
        const res = await httpJson(`${ctx.baseUrl}/collections/${encodeURIComponent(ctx.collection)}/points/search`, {
          method: 'POST', body: { vector, limit: topK, with_payload: true }, timeoutMs,
        });
        if (!res.ok) return res;
        if (!Array.isArray(res.data?.result)) return { ok: false, code: 'invalid_response', message: 'Qdrant returned an invalid search result.' };
        return { ok: true, hits: res.data.result.map((i) => ({ id: String(i.id), score: Number(i.score ?? 0), payload: i.payload && typeof i.payload === 'object' ? i.payload : {} })) };
      }
      const cid = await chromaIdOf(ctx.baseUrl, ctx.collection);
      if (!cid.ok) return cid;
      const res = await httpJson(`${ctx.baseUrl}${CHROMA_BASE}/${encodeURIComponent(cid.id)}/query`, {
        method: 'POST', body: { query_embeddings: [vector], n_results: topK, include: ['metadatas', 'distances'] }, timeoutMs,
      });
      if (!res.ok) return res;
      const [idsRow, distRow, metaRow] = [res.data?.ids?.[0], res.data?.distances?.[0] ?? [], res.data?.metadatas?.[0] ?? []];
      if (!Array.isArray(idsRow)) return { ok: false, code: 'invalid_response', message: 'Chroma returned an invalid query result.' };
      return { ok: true, hits: idsRow.map((id, i) => ({ id: String(id), score: typeof distRow[i] === 'number' ? 1 - distRow[i] : 0, payload: decodeChromaMeta(metaRow[i]) })) };
    },
  };
}
