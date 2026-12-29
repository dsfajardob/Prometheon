#!/usr/bin/env node
// Development-only script: installs sibling plugins (`../plugins/*`), language packs
// (`../languages/*`), and theme packs (`../themes/*`) into a running development flow-daemon
// instance through its public HTTP API (docs/PLUGINS.md §6.12, docs/LANGUAGES.md §7,
// docs/plan/LINE-C-THEMES.md §6.9).
//
// Rules enforced by design:
// - Never writes into FLOW_DATA_DIR or any workspace folder.
// - Never gives any host grant and never turns any plugin on.
// - Never applies a theme, never turns on raw CSS, and never sends `confirmed_raw_css_notice_hash`.
// - Leaves unchanged extensions alone (`unchanged`, or equal pins with no pending notice).
// - Talks only to loopback development origins.
// - Nothing in the core app invokes or imports this script.
//
// Usage:
//   node scripts/dev/sync-extensions.mjs [--daemon http://127.0.0.1:8421] [--root <parent>] [--themes-dir <dir>] [--wait-ms 15000]
//
// Exit codes:
//   0  Every discovered extension was installed, updated/replaced, skipped as unchanged/incompatible, or deferred.
//   1  One or more extensions were refused or failed (all folders were still processed).
//   2  Bad usage or the daemon could not be reached.
import { existsSync, lstatSync, readdirSync, statSync } from 'node:fs';
import path, { join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const PLUGIN_MANIFEST = 'prometheon-plugin.json';
const LANGUAGE_MANIFEST = 'prometheon-language.json';
const THEME_MANIFEST = 'prometheon-theme.json';
const DEFAULT_ORIGIN = 'http://127.0.0.1:8421';
const DEFAULT_WAIT_MS = 15_000;
const LOOPBACK_HOSTS = new Set(['127.0.0.1', 'localhost', '::1', '[::1]']);
const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
export const DEFAULT_ROOT_DIR = resolve(SCRIPT_DIR, '..', '..', '..');
export const DEFAULT_THEMES_DIR = resolve(DEFAULT_ROOT_DIR, 'themes');

const USAGE = `Usage: node scripts/dev/sync-extensions.mjs [--daemon <url>] [--root <parent>] [--themes-dir <dir>] [--wait-ms <ms>]

Installs sibling plugins (../plugins/*), language packs (../languages/*), and theme packs
(../themes/*) into a running local dev daemon through its public HTTP API.

Options:
  --daemon <url>      Loopback daemon origin (default: $FLOW_DAEMON_ORIGIN or ${DEFAULT_ORIGIN})
  --root <parent>     Workspace folder holding plugins/, languages/, and themes/ (default: ..)
  --themes-dir <dir>  Folder containing theme pack folders (default: <root>/themes)
  --wait-ms <ms>      Wait up to <ms> for /api/health before syncing (default: ${DEFAULT_WAIT_MS})
  -h, --help          Show this help message`;

/**
 * Validates and normalizes the daemon URL to its origin (`http(s)://<loopback>:<port>`).
 * Refuses credentials, subpaths, queries, fragments, and non-loopback hosts.
 * @param {string} rawUrl
 * @returns {string}
 */
export function normalizeDaemonOrigin(rawUrl) {
  let parsed;
  try {
    parsed = new URL(rawUrl);
  } catch {
    throw new Error(`Invalid --daemon URL: ${rawUrl}`);
  }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    throw new Error(`--daemon must use http or https: ${rawUrl}`);
  }
  if (parsed.username || parsed.password) {
    throw new Error('--daemon URL must not contain credentials');
  }
  if (!LOOPBACK_HOSTS.has(parsed.hostname.toLowerCase())) {
    throw new Error(
      `Refusing to sync extensions to non-loopback host '${parsed.hostname}'; sync-extensions is for the local development instance only.`,
    );
  }
  if ((parsed.pathname && parsed.pathname !== '/') || parsed.search || parsed.hash) {
    throw new Error(`--daemon must be an origin without path, query, or fragment: ${rawUrl}`);
  }
  return parsed.origin;
}

/** Alias matching the Line C helper export name. */
export function normalizeDevOrigin(raw) {
  return normalizeDaemonOrigin(raw);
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
 * Returns sorted absolute paths of sibling theme folders holding a `prometheon-theme.json` entry
 * (regular file or symlink, so the daemon refuses symlinks with its own code). Missing `themesDir`
 * returns an empty list. Hidden entries, plain files, and symlinked folders are skipped.
 * @param {string} themesDir
 * @returns {string[]}
 */
export function listThemeFolders(themesDir) {
  let entries;
  try {
    entries = readdirSync(themesDir, { withFileTypes: true });
  } catch (err) {
    if (err && typeof err === 'object' && err.code === 'ENOENT') return [];
    throw err;
  }

  const folders = [];
  const sorted = [...entries].sort((a, b) => a.name.localeCompare(b.name, 'en'));
  for (const entry of sorted) {
    if (entry.name.startsWith('.') || !entry.isDirectory()) continue;
    const folderPath = resolve(themesDir, entry.name);
    try {
      lstatSync(join(folderPath, THEME_MANIFEST));
    } catch (err) {
      if (err && typeof err === 'object' && (err.code === 'ENOENT' || err.code === 'ENOTDIR')) continue;
      throw err;
    }
    folders.push(folderPath);
  }
  return folders;
}

/**
 * Lists sibling extension folders inside `<rootDir>/plugins`, `<rootDir>/languages`, and
 * `<themesDir>` (defaulting to `<rootDir>/themes`) that hold a root manifest file.
 * @param {string} rootDir
 * @param {string} [themesDir]
 * @returns {{ plugins: string[], languages: string[], themes: string[] }}
 */
export function discoverExtensions(rootDir, themesDir = join(rootDir, 'themes')) {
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
    themes: listThemeFolders(themesDir),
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
  if (!text || text.trim().length === 0) return null;
  try {
    return JSON.parse(text);
  } catch {
    return { detail: text };
  }
}

function isRecord(value) {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

function refusalCode(payload, kind) {
  if (!isRecord(payload)) return undefined;
  const field =
    kind === 'plugin'
      ? payload.plugin_refusal
      : kind === 'language'
        ? payload.language_refusal
        : payload.theme_refusal;
  if (isRecord(field) && typeof field.code === 'string') {
    return field.code;
  }
  return undefined;
}

function errorSummary(res, payload, kind) {
  const code = refusalCode(payload, kind);
  const detail =
    isRecord(payload) && typeof payload.detail === 'string' && payload.detail.length > 0
      ? payload.detail
      : isRecord(payload) && typeof payload.message === 'string' && payload.message.length > 0
        ? payload.message
        : res.statusText || `HTTP ${res.status}`;
  return code ? `${code}: ${detail}` : detail;
}

function compatibilityReason(compat) {
  if (!isRecord(compat)) return 'incompatible';
  if (compat.status === 'needs_newer_core') {
    return `needs core ${compat.min} (running ${compat.core})`;
  }
  if (compat.status === 'unsupported_schema_version') {
    return `unsupported format ${String(compat.schema_version ?? '?')}`;
  }
  if (compat.status === 'incompatible' && isRecord(compat.reason)) {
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

function extractThemeRefusal(res, payload) {
  const code = refusalCode(payload, 'theme') ?? `http_${String(res.status)}`;
  const detail =
    isRecord(payload) && typeof payload.detail === 'string' && payload.detail.length > 0
      ? payload.detail
      : res.statusText || `HTTP ${String(res.status)}`;
  return { code, detail };
}

function themeCompatibilityRefusal(preview) {
  const compat = isRecord(preview.compatibility) ? preview.compatibility : null;
  if (!compat) return null;
  if (compat.status === 'needs_newer_core') {
    const min = typeof compat.min === 'string' ? compat.min : '?';
    const core = typeof compat.core === 'string' ? compat.core : '?';
    return { code: 'needs_newer_core', detail: `It needs Prometheon ${min}; this is ${core}.` };
  }
  if (compat.status === 'unsupported_schema_version') {
    const ver = compat.schema_version ?? '?';
    return { code: 'unsupported_schema_version', detail: `Unsupported theme pack format ${String(ver)}.` };
  }
  return null;
}

/**
 * Previews and installs (or replaces) every sibling theme folder under `themesDir` via the
 * daemon's public HTTP routes. Returns a structured summary and never throws for a refused pack.
 */
export async function syncThemes({
  daemonUrl,
  themesDir = DEFAULT_THEMES_DIR,
  fetchImpl = fetch,
  log = (line) => console.log(line),
  error = (line) => console.error(line),
}) {
  const origin = normalizeDaemonOrigin(daemonUrl);
  const resolvedDir = resolve(themesDir);
  const folders = listThemeFolders(resolvedDir);
  const summary = { installed: [], replaced: [], unchanged: [], refused: [] };

  if (folders.length === 0) {
    log(`themes: none found in ${resolvedDir}`);
    return summary;
  }

  for (const folderPath of folders) {
    const name = path.basename(folderPath);
    const source = { kind: 'folder', path: folderPath };

    const previewRes = await requestJson(fetchImpl, origin, `${origin}/api/themes/preview`, {
      method: 'POST',
      body: JSON.stringify(source),
    });
    if (!previewRes.res.ok) {
      const { code, detail } = extractThemeRefusal(previewRes.res, previewRes.payload);
      error(`themes: refused ${name} [${code}]: ${detail}`);
      summary.refused.push({ folder: folderPath, name, code, detail });
      continue;
    }

    const preview = isRecord(previewRes.payload) ? previewRes.payload : {};
    const compatProblem = themeCompatibilityRefusal(preview);
    if (compatProblem) {
      error(`themes: refused ${name} [${compatProblem.code}]: ${compatProblem.detail}`);
      summary.refused.push({ folder: folderPath, name, ...compatProblem });
      continue;
    }

    const notice = isRecord(preview.notice) ? preview.notice : {};
    const id = typeof notice.id === 'string' && notice.id.length > 0 ? notice.id : name;
    const version = typeof notice.version === 'string' ? notice.version : 'unknown';
    const author = typeof notice.author === 'string' ? notice.author : 'unknown';

    if (preview.unchanged === true) {
      log(`themes: skipped ${id} v${version} (unchanged)`);
      summary.unchanged.push({ folder: folderPath, id, version, author });
      continue;
    }

    const noticeHash = typeof notice.notice_hash === 'string' ? notice.notice_hash : '';
    if (noticeHash.length === 0) {
      const detail = 'Preview response did not include notice.notice_hash.';
      error(`themes: refused ${name} [invalid_preview]: ${detail}`);
      summary.refused.push({ folder: folderPath, name, code: 'invalid_preview', detail });
      continue;
    }

    const replacesVersion =
      typeof preview.replaces_version === 'string' && preview.replaces_version.length > 0
        ? preview.replaces_version
        : null;

    // Never send `confirmed_raw_css_notice_hash` and never touch appearance settings.
    const installRes = await requestJson(fetchImpl, origin, `${origin}/api/themes`, {
      method: 'POST',
      body: JSON.stringify({
        source,
        confirmed_notice_hash: noticeHash,
        replace: replacesVersion !== null,
        dev: true,
      }),
    });
    if (!installRes.res.ok) {
      const { code, detail } = extractThemeRefusal(installRes.res, installRes.payload);
      error(`themes: refused ${name} [${code}]: ${detail}`);
      summary.refused.push({ folder: folderPath, name, code, detail });
      continue;
    }

    const installed = isRecord(installRes.payload) ? installRes.payload : {};
    const manifest = isRecord(installed.manifest) ? installed.manifest : {};
    const installedId = typeof manifest.id === 'string' ? manifest.id : id;
    const installedVersion = typeof manifest.version === 'string' ? manifest.version : version;
    const installedAuthor = typeof manifest.author === 'string' ? manifest.author : author;

    if (installRes.res.status === 200) {
      log(`themes: skipped ${installedId} v${installedVersion} (unchanged)`);
      summary.unchanged.push({
        folder: folderPath,
        id: installedId,
        version: installedVersion,
        author: installedAuthor,
      });
      continue;
    }

    const hasRawCss = Boolean(notice.raw_css || installed.raw_css);
    const rawNote = hasRawCss ? ' (raw CSS not enabled)' : '';
    if (replacesVersion !== null) {
      log(
        `themes: replaced ${installedId} v${replacesVersion} -> v${installedVersion} by ${installedAuthor}${rawNote} (${folderPath})`,
      );
      summary.replaced.push({
        folder: folderPath,
        id: installedId,
        version: installedVersion,
        previousVersion: replacesVersion,
        author: installedAuthor,
        rawCssPresent: hasRawCss,
      });
    } else {
      log(`themes: installed ${installedId} v${installedVersion} by ${installedAuthor}${rawNote} (${folderPath})`);
      summary.installed.push({
        folder: folderPath,
        id: installedId,
        version: installedVersion,
        author: installedAuthor,
        rawCssPresent: hasRawCss,
      });
    }
  }

  return summary;
}

/**
 * Syncs all sibling plugins, language packs, and theme packs under `rootDir` (and optional
 * `themesDir`, defaulting to `<rootDir>/themes`) into the dev daemon at `origin`.
 * @param {{ origin?: string, rootDir: string, themesDir?: string, waitMs?: number, fetchImpl?: typeof fetch, log?: (line: string) => void, error?: (line: string) => void }} options
 * @returns {Promise<{ results: Array<{ kind: string, id?: string, path: string, status: string, reason?: string }>, failures: number }>}
 */
export async function syncExtensions(options) {
  const origin = normalizeDevOrigin(options.origin ?? DEFAULT_ORIGIN);
  const fetchImpl = options.fetchImpl ?? fetch;
  const log = options.log ?? ((line) => console.log(line));
  const error = options.error ?? ((line) => console.error(line));
  const waitMs = options.waitMs ?? 0;
  if (waitMs > 0) {
    await waitForDaemon(origin, waitMs, fetchImpl);
  }
  const themesDir = options.themesDir ?? join(options.rootDir, 'themes');
  const { plugins, languages, themes } = discoverExtensions(options.rootDir, themesDir);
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

  if (themes.length > 0) {
    const themeSummary = await syncThemes({ daemonUrl: origin, themesDir, fetchImpl, log, error });
    for (const entry of themeSummary.installed) {
      results.push({ kind: 'theme', id: entry.id, path: entry.folder, status: 'installed' });
    }
    for (const entry of themeSummary.replaced) {
      results.push({ kind: 'theme', id: entry.id, path: entry.folder, status: 'updated' });
    }
    for (const entry of themeSummary.unchanged) {
      results.push({ kind: 'theme', id: entry.id, path: entry.folder, status: 'unchanged' });
    }
    for (const entry of themeSummary.refused) {
      if (entry.code === 'needs_newer_core' || entry.code === 'unsupported_schema_version') {
        results.push({ kind: 'theme', id: entry.name, path: entry.folder, status: 'skipped', reason: `${entry.code}: ${entry.detail}` });
      } else {
        results.push({ kind: 'theme', id: entry.name, path: entry.folder, status: 'failed', reason: `${entry.code}: ${entry.detail}` });
      }
    }
  }

  const failures = results.filter((r) => r.status === 'failed').length;
  return { results, failures };
}

function formatResult(r) {
  const label = r.id ?? r.path;
  const suffix = r.reason ? ` (${r.reason})` : '';
  return `sync-extensions: ${r.kind} ${label}: ${r.status}${suffix}`;
}

/**
 * Parses CLI flags. Throws with a clear message on bad usage; returns `{ help: true }` for -h/--help.
 */
export function parseArgs(argv, env = process.env, defaultThemesDir = DEFAULT_THEMES_DIR) {
  let daemonUrl = env.FLOW_DAEMON_ORIGIN || DEFAULT_ORIGIN;
  let rootDir = DEFAULT_ROOT_DIR;
  let themesDir = defaultThemesDir;
  let explicitThemesDir = false;
  let explicitRoot = false;
  let waitMs = DEFAULT_WAIT_MS;
  let explicitWaitMs = false;

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '-h' || arg === '--help') {
      return { help: true };
    }
    if (arg === '--daemon' || arg === '--themes-dir' || arg === '--root' || arg === '--wait-ms') {
      const value = argv[i + 1];
      if (!value || value.startsWith('--')) {
        throw new Error(`Missing value for ${arg}`);
      }
      if (arg === '--daemon') daemonUrl = value;
      else if (arg === '--themes-dir') {
        themesDir = value;
        explicitThemesDir = true;
      } else if (arg === '--root') {
        rootDir = value;
        explicitRoot = true;
      } else if (arg === '--wait-ms') {
        const parsed = Number(value);
        if (!Number.isFinite(parsed) || parsed < 0) {
          throw new Error(`Invalid --wait-ms value: ${value}`);
        }
        waitMs = parsed;
        explicitWaitMs = true;
      }
      i += 1;
      continue;
    }
    throw new Error(`Unknown argument: ${arg}`);
  }

  const resolvedRoot = resolve(rootDir);
  const resolvedThemes = explicitThemesDir
    ? resolve(themesDir)
    : explicitRoot
      ? join(resolvedRoot, 'themes')
      : resolve(themesDir);

  return {
    help: false,
    daemonOrigin: normalizeDaemonOrigin(daemonUrl),
    rootDir: resolvedRoot,
    themesDir: resolvedThemes,
    themesOnly: explicitThemesDir && !explicitRoot,
    waitMs: explicitWaitMs ? waitMs : explicitThemesDir && !explicitRoot ? 0 : DEFAULT_WAIT_MS,
  };
}

async function main(argv) {
  let opts;
  try {
    opts = parseArgs(argv);
  } catch (err) {
    console.error(err instanceof Error ? err.message : String(err));
    console.error(USAGE);
    return 2;
  }
  if (opts.help) {
    console.log(USAGE);
    return 0;
  }

  try {
    if (opts.themesOnly) {
      const summary = await syncThemes({
        daemonUrl: opts.daemonOrigin,
        themesDir: opts.themesDir,
      });
      return summary.refused.length > 0 ? 1 : 0;
    }
    const { failures } = await syncExtensions({
      origin: opts.daemonOrigin,
      rootDir: opts.rootDir,
      themesDir: opts.themesDir,
      waitMs: opts.waitMs,
    });
    return failures > 0 ? 1 : 0;
  } catch (err) {
    console.error(
      `sync-extensions: failed to reach daemon at ${opts.daemonOrigin}: ${err instanceof Error ? err.message : String(err)}`,
    );
    return 2;
  }
}

const isEntrypoint =
  process.argv[1] !== undefined && import.meta.url === pathToFileURL(resolve(process.argv[1])).href;

if (isEntrypoint) {
  const code = await main(process.argv.slice(2));
  process.exitCode = code;
}
