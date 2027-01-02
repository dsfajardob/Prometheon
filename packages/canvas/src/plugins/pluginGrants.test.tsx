import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import {
  activePluginSwitches,
  type AgentCategory,
  type AgentConfigFile,
  type AgentProfile,
  type FlowConfigFile,
  type FlowGraph,
  type FlowNode,
  type HarnessOverview,
  type PluginAgentSwitchDef,
  type PluginListEntry,
  type PluginState,
  type Project,
  type ProjectAgentOverridesResponse,
  type UpsertProjectAgentOverridesRequest,
} from '@prometheon/contracts';
import {
  agentConfigFileToProfile,
  parseAndValidateAgentConfigJson,
  useOverridesStore,
  usePluginsStore,
} from '@prometheon/domain';
import type { HarnessConfigApiClient, OverridesApiClient } from '@prometheon/domain';
import { AgentProfileForm } from '@prometheon/nodes';
import { createDefaultPluginRegistry } from '../registry';
import { LazyInspectorHost } from '../LazyInspectorHost';
import { FlowImportModal } from '../flows/FlowImportModal';
import { NewSessionModal } from '../session/NewSessionModal';
import { AgentsTab } from '../workspace/AgentsTab';
import { ProjectAgentsOverridesView } from '../workspace/ProjectAgentsOverridesView';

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
  detection: {
    harness_id: 'ClaudeCode',
    installed: true,
    version: '1.0.0',
    resolved_path: '/usr/bin/claude',
    login: 'signed_in',
  },
};

const SAVE_NOTES_SWITCH: PluginAgentSwitchDef = {
  id: 'save_notes',
  label: 'May save notes',
  description: 'Allows saving new notes in the plugin store.',
  default_on: false,
  writes: true,
};

const USE_NOTES_SWITCH: PluginAgentSwitchDef = {
  id: 'use_notes',
  label: 'Read notes',
  description: 'Allows reading existing notes from the plugin store.',
  default_on: true,
  writes: false,
};

function makePlugin(
  state: PluginState,
  switches: readonly PluginAgentSwitchDef[] = [SAVE_NOTES_SWITCH, USE_NOTES_SWITCH],
  pluginId = 'notes',
): PluginListEntry {
  return {
    manifest: {
      schema_version: 2,
      plugin_id: pluginId,
      name: 'Notes Plugin',
      version: '1.0.0',
      description: 'Test notes plugin',
      capabilities: ['mcp_tools'],
      env_names: [],
      settings_schema: [],
      contributes: {
        agent_switches: [...switches],
      },
      permissions: { runs: ['node'], reads_env: [], writes: [], network_hosts: [], uses_grants: [] },
    },
    state,
    compatibility: { status: 'compatible' },
    trust_review: {
      runs: ['node'],
      reads_env: [],
      writes: [],
      network_hosts: [],
      uses_grants: [],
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
      stop_on_repeat: true,
      fallback_models: [],
      fallback_when_judging: false,
      quota_windows: [],
    },
    created_at_utc_ms: 1,
    updated_at_utc_ms: 1,
  };
}

function makeCodeNode(switches?: Record<string, boolean>): FlowNode {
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
    ...(switches !== undefined
      ? {
          ui_meta: {
            override_patch: {
              plugins: { notes: { switches } },
            },
          },
        }
      : {}),
  };
}

describe('Plugin-declared agent switches (1440x900)', () => {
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

  it('preserves plugins.switches through agentConfigFileToProfile with none set by default', () => {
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
      expect(agentConfigFileToProfile(cfg, 100).ui_meta?.plugins).toBeUndefined();
    }
  });

  it('derives active switches strictly from enabled plugins (off/needs_approval hide switches)', () => {
    expect(activePluginSwitches([])).toEqual([]);
    expect(activePluginSwitches([makePlugin('off')])).toEqual([]);
    expect(activePluginSwitches([makePlugin('needs_approval')])).toEqual([]);
    const active = activePluginSwitches([makePlugin('on')]);
    expect(active.map((o) => `${o.pluginId}:${o.switchDef.id}`)).toEqual(['notes:save_notes', 'notes:use_notes']);
  });

  it('gates AgentProfileForm switches on active pluginSwitches, defaults off/on, shows provenance, resets, and submits ui_meta.plugins', () => {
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
    expect(screen.queryByTestId('agent-plugin-switches-section')).toBeNull();

    const switches = activePluginSwitches([makePlugin('on')]);
    rerender(
      <AgentProfileForm
        initialAgent={makeAgent()}
        harnesses={[HARNESS]}
        existingAgents={[makeAgent()]}
        pluginSwitches={switches}
        onSubmit={onSubmit}
        onCancel={vi.fn()}
      />,
    );
    const saveToggle = screen.getByTestId<HTMLInputElement>('agent-switch-toggle-notes-save_notes');
    const useToggle = screen.getByTestId<HTMLInputElement>('agent-switch-toggle-notes-use_notes');
    expect(saveToggle.checked).toBe(false);
    expect(useToggle.checked).toBe(true);
    expect(screen.getByTestId('agent-switch-provenance-notes-save_notes').textContent).toBe('Default');
    expect(screen.getByTestId('agent-switch-provenance-notes-use_notes').textContent).toBe('Default');

    fireEvent.click(saveToggle);
    fireEvent.click(useToggle);
    expect(saveToggle.checked).toBe(true);
    expect(useToggle.checked).toBe(false);
    expect(screen.getByTestId('agent-switch-provenance-notes-save_notes').textContent).toBe('Agent');
    expect(screen.getByTestId('agent-switch-provenance-notes-use_notes').textContent).toBe('Agent');

    fireEvent.submit(screen.getByTestId('agent-profile-form'));
    expect(onSubmit).toHaveBeenCalledTimes(1);
    expect(onSubmit.mock.calls[0]?.[0]).toMatchObject({
      ui_meta: {
        plugins: {
          notes: { switches: { save_notes: true, use_notes: false } },
        },
      },
    });

    fireEvent.click(screen.getByTestId('agent-switch-reset-notes-save_notes'));
    fireEvent.click(screen.getByTestId('agent-switch-reset-notes-use_notes'));
    expect(saveToggle.checked).toBe(false);
    expect(useToggle.checked).toBe(true);
    expect(screen.queryByTestId('agent-switch-reset-notes-save_notes')).toBeNull();
  });

  it('passes active plugin switches from LazyInspectorHost to CodeNodeInspector with provenance and reset', async () => {
    const registry = createDefaultPluginRegistry();
    let currentNode = makeCodeNode();
    const onUpdateNode = vi.fn((updated: FlowNode) => {
      currentNode = updated;
    });

    // Disabled plugin -> hidden
    usePluginsStore.setState({ installed: [makePlugin('off')] });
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
    expect(screen.queryByTestId('code-node-switches-panel')).toBeNull();

    // Enabled plugin -> shown with defaults off / on
    act(() => {
      usePluginsStore.setState({ installed: [makePlugin('on')] });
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
    const saveToggle = await screen.findByTestId<HTMLInputElement>('code-node-switch-toggle-notes-save_notes');
    const useToggle = screen.getByTestId<HTMLInputElement>('code-node-switch-toggle-notes-use_notes');
    expect(saveToggle.checked).toBe(false);
    expect(useToggle.checked).toBe(true);
    expect(screen.getByTestId('code-node-switch-provenance-notes-save_notes').textContent).toBe('Default');

    fireEvent.click(saveToggle);
    expect(currentNode.ui_meta?.override_patch?.plugins?.['notes']?.switches?.['save_notes']).toBe(true);
    rerender(
      <LazyInspectorHost
        node={currentNode}
        registry={registry}
        apiBaseUrl=""
        onClose={vi.fn()}
        onUpdateNode={onUpdateNode}
      />,
    );
    expect(screen.getByTestId('code-node-switch-provenance-notes-save_notes').textContent).toBe('Flow node');
    fireEvent.click(screen.getByTestId('code-node-switch-reset-notes-save_notes'));
    expect(currentNode.ui_meta?.override_patch).toBeNull();
  });

  it('renders switch toggles with layer provenance and one-click reset in ProjectAgentsOverridesView only while enabled', async () => {
    const agent = makeAgent();
    let state: ProjectAgentOverridesResponse = {
      all_agents: {
        scope_key: '__all__',
        agent_id: null,
        override_patch: { plugins: { notes: { switches: { use_notes: false } } } },
        revision: 1,
        updated_at_utc_ms: 1,
      },
      agent_overrides: [
        {
          scope_key: agent.id,
          agent_id: agent.id,
          override_patch: { plugins: { notes: { switches: { save_notes: true } } } },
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
              agent_overrides:
                Object.keys(u.override_patch).length === 0
                  ? []
                  : [
                      {
                        scope_key: u.agent_id,
                        agent_id: u.agent_id,
                        override_patch: u.override_patch,
                        revision: 3,
                        updated_at_utc_ms: 3,
                      },
                    ],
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
    await waitFor(() => {
      expect(getSpy).toHaveBeenCalled();
    });
    expect(screen.queryByTestId(`override-switch-toggle-notes-save_notes-${agent.id}`)).toBeNull();
    expect(screen.queryByTestId(`override-switch-toggle-notes-use_notes-${agent.id}`)).toBeNull();

    // Enabled plugin -> visible with provenance & reset
    act(() => {
      usePluginsStore.setState({ installed: [makePlugin('on')] });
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
    const agentSave = await screen.findByTestId<HTMLInputElement>(
      `override-switch-toggle-notes-save_notes-${agent.id}`,
    );
    const agentUse = screen.getByTestId<HTMLInputElement>(
      `override-switch-toggle-notes-use_notes-${agent.id}`,
    );
    expect(agentSave.checked).toBe(true);
    expect(agentUse.checked).toBe(false);
    expect(screen.getByTestId(`override-switch-provenance-notes-save_notes-${agent.id}`).textContent).toBe('Project');
    expect(screen.getByTestId(`override-switch-provenance-notes-use_notes-${agent.id}`).textContent).toBe('All agents');

    fireEvent.click(screen.getByTestId(`override-switch-reset-notes-save_notes-${agent.id}`));
    await waitFor(() => {
      expect(upsertSpy).toHaveBeenCalledWith('prj_1', {
        updates: [{ agent_id: agent.id, override_patch: {}, expected_revision: 2, replace: true }],
      });
    });
  });

  it('shows switch toggles with Session provenance and reset in NewSessionModal only while enabled', () => {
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
    expect(screen.queryByTestId('new-session-node-switch-notes-save_notes-agt_node_1')).toBeNull();

    act(() => {
      usePluginsStore.setState({ installed: [makePlugin('on')] });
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
    const saveToggle = screen.getByTestId<HTMLInputElement>('new-session-node-switch-notes-save_notes-agt_node_1');
    const useToggle = screen.getByTestId<HTMLInputElement>('new-session-node-switch-notes-use_notes-agt_node_1');
    expect(saveToggle.checked).toBe(false);
    expect(useToggle.checked).toBe(true);
    expect(screen.getByTestId('new-session-node-switch-notes-save_notes-provenance-agt_node_1').textContent).toBe('Agent');

    fireEvent.click(saveToggle);
    expect(saveToggle.checked).toBe(true);
    expect(screen.getByTestId('new-session-node-switch-notes-save_notes-provenance-agt_node_1').textContent).toBe('Session');
    fireEvent.click(screen.getByTestId('new-session-node-switch-notes-save_notes-reset-agt_node_1'));
    expect(saveToggle.checked).toBe(false);
    expect(screen.getByTestId('new-session-node-switch-notes-save_notes-provenance-agt_node_1').textContent).toBe('Agent');
  });

  it('keeps FlowImportModal asking before granting requested plugin write switches', async () => {
    const flowConfig: FlowConfigFile = {
      schema_version: 1,
      flow_id: 'flw_imported_notes',
      name: 'Imported Notes Flow',
      description: 'Requests save_notes',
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
          label: 'Note Writer',
          turn_id: 'step_1',
          position: { x: 200, y: 0 },
          output_globs: [],
          overrides: { plugins: { notes: { switches: { save_notes: true } } } },
        },
      ],
      connections: [{ id: 'e1', from_node: 'start_1', from_port: 'out', to_node: 'writer_1', to_port: 'prompt', kind: 'Forward', interaction: 'OutputHandoff' }],
    };
    const onOpenFlowInEditor = vi.fn<(flow: FlowGraph) => void>();
    const onImportValidatedFlow = vi.fn((_cfg: FlowConfigFile, graph: FlowGraph) => ({
      flow: graph,
      quarantine: {
        unreviewed_code_node_ids: [],
        requested_write_switch_node_ids: ['writer_1'],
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

    const checkbox = await screen.findByTestId<HTMLInputElement>('quarantine-write-switch-checkbox-writer_1');
    expect(checkbox.checked).toBe(false);
    fireEvent.click(screen.getByTestId('quarantine-review-in-flow'));
    expect(onOpenFlowInEditor).toHaveBeenCalledTimes(1);
    const openedFlow = onOpenFlowInEditor.mock.calls[0]?.[0];
    const openedNode = openedFlow?.nodes.find((n) => n.id === 'writer_1');
    expect(
      openedNode !== undefined && 'Agent' in openedNode.kind
        ? openedNode.kind.Agent.overrides?.plugins?.['notes']?.switches?.['save_notes']
        : undefined,
    ).toBe(false);
  });

  it('keeps known read-only (writes: false) switches true and unquarantined in FlowImportModal while forcing writes: true off', async () => {
    usePluginsStore.setState({ installed: [makePlugin('on')] });
    const roOnlyFlow: FlowConfigFile = {
      schema_version: 1,
      flow_id: 'flw_ro_only',
      name: 'Read-Only Switch Flow',
      description: 'Only enables read-only use_notes',
      engine_class: 'TurnRoundFlowEngine',
      is_template: false,
      start_node: { node_id: 'start_1', label: 'Start', position: { x: 0, y: 0 } },
      end_node: { node_id: 'end_1', label: 'End', position: { x: 400, y: 0 } },
      turns: [{ id: 'step_1', order_index: 1, title: 'Step 1', description: 'Step 1', output_name: 'out', output_kind: 'Text' }],
      inputs: [],
      loops: [],
      agents: [
        {
          node_id: 'reader_1',
          label: 'Note Reader',
          turn_id: 'step_1',
          position: { x: 200, y: 0 },
          output_globs: [],
          overrides: { plugins: { notes: { switches: { use_notes: true } } } },
        },
      ],
      connections: [{ id: 'e1', from_node: 'start_1', from_port: 'out', to_node: 'reader_1', to_port: 'prompt', kind: 'Forward', interaction: 'OutputHandoff' }],
    };
    const onClose = vi.fn();
    render(
      <FlowImportModal
        isOpen={true}
        onClose={onClose}
        onImportValidatedFlow={vi.fn()}
        onOpenFlowInEditor={vi.fn()}
      />,
    );
    fireEvent.change(screen.getByTestId('flow-import-json-textarea'), {
      target: { value: JSON.stringify(roOnlyFlow) },
    });
    fireEvent.click(screen.getByTestId('flow-import-submit'));
    await waitFor(() => {
      expect(onClose).toHaveBeenCalledTimes(1);
    });
    expect(screen.queryByTestId('flow-import-quarantine-checklist')).toBeNull();
    cleanup();

    // Mixed read-only + write: leaving write unticked forces save_notes=false but preserves use_notes=true.
    const mixedFlow: FlowConfigFile = {
      ...roOnlyFlow,
      flow_id: 'flw_mixed_switches',
      agents: [
        {
          node_id: 'mixed_1',
          label: 'Mixed',
          turn_id: 'step_1',
          position: { x: 200, y: 0 },
          output_globs: [],
          overrides: { plugins: { notes: { switches: { save_notes: true, use_notes: true } } } },
        },
      ],
      connections: [{ id: 'e1', from_node: 'start_1', from_port: 'out', to_node: 'mixed_1', to_port: 'prompt', kind: 'Forward', interaction: 'OutputHandoff' }],
    };
    const onOpenMixed = vi.fn<(flow: FlowGraph) => void>();
    render(
      <FlowImportModal
        isOpen={true}
        onClose={vi.fn()}
        onImportValidatedFlow={vi.fn()}
        onOpenFlowInEditor={onOpenMixed}
      />,
    );
    fireEvent.change(screen.getByTestId('flow-import-json-textarea'), {
      target: { value: JSON.stringify(mixedFlow) },
    });
    fireEvent.click(screen.getByTestId('flow-import-submit'));
    const checkbox = await screen.findByTestId<HTMLInputElement>('quarantine-write-switch-checkbox-mixed_1');
    expect(checkbox.checked).toBe(false);
    fireEvent.click(screen.getByTestId('quarantine-review-in-flow'));
    expect(onOpenMixed).toHaveBeenCalledTimes(1);
    const openedNode = onOpenMixed.mock.calls[0]?.[0].nodes.find((n) => n.id === 'mixed_1');
    const switches = openedNode !== undefined && 'Agent' in openedNode.kind
      ? openedNode.kind.Agent.overrides?.plugins?.['notes']?.switches
      : undefined;
    expect(switches).toEqual({ save_notes: false, use_notes: true });
  });

  it('preserves legacy top-level boolean switch keys on AgentsTab and FlowImportModal JSON import', async () => {
    const installed = [makePlugin('on')];
    usePluginsStore.setState({ installed });

    // 1. AgentsTab JSON import sends legacy top-level booleans intact to daemon AND migrates offline.
    const legacyAgentJson = JSON.stringify({
      schema_version: 1,
      agent_id: 'agt_legacy_ui',
      name: 'Legacy UI Agent',
      role: 'Builder',
      category: 'Dev',
      harness_class: 'ClaudeCodeHarness',
      provider: 'ClaudeCode',
      model: 'claude-sonnet-4-6',
      system_prompt: 'Sys',
      main_prompt: 'Main',
      output_contract: { kind: 'text', expected_files: [] },
      tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] },
      fallback_models: [],
      fallback_when_judging: false,
      capabilities: [],
      budgets: { timeout_secs: 300, max_turns: null, max_consults: null },
      save_notes: true,
      use_notes: false,
    });
    const parsedAgent = parseAndValidateAgentConfigJson(legacyAgentJson, 100, installed);
    expect(parsedAgent.ok).toBe(true);
    if (parsedAgent.ok) {
      expect(parsedAgent.profile.ui_meta?.plugins?.['notes']?.switches).toEqual({
        save_notes: true,
        use_notes: false,
      });
      expect(JSON.parse(JSON.stringify(parsedAgent.config))).toMatchObject({
        save_notes: true,
        use_notes: false,
      });
    }

    const importAgentConfig = vi.fn<(cfg: AgentConfigFile) => Promise<AgentProfile>>(async (cfg) =>
      agentConfigFileToProfile(cfg, 100, installed),
    );
    const harnessClient: HarnessConfigApiClient = {
      listHarnesses: vi.fn(async () => [HARNESS]),
      refreshHarnesses: vi.fn(async () => [HARNESS]),
      seedDefaultAgents: vi.fn(async () => []),
      getAgentConfigFile: vi.fn(),
      runHarnessCommand: vi.fn(),
      listFlowGraphTemplates: vi.fn(async () => []),
      importAgentConfig,
    };
    render(
      <AgentsTab
        projectId={null}
        agents={[]}
        onRefreshHarnesses={vi.fn()}
        onCreateAgent={vi.fn()}
        onUpdateAgent={vi.fn()}
        onDuplicateAgent={vi.fn()}
        onDeleteAgent={vi.fn()}
        harnessClient={harnessClient}
      />,
    );
    fireEvent.click(screen.getByTestId('agents-more-actions'));
    fireEvent.click(screen.getByTestId('agents-import-json-button'));
    fireEvent.change(screen.getByTestId('agent-import-json-textarea'), {
      target: { value: legacyAgentJson },
    });
    fireEvent.click(screen.getByTestId('agent-import-submit'));
    await waitFor(() => {
      expect(importAgentConfig).toHaveBeenCalledTimes(1);
    });
    expect(JSON.parse(JSON.stringify(importAgentConfig.mock.calls[0]?.[0]))).toMatchObject({
      save_notes: true,
      use_notes: false,
    });
    cleanup();

    // 2. FlowImportModal preserves legacy top-level booleans on node overrides and quarantines write switches.
    const legacyFlowJson = JSON.stringify({
      schema_version: 1,
      flow_id: 'flw_legacy_ui',
      name: 'Legacy UI Flow',
      description: 'Legacy top-level booleans in node overrides',
      engine_class: 'TurnRoundFlowEngine',
      is_template: false,
      start_node: { node_id: 'start_1', label: 'Start', position: { x: 0, y: 0 } },
      end_node: { node_id: 'end_1', label: 'End', position: { x: 400, y: 0 } },
      turns: [{ id: 'step_1', order_index: 1, title: 'Step 1', description: 'Step 1', output_name: 'out', output_kind: 'Text' }],
      inputs: [],
      loops: [],
      agents: [
        {
          node_id: 'legacy_writer',
          label: 'Legacy Writer',
          turn_id: 'step_1',
          position: { x: 200, y: 0 },
          output_globs: [],
          overrides: { save_notes: true, use_notes: false },
        },
      ],
      connections: [{ id: 'e1', from_node: 'start_1', from_port: 'out', to_node: 'legacy_writer', to_port: 'prompt', kind: 'Forward', interaction: 'OutputHandoff' }],
    });
    const onImportFlow = vi.fn();
    render(
      <FlowImportModal
        isOpen={true}
        onClose={vi.fn()}
        onImportValidatedFlow={onImportFlow}
        onOpenFlowInEditor={vi.fn()}
      />,
    );
    fireEvent.change(screen.getByTestId('flow-import-json-textarea'), {
      target: { value: legacyFlowJson },
    });
    fireEvent.click(screen.getByTestId('flow-import-submit'));
    const legacyCheckbox = await screen.findByTestId<HTMLInputElement>('quarantine-write-switch-checkbox-legacy_writer');
    expect(legacyCheckbox.checked).toBe(false);
    expect(onImportFlow).toHaveBeenCalledTimes(1);
    expect(JSON.parse(JSON.stringify(onImportFlow.mock.calls[0]?.[0]))).toMatchObject({
      agents: [{ overrides: { save_notes: true, use_notes: false } }],
    });
  });
});
