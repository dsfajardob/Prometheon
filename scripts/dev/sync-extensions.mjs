#!/usr/bin/env node
// Dev-only script that installs sibling theme packs (`../themes/<id>/`) into a running local
// development daemon through the public preview + install routes (KIT-04 / THEMEKIT-03, D-095;
// docs/plan/LINE-C-THEMES.md §6.9).
//
//   node scripts/dev/sync-extensions.mjs [--daemon <url>] [--themes-dir <dir>]
//
// Defaults:
//   --daemon      $FLOW_DAEMON_ORIGIN or http://127.0.0.1:8421
//   --themes-dir  ../themes (relative to the core repo root)
//
// What it never does:
// - Apply a theme (never touches `appearance.theme_pack`).
// - Turn on raw CSS or send `confirmed_raw_css_notice_hash`.
// - Read or write `FLOW_DATA_DIR` directly.
//
// Exit codes:
//   0  Every discovered theme folder was installed, replaced, or skipped as unchanged.
//   1  One or more packs were refused (all folders were still processed).
//   2  Bad usage or the daemon could not be reached.
import { lstatSync, readdirSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const THEME_MANIFEST_FILE = 'prometheon-theme.json';
const DEFAULT_DAEMON_URL = 'http://127.0.0.1:8421';
const LOOPBACK_HOSTS = new Set(['127.0.0.1', '::1', '[::1]', 'localhost']);
const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
export const DEFAULT_THEMES_DIR = path.resolve(SCRIPT_DIR, '..', '..', '..', 'themes');

const USAGE = `Usage: node scripts/dev/sync-extensions.mjs [--daemon <url>] [--themes-dir <dir>]

Installs sibling theme packs from ../themes/<id>/ into a running local dev daemon
via POST /api/themes/preview and POST /api/themes (origin: "dev").

Options:
  --daemon <url>      Loopback daemon origin (default: $FLOW_DAEMON_ORIGIN or ${DEFAULT_DAEMON_URL})
  --themes-dir <dir>  Folder containing theme pack folders (default: ../themes)
  -h, --help          Show this help message`;

/**
 * Validates and normalizes the daemon URL to its origin (`http(s)://<loopback>:<port>`).
 * Refuses credentials, subpaths, queries, fragments, and non-loopback hosts.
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
    throw new Error(`--daemon must be a loopback address, got ${parsed.hostname}`);
  }
  if ((parsed.pathname && parsed.pathname !== '/') || parsed.search || parsed.hash) {
    throw new Error(`--daemon must be an origin without path, query, or fragment: ${rawUrl}`);
  }
  return parsed.origin;
}

/** Parses CLI flags. Throws with a clear message on bad usage; returns `{ help: true }` for -h/--help. */
export function parseArgs(argv, env = process.env, defaultThemesDir = DEFAULT_THEMES_DIR) {
  let daemonUrl = env.FLOW_DAEMON_ORIGIN || DEFAULT_DAEMON_URL;
  let themesDir = defaultThemesDir;

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '-h' || arg === '--help') {
      return { help: true };
    }
    if (arg === '--daemon' || arg === '--themes-dir') {
      const value = argv[i + 1];
      if (!value || value.startsWith('--')) {
        throw new Error(`Missing value for ${arg}`);
      }
      if (arg === '--daemon') daemonUrl = value;
      else themesDir = value;
      i += 1;
      continue;
    }
    throw new Error(`Unknown argument: ${arg}`);
  }

  return {
    help: false,
    daemonOrigin: normalizeDaemonOrigin(daemonUrl),
    themesDir: path.resolve(themesDir),
  };
}

/**
 * Returns sorted absolute paths of sibling theme folders holding a `prometheon-theme.json` entry
 * (regular file or symlink, so the daemon refuses symlinks with its own code). Missing `themesDir`
 * returns an empty list. Hidden entries, plain files, and symlinked folders are skipped.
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
    const folderPath = path.resolve(themesDir, entry.name);
    try {
      lstatSync(path.join(folderPath, THEME_MANIFEST_FILE));
    } catch (err) {
      if (err && typeof err === 'object' && (err.code === 'ENOENT' || err.code === 'ENOTDIR')) continue;
      throw err;
    }
    folders.push(folderPath);
  }
  return folders;
}

async function postJson(fetchImpl, origin, route, body) {
  const res = await fetchImpl(`${origin}${route}`, {
    method: 'POST',
    headers: {
      Origin: origin,
      'Content-Type': 'application/json',
    },
    body: JSON.stringify(body),
  });
  const text = await res.text();
  let parsed = null;
  if (text.trim().length > 0) {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = null;
    }
  }
  return { ok: res.ok, status: res.status, statusText: res.statusText, body: parsed };
}

function isRecord(value) {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

function extractRefusal(response) {
  const body = isRecord(response.body) ? response.body : {};
  const refusal = isRecord(body.theme_refusal) ? body.theme_refusal : null;
  const code = refusal && typeof refusal.code === 'string'
    ? refusal.code
    : `http_${String(response.status)}`;
  const detail = typeof body.detail === 'string' && body.detail.length > 0
    ? body.detail
    : response.statusText || `HTTP ${String(response.status)}`;
  return { code, detail };
}

function compatibilityRefusal(preview) {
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
  const resolvedDir = path.resolve(themesDir);
  const folders = listThemeFolders(resolvedDir);
  const summary = { installed: [], replaced: [], unchanged: [], refused: [] };

  if (folders.length === 0) {
    log(`themes: none found in ${resolvedDir}`);
    return summary;
  }

  for (const folderPath of folders) {
    const name = path.basename(folderPath);
    const source = { kind: 'folder', path: folderPath };

    const previewRes = await postJson(fetchImpl, origin, '/api/themes/preview', source);
    if (!previewRes.ok) {
      const { code, detail } = extractRefusal(previewRes);
      error(`themes: refused ${name} [${code}]: ${detail}`);
      summary.refused.push({ folder: folderPath, name, code, detail });
      continue;
    }

    const preview = isRecord(previewRes.body) ? previewRes.body : {};
    const compatProblem = compatibilityRefusal(preview);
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
    const installRes = await postJson(fetchImpl, origin, '/api/themes', {
      source,
      confirmed_notice_hash: noticeHash,
      replace: replacesVersion !== null,
      dev: true,
    });
    if (!installRes.ok) {
      const { code, detail } = extractRefusal(installRes);
      error(`themes: refused ${name} [${code}]: ${detail}`);
      summary.refused.push({ folder: folderPath, name, code, detail });
      continue;
    }

    const installed = isRecord(installRes.body) ? installRes.body : {};
    const manifest = isRecord(installed.manifest) ? installed.manifest : {};
    const installedId = typeof manifest.id === 'string' ? manifest.id : id;
    const installedVersion = typeof manifest.version === 'string' ? manifest.version : version;
    const installedAuthor = typeof manifest.author === 'string' ? manifest.author : author;

    if (installRes.status === 200) {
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
    const summary = await syncThemes({
      daemonUrl: opts.daemonOrigin,
      themesDir: opts.themesDir,
    });
    return summary.refused.length > 0 ? 1 : 0;
  } catch (err) {
    console.error(`themes: failed to reach daemon at ${opts.daemonOrigin}: ${err instanceof Error ? err.message : String(err)}`);
    return 2;
  }
}

const isEntrypoint =
  process.argv[1] !== undefined && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);

if (isEntrypoint) {
  const code = await main(process.argv.slice(2));
  process.exitCode = code;
}
