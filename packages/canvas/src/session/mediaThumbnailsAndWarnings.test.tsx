import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  AgentProfile, AssetCatalogRecord, AssetDetailResponse, AssetHandle, CardReviewEntry, FlowGraph, FlowNode,
  HarnessOverview, LinkedFolder, NodeRuntimeState, Project, SessionPreflightResponse, SessionReportAssetManifest,
} from '@prometheon/contracts';
import {
  REVIEWER_MODEL_LACKS_VISION_CODE, createSpec003ApiClient, useAgentRosterStore, useCatalogStore,
  useDisclaimerStore, useFlowGraphStore, useProjectStore, useSessionStore,
} from '@prometheon/domain';
import { makeCard, makeSession, makeTurn } from '@prometheon/domain/testing';
import { NodeInspectorDrawer } from '@prometheon/inspectors/drawer';
import { createDefaultPluginRegistry } from '../registry';
import { DedicatedFlowGraphView } from '../flows/DedicatedFlowGraphView';
import { CardReviewPanel } from './CardReviewPanel';
import { NewSessionModal } from './NewSessionModal';
import { SummaryView } from './SummaryView';

const DESIGN_FORBIDDEN = /#[0-9a-f]{3,8}\b|\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)(?:-\d+)?\b|\bdark:|transition-all/i;
const json = (body: unknown, status = 200): Response => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
const urlOf = (input: RequestInfo | URL): string => (typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url);
const assertCleanUi = (container: HTMLElement, mediaScope?: HTMLElement): void => {
  expect([window.innerWidth, window.innerHeight]).toEqual([1440, 900]);
  expect(container.querySelector('iframe, object, embed')).toBeNull();
  if (mediaScope !== undefined) expect(mediaScope.querySelector('svg')).toBeNull();
  expect(Array.from(container.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/)).filter((c) => DESIGN_FORBIDDEN.test(c))).toEqual([]);
};

const FOLDER: LinkedFolder = { id: 'fld_art', path: '/repo/art', label: 'Art', is_primary_output: true, access: 'ReadWrite', is_writable_on_disk: true, description: '', is_git_repo: true, link_status: 'Ready' };
const PROJECT: Project = { id: 'prj_m', name: 'demo', description: '', root_path: '/repo/art', asset_output_subdir: 'assets', linked_folders: [FOLDER], core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 1 };
const mkHandle = (hash: string, kind: AssetHandle['kind'], mime: string, filename: string, size_bytes = 2048): AssetHandle => ({ hash, kind, mime, size_bytes, filename, producer_node: 'artist_1' });
const mkAsset = (id: string, path: string, file: AssetHandle, extra: Partial<AssetCatalogRecord> = {}): AssetCatalogRecord => ({
  id, session_id: 'ses_m', card_id: 'crd_1', run_id: 'run_1', node_id: 'artist_1', iteration: 1, folder_id: 'fld_art',
  relative_path: path, file, made_by: { by: 'not_reported' }, version: 1, collected_at_utc_ms: 10, ...extra,
});

beforeEach(() => {
  Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
  Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 900 });
  localStorage.clear();
  useSessionStore.getState().reset();
  useProjectStore.setState({ projects: [PROJECT] });
  useCatalogStore.setState({ saved: null, draft: null, dirty: false, status: 'idle', error: null, pendingDiffs: null });
  useDisclaimerStore.setState({ view: null });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); useSessionStore.getState().reset(); useProjectStore.getState().reset(); useAgentRosterStore.getState().reset(); });

describe('MEDIA-05B cross-view thumbnails and vision warnings (1440x900)', () => {
  it('renders passive-image thumbnails with prompts/descriptions in CardReviewPanel history and skips SVG', async () => {
    const card = makeCard({ id: 'crd_1', session_id: 'ses_m', code: 'C-1', column: 'HumanReview', folder_id: 'fld_art', branch_name: 'b/C-1' });
    const session = makeSession({ id: 'ses_m', project_id: 'prj_m', project_name: 'demo', status: 'NeedsYou', turns: [makeTurn({ id: 't1', session_id: 'ses_m', title: 'Review' })], cards: [card] });
    const reviews: readonly CardReviewEntry[] = [{ gate_id: 'gat_1', round: 1, decision: { decision: 'send_back', note: 'Brighten' }, by: { kind: 'user' }, decided_at_utc_ms: 1_760_000_000_000 }];
    const png = mkAsset('asc_png', 'assets/hero.png', mkHandle('h_png', 'Image', 'image/png', 'hero.png'), { made_by: { by: 'try', try_id: 'try_1' }, description: 'Hero banner v1' });
    const svg = mkAsset('asc_svg', 'assets/logo.svg', mkHandle('h_svg', 'Image', 'image/svg+xml', 'logo.svg'));
    const detail: AssetDetailResponse = { asset: png, versions: [], in_project: 'same', made: { id: 'try_1', session_id: 'ses_m', card_id: 'crd_1', run_id: 'run_1', node_id: 'artist_1', invocation_id: 'inv_1', agent_id: 'agt_1', name: 'hero', try_number: 1, source: { from: 'picture', prompt: 'Warm sunset skyline' }, started_at_utc_ms: 1 } };
    vi.stubGlobal('fetch', vi.fn((input: RequestInfo | URL): Promise<Response> => {
      const url = urlOf(input);
      if (url.includes('/reviews')) return Promise.resolve(json(reviews));
      if (url.includes('/advice') || url.includes('/comments')) return Promise.resolve(json([]));
      if (url.endsWith('/assets/asc_png')) return Promise.resolve(json(detail));
      if (url.endsWith('/assets')) return Promise.resolve(json({ assets: [png, svg] }));
      if (url.includes('/diff')) return Promise.resolve(json({ base_sha: 'b', head_sha: 'h', since_last_review: false, from_saved_artifact: false, summary: { files: [], insertions: 0, deletions: 0 }, files: [] }));
      return Promise.resolve(json(session));
    }));
    const client = { ...createSpec003ApiClient('http://daemon'), connectSessionEvents: () => () => {} };
    useSessionStore.setState({ sessions: [session], gates: [], client });

    const { container } = render(<CardReviewPanel session={session} card={card} folders={[FOLDER]} client={client} expanded />);
    const thumb = await screen.findByTestId('card-review-thumb-asc_png');
    expect(thumb.querySelector('img')?.getAttribute('src')).toBe('http://daemon/api/sessions/ses_m/assets/asc_png/content');
    await waitFor(() => { expect(screen.getByTestId('card-review-thumb-caption-asc_png').textContent).toBe('Warm sunset skyline — Hero banner v1'); });
    expect(screen.queryByTestId('card-review-thumb-asc_svg')).toBeNull();
    assertCleanUi(container, thumb);
  });

  it('mounts NodeAssetThumbnails in NodeInspectorDrawer with passive rasters + previews, skips SVG, and opens Diffs & Assets on click', () => {
    const kind = { Agent: { agent_id: 'agt_art', overrides: null, output_globs: ['assets/**'] } };
    const ports = createDefaultPortsForKind(kind);
    const node: FlowNode = { id: 'artist_1', label: 'Artist', position: { x: 0, y: 0 }, kind, inputs: ports.inputs, outputs: ports.outputs };
    const runtime: NodeRuntimeState = {
      nodeId: 'artist_1', status: 'Succeeded', iteration: 1, tokenUsage: { input_tokens: 10, output_tokens: 5 },
      quotaStatus: 'Healthy', breakReason: null, logAsset: null, error: null,
      outputs: { out_img: { Asset: mkHandle('h_out', 'Image', 'image/webp', 'cover.webp', 4096) }, out_svg: { Asset: mkHandle('h_svg', 'Image', 'image/svg+xml', 'bad.svg', 512) } },
    };
    const previewRec = mkAsset('asc_glb', 'models/crate.glb', mkHandle('h_glb', 'Model3d', 'model/gltf-binary', 'crate.glb'), { description: 'Wooden crate render', preview_file: mkHandle('h_prev', 'Image', 'image/png', 'crate.png', 1024) });
    const { container } = render(
      <NodeInspectorDrawer
        node={node} runtime={runtime} logs={[]} apiBaseUrl="http://daemon" onClose={vi.fn()} catalogAssets={[previewRec]}
        nodeSnapshot={{ node_id: 'artist_1', status: 'Succeeded', iteration: 1, token_usage: { input_tokens: 10, output_tokens: 5 }, quota_status: 'Healthy', outputs: {}, composed_prompt: { parts: [], rendered: 'Paint isometric crate cover' } }}
      />,
    );
    const strip = screen.getByTestId('node-asset-thumbnails');
    expect(within(strip).getByTestId('node-asset-thumb-h_out').querySelector('img')?.getAttribute('src')).toBe('http://daemon/api/assets/h_out');
    expect(within(strip).getByTestId('node-asset-thumb-caption-h_out').textContent).toBe('Paint isometric crate cover');
    expect(within(strip).getByTestId('node-asset-thumb-asc_glb').querySelector('img')?.getAttribute('src')).toBe('http://daemon/api/assets/h_prev');
    expect(within(strip).getByTestId('node-asset-thumb-caption-asc_glb').textContent).toBe('Wooden crate render');
    expect(within(strip).queryByTestId('node-asset-thumb-h_svg')).toBeNull();
    fireEvent.click(within(strip).getByTestId('node-asset-thumb-h_out').querySelector('button')!);
    expect(screen.getByTestId('inspector-tab-assets').getAttribute('aria-selected')).toBe('true');
    assertCleanUi(container, strip);
  });

  it('renders SummaryView passive-image thumbnails and includes the <=200 KB report manifest in Markdown and text exports', async () => {
    const session = makeSession({ id: 'ses_m', project_id: 'prj_m', project_name: 'demo', title: 'Art run', brief: 'Make icons' });
    const manifest: SessionReportAssetManifest = {
      inlined_bytes: 1200, truncated: true,
      entries: [
        { asset_id: 'asc_small', relative_path: 'assets/badge.png', kind: 'Image', mime: 'image/png', size_bytes: 1200, measures: { width_px: 128, height_px: 128 }, description: 'Crisp emblem', inline_base64: 'iVBORw0KGgo=', omitted_large_binary: false },
        { asset_id: 'asc_big', relative_path: 'assets/poster.png', kind: 'Image', mime: 'image/png', size_bytes: 300_000, description: 'Full poster', inline_base64: null, omitted_large_binary: true },
        { asset_id: 'asc_svg', relative_path: 'assets/vec.svg', kind: 'Image', mime: 'image/svg+xml', size_bytes: 400, description: 'Vector icon', inline_base64: null, omitted_large_binary: true },
      ],
    };
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
    const { container } = render(
      <SummaryView
        session={session} agents={[]} flows={[]} visibleViewIds={['summary']} selectedTurnId={null} onSelectTurn={vi.fn()} onOpenView={vi.fn()} onAddTurn={vi.fn()} apiBaseUrl="http://daemon"
        mediaReviewClient={{ getAssetDiffPair: vi.fn(), selectCandidate: vi.fn(), getSessionReportAssetManifest: vi.fn().mockResolvedValue(manifest) }}
        assetCatalogClient={{
          listSessionAssets: vi.fn(), assetContentUrl: (sid, aid) => `http://daemon/api/sessions/${sid}/assets/${aid}/content`,
          getSessionAsset: vi.fn((_sid: string, aid: string): Promise<AssetDetailResponse> => aid === 'asc_small'
            ? Promise.resolve({ asset: mkAsset('asc_small', 'assets/badge.png', mkHandle('h1', 'Image', 'image/png', 'badge.png')), versions: [], in_project: 'same', made: { id: 'try_1', run_id: 'r', node_id: 'n', invocation_id: 'i', agent_id: 'a', name: 'badge', try_number: 1, source: { from: 'picture', prompt: 'Golden compass badge' }, started_at_utc_ms: 1 } })
            : Promise.reject(new Error('no detail'))),
        }}
      />,
    );
    const thumb = await screen.findByTestId('summary-asset-thumb-asc_small');
    expect(thumb.querySelector('img')?.getAttribute('src')).toBe('http://daemon/api/sessions/ses_m/assets/asc_small/content');
    await waitFor(() => { expect(screen.getByTestId('summary-asset-caption-asc_small').textContent).toBe('Golden compass badge — Crisp emblem'); });
    expect(screen.getByTestId('summary-asset-caption-asc_big').textContent).toBe('Full poster');
    expect(screen.queryByTestId('summary-asset-thumb-asc_svg')).toBeNull();

    fireEvent.click(screen.getByTestId('summary-copy-markdown'));
    await waitFor(() => { expect(writeText).toHaveBeenCalledTimes(1); });
    const md = String(writeText.mock.calls[0]?.[0] ?? '');
    expect(md).toContain('![assets/badge.png](data:image/png;base64,iVBORw0KGgo=)');
    expect(md).toContain('assets/poster.png');
    expect(md).toContain('(omitted from inline report)');
    expect(md).toContain('Additional session assets were omitted');

    fireEvent.click(screen.getByTestId('summary-export-menu'));
    fireEvent.click(await screen.findByTestId('summary-write-text'));
    const plain = screen.getByTestId('summary-plain-text').textContent ?? '';
    expect(plain).toContain('assets/badge.png');
    expect(plain).toContain('assets/poster.png (Image');
    expect(plain).not.toContain('inlined');
    expect(plain).not.toContain('<=200 KB');
    assertCleanUi(container, screen.getByTestId('summary-media-thumbnails'));
  });

  it('surfaces non-blocking reviewer_model_lacks_vision warnings in FlowValidationPanel via DedicatedFlowGraphView and in NewSessionModal preflight', async () => {
    const blindHarness: HarnessOverview = {
      descriptor: { harness_id: 'LocalCli', display_name: 'Local CLI', harness_class: 'LocalCliHarness', binary_name: 'local-cli', capabilities: { structured_stream: true }, models: [{ id: 'text-only', label: 'Text Only', efforts: [], supports_vision: false }], commands: [], checked_versions: null },
      detection: { harness_id: 'LocalCli', installed: true, resolved_path: '/bin/local-cli', version: '1.0.0', login: 'signed_in' },
    };
    const mkAgent = (id: string, name: string, outputKind: 'asset' | 'verdict'): AgentProfile => ({
      id, project_id: null, name, role: name, avatar_cas_hash: null,
      runtime: { runtime_kind: 'cli_harness', provider: 'LocalCli', model: 'text-only', effort: null, system_prompt: '', main_prompt: '{{prompt}}', tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] } },
      output_contract: outputKind === 'asset' ? { kind: 'asset', accepted_mimes: ['image/png'] } : { kind: 'verdict' },
      budgets: { timeout_secs: 60, max_turns: null, max_consults: null }, created_at_utc_ms: 1, updated_at_utc_ms: 1,
    });
    const agents: readonly AgentProfile[] = [mkAgent('agt_gen', 'Painter', 'asset'), mkAgent('agt_rev', 'Critic', 'verdict')];
    const [pStart, pGen, pRev] = [createDefaultPortsForKind({ Start: {} }), createDefaultPortsForKind({ Agent: { agent_id: 'agt_gen', overrides: null, output_globs: [] } }), createDefaultPortsForKind({ Agent: { agent_id: 'agt_rev', overrides: null, output_globs: [] } })];
    const flow: FlowGraph = {
      id: 'flw_vis', name: 'Art Review', description: '',
      nodes: [
        { id: 'start_1', label: 'Start', position: { x: 0, y: 0 }, kind: { Start: {} }, inputs: pStart.inputs, outputs: pStart.outputs },
        { id: 'n_gen', label: 'Painter', position: { x: 200, y: 0 }, kind: { Agent: { agent_id: 'agt_gen', overrides: null, output_globs: [], required_output: 'Asset' } }, inputs: pGen.inputs, outputs: pGen.outputs, ui_meta: { turn_id: 't1' } },
        { id: 'n_rev', label: 'Critic', position: { x: 400, y: 0 }, kind: { Agent: { agent_id: 'agt_rev', overrides: null, output_globs: [], required_output: 'Verdict' } }, inputs: pRev.inputs, outputs: pRev.outputs, ui_meta: { turn_id: 't2' } },
      ],
      edges: [{ id: 'e_art', source_node: 'n_gen', source_port: pGen.outputs[0]!.id, target_node: 'n_rev', target_port: pRev.inputs[0]!.id, kind: 'Forward' }],
      ui_meta: { is_template: false, turns: [{ id: 't1', order_index: 1, title: 'Draw', description: '', output_kind: 'Asset' }, { id: 't2', order_index: 2, title: 'Review', description: '', output_kind: 'Verdict' }] },
    };
    useAgentRosterStore.setState({ agents: [...agents], harnesses: [blindHarness], errorMessage: null, fieldErrors: {} });
    useFlowGraphStore.getState().loadFlow(flow);

    const { container } = render(
      <DedicatedFlowGraphView
        registry={createDefaultPluginRegistry()} apiBaseUrl="http://daemon" rosterAgents={agents} savedFlows={[]} edgeMode="Forward" edgeInteraction="OutputHandoff" activeTurnFilter={null} hideTalkLines={false}
        isSaving={false} isStartingRun={false} isCancellingRun={false} selectedNode={null} bannerTitle="" bannerMessages={[]} canDismissBanner={false}
        onBackToFlows={vi.fn()} onChangeEdgeMode={vi.fn()} onChangeEdgeInteraction={vi.fn()} onChangeTurnFilter={vi.fn()} onToggleHideTalkLines={vi.fn()} onRefreshSavedFlows={vi.fn()} onSave={vi.fn()} onRun={vi.fn().mockResolvedValue(undefined)}
        onCancel={vi.fn()} onBrowseDirectory={vi.fn().mockResolvedValue({ path: '/repo', parent: null, entries: [] })} onCloseInspector={vi.fn()} onUpdateNode={vi.fn()} onDeleteNode={vi.fn()} onDismissBanner={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByTestId('flow-validation-status-pill'));
    const diag = await screen.findByTestId('validation-diagnostic-0');
    expect([diag.getAttribute('data-code'), diag.getAttribute('data-severity'), screen.getByTestId('validation-panel-error-count').textContent]).toEqual([REVIEWER_MODEL_LACKS_VISION_CODE, 'warning', '0 errors']);
    assertCleanUi(container);
    cleanup();

    const preflight: SessionPreflightResponse = {
      inputs: [], defaults: { title: '', brief: '', yolo_enabled: false, turns: [] },
      report: { can_launch: true, skipped_step_ids: [], checks: [{ id: `${REVIEWER_MODEL_LACKS_VISION_CODE}:n_rev`, status: 'Warn', summary: "Critic (agent 'Critic') uses model 'text-only', which lacks vision to review visual assets.", remediation: 'Choose a model with vision support or continue without visual review.', node_id: 'n_rev', step_id: 't2' }] },
    };
    const modalClient = { ...createSpec003ApiClient('http://daemon'), preflightSession: vi.fn().mockResolvedValue(preflight), listSessionTemplates: vi.fn().mockResolvedValue([]) };
    const { container: modalContainer } = render(<NewSessionModal isOpen projects={[PROJECT]} defaultProjectId={PROJECT.id} agents={agents} flows={[flow]} spec003Client={modalClient} onClose={vi.fn()} onCreated={vi.fn()} />);
    fireEvent.change(screen.getByTestId('new-session-title'), { target: { value: 'Hero art check' } });
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_vis' } });
    expect((await screen.findByTestId(`new-session-preflight-${REVIEWER_MODEL_LACKS_VISION_CODE}:n_rev`)).textContent).toContain('lacks vision');
    expect(screen.getByTestId('new-session-submit').hasAttribute('disabled')).toBe(false);
    assertCleanUi(modalContainer);
  });
});
