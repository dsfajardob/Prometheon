import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  AgentProfile, FlowConfigFile, FlowGraph, FlowNode, FlowSummary, FlowUsageRef, HarnessOverview, NodeKind, OutputKind,
} from '@prometheon/contracts';
import { turnRoundFlowEngine, useFlowGraphStore } from '@prometheon/domain';
import type { HarnessConfigApiClient, SaveFlowOptions } from '@prometheon/domain';
import { EMPTY_HARNESS_CAPABILITIES } from '@prometheon/domain/testing';
import { FlowGraphPaletteSidebar } from './FlowGraphPaletteSidebar';
import { InPlaceSubFlowEditDrawer } from './InPlaceSubFlowEditDrawer';
import { NewFlowModal } from './NewFlowModal';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;
const expectCalm = (): void => {
  const classes = Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
  expect(classes.filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);
};

function node(id: string, kind: NodeKind, turn: string): FlowNode {
  const ports = createDefaultPortsForKind(kind);
  return { id, label: id, position: { x: 0, y: 0 }, kind, inputs: ports.inputs, outputs: ports.outputs, ui_meta: { turn_id: turn } };
}
/** A flow of one step, `Only`, returning `kind`; with `runs`, a flow step there runs that flow. */
function flow(id: string, name: string, kind: OutputKind, runs?: string): FlowGraph {
  return turnRoundFlowEngine.ensureStartAndEndNodes({
    id, name, description: '', edges: [],
    nodes: [node('writer', { Agent: { agent_id: null, output_globs: [] } }, 'only'), ...(runs === undefined ? [] : [node('inner', { SubFlow: { flow_id: runs, output_kind: kind } }, 'only')])],
    ui_meta: { is_template: false, rounds: [], turns: [{ id: 'only', order_index: 1, title: 'Only', description: '', output_kind: kind }] },
  });
}
const summary = (id: string, name: string, archived?: number): FlowSummary => ({
  id, name, description: '', node_count: 3, edge_count: 0, updated_at_ms: 1, ...(archived === undefined ? {} : { archived_at_utc_ms: archived }),
});
const usage = (flow_id: string, flow_name: string, pinned_version?: number): FlowUsageRef => ({
  flow_id, flow_name, node_id: 'step', node_label: 'Dev', ...(pinned_version === undefined ? {} : { pinned_version }),
});

const harness: HarnessOverview = {
  descriptor: {
    harness_id: 'fake', harness_class: 'FakeHarness', display_name: 'Fake', binary_name: 'fake', capabilities: EMPTY_HARNESS_CAPABILITIES, commands: [],
    models: [{ id: 'fake-small', label: 'Small', efforts: ['low', 'high'] }, { id: 'fake-large', label: 'Large', efforts: ['low', 'high'] }],
  },
  detection: { harness_id: 'fake', installed: true, login: 'unknown' },
};
const coder: AgentProfile = {
  id: 'agt_coder', project_id: null, name: 'Coder', role: 'Codes', avatar_cas_hash: null,
  runtime: { runtime_kind: 'cli_harness', provider: 'fake', model: 'fake-small', effort: 'low', system_prompt: '', main_prompt: '', tools: { read: true, edit: true, shell: false, web: false, library_item_ids: [] } },
  output_contract: { kind: 'code' },
  budgets: { timeout_secs: 300, max_turns: null, max_consults: null },
  ui_meta: { category: 'Dev', archived: false, icon_glyph: null, icon_color: 'blue', brain_write: false, stop_on_repeat: true, fallback_models: [], fallback_when_judging: false, quota_windows: [], avatar_file: null },
  created_at_utc_ms: 1, updated_at_utc_ms: 1,
};
const dev: FlowGraph = {
  id: 'flw_dev', name: 'Dev', description: '', edges: [],
  nodes: [
    node('coder', { Agent: { agent_id: 'agt_coder', output_globs: [] } }, 'build'),
    node('lint', { Code: { language: 'Python', script: 'print(1)', output_kind: 'Text' } }, 'build'),
    node('loop', { LoopController: { policy: { max_iterations: 3, break_on_quota_warning: true, until_data: [] } } }, 'build'),
  ],
  ui_meta: { is_template: false, rounds: [], turns: [{ id: 'build', order_index: 1, title: 'Build', description: '' }] },
};

describe('Flows that run flows: simple changes in place, the palette picker and From flows (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 900 });
  });
  afterEach(() => { cleanup(); });

  const SAVE_CASES = [
    { label: 'others run it', usages: [usage('flw_top', 'Game studio'), usage('flw_jam', 'Jam studio'), usage('flw_old', 'Old studio', 2)], warning: 'This changes Dev wherever it is used: Game studio and Jam studio.' },
    { label: 'only this flow runs it', usages: [usage('flw_top', 'Game studio')], warning: null },
  ] as const;
  it.each(SAVE_CASES)('changes only model/effort, on/off, loop max and Wait for me, and saves a new version ($label)', async ({ usages, warning }) => {
    const saveFlow = vi.fn<(graph: FlowGraph, options?: SaveFlowOptions) => Promise<FlowGraph>>(async (graph) => graph);
    const onSaved = vi.fn<(saved: FlowGraph) => void>();
    render(<InPlaceSubFlowEditDrawer flow={dev} pinnedVersion={null} parentFlowId="flw_top" agents={[coder]} harnesses={[harness]}
      flowClient={{ saveFlow, getFlowRevision: () => 4 }} usagesClient={{ listFlowUsages: async () => [...usages] }}
      onOpenFlow={vi.fn()} onSaved={onSaved} onClose={vi.fn()} />);
    const drawer = screen.getByTestId('inplace-subflow-drawer');
    expect(drawer.querySelectorAll('textarea')).toHaveLength(0);
    expect(drawer.querySelectorAll('input, select')).toHaveLength(6);
    fireEvent.change(screen.getByTestId('inplace-model-coder'), { target: { value: 'fake-large' } });
    fireEvent.change(screen.getByTestId('inplace-effort-coder'), { target: { value: 'high' } });
    fireEvent.click(screen.getByTestId('inplace-node-on-lint'));
    fireEvent.change(screen.getByTestId('inplace-loop-max-loop'), { target: { value: '7' } });
    fireEvent.click(screen.getByTestId('inplace-wait-build'));
    await waitFor(() => { expect(screen.getByTestId<HTMLButtonElement>('inplace-save').disabled).toBe(false); });
    fireEvent.click(screen.getByTestId('inplace-save'));
    if (warning !== null) {
      expect(saveFlow).not.toHaveBeenCalled();
      expect(screen.getByTestId('inplace-save-dialog').textContent).toContain(warning);
      fireEvent.click(screen.getByTestId('inplace-save-confirm'));
    } else {
      expect(screen.queryByTestId('inplace-save-dialog')).toBeNull();
    }
    await waitFor(() => { expect(onSaved).toHaveBeenCalledTimes(1); });
    const [saved, options] = saveFlow.mock.calls[0] ?? [];
    expect(options).toEqual({ ifMatchRevision: 4 });
    const byId = new Map(saved?.nodes.map((n) => [n.id, n]));
    expect(byId.get('coder')?.kind).toMatchObject({ Agent: { overrides: { model: 'fake-large', effort: 'high' } } });
    expect(byId.get('lint')?.ui_meta?.enabled).toBe(false);
    expect(byId.get('loop')?.kind).toMatchObject({ LoopController: { policy: { max_iterations: 7 } } });
    expect(saved?.ui_meta?.turns[0]?.wait_for_me).toBe(true);
    expect(saved?.edges).toEqual(dev.edges);
    expectCalm();
  });

  it('a step pinned to a version shows its flow read-only, and Open this flow goes to it', async () => {
    const onOpenFlow = vi.fn();
    const listFlowUsages = vi.fn(async () => []);
    render(<InPlaceSubFlowEditDrawer flow={dev} pinnedVersion={3} parentFlowId="flw_top" agents={[coder]} harnesses={[harness]}
      flowClient={{ saveFlow: vi.fn() }} usagesClient={{ listFlowUsages }} onOpenFlow={onOpenFlow} onSaved={vi.fn()} onClose={vi.fn()} />);
    await waitFor(() => { expect(listFlowUsages).toHaveBeenCalledWith('flw_dev'); });
    expect(screen.getByTestId('inplace-pinned').textContent).toContain('version 3');
    const controls = Array.from(screen.getByTestId('inplace-subflow-drawer').querySelectorAll<HTMLInputElement | HTMLSelectElement>('input, select'));
    expect(controls.length).toBeGreaterThan(0);
    expect(controls.every((control) => control.disabled)).toBe(true);
    expect(screen.queryByTestId('inplace-save')).toBeNull();
    fireEvent.click(screen.getByTestId('inplace-open-flow'));
    expect(onOpenFlow).toHaveBeenCalledWith('flw_dev');
  });

  it('the palette Flow picker greys itself, a flow leading back here and one that cannot return what the step needs, saying why', async () => {
    act(() => { useFlowGraphStore.getState().loadFlow(flow('flw_top', 'Studio', 'Code')); });
    const graphs = [flow('flw_top', 'Studio', 'Code'), flow('flw_loop', 'Loopback', 'Code', 'flw_top'), flow('flw_notes', 'Notes', 'Text'), flow('flw_dev', 'Dev', 'Code')];
    const flowClient = {
      listFlows: vi.fn(async () => [...graphs.map((g) => summary(g.id, g.name)), summary('flw_arch', 'Archived', 9)]),
      getFlow: vi.fn(async (id: string) => graphs.find((g) => g.id === id) ?? Promise.reject(new Error('missing'))),
    };
    const onAddSubFlow = vi.fn<(flow: { readonly id: string; readonly name: string }, outputKind: OutputKind) => void>();
    const onAddNodeKind = vi.fn<(kind: string) => void>();
    render(<FlowGraphPaletteSidebar rosterAgents={[]} onAddNodeKind={onAddNodeKind} onAddAgent={vi.fn()} flowClient={flowClient}
      subflowStep={{ title: 'Build', output_kind: 'Code' }} onAddSubFlow={onAddSubFlow} />);
    fireEvent.click(screen.getByTestId('palette-add-flow'));
    const picker = await screen.findByTestId('palette-flow-choice');
    expect(screen.getByTestId('palette-flow-picker').textContent).toContain('inside Build');
    const REASONS: ReadonlyArray<readonly [string, string | null]> = [
      ['flw_top', 'A step cannot run its own flow.'],
      ['flw_loop', "'Studio' runs 'Loopback', which runs 'Studio' again: a flow cannot contain itself."],
      ['flw_notes', "'Notes' cannot return Code, which this place needs."],
      ['flw_dev', null],
    ];
    for (const [id, reason] of REASONS) {
      const row = within(picker).getByTestId<HTMLButtonElement>(`palette-flow-choice-${id}`);
      expect(row.disabled).toBe(reason !== null);
      if (reason !== null) expect(row.textContent).toContain(reason);
    }
    expect(within(picker).queryByTestId('palette-flow-choice-flw_arch')).toBeNull();
    fireEvent.change(screen.getByTestId('palette-flow-choice-search'), { target: { value: 'de' } });
    expect(within(picker).getAllByRole('button').map((b) => b.dataset['testid'])).toEqual(['palette-flow-choice-flw_dev']);
    fireEvent.click(within(picker).getByTestId('palette-flow-choice-flw_dev'));
    expect(onAddSubFlow).toHaveBeenCalledWith({ id: 'flw_dev', name: 'Dev' }, 'Code');
    expect(onAddNodeKind).not.toHaveBeenCalled();
    expect(screen.queryByTestId('palette-flow-picker')).toBeNull();
    expectCalm();
  });

  const WIZARD_CASES = [
    { order: ['flw_dev', 'flw_notes'], kinds: ['Code', 'Any'], wire: ['workspace', 'workspace'] },
    { order: ['flw_notes', 'flw_dev'], kinds: ['Any', 'Code'], wire: ['text', 'prompt'] },
  ] as const;
  it.each(WIZARD_CASES)('New flow ▸ From flows makes one step per chosen flow, in order, wired by the default input ($order)', async ({ order, kinds, wire }) => {
    const configs = new Map<string, FlowConfigFile>([
      ['flw_dev', turnRoundFlowEngine.extractConfigFile(flow('flw_dev', 'Dev', 'Code'))],
      ['flw_notes', turnRoundFlowEngine.extractConfigFile(flow('flw_notes', 'Notes', 'Text'))],
    ]);
    const harnessClient: HarnessConfigApiClient = {
      listHarnesses: vi.fn(async () => []), refreshHarnesses: vi.fn(async () => []), seedDefaultAgents: vi.fn(async () => []), getAgentConfigFile: vi.fn(),
      runHarnessCommand: vi.fn(), listFlowGraphTemplates: vi.fn(async () => []),
      getFlowConfigFile: vi.fn(async (id: string) => {
        const config = configs.get(id);
        if (config === undefined) throw new Error('missing');
        return { flow_id: id, is_template: false, engine_class: config.engine_class, file_path: `${id}.json`, config, raw_json: '{}' };
      }),
    };
    const onCreateFromFlows = vi.fn<(graph: FlowGraph) => void>();
    const onClose = vi.fn<() => void>();
    render(<NewFlowModal isOpen templates={[]} harnessClient={harnessClient} onClose={onClose} onCreateBlankFlow={vi.fn()} onTemplateInstantiated={vi.fn()}
      flows={[summary('flw_dev', 'Dev'), summary('flw_notes', 'Notes'), summary('flw_arch', 'Archived', 9)]} onCreateFromFlows={onCreateFromFlows} />);
    fireEvent.change(screen.getByTestId('new-flow-name-input'), { target: { value: 'Studio' } });
    fireEvent.click(screen.getByTestId('new-flow-from-flows'));
    const list = screen.getByTestId('from-flows-choice');
    expect(within(list).queryByTestId('from-flows-choice-flw_arch')).toBeNull();
    for (const id of order) fireEvent.click(within(list).getByTestId(`from-flows-choice-${id}`));
    expect(order.map((id) => within(list).getByTestId(`from-flows-choice-${id}`).textContent?.slice(-1))).toEqual(['1', '2']);
    fireEvent.click(screen.getByTestId('from-flows-create'));
    await waitFor(() => { expect(onCreateFromFlows).toHaveBeenCalledTimes(1); });
    expect(onClose).toHaveBeenCalled();
    const graph = onCreateFromFlows.mock.calls[0]?.[0];
    if (graph === undefined) throw new Error('no flow made');
    expect(graph.name).toBe('Studio');
    const names = { flw_dev: 'Dev', flw_notes: 'Notes' };
    expect(graph.ui_meta?.turns.map((t) => t.title)).toEqual(order.map((id, at) => `${String(at + 1)} ${names[id]}`));
    const steps = graph.nodes.filter((n) => 'SubFlow' in n.kind);
    expect(steps.map((n) => ('SubFlow' in n.kind ? [n.kind.SubFlow.flow_id, n.kind.SubFlow.output_kind, n.kind.SubFlow.input_template ?? null] : []))).toEqual(order.map((id, at) => [id, kinds[at], null]));
    expect(steps.map((n) => n.ui_meta?.turn_id)).toEqual(['turn_1', 'turn_2']);
    const into = (target: string): string[] => graph.edges.filter((e) => e.target_node === target).map((e) => `${e.source_port}->${e.target_port}`);
    expect(into('flow-step-1')).toEqual(['out->workspace']);
    expect(into('flow-step-2')).toEqual([`${wire[0]}->${wire[1]}`]);
    expect(turnRoundFlowEngine.validateConfigFile(turnRoundFlowEngine.extractConfigFile(graph))).toEqual([]);
    expectCalm();
  });
});
