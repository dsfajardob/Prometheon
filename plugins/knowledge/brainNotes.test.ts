import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import { MAX_NOTE_BYTES, createBrainNotesStore } from './brainNotes.mjs';
import { BRAIN_WRITE_DENIED_MESSAGE } from './brainTools.mjs';
import { scanWorkspaceFiles } from './graphCore.mjs';
import { createMcpDispatcher } from './server.mjs';

const PLUGIN_DIR = path.dirname(fileURLToPath(import.meta.url));
const tempDirs: string[] = [];

function makeWorkspace(extraEnv: Record<string, string> = {}) {
  const workspaceRoot = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'prometheon-brain-notes-')));
  const dataDir = path.join(workspaceRoot, '.prometheon', 'plugins', 'knowledge');
  tempDirs.push(workspaceRoot);
  fs.writeFileSync(path.join(workspaceRoot, 'UserNote.md'), '# User Note\nDo not touch.\n', 'utf8');
  return {
    workspaceRoot, dataDir,
    env: { PROMETHEON_WORKSPACE_ROOT: workspaceRoot, PROMETHEON_PLUGIN_DATA_DIR: dataDir, PROMETHEON_RUN_ID: 'run_notes_1', PROMETHEON_SESSION_ID: 'ses_10', PROMETHEON_TURN_ID: 'trn_2', PROMETHEON_AGENT_ID: 'agt_writer', ...extraEnv },
  };
}

const listTools = (d: ReturnType<typeof createMcpDispatcher>): string[] =>
  (d({ jsonrpc: '2.0', id: 1, method: 'tools/list', params: {} })?.result?.tools ?? []).map((t: { name: string }) => t.name);
const callTool = (d: ReturnType<typeof createMcpDispatcher>, name: string, args: Record<string, unknown> = {}) =>
  d({ jsonrpc: '2.0', id: 2, method: 'tools/call', params: { name, arguments: args } })?.result;

afterEach(() => { for (const dir of tempDirs.splice(0)) fs.rmSync(dir, { recursive: true, force: true }); });

describe('Brain notes: grants, path safety, frontmatter, user-edit protection, undo, crash recovery, searchability', () => {
  it('gates brain_write behind brain_write grant and exposes brain_undo_note on user actions', () => {
    const off = createMcpDispatcher(makeWorkspace({ PROMETHEON_PLUGIN_GRANTS_JSON: JSON.stringify({ knowledge_enabled: true, brain_write: false }) }).env);
    expect(listTools(off)).not.toContain('brain_write');
    expect(listTools(off)).not.toContain('brain_undo_note');
    const denied = callTool(off, 'brain_write', { path: 'a.md', content: '# Denied' });
    expect(denied.isError).toBe(true);
    expect(denied.content[0]?.text).toBe(BRAIN_WRITE_DENIED_MESSAGE);

    const on = createMcpDispatcher(makeWorkspace({ PROMETHEON_PLUGIN_GRANTS_JSON: JSON.stringify({ knowledge_enabled: true, brain_write: true }) }).env);
    expect(listTools(on)).toContain('brain_write');
    expect(listTools(on)).not.toContain('brain_undo_note');
    const action = createMcpDispatcher(makeWorkspace({ PROMETHEON_INVOCATION_KIND: 'action' }).env);
    expect(listTools(action)).toContain('brain_undo_note');
    expect(listTools(action)).not.toContain('brain_write');
  });

  it.each([
    ['../escape.md', 'dotdot_path'], ['sub/../../escape.md', 'dotdot_path'], ['/etc/passwd.md', 'absolute_path'],
    ['C:\\notes\\x.md', 'absolute_path'], ['.secret.md', 'hidden_path'], ['dir/.hidden/note.md', 'hidden_path'], ['journal.json', 'invalid_extension'],
  ])('refuses unsafe note path %s -> %s', (badPath, expectedError) => {
    const { workspaceRoot, env } = makeWorkspace({ PROMETHEON_PLUGIN_GRANTS_JSON: JSON.stringify({ brain_write: true }) });
    const res = callTool(createMcpDispatcher(env), 'brain_write', { path: badPath, content: '# Bad' });
    expect(res.isError).toBe(true);
    expect(res.structuredContent.error).toBe(expectedError);
    expect(fs.readFileSync(path.join(workspaceRoot, 'UserNote.md'), 'utf8')).toBe('# User Note\nDo not touch.\n');
  });

  it('refuses symlinks, unsafe brain_notes_dir, and notes over 1 MB', () => {
    const { workspaceRoot, dataDir, env } = makeWorkspace({ PROMETHEON_PLUGIN_GRANTS_JSON: JSON.stringify({ brain_write: true }) });
    const outsideDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'prometheon-outside-')));
    tempDirs.push(outsideDir);
    fs.writeFileSync(path.join(outsideDir, 'ext.md'), 'outside', 'utf8');
    fs.mkdirSync(path.join(dataDir, 'notes'), { recursive: true });
    fs.symlinkSync(path.join(outsideDir, 'ext.md'), path.join(dataDir, 'notes', 'link.md'));
    fs.symlinkSync(outsideDir, path.join(dataDir, 'notes', 'linked-dir'));

    const d = createMcpDispatcher(env);
    expect(callTool(d, 'brain_write', { path: 'link.md', content: '# Hijack' }).structuredContent.error).toBe('symlink_path');
    expect(callTool(d, 'brain_write', { path: 'linked-dir/sub.md', content: '# Hijack' }).structuredContent.error).toBe('symlink_path');
    expect(callTool(d, 'brain_write', { path: 'huge.md', content: 'x'.repeat(MAX_NOTE_BYTES + 1) }).structuredContent.error).toBe('note_too_large');
    expect(fs.readFileSync(path.join(outsideDir, 'ext.md'), 'utf8')).toBe('outside');
    expect(callTool(createMcpDispatcher({ ...env, PROMETHEON_PLUGIN_SETTINGS_JSON: JSON.stringify({ brain_notes_dir: '../outside' }) }), 'brain_write', { path: 'a.md', content: '# X' }).structuredContent.error).toBe('invalid_brain_notes_dir');
    expect(callTool(createMcpDispatcher({ ...env, PROMETHEON_PLUGIN_SETTINGS_JSON: JSON.stringify({ brain_notes_dir: '.hidden' }) }), 'brain_write', { path: 'a.md', content: '# X' }).structuredContent.error).toBe('invalid_brain_notes_dir');
    expect(fs.readFileSync(path.join(workspaceRoot, 'UserNote.md'), 'utf8')).toBe('# User Note\nDo not touch.\n');
  });

  it('writes Prometheon frontmatter, preserves user edits via sibling note + Index.md link, and updates Log.md', () => {
    const { workspaceRoot, env } = makeWorkspace({
      PROMETHEON_PLUGIN_GRANTS_JSON: JSON.stringify({ knowledge_enabled: true, brain_write: true }),
      PROMETHEON_PLUGIN_SETTINGS_JSON: JSON.stringify({ brain_notes_dir: 'brain-notes' }),
    });
    const d = createMcpDispatcher(env);
    expect(callTool(d, 'brain_write', { path: 'decisions/auth.md', content: '---\ntitle: Auth Policy\ntags: [security]\n---\n# Auth Policy\nInitial OAuth2 draft.', card: 'crd_42' }).isError).toBe(false);
    const authFile = path.join(workspaceRoot, 'brain-notes', 'decisions', 'auth.md');
    const text1 = fs.readFileSync(authFile, 'utf8');
    expect(text1).toContain('written_by: prometheon');
    expect(text1).toMatch(/session: ses_10\nturn: trn_2\ncard: crd_42\nagent: agt_writer\ndate: \d{4}-\d{2}-\d{2}T/);

    expect(callTool(d, 'brain_write', { path: 'decisions/plain.md', content: '# Plain\nNo card.' }).isError).toBe(false);
    expect(fs.readFileSync(path.join(workspaceRoot, 'brain-notes', 'decisions', 'plain.md'), 'utf8')).not.toMatch(/^card:/m);

    const userEdited = `${text1}\nUser hand-edited paragraph — never overwrite.\n`;
    fs.writeFileSync(authFile, userEdited, 'utf8');
    const w2 = callTool(d, 'brain_write', { path: 'decisions/auth.md', content: '# Auth Policy\nAgent follow-up revision.' });
    expect(w2.structuredContent).toMatchObject({ ok: true, redirected: true, reason: 'user_edited', path: 'decisions/auth-update-1.md', requested_path: 'decisions/auth.md' });
    expect(fs.readFileSync(authFile, 'utf8')).toBe(userEdited);
    expect(fs.readFileSync(path.join(workspaceRoot, 'brain-notes', 'decisions', 'auth-update-1.md'), 'utf8')).toContain('Agent follow-up revision.');
    expect(fs.readFileSync(path.join(workspaceRoot, 'brain-notes', 'Index.md'), 'utf8')).toContain('(decisions/auth-update-1.md)');
    expect(fs.readFileSync(path.join(workspaceRoot, 'brain-notes', 'Log.md'), 'utf8')).toContain('decisions/auth-update-1.md');
  });

  it('supports brain_undo_note while disk matches, refuses older seq or user edits, and recovers from crash between record and rename', () => {
    const { workspaceRoot, dataDir } = makeWorkspace();
    const store = createBrainNotesStore({ workspaceRoot, pluginDataDir: dataDir });
    const noteFile = path.join(dataDir, 'notes', 'arch', 'cache.md');
    const actor = { kind: 'agent', session_id: 's1', turn_id: 't1', agent_id: 'a1' };

    const w1 = store.writeNote({ path: 'arch/cache.md', content: '# Cache\nV1', actor });
    const w2 = store.writeNote({ path: 'arch/cache.md', content: '# Cache\nV2', actor });
    expect(w1.ok && w2.ok && fs.readFileSync(noteFile, 'utf8').includes('V2')).toBe(true);

    expect(() => store.writeNote({ path: 'arch/cache.md', content: '# Cache\nV3-crashed', actor, hooks: { afterRecordIntent: () => { throw new Error('crash_before_rename'); } } })).toThrow('crash_before_rename');
    expect(store.readJournal().entries.at(-1)?.status).toBe('pending');
    expect(fs.readFileSync(noteFile, 'utf8')).toContain('V2');

    expect(store.undoNote({ seq: w1.entry.seq }).error).toBe('newer_write_exists');
    expect(store.readJournal().entries.find((e: { seq: number }) => e.seq === 3)?.status).toBe('aborted');
    expect(store.undoNote({ path: 'arch/cache.md' })).toMatchObject({ ok: true, seq: w2.entry.seq, restored_previous: true, removed: false });
    expect(fs.readFileSync(noteFile, 'utf8')).toContain('V1');

    const edited = `${fs.readFileSync(noteFile, 'utf8')}\nManual edit.\n`;
    fs.writeFileSync(noteFile, edited, 'utf8');
    expect(store.undoNote({ path: 'arch/cache.md' }).error).toBe('note_modified_externally');
    expect(fs.readFileSync(noteFile, 'utf8')).toBe(edited);
  });

  it('makes written notes immediately searchable with no extra step and declares write scope in manifest and SKILL.md', () => {
    const d1 = createMcpDispatcher(makeWorkspace({ PROMETHEON_PLUGIN_GRANTS_JSON: JSON.stringify({ knowledge_enabled: true, brain_write: true }) }).env);
    expect(callTool(d1, 'brain_write', { path: 'ops/deploy.md', content: '# Deploy Runbook\nUnique token zephyr-canary-991.' }).isError).toBe(false);
    expect(callTool(d1, 'brain_search', { query: 'zephyr-canary-991' }).structuredContent.results.some((r: { path: string }) => r.path.endsWith('ops/deploy.md'))).toBe(true);

    const custom = makeWorkspace({
      PROMETHEON_PLUGIN_GRANTS_JSON: JSON.stringify({ knowledge_enabled: true, brain_write: true }),
      PROMETHEON_PLUGIN_SETTINGS_JSON: JSON.stringify({ notes_subdir: 'docs', brain_notes_dir: 'project-brain' }),
    });
    fs.mkdirSync(path.join(custom.workspaceRoot, 'docs'), { recursive: true });
    fs.writeFileSync(path.join(custom.workspaceRoot, 'docs', 'Guide.md'), '# Guide\nGeneral docs.\n', 'utf8');
    const d2 = createMcpDispatcher(custom.env);
    expect(callTool(d2, 'brain_write', { path: 'decisions/queue.md', content: '# Queue Choice\nAdopted pulsar-shard-772.' }).isError).toBe(false);
    expect(callTool(d2, 'brain_search', { query: 'pulsar-shard-772' }).structuredContent.results[0]?.path).toBe('project-brain/decisions/queue.md');

    const manifest = JSON.parse(fs.readFileSync(path.join(PLUGIN_DIR, 'prometheon-plugin.json'), 'utf8'));
    expect(manifest.permissions.writes).toEqual(expect.arrayContaining(['.prometheon/plugins/knowledge/notes', '${brain_notes_dir}']));
    expect(manifest.contributes.data_globs).toContain('notes/*.json');
    expect(manifest.contributes.actions.some((a: { id: string; tool: string }) => a.id === 'brain_undo_note' && a.tool === 'brain_undo_note')).toBe(true);
    const skill = fs.readFileSync(path.join(PLUGIN_DIR, 'SKILL.md'), 'utf8');
    expect(skill.slice(skill.indexOf('<!-- prometheon:grant:brain_write -->'), skill.indexOf('<!-- /prometheon:grant:brain_write -->'))).toContain('brain_write');
  });

  it('preserves brain write traces on knowledge_ground and rejects symlinked default brain notes dir', () => {
    const extData = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'prometheon-bn-ext-')));
    tempDirs.push(extData);
    const shared = makeWorkspace({
      PROMETHEON_PLUGIN_DATA_DIR: extData,
      PROMETHEON_PLUGIN_GRANTS_JSON: JSON.stringify({ knowledge_enabled: true, brain_write: true }),
    });
    const d = createMcpDispatcher(shared.env);
    expect(callTool(d, 'brain_set', { name: 'ops.owner', value: 'platform' }).isError).toBe(false);
    expect(callTool(d, 'brain_write', { path: 'ops/trace-check.md', content: '# Trace Check\nUnique nebula-marker-441.' }).isError).toBe(false);
    const ground = callTool(d, 'knowledge_ground', { query: 'nebula-marker-441', budget_tokens: 400 });
    expect(ground.structuredContent.pack).toContain('ops/trace-check.md');
    const trace = JSON.parse(fs.readFileSync(path.join(extData, 'paths', `${shared.env.PROMETHEON_RUN_ID ?? 'default'}.json`), 'utf8'));
    expect(trace.brain_writes).toHaveLength(1);
    expect(trace.brain_note_writes).toHaveLength(1);
    expect(trace.pinned_context.pack).toContain('ops/trace-check.md');

    const outside = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'prometheon-bn-out-')));
    tempDirs.push(outside);
    fs.writeFileSync(path.join(outside, 'secret.md'), '# Secret\nShould never be indexed.\n', 'utf8');
    const ws = makeWorkspace();
    const defaultNotesDir = path.join(ws.workspaceRoot, '.prometheon', 'plugins', 'knowledge', 'notes');
    fs.mkdirSync(path.dirname(defaultNotesDir), { recursive: true });
    fs.symlinkSync(outside, defaultNotesDir);
    const scan = scanWorkspaceFiles(ws.workspaceRoot, '.');
    expect(scan.rejectedSymlinks).toContain('.prometheon/plugins/knowledge/notes');
    expect(scan.files.some((f: { relPath: string }) => f.relPath.includes('secret.md'))).toBe(false);
  });
});
