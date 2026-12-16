import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DEFAULT_CORE_INSTRUCTION } from '@prometheon/contracts';
import type {
  AgentProfile, HarnessOverview, LibraryScannedItem, Project,
  ProjectAgentOverridesResponse, ProjectFlowView, ResolvedAgentSettings,
  UpsertProjectAgentOverridesRequest,
} from '@prometheon/contracts';
import {
  OverridesConflictError, useLibraryStore, useOverridesStore,
} from '@prometheon/domain';
import type { OverridesApiClient } from '@prometheon/domain';
import { ProjectAgentsOverridesView } from './ProjectAgentsOverridesView';
import { ProjectWorkspaceView } from './ProjectWorkspaceView';

const EMPTY_CAPS: HarnessOverview['descriptor']['capabilities'] = {
  structured_stream: true, system_prompt: true, resume: true, fork: false,
  reasoning_stream: false, mcp: true, sub_agents: true, plan_windows: false,
  list_models: true, asset_generation: false,
  reasoning: false, session_resume: false, session_fork: false,
  cost_reporting: false, web_tools: false, permission_rules: false,
  local_model_server: false,
};

function makeHarnesses(): readonly HarnessOverview[] {
  return [
    {
      descriptor: {
        harness_id: 'ClaudeCode',
        harness_class: 'ClaudeCodeHarness',
        display_name: 'Claude Code',
        binary_name: 'claude',
        default_model: 'claude-sonnet-4-6',
        capabilities: EMPTY_CAPS,
        commands: [],
        models: [
          { id: 'claude-sonnet-4-6', label: 'Claude Sonnet 4.6', efforts: ['low', 'medium', 'high'] },
          { id: 'claude-opus-4-6', label: 'Claude Opus 4.6', efforts: ['low', 'medium', 'high', 'max'] },
          { id: 'claude-haiku-3-5', label: 'Claude Haiku 3.5', efforts: [] },
        ],
      },
      detection: {
        harness_id: 'ClaudeCode', installed: true, version: '2.1.0',
        resolved_path: '/usr/local/bin/claude', login: 'unknown',
      },
    },
  ];
}

function makeAgent(overrides: Partial<AgentProfile> & { readonly id: string; readonly name: string }): AgentProfile {
  return {
    id: overrides.id,
    project_id: overrides.project_id ?? null,
    name: overrides.name,
    role: overrides.role ?? 'Worker',
    runtime: overrides.runtime ?? {
      runtime_kind: 'cli_harness',
      provider: 'ClaudeCode',
      model: 'claude-sonnet-4-6',
      effort: 'medium',
      system_prompt: 'System',
      main_prompt: 'Task',
      tools: { read: true, edit: true, shell: true, web: false, library_item_ids: ['lib_global_skill'] },
    },
    output_contract: { kind: 'text', expected_files: [] },
    budgets: { timeout_secs: 300, max_turns: 8, max_consults: 2 },
    created_at_utc_ms: 1_760_000_000_000,
    updated_at_utc_ms: 1_760_000_000_000,
  };
}

function makeLibraryItems(): readonly LibraryScannedItem[] {
  return [
    {
      id: 'lib_global_skill', source_id: 'src_1', kind: 'Skill', name: 'Global Style Guide',
      description: 'Global skill', rel_path: 'skills/style.md', env_names: [], warnings: [],
      enabled: true, usage_count: 1, cli_support: [], content_preview: null,
    },
    {
      id: 'lib_mcp_github', source_id: 'src_1', kind: 'McpServer', name: 'GitHub MCP',
      description: 'GitHub tools', rel_path: 'mcp/github.json', env_names: [], warnings: [],
      enabled: true, usage_count: 0, cli_support: [], content_preview: null,
    },
    {
      id: 'lib_rule_strict', source_id: 'src_1', kind: 'Rule', name: 'Strict Types',
      description: 'Type safety rule', rel_path: 'rules/strict.md', env_names: [], warnings: [],
      enabled: true, usage_count: 0, cli_support: [], content_preview: null,
    },
  ];
}

function makeResolved(agentId: string, overrides: Partial<ResolvedAgentSettings> = {}): ResolvedAgentSettings {
  return {
    agent_id: agentId,
    provider: 'ClaudeCode',
    model: 'claude-sonnet-4-6',
    effort: 'medium',
    temperature: null,
    system_prompt: 'System',
    main_prompt: 'Task',
    tools: { read: true, edit: true, shell: true, web: false, library_item_ids: ['lib_global_skill'] },
    sub_agents: false,
    library_item_ids: ['lib_global_skill'],
    knowledge_enabled: false,
    brain_write: false,
    budgets: { timeout_secs: 300, max_turns: 8, max_consults: 2 },
    fallback_models: [],
    context_mode: 'fresh',
    env_names: [],
    enabled: true,
    runnable: true,
    not_runnable_reason: null,
    provenance: {
      model: { layer: 'agent', supported: true },
      effort: { layer: 'agent', supported: true },
      context_mode: { layer: 'agent', supported: true },
      env_names: { layer: 'agent', supported: true },
      enabled: { layer: 'agent', supported: true },
    },
    ...overrides,
  };
}

function makeProjectFlow(projectId: string, assignedAgentId: string): ProjectFlowView {
  return {
    template: {
      id: 'tpl_single', name: 'Single Agent', summary: 'Single', role_slots: [],
    },
    binding: {
      project_id: projectId, flow_template_id: 'tpl_single',
      slot_assignments: { worker: assignedAgentId }, updated_at_utc_ms: 1_760_000_000_000,
    },
    ready_to_run: true,
    slot_readiness: [],
  };
}

function makeProject(id = 'prj_alpha'): Project {
  return {
    id, name: 'Alpha Workspace', description: 'Test project', root_path: '/Users/dev/alpha',
    asset_output_subdir: 'outputs',
    linked_folders: [{
      id: 'fld_1', path: '/Users/dev/alpha', label: 'Primary', is_primary_output: true,
      access: 'ReadWrite', is_writable_on_disk: true, git_branch: 'main', description: '',
    }],
    core_instruction: DEFAULT_CORE_INSTRUCTION,
    created_at_utc_ms: 1_760_000_000_000,
    updated_at_utc_ms: 1_760_000_000_000,
  };
}

describe('ProjectAgentsOverridesView', () => {
  beforeEach(() => {
    window.innerWidth = 1440;
    window.innerHeight = 900;
    useOverridesStore.getState().reset();
    useLibraryStore.getState().resetLibraryStore();
    useLibraryStore.setState({ items: [...makeLibraryItems()] });
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('loads batch overrides once, splits project-relevant vs collapsible All agents, renders provenance badges, per-field Reset, and capability-disabled reasons without mutating global AgentProfile', async () => {
    const relevantAgent = makeAgent({ id: 'agt_relevant', name: 'Slot Builder', role: 'Code' });
    const otherGlobalAgent = makeAgent({ id: 'agt_other', name: 'Standby Reviewer', role: 'Review' });
    const originalSnapshot = JSON.stringify([relevantAgent, otherGlobalAgent]);

    let currentResponse: ProjectAgentOverridesResponse = {
      all_agents: {
        scope_key: '__all__',
        agent_id: null,
        override_patch: { context_mode: 'resume' },
        revision: 1,
        updated_at_utc_ms: 1_760_000_000_000,
      },
      agent_overrides: [
        {
          scope_key: 'agt_relevant',
          agent_id: 'agt_relevant',
          override_patch: { model: 'claude-opus-4-6' },
          revision: 2,
          updated_at_utc_ms: 1_760_000_000_000,
        },
      ],
      resolved_agents: [
        makeResolved('agt_relevant', {
          model: 'claude-opus-4-6',
          context_mode: 'resume',
          provenance: {
            model: { layer: 'project', supported: true },
            effort: {
              layer: 'agent',
              supported: false,
              unsupported_reason: 'Model claude-haiku-3-5 does not support effort',
            },
            context_mode: { layer: 'project_all_agents', supported: true },
            env_names: { layer: 'agent', supported: true },
            enabled: { layer: 'agent', supported: true },
          },
        }),
        makeResolved('agt_other'),
      ],
    };

    const getSpy = vi.fn<OverridesApiClient['getProjectAgentOverrides']>(async () => currentResponse);
    const upsertSpy = vi.fn<OverridesApiClient['upsertProjectAgentOverrides']>(async (_pid, req: UpsertProjectAgentOverridesRequest) => {
      const upd = req.updates[0];
      if (upd?.agent_id === 'agt_relevant' && upd.replace) {
        currentResponse = {
          ...currentResponse,
          agent_overrides: [],
          resolved_agents: [
            makeResolved('agt_relevant', {
              model: 'claude-sonnet-4-6',
              context_mode: 'resume',
              provenance: {
                model: { layer: 'agent', supported: true },
                effort: { layer: 'agent', supported: true },
                context_mode: { layer: 'project_all_agents', supported: true },
                env_names: { layer: 'agent', supported: true },
                enabled: { layer: 'agent', supported: true },
              },
            }),
            makeResolved('agt_other'),
          ],
        };
      }
      return currentResponse;
    });

    const client: OverridesApiClient = {
      getProjectAgentOverrides: getSpy,
      upsertProjectAgentOverrides: upsertSpy,
      getResolvedAgentSettings: vi.fn(),
      predictDisabledEffects: vi.fn(),
    };

    render(
      <ProjectAgentsOverridesView
        projectId="prj_alpha"
        projectName="Alpha"
        agents={[relevantAgent, otherGlobalAgent]}
        harnesses={makeHarnesses()}
        projectFlows={[makeProjectFlow('prj_alpha', 'agt_relevant')]}
        overridesClient={client}
      />,
    );

    await waitFor(() => {
      expect(getSpy).toHaveBeenCalledTimes(1);
      expect(getSpy).toHaveBeenCalledWith('prj_alpha');
    });

    // Relevant agent is visible immediately; other global agent is collapsed under All agents toggle
    expect(screen.getByTestId('project-overrides-all-agents-row')).toBeTruthy();
    expect(screen.getByTestId('project-override-row-agt_relevant')).toBeTruthy();
    expect(screen.queryByTestId('project-override-row-agt_other')).toBeNull();

    // Provenance badges: Agent, All agents, Project + capability-disabled reason
    expect(screen.getByTestId('override-model-layer-agt_relevant').textContent).toBe('Project');
    expect(screen.getByTestId('override-context-provenance-agt_relevant').textContent).toBe('All agents');
    expect(screen.getByTestId('override-env-provenance-agt_relevant').textContent).toBe('Agent');
    expect(screen.getByTestId('override-unsupported-agt_relevant-effort').textContent).toContain(
      'Model claude-haiku-3-5 does not support effort',
    );
    expect(screen.getByTestId('override-effort-agt_relevant').getAttribute('title')).toContain(
      'Model claude-haiku-3-5 does not support effort',
    );

    // Reject credential assignment in env_names (HC2)
    fireEvent.change(screen.getByTestId('override-env-input-all-agents'), {
      target: { value: 'API_KEY=secret123' },
    });
    fireEvent.click(screen.getByTestId('override-env-add-all-agents'));
    expect(upsertSpy).not.toHaveBeenCalled();

    // Expand collapsible All agents section
    fireEvent.click(screen.getByTestId('project-overrides-other-agents-toggle'));
    expect(screen.getByTestId('project-override-row-agt_other')).toBeTruthy();

    // Per-field Reset on ModelControl clears the project model override
    fireEvent.click(screen.getByTestId('override-model-reset-agt_relevant'));
    await waitFor(() => {
      expect(upsertSpy).toHaveBeenCalledWith('prj_alpha', {
        updates: [{ agent_id: 'agt_relevant', override_patch: {}, expected_revision: 2, replace: true }],
      });
    });

    // Global AgentProfile objects were never mutated
    expect(JSON.stringify([relevantAgent, otherGlobalAgent])).toBe(originalSnapshot);
  });

  it('attaches library items via picked/drop, detaches inherited items into struck-through items_removed with Restore, and attaches to All agents without confirmation modal', async () => {
    const agent = makeAgent({ id: 'agt_1', name: 'Builder', project_id: 'prj_alpha' });
    let state: ProjectAgentOverridesResponse = {
      all_agents: null,
      agent_overrides: [],
      resolved_agents: [makeResolved('agt_1', { library_item_ids: ['lib_global_skill'] })],
    };

    const upsertSpy = vi.fn<OverridesApiClient['upsertProjectAgentOverrides']>(async (_pid, req) => {
      const upd = req.updates[0];
      if (upd?.agent_id === 'agt_1') {
        const prev = state.agent_overrides[0]?.override_patch ?? {};
        const nextPatch = upd.replace
          ? upd.override_patch
          : {
              ...prev,
              ...upd.override_patch,
            };
        const added = nextPatch.items_added ?? [];
        const removed = new Set(nextPatch.items_removed ?? []);
        const resolvedLib = ['lib_global_skill', ...added].filter((id) => !removed.has(id));
        state = {
          ...state,
          agent_overrides: [{
            scope_key: 'agt_1', agent_id: 'agt_1', override_patch: nextPatch,
            revision: (state.agent_overrides[0]?.revision ?? 0) + 1, updated_at_utc_ms: 1_760_000_001_000,
          }],
          resolved_agents: [makeResolved('agt_1', { library_item_ids: resolvedLib })],
        };
      } else if (upd?.agent_id === null) {
        state = {
          ...state,
          all_agents: {
            scope_key: '__all__', agent_id: null, override_patch: upd.override_patch,
            revision: (state.all_agents?.revision ?? 0) + 1, updated_at_utc_ms: 1_760_000_002_000,
          },
        };
      }
      return state;
    });

    const client: OverridesApiClient = {
      getProjectAgentOverrides: vi.fn(async () => state),
      upsertProjectAgentOverrides: upsertSpy,
      getResolvedAgentSettings: vi.fn(),
      predictDisabledEffects: vi.fn(),
    };

    render(
      <ProjectAgentsOverridesView
        projectId="prj_alpha"
        agents={[agent]}
        harnesses={makeHarnesses()}
        overridesClient={client}
      />,
    );

    await waitFor(() => {
      expect(screen.getByTestId('override-lib-chip-agt_1-lib_global_skill')).toBeTruthy();
    });

    // Pick lib_mcp_github in CompactLibraryPanel -> attach to agt_1
    fireEvent.click(screen.getByTestId('library-pick-lib_mcp_github'));
    fireEvent.click(screen.getByTestId('override-attach-picked-agt_1'));
    await waitFor(() => {
      expect(screen.getByTestId('override-lib-chip-agt_1-lib_mcp_github')).toBeTruthy();
    });
    expect(upsertSpy).toHaveBeenCalledWith('prj_alpha', {
      updates: [{ agent_id: 'agt_1', override_patch: { items_added: ['lib_mcp_github'] }, replace: false }],
    });

    // Drop lib_rule_strict onto agent row -> appends to items_added
    fireEvent.drop(screen.getByTestId('project-override-row-agt_1'), {
      dataTransfer: {
        getData: (type: string): string =>
          type === 'application/x-prometheon-library-item-id' ? 'lib_rule_strict' : '',
      },
    });
    await waitFor(() => {
      expect(screen.getByTestId('override-lib-chip-agt_1-lib_rule_strict')).toBeTruthy();
    });

    // Detach inherited global item -> moves to items_removed & renders struck-through with Restore
    fireEvent.click(screen.getByTestId('override-lib-detach-agt_1-lib_global_skill'));
    await waitFor(() => {
      const removedChip = screen.getByTestId('override-lib-removed-chip-agt_1-lib_global_skill');
      expect(removedChip.className).toContain('line-through');
    });

    // Restore removes it from items_removed
    fireEvent.click(screen.getByTestId('override-lib-restore-agt_1-lib_global_skill'));
    await waitFor(() => {
      expect(screen.queryByTestId('override-lib-removed-chip-agt_1-lib_global_skill')).toBeNull();
      expect(screen.getByTestId('override-lib-chip-agt_1-lib_global_skill')).toBeTruthy();
    });

    // Attach picked item onto Project All agents row -> applies immediately without confirmation modal
    fireEvent.click(screen.getByTestId('library-pick-lib_rule_strict'));
    fireEvent.click(screen.getByTestId('override-attach-picked-all-agents'));
    expect(screen.queryByTestId('confirm-attach-all-modal')).toBeNull();
    await waitFor(() => {
      expect(screen.getByTestId('override-lib-chip-all-agents-lib_rule_strict')).toBeTruthy();
    });
    expect(upsertSpy).toHaveBeenLastCalledWith('prj_alpha', {
      updates: [{ agent_id: null, override_patch: { items_added: ['lib_rule_strict'] }, replace: false }],
    });
  });

  it('renders 409 conflict banner and reloads cleanly inside ProjectWorkspaceView', async () => {
    const agent = makeAgent({ id: 'agt_c', name: 'Conflict Agent', project_id: 'prj_alpha' });
    const project = makeProject('prj_alpha');
    const initial: ProjectAgentOverridesResponse = {
      all_agents: null,
      agent_overrides: [{
        scope_key: 'agt_c', agent_id: 'agt_c', override_patch: { enabled: true },
        revision: 1, updated_at_utc_ms: 1_760_000_000_000,
      }],
      resolved_agents: [makeResolved('agt_c')],
    };
    const reloaded: ProjectAgentOverridesResponse = {
      all_agents: null,
      agent_overrides: [{
        scope_key: 'agt_c', agent_id: 'agt_c', override_patch: { enabled: false },
        revision: 2, updated_at_utc_ms: 1_760_000_005_000,
      }],
      resolved_agents: [makeResolved('agt_c', { enabled: false })],
    };

    const getSpy = vi.fn<OverridesApiClient['getProjectAgentOverrides']>()
      .mockResolvedValueOnce(initial)
      .mockResolvedValueOnce(reloaded);
    const upsertSpy = vi.fn<OverridesApiClient['upsertProjectAgentOverrides']>()
      .mockRejectedValueOnce(new OverridesConflictError('Revision 1 is stale; current is 2', 'agt_c', 1, 2, null));

    const overridesClient: OverridesApiClient = {
      getProjectAgentOverrides: getSpy,
      upsertProjectAgentOverrides: upsertSpy,
      getResolvedAgentSettings: vi.fn(),
      predictDisabledEffects: vi.fn(),
    };

    render(
      <ProjectWorkspaceView
        project={project}
        activeTab="agents"
        onBackToProjects={vi.fn()}
        projectFlows={[]}
        agents={[agent]}
        harnesses={makeHarnesses()}
        specs={[]}
        activeSpecDetail={null}
        includeArchivedSpecs={false}
        onAssignFlowSlot={vi.fn()}
        onRunSingleAgentFlow={vi.fn().mockResolvedValue(null)}
        onRefreshHarnesses={vi.fn()}
        onCreateAgent={vi.fn().mockResolvedValue(null)}
        onUpdateAgent={vi.fn().mockResolvedValue(null)}
        onDuplicateAgent={vi.fn().mockResolvedValue(null)}
        onDeleteAgent={vi.fn().mockResolvedValue(true)}
        onToggleIncludeArchivedSpecs={vi.fn()}
        onSelectSpec={vi.fn()}
        onCreateSpec={vi.fn().mockResolvedValue(null)}
        onUpdateSpec={vi.fn().mockResolvedValue(null)}
        onCopySpecToProject={vi.fn().mockResolvedValue(null)}
        onSaveInstruction={vi.fn().mockResolvedValue(project)}
        onUpdateFolders={vi.fn().mockResolvedValue(project)}
        overridesClient={overridesClient}
      />,
    );

    await waitFor(() => {
      expect(screen.getByTestId('override-enabled-toggle-agt_c')).toBeTruthy();
    });

    await act(async () => {
      fireEvent.click(screen.getByTestId('override-enabled-toggle-agt_c'));
    });

    const banner = await screen.findByTestId('project-overrides-conflict-banner');
    expect(within(banner).getByText(/Revision 1 is stale/i)).toBeTruthy();

    fireEvent.click(screen.getByTestId('project-overrides-reload-button'));
    await waitFor(() => {
      expect(getSpy).toHaveBeenCalledTimes(2);
      expect(screen.queryByTestId('project-overrides-conflict-banner')).toBeNull();
      expect(screen.getByTestId('override-enabled-toggle-agt_c').getAttribute('aria-checked')).toBe('false');
    });
  });
});
