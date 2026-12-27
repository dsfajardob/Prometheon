import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { PluginHostApi, PluginSurfaceDef, PluginSurfaceScope, PluginToolResult, PluginViewData, Value } from '@prometheon/contracts';
import { KnowledgePathPanel, traceFileForScope } from './KnowledgePathPanel';
import { TurnKnowledgeLine } from './TurnKnowledgeLine';
import {
  BRAIN_SURFACE, KNOWLEDGE_PATH_SURFACE, KNOWLEDGE_SURFACE, TURN_BRAIN_WRITES_SURFACE, TURN_KNOWLEDGE_LINE_SURFACE, createKnowledgeUi,
} from './index';

const PATH_SURFACE_DEF: PluginSurfaceDef = {
  id: KNOWLEDGE_PATH_SURFACE, title: 'Knowledge path', slot: 'inspector_panel', view: 'trace',
  data_file: 'paths/default.json', actions: ['brain_undo', 'brain_undo_note'],
};
const TURN_LINE_DEF: PluginSurfaceDef = {
  id: TURN_KNOWLEDGE_LINE_SURFACE, title: 'Knowledge used', slot: 'session_view_section', session_view: 'turn',
  view: 'text', data_file: 'paths/default.json', actions: [],
};
const INSPECTOR_SCOPE: PluginSurfaceScope = { kind: 'inspector', workspace: '/tmp/ws', nodeId: 'node_1', runId: 'run_42' };
const TURN_SCOPE: PluginSurfaceScope = { kind: 'session', workspace: '/tmp/ws', sessionId: 'sess_1', view: 'turn', turnId: 'turn_1', runId: 'run_42' };
const OK_RESULT: PluginToolResult = { plugin_id: 'knowledge', tool: 'brain_undo', reason: 'action', duration_ms: 5, outcome: 'ok', is_error: false, content: { ok: true } };

function makeTrace(overrides: Record<string, Value> = {}): Value {
  return {
    schema_version: 1, plugin_id: 'knowledge', run_id: 'run_42', note_limit: 15, token_budget: 12000,
    notes_opened: 3, notes_left: 12, tokens_used: 480, tokens_left: 11520, tokens_estimated: true,
    queries: [{ query: 'auth flow', result_count: 2, at_utc_ms: 1700000001000 }],
    entry_points_offered: [
      { query: 'auth flow', id: 'docs/auth', location: 'docs/auth.md', score: 14.5, how_reached: 'search:title' },
      { query: 'auth flow', id: 'docs/tokens', location: 'docs/tokens.md', score: 8.2, how_reached: 'search:vector' },
    ],
    steps: [
      { step: 1, note_id: 'docs/auth', title: 'Auth', path: 'docs/auth.md', via_note: null, via_link: null, tokens_cost: 200 },
      { step: 2, note_id: 'docs/session', title: 'Session', path: 'docs/session.md', section: 'Refresh', via_note: 'docs/auth', via_link: 'See [[docs/session|Session]]', tokens_cost: 180 },
      { step: 3, note_id: 'docs/audit', title: 'Audit', path: 'docs/audit.md', via_note: 'docs/session', via_link: 'Referenced by [[docs/session]]', via_direction: 'backlink', tokens_cost: 100 },
    ],
    links_offered_not_followed: [{ from_note: 'docs/auth', to_note: 'docs/oauth', to_path: 'docs/oauth.md', label: 'OAuth notes' }],
    budget_used: { notes_used: 3, note_limit: 15, notes_left: 12, tokens_used: 480, token_budget: 12000, tokens_left: 11520, tokens_estimated: true },
    pinned_context: {
      query: 'auth flow', pack: '[docs/auth.md] Auth overview line.\n[docs/session.md#Refresh] Refresh token rule.',
      budget_tokens: 2000, tokens_used: 24, tokens_estimated: true, truncated: false, empty: false, omitted_count: 0,
      parts: [
        { note_id: 'docs/auth', path: 'docs/auth.md', hop: 0, score: 14.5, stale: false, reason: 'entry point (search:title, score 14.5)', lines: 1, tokens: 12 },
        { note_id: 'docs/session', path: 'docs/session.md', section: 'Refresh', hop: 1, score: 9.1, stale: true, reason: '1-hop linked from docs/auth.md', lines: 1, tokens: 12 },
      ],
    },
    brain_writes: [{ seq: 7, name: 'auth.mode', at_utc_ms: 1700000003000, agent_id: 'architect' }],
    brain_note_writes: [{ seq: 4, path: 'decisions/auth.md', redirected_from: 'decisions/auth-orig.md', at_utc_ms: 1700000004000 }],
    fallbacks: [],
    ...overrides,
  };
}

function makeHost(traceValue: Value | null, overrides: Partial<PluginHostApi> = {}): PluginHostApi {
  return {
    loadData: vi.fn(() => Promise.resolve<PluginViewData>({ kind: 'trace', steps: [] })),
    loadJson: vi.fn((relPath: string) => Promise.resolve(relPath === 'paths/run_42.json' ? traceValue : null)),
    refreshTick: 0,
    runAction: vi.fn(() => Promise.resolve(OK_RESULT)),
    loadTraces: vi.fn(() => Promise.resolve([])),
    openSurface: vi.fn(),
    ...overrides,
  };
}

describe('KnowledgePathPanel & TurnKnowledgeLine (KNOW-10, 1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
  });
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it('registers knowledge_path and turn_knowledge_line while preserving existing surfaces', () => {
    const ui = createKnowledgeUi();
    for (const id of [KNOWLEDGE_SURFACE, BRAIN_SURFACE, TURN_BRAIN_WRITES_SURFACE, KNOWLEDGE_PATH_SURFACE, TURN_KNOWLEDGE_LINE_SURFACE]) {
      expect(ui.components[id]).toBeTypeOf('function');
    }
  });

  it('renders trace in order: queries, entry points, opened notes with links/backlinks, unfollowed links, budget, and pinned context reasons', async () => {
    const host = makeHost(makeTrace());
    render(<KnowledgePathPanel pluginId="knowledge" surface={PATH_SURFACE_DEF} scope={INSPECTOR_SCOPE} host={host} />);

    const panel = await screen.findByTestId('knowledge-path-panel');
    await screen.findByTestId('knowledge-path-queries');
    expect(host.loadJson).toHaveBeenCalledWith('paths/run_42.json');

    const ids = ['knowledge-path-queries', 'knowledge-path-entry-points', 'knowledge-path-steps', 'knowledge-path-unfollowed', 'knowledge-path-budget', 'knowledge-path-pinned', 'knowledge-path-brain-writes'];
    const positions = ids.map((id) => panel.innerHTML.indexOf(`data-testid="${id}"`));
    for (let i = 1; i < positions.length; i += 1) expect(positions[i]).toBeGreaterThan(positions[i - 1] ?? -1);

    expect(within(screen.getByTestId('knowledge-path-queries')).getByText('auth flow')).toBeTruthy();
    expect(within(screen.getByTestId('knowledge-path-entry-points')).getByText('docs/auth.md')).toBeTruthy();
    expect(screen.getByTestId('knowledge-path-step-2').textContent).toContain('docs/auth');
    expect(screen.getByTestId('knowledge-path-step-2').textContent).toContain('See [[docs/session|Session]]');
    expect(screen.getByTestId('knowledge-path-step-3').textContent).toContain('backlink');
    expect(screen.getByTestId('knowledge-path-unfollowed').textContent).toContain('docs/oauth.md');
    expect(screen.getByTestId('knowledge-path-budget-notes').textContent).toBe('3 / 15');
    expect(screen.getByTestId('knowledge-path-budget-tokens').textContent).toBe('480 / 12,000 est.');
    expect(screen.getByTestId('knowledge-path-pinned-pack').textContent).toContain('[docs/auth.md] Auth overview line.');
    expect(screen.getByTestId('knowledge-path-pinned-parts').textContent).toContain('entry point (search:title, score 14.5)');
    expect(screen.getByTestId('knowledge-path-pinned-parts').textContent).toContain('1-hop linked from docs/auth.md');
  });

  it.each([
    { label: 'keyword only', overrides: { fallbacks: [{ kind: 'vector_env_not_set', mode: 'graph_keyword', reason: 'KNOWLEDGE_EMBEDDINGS_URL is not set.' }] }, heading: 'Keyword only', detail: 'KNOWLEDGE_EMBEDDINGS_URL is not set.' },
    { label: 'vector index behind', overrides: { fallbacks: [{ kind: 'vector_index_behind', mode: 'graph_keyword', reason: 'Vector index is behind by 80 chunks.' }] }, heading: 'Vector index behind', detail: 'behind by 80 chunks' },
    { label: 'notes folder unavailable', overrides: { status: 'unavailable', message: 'The knowledge folder "docs" is missing or unreadable.', queries: [], steps: [], pinned_context: null, brain_writes: [], brain_note_writes: [] }, heading: 'Notes folder unavailable', detail: 'missing or unreadable' },
  ])('states fallback at top in words: $label', async ({ overrides, heading, detail }) => {
    render(<KnowledgePathPanel pluginId="knowledge" surface={PATH_SURFACE_DEF} scope={INSPECTOR_SCOPE} host={makeHost(makeTrace(overrides))} />);
    const fb = await screen.findByTestId('knowledge-path-fallbacks');
    expect(fb.textContent).toContain(heading);
    expect(fb.textContent).toContain(detail);
  });

  it('lists Brain state and note writes with Undo actions and reloads trace', async () => {
    const loadJson = vi.fn(() => Promise.resolve(makeTrace()));
    const runAction = vi.fn(() => Promise.resolve(OK_RESULT));
    const host = makeHost(makeTrace(), { loadJson, runAction });
    render(<KnowledgePathPanel pluginId="knowledge" surface={PATH_SURFACE_DEF} scope={INSPECTOR_SCOPE} host={host} />);

    fireEvent.click(await screen.findByTestId('knowledge-path-undo-state-7'));
    await waitFor(() => { expect(runAction).toHaveBeenCalledWith('brain_undo', { name: 'auth.mode', seq: 7 }); });
    expect(await screen.findByTestId('knowledge-path-state-undone-7')).toBeTruthy();

    fireEvent.click(screen.getByTestId('knowledge-path-undo-note-4'));
    await waitFor(() => { expect(runAction).toHaveBeenCalledWith('brain_undo_note', { path: 'decisions/auth.md', seq: 4 }); });
    expect(await screen.findByTestId('knowledge-path-note-undone-4')).toBeTruthy();
    expect(loadJson.mock.calls.length).toBeGreaterThanOrEqual(3);
  });

  it('renders TurnKnowledgeLine summary opening knowledge_path, and renders nothing when unused', async () => {
    const openSurface = vi.fn();
    const { rerender, container } = render(
      <TurnKnowledgeLine pluginId="knowledge" surface={TURN_LINE_DEF} scope={TURN_SCOPE} host={makeHost(makeTrace(), { openSurface })} />,
    );
    expect((await screen.findByTestId('turn-knowledge-notes')).textContent).toBe('3 notes opened');
    expect(screen.getByTestId('turn-knowledge-mode').textContent).toBe('Graph + vectors');
    expect(screen.getByTestId('turn-knowledge-writes').textContent).toBe('2 writes');
    fireEvent.click(screen.getByTestId('turn-knowledge-open-btn'));
    expect(openSurface).toHaveBeenCalledWith(KNOWLEDGE_PATH_SURFACE);

    rerender(<TurnKnowledgeLine pluginId="knowledge" surface={TURN_LINE_DEF} scope={{ ...TURN_SCOPE, runId: 'run_unused' }} host={makeHost(null)} />);
    await waitFor(() => { expect(container.innerHTML).toBe(''); });
  });

  it('sanitizes runId in traceFileForScope and clears stale trace and Undo races on run switch', async () => {
    expect(traceFileForScope({ ...INSPECTOR_SCOPE, runId: '..run/a:b c' })).toBe('paths/run_a_b_c.json');
    expect(traceFileForScope({ ...INSPECTOR_SCOPE, runId: '...' })).toBe('paths/default.json');

    let resolveSecond!: (v: Value | null) => void;
    let rejectUndo!: (e: Error) => void;
    const loadJson = vi.fn((rel: string) => (rel === 'paths/run_1.json'
      ? Promise.resolve(makeTrace())
      : new Promise<Value | null>((resolve) => { resolveSecond = resolve; })));
    const runAction = vi.fn(() => new Promise<PluginToolResult>((_, reject) => { rejectUndo = reject; }));
    const host = makeHost(makeTrace(), { loadJson, runAction });

    const { rerender } = render(
      <KnowledgePathPanel pluginId="knowledge" surface={PATH_SURFACE_DEF} scope={{ ...INSPECTOR_SCOPE, runId: 'run_1' }} host={host} />,
    );
    const undoBtn = await screen.findByTestId('knowledge-path-undo-state-7');
    fireEvent.click(undoBtn);

    rerender(<KnowledgePathPanel pluginId="knowledge" surface={PATH_SURFACE_DEF} scope={{ ...INSPECTOR_SCOPE, runId: 'run_2' }} host={host} />);
    expect(screen.queryByTestId('knowledge-path-queries')).toBeNull();
    expect(screen.queryByTestId('knowledge-path-undo-state-7')).toBeNull();

    rejectUndo(new Error('late run_1 undo error'));
    resolveSecond(makeTrace({ queries: [{ query: 'second run', result_count: 1 }], brain_writes: [], brain_note_writes: [] }));
    expect(await screen.findByText('second run')).toBeTruthy();
    expect(screen.queryByText('late run_1 undo error')).toBeNull();
  });
});
