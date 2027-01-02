// Offline + real-daemon tests for scripts/dev/sync-extensions.mjs (Line C C10 + Themes KIT-04).
// Run: node --test scripts/dev/sync-extensions.test.mjs
// Optional env: FLOW_DAEMON_BIN or PROMETHEON_BIN=/path/to/flow-daemon
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import path, { join, resolve } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  discoverExtensions,
  listThemeFolders,
  normalizeDaemonOrigin,
  normalizeDevOrigin,
  parseArgs,
  pinsEqual,
  syncExtensions,
  syncThemes,
} from './sync-extensions.mjs';

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const SCRIPT_PATH = join(SCRIPT_DIR, 'sync-extensions.mjs');
const REPO_ROOT = resolve(SCRIPT_DIR, '..', '..');
const FIXTURES_DIR = join(REPO_ROOT, 'tests', 'fixtures', 'themes');
const EXE = process.platform === 'win32' ? '.exe' : '';

function makeTempDir(prefix = 'sync-ext-') {
  return realpathSync(mkdtempSync(join(tmpdir(), prefix)));
}

function writeJson(filePath, value) {
  writeFileSync(filePath, JSON.stringify(value, null, 2));
}

function writeThemeFolder(
  root,
  folderName,
  manifest,
  themeJson = { tokens: { shared: { radius: { md: 6 } } } },
  extras = {},
) {
  const dir = join(root, folderName);
  mkdirSync(dir, { recursive: true });
  writeJson(join(dir, 'prometheon-theme.json'), manifest);
  writeJson(join(dir, 'theme.json'), themeJson);
  for (const [rel, content] of Object.entries(extras)) {
    const target = join(dir, rel);
    mkdirSync(path.dirname(target), { recursive: true });
    writeFileSync(target, content);
  }
  return dir;
}

function findDaemonBinary() {
  const candidates = [
    process.env.FLOW_DAEMON_BIN,
    process.env.PROMETHEON_BIN,
    process.env.CARGO_TARGET_DIR ? join(process.env.CARGO_TARGET_DIR, 'debug', `flow-daemon${EXE}`) : undefined,
    join(REPO_ROOT, 'target', 'debug', `flow-daemon${EXE}`),
  ].filter((p) => typeof p === 'string' && p.length > 0);
  return candidates.find((p) => existsSync(p)) ?? null;
}

async function startStubDaemon(handler) {
  const seen = [];
  const server = createServer((req, res) => {
    const chunks = [];
    req.on('data', (chunk) => chunks.push(chunk));
    req.on('end', () => {
      const raw = Buffer.concat(chunks).toString('utf8');
      const body = raw.length > 0 ? JSON.parse(raw) : null;
      const ownOrigin = `http://127.0.0.1:${server.address().port}`;
      seen.push({ method: req.method, url: req.url, origin: req.headers.origin, body });
      if (req.method !== 'GET' && req.headers.origin !== ownOrigin) {
        res.writeHead(403, { 'content-type': 'application/json' });
        res.end(JSON.stringify({ detail: 'Origin forbidden' }));
        return;
      }
      const reply = (status, payload) => {
        res.writeHead(status, { 'content-type': 'application/json' });
        res.end(payload === undefined ? '' : JSON.stringify(payload));
      };
      handler({ req, body, reply, seen });
    });
  });
  await new Promise((res) => server.listen(0, '127.0.0.1', res));
  const origin = `http://127.0.0.1:${server.address().port}`;
  return {
    origin,
    seen,
    close: () => new Promise((res) => server.close(res)),
  };
}

async function startIsolatedDaemon(binPath, dataDir) {
  const child = spawn(binPath, ['--data-dir', dataDir, '--host', '127.0.0.1', '--port', '0', '--no-open'], {
    stdio: ['ignore', 'pipe', 'pipe'],
    env: { ...process.env, FLOW_DISABLE_OS_OPEN: '1' },
  });
  const origin = await new Promise((resolveOrigin, rejectOrigin) => {
    let output = '';
    const timer = setTimeout(() => {
      rejectOrigin(new Error(`flow-daemon did not report its origin in time. Output:\n${output}`));
    }, 30_000);
    const onData = (chunk) => {
      output += chunk.toString('utf8');
      const match = /http:\/\/127\.0\.0\.1:\d+/.exec(output);
      if (match) {
        clearTimeout(timer);
        resolveOrigin(match[0]);
      }
    };
    child.stdout.on('data', onData);
    child.stderr.on('data', onData);
    child.once('error', (err) => {
      clearTimeout(timer);
      rejectOrigin(err);
    });
    child.once('exit', (code, signal) => {
      clearTimeout(timer);
      rejectOrigin(new Error(`flow-daemon exited early (code=${String(code)}, signal=${String(signal)}). Output:\n${output}`));
    });
  });
  const stop = async () => {
    if (child.exitCode !== null || child.signalCode !== null) return;
    child.kill('SIGTERM');
    await new Promise((r) => {
      const t = setTimeout(() => {
        child.kill('SIGKILL');
        r();
      }, 3_000);
      child.once('exit', () => {
        clearTimeout(t);
        r();
      });
    });
  };
  return { origin, stop };
}

function createFixtureRoot(baseDir) {
  const pluginsDir = join(baseDir, 'plugins');
  const languagesDir = join(baseDir, 'languages');
  const themesDir = join(baseDir, 'themes');
  mkdirSync(pluginsDir, { recursive: true });
  mkdirSync(languagesDir, { recursive: true });
  mkdirSync(themesDir, { recursive: true });

  writeFileSync(join(pluginsDir, 'README.md'), '# plugins');
  mkdirSync(join(pluginsDir, 'empty-dir'), { recursive: true });
  writeFileSync(join(languagesDir, 'README.md'), '# languages');

  const pluginDir = join(pluginsDir, 'fixture-plugin');
  mkdirSync(pluginDir, { recursive: true });
  writeJson(join(pluginDir, 'prometheon-plugin.json'), {
    schema_version: 1,
    plugin_id: 'fixture-plugin',
    name: 'Fixture Plugin',
    version: '1.0.0',
    description: 'Minimal test plugin for sync-extensions.',
    author: 'Test Author',
    license: 'MIT',
    capabilities: ['skill'],
    skill_file: 'SKILL.md',
  });
  writeFileSync(join(pluginDir, 'SKILL.md'), '# Fixture skill\n');

  const futurePluginDir = join(pluginsDir, 'future-plugin');
  mkdirSync(futurePluginDir, { recursive: true });
  writeJson(join(futurePluginDir, 'prometheon-plugin.json'), {
    schema_version: 2,
    plugin_id: 'future-plugin',
    name: 'Future Plugin',
    version: '1.0.0',
    description: 'Needs a newer host API.',
    capabilities: ['skill'],
    skill_file: 'SKILL.md',
    host_api: { min: 99, max: 99 },
  });
  writeFileSync(join(futurePluginDir, 'SKILL.md'), '# Future skill\n');

  const langDir = join(languagesDir, 'qps');
  mkdirSync(langDir, { recursive: true });
  writeJson(join(langDir, 'prometheon-language.json'), {
    schema_version: 1,
    language: 'qps',
    name: 'Pseudo',
    english_name: 'Pseudo',
    version: '1.0.0',
    author: 'Test Translator',
    license: 'MIT',
    core: { min: '0.1.0' },
    catalog: 'catalog.json',
  });
  writeJson(join(langDir, 'catalog.json'), { 'language.label': '[Language v1]' });

  const futureLangDir = join(languagesDir, 'qpt');
  mkdirSync(futureLangDir, { recursive: true });
  writeJson(join(futureLangDir, 'prometheon-language.json'), {
    schema_version: 1,
    language: 'qpt',
    name: 'Future Pseudo',
    version: '1.0.0',
    author: 'Test Translator',
    core: { min: '99.0.0' },
    catalog: 'catalog.json',
  });
  writeJson(join(futureLangDir, 'catalog.json'), { 'language.label': '[Future]' });

  cpSync(join(FIXTURES_DIR, 'sentinel'), join(themesDir, 'sentinel'), { recursive: true });

  return { pluginDir, langDir, themesDir };
}

void test('origin validation, pin comparison, and CLI parseArgs work cleanly', () => {
  assert.equal(normalizeDaemonOrigin('http://127.0.0.1:8421'), 'http://127.0.0.1:8421');
  assert.equal(normalizeDevOrigin('http://127.0.0.1:8421/'), 'http://127.0.0.1:8421');
  assert.equal(normalizeDaemonOrigin('http://localhost:9000'), 'http://localhost:9000');
  assert.equal(normalizeDaemonOrigin('http://[::1]:8421'), 'http://[::1]:8421');

  for (const bad of [
    'not-a-url',
    'ftp://127.0.0.1:8421',
    'http://example.com:8421',
    'http://user:pass@127.0.0.1:8421',
    'http://127.0.0.1:8421/api',
    'http://127.0.0.1:8421?x=1',
    'http://127.0.0.1:8421#top',
  ]) {
    assert.throws(() => normalizeDaemonOrigin(bad), bad);
  }

  assert.equal(pinsEqual({ kind: 'content_hash', hash: 'a' }, { kind: 'content_hash', hash: 'a' }), true);
  assert.equal(pinsEqual({ kind: 'content_hash', hash: 'a' }, { kind: 'content_hash', hash: 'b' }), false);
  assert.equal(pinsEqual({ kind: 'commit', commit: 'abc' }, { kind: 'commit', commit: 'abc' }), true);
  assert.equal(pinsEqual({ kind: 'commit', commit: 'abc' }, { kind: 'content_hash', hash: 'abc' }), false);
  assert.equal(pinsEqual(null, { kind: 'content_hash', hash: 'a' }), false);

  const parsed = parseArgs([], { FLOW_DAEMON_ORIGIN: 'http://127.0.0.1:9999' }, '/tmp/t');
  assert.equal(parsed.help, false);
  assert.equal(parsed.daemonOrigin, 'http://127.0.0.1:9999');
  assert.equal(parsed.themesDir, '/tmp/t');
  assert.deepEqual(parseArgs(['--help']), { help: true });
  assert.throws(() => parseArgs(['--bogus']), /Unknown argument/);
  assert.throws(() => parseArgs(['--daemon']), /Missing value/);
});

void test('listThemeFolders skips missing dirs, hidden entries, files, symlinks, and non-packs', () => {
  assert.deepEqual(listThemeFolders(join(tmpdir(), 'definitely-missing-kit04-dir')), []);

  const root = makeTempDir('kit04-list-');
  try {
    const valid = writeThemeFolder(root, 'alpha', { id: 'alpha' });
    writeThemeFolder(root, '.hidden', { id: 'hidden' });
    mkdirSync(join(root, 'no-manifest'));
    writeFileSync(join(root, 'README.md'), 'not a folder');
    symlinkSync(valid, join(root, 'linked-folder'));

    const symlinkManifestDir = join(root, 'beta-symlink-manifest');
    mkdirSync(symlinkManifestDir);
    symlinkSync(join(valid, 'prometheon-theme.json'), join(symlinkManifestDir, 'prometheon-theme.json'));

    assert.deepEqual(listThemeFolders(root), [valid, symlinkManifestDir]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

void test('syncThemes installs, skips unchanged, replaces updates, keeps raw CSS off, and continues past refusals', async () => {
  const root = makeTempDir('kit04-stub-');
  try {
    writeThemeFolder(root, '01-bad', { id: 'bad' });
    writeThemeFolder(root, '02-newer', { id: 'newer' });
    writeThemeFolder(root, '03-alpha', { id: 'alpha', version: '1.0.0', author: 'Ada' });
    writeThemeFolder(root, '04-raw', { id: 'rawpack', version: '1.2.0', author: 'Grace', raw_css: 'raw.css' });

    const state = new Map();
    const logs = [];
    const errors = [];

    const stub = await startStubDaemon(({ req, body, reply }) => {
      if (req.method === 'POST' && req.url === '/api/themes/preview') {
        const folder = path.basename(body.path);
        if (folder === '01-bad') {
          return reply(422, {
            detail: 'theme.json#/radius: must be between 0 and 24.',
            theme_refusal: { code: 'out_of_bounds', path: 'theme.json#/radius', min: 0, max: 24 },
          });
        }
        if (folder === '02-newer') {
          return reply(200, {
            manifest: { id: 'newer', version: '1.0.0', author: 'Test' },
            compatibility: { status: 'needs_newer_core', core: '0.1.0', min: '9.0.0' },
            notice: { id: 'newer', version: '1.0.0', author: 'Test', notice_hash: 'h-newer' },
          });
        }
        if (folder === '03-alpha') {
          const cur = state.get('alpha');
          const ver = cur?.nextVersion ?? '1.0.0';
          const hash = `hash-alpha-${ver}`;
          return reply(200, {
            manifest: { id: 'alpha', version: ver, author: 'Ada' },
            compatibility: { status: 'compatible' },
            notice: { id: 'alpha', version: ver, author: 'Ada', notice_hash: hash },
            replaces_version: cur ? cur.version : null,
            unchanged: cur?.hash === hash,
          });
        }
        if (folder === '04-raw') {
          const cur = state.get('rawpack');
          return reply(200, {
            manifest: { id: 'rawpack', version: '1.2.0', author: 'Grace', raw_css: 'raw.css' },
            compatibility: { status: 'compatible' },
            notice: {
              id: 'rawpack',
              version: '1.2.0',
              author: 'Grace',
              raw_css: { bytes: 20, notice_hash: 'raw-hash-never-confirmed' },
              notice_hash: 'hash-raw-1',
            },
            replaces_version: null,
            unchanged: cur?.hash === 'hash-raw-1',
          });
        }
      }

      if (req.method === 'POST' && req.url === '/api/themes') {
        assert.equal(body.dev, true, 'must mark origin as dev');
        assert.equal('confirmed_raw_css_notice_hash' in body, false, 'must never confirm raw CSS');
        const folder = path.basename(body.source.path);
        if (folder === '03-alpha') {
          const cur = state.get('alpha');
          const ver = cur?.nextVersion ?? '1.0.0';
          assert.equal(body.replace, cur !== undefined);
          state.set('alpha', { version: ver, hash: `hash-alpha-${ver}`, nextVersion: ver });
          return reply(201, { manifest: { id: 'alpha', version: ver, author: 'Ada' }, record: { origin: 'dev' } });
        }
        if (folder === '04-raw') {
          assert.equal(body.replace, false);
          state.set('rawpack', { version: '1.2.0', hash: 'hash-raw-1' });
          return reply(201, {
            manifest: { id: 'rawpack', version: '1.2.0', author: 'Grace' },
            raw_css: { bytes: 20, notice_hash: 'raw-hash-never-confirmed' },
            record: { origin: 'dev' },
          });
        }
      }

      return reply(404, { detail: `unexpected ${req.method} ${req.url}` });
    });

    try {
      const first = await syncThemes({
        daemonUrl: stub.origin,
        themesDir: root,
        log: (l) => logs.push(l),
        error: (l) => errors.push(l),
      });
      assert.equal(first.refused.length, 2);
      assert.deepEqual(first.refused.map((r) => r.code), ['out_of_bounds', 'needs_newer_core']);
      assert.equal(first.installed.length, 2);
      assert.equal(first.replaced.length, 0);
      assert.equal(first.unchanged.length, 0);
      assert.ok(logs.some((l) => l.includes('installed rawpack v1.2.0 by Grace (raw CSS not enabled)')));
      assert.ok(stub.seen.every((s) => s.url === '/api/themes/preview' || s.url === '/api/themes'));

      const installsBefore = stub.seen.filter((s) => s.url === '/api/themes').length;
      const second = await syncThemes({ daemonUrl: stub.origin, themesDir: root, log: () => {}, error: () => {} });
      assert.equal(second.unchanged.length, 2);
      assert.equal(stub.seen.filter((s) => s.url === '/api/themes').length, installsBefore);

      state.set('alpha', { ...state.get('alpha'), nextVersion: '1.1.0' });
      const third = await syncThemes({ daemonUrl: stub.origin, themesDir: root, log: () => {}, error: () => {} });
      assert.equal(third.replaced.length, 1);
      assert.equal(third.replaced[0].previousVersion, '1.0.0');
      assert.equal(third.replaced[0].version, '1.1.0');
    } finally {
      await stub.close();
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

void test('CLI returns exit 2 on bad usage, 0 when all ok, and 1 when any pack is refused', async () => {
  const bad = spawnSync(process.execPath, [SCRIPT_PATH, '--unknown'], { encoding: 'utf8' });
  assert.equal(bad.status, 2);

  const root = makeTempDir('kit04-cli-');
  const stub = await startStubDaemon(({ req, body, reply }) => {
    if (req.url === '/api/themes/preview') {
      if (path.basename(body.path) === 'bad') {
        return reply(422, { detail: 'Reserved id', theme_refusal: { code: 'builtin_theme', id: 'safe' } });
      }
      return reply(200, {
        manifest: { id: 'good', version: '1.0.0', author: 'Test' },
        compatibility: { status: 'compatible' },
        notice: { id: 'good', version: '1.0.0', author: 'Test', notice_hash: 'h1' },
        unchanged: true,
      });
    }
    return reply(404, {});
  });
  try {
    writeThemeFolder(root, 'good', { id: 'good' });
    const okRun = await new Promise((res) => {
      const child = spawn(process.execPath, [SCRIPT_PATH, '--daemon', stub.origin, '--themes-dir', root], {
        stdio: ['ignore', 'pipe', 'pipe'],
      });
      let stdout = '';
      let stderr = '';
      child.stdout.on('data', (c) => (stdout += c));
      child.stderr.on('data', (c) => (stderr += c));
      child.on('close', (code) => res({ code, stdout, stderr }));
    });
    assert.equal(okRun.code, 0, okRun.stderr);
    assert.match(okRun.stdout, /skipped good v1\.0\.0 \(unchanged\)/);

    writeThemeFolder(root, 'bad', { id: 'safe' });
    const refusedRun = await new Promise((res) => {
      const child = spawn(process.execPath, [SCRIPT_PATH, '--daemon', stub.origin, '--themes-dir', root], {
        stdio: ['ignore', 'pipe', 'pipe'],
      });
      let stdout = '';
      let stderr = '';
      child.stdout.on('data', (c) => (stdout += c));
      child.stderr.on('data', (c) => (stderr += c));
      child.on('close', (code) => res({ code, stdout, stderr }));
    });
    assert.equal(refusedRun.code, 1);
    assert.match(refusedRun.stderr, /\[builtin_theme\]/);
  } finally {
    await stub.close();
    rmSync(root, { recursive: true, force: true });
  }
});

void test('against an isolated flow-daemon: syncExtensions syncs plugins, languages, and themes cleanly', async (t) => {
  const daemonBin = findDaemonBinary();
  if (!daemonBin) {
    t.skip('flow-daemon binary not built (set FLOW_DAEMON_BIN or PROMETHEON_BIN to run real-daemon test)');
    return;
  }

  const tmp = makeTempDir('prometheon-sync-ext-');
  const dataDir = join(tmp, 'data');
  const siblingRoot = join(tmp, 'workspace');
  mkdirSync(dataDir, { recursive: true });
  mkdirSync(siblingRoot, { recursive: true });
  const { pluginDir, langDir, themesDir } = createFixtureRoot(siblingRoot);

  // Add raw-CSS theme fixture so we verify raw CSS stays off and appearance settings stay untouched.
  const validFixture = JSON.parse(readFileSync(join(FIXTURES_DIR, 'hostile', '_valid.json'), 'utf8')).files;
  writeThemeFolder(
    themesDir,
    'raw-fixture',
    {
      ...validFixture['prometheon-theme.json'],
      id: 'raw-fixture',
      name: 'Raw Fixture',
      raw_css: 'raw.css',
      touches: ['tokens', 'raw_css'],
    },
    validFixture['theme.json'],
    { 'raw.css': ':root { --raw-fixture-marker: 1; }\n' },
  );

  const discovered = discoverExtensions(siblingRoot);
  assert.equal(discovered.plugins.length, 2);
  assert.equal(discovered.languages.length, 2);
  assert.equal(discovered.themes.length, 2);

  const daemon = await startIsolatedDaemon(daemonBin, dataDir);
  const logs = [];
  const log = (line) => logs.push(line);

  try {
    // 1. First sync installs compatible plugins, languages, and themes.
    const first = await syncExtensions({ origin: daemon.origin, rootDir: siblingRoot, waitMs: 5_000, log });
    assert.equal(first.failures, 0, logs.join('\n'));
    const byKey = (res) => new Map(res.map((r) => [`${r.kind}:${r.id}`, r.status]));
    assert.deepEqual(
      byKey(first.results),
      new Map([
        ['plugin:fixture-plugin', 'installed'],
        ['plugin:future-plugin', 'skipped'],
        ['language:qps', 'installed'],
        ['language:qpt', 'skipped'],
        ['theme:raw-fixture', 'installed'],
        ['theme:sentinel', 'installed'],
      ]),
    );

    const pluginsRes = await fetch(`${daemon.origin}/api/plugins`).then((r) => r.json());
    const installedPlugin = pluginsRes.installed.find((e) => e.manifest.plugin_id === 'fixture-plugin');
    assert.ok(installedPlugin);
    assert.equal(installedPlugin.state, 'off');
    assert.equal(installedPlugin.record.app_enabled, false);
    assert.equal(installedPlugin.record.grants ?? null, null);

    const themesRes = await fetch(`${daemon.origin}/api/themes`).then((r) => r.json());
    assert.deepEqual(
      themesRes.installed.map((x) => x.manifest.id).sort((a, b) => a.localeCompare(b)),
      ['raw-fixture', 'sentinel'],
    );
    const rawPack = themesRes.installed.find((x) => x.manifest.id === 'raw-fixture');
    assert.equal(rawPack.record.origin, 'dev');
    assert.equal(rawPack.report.raw_css?.used, false);

    const settingsRes = await fetch(`${daemon.origin}/api/settings`).then((r) => r.json());
    assert.equal(settingsRes.appearance?.theme_pack ?? null, null);
    assert.equal(settingsRes.appearance?.raw_theme_css ?? false, false);

    // 2. Second sync leaves unchanged extensions alone.
    const second = await syncExtensions({ origin: daemon.origin, rootDir: siblingRoot, log });
    assert.equal(second.failures, 0, logs.join('\n'));
    assert.deepEqual(
      byKey(second.results),
      new Map([
        ['plugin:fixture-plugin', 'unchanged'],
        ['plugin:future-plugin', 'skipped'],
        ['language:qps', 'unchanged'],
        ['language:qpt', 'skipped'],
        ['theme:raw-fixture', 'unchanged'],
        ['theme:sentinel', 'unchanged'],
      ]),
    );

    // 3. Modifying plugin, language, and theme updates them cleanly.
    writeJson(join(pluginDir, 'prometheon-plugin.json'), {
      schema_version: 1,
      plugin_id: 'fixture-plugin',
      name: 'Fixture Plugin',
      version: '1.1.0',
      description: 'Updated test plugin for sync-extensions.',
      author: 'Test Author',
      license: 'MIT',
      capabilities: ['skill'],
      skill_file: 'SKILL.md',
    });
    writeJson(join(langDir, 'prometheon-language.json'), {
      schema_version: 1,
      language: 'qps',
      name: 'Pseudo',
      english_name: 'Pseudo',
      version: '1.1.0',
      author: 'Test Translator',
      license: 'MIT',
      core: { min: '0.1.0' },
      catalog: 'catalog.json',
    });
    writeJson(join(langDir, 'catalog.json'), { 'language.label': '[Language v2]' });
    const rawManifestPath = join(themesDir, 'raw-fixture', 'prometheon-theme.json');
    const rawManifest = JSON.parse(readFileSync(rawManifestPath, 'utf8'));
    rawManifest.version = '1.0.1';
    writeJson(rawManifestPath, rawManifest);

    const third = await syncExtensions({ origin: daemon.origin, rootDir: siblingRoot, log });
    assert.equal(third.failures, 0, logs.join('\n'));
    assert.deepEqual(
      byKey(third.results),
      new Map([
        ['plugin:fixture-plugin', 'updated'],
        ['plugin:future-plugin', 'skipped'],
        ['language:qps', 'updated'],
        ['language:qpt', 'skipped'],
        ['theme:raw-fixture', 'updated'],
        ['theme:sentinel', 'unchanged'],
      ]),
    );
  } finally {
    await daemon.stop();
    rmSync(tmp, { recursive: true, force: true });
  }
});
