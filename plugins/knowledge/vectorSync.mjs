import fs from 'node:fs';
import path from 'node:path';
import { chunkMarkdown } from './chunking.mjs';
import { createEmbeddingsClient, DEFAULT_EMBEDDINGS_ENV, readEnvValue, resolveEnvVarName } from './embeddingsClient.mjs';
import { parseMarkdownNote, parseSettings, scanWorkspaceFiles } from './graphCore.mjs';
import { indexFilePath, loadIndex, refreshEntries, writeJsonAtomic } from './indexStore.mjs';
import { buildExcerpt, fuseReciprocalRank, tokenizeQuery } from './ranking.mjs';
import { collectionName, createVectorStore, DEFAULT_VECTOR_URL_ENV, loadVectorManifest, saveVectorManifest, vectorManifestPath } from './vectorStore.mjs';

export const DEFAULT_VECTOR_INLINE_LIMIT = 64;
export const DEFAULT_VECTOR_BATCH_SIZE = 32;

const clamp = (raw, fallback, min, max) => { const n = Number(raw ?? fallback); return Number.isFinite(n) ? Math.min(max, Math.max(min, Math.trunc(n))) : fallback; };
const parseRawSettings = (raw) => {
  if (typeof raw === 'string' && raw.trim()) { try { const p = JSON.parse(raw); return p && typeof p === 'object' ? p : {}; } catch { return {}; } }
  return raw && typeof raw === 'object' ? raw : {};
};
const realRoot = (ws) => { try { return fs.realpathSync(ws); } catch { return path.resolve(ws); } };
const sanitizeRunId = (raw) => String(raw || 'default').trim().replace(/[^A-Za-z0-9._-]/g, '_').replace(/^\.+/, '').slice(0, 120) || 'default';
const chunkMetaOf = (c) => ({ file: c.file, heading_trail: c.heading_trail, start_line: c.start_line, end_line: c.end_line, content_hash: c.content_hash });
const chunkPointOf = (c, vector) => ({ id: c.chunk_id, vector, payload: chunkMetaOf(c) });

const FALLBACK_KINDS = {
  env_not_set: 'vector_env_not_set',
  endpoint_unreachable: 'vector_endpoint_unreachable',
  dimension_mismatch: 'vector_dimension_mismatch',
  http_error: 'vector_http_error',
  invalid_response: 'vector_invalid_response',
  index_behind: 'vector_index_behind',
};

export function parseVectorSettings(rawSettings) {
  const raw = parseRawSettings(rawSettings);
  const vectorStore = raw.vector_store === 'qdrant' || raw.vector_store === 'chroma' ? raw.vector_store : 'none';
  return { vectorStore, inlineLimit: clamp(raw.vector_inline_limit, DEFAULT_VECTOR_INLINE_LIMIT, 0, 1000), raw };
}

function checkVectorEnv(raw, env) {
  const urlVar = resolveEnvVarName(raw.embeddings_url_env, DEFAULT_EMBEDDINGS_ENV.url);
  if (!urlVar) return { ok: false, code: 'env_not_set', env_var: 'embeddings_url_env', message: 'Invalid embeddings URL environment variable name.' };
  if (!readEnvValue(env, urlVar)) return { ok: false, code: 'env_not_set', env_var: urlVar, message: `Environment variable ${urlVar} is not set.` };
  const modelVar = resolveEnvVarName(raw.embeddings_model_env, DEFAULT_EMBEDDINGS_ENV.model);
  if (!modelVar) return { ok: false, code: 'env_not_set', env_var: 'embeddings_model_env', message: 'Invalid embeddings model environment variable name.' };
  const model = readEnvValue(env, modelVar);
  if (!model) return { ok: false, code: 'env_not_set', env_var: modelVar, message: `Environment variable ${modelVar} is not set.` };
  const vecVar = resolveEnvVarName(raw.vector_url_env, DEFAULT_VECTOR_URL_ENV);
  if (!vecVar) return { ok: false, code: 'env_not_set', env_var: 'vector_url_env', message: 'Invalid vector URL environment variable name.' };
  if (!readEnvValue(env, vecVar)) return { ok: false, code: 'env_not_set', env_var: vecVar, message: `Environment variable ${vecVar} is not set.` };
  return { ok: true, model };
}

function loadNotesAndChunks(workspaceRootReal, dataDir, rawSettings, customIndexFile) {
  const disk = loadIndex(customIndexFile || indexFilePath(dataDir, workspaceRootReal), workspaceRootReal);
  const { notesSubdir, brainNotesDir, ignoreGlobs, maxFiles, maxFileBytes } = parseSettings(rawSettings);
  const scan = scanWorkspaceFiles(workspaceRootReal, notesSubdir, { ignoreGlobs, maxFiles, maxFileBytes, brainNotesDir, pluginDataDir: dataDir });
  const { entries } = refreshEntries(scan.files, disk?.entries ?? {}, parseMarkdownNote);
  const [notesByPath, currentChunks] = [new Map(), new Map()];
  for (const relPath of Object.keys(entries).sort((a, b) => a.localeCompare(b))) {
    const note = entries[relPath]?.note;
    if (!note) continue;
    notesByPath.set(relPath, note);
    for (const chunk of chunkMarkdown(relPath, note.content ?? note.body ?? '')) currentChunks.set(chunk.chunk_id, chunk);
  }
  return { notesByPath, currentChunks };
}

function diffChunks(currentChunks, prevManifest, workspaceRootReal, model) {
  const collection = collectionName(workspaceRootReal, model);
  const modelChanged = Boolean(prevManifest && (prevManifest.model !== model || prevManifest.collection !== collection));
  const baseChunks = !prevManifest || modelChanged ? {} : prevManifest.chunks;
  const baseDimensions = !prevManifest || modelChanged ? 0 : (Number.isInteger(prevManifest.dimensions) && prevManifest.dimensions > 0 ? prevManifest.dimensions : 0);
  const changed = [...currentChunks.values()].filter((c) => baseChunks[c.chunk_id]?.content_hash !== c.content_hash);
  const removedIds = Object.keys(baseChunks).filter((id) => !currentChunks.has(id));
  return { collection, modelChanged, baseChunks, baseDimensions, changed, removedIds };
}

async function applyChunkDiff({ changed, removedIds, baseChunks, baseDimensions, model, collection, workspaceRootReal, manifestFile, embeddingsClient, store, batchSize, aborted, persistEachBatch }) {
  const nextChunks = { ...baseChunks };
  let [embedded, deleted, dimensions, collectionEnsured, dirty] = [0, 0, baseDimensions, false, false];
  const persist = () => {
    if (!dirty) return;
    saveVectorManifest(manifestFile, { workspace_root: workspaceRootReal, model, dimensions, collection, chunks: nextChunks });
    dirty = false;
  };

  for (let i = 0; i < changed.length; i += batchSize) {
    if (aborted?.()) { persist(); return { ok: false, cancelled: true, embedded, deleted, dimensions, collectionEnsured }; }
    const batch = changed.slice(i, i + batchSize);
    const emb = await embeddingsClient.embed(batch.map((c) => c.embed_text));
    if (!emb.ok) { persist(); return { ok: false, code: emb.code, message: emb.message, detail: emb.status ? { status: emb.status } : emb.env_var ? { env_var: emb.env_var } : null, embedded, deleted, dimensions, collectionEnsured }; }
    if (dimensions > 0 && emb.dimensions !== dimensions) {
      persist();
      return { ok: false, code: 'dimension_mismatch', message: `Embedding dimension mismatch: expected ${dimensions}, got ${emb.dimensions}.`, detail: { expected: dimensions, actual: emb.dimensions }, embedded, deleted, dimensions, collectionEnsured };
    }
    dimensions = emb.dimensions;
    if (aborted?.()) { persist(); return { ok: false, cancelled: true, embedded, deleted, dimensions, collectionEnsured }; }
    if (!collectionEnsured) {
      const ens = await store.ensureCollection(dimensions);
      if (!ens.ok) { persist(); return { ok: false, code: ens.code, message: ens.message, detail: ens.status ? { status: ens.status } : null, embedded, deleted, dimensions, collectionEnsured }; }
      collectionEnsured = true;
    }
    const up = await store.upsert(batch.map((c, idx) => chunkPointOf(c, emb.embeddings[idx])));
    if (!up.ok) { persist(); return { ok: false, code: up.code, message: up.message, detail: up.status ? { status: up.status } : null, embedded, deleted, dimensions, collectionEnsured }; }
    for (const c of batch) nextChunks[c.chunk_id] = chunkMetaOf(c);
    embedded += batch.length;
    dirty = true;
    if (persistEachBatch) persist();
  }

  for (let i = 0; i < removedIds.length; i += batchSize) {
    if (aborted?.()) { persist(); return { ok: false, cancelled: true, embedded, deleted, dimensions, collectionEnsured }; }
    const batch = removedIds.slice(i, i + batchSize);
    const del = await store.delete(batch);
    if (!del.ok) { persist(); return { ok: false, code: del.code, message: del.message, detail: del.status ? { status: del.status } : null, embedded, deleted, dimensions, collectionEnsured }; }
    for (const id of batch) delete nextChunks[id];
    deleted += batch.length;
    dirty = true;
    if (persistEachBatch) persist();
  }

  persist();
  return { ok: true, embedded, deleted, dimensions, collectionEnsured };
}

function buildChunkExcerpt(chunk, note, terms) {
  if (!chunk?.text) return buildExcerpt(note, terms);
  const lines = chunk.text.split('\n').map((l) => l.trim()).filter((l) => l && !l.startsWith('#'));
  const text = (lines[0] ?? chunk.text).replace(/\s+/g, ' ').trim();
  return text.length > 160 ? `${text.slice(0, 157)}...` : text;
}

function readTrace(tracePath, safeRunId) {
  if (tracePath && fs.existsSync(tracePath)) {
    try { const p = JSON.parse(fs.readFileSync(tracePath, 'utf8')); if (p && typeof p === 'object') return p; } catch { /* ignore */ }
  }
  return { schema_version: 1, plugin_id: 'knowledge', run_id: safeRunId, queries: [], entry_points_offered: [], steps: [], links_offered_not_followed: [], fallbacks: [] };
}

function appendTraceFallback(tracePath, safeRunId, { kind, reason, detail }) {
  if (!tracePath) return;
  const trace = readTrace(tracePath, safeRunId);
  const fallbacks = [...(Array.isArray(trace.fallbacks) ? trace.fallbacks : []), { kind, mode: 'graph_keyword', reason, ...(detail ? { detail } : {}), at_utc_ms: Date.now() }];
  writeJsonAtomic(tracePath, { ...trace, updated_at_utc_ms: Date.now(), fallbacks });
}

function updateTraceForFusedHits(tracePath, safeRunId, qLower, fused, graphWasEmpty) {
  if (!tracePath || !qLower || !fused.length) return;
  const trace = readTrace(tracePath, safeRunId);
  const queries = Array.isArray(trace.queries) ? [...trace.queries] : [];
  if (queries.at(-1)?.query === qLower) queries[queries.length - 1] = { ...queries.at(-1), result_count: fused.length };
  const fallbacks = Array.isArray(trace.fallbacks) ? [...trace.fallbacks] : [];
  if (graphWasEmpty && fallbacks.at(-1)?.kind === 'empty_search' && fallbacks.at(-1)?.detail?.query === qLower) fallbacks.pop();
  const offered = Array.isArray(trace.entry_points_offered) ? [...trace.entry_points_offered] : [];
  const existing = new Set(offered.map((e) => `${e.query}\0${e.location}`));
  for (const r of fused) if (!existing.has(`${qLower}\0${r.location}`)) offered.push({ query: qLower, id: r.id, location: r.location, score: r.score, how_reached: r.how_reached });
  writeJsonAtomic(tracePath, { ...trace, updated_at_utc_ms: Date.now(), queries, entry_points_offered: offered, fallbacks });
}

export function vectorStatusPath(dataDir) {
  return path.join(dataDir, 'vectors', 'status.json');
}

function writeVectorStatus(dataDir, workspaceRootReal, vectorStatus, meta = {}) {
  if (!dataDir) return;
  try {
    writeJsonAtomic(vectorStatusPath(dataDir), {
      schema_version: 1,
      workspace_root: workspaceRootReal,
      ...(meta.model ? { model: meta.model } : {}),
      ...(meta.collection ? { collection: meta.collection } : {}),
      updated_at_utc_ms: Date.now(),
      vector_status: vectorStatus,
    });
  } catch { /* ignore unwritable vector status */ }
}

/** Inline-sync changed chunks (<= vector_inline_limit), query the user's vector store, and fuse with graph+keyword hits via RRF. */
export async function searchWithVectors({
  workspaceRoot, pluginDataDir, runId = 'default', settings = {}, env = process.env, query = '', graphResult = { query: '', results: [] }, indexFile, pathFile, timeoutMs = 15_000,
} = {}) {
  const { vectorStore, inlineLimit, raw } = parseVectorSettings(settings);
  const qText = (typeof query === 'string' ? query : '').trim();
  if (vectorStore === 'none' || !qText) return graphResult;

  const workspaceRootReal = realRoot(workspaceRoot);
  const dataDir = pluginDataDir ? path.resolve(pluginDataDir) : path.join(workspaceRootReal, '.prometheon', 'plugins', 'knowledge');
  const safeRunId = sanitizeRunId(runId);
  const tracePath = pathFile || path.join(dataDir, 'paths', `${safeRunId}.json`);
  let statusMeta = {};
  const failWithFallback = (code, reason, detail = null, extra = {}) => {
    appendTraceFallback(tracePath, safeRunId, { kind: FALLBACK_KINDS[code] ?? 'vector_error', reason, detail });
    writeVectorStatus(dataDir, workspaceRootReal, { ok: false, reason, ...(extra.vector_behind_by !== undefined ? { behind_by: extra.vector_behind_by } : {}) }, statusMeta);
    return { ...graphResult, search_mode: 'graph_keyword', ...extra, fallback: { mode: 'graph_keyword', reason } };
  };

  try {
    const envCheck = checkVectorEnv(raw, env);
    if (!envCheck.ok) return failWithFallback(envCheck.code, envCheck.message, envCheck.env_var ? { env_var: envCheck.env_var } : null);
    statusMeta = { model: envCheck.model, collection: collectionName(workspaceRootReal, envCheck.model) };
    const { notesByPath, currentChunks } = loadNotesAndChunks(workspaceRootReal, dataDir, raw, indexFile);
    const manifestFile = vectorManifestPath(dataDir, workspaceRootReal);
    const prevManifest = loadVectorManifest(manifestFile, workspaceRootReal);
    const diff = diffChunks(currentChunks, prevManifest, workspaceRootReal, envCheck.model);

    if (diff.changed.length > inlineLimit) {
      const reason = `Vector index is behind by ${diff.changed.length} chunks (inline limit is ${inlineLimit}); run build_vector_index to update it.`;
      return failWithFallback('index_behind', reason, { behind_by: diff.changed.length, inline_limit: inlineLimit }, { vector_behind_by: diff.changed.length });
    }

    const embeddingsClient = createEmbeddingsClient({ settings: raw, env, timeoutMs });
    const store = createVectorStore({ workspaceRoot: workspaceRootReal, settings: raw, env, model: envCheck.model, timeoutMs });
    const synced = await applyChunkDiff({ ...diff, model: envCheck.model, workspaceRootReal, manifestFile, embeddingsClient, store, batchSize: DEFAULT_VECTOR_BATCH_SIZE, persistEachBatch: false });
    if (!synced.ok) return failWithFallback(synced.code, synced.message, synced.detail);

    const qEmb = await embeddingsClient.embed([qText]);
    if (!qEmb.ok) return failWithFallback(qEmb.code, qEmb.message, qEmb.status ? { status: qEmb.status } : qEmb.env_var ? { env_var: qEmb.env_var } : null);
    if (synced.dimensions > 0 && qEmb.dimensions !== synced.dimensions) {
      return failWithFallback('dimension_mismatch', `Embedding dimension mismatch: expected ${synced.dimensions}, got ${qEmb.dimensions}.`, { expected: synced.dimensions, actual: qEmb.dimensions });
    }
    if (!synced.collectionEnsured && (!prevManifest || diff.modelChanged)) {
      const ens = await store.ensureCollection(qEmb.dimensions);
      if (!ens.ok) return failWithFallback(ens.code, ens.message, ens.status ? { status: ens.status } : null);
    }

    const qRes = await store.query(qEmb.embeddings[0], 16);
    if (!qRes.ok) return failWithFallback(qRes.code, qRes.message, qRes.status ? { status: qRes.status } : null);

    const terms = tokenizeQuery(qText);
    const vectorHits = qRes.hits.flatMap((hit) => {
      const chunk = currentChunks.get(hit.id);
      const note = notesByPath.get(typeof hit.payload?.file === 'string' ? hit.payload.file : chunk?.file);
      return note ? [{
        source: note.is_document ? 'document' : 'note', location: note.path, excerpt: buildChunkExcerpt(chunk, note, terms),
        how_reached: 'search:vector', score: hit.score, id: note.id, title: note.title, path: note.path,
        in_links: note.backlinks?.length ?? 0, out_links: note.outgoing_links?.length ?? note.raw_links?.length ?? 0, is_index: Boolean(note.is_index),
      }] : [];
    });

    const graphHits = Array.isArray(graphResult.results) ? graphResult.results : [];
    const fused = fuseReciprocalRank(graphHits, vectorHits, 60, 8);
    updateTraceForFusedHits(tracePath, safeRunId, qText.toLowerCase(), fused, graphHits.length === 0);
    writeVectorStatus(dataDir, workspaceRootReal, { ok: true, behind_by: 0 }, statusMeta);
    return { ...graphResult, results: fused, search_mode: 'hybrid_rrf' };
  } catch {
    return failWithFallback('vector_error', 'Vector retrieval failed unexpectedly.');
  }
}

/** User-triggered batched builder: embeds all missing/changed chunks and deletes stale ones with cancellation support. */
export async function buildVectorIndex({
  workspaceRoot, pluginDataDir, settings = {}, env = process.env, batchSize = DEFAULT_VECTOR_BATCH_SIZE, signal, isCancelled, timeoutMs = 15_000,
} = {}) {
  const { vectorStore, raw } = parseVectorSettings(settings);
  const emptyCounts = { embedded: 0, deleted: 0, skipped: 0, total_chunks: 0, collection: '', model: '', dimensions: 0, cancelled: false };
  if (vectorStore === 'none') return { status: 'disabled', reason: 'Vector store is disabled (vector_store is "none").', ...emptyCounts };

  let workspaceRootReal = '';
  let dataDir = '';
  let statusMeta = {};
  try {
    if (!workspaceRoot) return { status: 'error', code: 'vector_error', reason: 'Workspace root is required.', ...emptyCounts };
    workspaceRootReal = realRoot(workspaceRoot);
    dataDir = pluginDataDir ? path.resolve(pluginDataDir) : path.join(workspaceRootReal, '.prometheon', 'plugins', 'knowledge');
    const envCheck = checkVectorEnv(raw, env);
    if (!envCheck.ok) { writeVectorStatus(dataDir, workspaceRootReal, { ok: false, reason: envCheck.message }); return { status: 'error', code: envCheck.code, reason: envCheck.message, ...emptyCounts }; }
    const { currentChunks } = loadNotesAndChunks(workspaceRootReal, dataDir, raw);
    const manifestFile = vectorManifestPath(dataDir, workspaceRootReal);
    const diff = diffChunks(currentChunks, loadVectorManifest(manifestFile, workspaceRootReal), workspaceRootReal, envCheck.model);
    statusMeta = { model: envCheck.model, collection: diff.collection };
    const skipped = currentChunks.size - diff.changed.length;
    const embeddingsClient = createEmbeddingsClient({ settings: raw, env, timeoutMs });
    const store = createVectorStore({ workspaceRoot: workspaceRootReal, settings: raw, env, model: envCheck.model, timeoutMs });
    const res = await applyChunkDiff({
      ...diff, model: envCheck.model, workspaceRootReal, manifestFile, embeddingsClient, store,
      batchSize: clamp(batchSize, DEFAULT_VECTOR_BATCH_SIZE, 1, 128),
      aborted: () => Boolean(signal?.aborted || (typeof isCancelled === 'function' && isCancelled())),
      persistEachBatch: true,
    });
    const base = { embedded: res.embedded, deleted: res.deleted, skipped, total_chunks: currentChunks.size, collection: diff.collection, model: envCheck.model, dimensions: res.dimensions };
    if (res.cancelled) return { status: 'cancelled', ...base, cancelled: true };
    if (!res.ok) { writeVectorStatus(dataDir, workspaceRootReal, { ok: false, reason: res.message }, statusMeta); return { status: 'error', code: res.code, reason: res.message, ...base, cancelled: false }; }
    writeVectorStatus(dataDir, workspaceRootReal, { ok: true, behind_by: 0 }, statusMeta);
    return { status: 'ok', ...base, cancelled: false };
  } catch {
    if (dataDir) writeVectorStatus(dataDir, workspaceRootReal, { ok: false, reason: 'Vector index build failed unexpectedly.' }, statusMeta);
    return { status: 'error', code: 'vector_error', reason: 'Vector index build failed unexpectedly.', ...emptyCounts };
  }
}
