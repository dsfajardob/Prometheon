import { useState } from 'react';
import type { ReactElement } from 'react';
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { DEFAULT_CORE_INSTRUCTION } from '@prometheon/contracts';
import type {
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  CreateAgentProfileRequest,
  FlowGraph,
  FlowTemplateId,
  HarnessCapabilities,
  HarnessCommandReport,
  HarnessId,
  HarnessOverview,
  LinkedFolder,
  Project,
  ProjectFlowView,
  ProjectSpecSummary,
  RunDetailsResponse,
  RunHarnessCommandRequest,
  RunId,
  RunProjectFlowRequest,
  StartRunResponse,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import { Spec002ApiError } from '@prometheon/domain';
import type {
  HarnessConfigApiClient,
  ProjectWorkspaceTab,
} from '@prometheon/domain';
import {
  AgentsTab,
  FlowsTab,
  ProjectWorkspaceView,
  buildBaseFlowTopology,
} from './index';

const EMPTY_CAPS: HarnessCapabilities = {
  structured_stream: true,
  system_prompt: true,
  resume: false,
  fork: false,
  reasoning_stream: false,
  mcp: false,
  sub_agents: false,
  plan_windows: false,
  list_models: false,
  asset_generation: false,
  reasoning: false,
  session_resume: false,
  session_fork: false,
  cost_reporting: false,
  web_tools: false,
  permission_rules: false,
  local_model_server: false,
};

function makeHarness(
  harness_id: string,
  display_name: string,
  binary_name: string,
  installed: boolean,
  version: string | null = null,
  models: HarnessOverview['descriptor']['models'] = [],
): HarnessOverview {
  return {
    descriptor: {
      harness_id,
      harness_class: `${harness_id}Harness`,
      display_name,
      binary_name,
      capabilities: EMPTY_CAPS,
      commands: [],
      models,
      default_model: models[0]?.id ?? null,
      install_hint: installed ? null : `Install ${binary_name}`,
      checked_versions: null,
    },
    detection: {
      harness_id,
      installed,
      version,
      resolved_path: installed ? `/usr/local/bin/${binary_name}` : null,
      login: 'unknown',
    },
  };
}

function makeHarnesses(): readonly HarnessOverview[] {
  return [
    makeHarness('ClaudeCode', 'Claude Code', 'claude', true, '2.1.0', [
      { id: 'claude-sonnet-4-6', label: 'Claude Sonnet 4.6', efforts: ['Low', 'Medium', 'High'] },
    ]),
    makeHarness('Codex', 'Codex', 'codex', false, null, [
      { id: 'gpt-5.4', label: 'GPT-5.4', efforts: ['Low', 'Medium', 'High', 'Max'] },
    ]),
    makeHarness('Antigravity', 'Antigravity', 'agy', true, '1.4.2', [
      { id: 'gemini-3.1-pro', label: 'Gemini 3.1 Pro', efforts: ['Low', 'Medium', 'High', 'Max'] },
    ]),
    makeHarness('Pi', 'Pi', 'pi', false),
    makeHarness('Hermes', 'Hermes', 'hermes', false),
    makeHarness('OpenCode', 'OpenCode', 'opencode', false),
  ];
}

function makeProject(overrides: Partial<Project> = {}): Project {
  const rootPath = overrides.root_path ?? '/Users/dev/prometheon-workspace';
  const primaryFolder: LinkedFolder = {
    id: 'fld_primary_01',
    path: rootPath,
    label: 'Primary Repo',
    is_primary_output: true,
    access: 'ReadWrite',
    is_writable_on_disk: true,
    git_branch: 'feat/002-projects-flows-agents',
    description: 'Primary deliverable root',
  };

  return {
    id: 'prj_01J_WORK',
    name: 'Prometheon App',
    description: 'Desktop and Web Orchestrator',
    root_path: rootPath,
    asset_output_subdir: 'outputs',
    linked_folders: [primaryFolder],
    core_instruction: DEFAULT_CORE_INSTRUCTION,
    created_at_utc_ms: 1_760_000_000_000,
    updated_at_utc_ms: 1_760_000_100_000,
    ...overrides,
  };
}

function makeAgent(overrides: Partial<AgentProfile> = {}): AgentProfile {
  return {
    id: 'agt_worker_01',
    project_id: null,
    name: 'Principal Engineer',
    role: 'Full-stack implementer',
    avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness',
      provider: 'ClaudeCode',
      model: 'claude-sonnet-4-6',
      effort: 'High',
      system_prompt: 'Write strict, clean code.',
      main_prompt: 'Execute {{brief}} in {{project.root_path}}.',
      tools: {
        read: true,
        edit: true,
        shell: true,
        web: false,
        library_item_ids: [],
      },
    },
    output_contract: {
      kind: 'code',
      check_command: 'pnpm test',
    },
    budgets: {
      timeout_secs: 300,
      max_turns: 10,
      max_consults: 2,
    },
    created_at_utc_ms: 1_760_000_000_000,
    updated_at_utc_ms: 1_760_000_000_000,
    ...overrides,
  };
}

const TEST_SINGLE_FLOW_ID: FlowTemplateId = 'flw_single_agent';
const TEST_TEAM_FLOW_ID: FlowTemplateId = 'tpl_software_factory';

function makeFlowsFixture(
  projectId: string,
  options: {
    readonly singleReady?: boolean;
    readonly workerAgentId?: AgentId | null;
    readonly teamReady?: boolean;
  } = {},
): readonly ProjectFlowView[] {
  const singleReady = options.singleReady ?? true;
  const teamReady = options.teamReady ?? false;
  const workerAgentId =
    options.workerAgentId !== undefined
      ? options.workerAgentId
      : singleReady
        ? 'agt_worker_01'
        : null;

  const singleAssignments: Record<string, AgentId> = {};
  if (workerAgentId !== null) {
    singleAssignments['worker'] = workerAgentId;
  }

  return [
    {
      template: {
        id: TEST_SINGLE_FLOW_ID,
        name: 'Single Agent Flow',
        summary:
          'Run one configured worker agent against a brief or spec into the project workspace.',
        role_slots: [
          {
            slot_key: 'worker',
            label: 'Worker Agent',
            description:
              'Executes one-shot tasks and writes deliverables into the project workspace.',
            required_output: null,
            required: true,
            turn_title: '1 Execute',
          },
        ],
        slot_edges: [],
      },
      binding: {
        project_id: projectId,
        flow_template_id: TEST_SINGLE_FLOW_ID,
        slot_assignments: singleAssignments,
        updated_at_utc_ms: 1_760_000_000_000,
      },
      ready_to_run: singleReady,
      slot_readiness: [
        {
          slot_key: 'worker',
          agent_id: workerAgentId,
          valid: singleReady,
          issues: singleReady
            ? []
            : [
                {
                  field: 'slot_assignments.worker',
                  code: 'unassigned_slot',
                  message: 'Required role slot Worker Agent has no assigned agent.',
                },
              ],
        },
      ],
    },
    {
      template: {
        id: TEST_TEAM_FLOW_ID,
        name: 'Software Factory',
        summary:
          'Multi-step product engineering pipeline with output-contract handoffs and review rounds.',
        role_slots: [
          {
            slot_key: 'spec_writer',
            label: 'Architect',
            description:
              'Turns a raw brief into a structured technical specification document.',
            required_output: 'Text',
            required: true,
            turn_title: '1 Spec',
          },
          {
            slot_key: 'planner',
            label: 'PM',
            description:
              'Produces structured Kanban task cards and acceptance criteria from the spec.',
            required_output: 'Cards',
            required: true,
            turn_title: '2 Planning',
          },
          {
            slot_key: 'developer',
            label: 'Backend Dev',
            description:
              'Implements code changes in the project workspace and runs verification checks.',
            required_output: 'Code',
            required: true,
            turn_title: '3 Implementation',
            is_loop_member: true,
          },
          {
            slot_key: 'qa_reviewer',
            label: 'QA',
            description:
              'Audits the developer diff and emits an Approve/Reject verdict inside the review loop.',
            required_output: 'Verdict',
            required: true,
            turn_title: '3 Implementation',
            is_loop_member: true,
          },
        ],
        slot_edges: [
          { from_slot_key: 'spec_writer', to_slot_key: 'planner' },
          { from_slot_key: 'planner', to_slot_key: 'developer' },
          { from_slot_key: 'developer', to_slot_key: 'qa_reviewer' },
        ],
        loop_backs: [
          {
            from_slot_key: 'qa_reviewer',
            to_slot_key: 'developer',
            label: 'Card Rounds',
          },
        ],
      },
      binding: {
        project_id: projectId,
        flow_template_id: TEST_TEAM_FLOW_ID,
        slot_assignments: {
          spec_writer: 'agt_spec_writer',
        },
        updated_at_utc_ms: 1_760_000_000_000,
      },
      ready_to_run: teamReady,
      slot_readiness: [
        {
          slot_key: 'spec_writer',
          agent_id: 'agt_spec_writer',
          valid: true,
          issues: [],
        },
        {
          slot_key: 'planner',
          agent_id: null,
          valid: teamReady,
          issues: [],
        },
        {
          slot_key: 'developer',
          agent_id: null,
          valid: teamReady,
          issues: [],
        },
        {
          slot_key: 'qa_reviewer',
          agent_id: null,
          valid: teamReady,
          issues: [],
        },
      ],
    },
  ];
}

function makeSpecsFixture(projectId: string): readonly ProjectSpecSummary[] {
  return [
    {
      id: 'spc_active_01',
      project_id: projectId,
      title: 'SPEC-002 Base Flows',
      status: 'InProgress',
      current_version: 2,
      updated_at_utc_ms: 1_760_000_200_000,
    },
    {
      id: 'spc_draft_02',
      project_id: projectId,
      title: 'Draft CLI Integration',
      status: 'Draft',
      current_version: 1,
      updated_at_utc_ms: 1_760_000_150_000,
    },
    {
      id: 'spc_archived_03',
      project_id: projectId,
      title: 'Archived Legacy Spec',
      status: 'Archived',
      current_version: 4,
      updated_at_utc_ms: 1_760_000_050_000,
    },
  ];
}

describe('FlowsTab & BaseFlowCanvas', () => {
  afterEach(() => {
    cleanup();
  });

  it('renders both Base Flows, runs Single Agent Flow with brief + active non-archived spec only, and exposes the Sessions link', async () => {
    const project = makeProject();
    const harnesses = makeHarnesses();
    const workerAgent = makeAgent();
    const flows = makeFlowsFixture(project.id, { singleReady: true });
    const specs = makeSpecsFixture(project.id);

    const onAssignSlot =
      vi.fn<
        (
          flowTemplateId: FlowTemplateId,
          slotKey: string,
          agentId: AgentId | null,
          nextAssignments: Record<string, AgentId>,
        ) => Promise<void>
      >();
    const onRunSingleAgentFlow = vi
      .fn<
        (
          req: RunProjectFlowRequest,
          flowId: FlowTemplateId,
        ) => Promise<StartRunResponse>
      >()
      .mockResolvedValue({
        run_id: 'run_01J_SINGLE',
        flow_id: TEST_SINGLE_FLOW_ID,
        status: 'Queued',
      });
    const onOpenRun = vi.fn<(runId: RunId) => void>();

    render(
      <FlowsTab
        project={project}
        projectFlows={flows}
        agents={[workerAgent]}
        harnesses={harnesses}
        specs={specs}
        onAssignSlot={onAssignSlot}
        onRunSingleAgentFlow={onRunSingleAgentFlow}
        onOpenRun={onOpenRun}
      />,
    );

    // Both built-in Base Flow selector cards are rendered
    expect(
      screen.getByTestId(`flow-selector-card-${TEST_SINGLE_FLOW_ID}`),
    ).toBeTruthy();
    expect(
      screen.getByTestId(`flow-selector-card-${TEST_TEAM_FLOW_ID}`),
    ).toBeTruthy();
    expect(
      screen.getByTestId(`flow-readiness-badge-${TEST_SINGLE_FLOW_ID}`)
        .textContent,
    ).toBe('Ready');
    expect(
      screen.getByTestId(`flow-readiness-badge-${TEST_TEAM_FLOW_ID}`)
        .textContent,
    ).toBe('Needs Agents');

    // Default Single Agent Flow renders 3 nodes including root_path + asset_output_subdir
    expect(screen.getByTestId('base-flow-terminal-input').textContent).toContain(
      'Brief / Spec Input',
    );
    expect(screen.getByTestId('base-flow-slot-worker')).toBeTruthy();
    const outputTerminal = screen.getByTestId('base-flow-terminal-output');
    expect(outputTerminal.textContent).toContain('Project Root Folder Assets');
    expect(outputTerminal.textContent).toContain(
      '/Users/dev/prometheon-workspace/outputs',
    );

    // Archived specs must NEVER appear in the run dropdown
    const specSelect = screen.getByTestId('single-agent-spec-select');
    const optionTexts = Array.from(specSelect.querySelectorAll('option')).map(
      (opt) => opt.textContent ?? '',
    );
    expect(optionTexts.some((text) => text.includes('SPEC-002 Base Flows'))).toBe(
      true,
    );
    expect(
      optionTexts.some((text) => text.includes('Draft CLI Integration')),
    ).toBe(true);
    expect(
      optionTexts.some((text) => text.includes('Archived Legacy Spec')),
    ).toBe(false);

    // Run button starts disabled when both brief and spec are empty
    const runButton = screen.getByTestId('run-single-agent-button');
    expect(runButton instanceof HTMLButtonElement && runButton.disabled).toBe(
      true,
    );

    // Fill brief and select active non-archived spec -> button enables and submits
    fireEvent.change(screen.getByTestId('single-agent-brief-input'), {
      target: { value: '  Generate release summary  ' },
    });
    fireEvent.change(specSelect, {
      target: { value: 'spc_active_01' },
    });

    expect(runButton instanceof HTMLButtonElement && runButton.disabled).toBe(
      false,
    );

    fireEvent.click(runButton);

    await waitFor(() => {
      expect(onRunSingleAgentFlow).toHaveBeenCalledWith(
        {
          brief: 'Generate release summary',
          spec_id: 'spc_active_01',
        },
        TEST_SINGLE_FLOW_ID,
      );
      expect(screen.getByTestId('launched-run-id').textContent).toBe(
        'run_01J_SINGLE',
      );
    });

    fireEvent.click(screen.getByTestId('watch-launched-run-button'));
    expect(onOpenRun).toHaveBeenCalledWith('run_01J_SINGLE');
  });

  it('switches to a team flow showing its 4 step slots from the definition, Run disabled while a slot is unassigned, the Review Loop edge, and a 422 ErrorBanner on an incompatible slot assignment', async () => {
    const project = makeProject();
    const harnesses = makeHarnesses();
    const specWriterAgent = makeAgent({
      id: 'agt_spec_writer',
      name: 'Spec Author',
      role: 'Technical writer',
      output_contract: { kind: 'text', expected_files: ['docs/spec.md'] },
    });
    const devAgent = makeAgent({
      id: 'agt_dev',
      name: 'Rust Developer',
      role: 'Systems coder',
      output_contract: { kind: 'code', check_command: 'cargo test' },
    });
    const flows = makeFlowsFixture(project.id, { singleReady: false });

    const onAssignSlot = vi
      .fn<
        (
          flowTemplateId: FlowTemplateId,
          slotKey: string,
          agentId: AgentId | null,
          nextAssignments: Record<string, AgentId>,
        ) => Promise<void>
      >()
      .mockRejectedValueOnce(
        new Spec002ApiError(422, 'Flow slot binding validation failed', [
          {
            field: 'slot_assignments.developer',
            code: 'incompatible_output_contract',
            message:
              "Slot 'developer' requires output kind 'Code', but agent 'Spec Author' outputs 'Text'",
          },
        ]),
      )
      .mockResolvedValueOnce(undefined);

    render(
      <FlowsTab
        project={project}
        projectFlows={flows}
        agents={[specWriterAgent, devAgent]}
        harnesses={harnesses}
        specs={[]}
        onAssignSlot={onAssignSlot}
        onRunSingleAgentFlow={vi.fn().mockResolvedValue(null)}
      />,
    );

    // Switch to the team flow
    fireEvent.click(
      screen.getByTestId(`flow-selector-card-${TEST_TEAM_FLOW_ID}`),
    );

    // All 4 step slots render on the graph canvas with step badges from the definition
    expect(screen.getByTestId('base-flow-slot-spec_writer')).toBeTruthy();
    expect(screen.getByTestId('base-flow-slot-planner')).toBeTruthy();
    expect(screen.getByTestId('base-flow-slot-developer')).toBeTruthy();
    expect(screen.getByTestId('base-flow-slot-qa_reviewer')).toBeTruthy();
    expect(
      screen.getByTestId('base-flow-step-badge-developer').textContent,
    ).toBe('3 Implementation');

    // Pure topology helper produces 6 nodes and definition-driven LoopBack edge
    const softwareFlowView = flows[1];
    expect(softwareFlowView).toBeDefined();
    if (softwareFlowView !== undefined) {
      const topology = buildBaseFlowTopology({
        project,
        flowView: softwareFlowView,
        availableAgents: [specWriterAgent, devAgent],
        harnesses,
        disabled: false,
        onAssignSlot: vi.fn(),
      });
      expect(topology.nodes).toHaveLength(6);
      const reviewLoopEdge = topology.edges.find(
        (edge) => edge.id === 'edge-qa_reviewer-developer-loop',
      );
      expect(reviewLoopEdge).toBeDefined();
      expect(reviewLoopEdge?.source).toBe('slot-qa_reviewer');
      expect(reviewLoopEdge?.sourceHandle).toBe('loop-out');
      expect(reviewLoopEdge?.target).toBe('slot-developer');
      expect(reviewLoopEdge?.targetHandle).toBe('loop-in');
      expect(reviewLoopEdge?.label).toBe('Card Rounds');
      expect(reviewLoopEdge?.style?.strokeDasharray).toBe('6 4');
    }

    // Run button stays disabled while required slots are unassigned
    const runTeamButton = screen.getByTestId('run-single-agent-button');
    expect(
      runTeamButton instanceof HTMLButtonElement && runTeamButton.disabled,
    ).toBe(true);

    // Assign incompatible Text agent to developer slot -> triggers onAssignSlot & shows 422 ErrorBanner
    const developerSelect = screen.getByTestId(
      'base-flow-slot-select-developer',
    );
    fireEvent.change(developerSelect, {
      target: { value: 'agt_spec_writer' },
    });

    await waitFor(() => {
      expect(onAssignSlot).toHaveBeenCalledWith(
        TEST_TEAM_FLOW_ID,
        'developer',
        'agt_spec_writer',
        {
          spec_writer: 'agt_spec_writer',
          developer: 'agt_spec_writer',
        },
      );
      const errorBanner = screen.getByTestId('flows-error-banner');
      expect(errorBanner.textContent).toContain(
        'Slot \'developer\' requires output kind \'Code\', but agent \'Spec Author\' outputs \'Text\'',
      );
    });
  });

  it('launches any ready multi-step flow definition with its selected flow id', async () => {
    const project = makeProject();
    const harnesses = makeHarnesses();
    const readyFlows = makeFlowsFixture(project.id, {
      singleReady: true,
      teamReady: true,
    });
    const onRunFlow = vi
      .fn<
        (
          req: RunProjectFlowRequest,
          flowId: FlowTemplateId,
        ) => Promise<StartRunResponse>
      >()
      .mockResolvedValue({
        run_id: 'run_01J_FACTORY',
        flow_id: TEST_TEAM_FLOW_ID,
        status: 'Queued',
      });

    render(
      <FlowsTab
        project={project}
        projectFlows={readyFlows}
        agents={[makeAgent()]}
        harnesses={harnesses}
        specs={[]}
        onAssignSlot={vi.fn()}
        onRunSingleAgentFlow={onRunFlow}
      />,
    );

    fireEvent.click(
      screen.getByTestId(`flow-selector-card-${TEST_TEAM_FLOW_ID}`),
    );
    expect(
      screen.getByTestId(`flow-readiness-badge-${TEST_TEAM_FLOW_ID}`)
        .textContent,
    ).toBe('Ready');

    fireEvent.change(screen.getByTestId('single-agent-brief-input'), {
      target: { value: 'Ship feature pipeline' },
    });
    fireEvent.click(screen.getByTestId('run-single-agent-button'));

    await waitFor(() => {
      expect(onRunFlow).toHaveBeenCalledWith(
        { brief: 'Ship feature pipeline', spec_id: null },
        TEST_TEAM_FLOW_ID,
      );
      expect(screen.getByTestId('launched-run-id').textContent).toBe(
        'run_01J_FACTORY',
      );
    });
  });

  it('defaults to first ready flow, hides raw ids in compact rows, and stacks parallel step branches with definition edges', () => {
    const project = makeProject();
    const harnesses = makeHarnesses();
    const [single, team] = makeFlowsFixture(project.id, {
      singleReady: true,
      teamReady: false,
    });
    if (single === undefined || team === undefined) {
      throw new Error('Missing fixture flows');
    }

    render(
      <FlowsTab
        project={project}
        projectFlows={[team, single]}
        agents={[makeAgent()]}
        harnesses={harnesses}
        specs={[]}
        onAssignSlot={vi.fn()}
        onRunSingleAgentFlow={vi.fn().mockResolvedValue(null)}
      />,
    );

    const singleRow = screen.getByTestId(
      `flow-selector-card-${TEST_SINGLE_FLOW_ID}`,
    );
    const teamRow = screen.getByTestId(
      `flow-selector-card-${TEST_TEAM_FLOW_ID}`,
    );
    expect(singleRow.getAttribute('aria-pressed')).toBe('true');
    expect(teamRow.getAttribute('aria-pressed')).toBe('false');
    expect(singleRow.textContent).not.toContain(TEST_SINGLE_FLOW_ID);
    expect(teamRow.textContent).not.toContain(TEST_TEAM_FLOW_ID);
    expect(
      screen.getByTestId(`flow-slots-badge-${TEST_SINGLE_FLOW_ID}`).textContent,
    ).toBe('1 step');
    expect(
      screen.getByTestId(`flow-slots-badge-${TEST_TEAM_FLOW_ID}`).textContent,
    ).toBe('3 steps');

    const parallelTopology = buildBaseFlowTopology({
      project,
      flowView: {
        template: {
          id: 'tpl_parallel_fanout',
          name: 'Parallel Worktree Branches',
          summary: 'Two parallel branches in one step',
          role_slots: [
            {
              slot_key: 'branch_a',
              label: 'Branch A',
              description: 'Execute branch A',
              required_output: 'Code',
              required: true,
              turn_title: '1 Parallel Branches',
            },
            {
              slot_key: 'branch_b',
              label: 'Branch B',
              description: 'Execute branch B',
              required_output: 'Code',
              required: true,
              turn_title: '1 Parallel Branches',
            },
          ],
          slot_edges: [],
        },
        binding: {
          project_id: project.id,
          flow_template_id: 'tpl_parallel_fanout',
          slot_assignments: {},
          updated_at_utc_ms: 1,
        },
        ready_to_run: false,
        slot_readiness: [],
      },
      availableAgents: [],
      harnesses,
      disabled: false,
      onAssignSlot: vi.fn(),
    });

    const nodeA = parallelTopology.nodes.find((n) => n.id === 'slot-branch_a');
    const nodeB = parallelTopology.nodes.find((n) => n.id === 'slot-branch_b');
    expect(nodeA?.position.x).toBe(nodeB?.position.x);
    expect(nodeA?.position.y).toBeLessThan(nodeB?.position.y ?? 0);
    expect(
      parallelTopology.edges.map((e) => `${e.source}->${e.target}`),
    ).toEqual([
      'terminal-input->slot-branch_a',
      'slot-branch_a->terminal-output',
      'terminal-input->slot-branch_b',
      'slot-branch_b->terminal-output',
    ]);
  });

  it('shows workspace output copy for Git/non-Git folders and fetches finished run result_branches through the given apiClient', async () => {
    const siteFolder: LinkedFolder = {
      id: 'fld_site_02', path: '/Users/dev/site', label: 'Site', is_primary_output: false,
      access: 'ReadWrite', is_writable_on_disk: true, description: 'Marketing site',
    };
    const base = makeProject();
    const gitProject = makeProject({ linked_folders: [...base.linked_folders, siteFolder] });
    const harnesses = makeHarnesses();
    const flows = makeFlowsFixture(gitProject.id, { singleReady: true });
    const getRunMock = vi
      .fn<(runId: RunId) => Promise<RunDetailsResponse>>()
      .mockResolvedValue({
        summary: {
          run_id: 'run_89abcdef0123',
          flow_id: TEST_SINGLE_FLOW_ID,
          status: 'Succeeded',
          started_at_ms: 1_760_000_000_000,
          finished_at_ms: 1_760_000_001_000,
          total_tokens: { input_tokens: 10, output_tokens: 5 },
        },
        nodes: [],
        result_branches: [
          {
            node_id: 'worker',
            branch: 'prometheon/run-run_89ab',
            commit: 'abc1234',
          },
          {
            node_id: 'worker',
            branch: 'prometheon/run-run_89ab/site',
            commit: 'def5678',
            folder_id: 'fld_site_02',
          },
        ],
      });
    const fetchSpy = vi.spyOn(globalThis, 'fetch');

    try {
      render(
        <FlowsTab
          project={gitProject}
          projectFlows={flows}
          agents={[makeAgent()]}
          harnesses={harnesses}
          specs={[]}
          apiClient={{ getRun: getRunMock }}
          onAssignSlot={vi.fn()}
          onRunSingleAgentFlow={vi.fn().mockResolvedValue({
            run_id: 'run_89abcdef0123',
            flow_id: TEST_SINGLE_FLOW_ID,
            status: 'Succeeded',
          })}
        />,
      );

      expect(screen.getByTestId('flows-tab').textContent).toContain(
        'Git workspaces publish results on a new branch without changing your checkout; non-Git folders write directly to',
      );
      expect(screen.getByTestId('flows-tab').textContent).toContain(
        gitProject.root_path,
      );

      fireEvent.change(screen.getByTestId('single-agent-brief-input'), {
        target: { value: 'Ship feature' },
      });
      fireEvent.click(screen.getByTestId('run-single-agent-button'));

      await waitFor(() => {
        expect(
          screen.getByTestId('launched-run-result-branches').textContent,
        ).toContain('prometheon/run-run_89ab');
      });
      // The primary folder's branch stands alone; another folder's branch says which folder holds it.
      expect(
        screen.getAllByTestId('launched-run-result-branch-folder').map((el) => el.textContent),
      ).toEqual(['Site']);
      expect(
        screen.getByTestId('launched-run-result-branches').textContent,
      ).toContain('Siteprometheon/run-run_89ab/site');
      expect(getRunMock).toHaveBeenCalledWith('run_89abcdef0123');
      expect(fetchSpy).not.toHaveBeenCalled();
    } finally {
      fetchSpy.mockRestore();
    }
  });
});

describe('AgentsTab', () => {
  afterEach(() => {
    cleanup();
  });

  it('renders detected host CLI pills, triggers Refresh CLIs, displays CLI Missing badge, filters scopes, creates via drawer with zero credentials, and surfaces 409 agent_in_use on delete', async () => {
    const harnesses = makeHarnesses();
    const globalInstalledAgent = makeAgent({
      id: 'agt_global_ok',
      project_id: null,
      name: 'Claude Architect',
      role: 'System designer',
      runtime: {
        runtime_kind: 'cli_harness',
        provider: 'ClaudeCode',
        model: 'claude-sonnet-4-6',
        effort: 'High',
        system_prompt: '',
        main_prompt: '',
        tools: {
          read: true,
          edit: false,
          shell: false,
          web: false,
          library_item_ids: [],
        },
      },
    });
    const projectMissingCliAgent = makeAgent({
      id: 'agt_project_missing_cli',
      project_id: 'prj_01J_WORK',
      name: 'Codex Refactorer',
      role: 'Code reviewer',
      runtime: {
        runtime_kind: 'cli_harness',
        provider: 'Codex',
        model: 'gpt-5.4',
        effort: 'High',
        system_prompt: '',
        main_prompt: '',
        tools: {
          read: true,
          edit: true,
          shell: false,
          web: false,
          library_item_ids: [],
        },
      },
    });

    const onRefreshHarnesses = vi
      .fn<() => Promise<void>>()
      .mockResolvedValue(undefined);
    const onCreateAgent = vi
      .fn<(req: CreateAgentProfileRequest) => Promise<AgentProfile | null>>()
      .mockRejectedValueOnce(
        new Spec002ApiError(409, 'Agent name already exists', [
          {
            field: 'name',
            code: 'duplicate_name',
            message: 'An agent with this name already exists in scope.',
          },
        ]),
      )
      .mockImplementationOnce((req) =>
        Promise.resolve({
          ...globalInstalledAgent,
          id: 'agt_created_01',
          project_id: req.project_id ?? null,
          name: req.name,
          role: req.role,
          runtime: req.runtime,
          output_contract: req.output_contract,
          budgets: req.budgets,
        }),
      );
    const onUpdateAgent = vi
      .fn<
        (
          id: AgentId,
          req: UpdateAgentProfileRequest,
        ) => Promise<AgentProfile | null>
      >()
      .mockResolvedValue(globalInstalledAgent);
    const onDuplicateAgent = vi
      .fn<(agent: AgentProfile) => Promise<AgentProfile | null>>()
      .mockResolvedValue(globalInstalledAgent);
    const onDeleteAgent = vi
      .fn<(id: AgentId) => Promise<boolean>>()
      .mockRejectedValue(
        new Spec002ApiError(
          409,
          "Agent 'Claude Architect' is currently assigned to flow slot(s) and cannot be deleted: Prometheon App (flw_single_agent / worker)",
          [
            {
              field: 'id',
              code: 'agent_in_use',
              message:
                "Agent 'Claude Architect' is currently assigned to flow slot(s) and cannot be deleted: Prometheon App (flw_single_agent / worker)",
            },
          ],
        ),
      );

    const harnessClient: HarnessConfigApiClient = {
      listHarnesses: (): Promise<HarnessOverview[]> =>
        Promise.resolve([...harnesses]),
      refreshHarnesses: (): Promise<HarnessOverview[]> =>
        Promise.resolve([...harnesses]),
      seedDefaultAgents: (): Promise<AgentProfile[]> => Promise.resolve([]),
      getAgentConfigFile: (agentId: AgentId): Promise<AgentConfigFileDocument> =>
        Promise.resolve({
          agent_id: agentId,
          backing_kind: 'ConfigFile',
          harness_class: 'ClaudeCodeHarness',
          file_path: `agents/${agentId}.json`,
          config: null,
          raw_json: '{}',
        }),
      runHarnessCommand: (
        harnessId: HarnessId,
        req: RunHarnessCommandRequest,
      ): Promise<HarnessCommandReport> =>
        Promise.resolve({
          harness_id: harnessId,
          command: req.command,
          invoked: `${harnessId} ${req.command}`,
          exit_code: 0,
          timed_out: false,
          executed_at_utc_ms: 1_765_000_000_000,
          sections: [],
          raw: '',
        }),
      listFlowGraphTemplates: (): Promise<FlowGraph[]> => Promise.resolve([]),
    };

    const { container } = render(
      <AgentsTab
        projectId="prj_01J_WORK"
        projectName="Prometheon App"
        agents={[globalInstalledAgent, projectMissingCliAgent]}
        onRefreshHarnesses={onRefreshHarnesses}
        onCreateAgent={onCreateAgent}
        onUpdateAgent={onUpdateAgent}
        onDuplicateAgent={onDuplicateAgent}
        onDeleteAgent={onDeleteAgent}
        harnessClient={harnessClient}
      />,
    );

    // All 6 Host CLI pills rendered once listHarnesses resolves
    await waitFor(() => {
      expect(screen.getByTestId('provider-pill-ClaudeCode').textContent).toContain(
        'Claude Code',
      );
    });
    expect(screen.getByTestId('provider-pill-ClaudeCode').textContent).toContain(
      '2.1.0',
    );
    expect(screen.getByTestId('provider-pill-Codex').textContent).toContain(
      'Codex',
    );
    expect(
      screen.getByTestId('provider-pill-Antigravity').textContent,
    ).toContain('Antigravity');
    expect(screen.getByTestId('provider-pill-Pi').textContent).toContain('Pi');
    expect(screen.getByTestId('provider-pill-Hermes').textContent).toContain(
      'Hermes',
    );
    expect(screen.getByTestId('provider-pill-OpenCode').textContent).toContain(
      'OpenCode',
    );

    // Refresh CLIs button triggers callback
    fireEvent.click(screen.getByTestId('refresh-clis-button'));
    await waitFor(() => {
      expect(onRefreshHarnesses).toHaveBeenCalledTimes(1);
    });

    // Amber CLI Missing badge appears on agent backed by uninstalled Codex CLI
    const missingCard = screen.getByTestId('agent-card-agt_project_missing_cli');
    expect(
      within(missingCard).getByTestId('cli-missing-badge').textContent,
    ).toContain('Not installed');

    // Scope filter tabs filter cards cleanly
    fireEvent.click(screen.getByTestId('agent-scope-tab-project'));
    expect(screen.queryByTestId('agent-card-agt_global_ok')).toBeNull();
    expect(screen.getByTestId('agent-card-agt_project_missing_cli')).toBeTruthy();

    fireEvent.click(screen.getByTestId('agent-scope-tab-global'));
    expect(screen.getByTestId('agent-card-agt_global_ok')).toBeTruthy();
    expect(
      screen.queryByTestId('agent-card-agt_project_missing_cli'),
    ).toBeNull();

    fireEvent.click(screen.getByTestId('agent-scope-tab-all'));
    expect(screen.getByTestId('agent-card-agt_global_ok')).toBeTruthy();
    expect(screen.getByTestId('agent-card-agt_project_missing_cli')).toBeTruthy();

    // Open "+ New Agent" drawer
    fireEvent.click(screen.getByTestId('new-agent-button'));
    const drawer = screen.getByTestId('agent-profile-drawer');
    expect(drawer).toBeTruthy();

    // Zero credentials policy inside form drawer
    expect(container.querySelector('input[type="password"]')).toBeNull();

    fireEvent.change(within(drawer).getByLabelText(/^Name/i), {
      target: { value: 'Release QA' },
    });
    fireEvent.change(within(drawer).getByLabelText(/^Role/i), {
      target: { value: 'Quality verifier' },
    });

    // First submit triggers 409 server fieldError mapped inline into AgentProfileForm
    fireEvent.click(within(drawer).getByTestId('agent-form-submit'));
    await waitFor(() => {
      expect(
        within(drawer).getByText(
          'An agent with this name already exists in scope.',
        ),
      ).toBeTruthy();
    });

    // Second submit succeeds and closes the drawer
    fireEvent.click(within(drawer).getByTestId('agent-form-submit'));
    await waitFor(() => {
      expect(onCreateAgent).toHaveBeenCalledTimes(2);
      expect(screen.queryByTestId('agent-profile-drawer')).toBeNull();
    });

    const secondCall = onCreateAgent.mock.calls[1]?.[0];
    expect(secondCall?.name).toBe('Release QA');
    expect(secondCall?.role).toBe('Quality verifier');
    expect(secondCall?.project_id).toBe('prj_01J_WORK');

    // Edit action opens drawer prefilled with initialAgent and submits update payload
    fireEvent.click(screen.getByTestId('agent-edit-agt_global_ok'));
    const editDrawer = screen.getByTestId('agent-profile-drawer');
    expect(editDrawer.textContent).toContain('Edit Agent · Claude Architect');
    fireEvent.change(within(editDrawer).getByLabelText(/^Role/i), {
      target: { value: 'Principal systems architect' },
    });
    fireEvent.click(within(editDrawer).getByTestId('agent-form-submit'));
    await waitFor(() => {
      expect(onUpdateAgent).toHaveBeenCalledTimes(1);
      expect(screen.queryByTestId('agent-profile-drawer')).toBeNull();
    });
    expect(onUpdateAgent.mock.calls[0]?.[0]).toBe('agt_global_ok');
    expect(onUpdateAgent.mock.calls[0]?.[1].role).toBe(
      'Principal systems architect',
    );

    // Duplicate action works
    fireEvent.click(screen.getByTestId('agent-actions-menu-agt_global_ok'));
    fireEvent.click(screen.getByTestId('agent-duplicate-agt_global_ok'));
    await waitFor(() => {
      expect(onDuplicateAgent).toHaveBeenCalledWith(globalInstalledAgent);
    });

    // Delete action displays 409 agent_in_use ErrorBanner showing project & flow slot
    fireEvent.click(screen.getByTestId('agent-actions-menu-agt_global_ok'));
    fireEvent.click(screen.getByTestId('agent-delete-agt_global_ok'));
    fireEvent.click(screen.getByTestId('delete-impact-confirm'));
    await waitFor(() => {
      const errorBanner = screen.getByTestId('agents-error-banner');
      expect(errorBanner.textContent).toContain('Prometheon App');
      expect(errorBanner.textContent).toContain('flw_single_agent / worker');
    });
  });

  it('reuses AgentsTab cleanly in Global Agent Library mode (projectId === null)', () => {
    const globalAgent = makeAgent({ id: 'agt_g1', project_id: null });
    const projectOnlyAgent = makeAgent({
      id: 'agt_p1',
      project_id: 'prj_other',
      name: 'Private Worker',
    });

    render(
      <AgentsTab
        projectId={null}
        agents={[globalAgent, projectOnlyAgent]}
        onRefreshHarnesses={vi.fn()}
        onCreateAgent={vi.fn().mockResolvedValue(null)}
        onUpdateAgent={vi.fn().mockResolvedValue(null)}
        onDuplicateAgent={vi.fn().mockResolvedValue(null)}
        onDeleteAgent={vi.fn().mockResolvedValue(true)}
      />,
    );

    expect(screen.getByText('Global agent library')).toBeTruthy();
    expect(screen.queryByTestId('agent-scope-filter-tabs')).toBeNull();
    expect(screen.getByTestId('agent-card-agt_g1')).toBeTruthy();
    expect(screen.queryByTestId('agent-card-agt_p1')).toBeNull();
  });
});

describe('ProjectWorkspaceView', () => {
  afterEach(() => {
    cleanup();
  });

  it('renders project header metadata and switches smoothly across all 5 workspace tabs', async () => {
    const project = makeProject();
    const harnesses = makeHarnesses();
    const agents = [makeAgent()];
    const flows = makeFlowsFixture(project.id);
    const specs = makeSpecsFixture(project.id);
    const onBackToProjects = vi.fn<() => void>();

    function WorkspaceHarness(): ReactElement {
      const [activeTab, setActiveTab] = useState<ProjectWorkspaceTab>('flows');
      return (
        <ProjectWorkspaceView
          project={project}
          activeTab={activeTab}
          onSelectTab={setActiveTab}
          onBackToProjects={onBackToProjects}
          projectFlows={flows}
          agents={agents}
          harnesses={harnesses}
          specs={specs}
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
        />
      );
    }

    render(<WorkspaceHarness />);

    // Header bar shows project name, root_path badge, Git branch pill, and Back button
    expect(screen.getByTestId('workspace-project-name').textContent).toBe(
      'Prometheon App',
    );
    expect(screen.getByTestId('workspace-root-path-badge').textContent).toContain(
      '/Users/dev/prometheon-workspace',
    );
    expect(screen.getByTestId('workspace-git-branch-pill').textContent).toContain(
      'feat/002-projects-flows-agents',
    );

    fireEvent.click(screen.getByTestId('back-to-projects-button'));
    expect(onBackToProjects).toHaveBeenCalledTimes(1);

    // 1. Default tab is Flows
    expect(
      screen.getByTestId('workspace-tab-flows').getAttribute('aria-selected'),
    ).toBe('true');
    expect(await screen.findByTestId('flows-tab')).toBeTruthy();

    // 2. Switch to Agents
    fireEvent.click(screen.getByTestId('workspace-tab-agents'));
    expect(
      screen.getByTestId('workspace-tab-agents').getAttribute('aria-selected'),
    ).toBe('true');
    expect(await screen.findByTestId('agents-tab')).toBeTruthy();

    // 3. Switch to Specs
    fireEvent.click(screen.getByTestId('workspace-tab-specs'));
    expect(
      screen.getByTestId('workspace-tab-specs').getAttribute('aria-selected'),
    ).toBe('true');
    expect(await screen.findByTestId('specs-tab')).toBeTruthy();

    // 4. Switch to Instruction
    fireEvent.click(screen.getByTestId('workspace-tab-instruction'));
    expect(
      screen
        .getByTestId('workspace-tab-instruction')
        .getAttribute('aria-selected'),
    ).toBe('true');
    expect(await screen.findByTestId('instruction-tab')).toBeTruthy();

    // 5. Switch to Folders
    fireEvent.click(screen.getByTestId('workspace-tab-folders'));
    expect(
      screen.getByTestId('workspace-tab-folders').getAttribute('aria-selected'),
    ).toBe('true');
    expect(await screen.findByTestId('folders-tab')).toBeTruthy();
  });

  it('displays Non-Git badge when primary workspace folder has no git branch', () => {
    const nonGitProject = makeProject({
      linked_folders: [
        {
          id: 'fld_non_git',
          path: '/Users/dev/asset-studio',
          label: 'Asset Studio',
          is_primary_output: true,
          access: 'ReadWrite',
          is_writable_on_disk: true,
          git_branch: null,
          description: '',
        },
      ],
    });

    render(
      <ProjectWorkspaceView
        project={nonGitProject}
        onBackToProjects={vi.fn()}
        projectFlows={[]}
        agents={[]}
        harnesses={[]}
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
        onSaveInstruction={vi.fn().mockResolvedValue(nonGitProject)}
        onUpdateFolders={vi.fn().mockResolvedValue(nonGitProject)}
      />,
    );

    expect(screen.getByTestId('workspace-git-branch-pill').textContent).toContain(
      'Non-Git',
    );
  });
});
