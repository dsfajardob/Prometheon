// Integration test for scripts/dev/sync-extensions.mjs against an isolated flow-daemon
// (`--data-dir` in a temp folder, `--port 0` ephemeral loopback port) with fixture extensions.
//
// Run: node --test scripts/dev/sync-extensions.test.mjs
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { test } from 'node:test';
import { discoverExtensions, normalizeDevOrigin, pinsEqual, syncExtensions } from './sync-extensions.mjs';

const repoRoot = resolve(import.meta.dirname, '..', '..');
const exe = process.platform === 'win32' ? '.exe' : '';

function findDaemonBinary() {
  const candidates = [
    process.env.FLOW_DAEMON_BIN,
    process.env.CARGO_TARGET_DIR ? join(process.env.CARGO_TARGET_DIR, 'debug', `flow-daemon${exe}`) : undefined,
    join(repoRoot, 'target', 'debug', `flow-daemon${exe}`),
  ].filter((p) => typeof p === 'string' && p.length > 0);
  const found = candidates.find((p) => existsSync(p));
  if (!found) {
    throw new Error(
      `flow-daemon binary not found (checked: ${candidates.join(', ')}). Build it with 'cargo build -p flow-daemon' or set FLOW_DAEMON_BIN.`,
    );
  }
  return found;
}

async function startIsolatedDaemon(dataDir) {
  const bin = findDaemonBinary();
  const child = spawn(bin, ['--data-dir', dataDir, '--host', '127.0.0.1', '--port', '0', '--no-open'], {
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  const origin = await new Promise((resolveOrigin, rejectOrigin) => {
    let output = '';
    const timer = setTimeout(() => {
      rejectOrigin(new Error(`flow-daemon did not report its origin in time. Output:\n${output}`));
    }, 15_000);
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
      rejectOrigin(new Error(`flow-daemon exited early (code=${code}, signal=${signal}). Output:\n${output}`));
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

function writeJson(filePath, value) {
  writeFileSync(filePath, JSON.stringify(value, null, 2));
}

function createFixtureRoot(baseDir) {
  const pluginsDir = join(baseDir, 'plugins');
  const languagesDir = join(baseDir, 'languages');
  mkdirSync(pluginsDir, { recursive: true });
  mkdirSync(languagesDir, { recursive: true });

  // Non-extension noise that must be ignored.
  writeFileSync(join(pluginsDir, 'README.md'), '# plugins');
  mkdirSync(join(pluginsDir, 'empty-dir'), { recursive: true });
  writeFileSync(join(languagesDir, 'README.md'), '# languages');

  // Valid compatible plugin (v1 schema, zero external deps).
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

  // Incompatible plugin asking for a future host_api.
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

  // Valid compatible language pack (`qps` private-use tag).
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
  writeJson(join(langDir, 'catalog.json'), {
    'language.label': '[Language v1]',
  });

  // Language pack needing a newer core.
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
  writeJson(join(futureLangDir, 'catalog.json'), {
    'language.label': '[Future]',
  });

  return { pluginDir, langDir };
}

void test('helpers enforce loopback origins, pin comparison and manifest discovery', () => {
  assert.equal(normalizeDevOrigin('http://127.0.0.1:8421/'), 'http://127.0.0.1:8421');
  assert.equal(normalizeDevOrigin('http://localhost:9000'), 'http://localhost:9000');
  assert.throws(() => normalizeDevOrigin('https://example.com'), /non-loopback/);
  assert.throws(() => normalizeDevOrigin('ftp://127.0.0.1:8421'), /http or https/);

  assert.equal(pinsEqual({ kind: 'content_hash', hash: 'a' }, { kind: 'content_hash', hash: 'a' }), true);
  assert.equal(pinsEqual({ kind: 'content_hash', hash: 'a' }, { kind: 'content_hash', hash: 'b' }), false);
  assert.equal(pinsEqual({ kind: 'commit', commit: 'abc' }, { kind: 'commit', commit: 'abc' }), true);
  assert.equal(pinsEqual({ kind: 'commit', commit: 'abc' }, { kind: 'content_hash', hash: 'abc' }), false);
  assert.equal(pinsEqual(null, { kind: 'content_hash', hash: 'a' }), false);
});

void test('syncExtensions installs, skips unchanged, skips incompatible, updates on change, and gives no grants or enablement', async () => {
  const tmp = realpathSync(mkdtempSync(join(tmpdir(), 'prometheon-sync-ext-')));
  const dataDir = join(tmp, 'data');
  const siblingRoot = join(tmp, 'workspace');
  mkdirSync(dataDir, { recursive: true });
  mkdirSync(siblingRoot, { recursive: true });
  const { pluginDir, langDir } = createFixtureRoot(siblingRoot);

  const discovered = discoverExtensions(siblingRoot);
  assert.equal(discovered.plugins.length, 2);
  assert.equal(discovered.languages.length, 2);

  const daemon = await startIsolatedDaemon(dataDir);
  const logs = [];
  const log = (line) => logs.push(line);

  try {
    // 1. First sync installs compatible extensions and skips incompatible ones.
    const first = await syncExtensions({ origin: daemon.origin, rootDir: siblingRoot, waitMs: 5_000, log });
    assert.equal(first.failures, 0, logs.join('\n'));
    const byKey = (res) => new Map(res.map((r) => [`${r.kind}:${r.id}`, r.status]));
    assert.deepEqual(byKey(first.results), new Map([
      ['plugin:fixture-plugin', 'installed'],
      ['plugin:future-plugin', 'skipped'],
      ['language:qps', 'installed'],
      ['language:qpt', 'skipped'],
    ]));

    // Plugin is installed off, with no grants, and notice confirmed.
    const pluginsRes = await fetch(`${daemon.origin}/api/plugins`).then((r) => r.json());
    const installedPlugin = pluginsRes.installed.find((e) => e.manifest.plugin_id === 'fixture-plugin');
    assert.ok(installedPlugin, 'fixture-plugin should be listed as installed');
    assert.equal(installedPlugin.state, 'off');
    assert.equal(installedPlugin.record.app_enabled, false);
    assert.equal(installedPlugin.record.grants ?? null, null);
    assert.deepEqual(installedPlugin.record.project_grants ?? {}, {});
    assert.ok(installedPlugin.record.confirmed_notice_hash, 'confirmed_notice_hash should be recorded');
    assert.equal(pluginsRes.installed.some((e) => e.manifest.plugin_id === 'future-plugin'), false);

    // Language pack is installed and served; future pack is absent.
    const langsRes = await fetch(`${daemon.origin}/api/languages`).then((r) => r.json());
    assert.deepEqual(langsRes.installed.map((p) => p.manifest.language), ['qps']);
    const catV1 = await fetch(`${daemon.origin}/api/languages/qps/catalog`).then((r) => r.json());
    assert.equal(catV1.messages['language.label'], '[Language v1]');

    // 2. Second sync leaves unchanged extensions alone.
    const second = await syncExtensions({ origin: daemon.origin, rootDir: siblingRoot, log });
    assert.equal(second.failures, 0, logs.join('\n'));
    assert.deepEqual(byKey(second.results), new Map([
      ['plugin:fixture-plugin', 'unchanged'],
      ['plugin:future-plugin', 'skipped'],
      ['language:qps', 'unchanged'],
      ['language:qpt', 'skipped'],
    ]));

    // 3. Modifying both extensions updates them cleanly while keeping plugin off with no grants.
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
    writeJson(join(langDir, 'catalog.json'), {
      'language.label': '[Language v2]',
    });

    const third = await syncExtensions({ origin: daemon.origin, rootDir: siblingRoot, log });
    assert.equal(third.failures, 0, logs.join('\n'));
    assert.deepEqual(byKey(third.results), new Map([
      ['plugin:fixture-plugin', 'updated'],
      ['plugin:future-plugin', 'skipped'],
      ['language:qps', 'updated'],
      ['language:qpt', 'skipped'],
    ]));

    const pluginsAfter = await fetch(`${daemon.origin}/api/plugins`).then((r) => r.json());
    const updatedPlugin = pluginsAfter.installed.find((e) => e.manifest.plugin_id === 'fixture-plugin');
    assert.equal(updatedPlugin.manifest.version, '1.1.0');
    assert.equal(updatedPlugin.state, 'off');
    assert.equal(updatedPlugin.record.app_enabled, false);
    assert.equal(updatedPlugin.record.grants ?? null, null);

    const catV2 = await fetch(`${daemon.origin}/api/languages/qps/catalog`).then((r) => r.json());
    assert.equal(catV2.messages['language.label'], '[Language v2]');
  } finally {
    await daemon.stop();
    rmSync(tmp, { recursive: true, force: true });
  }
});
