#!/usr/bin/env node
// Development-only script: installs sibling plugins (`../plugins/*`) and language packs
// (`../languages/*`) into a running development flow-daemon instance through its public HTTP API
// (docs/PLUGINS.md §6.12, docs/LANGUAGES.md §7). The themes line adds `../themes/*` here.
//
// Rules enforced by design:
// - Never writes into FLOW_DATA_DIR or any workspace folder.
// - Never gives any host grant and never turns any plugin on.
// - Leaves unchanged extensions alone (`unchanged`, or equal pins with no pending notice).
// - Talks only to loopback development origins.
// - Nothing in the core app invokes or imports this script.
//
// Usage:
//   node scripts/dev/sync-extensions.mjs [--daemon http://127.0.0.1:8421] [--root <parent>] [--wait-ms 15000]
import { existsSync, readdirSync, statSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const PLUGIN_MANIFEST = 'prometheon-plugin.json';
const LANGUAGE_MANIFEST = 'prometheon-language.json';
const DEFAULT_ORIGIN = 'http://127.0.0.1:8421';
const DEFAULT_WAIT_MS = 15_000;
const LOOPBACK_HOSTS = new Set(['127.0.0.1', 'localhost', '::1', '[::1]']);

/**
 * Normalizes a daemon origin URL and verifies it points to a loopback host.
 * @param {string} raw
 * @returns {string}
 */
export function normalizeDevOrigin(raw) {
  let url;
  try {
    url = new URL(raw);
  } catch {
    throw new Error(`Invalid daemon origin URL: ${raw}`);
  }
  if (url.protocol !== 'http:' && url.protocol !== 'https:') {
    throw new Error(`Daemon origin must use http or https: ${raw}`);
  }
  if (!LOOPBACK_HOSTS.has(url.hostname)) {
    throw new Error(
      `Refusing to sync extensions to non-loopback host '${url.hostname}'; sync-extensions is for the local development instance only.`,
    );
  }
  return url.origin;
}

/**
 * Compares two PluginPin wire values by kind and value.
 * @param {{ kind: string, hash?: string, commit?: string } | null | undefined} a
 * @param {{ kind: string, hash?: string, commit?: string } | null | undefined} b
 * @returns {boolean}
 */
export function pinsEqual(a, b) {
  if (!a || !b || a.kind !== b.kind) return false;
  if (a.kind === 'content_hash') return a.hash === b.hash;
  if (a.kind === 'commit') return a.commit === b.commit;
  return false;
}

/**
 * Lists sibling extension folders inside `<rootDir>/plugins` and `<rootDir>/languages`
 * that hold a root manifest file. Pure read-only discovery.
 * @param {string} rootDir
 * @returns {{ plugins: string[], languages: string[] }}
 */
export function discoverExtensions(rootDir) {
  const find = (subdir, manifestName) => {
    const base = join(rootDir, subdir);
    let entries;
    try {
      entries = readdirSync(base);
    } catch {
      return [];
    }
    const found = [];
    for (const name of entries.sort()) {
      if (name.startsWith('.')) continue;
      const full = resolve(base, name);
      try {
        if (!statSync(full).isDirectory()) continue;
      } catch {
        continue;
      }
      if (existsSync(join(full, manifestName))) {
        found.push(full);
      }
    }
    return found;
  };
  return {
    plugins: find('plugins', PLUGIN_MANIFEST),
    languages: find('languages', LANGUAGE_MANIFEST),
  };
}

/**
 * Waits until `<origin>/api/health` answers 2xx, or throws after `waitMs`.
 * @param {string} origin
 * @param {number} waitMs
 * @param {typeof fetch} fetchImpl
 */
export async function waitForDaemon(origin, waitMs, fetchImpl = fetch) {
  const deadline = Date.now() + Math.max(0, waitMs);
  let lastError = 'no response';
  for (;;) {
    try {
      const res = await fetchImpl(`${origin}/api/health`);
      if (res.ok) return;
      lastError = `HTTP ${res.status}`;
    } catch (err) {
      lastError = err instanceof Error ? err.message : String(err);
    }
    if (Date.now() >= deadline) {
      throw new Error(`Daemon at ${origin} did not become ready within ${waitMs}ms (${lastError})`);
    }
    await new Promise((r) => setTimeout(r, 150));
  }
}

async function readJson(res) {
  const text = await res.text();
  if (!text) return null;
  try {
    return JSON.parse(text);
  } catch {
    return { detail: text };
  }
}

function refusalCode(payload, kind) {
  if (!payload || typeof payload !== 'object') return undefined;
  const field = kind === 'plugin' ? payload.plugin_refusal : payload.language_refusal;
  if (field && typeof field === 'object' && typeof field.code === 'string') {
    return field.code;
  }
  return undefined;
}

function errorSummary(res, payload, kind) {
  const code = refusalCode(payload, kind);
  const detail =
    payload && typeof payload.detail === 'string'
      ? payload.detail
      : payload && typeof payload.message === 'string'
        ? payload.message
        : `HTTP ${res.status}`;
  return code ? `${code}: ${detail}` : detail;
}

function compatibilityReason(compat) {
  if (!compat || typeof compat !== 'object') return 'incompatible';
  if (compat.status === 'needs_newer_core') {
    return `needs core ${compat.min} (running ${compat.core})`;
  }
  if (compat.status === 'incompatible' && compat.reason && typeof compat.reason === 'object') {
    const r = compat.reason;
    if (r.kind === 'host_api_out_of_range') {
      return `needs host_api ${r.min}..${r.max} (running ${r.host})`;
    }
    if (typeof r.kind === 'string') return r.kind;
  }
  return typeof compat.status === 'string' ? compat.status : 'incompatible';
}

async function requestJson(fetchImpl, origin, url, init) {
  const res = await fetchImpl(url, {
    ...init,
    headers: {
      'content-type': 'application/json',
      origin,
      ...(init?.headers ?? {}),
    },
  });
  const payload = await readJson(res);
  return { res, payload };
}

async function syncPlugin(origin, folderPath, installedIds, fetchImpl) {
  const source = { kind: 'local_folder', path: folderPath };
  const previewRes = await requestJson(fetchImpl, origin, `${origin}/api/plugins/preview`, {
    method: 'POST',
    body: JSON.stringify(source),
  });
  if (!previewRes.res.ok) {
    return {
      kind: 'plugin',
      path: folderPath,
      status: 'failed',
      reason: errorSummary(previewRes.res, previewRes.payload, 'plugin'),
    };
  }
  const preview = previewRes.payload;
  const id = preview?.manifest?.plugin_id;
  if (typeof id !== 'string' || id.length === 0) {
    return { kind: 'plugin', path: folderPath, status: 'failed', reason: 'preview missing manifest.plugin_id' };
  }
  if (preview?.compatibility?.status !== 'compatible' || !preview.pin || !preview.notice?.notice_hash) {
    return {
      kind: 'plugin',
      id,
      path: folderPath,
      status: 'skipped',
      reason: compatibilityReason(preview?.compatibility),
    };
  }

  if (!installedIds.has(id)) {
    const installRes = await requestJson(fetchImpl, origin, `${origin}/api/plugins/install`, {
      method: 'POST',
      body: JSON.stringify({
        source,
        approved_review_hash: preview.review_hash,
        expected_pin: preview.pin,
        confirmed_notice_hash: preview.notice.notice_hash,
      }),
    });
    if (!installRes.res.ok) {
      return {
        kind: 'plugin',
        id,
        path: folderPath,
        status: 'failed',
        reason: errorSummary(installRes.res, installRes.payload, 'plugin'),
      };
    }
    installedIds.add(id);
    return { kind: 'plugin', id, path: folderPath, status: 'installed' };
  }

  // Already installed: check for updates via apply: false (docs/PLUGINS.md §6.12 step 4).
  const checkRes = await requestJson(fetchImpl, origin, `${origin}/api/plugins/${encodeURIComponent(id)}/update`, {
    method: 'POST',
    body: JSON.stringify({ apply: false }),
  });
  if (!checkRes.res.ok) {
    return {
      kind: 'plugin',
      id,
      path: folderPath,
      status: 'failed',
      reason: errorSummary(checkRes.res, checkRes.payload, 'plugin'),
    };
  }
  const check = checkRes.payload;
  if (pinsEqual(check?.from_pin, check?.to_pin) && !check?.notice) {
    return { kind: 'plugin', id, path: folderPath, status: 'unchanged' };
  }
  if (check?.compatibility?.status !== 'compatible' || !check?.to_pin || !check?.review_hash) {
    return {
      kind: 'plugin',
      id,
      path: folderPath,
      status: 'skipped',
      reason: compatibilityReason(check?.compatibility),
    };
  }

  const updateBody = {
    apply: true,
    approved_review_hash: check.review_hash,
    expected_pin: check.to_pin,
    ...(check.notice?.notice_hash ? { confirmed_notice_hash: check.notice.notice_hash } : {}),
  };
  const applyRes = await requestJson(fetchImpl, origin, `${origin}/api/plugins/${encodeURIComponent(id)}/update`, {
    method: 'POST',
    body: JSON.stringify(updateBody),
  });
  if (!applyRes.res.ok) {
    const code = refusalCode(applyRes.payload, 'plugin');
    if (applyRes.res.status === 409 && (code === 'in_use' || code === 'run_in_progress')) {
      return {
        kind: 'plugin',
        id,
        path: folderPath,
        status: 'deferred',
        reason: code,
      };
    }
    return {
      kind: 'plugin',
      id,
      path: folderPath,
      status: 'failed',
      reason: errorSummary(applyRes.res, applyRes.payload, 'plugin'),
    };
  }
  return { kind: 'plugin', id, path: folderPath, status: 'updated' };
}

async function syncLanguage(origin, folderPath, fetchImpl) {
  const source = { kind: 'folder', path: folderPath };
  const previewRes = await requestJson(fetchImpl, origin, `${origin}/api/languages/preview`, {
    method: 'POST',
    body: JSON.stringify(source),
  });
  if (!previewRes.res.ok) {
    return {
      kind: 'language',
      path: folderPath,
      status: 'failed',
      reason: errorSummary(previewRes.res, previewRes.payload, 'language'),
    };
  }
  const preview = previewRes.payload;
  const tag = preview?.manifest?.language;
  if (typeof tag !== 'string' || tag.length === 0) {
    return { kind: 'language', path: folderPath, status: 'failed', reason: 'preview missing manifest.language' };
  }
  if (preview?.compatibility?.status === 'needs_newer_core') {
    return {
      kind: 'language',
      id: tag,
      path: folderPath,
      status: 'skipped',
      reason: compatibilityReason(preview.compatibility),
    };
  }
  // docs/LANGUAGES.md §7 step 2: unchanged content is already installed.
  if (preview?.unchanged === true) {
    return { kind: 'language', id: tag, path: folderPath, status: 'unchanged' };
  }
  if (!preview?.notice?.notice_hash) {
    return { kind: 'language', id: tag, path: folderPath, status: 'failed', reason: 'preview missing notice hash' };
  }
  const installBody = {
    source,
    confirmed_notice_hash: preview.notice.notice_hash,
    ...(preview.replaces_version !== undefined ? { replace: true } : {}),
  };
  const installRes = await requestJson(fetchImpl, origin, `${origin}/api/languages`, {
    method: 'POST',
    body: JSON.stringify(installBody),
  });
  if (!installRes.res.ok) {
    return {
      kind: 'language',
      id: tag,
      path: folderPath,
      status: 'failed',
      reason: errorSummary(installRes.res, installRes.payload, 'language'),
    };
  }
  const status =
    installRes.res.status === 200
      ? 'unchanged'
      : preview.replaces_version !== undefined
        ? 'updated'
        : 'installed';
  return { kind: 'language', id: tag, path: folderPath, status };
}

/**
 * Syncs all sibling plugins and language packs under `rootDir` into the dev daemon at `origin`.
 * @param {{ origin?: string, rootDir: string, waitMs?: number, fetchImpl?: typeof fetch, log?: (line: string) => void }} options
 * @returns {Promise<{ results: Array<{ kind: string, id?: string, path: string, status: string, reason?: string }>, failures: number }>}
 */
export async function syncExtensions(options) {
  const origin = normalizeDevOrigin(options.origin ?? DEFAULT_ORIGIN);
  const fetchImpl = options.fetchImpl ?? fetch;
  const log = options.log ?? ((line) => console.log(line));
  const waitMs = options.waitMs ?? 0;
  if (waitMs > 0) {
    await waitForDaemon(origin, waitMs, fetchImpl);
  }
  const { plugins, languages } = discoverExtensions(options.rootDir);
  const results = [];

  if (plugins.length > 0) {
    const listRes = await requestJson(fetchImpl, origin, `${origin}/api/plugins`, { method: 'GET' });
    if (!listRes.res.ok) {
      throw new Error(`GET /api/plugins failed: ${errorSummary(listRes.res, listRes.payload, 'plugin')}`);
    }
    const installedIds = new Set(
      (listRes.payload?.installed ?? [])
        .map((entry) => entry?.manifest?.plugin_id)
        .filter((id) => typeof id === 'string'),
    );
    for (const folderPath of plugins) {
      const result = await syncPlugin(origin, folderPath, installedIds, fetchImpl);
      results.push(result);
      log(formatResult(result));
    }
  }

  for (const folderPath of languages) {
    const result = await syncLanguage(origin, folderPath, fetchImpl);
    results.push(result);
    log(formatResult(result));
  }

  const failures = results.filter((r) => r.status === 'failed').length;
  return { results, failures };
}

function formatResult(r) {
  const label = r.id ?? r.path;
  const suffix = r.reason ? ` (${r.reason})` : '';
  return `sync-extensions: ${r.kind} ${label}: ${r.status}${suffix}`;
}

function parseArgs(argv) {
  let origin = process.env.FLOW_DAEMON_ORIGIN ?? DEFAULT_ORIGIN;
  let rootDir = resolve(import.meta.dirname, '..', '..', '..');
  let waitMs = DEFAULT_WAIT_MS;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const next = argv[i + 1];
    if (arg === '--daemon' && next !== undefined) {
      origin = next;
      i += 1;
    } else if (arg === '--root' && next !== undefined) {
      rootDir = resolve(next);
      i += 1;
    } else if (arg === '--wait-ms' && next !== undefined) {
      const parsed = Number(next);
      if (!Number.isFinite(parsed) || parsed < 0) {
        throw new Error(`Invalid --wait-ms value: ${next}`);
      }
      waitMs = parsed;
      i += 1;
    } else {
      throw new Error(`Unknown or incomplete argument: ${arg}`);
    }
  }
  return { origin, rootDir, waitMs };
}

const isMain = process.argv[1] !== undefined && import.meta.url === pathToFileURL(resolve(process.argv[1])).href;
if (isMain) {
  try {
    const opts = parseArgs(process.argv.slice(2));
    const { failures } = await syncExtensions(opts);
    if (failures > 0) {
      process.exitCode = 1;
    }
  } catch (err) {
    console.error(`sync-extensions: ${err instanceof Error ? err.message : String(err)}`);
    process.exitCode = 1;
  }
}
