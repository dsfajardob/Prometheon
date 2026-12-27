import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { PluginHostApi, PluginSurfaceDef, PluginSurfaceScope, PluginToolResult, PluginViewData, Value } from '@prometheon/contracts';
import { setLocale } from '@prometheon/ui';
import { PLUGIN_UI_MODULES } from '../pluginUiRegistry';
import { buildTwoHopNeighborhood } from './KnowledgeGraphView';
import type { KnowledgeNoteItem } from './KnowledgeGraphView';
import { KnowledgeSection } from './KnowledgeSection';
import { BRAIN_SURFACE, KNOWLEDGE_SURFACE, TURN_BRAIN_WRITES_SURFACE, createKnowledgeUi } from './index';

const SURFACE_DEF: PluginSurfaceDef = {
  id: KNOWLEDGE_SURFACE, title: 'Knowledge', slot: 'project_section', view: 'key_value',
  data_file: 'status.json', actions: ['reindex', 'build_vector_index'],
};
const SCOPE: PluginSurfaceScope = { kind: 'project', workspace: '/tmp/ws' };

const SAMPLE_NOTES: readonly KnowledgeNoteItem[] = [
  { id: 'docs/hub', title: 'Hub', path: 'docs/hub.md', tags: ['index'], outgoing_links: [{ target_id: 'docs/arch', target_title: 'Architecture', target_path: 'docs/arch.md' }], backlinks: [] },
  { id: 'docs/arch', title: 'Architecture', path: 'docs/arch.md', tags: ['design'], outgoing_links: [{ target_id: 'docs/detail', target_title: 'Detail', target_path: 'docs/detail.md' }], backlinks: [{ source_id: 'docs/hub', source_title: 'Hub', source_path: 'docs/hub.md' }] },
  { id: 'docs/detail', title: 'Detail', path: 'docs/detail.md', tags: ['design'], outgoing_links: [{ target_id: 'docs/far', target_title: 'Far', target_path: 'docs/far.md' }], backlinks: [{ source_id: 'docs/arch', source_title: 'Architecture', source_path: 'docs/arch.md' }] },
  { id: 'docs/far', title: 'Far', path: 'docs/far.md', tags: [], outgoing_links: [], backlinks: [{ source_id: 'docs/detail', source_title: 'Detail', source_path: 'docs/detail.md' }] },
  { id: 'docs/lonely', title: 'Lonely', path: 'docs/lonely.md', tags: ['misc'], outgoing_links: [], backlinks: [] },
];

function makeStatus(overrides: Record<string, Value> = {}): Value {
  return {
    schema_version: 1, indexed_at_utc_ms: 1700000000000, notes_count: 5, links_count: 3, tags_count: 3,
    mode: 'graph', vector_configured: false, vector_status: { ok: true },
    unresolved_links: [{ from_path: 'docs/hub.md', target: 'missing-note' }],
    orphan_notes: [{ id: 'docs/lonely', title: 'Lonely', path: 'docs/lonely.md' }],
    stale_notes: [{ id: 'docs/arch', title: 'Architecture', path: 'docs/arch.md', stale_files: [{ path: 'src/core.ts', changed_at_utc_ms: 1700000005000 }] }],
    notes: SAMPLE_NOTES.map((n) => ({
      id: n.id, title: n.title, path: n.path, tags: [...n.tags],
      outgoing_links: n.outgoing_links.map((l) => ({ target_id: l.target_id, target_title: l.target_title, target_path: l.target_path })),
      backlinks: n.backlinks.map((b) => ({ source_id: b.source_id, source_title: b.source_title, source_path: b.source_path })),
    })),
    ...overrides,
  };
}

function makeHost(statusValue: Value | null, overrides: Partial<PluginHostApi> = {}): PluginHostApi {
  return {
    loadData: vi.fn(() => Promise.resolve<PluginViewData>({ kind: 'key_value', entries: [] })),
    loadJson: vi.fn((relPath: string) => Promise.resolve(relPath === 'status.json' ? statusValue : null)),
    refreshTick: 0,
    runAction: vi.fn((actionId: string) => Promise.resolve<PluginToolResult>({
      plugin_id: 'knowledge', tool: actionId === 'reindex' ? 'knowledge_reindex' : 'knowledge_build_vector_index',
      reason: 'action', duration_ms: 12, outcome: 'ok', is_error: false,
      content: actionId === 'reindex' ? { status: 'ok', notes: 5, links: 3 } : { status: 'ok', embedded: 8, deleted: 1 },
    })),
    loadTraces: vi.fn(() => Promise.resolve([])),
    openSurface: vi.fn(),
    ...overrides,
  };
}

describe('KnowledgeSection & KnowledgeGraphView (KNOW-09, 1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
  });
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it('registers knowledge while preserving brain surfaces under ui_module knowledge', () => {
    expect(PLUGIN_UI_MODULES.some((m) => m.uiModule === 'knowledge')).toBe(true);
    const ui = createKnowledgeUi();
    expect(ui.components[KNOWLEDGE_SURFACE]).toBeTypeOf('function');
    expect(ui.components[BRAIN_SURFACE]).toBeTypeOf('function');
    expect(ui.components[TURN_BRAIN_WRITES_SURFACE]).toBeTypeOf('function');
  });

  it.each([
    { label: 'graph-only hides vector action and warning', overrides: { mode: 'graph', vector_configured: false, vector_status: { ok: true } }, expectedMode: 'Graph', expectVectorBtn: false, expectedWarning: null },
    { label: 'vectors missing env var names it', overrides: { mode: 'graph_and_vectors', vector_configured: true, vector_status: { ok: false, reason: 'Environment variable KNOWLEDGE_EMBEDDINGS_URL is not set.' } }, expectedMode: 'Graph and vectors', expectVectorBtn: true, expectedWarning: 'KNOWLEDGE_EMBEDDINGS_URL' },
    { label: 'vectors unreachable endpoint shows reason', overrides: { mode: 'graph_and_vectors', vector_configured: true, vector_status: { ok: false, reason: 'Vector store endpoint could not be reached.' } }, expectedMode: 'Graph and vectors', expectVectorBtn: true, expectedWarning: 'endpoint could not be reached' },
    { label: 'vectors behind shows chunk count', overrides: { mode: 'graph_and_vectors', vector_configured: true, vector_status: { ok: false, behind_by: 12 } }, expectedMode: 'Graph and vectors', expectVectorBtn: true, expectedWarning: '12 chunks' },
  ])('renders counts, mode and vector status: $label', async ({ overrides, expectedMode, expectVectorBtn, expectedWarning }) => {
    render(<KnowledgeSection pluginId="knowledge" surface={SURFACE_DEF} scope={SCOPE} host={makeHost(makeStatus(overrides))} />);
    expect((await screen.findByTestId('knowledge-notes-count')).textContent).toBe('5');
    expect(screen.getByTestId('knowledge-links-count').textContent).toBe('3');
    expect(screen.getByTestId('knowledge-tags-count').textContent).toBe('3');
    expect(screen.getByTestId('knowledge-last-indexed').textContent).toContain('2023-11-14');
    expect(screen.getByTestId('knowledge-mode').textContent).toBe(expectedMode);
    expect(screen.queryByTestId('knowledge-build-vectors-btn') !== null).toBe(expectVectorBtn);
    if (expectedWarning !== null) expect(screen.getByTestId('knowledge-vector-warning').textContent).toContain(expectedWarning);
    else expect(screen.queryByTestId('knowledge-vector-warning')).toBeNull();
  });

  it('runs Re-index and Build vector index actions, shows results, and reloads status', async () => {
    const host = makeHost(makeStatus({ mode: 'graph_and_vectors', vector_configured: true, vector_status: { ok: true } }));
    render(<KnowledgeSection pluginId="knowledge" surface={SURFACE_DEF} scope={SCOPE} host={host} />);
    await screen.findByTestId('knowledge-notes-count');

    fireEvent.click(screen.getByTestId('knowledge-reindex-btn'));
    expect((await screen.findByTestId('knowledge-action-result')).textContent).toContain('Re-indexed 5 notes and 3 links.');
    expect(host.runAction).toHaveBeenCalledWith('reindex', {});

    fireEvent.click(screen.getByTestId('knowledge-build-vectors-btn'));
    await waitFor(() => { expect(screen.getByTestId('knowledge-action-result').textContent).toContain('Built vector index: 8 embedded, 1 deleted.'); });
    expect(host.runAction).toHaveBeenCalledWith('build_vector_index', {});
  });

  it('lists unresolved links, orphan notes and stale notes with changed files', async () => {
    render(<KnowledgeSection pluginId="knowledge" surface={SURFACE_DEF} scope={SCOPE} host={makeHost(makeStatus())} />);
    await screen.findByTestId('knowledge-gaps');
    expect(within(screen.getByTestId('knowledge-gaps-unresolved')).getByText('missing-note')).toBeTruthy();
    expect(within(screen.getByTestId('knowledge-gaps-unresolved')).getByText('docs/hub.md')).toBeTruthy();
    expect(within(screen.getByTestId('knowledge-gaps-orphans')).getByText(/Lonely/)).toBeTruthy();
    expect(within(screen.getByTestId('knowledge-gaps-stale')).getByText(/Architecture/)).toBeTruthy();
    expect(within(screen.getByTestId('knowledge-gaps-stale')).getByText(/src\/core\.ts/)).toBeTruthy();
  });

  it('lazy-opens read-only 2-hop KnowledgeGraphView only when a note row is clicked', async () => {
    const graph = buildTwoHopNeighborhood(SAMPLE_NOTES, 'docs/hub');
    expect(graph.nodes.map((n) => n.id)).toEqual(['docs/hub', 'docs/arch', 'docs/detail']);
    expect(graph.nodes.some((n) => n.id === 'docs/far')).toBe(false);
    expect(graph.edges.map((e) => e.id)).toEqual(['docs/hub->docs/arch', 'docs/arch->docs/detail']);

    render(<KnowledgeSection pluginId="knowledge" surface={SURFACE_DEF} scope={SCOPE} host={makeHost(makeStatus())} />);
    const hubRow = await screen.findByTestId('knowledge-note-row-docs/hub');
    expect(screen.queryByTestId('knowledge-graph-view')).toBeNull();

    fireEvent.click(hubRow);
    const drawer = await screen.findByTestId('knowledge-graph-view');
    expect(within(drawer).getByTestId('knowledge-graph-summary').textContent).toContain('3 notes · 1 direct · 1 two hops out · 2 links');
    expect(within(drawer).getByTestId('knowledge-graph-canvas')).toBeTruthy();
  });

  it('surfaces newer vectors/status.json runtime errors over status.json', async () => {
    const loadJson = vi.fn((relPath: string) => Promise.resolve(
      relPath === 'status.json'
        ? makeStatus({ mode: 'graph_and_vectors', vector_configured: true, vector_status: { ok: true } })
        : relPath === 'vectors/status.json'
          ? { updated_at_utc_ms: 1700000001000, vector_status: { ok: false, reason: 'Endpoint unreachable.' } }
          : null,
    ));
    render(<KnowledgeSection pluginId="knowledge" surface={SURFACE_DEF} scope={SCOPE} host={makeHost(null, { loadJson })} />);
    expect((await screen.findByTestId('knowledge-vector-warning')).textContent).toContain('Endpoint unreachable.');
  });

  it('speaks Spanish, keeps note names and plugin reasons as written', async () => {
    setLocale('es');
    try {
      const status = makeStatus({ mode: 'graph_and_vectors', vector_configured: true, vector_status: { ok: false, behind_by: 1200 } });
      render(<KnowledgeSection pluginId="knowledge" surface={SURFACE_DEF} scope={SCOPE} host={makeHost(status)} />);
      expect((await screen.findByTestId('knowledge-mode')).textContent).toBe('Grafo y vectores');
      expect(screen.getByTestId('knowledge-reindex-btn').textContent).toBe('Reindexar');
      expect(screen.getByTestId('knowledge-vector-warning').textContent).toContain(`El índice vectorial va ${(1200).toLocaleString('es')} fragmentos por detrás.`);
      expect(screen.getByTestId('knowledge-gaps-unresolved').textContent).toContain('Enlaces sin resolver');
      expect(screen.getByTestId('knowledge-gaps-orphans').textContent).toContain('Lonely');
      fireEvent.click(screen.getByTestId('knowledge-reindex-btn'));
      expect((await screen.findByTestId('knowledge-action-result')).textContent).toBe('Reindexadas 5 notas y 3 enlaces.');
    } finally {
      setLocale(null);
    }
  });
});
