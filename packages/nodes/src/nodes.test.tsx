import type { ComponentType, ReactElement } from 'react';
import {
  CANONICAL_PORTS,
  createDefaultPortsForKind,
  createPluginRegistry,
} from '@prometheon/contracts';
import type {
  AgentProfile,
  FlowGateRole,
  HarnessOverview,
  FlowNode,
  FlowTurnDef,
  NodeConfigEditorProps,
  NodeRuntimeState,
  OutputContract,
} from '@prometheon/contracts';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { ReactFlowProvider, useStoreApi } from '@xyflow/react';
import { useLayoutEffect, useState } from 'react';
import { GitFork } from 'lucide-react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  FlowStepsProvider,
  LoopPackageContainer,
  NodeCardShell,
  NodeHarnessesProvider,
  STARTER_NODE_PLUGINS,
  TurnGroupContainer,
  agentNodePlugin,
  codeNodePlugin,
  endNodePlugin,
  extractQuotaUiProps,
  formatBreakReason,
  inputNodePlugin,
  loopControllerNodePlugin,
  resolveZoomDetailTier,
  routerNodePlugin,
  startNodePlugin,
} from './index';
import type { TurnGroupTone, ZoomDetailTier } from './index';

afterEach(() => {
  cleanup();
});

function makeRosterAgent(
  id: string,
  name: string,
  role: string,
  outputContract: OutputContract,
): AgentProfile {
  return {
    id, project_id: null, name, role, avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness', provider: 'ClaudeCode', model: 'claude-sonnet-4-6', effort: null,
      system_prompt: '', main_prompt: '{{prompt}}',
      tools: { read: true, edit: true, shell: true, web: false, library_item_ids: [] },
    },
    output_contract: outputContract,
    budgets: { timeout_secs: 300, max_turns: null, max_consults: null },
    created_at_utc_ms: 0, updated_at_utc_ms: 0,
  };
}

/** Sets the React Flow viewport's zoom, so a card reads its zoom tier as on the canvas. */
function ZoomAt(props: { readonly zoom: number }): null {
  const store = useStoreApi();
  useLayoutEffect(() => { store.setState({ transform: [0, 0, props.zoom] }); }, [store, props.zoom]);
  return null;
}

function renderInReactFlow(element: ReactElement): ReturnType<typeof render> {
  return render(<ReactFlowProvider>{element}</ReactFlowProvider>);
}

describe('@prometheon/nodes plugins (1440x900 desktop baseline)', () => {
  it('runs against the 1440x900 desktop viewport baseline and builds PluginRegistry', () => {
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);

    const registry = createPluginRegistry(STARTER_NODE_PLUGINS, []);
    expect(registry.nodes.Input.kind).toBe('Input');
    expect(registry.nodes.Input.displayName).toBe('Input');
    expect(registry.nodes.Agent.kind).toBe('Agent');
    expect(registry.nodes.Agent.displayName).toBe('Agent');
    expect(registry.nodes.LoopController.kind).toBe('LoopController');
    expect(registry.nodes.LoopController.displayName).toBe('Loop');
  });

  it('extracts QuotaStatus UI props and formats all BreakReason variants exhaustively', () => {
    expect(extractQuotaUiProps('Healthy')).toEqual({ kind: 'Healthy' });
    expect(
      extractQuotaUiProps({ Warning: { message: '85% session budget used' } }),
    ).toEqual({
      kind: 'Warning',
      detail: '85% session budget used',
    });
    expect(
      extractQuotaUiProps({
        Exhausted: {
          provider: 'claude',
          reset_unix_ms: 1735689600000,
        },
      }),
    ).toEqual({
      kind: 'Exhausted',
      detail: 'claude (reset 2025-01-01T00:00:00.000Z)',
    });

    expect(formatBreakReason('MaxIterationsReached')).toBe(
      'Max iterations reached',
    );
    expect(formatBreakReason('TimeoutReached')).toBe('Timeout reached');
    expect(formatBreakReason('LoopTokenBudgetReached')).toBe(
      'Loop token budget reached',
    );
    expect(formatBreakReason('RunTokenBudgetReached')).toBe(
      'Run token budget reached',
    );
    expect(
      formatBreakReason({ DataConditionMet: { predicate_index: 0 } }),
    ).toBe('Data condition #1 met');
    expect(
      formatBreakReason({
        QuotaTriggered: {
          status: {
            Exhausted: {
              provider: 'codex',
              reset_unix_ms: null,
            },
          },
        },
      }),
    ).toBe('Quota triggered (Exhausted: codex)');
  });

  it('creates and renders InputNode card with handles across value modes', () => {
    const defaultNode = inputNodePlugin.createDefaultNode('in_1', {
      x: 40,
      y: 80,
    });
    const ports = inputNodePlugin.getPorts(defaultNode);

    expect(ports.inputs).toHaveLength(0);
    expect(ports.outputs).toHaveLength(1);
    expect(ports.outputs[0]?.id).toBe('out');
    expect(ports.outputs[0]?.data_type).toBe('Text');

    const InputCard = inputNodePlugin.CardComponent;
    const { container } = renderInReactFlow(
      <InputCard node={defaultNode} selected={false} runtime={undefined} />,
    );

    expect(screen.getByTestId('input-value-mode-in_1').textContent).toBe('Text');
    expect(screen.getByTestId('input-preview-in_1').textContent).toContain(
      'Describe your task...',
    );
    expect(container.querySelector('[data-handleid="out"]')).not.toBeNull();

    cleanup();

    const workspaceNode: FlowNode = {
      ...defaultNode,
      id: 'in_ws',
      label: 'Repo Input',
      kind: {
        Input: {
          value: {
            Workspace: {
              repo_root: '/Users/dev/prometheon',
              commit_sha: 'abcdef1234567890',
              hidden_ref: 'refs/flows/run_1/in_ws/iter_0',
              diff_asset: null,
            },
          },
        },
      },
      outputs: [
        {
          id: 'out',
          label: 'Output',
          data_type: 'Workspace',
          required: false,
          is_loop_feedback: false,
        },
      ],
    };

    renderInReactFlow(
      <InputCard node={workspaceNode} selected runtime={undefined} />,
    );

    expect(screen.getByTestId('input-value-mode-in_ws').textContent).toBe(
      'Workspace',
    );
    expect(screen.getByTestId('input-preview-in_ws').textContent).toContain(
      '/Users/dev/prometheon',
    );
    expect(screen.getByTestId('input-preview-meta-in_ws').textContent).toContain(
      'refs/flows/run_1/in_ws/iter_0',
    );

    cleanup();

    const assetNode: FlowNode = {
      ...defaultNode,
      id: 'in_asset',
      label: 'Model Input',
      kind: {
        Input: {
          value: {
            Asset: {
              hash: 'a1b2c3d4e5f67890fedcba',
              kind: 'Model3d',
              mime: 'model/gltf-binary',
              size_bytes: 4096,
              filename: 'robot.glb',
              producer_node: 'in_asset',
            },
          },
        },
      },
      outputs: [
        {
          id: 'out',
          label: 'Output',
          data_type: 'Asset',
          required: false,
          is_loop_feedback: false,
        },
      ],
    };

    renderInReactFlow(
      <InputCard node={assetNode} selected={false} runtime={undefined} />,
    );

    expect(screen.getByTestId('input-value-mode-in_asset').textContent).toBe(
      'Asset',
    );
    expect(screen.getByTestId('input-preview-in_asset').textContent).toContain(
      'robot.glb',
    );
    expect(
      screen.getByTestId('input-preview-meta-in_asset').textContent,
    ).toContain('a1b2c3d4e5f6');
  });

  it('switches InputNode to Workspace in ConfigEditor and syncs output port data_type', () => {
    const node = inputNodePlugin.createDefaultNode('in_edit', { x: 0, y: 0 });
    const onChange = vi.fn<(updated: FlowNode) => void>();
    const ConfigEditor = inputNodePlugin.ConfigEditorComponent;

    expect(ConfigEditor).toBeDefined();
    if (ConfigEditor === undefined) {
      return;
    }

    render(<ConfigEditor node={node} onChange={onChange} />);

    fireEvent.click(screen.getByTestId('input-media-kind-Workspace'));

    expect(onChange).toHaveBeenCalledTimes(1);
    const updated = onChange.mock.calls[0]?.[0];
    expect(updated).toBeDefined();
    if (updated === undefined) {
      return;
    }

    expect('Input' in updated.kind).toBe(true);
    if ('Input' in updated.kind) {
      const value = updated.kind.Input.value;
      expect(value !== 'Skip' && 'Workspace' in value).toBe(true);
    }
    expect(updated.outputs[0]?.data_type).toBe('Workspace');
    expect(updated.ui_meta?.input_media_kind).toBe('Workspace');
  });

  it('switches InputNode cleanly across Workspace, Text, Code, Image, and Video and renders media-kind badge', () => {
    const initial = inputNodePlugin.createDefaultNode('in_media', { x: 0, y: 0 });
    const onChange = vi.fn<(updated: FlowNode) => void>();
    const ConfigEditor = inputNodePlugin.ConfigEditorComponent;
    const InputCard = inputNodePlugin.CardComponent;

    expect(ConfigEditor).toBeDefined();
    if (ConfigEditor === undefined) {
      return;
    }

    const { rerender } = render(
      <ConfigEditor node={initial} onChange={onChange} />,
    );

    const sequence: Array<{
      readonly mediaKind: 'Workspace' | 'Code' | 'Image' | 'Video' | 'Text';
      readonly expectedPortType: 'Workspace' | 'Text' | 'Asset';
    }> = [
      { mediaKind: 'Workspace', expectedPortType: 'Workspace' },
      { mediaKind: 'Code', expectedPortType: 'Text' },
      { mediaKind: 'Image', expectedPortType: 'Asset' },
      { mediaKind: 'Video', expectedPortType: 'Asset' },
      { mediaKind: 'Text', expectedPortType: 'Text' },
    ];

    let currentNode = initial;
    for (const step of sequence) {
      fireEvent.click(
        screen.getByTestId(`input-media-kind-${step.mediaKind}`),
      );
      const latest = onChange.mock.calls[onChange.mock.calls.length - 1]?.[0];
      expect(latest).toBeDefined();
      if (latest === undefined) {
        return;
      }
      expect(latest.outputs[0]?.data_type).toBe(step.expectedPortType);
      expect(latest.ui_meta?.input_media_kind).toBe(step.mediaKind);
      currentNode = latest;
      rerender(<ConfigEditor node={currentNode} onChange={onChange} />);

      const { unmount } = renderInReactFlow(
        <InputCard node={currentNode} selected={false} runtime={undefined} />,
      );
      expect(screen.getByTestId('input-node-media-badge').textContent).toBe(
        step.mediaKind,
      );
      unmount();
    }
  });

  it('renders HarnessNode card with handles and RolledBack + QuotaStatus.Exhausted telemetry', () => {
    const node = agentNodePlugin.createDefaultNode('harness_1', {
      x: 300,
      y: 80,
    });
    const ports = agentNodePlugin.getPorts(node);

    expect(ports.inputs).toHaveLength(4);
    expect(ports.outputs).toHaveLength(4);

    const runtime: NodeRuntimeState = {
      nodeId: 'harness_1',
      status: 'RolledBack',
      iteration: 3,
      tokenUsage: {
        input_tokens: 1100,
        output_tokens: 400,
      },
      quotaStatus: {
        Exhausted: {
          provider: 'codex',
          reset_unix_ms: null,
        },
      },
      breakReason: null,
      outputs: {},
      logAsset: null,
      error: 'Rolled back to iter_2 snapshot after 429 quota exhaustion',
    };

    const HarnessCard = agentNodePlugin.CardComponent;
    const { container } = renderInReactFlow(
      <HarnessCard node={node} selected={false} runtime={runtime} />,
    );

    expect(screen.getByTestId('agent-node-subtitle-harness_1').textContent).toBe(
      'No agent chosen',
    );
    expect('Agent' in node.kind).toBe(true);
    if ('Agent' in node.kind) {
      expect(node.kind.Agent.agent_id).toBeNull();
      expect(node.kind.Agent.overrides).toBeNull();
      expect(node.kind.Agent.output_globs).toEqual([]);
    }
    expect(screen.getByTestId('harness-globs-harness_1').textContent).toBe(
      '0 output globs',
    );
    expect(screen.getByTestId('node-status-harness_1').textContent).toBe(
      'Rolled Back',
    );
    expect(screen.getByTestId('node-iteration-harness_1').textContent).toBe(
      'Round 3',
    );
    expect(screen.getByTestId('node-tokens-harness_1').textContent).toBe(
      '1,500 tok',
    );
    expect(screen.getByTestId('node-quota-harness_1').textContent).toContain(
      'Quota Exhausted',
    );
    expect(screen.getByTestId('node-quota-harness_1').textContent).toContain(
      'codex',
    );

    for (const port of ports.inputs) {
      expect(
        container.querySelector(
          `[data-testid="port-row-in-${port.id}"] [data-handleid="${port.id}"]`,
        ),
      ).not.toBeNull();
    }
    for (const port of ports.outputs) {
      expect(
        container.querySelector(
          `[data-testid="port-row-out-${port.id}"] [data-handleid="${port.id}"]`,
        ),
      ).not.toBeNull();
    }
  });

  it('edits Agent node step task override without binary/args/prompt fields and shows bound Harness snapshot read-only', () => {
    const backendAgent = makeRosterAgent(
      'agt_backend',
      'Backend Dev',
      'Backend Engineer',
      { kind: 'code', check_command: null },
    );
    const agentNode: FlowNode = {
      ...agentNodePlugin.createDefaultNode('agent_edit', {
        x: 0,
        y: 0,
      }),
      kind: {
        Agent: {
          agent_id: backendAgent.id,
          overrides: null,
          output_globs: [],
        },
      },
    };
    const onAgentChange = vi.fn<(updated: FlowNode) => void>();
    const ConfigEditor = agentNodePlugin.ConfigEditorComponent;

    expect(ConfigEditor).toBeDefined();
    if (ConfigEditor === undefined) {
      return;
    }

    const { container: agentContainer, unmount: unmountAgentEditor } = render(
      <ConfigEditor
        node={agentNode}
        onChange={onAgentChange}
        rosterAgents={[backendAgent]}
      />,
    );
    expect(screen.queryByTestId('agent-editor-agent-name')).toBeNull();
    expect(agentContainer.textContent).not.toContain('Change the agent from the Replace tab.');
    expect(screen.queryByLabelText('CLI Binary')).toBeNull();
    expect(screen.queryByLabelText('Args Template (one per line)')).toBeNull();
    expect(screen.queryByLabelText('Prompt Template')).toBeNull();
    expect(screen.queryByTestId('agent-node-output-select')).toBeNull();
    expect(agentContainer.textContent).toContain(
      "Leave empty to use the agent's own prompt. The step's input is added after your text unless you place {{prompt}} yourself.",
    );

    fireEvent.change(screen.getByLabelText('Task for this step'), {
      target: { value: 'Verify module contracts' },
    });
    const updatedAgent = onAgentChange.mock.calls[0]?.[0];
    expect(
      updatedAgent !== undefined &&
        'Agent' in updatedAgent.kind &&
        updatedAgent.kind.Agent.overrides?.main_prompt,
    ).toBe('Verify module contracts');
    unmountAgentEditor();

    const boundSnapshotNode: FlowNode = {
      ...agentNode,
      id: 'harness_snapshot',
      kind: {
        Harness: {
          cli_bin: '/usr/bin/codex',
          args_template: ['exec', '--json'],
          prompt_template: 'Bound prompt',
          output_globs: ['out/*.json'],
          agent_id: backendAgent.id,
        },
      },
    };
    const onSnapshotChange = vi.fn<(updated: FlowNode) => void>();
    const { container } = render(
      <ConfigEditor
        node={boundSnapshotNode}
        onChange={onSnapshotChange}
        rosterAgents={[backendAgent]}
      />,
    );

    expect(screen.queryByTestId('agent-editor-agent-name')).toBeNull();
    expect(agentContainer.textContent).not.toContain('Change the agent from the Replace tab.');
    expect(screen.queryByLabelText('CLI Binary')).toBeNull();
    expect(screen.queryByLabelText('Args Template (one per line)')).toBeNull();
    expect(screen.queryByLabelText('Prompt Template')).toBeNull();
    expect(container.textContent).not.toContain('/usr/bin/codex');
    expect(container.textContent).toContain('read-only');
  });

  it('says the output it declares: its step\'s kind for it, else the node\'s, else its agent\'s (AGENTS.md §6.3)', () => {
    const AgentCardComp = agentNodePlugin.CardComponent;
    const base = agentNodePlugin.createDefaultNode('agent_out', { x: 0, y: 0 });
    const anyAgent = makeRosterAgent('agt_any', 'Risk', 'Checks risk', { kind: 'any' });
    const node = (requiredOutput: 'Verdict' | null, task: 'Text' | null): FlowNode => ({
      ...base,
      kind: { Agent: { agent_id: 'agt_any', overrides: null, output_globs: [], required_output: requiredOutput } },
      ui_meta: { ...base.ui_meta, turn_id: 'risk', turn_tasks: task === null ? [] : [{ turn_id: 'risk', output_kind: task }] },
    });
    const outOf = (n: FlowNode): string | null => {
      const view = renderInReactFlow(<AgentCardComp node={n} selected={false} runtime={undefined} rosterAgents={[anyAgent]} />);
      const text = screen.getByTestId('agent-node-output-kind').textContent;
      view.unmount();
      return text;
    };
    expect([outOf(node(null, null)), outOf(node('Verdict', null)), outOf(node('Verdict', 'Text'))]).toEqual(['Out: Any', 'Out: Verdict', 'Out: Text']);
  });

  it('reads current name, role, and output kind from the roster across live updates, unknown, and bound snapshot cards', () => {
    const AgentCardComp = agentNodePlugin.CardComponent;
    const baseAgent = agentNodePlugin.createDefaultNode('agent_roster', { x: 0, y: 0 });
    const initialAgent = makeRosterAgent('agt_live', 'Original Name', 'Original Role', { kind: 'code', check_command: null });
    const updatedAgent = makeRosterAgent('agt_live', 'Renamed Architect', 'Principal Systems', { kind: 'verdict' });
    const liveNode: FlowNode = {
      ...baseAgent,
      label: 'Branch A Worker',
      kind: { Agent: { agent_id: 'agt_live', overrides: null, output_globs: [] } },
    };

    const { rerender, unmount } = renderInReactFlow(
      <AgentCardComp node={liveNode} selected={false} runtime={undefined} rosterAgents={[initialAgent]} />,
    );
    expect(screen.getByTestId('node-card-agent_roster').textContent).toContain('Branch A Worker');
    expect(screen.getByTestId('agent-node-subtitle-agent_roster').textContent).toBe('Original Name · Original Role');
    expect(screen.getByTestId('agent-node-output-kind').textContent).toBe('Out: Code');

    rerender(
      <ReactFlowProvider>
        <AgentCardComp node={liveNode} selected={false} runtime={undefined} rosterAgents={[updatedAgent]} />
      </ReactFlowProvider>,
    );
    expect(screen.getByTestId('node-card-agent_roster').textContent).toContain('Branch A Worker');
    expect(screen.getByTestId('agent-node-subtitle-agent_roster').textContent).toBe('Renamed Architect · Principal Systems');
    expect(screen.getByTestId('node-card-agent_roster').textContent).not.toContain('Original Name');
    expect(screen.getByTestId('agent-node-output-kind').textContent).toBe('Out: Verdict');

    const extraCases: readonly { id: string; label: string; kind: FlowNode['kind']; expectedTitle: string; expectedSubtitle: string; forbidden?: string }[] = [
      { id: 'agent_empty_label', label: '', kind: liveNode.kind, expectedTitle: 'Renamed Architect', expectedSubtitle: 'Principal Systems' },
      { id: 'agent_unknown', label: 'Branch A Worker', kind: { Agent: { agent_id: 'agt_removed_99', overrides: null, output_globs: [] } }, expectedTitle: 'Branch A Worker', expectedSubtitle: 'Unknown agent agt_removed_99' },
      { id: 'agent_bound', label: 'Worker', kind: { Harness: { cli_bin: '/opt/bin/claude', args_template: ['--print'], prompt_template: 'Run', output_globs: [], agent_id: 'agt_live' } }, expectedTitle: 'Worker', expectedSubtitle: 'Renamed Architect · Principal Systems', forbidden: '/opt/bin/claude' },
    ];
    for (const c of extraCases) {
      rerender(
        <ReactFlowProvider>
          <AgentCardComp node={{ ...baseAgent, id: c.id, label: c.label, kind: c.kind }} selected={false} runtime={undefined} rosterAgents={[updatedAgent]} />
        </ReactFlowProvider>,
      );
      expect(screen.getByTestId(`node-card-${c.id}`).textContent).toContain(c.expectedTitle);
      expect(screen.getByTestId(`agent-node-subtitle-${c.id}`).textContent).toBe(c.expectedSubtitle);
      if (c.forbidden !== undefined) {
        expect(screen.getByTestId(`node-card-${c.id}`).textContent).not.toContain(c.forbidden);
      }
    }
    unmount();
  });

  it('renders LoopControllerNode card with policy summary, iteration progress, and DataConditionMet break reason', () => {
    const node = loopControllerNodePlugin.createDefaultNode('loop_1', {
      x: 600,
      y: 80,
    });
    const ports = loopControllerNodePlugin.getPorts(node);

    expect(ports.inputs).toHaveLength(2);
    expect(ports.outputs).toHaveLength(3);
    expect(
      ports.inputs.some(
        (port) => port.id === 'feedback' && port.is_loop_feedback,
      ),
    ).toBe(true);

    const runtime: NodeRuntimeState = {
      nodeId: 'loop_1',
      status: 'Succeeded',
      iteration: 2,
      tokenUsage: {
        input_tokens: 2400,
        output_tokens: 600,
      },
      quotaStatus: 'Healthy',
      breakReason: {
        DataConditionMet: {
          predicate_index: 0,
        },
      },
      outputs: {},
      logAsset: null,
      error: null,
    };

    const LoopCard = loopControllerNodePlugin.CardComponent;
    const { container } = renderInReactFlow(
      <LoopCard node={node} selected={false} runtime={runtime} />,
    );

    expect(screen.getByTestId('loop-max-iters-loop_1').textContent).toContain(
      'max 5 rounds',
    );
    expect(screen.getByTestId('loop-timeout-loop_1').textContent).toContain(
      '2m',
    );
    expect(screen.getByTestId('loop-token-budget-loop_1').textContent).toContain(
      '50,000 loop tok',
    );
    expect(
      screen.getByTestId('loop-predicate-count-loop_1').textContent,
    ).toContain('1 predicate');
    expect(screen.getByTestId('node-iteration-loop_1').textContent).toBe(
      'round 2 / 5',
    );
    expect(screen.getByTestId('node-break-reason-loop_1').textContent).toBe(
      'Data condition #1 met',
    );
    expect(screen.queryByTestId('node-quota-loop_1')).toBeNull();
    expect(container.querySelector('[data-handleid="feedback"]')).not.toBeNull();
    expect(container.querySelector('[data-handleid="continue"]')).not.toBeNull();
    expect(container.querySelector('[data-handleid="exit"]')).not.toBeNull();
  });

  it('updates LoopControllerNode max_iterations (clamped >= 1) and manages until_data predicates', () => {
    const baseNode = loopControllerNodePlugin.createDefaultNode('loop_edit', {
      x: 0,
      y: 0,
    });
    const node: FlowNode =
      'LoopController' in baseNode.kind
        ? {
            ...baseNode,
            kind: {
              LoopController: {
                policy: {
                  ...baseNode.kind.LoopController.policy,
                  until_data: [
                    {
                      JsonPointerTruthy: {
                        port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
                        pointer: '/tests_passed',
                      },
                    },
                  ],
                },
              },
            },
          }
        : baseNode;
    const onChange = vi.fn<(updated: FlowNode) => void>();
    const ConfigEditor = loopControllerNodePlugin.ConfigEditorComponent;

    expect(ConfigEditor).toBeDefined();
    if (ConfigEditor === undefined) {
      return;
    }

    render(<ConfigEditor node={node} onChange={onChange} />);

    const maxIterInput = screen.getByLabelText('Max Iterations');
    fireEvent.change(maxIterInput, { target: { value: '9' } });

    const firstUpdate = onChange.mock.calls[0]?.[0];
    expect(firstUpdate).toBeDefined();
    if (firstUpdate !== undefined && 'LoopController' in firstUpdate.kind) {
      expect(firstUpdate.kind.LoopController.policy.max_iterations).toBe(9);
    }

    fireEvent.change(maxIterInput, { target: { value: '0' } });
    const clampedUpdate = onChange.mock.calls[1]?.[0];
    expect(clampedUpdate).toBeDefined();
    if (clampedUpdate !== undefined && 'LoopController' in clampedUpdate.kind) {
      expect(clampedUpdate.kind.LoopController.policy.max_iterations).toBe(1);
    }

    fireEvent.click(screen.getByTestId('loop-add-predicate'));
    const addedUpdate = onChange.mock.calls[2]?.[0];
    expect(addedUpdate).toBeDefined();
    if (addedUpdate !== undefined && 'LoopController' in addedUpdate.kind) {
      expect(addedUpdate.kind.LoopController.policy.until_data).toHaveLength(2);
    }

    const kindSelect = screen.getByLabelText('Predicate 1 kind');
    fireEvent.change(kindSelect, { target: { value: 'NumberAtLeast' } });
    const convertedUpdate = onChange.mock.calls[3]?.[0];
    expect(convertedUpdate).toBeDefined();
    if (
      convertedUpdate !== undefined &&
      'LoopController' in convertedUpdate.kind
    ) {
      const converted = convertedUpdate.kind.LoopController.policy.until_data[0];
      expect(converted !== undefined && 'NumberAtLeast' in converted).toBe(true);
    }

    const quotaCheckbox = screen.getByLabelText(
      'Break immediately on CLI quota warning',
    );
    fireEvent.click(quotaCheckbox);
    const quotaUpdate = onChange.mock.calls[4]?.[0];
    expect(quotaUpdate).toBeDefined();
    if (quotaUpdate !== undefined && 'LoopController' in quotaUpdate.kind) {
      expect(
        quotaUpdate.kind.LoopController.policy.break_on_quota_warning,
      ).toBe(true);
    }

    fireEvent.click(screen.getByTestId('loop-remove-predicate-0'));
    const removedUpdate = onChange.mock.calls[5]?.[0];
    expect(removedUpdate).toBeDefined();
    if (removedUpdate !== undefined && 'LoopController' in removedUpdate.kind) {
      expect(removedUpdate.kind.LoopController.policy.until_data).toHaveLength(
        0,
      );
    }
  });

  it('defaults a new Loop node to checker approval and shows exit_when cleanly in the panel and card', () => {
    const node = loopControllerNodePlugin.createDefaultNode('loop_default', {
      x: 0,
      y: 0,
    });
    expect('LoopController' in node.kind).toBe(true);
    if (!('LoopController' in node.kind)) {
      return;
    }
    expect(node.kind.LoopController.policy.until_data).toEqual([]);
    expect(node.kind.LoopController.policy.exit_when).toBe('approved == true');

    const { unmount: unmountCard } = renderInReactFlow(
      <LoopPackageContainer node={node} selected={false} runtime={undefined} />,
    );
    expect(screen.getByTestId('loop-guards-summary-loop_default').textContent).toContain(
      'ends when the checker approves',
    );
    expect(screen.getByTestId('loop-predicate-count-loop_default').textContent).toBe('1 predicate');
    unmountCard();

    const onChange = vi.fn<(updated: FlowNode) => void>();
    const ConfigEditor = loopControllerNodePlugin.ConfigEditorComponent;
    if (ConfigEditor === undefined) {
      throw new Error('missing LoopController ConfigEditor');
    }

    const { rerender } = render(<ConfigEditor node={node} onChange={onChange} />);
    const toggle = screen.getByLabelText('Ends when the checker approves');
    expect(toggle instanceof HTMLInputElement && toggle.checked).toBe(true);
    expect(screen.queryByTestId('loop-no-end-condition')).toBeNull();
    expect(screen.getByText(/A data condition reads JSON/)).toBeDefined();

    fireEvent.click(toggle);
    const turnedOff = onChange.mock.calls[0]?.[0];
    expect(turnedOff !== undefined && 'LoopController' in turnedOff.kind).toBe(true);
    if (turnedOff !== undefined && 'LoopController' in turnedOff.kind) {
      expect(turnedOff.kind.LoopController.policy.exit_when).toBeNull();
      rerender(<ConfigEditor node={turnedOff} onChange={onChange} />);
    }

    expect(screen.getByTestId('loop-no-end-condition').textContent).toContain(
      'no end condition: it stops at its round, time, token or quota limit',
    );

    fireEvent.click(screen.getByTestId('loop-exit-when-toggle'));
    const turnedOn = onChange.mock.calls[1]?.[0];
    expect(turnedOn !== undefined && 'LoopController' in turnedOn.kind).toBe(true);
    if (turnedOn !== undefined && 'LoopController' in turnedOn.kind) {
      expect(turnedOn.kind.LoopController.policy.exit_when).toBe('approved == true');
    }

    // Its own exit_when shows in its field and can be turned off.
    const customNode: FlowNode = {
      ...node,
      kind: {
        LoopController: {
          policy: {
            ...node.kind.LoopController.policy,
            exit_when: "verdict == 'pass'",
          },
        },
      },
    };
    rerender(<ConfigEditor node={customNode} onChange={onChange} />);
    expect(screen.getByTestId<HTMLInputElement>('loop-exit-when-input').value).toBe("verdict == 'pass'");
    expect(screen.queryByTestId('loop-no-end-condition')).toBeNull();
    // The switch never says the checker decides while another expression does.
    expect(screen.getByLabelText('Ends on its own condition')).toBe(screen.getByTestId('loop-exit-when-toggle'));
    expect(screen.queryByLabelText('Ends when the checker approves')).toBeNull();
    fireEvent.click(screen.getByTestId('loop-exit-when-toggle'));
    const clearedCustom = onChange.mock.calls[2]?.[0];
    if (clearedCustom !== undefined && 'LoopController' in clearedCustom.kind) {
      expect(clearedCustom.kind.LoopController.policy.exit_when).toBeNull();
    }
  });

  it('writes a loop\'s own stop condition once it is chosen, with one chip per field of the Code node feeding it back', () => {
    const Editor = loopControllerNodePlugin.ConfigEditorComponent;
    if (Editor === undefined) throw new Error('missing LoopController ConfigEditor');
    const ConfigEditor: ComponentType<NodeConfigEditorProps> = Editor;
    const base = loopControllerNodePlugin.createDefaultNode('loop_code', { x: 0, y: 0 });
    if (!('LoopController' in base.kind)) throw new Error('not a loop');
    let current: FlowNode = { ...base, kind: { LoopController: { policy: { ...base.kind.LoopController.policy, exit_when: null } } } };
    const exitOf = (node: FlowNode): string | null | undefined => ('LoopController' in node.kind ? node.kind.LoopController.policy.exit_when : undefined);
    function Harness(): ReactElement {
      const [node, setNode] = useState<FlowNode>(current);
      return <ConfigEditor node={node} loopFields={['step', 'wanted']} loopCheckedFields={['step', 'wanted']} onChange={(next): void => { current = next; setNode(next); }} />;
    }
    render(<Harness />);

    // No field until its own condition is chosen.
    expect(screen.queryByTestId('loop-exit-when-input')).toBeNull();
    fireEvent.click(screen.getByTestId('loop-exit-when-toggle'));
    expect(exitOf(current)).toBe('approved == true');
    expect(screen.queryByTestId('loop-exit-when-input')).toBeNull();
    fireEvent.click(screen.getByTestId('loop-exit-when-write-own'));
    expect(exitOf(current)).toBeNull();
    const field = screen.getByTestId<HTMLInputElement>('loop-exit-when-input');
    expect(field.getAttribute('placeholder')).toBe('output.step > 5');
    fireEvent.change(field, { target: { value: 'output.step > 5' } });
    expect(exitOf(current)).toBe('output.step > 5');
    expect(screen.getByLabelText('Ends on its own condition')).toBe(screen.getByTestId('loop-exit-when-toggle'));

    // A chip writes the `output.` for the person, at the end when nothing is picked.
    fireEvent.change(field, { target: { value: 'output.step >=' } });
    field.setSelectionRange(field.value.length, field.value.length);
    fireEvent.click(screen.getByTestId('loop-exit-when-field-wanted'));
    expect(exitOf(current)).toBe('output.step >= output.wanted');
    expect(screen.queryByTestId('loop-exit-when-unknown')).toBeNull();

    // A field the Code node does not declare is named; the loop would only run to its cap.
    fireEvent.change(field, { target: { value: 'output.stpe > 5' } });
    expect(screen.getByTestId('loop-exit-when-unknown').textContent).toContain('stpe');

    // A condition that can't be read is named once the person leaves the field, not while typing.
    fireEvent.change(field, { target: { value: "output.step >= (5 and verdict == 'ok" } });
    expect(screen.queryByTestId('loop-exit-when-broken')).toBeNull();
    fireEvent.blur(field);
    expect(screen.getByTestId('loop-exit-when-broken').textContent).toContain("can't be read");
    fireEvent.change(field, { target: { value: "not (output.step >= 5) or verdict == 'ok'" } });
    fireEvent.blur(field);
    expect(screen.queryByTestId('loop-exit-when-broken')).toBeNull();

    // Emptied, it has no condition of its own, and the field stays for the next try.
    fireEvent.change(field, { target: { value: '   ' } });
    expect(exitOf(current)).toBeNull();
    expect(screen.getByTestId('loop-exit-when-input')).toBeTruthy();
  });

  it('renders LoopPackageContainer execution grid, empty-grid hint, packaged step count, iteration progress bar, canonical/custom handles, and + Add Step callback', () => {
    const baseNode = loopControllerNodePlugin.createDefaultNode('loop_pkg', {
      x: 120,
      y: 60,
    });
    const onAddStepInsideLoop = vi.fn<(loopNodeId: string) => void>();
    const onParentClick = vi.fn<() => void>();

    const { container, rerender } = renderInReactFlow(
      <div onClick={onParentClick}>
        <LoopPackageContainer
          node={baseNode}
          selected={false}
          runtime={undefined}
          packagedStepCount={0}
          onAddStepInsideLoop={onAddStepInsideLoop}
        />
      </div>,
    );

    // Sober inner container (no neon grid lines or HUD stickers)
    const grid = screen.getByTestId('loop-package-grid-loop_pkg');
    expect(grid.className).not.toContain('prometheon-loop-grid');
    expect(grid.className).toContain('bg-card/40');
    expect(grid.textContent).not.toContain('LOOP EXECUTION GRID • 20px');
    expect(grid.textContent).not.toContain('LoopBack → feedback');
    const loopRoot = screen.getByTestId('node-card-loop_pkg');
    expect(loopRoot.className).toContain('border-dashed');
    expect(loopRoot.className).toContain('border-border');

    // Empty-grid hint & step count pill when packagedStepCount === 0
    expect(screen.getByTestId('loop-step-count-loop_pkg').textContent).toBe(
      'Empty grid',
    );
    expect(
      screen.getByTestId('loop-empty-grid-hint-loop_pkg').textContent,
    ).toContain(
      'No steps packaged in this loop yet — click + Add Step or wire continue → Harness → feedback',
    );

    // Iteration progress bar at 0 / 5
    expect(screen.getByTestId('node-iteration-loop_pkg').textContent).toBe(
      'round 0 / 5',
    );
    const initialProgress = screen.getByTestId(
      'loop-iteration-progress-loop_pkg',
    );
    expect(initialProgress.getAttribute('aria-valuenow')).toBe('0');
    expect(initialProgress.getAttribute('aria-valuemax')).toBe('5');

    // All 5 canonical LoopController handles exist with exact port IDs
    for (const portId of ['in', 'feedback', 'continue', 'exit', 'break_reason']) {
      expect(
        container.querySelector(`[data-handleid="${portId}"]`),
      ).not.toBeNull();
    }

    // `continue` is mounted on the inner-left dispatch rail (left-2, top: 42%)
    const continueRow = screen.getByTestId('port-row-out-continue');
    expect(continueRow.getAttribute('data-port-rail')).toBe('inner-left');
    expect(continueRow.className).toContain('left-2');
    expect(continueRow.style.top).toBe('42%');
    expect(
      continueRow.querySelector('[data-handleid="continue"]'),
    ).not.toBeNull();

    // `exit` and `break_reason` remain on the outer-right rail
    expect(
      screen.getByTestId('port-row-out-exit').getAttribute('data-port-rail'),
    ).toBe('outer-right');
    expect(
      screen
        .getByTestId('port-row-out-break_reason')
        .getAttribute('data-port-rail'),
    ).toBe('outer-right');

    // Clicking + Add Step invokes callback with loopNodeId and stops propagation
    fireEvent.click(screen.getByTestId('loop-add-step-loop_pkg'));
    expect(onAddStepInsideLoop).toHaveBeenCalledTimes(1);
    expect(onAddStepInsideLoop).toHaveBeenCalledWith('loop_pkg');
    expect(onParentClick).not.toHaveBeenCalled();

    // Rerender with packagedStepCount === 2, active runtime telemetry, selected state, and a custom extra port
    const extendedNode: FlowNode = {
      ...baseNode,
      outputs: [
        ...baseNode.outputs,
        {
          id: 'metrics',
          label: 'Metrics',
          data_type: 'Json',
          required: false,
          is_loop_feedback: false,
        },
      ],
    };

    const activeRuntime: NodeRuntimeState = {
      nodeId: 'loop_pkg',
      status: 'Running',
      iteration: 3,
      tokenUsage: {
        input_tokens: 1800,
        output_tokens: 700,
      },
      quotaStatus: {
        Warning: {
          message: '82% session quota used',
        },
      },
      breakReason: null,
      outputs: {},
      logAsset: null,
      error: null,
    };

    rerender(
      <ReactFlowProvider>
        <div onClick={onParentClick}>
          <LoopPackageContainer
            node={extendedNode}
            selected
            runtime={activeRuntime}
            packagedStepCount={2}
            onAddStepInsideLoop={onAddStepInsideLoop}
          />
        </div>
      </ReactFlowProvider>,
    );

    expect(screen.getByTestId('loop-step-count-loop_pkg').textContent).toBe(
      '2 steps packaged',
    );
    expect(screen.queryByTestId('loop-empty-grid-hint-loop_pkg')).toBeNull();
    expect(screen.getByTestId('node-iteration-loop_pkg').textContent).toBe(
      'round 3 / 5',
    );
    const activeProgress = screen.getByTestId(
      'loop-iteration-progress-loop_pkg',
    );
    expect(activeProgress.getAttribute('aria-valuenow')).toBe('3');
    expect(activeProgress.getAttribute('aria-valuemax')).toBe('5');
    expect(screen.getByTestId('node-status-loop_pkg').textContent).toBe(
      'Running',
    );
    expect(screen.getByTestId('node-tokens-loop_pkg').textContent).toBe(
      '2,500 tok',
    );
    expect(screen.getByTestId('node-quota-loop_pkg').textContent).toContain(
      'Quota Warning',
    );
    expect(container.querySelector('[data-handleid="metrics"]')).not.toBeNull();
    expect(container.querySelector('input[type="password"]')).toBeNull();
  });

  it('Agent node card renders visible OutputKind badges (Code, Asset, Any, Cards, Verdict, Text) and Turn badge', () => {
    const baseAgent = agentNodePlugin.createDefaultNode('agent_card_1', {
      x: 100,
      y: 100,
    });
    const AgentCardComp = agentNodePlugin.CardComponent;

    const cases: Array<{
      readonly contract: OutputContract;
      readonly expectedLabel: string;
      readonly turnId: string | null;
    }> = [
      {
        contract: { kind: 'code', check_command: null },
        expectedLabel: 'Out: Code',
        turnId: 'turn-1',
      },
      {
        contract: { kind: 'asset', accepted_mimes: ['image/png'] },
        expectedLabel: 'Out: Asset',
        turnId: 'turn-2',
      },
      { contract: { kind: 'any' }, expectedLabel: 'Out: Any', turnId: null },
      {
        contract: { kind: 'cards', placeholder_note: null },
        expectedLabel: 'Out: Cards',
        turnId: 'turn-pm',
      },
      {
        contract: { kind: 'verdict' },
        expectedLabel: 'Out: Verdict',
        turnId: 'turn-qa',
      },
      {
        contract: { kind: 'text', expected_files: [] },
        expectedLabel: 'Out: Text',
        turnId: 'turn-spec',
      },
    ];

    for (const entry of cases) {
      const rosterAgent = makeRosterAgent(
        `agt_${entry.contract.kind}`,
        `Agent ${entry.contract.kind}`,
        'Configured Role',
        entry.contract,
      );
      const node: FlowNode = {
        ...baseAgent,
        label: `Agent ${entry.contract.kind}`,
        kind: {
          Agent: {
            agent_id: rosterAgent.id,
            overrides: null,
            output_globs: [],
          },
        },
        ui_meta: {
          turn_id: entry.turnId,
        },
      };
      const { unmount } = renderInReactFlow(
        <AgentCardComp
          node={node}
          selected={false}
          runtime={undefined}
          rosterAgents={[rosterAgent]}
        />,
      );

      expect(screen.getByTestId('agent-node-output-kind').textContent).toBe(
        entry.expectedLabel,
      );
      if (entry.turnId !== null) {
        expect(screen.getByTestId('agent-node-turn-badge').textContent).toContain(
          entry.turnId,
        );
      } else {
        expect(screen.queryByTestId('agent-node-turn-badge')).toBeNull();
      }
      unmount();
    }
  });

  it('R24 (c): at near zoom an agent node says its CLI, step and output in words; middle zoom stays short', () => {
    const CLAUDE: HarnessOverview = {
      descriptor: { harness_id: 'ClaudeCode', harness_class: 'ClaudeCodeHarness', display_name: 'Claude Code', binary_name: 'claude', capabilities: {}, commands: [], models: [] },
      detection: { harness_id: 'ClaudeCode', installed: true, login: 'unknown' },
    };
    const STEPS: readonly FlowTurnDef[] = [
      { id: 'turn_1_design', order_index: 1, title: '1 Architecture', description: '', output_name: 'architecture_spec', output_kind: 'Text' },
    ];
    const agent: AgentProfile = { ...makeRosterAgent('agt_arch', 'Architect', 'Principal', { kind: 'text', expected_files: [] }) };
    const base = agentNodePlugin.createDefaultNode('arch', { x: 0, y: 0 });
    const node: FlowNode = {
      ...base,
      kind: { Agent: { agent_id: 'agt_arch', overrides: { effort: 'High' }, output_globs: [] } },
      ui_meta: { turn_id: 'turn_1_design' },
    };
    const running: NodeRuntimeState = {
      nodeId: 'arch', status: 'Running', iteration: 2, tokenUsage: { input_tokens: 1000, output_tokens: 500 },
      quotaStatus: 'Healthy', breakReason: null, outputs: {}, logAsset: null, error: null,
    };
    const Card = agentNodePlugin.CardComponent;
    const view = (zoom: number): ReactElement => (
      <ReactFlowProvider>
        <ZoomAt zoom={zoom} />
        <NodeHarnessesProvider harnesses={[CLAUDE]}>
          <FlowStepsProvider steps={STEPS}>
            <Card node={node} selected={false} runtime={running} rosterAgents={[agent]} />
          </FlowStepsProvider>
        </NodeHarnessesProvider>
      </ReactFlowProvider>
    );
    const { rerender } = render(view(1));
    const visible = (testId: string): HTMLElement => {
      const el = screen.getByTestId(testId);
      expect(el.closest('.sr-only'), testId).toBeNull();
      return el;
    };
    const cliLine = visible('agent-node-cli-arch');
    expect(cliLine.textContent).toBe('Claude Code · claude-sonnet-4-6 · High');
    expect(cliLine.getAttribute('data-node-override')).toBe('true');
    expect(cliLine.className).toContain('font-mono');
    expect(visible('agent-node-turn-badge').textContent).toBe('Step: 1 Architecture');
    expect(visible('agent-node-output-kind').textContent).toBe('Out: architecture_spec · Text');
    // The run row is plain words while the run is on; the kind and tokens left the header for the lines.
    expect(visible('node-telemetry-arch').textContent).toBe('Running·Round 2·1,500 tok');
    expect(screen.getByTestId('node-card-arch').textContent).not.toContain('→ Text');
    expect(screen.getByTestId('node-card-arch').textContent).not.toContain('1.5k');

    rerender(view(0.7));
    expect(screen.getByTestId('node-card-arch').getAttribute('data-zoom-tier')).toBe('middle');
    expect(screen.queryByTestId('agent-node-cli-arch')).toBeNull();
    expect(screen.queryByTestId('agent-node-turn-badge')).toBeNull();
    expect(screen.queryByTestId('node-telemetry-arch')).toBeNull();
    expect(screen.getByTestId('node-card-arch').textContent).toContain('→ Text');
    expect(screen.getByTestId('node-card-arch').textContent).toContain('1.5k');

    // An agent on its CLI's own default model says so in the model's place.
    if (agent.runtime.runtime_kind !== 'cli_harness') throw new Error('fixture');
    const onDefault: AgentProfile = { ...agent, runtime: { ...agent.runtime, model: '' } };
    rerender(
      <ReactFlowProvider>
        <ZoomAt zoom={1} />
        <NodeHarnessesProvider harnesses={[CLAUDE]}>
          <FlowStepsProvider steps={STEPS}>
            <Card node={node} selected={false} runtime={running} rosterAgents={[onDefault]} />
          </FlowStepsProvider>
        </NodeHarnessesProvider>
      </ReactFlowProvider>,
    );
    expect(visible('agent-node-cli-arch').textContent).toBe('Claude Code · default model · High');
  });

  it('Agent ConfigEditor updates Step ID without a legacy OutputKind select', () => {
    const node = agentNodePlugin.createDefaultNode('agent_cfg', { x: 0, y: 0 });
    const onChange = vi.fn<(updated: FlowNode) => void>();
    const ConfigEditor = agentNodePlugin.ConfigEditorComponent;

    expect(ConfigEditor).toBeDefined();
    if (ConfigEditor === undefined) {
      return;
    }

    const sampleSteps: readonly FlowTurnDef[] = [
      {
        id: 'turn-42',
        order_index: 1,
        title: '1 Architecture',
        description: 'Define boundaries',
      },
    ];
    render(
      <FlowStepsProvider steps={sampleSteps}>
        <ConfigEditor node={node} onChange={onChange} />
      </FlowStepsProvider>,
    );

    expect(screen.queryByTestId('agent-node-output-select')).toBeNull();
    const stepSelect = screen.getByTestId('agent-node-turn-input');
    expect(stepSelect.tagName).toBe('SELECT');
    expect(stepSelect.textContent).toContain('1 Architecture');
    fireEvent.change(stepSelect, {
      target: { value: 'turn-42' },
    });
    const turnUpdated = onChange.mock.calls[0]?.[0];
    expect(turnUpdated?.ui_meta?.turn_id).toBe('turn-42');
  });

  it('LoopPackageContainer shows loop_member_ids agent count and break guard summary', () => {
    const baseLoop = loopControllerNodePlugin.createDefaultNode('loop_members', {
      x: 0,
      y: 0,
    });
    const loopWithMembers: FlowNode = {
      ...baseLoop,
      ui_meta: {
        loop_member_ids: ['agent-dev', 'agent-qa'],
      },
    };

    renderInReactFlow(
      <LoopPackageContainer
        node={loopWithMembers}
        selected={false}
        runtime={undefined}
      />,
    );

    expect(
      screen.getByTestId('loop-member-count-loop_members').textContent,
    ).toBe('2 agents in loop');
    expect(
      screen.getByTestId('loop-guards-summary-loop_members').textContent,
    ).toContain('5 rounds');
  });

  it('registers Start and End plugins in PluginRegistry, renders capsule nodes, enforces visual-only End node, and supports Start label editing', () => {
    const registry = createPluginRegistry(STARTER_NODE_PLUGINS, []);
    expect(registry.nodes.Start.kind).toBe('Start');
    expect(registry.nodes.Start.displayName).toBe('Start');
    expect(registry.nodes.End.kind).toBe('End');
    expect(registry.nodes.End.displayName).toBe('End');

    const startNode = startNodePlugin.createDefaultNode('start_1', { x: 0, y: 0 });
    const startPorts = startNodePlugin.getPorts(startNode);
    expect(startPorts.inputs).toHaveLength(0);
    expect(startPorts.outputs).toHaveLength(1);
    expect(startPorts.outputs[0]?.id).toBe(CANONICAL_PORTS.START_OUT);

    const StartCard = startNodePlugin.CardComponent;
    const { container: startContainer } = renderInReactFlow(
      <StartCard node={startNode} selected={false} runtime={undefined} />,
    );
    expect(screen.getByTestId('node-card-start_1').textContent).toContain('Start');
    expect(
      startContainer.querySelector(
        `[data-handleid="${CANONICAL_PORTS.START_OUT}"]`,
      ),
    ).not.toBeNull();

    const StartEditor = startNodePlugin.ConfigEditorComponent;
    expect(StartEditor).toBeDefined();
    if (StartEditor !== undefined) {
      const onStartChange = vi.fn<(updated: FlowNode) => void>();
      render(<StartEditor node={startNode} onChange={onStartChange} />);
      fireEvent.change(screen.getByTestId('start-node-label-input-start_1'), {
        target: { value: 'Begin Flow' },
      });
      expect(onStartChange.mock.calls[0]?.[0]?.label).toBe('Begin Flow');
    }

    cleanup();

    const endNode = endNodePlugin.createDefaultNode('end_1', { x: 500, y: 0 });
    expect(endNode.inputs).toHaveLength(0);
    expect(endNode.outputs).toHaveLength(0);
    const endPorts = endNodePlugin.getPorts(endNode);
    expect(endPorts.inputs).toHaveLength(0);
    expect(endPorts.outputs).toHaveLength(0);
    expect(endNodePlugin.ConfigEditorComponent).toBeUndefined();

    const EndCard = endNodePlugin.CardComponent;
    const { container: endContainer } = renderInReactFlow(
      <EndCard node={endNode} selected={false} runtime={undefined} />,
    );
    const endCardElement = screen.getByTestId('node-card-end_1');
    expect(endCardElement.textContent).toContain('End');
    expect(endCardElement.getAttribute('title')).toBe(
      'Visual flow termination — derived from the final turn',
    );
    const visualEndHandle = endContainer.querySelector(
      '[data-handleid="visual-end-in"]',
    );
    expect(visualEndHandle).not.toBeNull();
    expect(visualEndHandle?.className).toContain('!pointer-events-none');
    expect(
      visualEndHandle?.classList.contains('connectable') ?? false,
    ).toBe(false);
    expect(
      endContainer.querySelector(`[data-handleid="${CANONICAL_PORTS.END_IN}"]`),
    ).toBeNull();
  });

  it('renders TurnGroupContainer with title, completion indicator, subtitle/member count, tones, and consultAgentNames pills', () => {
    const specTurn: FlowTurnDef = {
      id: 'turn-spec',
      order_index: 1,
      title: 'Spec',
      description: 'Specification turn',
    };

    const tones: readonly TurnGroupTone[] = ['slate', 'violet'];

    for (const tone of tones) {
      const { unmount } = render(
        <TurnGroupContainer
          turn={specTurn}
          tone={tone}
          width={280}
          height={220}
          memberCount={2}
          completedCount={2}
          subtitle="2/2 · 3 min 9 s"
          consultAgentNames={['Backend Dev', 'Frontend Dev']}
          active
        />,
      );

      const box = screen.getByTestId('turn-group-container-turn-spec');
      expect(box.getAttribute('data-turn-tone')).toBe(tone);
      expect(box.getAttribute('data-turn-active')).toBe('true');
      expect(box.style.width).toBe('280px');
      expect(box.style.height).toBe('220px');
      expect(
        screen.getByTestId('turn-group-indicator-turn-spec').textContent,
      ).toBe('✓');
      expect(box.textContent).toContain('Spec');
      expect(
        screen.getByTestId('turn-group-subtitle-turn-spec').textContent,
      ).toBe('2/2 · 3 min 9 s');

      const consults = screen.getByTestId('turn-group-consults-turn-spec');
      expect(consults.textContent).toContain('Backend Dev');
      expect(consults.textContent).toContain('Frontend Dev');

      unmount();
    }

    const integrationTurn: FlowTurnDef = {
      id: 'turn-integration',
      order_index: 5,
      title: 'Integration',
      description: 'Integration turn',
    };

    render(
      <TurnGroupContainer
        turn={integrationTurn}
        tone="slate"
        width={420}
        height={260}
        memberCount={3}
        completedCount={1}
      />,
    );

    expect(
      screen.getByTestId('turn-group-indicator-turn-integration').textContent,
    ).toBe('5');
    expect(
      screen.getByTestId('turn-group-subtitle-turn-integration').textContent,
    ).toBe('3 nodes');
    expect(
      screen.queryByTestId('turn-group-consults-turn-integration'),
    ).toBeNull();
  });

  it('renders HarnessNode AutoDecision, LoopRouter, and HumanReview gate_role variants with canonical ports and supports gate_role ConfigEditor updates', () => {
    const baseNode = agentNodePlugin.createDefaultNode('gate_agent', {
      x: 200,
      y: 120,
    });
    const ports = agentNodePlugin.getPorts(baseNode);
    const AgentCardComp = agentNodePlugin.CardComponent;

    const gateCases: Array<{
      readonly gateRole: FlowGateRole;
      readonly label: string;
      readonly expectedBadgeSnippet: string;
    }> = [
      {
        gateRole: 'AutoDecision',
        label: 'select cards · auto',
        expectedBadgeSnippet: '◇ auto',
      },
      {
        gateRole: 'LoopRouter',
        label: 'Router',
        expectedBadgeSnippet: '⇄ ▷ Router',
      },
      {
        gateRole: 'HumanReview',
        label: 'You · auto',
        expectedBadgeSnippet: 'You · auto',
      },
    ];

    const qaAgent = makeRosterAgent('agt_gate_qa', 'QA', 'Quality Assurance', {
      kind: 'verdict',
    });
    for (const entry of gateCases) {
      const node: FlowNode = {
        ...baseNode,
        label: entry.label,
        kind: {
          Agent: {
            agent_id: qaAgent.id,
            overrides: null,
            output_globs: [],
          },
        },
        ui_meta: {
          gate_role: entry.gateRole,
          turn_id: 'turn-3',
        },
      };

      const { container, unmount } = renderInReactFlow(
        <AgentCardComp
          node={node}
          selected={false}
          runtime={undefined}
          rosterAgents={[qaAgent]}
        />,
      );

      expect(
        screen.getByTestId('node-card-gate_agent').getAttribute('data-gate-role'),
      ).toBe(entry.gateRole);
      expect(screen.getByTestId('agent-node-gate-badge').textContent).toContain(
        entry.expectedBadgeSnippet,
      );
      expect(screen.getByTestId('agent-node-output-kind').textContent).toBe(
        'Output: Verdict',
      );
      expect(screen.getByTestId('agent-node-turn-badge').textContent).toContain(
        'turn-3',
      );

      for (const port of ports.inputs) {
        expect(
          container.querySelector(
            `[data-testid="port-row-in-${port.id}"] [data-handleid="${port.id}"]`,
          ),
        ).not.toBeNull();
      }
      for (const port of ports.outputs) {
        expect(
          container.querySelector(
            `[data-testid="port-row-out-${port.id}"] [data-handleid="${port.id}"]`,
          ),
        ).not.toBeNull();
      }

      unmount();
    }

    const ConfigEditor = agentNodePlugin.ConfigEditorComponent;
    expect(ConfigEditor).toBeDefined();
    if (ConfigEditor === undefined) {
      return;
    }

    const onChange = vi.fn<(updated: FlowNode) => void>();
    render(<ConfigEditor node={baseNode} onChange={onChange} />);

    fireEvent.change(screen.getByTestId('agent-node-gate-role-select'), {
      target: { value: 'LoopRouter' },
    });
    expect(onChange.mock.calls[0]?.[0]?.ui_meta?.gate_role).toBe('LoopRouter');

    fireEvent.change(screen.getByTestId('agent-node-gate-role-select'), {
      target: { value: '' },
    });
    expect(onChange.mock.calls[1]?.[0]?.ui_meta?.gate_role).toBeNull();
  });

  it('TurnGroupContainer supports interactive selection, + Agent button without triggering select, and inline rename commit/cancel', () => {
    const turn: FlowTurnDef = {
      id: 'turn-build',
      order_index: 2,
      title: 'Implementation',
      description: 'Build turn',
    };
    const onSelectTurn = vi.fn<(turnId: string) => void>();
    const onAddAgentToTurn = vi.fn<(turnId: string) => void>();
    const onRenameTurn = vi.fn<(turnId: string, nextTitle: string) => string | null>(() => null);

    render(
      <TurnGroupContainer
        turn={turn}
        tone="violet"
        width={340}
        height={240}
        memberCount={1}
        consultAgentNames={['QA Reviewer']}
        onSelectTurn={onSelectTurn}
        onAddAgentToTurn={onAddAgentToTurn}
        onRenameTurn={onRenameTurn}
      />,
    );

    const container = screen.getByTestId('turn-group-container-turn-build');
    expect(container.className).toContain('pointer-events-none');
    const dragHeader = container.querySelector('.turn-group-drag-handle');
    expect(dragHeader).not.toBeNull();
    expect(dragHeader?.className).toContain('pointer-events-auto');
    expect(
      screen.getByTestId('turn-group-consults-turn-build').className,
    ).toContain('pointer-events-auto');

    // Clicking the header calls onSelectTurn
    fireEvent.click(screen.getByTestId('turn-group-subtitle-turn-build'));
    expect(onSelectTurn).toHaveBeenCalledTimes(1);
    expect(onSelectTurn).toHaveBeenCalledWith('turn-build');

    // Clicking + Agent calls onAddAgentToTurn without triggering onSelectTurn
    fireEvent.click(screen.getByTestId('turn-group-add-agent-turn-build'));
    expect(onAddAgentToTurn).toHaveBeenCalledTimes(1);
    expect(onAddAgentToTurn).toHaveBeenCalledWith('turn-build');
    expect(onSelectTurn).toHaveBeenCalledTimes(1);

    // Inline rename: Escape cancels without calling onRenameTurn
    fireEvent.click(screen.getByTestId('turn-group-rename-btn-turn-build'));
    expect(onSelectTurn).toHaveBeenCalledTimes(1);
    const cancelInput = screen.getByTestId(
      'turn-group-rename-input-turn-build',
    );
    expect(cancelInput).toBeInstanceOf(HTMLInputElement);
    fireEvent.change(cancelInput, { target: { value: 'Discarded Title' } });
    fireEvent.keyDown(cancelInput, { key: 'Escape' });
    expect(onRenameTurn).not.toHaveBeenCalled();
    expect(screen.queryByTestId('turn-group-rename-input-turn-build')).toBeNull();

    // Inline rename: Enter hands the written name to the store, which trims it
    fireEvent.click(screen.getByTestId('turn-group-rename-btn-turn-build'));
    const commitInput = screen.getByTestId(
      'turn-group-rename-input-turn-build',
    );
    fireEvent.change(commitInput, { target: { value: '  Backend Build  ' } });
    fireEvent.keyDown(commitInput, { key: 'Enter' });
    expect(onRenameTurn).toHaveBeenCalledTimes(1);
    expect(onRenameTurn).toHaveBeenCalledWith('turn-build', '  Backend Build  ');
    expect(screen.queryByTestId('turn-group-rename-input-turn-build')).toBeNull();
  });

  it('TurnGroupContainer strips duplicate leading numbers and renders empty-turn placeholder when memberCount === 0', () => {
    const numberedTurn: FlowTurnDef = {
      id: 'turn-numbered',
      order_index: 3,
      title: '3 Implementation',
      description: 'Numbered implementation turn',
    };

    render(
      <TurnGroupContainer
        turn={numberedTurn}
        tone="violet"
        width={320}
        height={240}
        memberCount={0}
      />,
    );

    const container = screen.getByTestId('turn-group-container-turn-numbered');
    expect(
      screen.getByTestId('turn-group-indicator-turn-numbered').textContent,
    ).toBe('3');
    expect(container.textContent).toContain('Implementation');
    expect(container.textContent).not.toContain('3 Implementation');
    expect(container.textContent).not.toContain('3 3 Implementation');

    const emptyPlaceholder = screen.getByTestId(
      'turn-group-empty-turn-numbered',
    );
    expect(emptyPlaceholder.textContent).toContain(
      'Drop an agent here or click + Agent',
    );
  });

  it('renders compact sober matte-carbon cards, diamond AutoDecision gate, and data-agent-id exposure', () => {
    const baseAgent = agentNodePlugin.createDefaultNode('agent_sober', {
      x: 0,
      y: 0,
    });
    const AgentCardComp = agentNodePlugin.CardComponent;

    const agentWithId: FlowNode = {
      ...baseAgent,
      label: 'Backend Dev',
      kind: {
        Agent: {
          agent_id: 'agt_shared_backend',
          overrides: null,
          output_globs: [],
        },
      },
      ui_meta: {
        turn_id: 'turn_impl',
      },
    };
    const backendRosterAgent = makeRosterAgent(
      'agt_shared_backend',
      'Backend Dev',
      'Backend Engineer',
      { kind: 'code', check_command: null },
    );
    const { unmount: unmountAgent } = renderInReactFlow(
      <AgentCardComp
        node={agentWithId}
        selected={false}
        runtime={undefined}
        rosterAgents={[backendRosterAgent]}
      />,
    );
    const agentCard = screen.getByTestId('node-card-agent_sober');
    expect(agentCard.className).toContain('w-[212px]');
    expect(agentCard.className).toContain('bg-card');
    expect(agentCard.getAttribute('data-agent-id')).toBe('agt_shared_backend');
    unmountAgent();

    const agentWithoutId: FlowNode = {
      ...baseAgent,
      id: 'agent_no_id',
      label: 'Ephemeral Agent',
    };
    const { unmount: unmountNoId } = renderInReactFlow(
      <AgentCardComp node={agentWithoutId} selected={false} runtime={undefined} />,
    );
    expect(
      screen.getByTestId('node-card-agent_no_id').getAttribute('data-agent-id'),
    ).toBeNull();
    unmountNoId();

    const inputNode = inputNodePlugin.createDefaultNode('input_sober', {
      x: 0,
      y: 0,
    });
    const InputCardComp = inputNodePlugin.CardComponent;
    const { unmount: unmountInput } = renderInReactFlow(
      <InputCardComp node={inputNode} selected={false} runtime={undefined} />,
    );
    const inputCard = screen.getByTestId('node-card-input_sober');
    expect(inputCard.className).toContain('w-[204px]');
    expect(inputCard.className).toContain('bg-card');
    unmountInput();

    const autoGate: FlowNode = {
      ...baseAgent,
      id: 'gate_diamond',
      label: 'select cards · auto',
      ui_meta: {
        gate_role: 'AutoDecision',
      },
    };
    const { unmount: unmountGate } = renderInReactFlow(
      <AgentCardComp node={autoGate} selected={false} runtime={undefined} />,
    );
    const gateCard = screen.getByTestId('node-card-gate_diamond');
    expect(gateCard.className).toContain('w-[132px]');
    expect(gateCard.getAttribute('data-gate-role')).toBe('AutoDecision');
    expect(screen.getByTestId('agent-node-output-kind').textContent).toContain(
      'Verdict',
    );
    const diamond = gateCard.querySelector('.rotate-45');
    expect(diamond).not.toBeNull();
    expect(diamond?.className).toContain('h-[34px]');
    expect(diamond?.className).toContain('w-[34px]');
    unmountGate();

    const startNode = startNodePlugin.createDefaultNode('start_sober', {
      x: 0,
      y: 0,
    });
    const StartCardComp = startNodePlugin.CardComponent;
    const { unmount: unmountStart } = renderInReactFlow(
      <StartCardComp node={startNode} selected={false} runtime={undefined} />,
    );
    expect(screen.getByTestId('node-card-start_sober').className).toContain(
      'h-[36px]',
    );
    unmountStart();

    const endNode = endNodePlugin.createDefaultNode('end_sober', {
      x: 0,
      y: 0,
    });
    const EndCardComp = endNodePlugin.CardComponent;
    const { unmount: unmountEnd } = renderInReactFlow(
      <EndCardComp node={endNode} selected={false} runtime={undefined} />,
    );
    expect(screen.getByTestId('node-card-end_sober').className).toContain(
      'h-[36px]',
    );
    unmountEnd();

    const turn: FlowTurnDef = {
      id: 'turn-sober',
      order_index: 1,
      title: 'Spec',
      description: 'Spec turn',
    };
    render(
      <TurnGroupContainer
        turn={turn}
        tone="slate"
        width={260}
        height={200}
        memberCount={1}
      />,
    );
    expect(
      screen.getByTestId('turn-group-container-turn-sober').className,
    ).toContain('border-border');
  });

  it('routerNodePlugin exposes dynamic branch ports, card metadata, and full route rule editor', () => {
    const initial = routerNodePlugin.createDefaultNode('router_1', {
      x: 100,
      y: 120,
    });
    const defaultPorts = routerNodePlugin.getPorts(initial);
    expect(defaultPorts.inputs.map((port) => port.id)).toEqual([
      CANONICAL_PORTS.ROUTER_IN,
    ]);
    expect(defaultPorts.outputs.map((port) => port.id)).toEqual([
      CANONICAL_PORTS.ROUTER_OUT,
    ]);

    const RouterCard = routerNodePlugin.CardComponent;
    const RouterEditor = routerNodePlugin.ConfigEditorComponent;
    expect(RouterEditor).toBeDefined();
    if (RouterEditor === undefined) {
      return;
    }

    const onChange = vi.fn<(updated: FlowNode) => void>();
    const { rerender, unmount } = render(
      <RouterEditor node={initial} onChange={onChange} />,
    );

    fireEvent.change(screen.getByTestId('router-label-input-router_1'), {
      target: { value: 'Verdict Router' },
    });
    let current = onChange.mock.calls[0]?.[0] ?? initial;
    expect(current.label).toBe('Verdict Router');
    rerender(<RouterEditor node={current} onChange={onChange} />);

    fireEvent.change(screen.getByTestId('router-route-field-input-router_1'), {
      target: { value: 'verdict' },
    });
    current = onChange.mock.calls[1]?.[0] ?? current;
    expect('Router' in current.kind && current.kind.Router.route_field).toBe(
      'verdict',
    );
    rerender(<RouterEditor node={current} onChange={onChange} />);

    fireEvent.click(screen.getByTestId('router-add-branch-router_1'));
    current = onChange.mock.calls[2]?.[0] ?? current;
    expect('Router' in current.kind && current.kind.Router.routes).toHaveLength(
      1,
    );
    expect(current.outputs.map((port) => port.id)).toEqual(['branch_1']);
    rerender(<RouterEditor node={current} onChange={onChange} />);

    fireEvent.change(screen.getByTestId('router-branch-label-branch_1'), {
      target: { value: 'Approved' },
    });
    current = onChange.mock.calls[3]?.[0] ?? current;
    rerender(<RouterEditor node={current} onChange={onChange} />);

    fireEvent.change(screen.getByTestId('router-branch-when-branch_1'), {
      target: { value: '== "approve"' },
    });
    current = onChange.mock.calls[4]?.[0] ?? current;
    rerender(<RouterEditor node={current} onChange={onChange} />);

    fireEvent.click(screen.getByTestId('router-add-branch-router_1'));
    current = onChange.mock.calls[5]?.[0] ?? current;
    rerender(<RouterEditor node={current} onChange={onChange} />);

    fireEvent.click(screen.getByTestId('router-branch-default-branch_2'));
    current = onChange.mock.calls[6]?.[0] ?? current;
    expect(current.outputs).toEqual(createDefaultPortsForKind(current.kind).outputs);
    expect(current.outputs.map((port) => port.label)).toEqual([
      'Approved',
      'Branch 2',
    ]);
    rerender(<RouterEditor node={current} onChange={onChange} />);

    const { container: cardContainer, unmount: unmountCard } = renderInReactFlow(
      <RouterCard node={current} selected={false} runtime={undefined} />,
    );
    expect(screen.getByTestId('router-route-field-router_1').textContent).toBe(
      'field: verdict',
    );
    expect(screen.getByTestId('router-branch-count-router_1').textContent).toBe(
      '2 out',
    );
    expect(
      screen.getByTestId('router-card-branch-router_1-branch_1').textContent,
    ).toContain('== "approve"');
    expect(
      screen.getByTestId('router-card-branch-router_1-branch_2').textContent,
    ).toContain('default');
    expect(cardContainer.querySelector('[data-handleid="branch_1"]')).not.toBeNull();
    expect(cardContainer.querySelector('[data-handleid="branch_2"]')).not.toBeNull();
    expect(cardContainer.textContent).not.toContain('Can talk');
    unmountCard();

    fireEvent.click(screen.getByTestId('router-remove-branch-branch_1'));
    const afterRemove = onChange.mock.calls[7]?.[0];
    expect(afterRemove?.outputs.map((port) => port.id)).toEqual(['branch_2']);
    unmount();
  });

  it('NodeCardShell and AgentNodeCard render disabled greyed surface + Disabled badge across ui_meta and Agent overrides', () => {
    const baseAgent = agentNodePlugin.createDefaultNode('agent_dis', {
      x: 0,
      y: 0,
    });
    const AgentCardComp = agentNodePlugin.CardComponent;

    const disabledViaUiMeta: FlowNode = {
      ...baseAgent,
      id: 'agent_dis_ui',
      label: 'Disabled UI',
      ui_meta: { enabled: false },
    };
    const { unmount: unmountUi } = renderInReactFlow(
      <AgentCardComp node={disabledViaUiMeta} selected={false} runtime={undefined} />,
    );
    const uiCard = screen.getByTestId('node-card-agent_dis_ui');
    expect(uiCard.getAttribute('data-disabled')).toBe('true');
    expect(uiCard.className).toContain('opacity-60');
    expect(uiCard.className).toContain('bg-muted/60');
    expect(uiCard.className).toContain('border-dashed');
    expect(
      screen.getByTestId('node-card-disabled-badge-agent_dis_ui').textContent,
    ).toBe('Disabled');
    unmountUi();

    const disabledViaOverride: FlowNode = {
      ...baseAgent,
      id: 'agent_dis_ovr',
      label: 'Disabled Override',
      kind: {
        Agent: {
          agent_id: 'agt_dev',
          overrides: { enabled: false },
          output_globs: [],
        },
      },
    };
    const { unmount: unmountOvr } = renderInReactFlow(
      <AgentCardComp node={disabledViaOverride} selected={false} runtime={undefined} />,
    );
    expect(
      screen.getByTestId('node-card-disabled-badge-agent_dis_ovr').textContent,
    ).toBe('Disabled');
    unmountOvr();
  });

  it('resolveZoomDetailTier and NodeCardShell 3-tier zoom LOD render far, middle, and near detail levels', () => {
    expect(resolveZoomDetailTier(0.35)).toBe('far');
    expect(resolveZoomDetailTier(0.54)).toBe('far');
    expect(resolveZoomDetailTier(0.55)).toBe('middle');
    expect(resolveZoomDetailTier(0.89)).toBe('middle');
    expect(resolveZoomDetailTier(0.9)).toBe('near');
    expect(resolveZoomDetailTier(1.25)).toBe('near');

    const tiers: readonly ZoomDetailTier[] = ['far', 'middle', 'near'];
    const ports = createDefaultPortsForKind({
      Router: { route_field: 'verdict', routes: [] },
    });

    for (const tier of tiers) {
      const { container, unmount } = renderInReactFlow(
        <NodeCardShell
          nodeId="lod_node"
          title="LOD Card"
          kindLabel="Router"
          kindBadgeTone="accent"
          accentClass="border-border"
          icon={<GitFork className="h-3 w-3" aria-hidden="true" />}
          selected={false}
          runtime={undefined}
          inputs={ports.inputs}
          outputs={ports.outputs}
          zoomTier={tier}
          headerRight={<span data-testid="lod-header-right">1 out</span>}
          middleSlot={<span data-testid="lod-middle-pill">field: verdict</span>}
          footerSlot={<span data-testid="lod-footer">Footer chips</span>}
        >
          <p data-testid="lod-extended-body">Extended node description</p>
        </NodeCardShell>,
      );

      const card = screen.getByTestId('node-card-lod_node');
      expect(card.getAttribute('data-zoom-tier')).toBe(tier);
      expect(card.textContent).toContain('LOD Card');
      expect(screen.getByTestId('node-status-dot-lod_node')).toBeTruthy();
      expect(container.querySelector('[data-handleid="in"]')).not.toBeNull();
      expect(container.querySelector('[data-handleid="out"]')).not.toBeNull();

      if (tier === 'far') {
        expect(screen.queryByTestId('lod-header-right')).toBeNull();
        expect(screen.queryByTestId('lod-middle-pill')).toBeNull();
        expect(screen.queryByTestId('lod-extended-body')).toBeNull();
        expect(screen.queryByTestId('lod-footer')).toBeNull();
      } else if (tier === 'middle') {
        expect(screen.getByTestId('lod-header-right')).toBeTruthy();
        expect(screen.getByTestId('lod-middle-pill')).toBeTruthy();
        expect(screen.queryByTestId('lod-extended-body')).toBeNull();
        expect(screen.queryByTestId('lod-footer')).toBeNull();
      } else {
        expect(screen.getByTestId('lod-header-right')).toBeTruthy();
        expect(screen.getByTestId('lod-extended-body')).toBeTruthy();
        expect(screen.getByTestId('lod-footer')).toBeTruthy();
      }

      unmount();
    }
  });

  it('registers codeNodePlugin, renders </>, runner, output pill, unreviewed badge, handoff ports and the In chip it is given', () => {
    const registry = createPluginRegistry(STARTER_NODE_PLUGINS, []);
    expect(registry.nodes.Code).toBe(codeNodePlugin);
    const CodeCard = codeNodePlugin.CardComponent;

    const pyNode = codeNodePlugin.createDefaultNode('code_py', { x: 40, y: 80 });
    expect('Code' in pyNode.kind).toBe(true);
    if ('Code' in pyNode.kind) {
      pyNode.kind.Code.output_kind = 'Verdict';
      pyNode.kind.Code.reviewed = false;
    }

    const { container } = renderInReactFlow(
      <CodeCard
        node={pyNode}
        selected={false}
        runtime={undefined}
        footerSlot={<span>⇥ In</span>}
      />,
    );

    const card = screen.getByTestId('node-card-code_py');
    expect(card.textContent).toContain('</>');
    // A new node is Python text started with python3, not uv.
    if ('Code' in pyNode.kind) expect(pyNode.kind.Code.program?.runner).toBe('Python');
    expect(screen.getByTestId('code-node-runner-badge-code_py').textContent).toBe('Python');
    expect(screen.getByTestId('code-node-program-code_py').textContent).toBe('Written here');
    expect(screen.getByTestId('code-node-latency-code_py').textContent).toBe('Stops after 5 min');
    expect(screen.getByTestId('code-node-output-pill-code_py').textContent).toBe('verdict');
    expect(screen.getByTestId('code-node-unreviewed-badge-code_py').textContent).toContain('Unreviewed');
    expect(screen.getByTestId('node-card-disabled-badge-code_py').textContent).toBe('Disabled');
    expect(card.textContent).toContain('⇥ In');
    expect(container.querySelector('[data-handleid="workspace"]')).not.toBeNull();
    expect(container.querySelector('[data-handleid="result"]')).not.toBeNull();

    const shellNode: FlowNode = {
      ...pyNode,
      id: 'code_sh',
      label: 'Lint Check',
      kind: { Code: { language: 'Shell', script: 'echo ok', output_kind: 'Cards', reviewed: true } },
    };
    renderInReactFlow(<CodeCard node={shellNode} selected runtime={undefined} />);
    // No runner: started by its language, as before.
    expect(screen.getByTestId('code-node-runner-badge-code_sh').textContent).toBe('Shell');
    expect(screen.getByTestId('code-node-output-pill-code_sh').textContent).toBe('cards');
    expect(screen.queryByTestId('code-node-unreviewed-badge-code_sh')).toBeNull();
  });

  it('shows the program file, its runner and the time line while a round runs, with a fixed clock', () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date('2027-01-01T10:00:00Z'));
    try {
      const now = Date.now();
      const base = codeNodePlugin.createDefaultNode('code_file', { x: 0, y: 0 });
      const node: FlowNode = {
        ...base,
        kind: { Code: { language: 'Python', script: '', output_kind: 'Data', reviewed: true, timeout_secs: 60, program: { file: 'scripts/loop.mjs', runner: 'Node' } } },
      };
      const CodeCard = codeNodePlugin.CardComponent;
      const runtime: NodeRuntimeState = {
        nodeId: 'code_file', status: 'Running', iteration: 3, tokenUsage: { input_tokens: 0, output_tokens: 0 }, quotaStatus: 'Healthy',
        breakReason: null, outputs: {}, logAsset: null, error: null, startedAtMs: now - 2_000,
      };
      const { rerender } = renderInReactFlow(<CodeCard node={node} selected={false} runtime={runtime} codeTiming={{ maxRounds: 7 }} />);
      expect(screen.getByTestId('code-node-program-code_file').textContent).toBe('scripts/loop.mjs');
      expect(screen.getByTestId('code-node-runner-badge-code_file').textContent).toBe('Node');
      const line = screen.getByTestId('code-node-latency-code_file');
      expect(line.className).toContain('tabular-nums');
      // The editor has no history of the project: the live clock and when the round is stopped.
      expect(line.textContent).toBe('0:02 · stops after 60 s');

      // Ended: how long the round took.
      rerender(<ReactFlowProvider><CodeCard node={node} selected={false} runtime={{ ...runtime, status: 'Succeeded', lastMs: 3_200 }} /></ReactFlowProvider>);
      expect(screen.getByTestId('code-node-latency-code_file').textContent).toBe('Took 3.2s');
    } finally {
      vi.useRealTimers();
    }
  });

  it('shows the Stops YOLO switch only on a review adviser, defaults on when absent, and calls onStopsYoloChange', () => {
    const ConfigEditor = agentNodePlugin.ConfigEditorComponent;
    expect(ConfigEditor).toBeDefined();
    if (ConfigEditor === undefined) return;

    const node = agentNodePlugin.createDefaultNode('adviser_node', { x: 0, y: 0 });
    const onChange = vi.fn<(updated: FlowNode) => void>();
    const onStopsYoloChange = vi.fn<(stops: boolean) => void>();

    // Non-adviser: switch is absent.
    const { rerender } = render(
      <ConfigEditor node={node} onChange={onChange} isReviewAdviser={false} onStopsYoloChange={onStopsYoloChange} />,
    );
    expect(screen.queryByTestId('agent-node-stops-yolo-switch')).toBeNull();

    // Adviser with stops_yolo absent: switch is rendered and defaults to on.
    rerender(
      <ConfigEditor node={node} onChange={onChange} isReviewAdviser={true} onStopsYoloChange={onStopsYoloChange} />,
    );
    const toggle = screen.getByRole<HTMLInputElement>('switch', { name: 'Stops YOLO when it rejects' });
    expect(toggle.checked).toBe(true);
    expect(toggle.getAttribute('aria-checked')).toBe('true');
    const describedById = toggle.getAttribute('aria-describedby');
    expect(describedById).toBeTruthy();
    expect(document.getElementById(describedById ?? '')?.textContent).toContain('YOLO');

    fireEvent.click(toggle);
    expect(onStopsYoloChange).toHaveBeenCalledWith(false);
    expect(onChange).not.toHaveBeenCalled();

    // Adviser with stops_yolo=false renders off and toggles back on.
    const softNode: FlowNode = { ...node, ui_meta: { ...(node.ui_meta ?? {}), stops_yolo: false } };
    rerender(
      <ConfigEditor node={softNode} onChange={onChange} isReviewAdviser={true} onStopsYoloChange={onStopsYoloChange} />,
    );
    const softToggle = screen.getByRole<HTMLInputElement>('switch', { name: 'Stops YOLO when it rejects' });
    expect(softToggle.checked).toBe(false);
    fireEvent.click(softToggle);
    expect(onStopsYoloChange).toHaveBeenCalledWith(true);
  });
});
