import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type {
  AgentCategory,
  AgentConfigFile,
  AgentProfile,
  FlowConfigFile,
  FlowGraph,
  FlowNode,
  HarnessOverview,
  PluginListEntry,
  PluginState,
  Project,
  ProjectAgentOverridesResponse,
  UpsertProjectAgentOverridesRequest,
} from '@prometheon/contracts';
import {
  agentConfigFileToProfile,
  useOverridesStore,
  usePluginsStore,
} from '@prometheon/domain';
import type { OverridesApiClient } from '@prometheon/domain';
import { AgentProfileForm } from '@prometheon/nodes';
import { createDefaultPluginRegistry } from '../registry';
import { LazyInspectorHost } from '../LazyInspectorHost';
import { FlowImportModal } from '../flows/FlowImportModal';
import { NewSessionModal } from '../session/NewSessionModal';
import {
  ProjectAgentsOverridesView,
  deriveActivePluginGrants,
} from '../workspace/ProjectAgentsOverridesView';

const HARNESS: HarnessOverview = {
  descriptor: {
    harness_id: 'ClaudeCode',
    harness_class: 'ClaudeCodeHarness',
    display_name: 'Claude Code',
    binary_name: 'claude',
    default_model: 'claude-sonnet-4-6',
    models: [{ id: 'claude-sonnet-4-6', label: 'Sonnet 4.6', efforts: ['medium', 'high'] }],
    commands: [],
    capabilities: { mcp: true, resume: true, local_model_server: false },
  },
  detection: { harness_id: 'ClaudeCode', installed: true, version: '1.0.0', resolved_path: '/usr/bin/claude', login: 'signed_in' },
};

function makePlugin(state: PluginState, trustGrants: string[], manifestGrants: string[] = []): PluginListEntry {
  return {
    manifest: {
      schema_version: 2,
      plugin_id: 'test-plugin',
      name: 'Test Plugin',
      version: '1.0.0',
      description: 'Test',
      capabilities: ['mcp_tools'],
      env_names: [],
      settings_schema: [],
      permissions: { runs: ['node'], reads_env: [], writes: [], network_hosts: [], uses_grants: manifestGrants },
    },
    state,
    compatibility: { status: 'compatible' },
    trust_review: {
      runs: ['node'],
      reads_env: [],
      writes: [],
      network_hosts: [],
      uses_grants: trustGrants,
      spends_quota: false,
      script_files: [],
    },
    review_hash: 'hash_1',
    env: [],
  };
}

function makeAgent(id = 'agt_dev', category: AgentCategory = 'Dev'): AgentProfile {
  return {
    id,
    project_id: 'prj_1',
    name: 'Engineer',
    role: 'Builder',
    avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness',
      provider: 'ClaudeCode',
      model: 'claude-sonnet-4-6',
      effort: 'high',
      system_prompt: 'System',
      main_prompt: 'Build',
      tools: { read: true, edit: true, shell: false, web: false, library_item_ids: [] },
    },
    output_contract: { kind: 'text', expected_files: [] },
    budgets: { timeout_secs: 600, max_turns: null, max_consults: null },
    ui_meta: {
      category,
      archived: false,
      icon_glyph: 'EN',
      icon_color: null,
      brain_write: false,
      stop_on_repeat: true,
      fallback_models: [],
      fallback_when_judging: false,
      quota_windows: [],
    },
    created_at_utc_ms: 1,
    updated_at_utc_ms: 1,
  };
}

function makeCodeNode(brainWrite?: boolean, knowledgeEnabled?: boolean): FlowNode {
  return {
    id: 'code_1',
    label: 'Lint Check',
    position: { x: 0, y: 0 },
    kind: {
      Code: {
        language: 'Python',
        script: 'print("{}")',
        output_kind: 'Text',
        writes_code: false,
        timeout_secs: 60,
        env_names: [],
        reviewed: true,
      },
    },
    inputs: [],
    outputs: [],
    ...(brainWrite !== undefined || knowledgeEnabled !== undefined
      ? {
          ui_meta: {
            override_patch: {
              ...(brainWrite !== undefined ? { brain_write: brainWrite } : {}),
              ...(knowledgeEnabled !== undefined ? { knowledge_enabled: knowledgeEnabled } : {}),
            },
          },
        }
      : {}),
  };
}

describe('Brain & knowledge plugin grant toggles (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    usePluginsStore.setState({ installed: [], available: [], loaded: true, error: null, copyFailures: null });
    useOverridesStore.setState({ byProjectId: {}, loading: false, error: null, conflictMessage: null });
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('defaults brain_write to false for every agent category in agentConfigFileToProfile (HC1)', () => {
    const categories: readonly AgentCategory[] = ['Dev', 'Product', 'Qa', 'Research', 'Artist', 'Writer', 'Cli', 'None'];
    for (const category of categories) {
      const cfg: AgentConfigFile = {
        schema_version: 1,
        agent_id: `agt_${category.toLowerCase()}`,
        name: `${category} Agent`,
        role: category,
        category,
        harness_class: 'ClaudeCodeHarness',
        provider: 'ClaudeCode',
        model: 'claude-sonnet-4-6',
        system_prompt: '',
        main_prompt: '',
        output_contract: { kind: 'text', expected_files: [] },
        tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] },
        fallback_models: [],
        fallback_when_judging: false,
        capabilities: [],
        budgets: { timeout_secs: 300, max_turns: null, max_consults: null },
      };
      expect(agentConfigFileToProfile(cfg, 100).ui_meta?.brain_write).toBe(false);
    }
  });

  it('derives active grants strictly from enabled plugins (off/absent hide toggles)', () => {
    expect(deriveActivePluginGrants([])).toEqual({ brainWrite: false, knowledgeEnabled: false });
    expect(deriveActivePluginGrants([makePlugin('off', ['brain_write', 'knowledge_enabled'])])).toEqual({
      brainWrite: false,
      knowledgeEnabled: false,
    });
    expect(deriveActivePluginGrants([makePlugin('needs_approval', ['brain_write'])])).toEqual({
      brainWrite: false,
      knowledgeEnabled: false,
    });
    expect(deriveActivePluginGrants([makePlugin('on', ['brain_write'])])).toEqual({
      brainWrite: true,
      knowledgeEnabled: false,
    });
    expect(deriveActivePluginGrants([makePlugin('on', [], ['knowledge_enabled'])])).toEqual({
      brainWrite: false,
      knowledgeEnabled: true,
    });
  });

  it('gates AgentProfileForm toggles on canvas props, defaults off/on, shows provenance and resets', () => {
    const onSubmit = vi.fn();
    const { rerender } = render(
      <AgentProfileForm
        initialAgent={makeAgent()}
        harnesses={[HARNESS]}
        existingAgents={[makeAgent()]}
        onSubmit={onSubmit}
        onCancel={vi.fn()}
      />,
    );
    expect(screen.queryByLabelText('May write to the Brain')).toBeNull();
    expect(screen.queryByLabelText('Project knowledge')).toBeNull();

    const onKnowledgeEnabledChange = vi.fn();
    rerender(
      <AgentProfileForm
        initialAgent={makeAgent()}
        harnesses={[HARNESS]}
        existingAgents={[makeAgent()]}
        showBrainWriteGrant={true}
        showKnowledgeGrant={true}
        onKnowledgeEnabledChange={onKnowledgeEnabledChange}
        onSubmit={onSubmit}
        onCancel={vi.fn()}
      />,
    );
    const bw = screen.getByTestId<HTMLInputElement>('agent-brain-write-toggle');
    const kn = screen.getByTestId<HTMLInputElement>('agent-knowledge-enabled-toggle');
    expect(bw.checked).toBe(false);
    expect(kn.checked).toBe(true);
    expect(screen.getByTestId('agent-brain-write-provenance').textContent).toBe('Default');
    expect(screen.getByTestId('agent-knowledge-enabled-provenance').textContent).toBe('Default');

    fireEvent.click(bw);
    fireEvent.click(kn);
    expect(bw.checked).toBe(true);
    expect(kn.checked).toBe(false);
    expect(screen.getByTestId('agent-brain-write-provenance').textContent).toBe('Agent');
    expect(screen.getByTestId('agent-knowledge-enabled-provenance').textContent).toBe('Agent');

    fireEvent.click(screen.getByTestId('agent-brain-write-reset'));
    fireEvent.click(screen.getByTestId('agent-knowledge-enabled-reset'));
    expect(bw.checked).toBe(false);
    expect(kn.checked).toBe(true);
    expect(screen.queryByTestId('agent-brain-write-reset')).toBeNull();
  });

  it('passes grant flags from LazyInspectorHost to CodeNodeInspector with provenance and reset', async () => {
    const registry = createDefaultPluginRegistry();
    let currentNode = makeCodeNode();
    const onUpdateNode = vi.fn((updated: FlowNode) => {
      currentNode = updated;
    });

    // Disabled plugin -> hidden
    usePluginsStore.setState({ installed: [makePlugin('off', ['brain_write', 'knowledge_enabled'])] });
    const { rerender } = render(
      <LazyInspectorHost
        node={currentNode}
        registry={registry}
        apiBaseUrl=""
        onClose={vi.fn()}
        onUpdateNode={onUpdateNode}
      />,
    );
    await screen.findByTestId('code-node-inspector');
    expect(screen.queryByTestId('code-node-grants-panel')).toBeNull();

    // Enabled plugin -> shown with defaults off / on
    act(() => {
      usePluginsStore.setState({ installed: [makePlugin('on', ['brain_write', 'knowledge_enabled'])] });
    });
    rerender(
      <LazyInspectorHost
        node={currentNode}
        registry={registry}
        apiBaseUrl=""
        onClose={vi.fn()}
        onUpdateNode={onUpdateNode}
      />,
    );
    const bw = await screen.findByTestId<HTMLInputElement>('code-node-brain-write-toggle');
    const kn = screen.getByTestId<HTMLInputElement>('code-node-knowledge-enabled-toggle');
    expect(bw.checked).toBe(false);
    expect(kn.checked).toBe(true);
    expect(screen.getByTestId('code-node-brain-write-provenance').textContent).toBe('Default');

    fireEvent.click(bw);
    expect(currentNode.ui_meta?.override_patch?.brain_write).toBe(true);
    rerender(
      <LazyInspectorHost
        node={currentNode}
        registry={registry}
        apiBaseUrl=""
        onClose={vi.fn()}
        onUpdateNode={onUpdateNode}
      />,
    );
    expect(screen.getByTestId('code-node-brain-write-provenance').textContent).toBe('Flow node');
    fireEvent.click(screen.getByTestId('code-node-brain-write-reset'));
    expect(currentNode.ui_meta?.override_patch).toBeNull();
  });

  it('renders grant toggles with layer provenance and one-click reset in ProjectAgentsOverridesView only while enabled', async () => {
    const agent = makeAgent();
    let state: ProjectAgentOverridesResponse = {
      all_agents: {
        scope_key: '__all__',
        agent_id: null,
        override_patch: { knowledge_enabled: false },
        revision: 1,
        updated_at_utc_ms: 1,
      },
      agent_overrides: [
        {
          scope_key: agent.id,
          agent_id: agent.id,
          override_patch: { brain_write: true },
          revision: 2,
          updated_at_utc_ms: 2,
        },
      ],
      resolved_agents: [],
    };
    const upsertSpy = vi.fn<OverridesApiClient['upsertProjectAgentOverrides']>(
      async (_pid, req: UpsertProjectAgentOverridesRequest) => {
        for (const u of req.updates) {
          if (u.agent_id != null) {
            state = {
              ...state,
              agent_overrides: Object.keys(u.override_patch).length === 0
                ? []
                : [{ scope_key: u.agent_id, agent_id: u.agent_id, override_patch: u.override_patch, revision: 3, updated_at_utc_ms: 3 }],
            };
          }
        }
        return state;
      },
    );
    const getSpy = vi.fn(async () => state);
    const client: OverridesApiClient = {
      getProjectAgentOverrides: getSpy,
      upsertProjectAgentOverrides: upsertSpy,
      getResolvedAgentSettings: vi.fn(),
      predictDisabledEffects: vi.fn(async () => []),
    };

    // Absent plugin -> hidden
    const { rerender } = render(
      <ProjectAgentsOverridesView
        projectId="prj_1"
        agents={[agent]}
        harnesses={[HARNESS]}
        overridesClient={client}
        showLibraryPanel={false}
      />,
    );
    await waitFor(() => { expect(getSpy).toHaveBeenCalled(); });
    expect(screen.queryByTestId(`override-brain-write-toggle-${agent.id}`)).toBeNull();
    expect(screen.queryByTestId(`override-knowledge-enabled-toggle-${agent.id}`)).toBeNull();

    // Enabled plugin -> visible with provenance & reset
    act(() => {
      usePluginsStore.setState({ installed: [makePlugin('on', ['brain_write', 'knowledge_enabled'])] });
    });
    rerender(
      <ProjectAgentsOverridesView
        projectId="prj_1"
        agents={[agent]}
        harnesses={[HARNESS]}
        overridesClient={client}
        showLibraryPanel={false}
      />,
    );
    const agentBw = await screen.findByTestId<HTMLInputElement>(`override-brain-write-toggle-${agent.id}`);
    const agentKn = screen.getByTestId<HTMLInputElement>(`override-knowledge-enabled-toggle-${agent.id}`);
    expect(agentBw.checked).toBe(true);
    expect(agentKn.checked).toBe(false);
    expect(screen.getByTestId(`override-brain-write-provenance-${agent.id}`).textContent).toBe('Project');
    expect(screen.getByTestId(`override-knowledge-enabled-provenance-${agent.id}`).textContent).toBe('All agents');

    fireEvent.click(screen.getByTestId(`override-brain-write-reset-${agent.id}`));
    await waitFor(() => {
      expect(upsertSpy).toHaveBeenCalledWith('prj_1', {
        updates: [{ agent_id: agent.id, override_patch: {}, expected_revision: 2, replace: true }],
      });
    });
  });

  it('shows grant toggles with Session provenance and reset in NewSessionModal only while enabled', () => {
    const project: Project = {
      id: 'prj_1',
      name: 'Demo',
      description: '',
      root_path: '/tmp/demo',
      asset_output_subdir: 'assets',
      linked_folders: [],
      core_instruction: '',
      created_at_utc_ms: 1,
      updated_at_utc_ms: 1,
    };
    const agent = makeAgent();
    const flow: FlowGraph = {
      id: 'flw_1',
      name: 'Build Flow',
      description: '',
      nodes: [
        { id: 'start', label: 'Start', position: { x: 0, y: 0 }, kind: { Start: {} }, inputs: [], outputs: [] },
        {
          id: 'agt_node_1',
          label: 'Engineer',
          position: { x: 100, y: 0 },
          kind: { Agent: { agent_id: agent.id, output_globs: [] } },
          inputs: [],
          outputs: [],
        },
        { id: 'end', label: 'End', position: { x: 200, y: 0 }, kind: { End: {} }, inputs: [], outputs: [] },
      ],
      edges: [],
    };
    const { rerender } = render(
      <NewSessionModal
        isOpen={true}
        projects={[project]}
        defaultProjectId={project.id}
        agents={[agent]}
        flows={[flow]}
        onClose={vi.fn()}
        onCreated={vi.fn()}
      />,
    );
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: flow.id } });
    fireEvent.click(screen.getByTestId('new-session-change-toggle'));
    expect(screen.queryByTestId('new-session-node-brain-write-agt_node_1')).toBeNull();

    act(() => {
      usePluginsStore.setState({ installed: [makePlugin('on', ['brain_write', 'knowledge_enabled'])] });
    });
    rerender(
      <NewSessionModal
        isOpen={true}
        projects={[project]}
        defaultProjectId={project.id}
        agents={[agent]}
        flows={[flow]}
        onClose={vi.fn()}
        onCreated={vi.fn()}
      />,
    );
    const bw = screen.getByTestId<HTMLInputElement>('new-session-node-brain-write-agt_node_1');
    const kn = screen.getByTestId<HTMLInputElement>('new-session-node-knowledge-agt_node_1');
    expect(bw.checked).toBe(false);
    expect(kn.checked).toBe(true);
    expect(screen.getByTestId('new-session-node-brain-write-provenance-agt_node_1').textContent).toBe('Agent');

    fireEvent.click(bw);
    expect(bw.checked).toBe(true);
    expect(screen.getByTestId('new-session-node-brain-write-provenance-agt_node_1').textContent).toBe('Session');
    fireEvent.click(screen.getByTestId('new-session-node-brain-write-reset-agt_node_1'));
    expect(bw.checked).toBe(false);
    expect(screen.getByTestId('new-session-node-brain-write-provenance-agt_node_1').textContent).toBe('Agent');
  });

  it('keeps FlowImportModal asking before granting requested brain_write', async () => {
    const flowConfig: FlowConfigFile = {
      schema_version: 1,
      flow_id: 'flw_imported_brain',
      name: 'Imported Brain Flow',
      description: 'Requests brain_write',
      engine_class: 'TurnRoundFlowEngine',
      is_template: false,
      start_node: { node_id: 'start_1', label: 'Start', position: { x: 0, y: 0 } },
      end_node: { node_id: 'end_1', label: 'End', position: { x: 400, y: 0 } },
      turns: [{ id: 'step_1', order_index: 1, title: 'Step 1', description: 'Step 1', output_name: 'out', output_kind: 'Text' }],
      inputs: [],
      loops: [],
      agents: [
        {
          node_id: 'writer_1',
          label: 'Brain Writer',
          turn_id: 'step_1',
          position: { x: 200, y: 0 },
          output_globs: [],
          overrides: { brain_write: true },
        },
      ],
      connections: [{ id: 'e1', from_node: 'start_1', from_port: 'out', to_node: 'writer_1', to_port: 'prompt', kind: 'Forward', interaction: 'OutputHandoff' }],
    };
    const onOpenFlowInEditor = vi.fn<(flow: FlowGraph) => void>();
    const onImportValidatedFlow = vi.fn((_cfg: FlowConfigFile, graph: FlowGraph) => ({
      flow: graph,
      quarantine: {
        unreviewed_code_node_ids: [],
        requested_brain_write_node_ids: ['writer_1'],
        required_env_names: [],
        unresolved_agent_names: [],
      },
    }));
    render(
      <FlowImportModal
        isOpen={true}
        onClose={vi.fn()}
        onImportValidatedFlow={onImportValidatedFlow}
        onOpenFlowInEditor={onOpenFlowInEditor}
      />,
    );
    fireEvent.change(screen.getByTestId('flow-import-json-textarea'), {
      target: { value: JSON.stringify(flowConfig) },
    });
    fireEvent.click(screen.getByTestId('flow-import-submit'));

    const checkbox = await screen.findByTestId<HTMLInputElement>('quarantine-brain-write-checkbox-writer_1');
    expect(checkbox.checked).toBe(false);
    fireEvent.click(screen.getByTestId('quarantine-review-in-flow'));
    expect(onOpenFlowInEditor).toHaveBeenCalledTimes(1);
    const openedFlow = onOpenFlowInEditor.mock.calls[0]?.[0];
    const openedNode = openedFlow?.nodes.find((n) => n.id === 'writer_1');
    expect(openedNode !== undefined && 'Agent' in openedNode.kind && openedNode.kind.Agent.overrides?.brain_write).toBe(false);
  });
});
