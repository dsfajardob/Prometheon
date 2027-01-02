import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ReactFlowProvider } from '@xyflow/react';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  AssetCatalogRecord, AssetDetailResponse, AssetHandle, FlowGraph, FlowId, FlowNode,
  HandoverAssetEntry, HandoverRecord, NodeKind, SessionPipelineNodeSummary, SessionPipelineResponse, SessionStatus, Value,
} from '@prometheon/contracts';
import { createSpec003ApiClient, createStarterAgents, turnRoundFlowEngine, useAgentRosterStore, useSessionStore } from '@prometheon/domain';
import type { AssetCatalogApiClient } from '@prometheon/domain';
import { makeSession, makeTurn } from '@prometheon/domain/testing';
import { loadHandoverDrawer } from '@prometheon/inspectors';
import { SubFlowFrameNode } from '@prometheon/nodes';
import { SessionGraphView } from './SessionGraphView';
import { resolveApiBaseUrl } from '../origin';

const DESIGN_FORBIDDEN = /#[0-9a-f]{3,8}\b|\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)(?:-\d+)?\b|\bdark:|transition-all/i;
const SOURCES = Object.values(import.meta.glob<string>(
  ['./SessionGraphView.tsx', '../../../nodes/src/SubFlowFrameNode.tsx', '../../../inspectors/src/HandoverDrawer.tsx'],
  { query: '?raw', import: 'default', eager: true },
));
const roster = createStarterAgents(1_765_000_000_000);
const AGENT: NodeKind = { Agent: { agent_id: roster[0]?.id ?? null, overrides: null, output_globs: [] } };
const assertClean = (container: HTMLElement): void => {
  expect([window.innerWidth, window.innerHeight]).toEqual([1440, 900]);
  expect(container.querySelector('iframe, object, embed')).toBeNull();
  for (const el of container.querySelectorAll('[class]')) expect(el.getAttribute('class') ?? '').not.toMatch(DESIGN_FORBIDDEN);
};
const node = (id: string, kind: NodeKind, turnId: string): FlowNode => ({ id, label: id, position: { x: 0, y: 0 }, kind, ...createDefaultPortsForKind(kind), ui_meta: { turn_id: turnId } });
const config = (id: FlowId, steps: readonly [string, string][], members: readonly FlowNode[]): ReturnType<typeof turnRoundFlowEngine.extractConfigFile> => {
  const graph: FlowGraph = {
    id, name: id, description: '', edges: [],
    nodes: [{ id: 'start', label: 'Start', position: { x: 0, y: 0 }, kind: { Start: {} }, ...createDefaultPortsForKind({ Start: {} }) }, ...members, { id: 'end', label: 'End', position: { x: 0, y: 0 }, kind: { End: {} }, ...createDefaultPortsForKind({ End: {} }) }],
    ui_meta: { is_template: false, turns: steps.map(([stepId, title], i) => ({ id: stepId, order_index: i + 1, title, description: '' })), rounds: [] },
  };
  return turnRoundFlowEngine.extractConfigFile(graph);
};

const TOP = config('flw_top', [['s1', 'Produce']], [node('factory', { SubFlow: { flow_id: 'flw_art', output_kind: 'Asset' } }, 's1')]);
const ART = config('flw_art', [['a1', 'Paint'], ['a2', 'Polish']], [node('painter', AGENT, 'a1'), node('sub', { SubFlow: { flow_id: 'flw_sub', output_kind: 'Asset' } }, 'a2')]);
const SUB = config('flw_sub', [['q1', 'Bake']], [node('baker', AGENT, 'q1')]);
const SUB_FRAME = 'flw_top/factory>>flw_art/sub';
const SESSION = makeSession({
  id: 'ses_top', title: 'Studio run', status: 'Running',
  launch_snapshot: { flow: TOP, skipped_step_ids: [], launched_at_utc_ms: 1 },
  turns: [makeTurn({ id: 'trn_prod', session_id: 'ses_top', step_id: 's1', title: 'Produce', status: 'Running' })],
});
const mkHandle = (hash: string, mime: string, filename: string, kind: AssetHandle['kind'] = 'Image', size_bytes = 2048): AssetHandle =>
  ({ hash, kind, mime, size_bytes, filename, producer_node: 'painter' });
const mkAsset = (id: string, sessionId: string, path: string, file: AssetHandle, extra: Partial<AssetCatalogRecord> = {}): AssetCatalogRecord => ({
  id, session_id: sessionId, run_id: 'run_1', node_id: 'painter', iteration: 1, folder_id: 'fld_art',
  relative_path: path, file, made_by: { by: 'not_reported' }, version: 1, collected_at_utc_ms: 10, ...extra,
});
const toAssetEntriesValue = (entries: readonly HandoverAssetEntry[]): Value => entries.map((e): Value => ({
  staged_path: e.staged_path ?? null,
  record: {
    id: e.record.id, relative_path: e.record.relative_path, description: e.record.description ?? null,
    file: { hash: e.record.file.hash, kind: e.record.file.kind, mime: e.record.file.mime, size_bytes: e.record.file.size_bytes, filename: e.record.file.filename, producer_node: e.record.file.producer_node },
    measures: e.record.measures == null ? null : { ...(e.record.measures.width_px != null ? { width_px: e.record.measures.width_px } : {}), ...(e.record.measures.height_px != null ? { height_px: e.record.measures.height_px } : {}), ...(e.record.measures.duration_ms != null ? { duration_ms: e.record.measures.duration_ms } : {}) },
  },
}));
const piece = (id: string, parent: string | null, nodeId: string | null, status: SessionStatus, more: Partial<SessionPipelineNodeSummary> = {}): SessionPipelineNodeSummary => ({
  session: { session_id: id, parent_session_id: parent, parent_node_id: nodeId, depth: parent === null ? 0 : 1, title: id, status, waiting_count: 0, cards_count: 0, tokens: { input_tokens: 0, output_tokens: 0 }, active_ms: 0 },
  active_node_ids: [], waiting_node_ids: [], summary: status, started_at_utc_ms: 1, ...more,
});

beforeEach(() => {
  Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
  Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 900 });
  useAgentRosterStore.setState({ agents: roster, harnesses: [], errorMessage: null, fieldErrors: {} });
});
afterEach(() => { cleanup(); useSessionStore.getState().reset(); useAgentRosterStore.getState().reset(); });

describe('MEDIA-05C nested factory asset-count header pill and handover drawer thumbnails (1440x900)', () => {
  it.each([[true, 14, '14 assets'], [false, 14, '14 assets'], [true, 1, '1 asset'], [false, 0, null]] as const)(
    'SubFlowFrameNode open=%s count=%i shows %s with tabular-nums',
    (open, assetCount, expected) => {
      const { container } = render(
        <ReactFlowProvider>
          <SubFlowFrameNode
            frameId="factory" nodeId={null} title="Asset factory" flowName="Art" pinnedVersion={1} outputKind="Asset"
            takes={[]} returns={[]} needs={[]} open={open} zoomTier="near" alsoIn={null} focused={false} width={320} height={180}
            boxes={[]} inputs={[]} outputs={[]} preview={null} onToggleOpen={vi.fn()} onFocus={vi.fn()} onOpenFlow={vi.fn()}
            live={{ light: 'done', summary: 'Done', atWork: null, assetCount, cards: [], onSelectCard: vi.fn(), nodes: [], onOpenNode: vi.fn() }}
          />
        </ReactFlowProvider>,
      );
      const pill = screen.queryByTestId('subflow-frame-assets-factory');
      expect(pill?.textContent ?? null).toBe(expected);
      if (pill !== null) expect(pill.className).toContain('tabular-nums');
      assertClean(container);
    },
  );

  it('mounts ?tree=true asset counts on unfolded & folded nested frames and renders handover thumbnails + prompt/measure captions', async () => {
    const hero = mkAsset('asc_hero', 'ses_art', 'art/hero.png', mkHandle('a'.repeat(64), 'image/png', 'hero.png', 'Image', 4096), { measures: { width_px: 1024, height_px: 512 }, description: 'Hero banner v1', made_by: { by: 'try', try_id: 'try_hero' } });
    const svg = mkAsset('asc_svg', 'ses_art', 'art/logo.svg', mkHandle('b'.repeat(64), 'image/svg+xml', 'logo.svg', 'Image', 512));
    const clip = mkAsset('asc_clip', 'ses_sub', 'audio/theme.wav', mkHandle('c'.repeat(64), 'audio/wav', 'theme.wav', 'Audio', 1_048_576), { measures: { duration_ms: 12_000 }, description: 'Main theme loop' });
    const extras = Array.from({ length: 11 }, (_, i) => mkAsset(`asc_x_${String(i)}`, i < 6 ? 'ses_art' : 'ses_sub', `art/prop_${String(i)}.webp`, mkHandle(String(i).padStart(64, '0'), 'image/webp', `prop_${String(i)}.webp`)));
    const allAssets: readonly AssetCatalogRecord[] = [hero, svg, clip, ...extras];
    const handedEntries: readonly HandoverAssetEntry[] = [
      { record: hero, staged_path: '.prometheon/sessions/ses_top/handover/ses_art/hero.png' },
      { record: svg, staged_path: '.prometheon/sessions/ses_top/handover/ses_art/logo.svg' },
      { record: clip, staged_path: null },
    ];
    const handover: HandoverRecord = {
      child_session_id: 'ses_art', parent_session_id: 'ses_top', top_session_id: 'ses_top', parent_node_id: 'factory', parent_round: 1, parent_iteration: 1, attempt: 1, flow_id: 'flw_art', status: 'completed',
      values: { assets: toAssetEntriesValue(handedEntries) }, deliveries: [],
      assets: [{ asset: hero.file, path: '.prometheon/sessions/ses_top/handover/ses_art/hero.png' }, { asset: svg.file, path: '.prometheon/sessions/ses_top/handover/ses_art/logo.svg' }],
      deterministic_note: 'Produced 14 assets.', open_items: [], created_at_utc_ms: 20,
    };
    const pipeline: SessionPipelineResponse = {
      top_session_id: 'ses_top', tree_flows: [{ flow_id: 'flw_art', flow: ART }, { flow_id: 'flw_sub', flow: SUB }],
      nodes: [piece('ses_top', null, null, 'Running'), piece('ses_art', 'ses_top', 'factory', 'Completed', { handover, summary: 'Done' }), piece('ses_sub', 'ses_art', 'sub', 'Completed', { summary: 'Baked' })],
    };
    const catalogClient: AssetCatalogApiClient = {
      listSessionAssets: vi.fn(async (_sid, page) => { expect(page?.tree).toBe(true); return { assets: [...allAssets] }; }),
      getSessionAsset: vi.fn(async (_sid, aid): Promise<AssetDetailResponse> => ({
        asset: hero, versions: [], in_project: 'same',
        made: aid === 'asc_hero' ? { id: 'try_hero', run_id: 'run_1', node_id: 'painter', invocation_id: 'inv_1', agent_id: 'a', name: 'hero', try_number: 1, source: { from: 'picture', prompt: 'Warm sunset skyline' }, started_at_utc_ms: 1 } : null,
      })),
      // Another host than the app's: the drawer's own links must not be derived from it.
      assetContentUrl: (sid, aid) => `http://catalog/api/sessions/${sid}/assets/${aid}/content`,
    };
    useSessionStore.setState({ sessions: [SESSION], client: { ...createSpec003ApiClient('http://daemon'), getSessionPipeline: vi.fn(async () => pipeline), getSession: vi.fn(async () => SESSION), connectSessionEvents: () => () => {} } });

    const { container } = render(<SessionGraphView session={SESSION} agents={roster} selectedTurnId={null} onSelectTurn={vi.fn()} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} assetCatalogClient={catalogClient} />);
    expect((await screen.findByTestId('subflow-frame-assets-factory')).textContent).toBe('14 assets');
    expect(screen.getByTestId(`subflow-frame-assets-${SUB_FRAME}`).textContent).toBe('6 assets');
    expect(screen.getByTestId('subflow-frame-assets-factory').className).toContain('tabular-nums');
    fireEvent.click(screen.getByTestId('subflow-frame-chevron-factory'));
    expect([screen.getByTestId('subflow-frame-factory').getAttribute('data-frame-open'), screen.getByTestId('subflow-frame-assets-factory').textContent]).toEqual(['false', '14 assets']);

    fireEvent.click(screen.getByTestId('subflow-frame-header-factory'));
    fireEvent.click(screen.getByTestId('nested-session-handover'));
    const drawer = await screen.findByTestId('handover-drawer');
    expect(within(drawer).getByTestId('handover-value-asset-thumb-asc_hero').getAttribute('src')).toBe('http://catalog/api/sessions/ses_top/assets/asc_hero/content');
    expect(within(drawer).getByTestId(`handover-asset-download-${hero.file.hash}`).getAttribute('href')).toBe(`${resolveApiBaseUrl()}/api/assets/${hero.file.hash}`);
    expect([within(drawer).getByTestId('handover-value-asset-measures-asc_hero').textContent, within(drawer).getByTestId('handover-value-asset-measures-asc_clip').textContent]).toEqual(['1024 × 512 · 4.0 KB', '0:12 · 1.0 MB']);
    await waitFor(() => { expect(within(drawer).getByTestId('handover-value-asset-caption-asc_hero').textContent).toBe('Warm sunset skyline — Hero banner v1'); });
    expect([within(drawer).queryByTestId('handover-value-asset-thumb-asc_svg'), within(drawer).queryByTestId('handover-value-asset-thumb-asc_clip')]).toEqual([null, null]);
    expect(drawer.querySelectorAll('img').length).toBeLessThanOrEqual(8);
    assertClean(container);
    expect(SOURCES).toHaveLength(3);
    for (const src of SOURCES) expect(src).not.toMatch(DESIGN_FORBIDDEN);
  });

  it('caps HandoverDrawer passive raster thumbnails at 8 while preserving captions and measures', async () => {
    const { default: HandoverDrawer } = await loadHandoverDrawer();
    const entries: readonly HandoverAssetEntry[] = Array.from({ length: 10 }, (_, i) => ({
      record: mkAsset(`asc_${String(i)}`, 'ses_art', `art/img_${String(i)}.png`, mkHandle(String(i).padStart(64, 'a'), 'image/png', `img_${String(i)}.png`, 'Image', 1024), { measures: { width_px: 640, height_px: 480 }, description: `Frame ${String(i)}` }),
      staged_path: null,
    }));
    const handover: HandoverRecord = {
      child_session_id: 'ses_art', parent_session_id: 'ses_top', top_session_id: 'ses_top', parent_node_id: 'factory', parent_round: 1, parent_iteration: 1, attempt: 1, flow_id: 'flw_art', status: 'completed',
      values: { assets: toAssetEntriesValue(entries) }, deliveries: [], assets: [], deterministic_note: 'Ten pictures.', open_items: [], created_at_utc_ms: 1,
    };
    const { container } = render(<HandoverDrawer handover={handover} apiBaseUrl="http://daemon" onClose={vi.fn()} />);
    expect(container.querySelectorAll('img')).toHaveLength(8);
    expect([screen.getByTestId('handover-value-asset-measures-asc_0').textContent, screen.getByTestId('handover-value-asset-caption-asc_0').textContent]).toEqual(['640 × 480 · 1.0 KB', 'Frame 0']);
    assertClean(container);
  });
});
