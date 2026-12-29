import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { BundledFlowImportResponse, FlowConfigFile, FlowConsumerRef, FlowGraph, FlowId, FlowSummary, FlowTreeBundle, ImportQuarantineReport } from '@prometheon/contracts';
import { createHarnessConfigApiClient, parseAndValidateFlowConfigJson, useAppSettingsStore, useNavigationStore } from '@prometheon/domain';
import type { HarnessConfigApiClient } from '@prometheon/domain';
import { FlowConfigModal } from './FlowConfigModal';
import { FlowImportModal } from './FlowImportModal';
import { FlowsOverviewPage } from './FlowsOverviewPage';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

/** A flow file whose one step runs each of `children`. */
const config = (id: string, name: string, children: readonly string[] = []): Record<string, unknown> => ({
  schema_version: 1, flow_id: id, name, description: '', is_template: false, engine_class: 'TurnRoundFlowEngine',
  start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } }, end_node: { node_id: 'end', label: 'End', position: { x: 900, y: 0 } },
  turns: [{ id: 'make', order_index: 1, title: 'Make', description: '' }], agents: [], connections: [], inputs: [], loops: [],
  subflow_nodes: children.map((flow_id, i) => ({ node_id: `step_${String(i)}`, label: flow_id, flow_id, output_kind: 'Any', turn_id: 'make', position: { x: 300, y: 0 } })),
});

function fileOf(id: string, name: string, children: readonly string[] = []): { readonly config: FlowConfigFile; readonly graph: FlowGraph } {
  const parsed = parseAndValidateFlowConfigJson(JSON.stringify(config(id, name, children)));
  if (!parsed.ok) throw new Error(parsed.errors.join('\n'));
  return parsed;
}
const graphOf = (id: string, name: string, children: readonly string[] = []): FlowGraph => fileOf(id, name, children).graph;

const summaryOf = (flow: FlowGraph): FlowSummary => ({ id: flow.id, name: flow.name, description: '', node_count: flow.nodes.length, edge_count: 0, updated_at_ms: 1 });
const ref = (flow_id: string, name: string): FlowConsumerRef => ({ flow_id, name, is_template: false, direct: true });
const noQuarantine: ImportQuarantineReport = { unreviewed_code_node_ids: [], requested_write_switch_node_ids: [], required_env_names: [] };

function harness(extra: Partial<HarnessConfigApiClient>): HarnessConfigApiClient {
  return { listHarnesses: vi.fn(async () => []), refreshHarnesses: vi.fn(async () => []), seedDefaultAgents: vi.fn(async () => []), getAgentConfigFile: vi.fn(), runHarnessCommand: vi.fn(), listFlowGraphTemplates: vi.fn(async () => []), ...extra };
}

function expectCalm(): void {
  const classes = Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
  expect(classes.filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);
}

describe('Flows directory: flows that run flows, exported and imported together (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 900 });
    useAppSettingsStore.setState({ settings: {} });
    localStorage.clear();
    useNavigationStore.setState({ archivedShownIn: [] });
  });
  afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

  const consumers = [ref('flw_parent', 'Parent')];
  const exported: FlowTreeBundle = { schema_version: 1, root_flow_id: 'flw_top', flows: [fileOf('flw_child', 'Child').config, fileOf('flw_top', 'Top', ['flw_child']).config], secret_warnings: [] };
  const imported = { flow: graphOf('flw_top', 'Top', ['flw_child']), flows: [{ flow_id: 'flw_child', name: 'Child', quarantine: noQuarantine }] };
  it.each([
    ['use counts', 'GET /api/flows/use-counts', '', [{ flow_id: 'flw_child', uses: [], used_by: consumers }], async (c: HarnessConfigApiClient) => c.getFlowUseCounts?.()],
    ['an archive', 'POST /api/flows/flw_child/archive', '{"archived":true}', { flow_id: 'flw_child', archived_at_utc_ms: 5, used_by: consumers }, async (c: HarnessConfigApiClient) => c.archiveFlow?.('flw_child', true)],
    ['a bundled export', 'GET /api/flows/flw_top/export?bundle=true', '', exported, async (c: HarnessConfigApiClient) => (await c.exportFlowTreeBundle?.('flw_top'))?.flows.map((f) => f.flow_id)],
    ['a bundled import', 'POST /api/flows/import', JSON.stringify(exported), imported, async (c: HarnessConfigApiClient) => (await c.importFlowTreeBundle?.(exported))?.flows],
  ] as const)('the harness client reads and writes %s', async (_case, request, body, answer, call) => {
    const sent: string[] = [];
    vi.stubGlobal('fetch', (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
      const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
      sent.push(`${init?.method ?? 'GET'} ${url.replace('http://daemon', '')}`, typeof init?.body === 'string' ? init.body : '');
      return Promise.resolve(new Response(JSON.stringify(answer), { status: 200 }));
    });
    const got = await call(createHarnessConfigApiClient('http://daemon'));
    expect(sent).toEqual([request, body]);
    expect(got).toEqual(answer === exported ? ['flw_child', 'flw_top'] : answer === imported ? imported.flows : answer);
  });

  it.each([
    ['one flow runs it', [ref('flw_parent', 'Parent')], 'Parent runs this flow, so it can’t be deleted. Take it out of that flow first', 'Parent still runs this flow and keeps working.'],
    ['two flows run it', [ref('flw_parent', 'Parent'), ref('flw_other', 'Other')], 'Parent and Other run this flow, so it can’t be deleted. Take it out of those flows first', 'Parent and Other still run this flow and keep working.'],
  ] as const)('badges each card from /api/flows/use-counts and, when %s, refuses the delete naming them and warns on archive', async (_case, usedBy, refusal, warning) => {
    const parent = graphOf('flw_parent', 'Parent', ['flw_child']);
    const child = graphOf('flw_child', 'Child');
    const archiveFlow = vi.fn(async (flowId: FlowId, archived: boolean) => ({ flow_id: flowId, archived_at_utc_ms: archived ? 5 : null, used_by: [...usedBy] }));
    const client = harness({
      getFlowUseCounts: vi.fn(async () => [{ flow_id: 'flw_parent', uses: [ref('flw_child', 'Child')], used_by: [] }, { flow_id: 'flw_child', uses: [], used_by: [...usedBy] }]),
      archiveFlow,
    });
    const onDeleteFlow = vi.fn();
    render(
      <FlowsOverviewPage
        savedFlows={[summaryOf(parent), summaryOf(child)]} createdFlows={[parent, child]} deletedFlowIds={new Set<FlowId>()} activeFlowGraph={parent} templates={[]}
        onOpenActiveGraph={vi.fn()} onCreateNewFlow={vi.fn()} onOpenCreatedFlow={vi.fn()} onOpenSavedFlow={vi.fn()} onDuplicateFlow={vi.fn()} onDeleteFlow={onDeleteFlow}
        onUseTemplate={vi.fn()} onDuplicateTemplate={vi.fn()} onDeleteTemplate={vi.fn()} harnessClient={client}
      />,
    );
    expect((await screen.findByTestId('created-flow-uses-flw_parent')).textContent).toBe('Uses 1 flow');
    expect(screen.getByTestId('created-flow-used-by-flw_child').textContent).toBe(`Used by ${String(usedBy.length)}`);
    expect(screen.queryByTestId('created-flow-used-by-flw_parent')).toBeNull();

    fireEvent.click(screen.getByTestId('created-flow-menu-flw_child'));
    fireEvent.click(screen.getByTestId('delete-created-flow-flw_child'));
    const refused = screen.getByTestId('flow-tree-notice');
    expect(refused.textContent).toContain('Can’t delete Child');
    expect(refused.textContent).toContain(refusal);
    expect(screen.queryByTestId('flow-confirm-modal')).toBeNull();
    expect(onDeleteFlow).not.toHaveBeenCalled();
    expectCalm();

    fireEvent.click(within(refused).getByTestId('flow-tree-notice-archive'));
    await waitFor(() => { expect(screen.getByTestId('flow-tree-notice').textContent).toContain('Child is archived'); });
    expect(archiveFlow).toHaveBeenCalledWith('flw_child', true);
    expect(screen.getByTestId('flow-tree-notice').textContent).toContain(warning);
    // Archived flows leave the list until Show archived is on.
    expect(screen.queryByTestId('created-flow-card-flw_child')).toBeNull();
    fireEvent.click(screen.getByTestId('flows-show-archived'));
    expect(screen.getByTestId('created-flow-archived-flw_child')).toBeTruthy();
  });

  it.each([
    ['runs another flow: the bundle of both', graphOf('flw_top', 'Top', ['flw_child']), false, 'flw_top.bundle.json', '"root_flow_id": "flw_top"', 'This flow and the 1 flow it runs, in one file'],
    ['runs another flow the daemon cannot bundle: its own file, said so', graphOf('flw_top', 'Top', ['flw_child']), true, 'flw_top.json', '"flow_id": "flw_top"', 'This flow only: the flows it runs could not be read (not saved)'],
    ['runs none: its own file', graphOf('flw_top', 'Top'), false, 'flw_top.json', '"flow_id": "flw_top"', null],
  ] as const)('FlowConfigModal exports a flow that %s', async (_case, graph, fails, fileName, content, note) => {
    const flows = [fileOf('flw_child', 'Child').config, fileOf('flw_top', 'Top', ['flw_child']).config];
    const bundle: FlowTreeBundle = { schema_version: 1, root_flow_id: 'flw_top', flows, secret_warnings: [] };
    const exportFlowTreeBundle = vi.fn(async () => (fails ? Promise.reject(new Error('not saved')) : bundle));
    const downloads: string[] = [];
    Object.defineProperty(URL, 'createObjectURL', { configurable: true, writable: true, value: vi.fn(() => 'blob:flow') });
    vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) { downloads.push(this.download); });
    render(<FlowConfigModal isOpen graph={graph} onClose={vi.fn()} harnessClient={harness({ exportFlowTreeBundle })} />);
    await waitFor(() => { expect(screen.getByTestId('flow-config-json-content').textContent).toContain(content); });
    expect(screen.queryByTestId('flow-config-bundle-note')?.textContent ?? null).toBe(note);
    fireEvent.click(screen.getByTestId('flow-config-export-json'));
    expect(downloads).toEqual([fileName]);
    expect(exportFlowTreeBundle).toHaveBeenCalledTimes(note === null ? 0 : 1);
  });

  it.each([
    ['a taken name and quarantined items: one checklist for both flows and the rename', true],
    ['nothing to review: the root opens at once', false],
  ] as const)('FlowImportModal imports a bundle with %s', async (_case, review) => {
    const rawJson = JSON.stringify({ schema_version: 1, root_flow_id: 'flw_top', flows: [config('flw_child', 'Child'), config('flw_top', 'Top', ['flw_child'])] });
    const result: BundledFlowImportResponse = {
      flow: graphOf('flw_top', 'Top', ['flw_child_2']),
      flows: [
        { flow_id: 'flw_child_2', name: 'Child 2', quarantine: review ? { ...noQuarantine, unreviewed_code_node_ids: ['lint'], required_env_names: ['GH_HOST'] } : noQuarantine, ...(review ? { remap: { from_flow_id: 'flw_child', to_flow_id: 'flw_child_2', from_name: 'Child', to_name: 'Child 2' } } : {}) },
        { flow_id: 'flw_top', name: 'Top', quarantine: review ? { ...noQuarantine, requested_write_switch_node_ids: ['notes'], required_env_names: ['GH_HOST'] } : noQuarantine },
      ],
    };
    const onImportFlowBundle = vi.fn(async (_bundle: FlowTreeBundle) => result);
    const onOpenFlowInEditor = vi.fn();
    render(<FlowImportModal isOpen onClose={vi.fn()} onImportFlowBundle={onImportFlowBundle} onOpenFlowInEditor={onOpenFlowInEditor} />);
    fireEvent.change(screen.getByTestId('flow-import-json-textarea'), { target: { value: rawJson } });
    expect(screen.queryByTestId('flow-import-as-template')).toBeNull();
    fireEvent.click(screen.getByTestId('flow-import-submit'));
    await waitFor(() => { expect(onImportFlowBundle).toHaveBeenCalledTimes(1); });
    expect(onImportFlowBundle.mock.calls[0]?.[0].flows.map((flow) => flow.flow_id)).toEqual(['flw_child', 'flw_top']);
    if (!review) {
      await waitFor(() => { expect(onOpenFlowInEditor).toHaveBeenCalledWith(result.flow, expect.objectContaining({ flow_id: 'flw_top' }), false); });
      expect(screen.queryByTestId('flow-import-bundle-review')).toBeNull();
      return;
    }
    const checklist = await screen.findByTestId('flow-import-bundle-review');
    expect(within(checklist).getByTestId('bundle-renamed-flw_child').textContent).toBe('Child → Child 2');
    expect(within(checklist).getByTestId('bundle-quarantine-item-flw_child_2/lint').textContent).toContain('Child 2');
    expect(within(checklist).getByTestId('bundle-quarantine-item-flw_top/notes').textContent).toContain('Top');
    expect(within(checklist).getAllByTestId('quarantine-env-name-GH_HOST')).toHaveLength(1);
    expectCalm();
    fireEvent.click(screen.getByTestId('quarantine-review-in-flow'));
    expect(onOpenFlowInEditor).toHaveBeenCalledWith(result.flow, expect.objectContaining({ flow_id: 'flw_top' }), false);
  });
});
