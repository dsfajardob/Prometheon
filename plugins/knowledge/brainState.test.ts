import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import { BRAIN_STATE_SCHEMA_VERSION, MAX_VALUE_BYTES, createBrainStateStore, deriveSnapshot, matchesPrefix, validateClearScope, validateStateName, validateStateValue } from './brainState.mjs';
import { withFileLock } from './fileLock.mjs';

const STATE_URL = pathToFileURL(path.join(path.dirname(fileURLToPath(import.meta.url)), 'brainState.mjs')).href;
const tempDirs: string[] = [];
const makeDir = (): string => {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'prometheon-brain-state-')));
  tempDirs.push(dir);
  return dir;
};

afterEach(() => { for (const dir of tempDirs.splice(0)) fs.rmSync(dir, { recursive: true, force: true }); });

describe('Brain state pure validation rules', () => {
  it.each([
    ['market', true], ['market.latest', true], ['a.b_1.c_2.d_3.e_4', true],
    ['a.b.c.d.e.f', false], ['', false], ['.market', false], ['market.', false], ['a..b', false], ['Market', false], ['market-latest', false], [123, false],
  ])('validates name %j -> ok=%s', (name, ok) => { expect(validateStateName(name).ok).toBe(ok); });

  it('enforces the 256 KB UTF-8 JSON value limit and rejects non-JSON values', () => {
    const exact = 'a'.repeat(MAX_VALUE_BYTES - 2);
    expect(validateStateValue(exact)).toMatchObject({ ok: true, bytes: MAX_VALUE_BYTES });
    const overAscii = validateStateValue(`${exact}a`);
    expect(overAscii).toMatchObject({ ok: false, error: 'value_too_large', bytes: MAX_VALUE_BYTES + 1 });
    expect(overAscii.message).toContain('file');
    expect(validateStateValue('é'.repeat(MAX_VALUE_BYTES / 2))).toMatchObject({ ok: false, error: 'value_too_large' });
    expect(validateStateValue(undefined)).toMatchObject({ ok: false, error: 'invalid_value' });
    const cycle: Record<string, unknown> = {};
    cycle.self = cycle;
    expect(validateStateValue(cycle)).toMatchObject({ ok: false, error: 'invalid_value' });
  });

  it.each([
    ['market', 'market', true], ['market.latest', 'market', true], ['market.q1.price', 'market.q1', true],
    ['marketing', 'market', false], ['market_2', 'market', false], ['market', '', false],
  ])('matchesPrefix(%j, %j) -> %s', (name, prefix, expected) => { expect(matchesPrefix(name, prefix)).toBe(expected); });

  it.each([
    [undefined, 'empty_clear_scope'], [{}, 'empty_clear_scope'], [{ name: '' }, 'empty_clear_scope'],
    [{ prefix: '   ' }, 'empty_clear_scope'], [{ name: 'market', prefix: 'market' }, 'ambiguous_clear_scope'], [{ prefix: 'Bad-Prefix' }, 'invalid_name'],
  ])('refuses invalid clear scope %j with %s', (scope, error) => { expect(validateClearScope(scope)).toMatchObject({ ok: false, error }); });
});

describe('Brain state store: concurrency, retry replacement, undo and clear', () => {
  it('orders concurrent multi-process writers under lock independent of clocks and writes brain-state.v1 files', async () => {
    const dataDir = makeDir();
    const [workers, perWorker] = [4, 15];
    const script = (id: number): string => `import { createBrainStateStore } from ${JSON.stringify(STATE_URL)};
      const store = createBrainStateStore(${JSON.stringify(dataDir)});
      for (let i = 0; i < ${perWorker}; i++) {
        const res = store.write({ name: 'w' + ${id} + '.item_' + i, value: { worker: ${id}, i }, actor: { run_id: 'r' + ${id}, node_id: 'n' + ${id}, attempt: i + 1 }, nowMs: 1_000_000 - (${id} * 1000 + i) });
        if (!res.ok) process.exit(1);
      }`;
    const exits = await Promise.all(Array.from({ length: workers }, (_, id) => new Promise<number | null>((resolve) => {
      spawn(process.execPath, ['--input-type=module', '-e', script(id)], { stdio: 'inherit' }).on('exit', resolve);
    })));
    expect(exits).toEqual([0, 0, 0, 0]);

    const store = createBrainStateStore(dataDir);
    const history = JSON.parse(fs.readFileSync(store.paths.historyFile, 'utf8'));
    const snapshot = JSON.parse(fs.readFileSync(store.paths.snapshotFile, 'utf8'));
    expect([history.schema_version, snapshot.schema_version]).toEqual([BRAIN_STATE_SCHEMA_VERSION, BRAIN_STATE_SCHEMA_VERSION]);
    expect(history.last_seq).toBe(workers * perWorker);
    expect(history.entries.map((e: { seq: number }) => e.seq)).toEqual(Array.from({ length: workers * perWorker }, (_, i) => i + 1));
    expect(snapshot).toEqual(deriveSnapshot(history));
    expect(Object.keys(snapshot.values)).toHaveLength(workers * perWorker);
    expect(fs.readdirSync(store.paths.dir).sort((a, b) => a.localeCompare(b))).toEqual(['history.json', 'state.json']);

    store.write({ name: 'clock.key', value: 'first', nowMs: 9_000_000 });
    store.write({ name: 'clock.key', value: 'second', nowMs: 1_000 });
    expect(store.get('clock.key')).toMatchObject({ ok: true, entry: { value: 'second' } });
  });

  it('recovers stale lockfiles left by dead PIDs or expired mtime', () => {
    const lockPath = path.join(makeDir(), 'state.lock');
    fs.writeFileSync(lockPath, JSON.stringify({ pid: 999_999_999, created_at_ms: Date.now() }));
    expect(withFileLock(lockPath, () => 'recovered-pid', { staleMs: 60_000 })).toBe('recovered-pid');

    fs.writeFileSync(lockPath, JSON.stringify({ pid: process.pid, created_at_ms: Date.now() }));
    const oldSec = Math.floor((Date.now() - 5_000) / 1000);
    fs.utimesSync(lockPath, oldSec, oldSec);
    expect(withFileLock(lockPath, () => 'recovered-mtime', { staleMs: 1_000 })).toBe('recovered-mtime');
    expect(fs.existsSync(lockPath)).toBe(false);
  });

  it('replaces an earlier write from the same (name, run_id, node_id, attempt) at history end and keeps failed-try-only names', () => {
    const store = createBrainStateStore(makeDir());
    const tryOne = { run_id: 'run_1', node_id: 'node_a', attempt: 1 };
    const first = store.write({ name: 'plan.draft', value: 'v1', actor: tryOne, nowMs: 100 });
    store.write({ name: 'plan.failed_only', value: 'kept', actor: tryOne, nowMs: 110 });
    store.write({ name: 'other.key', value: 'mid', actor: { run_id: 'run_2', node_id: 'node_b', attempt: 1 }, nowMs: 120 });
    const retried = store.write({ name: 'plan.draft', value: 'v2', actor: tryOne, nowMs: 130 });

    expect(retried).toMatchObject({ ok: true, replaced_seq: first.entry.seq });
    expect(store.readHistory().entries.map((e: { name: string; value: unknown }) => [e.name, e.value])).toEqual([
      ['plan.failed_only', 'kept'], ['other.key', 'mid'], ['plan.draft', 'v2'],
    ]);
    expect(store.readSnapshot().values['plan.failed_only']?.value).toBe('kept');
    expect(store.readSnapshot().values['plan.draft']?.value).toBe('v2');
  });

  it('undoes the newest write restoring prior value and refuses undo when a newer write or clear exists', () => {
    const store = createBrainStateStore(makeDir());
    const w1 = store.write({ name: 'market.price', value: 10, nowMs: 100 });
    const w2 = store.write({ name: 'market.price', value: 20, nowMs: 200 });

    expect(store.undo({ name: 'market.price', seq: w1.entry.seq })).toMatchObject({ ok: false, error: 'newer_write_exists' });
    expect(store.undo({ name: 'market.price', seq: w2.entry.seq, actor: { kind: 'user', label: 'reviewer' }, nowMs: 300 }))
      .toMatchObject({ ok: true, undone: { seq: w2.entry.seq, undone: true }, restored: { value: 10, seq: w1.entry.seq } });
    expect(store.get('market.price')).toMatchObject({ ok: true, entry: { value: 10, seq: w1.entry.seq } });
    expect(store.undo({ name: 'market.price', seq: w2.entry.seq })).toMatchObject({ ok: false, error: 'already_undone' });
    expect(store.undo({ name: 'market.price', nowMs: 400 })).toMatchObject({ ok: true, restored: null });
    expect(store.get('market.price')).toMatchObject({ ok: true, entry: null });
  });

  it('clears one exact name or one non-empty prefix without touching sibling prefixes or all state', () => {
    const store = createBrainStateStore(makeDir());
    const w = store.write({ name: 'market', value: 1, nowMs: 10 });
    store.write({ name: 'market.latest', value: 2, nowMs: 20 });
    store.write({ name: 'marketing', value: 3, nowMs: 30 });
    store.write({ name: 'other', value: 4, nowMs: 40 });

    expect(store.clear({})).toMatchObject({ ok: false, error: 'empty_clear_scope' });
    expect(store.clear({ name: 'other' })).toMatchObject({ ok: true, cleared_names: ['other'] });
    expect(store.clear({ prefix: 'market' })).toMatchObject({ ok: true, cleared_names: ['market', 'market.latest'] });
    expect(Object.keys(store.readSnapshot().values)).toEqual(['marketing']);
    expect(store.list({ prefix: 'marketing' })).toMatchObject({ ok: true, values: { marketing: { value: 3 } } });
    expect(store.undo({ name: 'market', seq: w.entry.seq })).toMatchObject({ ok: false, error: 'newer_write_exists' });
  });
});
