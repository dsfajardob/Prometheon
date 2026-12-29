import type { ComponentType, ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createPluginRegistry } from '@prometheon/contracts';
import type { FlowGraph, FlowNode, InspectorPanelProps, InspectorPlugin, InvocationRecord, ToolCallRecord } from '@prometheon/contracts';
import {
  createStarterAgents,
  findBuiltInFlowGraphTemplate,
  useAgentRosterStore,
  useFlowGraphStore,
  useRunTelemetryStore,
} from '@prometheon/domain';
import { STARTER_NODE_PLUGINS } from '@prometheon/nodes';
import {
  LazyInspectorHost,
  preloadInspectorPlugin,
  preloadInspectorsForNode,
  preloadInspectorsForNodes,
} from './LazyInspectorHost';
import { createDefaultPluginRegistry } from './registry';

function findNodeOrThrow(nodes: readonly FlowNode[], id: string): FlowNode {
  const found = nodes.find((node) => node.id === id);
  if (found === undefined) {
    throw new Error(`Expected node "${id}" in Software Factory flow graph.`);
  }
  return found;
}

const LEGACY_BACKEND_PROMPT =
  "Implement the current round's independent backend cards in an isolated git worktree.";

/**
 * The shipped team flow with what the replacement drawer reads and the flow itself no longer
 * has: a prompt override, consult names and an output glob on `agent-backend-dev`, and a JSON `until_data`
 * predicate on `dev-loop` that QA's answer feeds.
 */
function withOverrideConsultsAndUntilData(graph: FlowGraph): FlowGraph {
  const nodes = graph.nodes.map((n): FlowNode => {
    if (n.id === 'agent-backend-dev' && 'Agent' in n.kind) {
      return {
        ...n,
        kind: {
          Agent: {
            ...n.kind.Agent,
            overrides: { main_prompt: LEGACY_BACKEND_PROMPT },
            output_globs: ['crates/**/*'],
          },
        },
        ui_meta: { ...n.ui_meta, consult_agent_names: ['Architect', 'PM'] },
      };
    }
    if (n.id === 'dev-loop' && 'LoopController' in n.kind) {
      const { policy } = n.kind.LoopController;
      return {
        ...n,
        kind: {
          LoopController: {
            ...n.kind.LoopController,
            policy: {
              ...policy,
              until_data: [{ JsonPointerTruthy: { port: 'feedback', pointer: '/tests_passed' } }],
            },
          },
        },
      };
    }
    return n;
  });
  return { ...graph, nodes };
}

function loadLegacyTraits(): void {
  const store = useFlowGraphStore.getState();
  store.loadFlow(withOverrideConsultsAndUntilData(store.toFlowGraph()));
}

beforeEach(() => {
  useRunTelemetryStore.getState().reset();
  useFlowGraphStore
    .getState()
    .loadFlow(findBuiltInFlowGraphTemplate('tpl_software_factory'));
  useAgentRosterStore.setState({
    agents: [...createStarterAgents(1_700_000_000_000)],
    errorMessage: null,
    fieldErrors: {},
  });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('@prometheon/canvas LazyInspectorHost node replacement integration (1440x900 baseline)', () => {
  it('replaces agent-backend-dev with Frontend Dev via Replace mode tab while preserving ID, position, turn, loop membership, and edges', () => {
    loadLegacyTraits();
    const registry = createDefaultPluginRegistry();
    const initialGraph = useFlowGraphStore.getState().toFlowGraph();
    const backendNode = findNodeOrThrow(initialGraph.nodes, 'agent-backend-dev');
    const initialPosition = { ...backendNode.position };
    const initialIncomingIds = initialGraph.edges
      .filter((edge) => edge.target_node === 'agent-backend-dev')
      .map((edge) => edge.id)
      .sort();
    const initialOutgoingIds = initialGraph.edges
      .filter((edge) => edge.source_node === 'agent-backend-dev')
      .map((edge) => edge.id)
      .sort();

    const onClose = vi.fn<() => void>();
    const onUpdateNode = vi.fn<(updated: FlowNode) => void>();
    const onDeleteNode = vi.fn<(nodeId: string) => void>();

    const { rerender } = render(
      <LazyInspectorHost
        node={backendNode}
        registry={registry}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={onClose}
        onUpdateNode={onUpdateNode}
        onDeleteNode={onDeleteNode}
      />,
    );

    const replaceTab = screen.getByTestId('inspector-host-tab-replace');
    expect(replaceTab.textContent).toContain('Replace');
    expect(screen.getByTestId('inspector-delete-node')).toBeTruthy();

    fireEvent.click(replaceTab);
    expect(screen.getByTestId('node-replace-drawer')).toBeTruthy();

    const summary = screen.getByTestId('replace-current-summary');
    expect(summary.textContent).toContain('Backend Dev');
    expect(summary.textContent).toContain('3 Implementation');

    // Compatible agents include Frontend Dev and Systems Dev with lost-config warnings
    const frontendCard = screen.getByTestId(
      'replace-candidate-agent:agt_starter_frontend',
    );
    expect(frontendCard.textContent).toContain('Frontend Dev');
    expect(frontendCard.textContent).toContain('Code');
    expect(
      screen.getByTestId('replace-candidate-agent:agt_starter_systems')
        .textContent,
    ).toContain('Systems Dev');

    const lostConfig = screen.getByTestId(
      'replace-lost-config-agent:agt_starter_frontend',
    );
    expect(lostConfig.textContent).not.toContain('prompt template');
    expect(lostConfig.textContent).toContain('crates/**/*');

    // Expand incompatible candidates and verify Input nodes are disabled with explanations
    fireEvent.click(screen.getByTestId('replace-incompatible-toggle'));
    const disabledTextInput = screen.getByTestId('replace-disabled-input:Text');
    expect(disabledTextInput.hasAttribute('disabled')).toBe(true);
    expect(disabledTextInput.getAttribute('aria-disabled')).toBe('true');
    expect(
      screen.getByTestId('replace-incompatible-input:Text').textContent,
    ).toContain('has no input ports');

    // Apply replacement to Frontend Dev
    fireEvent.click(
      screen.getByTestId('replace-apply-agent:agt_starter_frontend'),
    );

    const updatedState = useFlowGraphStore.getState();
    expect(updatedState.validationErrors).toEqual([]);
    const replacedNode = findNodeOrThrow(
      updatedState.nodes,
      'agent-backend-dev',
    );
    expect(replacedNode.id).toBe('agent-backend-dev');
    expect(replacedNode.label).toBe('Frontend Dev');
    expect(replacedNode.position).toEqual(initialPosition);
    expect(replacedNode.ui_meta?.turn_id).toBe('turn_3_impl');
    expect(replacedNode.ui_meta?.parent_loop_id).toBe('dev-loop');
    expect(replacedNode.ui_meta?.consult_agent_names).toEqual([
      'Architect',
      'PM',
    ]);
    expect(
      'Agent' in replacedNode.kind && replacedNode.kind.Agent.agent_id,
    ).toBe('agt_starter_frontend');
    expect(
      'Agent' in replacedNode.kind &&
        replacedNode.kind.Agent.overrides?.main_prompt,
    ).toBe(LEGACY_BACKEND_PROMPT);

    const updatedIncomingIds = updatedState.edges
      .filter((edge) => edge.target_node === 'agent-backend-dev')
      .map((edge) => edge.id)
      .sort();
    const updatedOutgoingIds = updatedState.edges
      .filter((edge) => edge.source_node === 'agent-backend-dev')
      .map((edge) => edge.id)
      .sort();
    expect(updatedIncomingIds).toEqual(initialIncomingIds);
    expect(updatedOutgoingIds).toEqual(initialOutgoingIds);

    rerender(
      <LazyInspectorHost
        node={replacedNode}
        registry={registry}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={onClose}
        onUpdateNode={onUpdateNode}
        onDeleteNode={onDeleteNode}
      />,
    );
    expect(
      screen.getByTestId('replace-confirmation-banner').textContent,
    ).toContain('Frontend Dev');
  });

  it('shows disabled incompatible Text/Asset agents with until_data explanations when inspecting agent-qa', () => {
    loadLegacyTraits();
    const registry = createDefaultPluginRegistry();
    const qaNode = findNodeOrThrow(
      useFlowGraphStore.getState().nodes,
      'agent-qa',
    );

    render(
      <LazyInspectorHost
        node={qaNode}
        registry={registry}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={vi.fn()}
        onUpdateNode={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByTestId('inspector-host-tab-replace'));
    fireEvent.click(screen.getByTestId('replace-incompatible-toggle'));

    const writerBtn = screen.getByTestId(
      'replace-disabled-agent:agt_starter_writer',
    );
    expect(writerBtn.hasAttribute('disabled')).toBe(true);
    expect(writerBtn.getAttribute('aria-disabled')).toBe('true');
    expect(
      screen.getByTestId('replace-incompatible-agent:agt_starter_writer')
        .textContent,
    ).toContain('until_data');

    const artistBtn = screen.getByTestId(
      'replace-disabled-agent:agt_starter_artist',
    );
    expect(artistBtn.hasAttribute('disabled')).toBe(true);
    expect(
      screen.getByTestId('replace-incompatible-agent:agt_starter_artist')
        .textContent,
    ).toContain('until_data');
  });

  it('shows Text Input and Image Input as disabled incompatible candidates explaining Workspace port mismatch for input-workspace', () => {
    const registry = createDefaultPluginRegistry();
    const wsNode = findNodeOrThrow(
      useFlowGraphStore.getState().nodes,
      'input-workspace',
    );

    render(
      <LazyInspectorHost
        node={wsNode}
        registry={registry}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={vi.fn()}
        onUpdateNode={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByTestId('inspector-host-tab-replace'));
    fireEvent.click(screen.getByTestId('replace-incompatible-toggle'));

    const textInputBtn = screen.getByTestId('replace-disabled-input:Text');
    expect(textInputBtn.hasAttribute('disabled')).toBe(true);
    expect(textInputBtn.getAttribute('aria-disabled')).toBe('true');
    expect(
      screen.getByTestId('replace-incompatible-input:Text').textContent,
    ).toContain('Workspace');

    const imageInputBtn = screen.getByTestId('replace-disabled-input:Image');
    expect(imageInputBtn.hasAttribute('disabled')).toBe(true);
    expect(imageInputBtn.getAttribute('aria-disabled')).toBe('true');
    expect(
      screen.getByTestId('replace-incompatible-input:Image').textContent,
    ).toContain('Workspace');
  });

  it('hides Replace tab and Delete button for Start and End boundary anchors', () => {
    const registry = createDefaultPluginRegistry();
    const nodes = useFlowGraphStore.getState().nodes;
    const startNode = findNodeOrThrow(nodes, 'node-start');
    const endNode = findNodeOrThrow(nodes, 'node-end');

    const { rerender } = render(
      <LazyInspectorHost
        node={startNode}
        registry={registry}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={vi.fn()}
        onUpdateNode={vi.fn()}
        onDeleteNode={vi.fn()}
      />,
    );

    expect(screen.queryByTestId('inspector-host-tab-replace')).toBeNull();
    expect(screen.queryByTestId('inspector-delete-node')).toBeNull();

    rerender(
      <LazyInspectorHost
        node={endNode}
        registry={registry}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={vi.fn()}
        onUpdateNode={vi.fn()}
        onDeleteNode={vi.fn()}
      />,
    );

    expect(screen.queryByTestId('inspector-host-tab-replace')).toBeNull();
    expect(screen.queryByTestId('inspector-delete-node')).toBeNull();
  });

  it('hands the inspector the node\'s invocation id and loaders from the injected client', async () => {
    const backendNode = findNodeOrThrow(useFlowGraphStore.getState().toFlowGraph().nodes, 'agent-backend-dev');
    useRunTelemetryStore.setState({
      nodesById: {
        'agent-backend-dev': {
          nodeId: 'agent-backend-dev',
          status: 'Failed',
          iteration: 1,
          tokenUsage: { input_tokens: 0, output_tokens: 0 },
          quotaStatus: 'Healthy',
          breakReason: null,
          outputs: {},
          logAsset: null,
          error: null,
          invocationId: 'inv_42',
        },
      },
    });
    const listToolCalls = vi.fn((): Promise<readonly ToolCallRecord[]> => Promise.resolve([]));
    const record: InvocationRecord = {
      id: 'inv_42', run_id: 'run_1', node_id: 'agent-backend-dev', agent_id: 'a', iteration: 1, is_demo: false,
      succeeded: false, started_at_utc_ms: 1, duration_ms: 1, input_tokens: 0, output_tokens: 0, incomplete_metrics: false,
      stuck: { reason: 'silence' },
      moved: { meant_harness_id: 'H', meant_model: 'm1', harness_id: 'H2', model: 'm2', reason: 'stuck' },
    };
    const getInvocation = vi.fn((): Promise<InvocationRecord> => Promise.resolve(record));
    render(
      <LazyInspectorHost
        node={backendNode}
        registry={createDefaultPluginRegistry()}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={vi.fn<() => void>()}
        onUpdateNode={vi.fn<(updated: FlowNode) => void>()}
        invocationsClient={{ getInvocation, listToolCalls, blobUrl: (hash): string => `/api/assets/${hash}` }}
      />,
    );
    // The drawer reads the node's invocation: why it was stopped and where it moved.
    expect(await screen.findByTestId('inspector-stuck-details')).toBeTruthy();
    expect(screen.getByTestId('inspector-invocation-move').textContent).toBe('Moved from m1 to m2');
    expect(getInvocation).toHaveBeenCalledWith('inv_42');
    // The ended node's record is read once for both the drawer and its badge.
    expect(getInvocation).toHaveBeenCalledTimes(1);
    fireEvent.click(await screen.findByTestId('inspector-tab-details'));
    await waitFor(() => {
      expect(listToolCalls).toHaveBeenCalledWith('inv_42');
    });
  });
});

describe('LazyInspectorHost below 1280px (ACCESS-03)', () => {
  it('holds the focus in the whole host, mode tabs included, and the drawers inside never trap', () => {
    window.innerWidth = 1100;
    const node = findNodeOrThrow(useFlowGraphStore.getState().nodes, 'agent-qa');
    render(<LazyInspectorHost node={node} registry={createDefaultPluginRegistry()} apiBaseUrl="http://127.0.0.1:4310" onClose={vi.fn()} onUpdateNode={vi.fn()} />);
    const host = screen.getByTestId('lazy-inspector-host');
    expect(document.activeElement).toBe(host);
    fireEvent.click(screen.getByTestId('inspector-host-tab-config'));
    expect(screen.getByTestId('node-config-drawer').hasAttribute('tabindex')).toBe(false);
    const controls = Array.from(host.querySelectorAll<HTMLElement>('button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled])'));
    const first = controls[0];
    const last = controls[controls.length - 1];
    if (first === undefined || last === undefined) throw new Error('no controls in the host');
    expect(first).toBe(screen.getByTestId('inspector-host-tab-inspect'));
    last.focus();
    fireEvent.keyDown(last, { key: 'Tab' });
    expect(document.activeElement).toBe(first);
    fireEvent.keyDown(first, { key: 'Tab', shiftKey: true });
    expect(document.activeElement).toBe(last);
  });
});

describe('LazyInspectorHost Suspense transition and chunk preload (PERF-006)', () => {
  it('preloads inspector plugin chunks once via preloadInspectorsForNode and shares the promise with React.lazy', async () => {
    const backendNode = findNodeOrThrow(useFlowGraphStore.getState().nodes, 'agent-backend-dev');
    function WarmInspector(): ReactElement {
      return <div data-testid="warm-inspector-body">Warm Inspector</div>;
    }
    const loadComponent = vi.fn(
      (): Promise<{ readonly default: ComponentType<InspectorPanelProps> }> =>
        Promise.resolve({ default: WarmInspector }),
    );
    const plugin: InspectorPlugin = {
      id: 'insp_warm_test',
      label: 'Warm Inspector',
      supports: () => true,
      loadComponent,
    };
    const registry = createPluginRegistry(STARTER_NODE_PLUGINS, [plugin]);

    preloadInspectorsForNode(registry, backendNode);
    preloadInspectorPlugin(plugin);
    expect(loadComponent).toHaveBeenCalledTimes(1);

    render(
      <LazyInspectorHost
        node={backendNode}
        registry={registry}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={vi.fn()}
        onUpdateNode={vi.fn()}
      />,
    );
    expect(await screen.findByTestId('warm-inspector-body')).toBeTruthy();
    expect(loadComponent).toHaveBeenCalledTimes(1);
  });

  it('keeps the previous inspector visible during a pending plugin switch without flashing Suspense fallback, and preloads on hover/focus', async () => {
    const backendNode = findNodeOrThrow(useFlowGraphStore.getState().nodes, 'agent-backend-dev');
    function FirstInspector(): ReactElement {
      return <div data-testid="first-inspector-body">First</div>;
    }
    function SecondInspector(): ReactElement {
      return <div data-testid="second-inspector-body">Second</div>;
    }
    let resolveSecond: ((mod: { readonly default: ComponentType<InspectorPanelProps> }) => void) | null = null;
    const secondPromise = new Promise<{ readonly default: ComponentType<InspectorPanelProps> }>((resolve) => {
      resolveSecond = resolve;
    });
    const loadFirst = vi.fn(() => Promise.resolve({ default: FirstInspector }));
    const loadSecond = vi.fn(() => secondPromise);
    const registry = createPluginRegistry(STARTER_NODE_PLUGINS, [
      { id: 'insp_first', label: 'First', supports: () => true, loadComponent: loadFirst },
      { id: 'insp_second', label: 'Second', supports: () => true, loadComponent: loadSecond },
    ]);

    render(
      <LazyInspectorHost
        node={backendNode}
        registry={registry}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={vi.fn()}
        onUpdateNode={vi.fn()}
      />,
    );
    expect(await screen.findByTestId('first-inspector-body')).toBeTruthy();
    expect(loadSecond).not.toHaveBeenCalled();

    const select = screen.getByTestId('inspector-plugin-select');
    fireEvent.pointerEnter(select);
    expect(loadSecond).toHaveBeenCalledTimes(1);

    fireEvent.change(select, { target: { value: 'insp_second' } });
    // Previous inspector remains mounted during the transition instead of committing Suspense fallback.
    expect(screen.getByTestId('first-inspector-body')).toBeTruthy();
    expect(screen.queryByTestId('inspector-loading-fallback')).toBeNull();

    await act(async () => {
      resolveSecond?.({ default: SecondInspector });
      await secondPromise;
    });
    expect(await screen.findByTestId('second-inspector-body')).toBeTruthy();
    expect(loadSecond).toHaveBeenCalledTimes(1);
  });

  it('renders synchronously on first mount with zero fallback when inspector preload already resolved (OI-01)', async () => {
    const backendNode = findNodeOrThrow(useFlowGraphStore.getState().nodes, 'agent-backend-dev');
    function SyncReadyInspector(): ReactElement {
      return <div data-testid="sync-ready-inspector-body">Ready Immediately</div>;
    }
    const loadComponent = vi.fn(
      (): Promise<{ readonly default: ComponentType<InspectorPanelProps> }> =>
        Promise.resolve({ default: SyncReadyInspector }),
    );
    const plugin: InspectorPlugin = {
      id: 'insp_sync_ready_oi01',
      label: 'Sync Ready Inspector',
      supports: () => true,
      loadComponent,
    };
    const registry = createPluginRegistry(STARTER_NODE_PLUGINS, [plugin]);

    preloadInspectorsForNode(registry, backendNode);
    await Promise.resolve();
    await Promise.resolve();

    render(
      <LazyInspectorHost
        node={backendNode}
        registry={registry}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={vi.fn()}
        onUpdateNode={vi.fn()}
      />,
    );
    expect(screen.getByTestId('sync-ready-inspector-body')).toBeTruthy();
    expect(screen.queryByTestId('inspector-loading-fallback')).toBeNull();
    expect(loadComponent).toHaveBeenCalledTimes(1);
  });

  it('defers uncached first-mount inspector load without blocking host controls or close, and reveals immediately on resolve (OI-01)', async () => {
    const backendNode = findNodeOrThrow(useFlowGraphStore.getState().nodes, 'agent-backend-dev');
    function DeferredInspector(): ReactElement {
      return <div data-testid="deferred-first-mount-body">Deferred Ready</div>;
    }
    let resolveChunk: ((mod: { readonly default: ComponentType<InspectorPanelProps> }) => void) | null = null;
    const chunkPromise = new Promise<{ readonly default: ComponentType<InspectorPanelProps> }>((resolve) => {
      resolveChunk = resolve;
    });
    const loadComponent = vi.fn(() => chunkPromise);
    const registry = createPluginRegistry(STARTER_NODE_PLUGINS, [
      { id: 'insp_deferred_oi01', label: 'Deferred', supports: () => true, loadComponent },
    ]);
    const onClose = vi.fn<() => void>();

    render(
      <LazyInspectorHost
        node={backendNode}
        registry={registry}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={onClose}
        onUpdateNode={vi.fn()}
      />,
    );

    // Host chrome, mode tabs, and lightweight DrawerShell placeholder mount immediately on click.
    expect(screen.getByTestId('lazy-inspector-host')).toBeTruthy();
    expect(screen.getByTestId('inspector-host-tab-inspect')).toBeTruthy();
    expect(screen.getByTestId('inspector-loading-fallback')).toBeTruthy();
    expect(screen.queryByTestId('deferred-first-mount-body')).toBeNull();
    expect(loadComponent).toHaveBeenCalledTimes(1);

    await act(async () => {
      resolveChunk?.({ default: DeferredInspector });
      await chunkPromise;
    });

    expect(await screen.findByTestId('deferred-first-mount-body')).toBeTruthy();
    expect(screen.queryByTestId('inspector-loading-fallback')).toBeNull();
    expect(loadComponent).toHaveBeenCalledTimes(1);
  });

  it('deduplicates matching inspector plugins in preloadInspectorsForNodes and ignores Start/End anchors (OI-01)', () => {
    const nodes = useFlowGraphStore.getState().nodes;
    const startAndEnd = nodes.filter((node) => 'Start' in node.kind || 'End' in node.kind);
    const loadAgent = vi.fn(
      (): Promise<{ readonly default: ComponentType<InspectorPanelProps> }> =>
        Promise.resolve({ default: () => <div /> }),
    );
    const loadUnused = vi.fn(
      (): Promise<{ readonly default: ComponentType<InspectorPanelProps> }> =>
        Promise.resolve({ default: () => <div /> }),
    );
    const registry = createPluginRegistry(STARTER_NODE_PLUGINS, [
      { id: 'insp_code_only', label: 'Code', supports: (n) => 'Code' in n.kind, loadComponent: loadUnused },
      { id: 'insp_all_nodes', label: 'All', supports: () => true, loadComponent: loadAgent },
    ]);

    preloadInspectorsForNodes(registry, startAndEnd);
    expect(loadAgent).not.toHaveBeenCalled();
    expect(loadUnused).not.toHaveBeenCalled();

    preloadInspectorsForNodes(registry, nodes);
    expect(loadAgent).toHaveBeenCalledTimes(1);
    expect(loadUnused).not.toHaveBeenCalled();
  });
});
