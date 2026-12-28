// Offline + real-daemon tests for scripts/dev/sync-extensions.mjs (KIT-04 / THEMEKIT-03).
// Run: node --test scripts/dev/sync-extensions.test.mjs
// Optional env: PROMETHEON_BIN=/path/to/flow-daemon (otherwise checks local target/ debug builds).
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  listThemeFolders,
  normalizeDaemonOrigin,
  parseArgs,
  syncThemes,
} from './sync-extensions.mjs';

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const SCRIPT_PATH = path.join(SCRIPT_DIR, 'sync-extensions.mjs');
const REPO_ROOT = path.resolve(SCRIPT_DIR, '..', '..');
const FIXTURES_DIR = path.join(REPO_ROOT, 'tests', 'fixtures', 'themes');

function makeTempDir(prefix = 'kit04-sync-') {
  return mkdtempSync(path.join(tmpdir(), prefix));
}

function writeThemeFolder(root, folderName, manifest, themeJson = { tokens: { shared: { radius: { md: 6 } } } }, extras = {}) {
  const dir = path.join(root, folderName);
  mkdirSync(dir, { recursive: true });
  writeFileSync(path.join(dir, 'prometheon-theme.json'), JSON.stringify(manifest, null, 2));
  writeFileSync(path.join(dir, 'theme.json'), JSON.stringify(themeJson, null, 2));
  for (const [rel, content] of Object.entries(extras)) {
    const target = path.join(dir, rel);
    mkdirSync(path.dirname(target), { recursive: true });
    writeFileSync(target, content);
  }
  return dir;
}

function findDaemonBinary() {
  if (process.env.PROMETHEON_BIN && existsSync(process.env.PROMETHEON_BIN)) {
    return process.env.PROMETHEON_BIN;
  }
  const candidates = [
    path.join(REPO_ROOT, 'target', 'debug', 'flow-daemon'),
    path.resolve(REPO_ROOT, '..', '..', 'target', 'wt-KIT-04', 'debug', 'flow-daemon'),
  ];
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
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const origin = `http://127.0.0.1:${server.address().port}`;
  return {
    origin,
    seen,
    close: () => new Promise((resolve) => server.close(resolve)),
  };
}

void test('normalizeDaemonOrigin accepts loopback origins and refuses unsafe URLs', () => {
  assert.equal(normalizeDaemonOrigin('http://127.0.0.1:8421'), 'http://127.0.0.1:8421');
  assert.equal(normalizeDaemonOrigin('http://127.0.0.1:8421/'), 'http://127.0.0.1:8421');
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
});

void test('parseArgs validates flags and respects FLOW_DAEMON_ORIGIN', () => {
  const parsed = parseArgs([], { FLOW_DAEMON_ORIGIN: 'http://127.0.0.1:9999' }, '/tmp/t');
  assert.deepEqual(parsed, {
    help: false,
    daemonOrigin: 'http://127.0.0.1:9999',
    themesDir: '/tmp/t',
  });
  assert.deepEqual(parseArgs(['--help']), { help: true });
  assert.throws(() => parseArgs(['--bogus']), /Unknown argument/);
  assert.throws(() => parseArgs(['--daemon']), /Missing value/);
});

void test('listThemeFolders skips missing dirs, hidden entries, files, symlinks, and non-packs', () => {
  assert.deepEqual(listThemeFolders(path.join(tmpdir(), 'definitely-missing-kit04-dir')), []);

  const root = makeTempDir();
  try {
    const valid = writeThemeFolder(root, 'alpha', { id: 'alpha' });
    writeThemeFolder(root, '.hidden', { id: 'hidden' });
    mkdirSync(path.join(root, 'no-manifest'));
    writeFileSync(path.join(root, 'README.md'), 'not a folder');
    symlinkSync(valid, path.join(root, 'linked-folder'));

    // A symlinked manifest file IS passed through so the daemon refuses it with its own code.
    const symlinkManifestDir = path.join(root, 'beta-symlink-manifest');
    mkdirSync(symlinkManifestDir);
    symlinkSync(path.join(valid, 'prometheon-theme.json'), path.join(symlinkManifestDir, 'prometheon-theme.json'));

    assert.deepEqual(listThemeFolders(root), [valid, symlinkManifestDir]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

void test('syncThemes installs, skips unchanged, replaces updates, keeps raw CSS off, and continues past refusals', async () => {
  const root = makeTempDir();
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
        assert.equal(body.confirmed_raw_css_notice_hash, undefined);
        const folder = path.basename(body.source.path);
        if (folder === '03-alpha') {
          const cur = state.get('alpha');
          const ver = cur?.nextVersion ?? '1.0.0';
          assert.equal(body.replace, cur !== undefined);
          state.set('alpha', { version: ver, hash: `hash-alpha-${ver}`, nextVersion: ver });
          return reply(201, {
            manifest: { id: 'alpha', version: ver, author: 'Ada' },
            record: { origin: 'dev' },
          });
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
      // First pass: 2 refused, 2 installed (rawpack without confirming raw CSS).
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
      assert.ok(errors.some((l) => l.includes('[out_of_bounds]')));
      assert.ok(errors.some((l) => l.includes('[needs_newer_core]')));
      assert.ok(logs.some((l) => l.includes('installed alpha v1.0.0 by Ada')));
      assert.ok(logs.some((l) => l.includes('installed rawpack v1.2.0 by Grace (raw CSS not enabled)')));

      // Never touched settings or raw-css routes.
      assert.ok(stub.seen.every((s) => s.url === '/api/themes/preview' || s.url === '/api/themes'));

      // Second pass: alpha and rawpack are skipped without POST /api/themes.
      const installsBefore = stub.seen.filter((s) => s.url === '/api/themes').length;
      const second = await syncThemes({
        daemonUrl: stub.origin,
        themesDir: root,
        log: (l) => logs.push(l),
        error: (l) => errors.push(l),
      });
      assert.equal(second.installed.length, 0);
      assert.equal(second.unchanged.length, 2);
      assert.equal(stub.seen.filter((s) => s.url === '/api/themes').length, installsBefore);

      // Third pass: alpha updates to 1.1.0 -> replaced with replace: true.
      state.set('alpha', { ...state.get('alpha'), nextVersion: '1.1.0' });
      const third = await syncThemes({
        daemonUrl: stub.origin,
        themesDir: root,
        log: (l) => logs.push(l),
        error: (l) => errors.push(l),
      });
      assert.equal(third.replaced.length, 1);
      assert.equal(third.replaced[0].previousVersion, '1.0.0');
      assert.equal(third.replaced[0].version, '1.1.0');
      assert.ok(logs.some((l) => l.includes('replaced alpha v1.0.0 -> v1.1.0 by Ada')));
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

  const root = makeTempDir();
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
    const okRun = await new Promise((resolve) => {
      const child = spawn(process.execPath, [SCRIPT_PATH, '--daemon', stub.origin, '--themes-dir', root], {
        stdio: ['ignore', 'pipe', 'pipe'],
      });
      let stdout = '';
      let stderr = '';
      child.stdout.on('data', (c) => (stdout += c));
      child.stderr.on('data', (c) => (stderr += c));
      child.on('close', (code) => resolve({ code, stdout, stderr }));
    });
    assert.equal(okRun.code, 0, okRun.stderr);
    assert.match(okRun.stdout, /skipped good v1\.0\.0 \(unchanged\)/);

    writeThemeFolder(root, 'bad', { id: 'safe' });
    const refusedRun = await new Promise((resolve) => {
      const child = spawn(process.execPath, [SCRIPT_PATH, '--daemon', stub.origin, '--themes-dir', root], {
        stdio: ['ignore', 'pipe', 'pipe'],
      });
      let stdout = '';
      let stderr = '';
      child.stdout.on('data', (c) => (stdout += c));
      child.stderr.on('data', (c) => (stderr += c));
      child.on('close', (code) => resolve({ code, stdout, stderr }));
    });
    assert.equal(refusedRun.code, 1);
    assert.match(refusedRun.stderr, /\[builtin_theme\]/);
    assert.match(refusedRun.stdout, /skipped good v1\.0\.0 \(unchanged\)/);
  } finally {
    await stub.close();
    rmSync(root, { recursive: true, force: true });
  }
});

async function startIsolatedDaemon(binPath, dataDir) {
  const child = spawn(binPath, ['--data-dir', dataDir, '--port', '0', '--no-open'], {
    stdio: ['ignore', 'pipe', 'pipe'],
    env: { ...process.env, FLOW_DISABLE_OS_OPEN: '1' },
  });
  let output = '';
  const origin = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`daemon did not start in 30s:\n${output}`)), 30_000);
    const onData = (chunk) => {
      output += chunk.toString('utf8');
      const match = output.match(/Prometheon is running at (http:\/\/127\.0\.0\.1:\d+)/);
      if (match) {
        clearTimeout(timer);
        resolve(match[1]);
      }
    };
    child.stdout.on('data', onData);
    child.stderr.on('data', onData);
    child.once('exit', (code) => {
      clearTimeout(timer);
      reject(new Error(`daemon exited early with ${String(code)}:\n${output}`));
    });
  });
  return {
    origin,
    stop: async () => {
      child.kill('SIGTERM');
      await new Promise((resolve) => child.once('exit', resolve));
    },
  };
}

void test('against an isolated flow-daemon: installs fixture themes once, skips on rerun, replaces updates, leaves settings and raw CSS off', async (t) => {
  const daemonBin = findDaemonBinary();
  if (!daemonBin) {
    t.skip('flow-daemon binary not built (set PROMETHEON_BIN to run real-daemon integration test)');
    return;
  }

  const root = makeTempDir('kit04-daemon-');
  const dataDir = path.join(root, 'data');
  const themesDir = path.join(root, 'themes');
  mkdirSync(dataDir, { recursive: true });
  mkdirSync(themesDir, { recursive: true });

  // Copy real core fixtures (sentinel + extreme) plus a valid raw-CSS pack and a hostile pack.
  cpSync(path.join(FIXTURES_DIR, 'sentinel'), path.join(themesDir, 'sentinel'), { recursive: true });
  cpSync(path.join(FIXTURES_DIR, 'extreme'), path.join(themesDir, 'extreme'), { recursive: true });

  const validFixture = JSON.parse(readFileSync(path.join(FIXTURES_DIR, 'hostile', '_valid.json'), 'utf8')).files;
  writeThemeFolder(
    themesDir,
    'raw-fixture',
    { ...validFixture['prometheon-theme.json'], id: 'raw-fixture', name: 'Raw Fixture', raw_css: 'raw.css', touches: ['tokens', 'raw_css'] },
    validFixture['theme.json'],
    { 'raw.css': ':root { --raw-fixture-marker: 1; }\n' },
  );
  writeThemeFolder(
    themesDir,
    'zz-hostile',
    { ...validFixture['prometheon-theme.json'], id: 'safe', name: 'Reserved' },
    validFixture['theme.json'],
  );

  const daemon = await startIsolatedDaemon(daemonBin, dataDir);
  try {
    const logs1 = [];
    const errs1 = [];
    const run1 = await syncThemes({
      daemonUrl: daemon.origin,
      themesDir,
      log: (l) => logs1.push(l),
      error: (l) => errs1.push(l),
    });
    assert.deepEqual(run1.installed.map((x) => x.id).sort((a, b) => a.localeCompare(b)), ['extreme', 'raw-fixture', 'sentinel']);
    assert.equal(run1.replaced.length, 0);
    assert.equal(run1.unchanged.length, 0);
    assert.equal(run1.refused.length, 1);
    assert.equal(run1.refused[0].code, 'builtin_theme');
    assert.ok(errs1.some((l) => l.includes('[builtin_theme]')));
    assert.ok(logs1.some((l) => l.includes('raw-fixture') && l.includes('(raw CSS not enabled)')));

    // Verify daemon state: origin is "dev", raw CSS is NOT used, appearance settings untouched.
    const listRes = await fetch(`${daemon.origin}/api/themes`);
    assert.equal(listRes.status, 200);
    const list = await listRes.json();
    assert.deepEqual(list.installed.map((x) => x.manifest.id).sort((a, b) => a.localeCompare(b)), ['extreme', 'raw-fixture', 'sentinel']);
    for (const pack of list.installed) {
      assert.equal(pack.record.origin, 'dev');
      assert.equal(pack.record.confirmed_raw_css_notice_hash, undefined);
    }
    const rawPack = list.installed.find((x) => x.manifest.id === 'raw-fixture');
    assert.equal(rawPack.report.raw_css?.used, false);

    const settingsRes = await fetch(`${daemon.origin}/api/settings`);
    assert.equal(settingsRes.status, 200);
    const settings = await settingsRes.json();
    assert.equal(settings.appearance?.theme_pack ?? null, null);
    assert.equal(settings.appearance?.raw_theme_css ?? false, false);

    // Run 2: every valid pack is skipped as unchanged.
    const run2 = await syncThemes({
      daemonUrl: daemon.origin,
      themesDir,
      log: () => {},
      error: () => {},
    });
    assert.equal(run2.installed.length, 0);
    assert.equal(run2.replaced.length, 0);
    assert.deepEqual(run2.unchanged.map((x) => x.id).sort((a, b) => a.localeCompare(b)), ['extreme', 'raw-fixture', 'sentinel']);
    assert.equal(run2.refused.length, 1);
    assert.equal(run2.refused[0].code, 'builtin_theme');

    // Run 3: bump version of raw-fixture -> replaced with replace: true, raw CSS still unused.
    const rawManifestPath = path.join(themesDir, 'raw-fixture', 'prometheon-theme.json');
    const rawManifest = JSON.parse(readFileSync(rawManifestPath, 'utf8'));
    rawManifest.version = '1.0.1';
    writeFileSync(rawManifestPath, JSON.stringify(rawManifest, null, 2));

    const run3 = await syncThemes({
      daemonUrl: daemon.origin,
      themesDir,
      log: () => {},
      error: () => {},
    });
    assert.equal(run3.replaced.length, 1);
    assert.equal(run3.replaced[0].id, 'raw-fixture');
    assert.equal(run3.replaced[0].previousVersion, '1.0.0');
    assert.equal(run3.replaced[0].version, '1.0.1');
    assert.deepEqual(run3.unchanged.map((x) => x.id).sort((a, b) => a.localeCompare(b)), ['extreme', 'sentinel']);
  } finally {
    await daemon.stop();
    rmSync(root, { recursive: true, force: true });
  }
});
