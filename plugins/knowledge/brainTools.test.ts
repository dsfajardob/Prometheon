import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import { BRAIN_WRITE_DENIED_MESSAGE } from './brainTools.mjs';
import { createMcpDispatcher } from './server.mjs';

const PLUGIN_DIR = path.dirname(fileURLToPath(import.meta.url));
const tempDirs: string[] = [];

function makeEnv(extra: Record<string, string> = {}): { workspaceRoot: string; dataDir: string; env: Record<string, string> } {
  const workspaceRoot = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'prometheon-brain-tools-')));
  const dataDir = path.join(workspaceRoot, '.prometheon', 'plugins', 'knowledge');
  tempDirs.push(workspaceRoot);
  fs.writeFileSync(path.join(workspaceRoot, 'Home.md'), '# Home\nOverview note for trace check.\n', 'utf8');
  return {
    workspaceRoot,
    dataDir,
    env: { PROMETHEON_WORKSPACE_ROOT: workspaceRoot, PROMETHEON_PLUGIN_DATA_DIR: dataDir, PROMETHEON_RUN_ID: 'run_1', ...extra },
  };
}

const listToolNames = (dispatch: ReturnType<typeof createMcpDispatcher>): string[] => {
  const res = dispatch({ jsonrpc: '2.0', id: 1, method: 'tools/list', params: {} }) as { result: { tools: { name: string }[] } };
  return res.result.tools.map((t) => t.name);
};

const callTool = (dispatch: ReturnType<typeof createMcpDispatcher>, name: string, args: Record<string, unknown> = {}) => {
  const res = dispatch({ jsonrpc: '2.0', id: 2, method: 'tools/call', params: { name, arguments: args } }) as {
    result: { isError: boolean; content: { text: string }[]; structuredContent: Record<string, unknown> };
  };
  return res.result;
};

afterEach(() => { for (const dir of tempDirs.splice(0)) fs.rmSync(dir, { recursive: true, force: true }); });

describe('Brain state MCP tools: grant gating, provenance, trace and actions', () => {
  it.each([
    ['default fallback (unset)', {}, ['brain_get', 'brain_list', 'brain_history'], ['brain_set', 'brain_undo', 'brain_clear']],
    ['knowledge on, write off', { PROMETHEON_PLUGIN_GRANTS_JSON: JSON.stringify({ knowledge_enabled: true, brain_write: false }) }, ['brain_get', 'brain_list', 'brain_history'], ['brain_set', 'brain_undo', 'brain_clear']],
    ['knowledge on, write on', { PROMETHEON_PLUGIN_GRANTS_JSON: JSON.stringify({ knowledge_enabled: true, brain_write: true }) }, ['brain_get', 'brain_list', 'brain_history', 'brain_set'], ['brain_undo', 'brain_clear']],
    ['knowledge off, write off', { PROMETHEON_PLUGIN_GRANTS_JSON: JSON.stringify({ knowledge_enabled: false, brain_write: false }) }, [], ['brain_get', 'brain_list', 'brain_history', 'brain_set', 'brain_undo', 'brain_clear']],
    ['user action invocation', { PROMETHEON_INVOCATION_KIND: 'user_action' }, ['brain_get', 'brain_list', 'brain_history', 'brain_undo', 'brain_clear'], ['brain_set']],
    ['host action invocation', { PROMETHEON_INVOCATION_KIND: 'action' }, ['brain_get', 'brain_list', 'brain_history', 'brain_undo', 'brain_clear'], ['brain_set']],
  ])('filters tools/list for %s', (_label, extraEnv, present, absent) => {
    const { env } = makeEnv(extraEnv);
    const names = listToolNames(createMcpDispatcher(env));
    for (const tool of present) expect(names).toContain(tool);
    for (const tool of absent) expect(names).not.toContain(tool);
  });

  it('refuses brain_set without brain_write with exact sentence and refuses reads when knowledge_enabled is false', () => {
    const { env } = makeEnv({ PROMETHEON_PLUGIN_GRANTS_JSON: JSON.stringify({ knowledge_enabled: true, brain_write: false }) });
    const denied = callTool(createMcpDispatcher(env), 'brain_set', { name: 'market.latest', value: 1 });
    expect(denied.isError).toBe(true);
    expect(denied.content[0]?.text).toBe(BRAIN_WRITE_DENIED_MESSAGE);
    expect(denied.structuredContent).toMatchObject({ ok: false, error: 'brain_write_denied', message: BRAIN_WRITE_DENIED_MESSAGE });

    const { env: offEnv } = makeEnv({ PROMETHEON_PLUGIN_GRANTS_JSON: JSON.stringify({ knowledge_enabled: false, brain_write: false }) });
    expect(callTool(createMcpDispatcher(offEnv), 'brain_get', { name: 'market.latest' }).isError).toBe(true);
    expect(callTool(createMcpDispatcher(offEnv), 'brain_set', { name: 'market.latest', value: 1 }).content[0]?.text).toBe(BRAIN_WRITE_DENIED_MESSAGE);
  });

  it('reads by get, prefix list (including prefix itself), and newest-first history with limit', () => {
    const { env } = makeEnv({ PROMETHEON_PLUGIN_GRANTS_JSON: JSON.stringify({ knowledge_enabled: true, brain_write: true }) });
    const dispatch = createMcpDispatcher(env);
    callTool(dispatch, 'brain_set', { name: 'market', value: 'root' });
    callTool(dispatch, 'brain_set', { name: 'market.latest', value: { price: 42 } });
    callTool(dispatch, 'brain_set', { name: 'marketing', value: 'sibling' });
    callTool(dispatch, 'brain_set', { name: 'market.latest', value: { price: 99 } });

    expect(callTool(dispatch, 'brain_get', { name: 'market.latest' }).structuredContent).toMatchObject({ ok: true, found: true, value: { price: 99 } });
    expect(callTool(dispatch, 'brain_get', { name: 'missing.key' }).structuredContent).toMatchObject({ ok: true, found: false, value: null });

    const listed = callTool(dispatch, 'brain_list', { prefix: 'market' }).structuredContent as { items: { name: string }[] };
    expect(listed.items.map((i) => i.name)).toEqual(['market', 'market.latest']);

    const hist = callTool(dispatch, 'brain_history', { limit: 2 }).structuredContent as { total: number; entries: { seq: number; name: string }[] };
    expect(hist.total).toBe(4);
    expect(hist.entries.map((e) => [e.seq, e.name])).toEqual([[4, 'market.latest'], [3, 'marketing']]);
  });

  it('records full host provenance on writes and appends brain_writes to run trace without clobbering existing fields', () => {
    const { dataDir, env } = makeEnv({
      PROMETHEON_PLUGIN_GRANTS_JSON: JSON.stringify({ knowledge_enabled: true, brain_write: true }),
      PROMETHEON_SESSION_ID: 'ses_42',
      PROMETHEON_TURN_ID: 'trn_7',
      PROMETHEON_NODE_ID: 'node_analyst',
      PROMETHEON_AGENT_ID: 'agent_planner',
      PROMETHEON_RUN_ID: 'run_prov',
      PROMETHEON_ATTEMPT: '2',
    });
    const tracePath = path.join(dataDir, 'paths', 'run_prov.json');
    fs.mkdirSync(path.dirname(tracePath), { recursive: true });
    fs.writeFileSync(tracePath, JSON.stringify({
      schema_version: 1, plugin_id: 'knowledge', run_id: 'run_prov',
      queries: [{ query: 'existing', result_count: 1 }], entry_points_offered: [{ id: 'Home' }],
      steps: [{ step: 1, note_id: 'Home' }], pinned_context: { query: 'q', pack: '[Home.md] hi' },
      pinned_contexts: [{ query: 'q' }], fallbacks: [{ kind: 'empty_search', reason: 'none' }],
    }), 'utf8');

    const dispatch = createMcpDispatcher(env);
    const written = callTool(dispatch, 'brain_set', { name: 'plan.owner', value: 'ops' });
    expect(written.isError).toBe(false);
    expect(written.structuredContent).toMatchObject({
      ok: true, name: 'plan.owner', value: 'ops',
      actor: { kind: 'agent', session_id: 'ses_42', turn_id: 'trn_7', node_id: 'node_analyst', agent_id: 'agent_planner', run_id: 'run_prov', attempt: 2 },
    });
    expect(typeof written.structuredContent.written_at_utc_ms).toBe('number');

    // Follow-up graph tool call must keep brain_writes intact in the saved trace.
    callTool(dispatch, 'brain_search', { query: 'overview' });
    const trace = JSON.parse(fs.readFileSync(tracePath, 'utf8'));
    expect(trace.steps).toEqual([{ step: 1, note_id: 'Home' }]);
    expect(trace.pinned_context).toEqual({ query: 'q', pack: '[Home.md] hi' });
    expect(trace.pinned_contexts).toEqual([{ query: 'q' }]);
    expect(trace.queries.some((q: { query: string }) => q.query === 'existing')).toBe(true);
    expect(trace.entry_points_offered.some((e: { id: string }) => e.id === 'Home')).toBe(true);
    expect(trace.fallbacks).toHaveLength(1);
    expect(trace.brain_writes).toHaveLength(1);
    expect(trace.brain_writes[0]).toMatchObject({
      seq: 1, name: 'plan.owner', session_id: 'ses_42', turn_id: 'trn_7', node_id: 'node_analyst', agent_id: 'agent_planner', run_id: 'run_prov', attempt: 2,
    });
    expect(typeof trace.brain_writes[0].at_utc_ms).toBe('number');
  });

  it('executes brain_undo and brain_clear actions under user_action rules and refuses unauthorized or empty clear calls', () => {
    const { workspaceRoot, dataDir } = makeEnv();
    const writer = createMcpDispatcher({
      PROMETHEON_WORKSPACE_ROOT: workspaceRoot, PROMETHEON_PLUGIN_DATA_DIR: dataDir, PROMETHEON_RUN_ID: 'r1',
      PROMETHEON_PLUGIN_GRANTS_JSON: JSON.stringify({ knowledge_enabled: true, brain_write: true }),
    });
    const w1 = callTool(writer, 'brain_set', { name: 'market.price', value: 10 }).structuredContent;
    callTool(writer, 'brain_set', { name: 'market.price', value: 20 });
    callTool(writer, 'brain_set', { name: 'market', value: 'base' });
    callTool(writer, 'brain_set', { name: 'other.keep', value: true });

    const readonlyAgent = createMcpDispatcher({ PROMETHEON_WORKSPACE_ROOT: workspaceRoot, PROMETHEON_PLUGIN_DATA_DIR: dataDir });
    expect(callTool(readonlyAgent, 'brain_undo', { name: 'market.price' }).content[0]?.text).toBe(BRAIN_WRITE_DENIED_MESSAGE);
    expect(callTool(readonlyAgent, 'brain_clear', { name: 'market.price' }).content[0]?.text).toBe(BRAIN_WRITE_DENIED_MESSAGE);

    const action = createMcpDispatcher({
      PROMETHEON_WORKSPACE_ROOT: workspaceRoot, PROMETHEON_PLUGIN_DATA_DIR: dataDir, PROMETHEON_INVOCATION_KIND: 'user_action',
    });
    expect(callTool(action, 'brain_undo', { name: 'market.price', seq: w1.seq as number }).structuredContent).toMatchObject({ ok: false, error: 'newer_write_exists' });
    expect(callTool(action, 'brain_undo', { name: 'market.price' }).structuredContent).toMatchObject({ ok: true, restored: { value: 10 } });
    expect(callTool(action, 'brain_clear', {}).structuredContent).toMatchObject({ ok: false, error: 'empty_clear_scope' });
    expect(callTool(action, 'brain_clear', { prefix: 'market' }).structuredContent).toMatchObject({ ok: true, cleared_names: ['market', 'market.price'] });
    expect((callTool(action, 'brain_list', {}).structuredContent as { items: { name: string }[] }).items.map((i) => i.name)).toEqual(['other.keep']);
  });

  it('declares brain/*.json, brain_undo/brain_clear actions in manifest and write-only Brain guidance in SKILL.md', () => {
    const manifest = JSON.parse(fs.readFileSync(path.join(PLUGIN_DIR, 'prometheon-plugin.json'), 'utf8'));
    expect(manifest.contributes.data_globs).toContain('brain/*.json');
    const undo = manifest.contributes.actions.find((a: { id: string }) => a.id === 'brain_undo');
    const clear = manifest.contributes.actions.find((a: { id: string }) => a.id === 'brain_clear');
    expect(undo).toMatchObject({ id: 'brain_undo', tool: 'brain_undo' });
    expect(clear).toMatchObject({ id: 'brain_clear', tool: 'brain_clear' });
    expect(String(clear.description).toLowerCase()).toContain('confirmation');
    expect('confirm' in clear).toBe(false);

    const skill = fs.readFileSync(path.join(PLUGIN_DIR, 'SKILL.md'), 'utf8');
    expect(skill).toContain('<!-- prometheon:grant:brain_write -->');
    expect(skill).toContain('<!-- /prometheon:grant:brain_write -->');
    expect(skill).toContain('brain_set');
  });
});
