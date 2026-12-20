import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import { createKnowledgeSession } from './graphCore.mjs';
import { indexFilePath, loadIndex } from './indexStore.mjs';
import { createMcpDispatcher } from './server.mjs';

const STORE_URL = pathToFileURL(path.join(path.dirname(fileURLToPath(import.meta.url)), 'indexStore.mjs')).href;
const tempDirs: string[] = [];
const makeDir = (): string => {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'prometheon-index-')));
  tempDirs.push(dir);
  return dir;
};
const write = (root: string, rel: string, text: string, mtimeSec?: number): void => {
  const full = path.join(root, rel);
  fs.mkdirSync(path.dirname(full), { recursive: true });
  fs.writeFileSync(full, text, 'utf8');
  if (mtimeSec !== undefined) fs.utimesSync(full, mtimeSec, mtimeSec);
};
const open = (root: string, dataDir: string, settings: Record<string, unknown> = {}) => createKnowledgeSession({ workspaceRoot: root, pluginDataDir: dataDir, settings });
const NOW = Math.floor(Date.now() / 1000);

afterEach(() => {
  for (const dir of tempDirs.splice(0)) fs.rmSync(dir, { recursive: true, force: true });
});

describe('knowledge incremental index', () => {
  it('adds, re-parses only hash-changed files, and drops removed files with their links', () => {
    const [root, data] = [makeDir(), makeDir()];
    write(root, 'a.md', '# A\nSee [[b]].', NOW - 100);
    write(root, 'b.md', '# B\nbeta text', NOW - 100);
    const session = open(root, data);
    expect(session.overview()).toMatchObject({ total_notes: 2, total_links: 1 });
    expect(session.getStats().parsedCount).toBe(2);

    write(root, 'b.md', '# B\nbeta changed zeppelin', NOW - 50);
    expect(session.search({ query: 'zeppelin' }).results[0]).toMatchObject({ id: 'b' });
    expect(session.getStats().parsedCount).toBe(3);

    fs.utimesSync(path.join(root, 'a.md'), NOW - 10, NOW - 10); // new mtime, same content: hash equal, no re-parse
    session.overview();
    expect(session.getStats().parsedCount).toBe(3);

    fs.rmSync(path.join(root, 'b.md'));
    expect(session.overview()).toMatchObject({ total_notes: 1, total_links: 0 });
    const saved = loadIndex(indexFilePath(data, root), root);
    expect(Object.keys(saved?.entries ?? {})).toEqual(['a.md']);
    expect(saved?.entries['a.md']).toMatchObject({ size: 14, sha256: expect.stringMatching(/^[0-9a-f]{64}$/) });
    expect(open(root, data).getStats().parsedCount).toBe(0); // a fresh server process starts from the saved index
  });

  it('indexes documents without links, points notes at mentioned files, and marks stale notes with the file change time', () => {
    const [root, data] = [makeDir(), makeDir()];
    write(root, 'src/app.ts', 'export {};', NOW - 500);
    write(root, 'a.md', '# A\nImplemented in `src/app.ts` and [[b]].', NOW - 100);
    write(root, 'b.md', '# B', NOW - 100);
    write(root, '.prometheon/documents/spec.md', '# Spec\nSee [[a]] and src/app.ts', NOW - 100);
    const session = open(root, data);
    expect(session.overview()).toMatchObject({ total_notes: 3, total_links: 2 });
    const fresh = session.open({ note: 'a' });
    expect(fresh.stale).toBeUndefined();
    expect(fresh.outgoing_links).toContainEqual(expect.objectContaining({ kind: 'documents', target_path: 'src/app.ts' }));
    expect(session.open({ note: 'spec' }).outgoing_links).toEqual([]);

    write(root, 'src/app.ts', 'export const changed = 1;', NOW + 60);
    expect(session.search({ query: 'implemented' }).results[0]).toMatchObject({ id: 'a', stale: true, stale_since_utc_ms: (NOW + 60) * 1000, stale_files: [{ path: 'src/app.ts', changed_at_utc_ms: (NOW + 60) * 1000 }] });
    expect(session.open({ note: 'a' })).toMatchObject({ stale: true });
  });

  it('reports the file and size limits and honors ignore_globs instead of cutting silently', () => {
    const [root, data] = [makeDir(), makeDir()];
    for (const name of ['a', 'b', 'c']) write(root, `${name}.md`, `# ${name}`);
    write(root, 'big.md', `# Big\n${'x'.repeat(2048)}`);
    write(root, 'drafts/d.md', '# Draft');
    write(root, 'e.tmp.md', '# Tmp');
    const capped = open(root, data, { max_files: 2, max_file_kb: 1 }).overview();
    expect(capped).toMatchObject({ total_notes: 2, limits_hit: [{ limit: 'max_files', max: 2 }, { limit: 'max_file_kb', skipped: ['big.md'] }] });
    const ignored = open(root, data, { ignore_globs: 'drafts/**, *.tmp.md' }).reindex();
    expect(ignored).toMatchObject({ status: 'ok', notes: 4, limits_hit: [] });
    expect(open(root, data, { ignore_globs: 'drafts/**, *.tmp.md' }).search({ query: 'draft' }).results).toEqual([]);
  });

  it('reindex rebuilds from scratch with counts and duration; an unavailable folder answers in one sentence', () => {
    const [root, data] = [makeDir(), makeDir()];
    write(root, 'a.md', '# A');
    const session = open(root, data);
    session.overview();
    expect(session.reindex()).toMatchObject({ status: 'ok', notes: 1, duration_ms: expect.any(Number) });
    expect(session.getStats().parsedCount).toBe(2);

    const missing = open(root, data, { notes_subdir: 'nope' });
    for (const result of [missing.overview(), missing.search({ query: 'a' }), missing.open({ note: 'a' }), missing.neighbors({ note: 'a' }), missing.reindex()]) {
      expect(result).toEqual({ status: 'unavailable', message: expect.stringMatching(/^[^\n]+\.$/) });
    }
    const call = createMcpDispatcher({ PROMETHEON_WORKSPACE_ROOT: root, PROMETHEON_PLUGIN_DATA_DIR: data, PROMETHEON_PLUGIN_SETTINGS_JSON: '{"notes_subdir":"nope"}' });
    expect(call({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'knowledge_reindex', arguments: {} } })).toMatchObject({ result: { structuredContent: { status: 'unavailable' } } });
  });

  it('keeps one index per workspace root inside one plugin data folder', () => {
    const [rootA, rootB, data] = [makeDir(), makeDir(), makeDir()];
    write(rootA, 'only-a.md', '# Only A');
    write(rootB, 'only-b.md', '# Only B');
    const [a, b] = [open(rootA, data), open(rootB, data)];
    expect(a.search({ query: 'only' }).results.map((r: { id: string }) => r.id)).toEqual(['only-a']);
    expect(b.search({ query: 'only' }).results.map((r: { id: string }) => r.id)).toEqual(['only-b']);
    expect(fs.readdirSync(path.join(data, 'index')).sort()).toEqual([indexFilePath(data, rootA), indexFilePath(data, rootB)].map((p) => path.basename(p)).sort());
    write(rootA, 'more.md', '# More');
    a.overview();
    expect(b.getStats().rebuildCount).toBe(1);
    expect(open(rootB, data).getStats().rebuildCount).toBe(0);
  });

  it('two concurrent writers never leave a torn index or temporary files', async () => {
    const [root, data] = [makeDir(), makeDir()];
    const file = indexFilePath(data, root);
    const script = (id: string): string => `import { writeJsonAtomic } from ${JSON.stringify(STORE_URL)};
      for (let i = 0; i < 40; i++) writeJsonAtomic(${JSON.stringify(file)}, { schema_version: 2, workspace_root: ${JSON.stringify(root)}, writer: '${id}', entries: { big: 'x'.repeat(300000) } });`;
    const exits = await Promise.all(['one', 'two'].map((id) => new Promise<number | null>((resolve) => {
      const child = spawn(process.execPath, ['--input-type=module', '-e', script(id)], { stdio: 'ignore' });
      child.on('exit', resolve);
    })));
    expect(exits).toEqual([0, 0]);
    expect(['one', 'two']).toContain(JSON.parse(fs.readFileSync(file, 'utf8')).writer);
    expect(fs.readdirSync(path.dirname(file))).toEqual([path.basename(file)]);
  });
});
