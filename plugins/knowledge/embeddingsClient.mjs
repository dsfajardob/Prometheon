import http from 'node:http';
import https from 'node:https';

export const DEFAULT_EMBEDDINGS_ENV = Object.freeze({
  url: 'KNOWLEDGE_EMBEDDINGS_URL',
  model: 'KNOWLEDGE_EMBEDDINGS_MODEL',
  apiKey: 'KNOWLEDGE_EMBEDDINGS_API_KEY',
});
const ENV_NAME_RE = /^[A-Za-z_][A-Za-z0-9_]*$/;

export const resolveEnvVarName = (configured, fallback) =>
  configured === undefined || configured === null || configured === '' ? fallback
    : typeof configured === 'string' && ENV_NAME_RE.test(configured.trim()) ? configured.trim() : null;

export const readEnvValue = (env, varName) =>
  varName && ENV_NAME_RE.test(varName) && typeof env?.[varName] === 'string' ? env[varName].trim() : '';

export function httpRequest(urlStr, { method = 'GET', headers = {}, body, timeoutMs = 15_000 } = {}) {
  let parsed;
  try { parsed = new URL(urlStr); } catch { return Promise.resolve({ ok: false }); }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return Promise.resolve({ ok: false });

  const payload = body !== undefined ? Buffer.from(JSON.stringify(body), 'utf8') : null;
  const reqHeaders = payload ? { ...headers, 'content-type': 'application/json', 'content-length': String(payload.byteLength) } : { ...headers };
  const transport = parsed.protocol === 'https:' ? https : http;

  return new Promise((resolve) => {
    let settled = false;
    const done = (r) => { if (!settled) { settled = true; resolve(r); } };
    const req = transport.request(parsed, { method, headers: reqHeaders, timeout: timeoutMs }, (res) => {
      const chunks = [];
      res.on('data', (c) => chunks.push(Buffer.isBuffer(c) ? c : Buffer.from(c)));
      res.on('end', () => done({ ok: true, status: res.statusCode ?? 0, text: Buffer.concat(chunks).toString('utf8') }));
      res.on('error', () => done({ ok: false }));
    });
    req.on('timeout', () => { req.destroy(); done({ ok: false }); });
    req.on('error', () => done({ ok: false }));
    if (payload) req.write(payload);
    req.end();
  });
}

function buildEmbeddingsEndpoint(rawUrl) {
  let parsed;
  try { parsed = new URL(rawUrl); } catch { return null; }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return null;
  const p = parsed.pathname.replace(/\/+$/, '');
  parsed.pathname = p.endsWith('/embeddings') ? p : `${p}/embeddings`;
  return parsed.toString();
}

function parseEmbeddingsResponse(body, expectedCount) {
  if (!body || typeof body !== 'object' || !Array.isArray(body.data) || body.data.length !== expectedCount) return null;
  const items = body.data
    .map((e, i) => ({ order: typeof e?.index === 'number' && Number.isInteger(e.index) ? e.index : i, vec: e?.embedding }))
    .sort((a, b) => a.order - b.order);
  const embeddings = [];
  let dimensions = 0;
  for (const { vec } of items) {
    if (!Array.isArray(vec) || vec.length === 0 || (dimensions && vec.length !== dimensions)) return null;
    if (!vec.every((v) => typeof v === 'number' && Number.isFinite(v))) return null;
    dimensions = vec.length;
    embeddings.push(vec);
  }
  return { embeddings, dimensions };
}

/** OpenAI-compatible embeddings client: reads env values ONLY at call time, never logs/writes/returns them. */
export function createEmbeddingsClient({ settings = {}, env = process.env, timeoutMs = 15_000 } = {}) {
  const urlVar = resolveEnvVarName(settings.embeddings_url_env, DEFAULT_EMBEDDINGS_ENV.url);
  const modelVar = resolveEnvVarName(settings.embeddings_model_env, DEFAULT_EMBEDDINGS_ENV.model);
  const keyVar = resolveEnvVarName(settings.embeddings_api_key_env, DEFAULT_EMBEDDINGS_ENV.apiKey);

  return {
    envNames: Object.freeze({ url: urlVar, model: modelVar, apiKey: keyVar }),
    async embed(inputs) {
      if (!Array.isArray(inputs) || inputs.some((x) => typeof x !== 'string')) {
        return { ok: false, code: 'invalid_response', message: 'Embedding input must be an array of strings.' };
      }
      if (!urlVar) return { ok: false, code: 'env_not_set', env_var: 'embeddings_url_env', message: 'Invalid embeddings URL environment variable name.' };
      if (!modelVar) return { ok: false, code: 'env_not_set', env_var: 'embeddings_model_env', message: 'Invalid embeddings model environment variable name.' };

      const baseUrl = readEnvValue(env, urlVar);
      if (!baseUrl) return { ok: false, code: 'env_not_set', env_var: urlVar, message: `Environment variable ${urlVar} is not set.` };
      const model = readEnvValue(env, modelVar);
      if (!model) return { ok: false, code: 'env_not_set', env_var: modelVar, message: `Environment variable ${modelVar} is not set.` };
      const apiKey = keyVar ? readEnvValue(env, keyVar) : '';
      if (inputs.length === 0) return { ok: true, embeddings: [], dimensions: 0 };

      const endpoint = buildEmbeddingsEndpoint(baseUrl);
      if (!endpoint) return { ok: false, code: 'endpoint_unreachable', message: 'Embeddings endpoint URL is invalid or unreachable.' };

      const res = await httpRequest(endpoint, { method: 'POST', headers: apiKey ? { authorization: `Bearer ${apiKey}` } : {}, body: { model, input: inputs }, timeoutMs });
      if (!res.ok) return { ok: false, code: 'endpoint_unreachable', message: 'Embeddings endpoint could not be reached.' };
      if (res.status < 200 || res.status >= 300) return { ok: false, code: 'http_error', status: res.status, message: `Embeddings endpoint returned HTTP ${res.status}.` };

      let body;
      try { body = JSON.parse(res.text); } catch { return { ok: false, code: 'invalid_response', message: 'Embeddings endpoint returned non-JSON data.' }; }
      const parsed = parseEmbeddingsResponse(body, inputs.length);
      return parsed ? { ok: true, ...parsed } : { ok: false, code: 'invalid_response', message: 'Embeddings endpoint returned an invalid response.' };
    },
  };
}
