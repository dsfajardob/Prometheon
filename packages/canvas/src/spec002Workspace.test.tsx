import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DEFAULT_CORE_INSTRUCTION } from '@prometheon/contracts';
import type {
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  CancelRunResponse,
  CompiledThemePack,
  CopySpecToProjectRequest,
  CopySpecToProjectResponse,
  CreateAgentProfileRequest,
  CreateProjectRequest,
  CreateProjectSpecRequest,
  FieldValidationError,
  FlowGraph,
  FlowSummary,
  FlowTemplate,
  FlowTemplateId,
  HarnessCapabilities,
  HarnessCommandReport,
  HarnessId,
  HarnessOverview,
  LinkedFolder,
  OutputKind,
  Project,
  ProjectFlowView,
  ProjectId,
  ProjectSpecDetail,
  ProjectSpecSummary,
  RunDetailsResponse,
  RunEvent,
  RunHarnessCommandRequest,
  RunProjectFlowRequest,
  SlotReadiness,
  SpecId,
  StartRunResponse,
  UpdateAgentProfileRequest,
  UpdateFlowBindingRequest,
  UpdateProjectRequest,
  UpdateProjectSpecRequest,
} from '@prometheon/contracts';
import {
  CORE_INSTRUCTION_WARN_CHARS,
  Spec002ApiError,
  createSpec003ApiClient,
  findBuiltInFlowGraphTemplate,
  useAgentRosterStore,
  useFlowGraphStore,
  useNavigationStore,
  useProjectStore,
  useRunTelemetryStore,
} from '@prometheon/domain';
import type {
  FlowApiClient,
  HarnessConfigApiClient,
  RunEventHandlers,
  Spec002ApiClient,
  Spec003ApiClient,
} from '@prometheon/domain';
import { clearActiveThemePack, setActiveThemePack } from '@prometheon/ui';
import { FlowWorkbench } from './index';

const TEST_SINGLE_FLOW_ID: FlowTemplateId = 'flw_single_agent';
const TEST_TEAM_FLOW_ID: FlowTemplateId = 'tpl_software_factory';

function outputContractKind(agent: AgentProfile): OutputKind {
  switch (agent.output_contract.kind) {
    case 'any':
      return 'Any';
    case 'text':
      return 'Text';
    case 'code':
      return 'Code';
    case 'data':
      return 'Data';
    case 'verdict':
      return 'Verdict';
    case 'asset':
      return 'Asset';
    case 'cards':
      return 'Cards';
    default:
      return agent.output_contract satisfies never;
  }
}

function makeDefaultTemplates(): readonly FlowTemplate[] {
  return [
    {
      id: TEST_SINGLE_FLOW_ID,
      name: 'Single Agent Flow',
      summary:
        'Execute a single agent profile on a brief or spec and write deliverables to the project folder.',
      role_slots: [
        {
          slot_key: 'worker',
          label: 'Worker Agent',
          description: 'Runs one-shot deliverables inside the project root.',
          required_output: null,
          required: true,
        },
      ],
    },
    {
      id: TEST_TEAM_FLOW_ID,
      name: 'Team Flow',
      summary:
        'Four-role engineering pipeline with a bounded Developer <-> QA Reviewer verification loop.',
      role_slots: [
        {
          slot_key: 'spec_writer',
          label: 'Spec Writer',
          description: 'Drafts crisp product and technical specifications.',
          required_output: 'Text',
          required: true,
        },
        {
          slot_key: 'planner',
          label: 'Planner',
          description: 'Breaks specifications into structured implementation tasks.',
          required_output: 'Data',
          required: true,
        },
        {
          slot_key: 'developer',
          label: 'Developer',
          description: 'Implements code changes in the project workspace.',
          required_output: 'Code',
          required: true,
        },
        {
          slot_key: 'qa_reviewer',
          label: 'QA Reviewer',
          description: 'Verifies code changes and returns Approve/Reject verdicts.',
          required_output: 'Verdict',
          required: true,
        },
      ],
    },
  ];
}

const EMPTY_HARNESS_CAPS: HarnessCapabilities = {
  structured_stream: false,
  system_prompt: false,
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
      capabilities: EMPTY_HARNESS_CAPS,
      commands: [],
      models,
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

function makeInitialHarnesses(options?: {
  readonly antigravityInstalled?: boolean;
}): HarnessOverview[] {
  const antigravityInstalled = options?.antigravityInstalled ?? false;
  return [
    makeHarness('ClaudeCode', 'Claude Code', 'claude', true, '2.1.0', [
      { id: 'claude-sonnet-4-6', label: 'Claude Sonnet 4.6', efforts: ['Low', 'Medium', 'High'] },
      { id: 'claude-opus-4-6', label: 'Claude Opus 4.6', efforts: ['Low', 'Medium', 'High', 'Max'] },
      { id: 'claude-haiku-3-5', label: 'Claude Haiku 3.5', efforts: [] },
    ]),
    makeHarness('Codex', 'Codex', 'codex', true, '0.9.1', [
      { id: 'gpt-5.4', label: 'GPT-5.4', efforts: ['Low', 'Medium', 'High', 'xhigh'] },
    ]),
    makeHarness(
      'Antigravity',
      'Antigravity',
      'agy',
      antigravityInstalled,
      antigravityInstalled ? '1.5.0' : null,
      [{ id: 'gemini-3.1-pro', label: 'Gemini 3.1 Pro', efforts: ['Low', 'Medium', 'High', 'Max'] }],
    ),
    makeHarness('Pi', 'Pi', 'pi', false),
    makeHarness('Hermes', 'Hermes', 'hermes', false),
    makeHarness('OpenCode', 'OpenCode', 'opencode', false),
  ];
}

function makeProjectFixture(overrides: Partial<Project> = {}): Project {
  const rootPath = overrides.root_path ?? '/Users/dev/prometheon-studio';
  const primaryFolder: LinkedFolder = {
    id: 'fld_primary_01',
    path: rootPath,
    label: 'Primary Root',
    is_primary_output: true,
    access: 'ReadWrite',
    is_writable_on_disk: true,
    git_branch: 'feat/002-projects-flows-agents',
    description: 'Primary deliverable root',
  };
  return {
    id: 'prj_01J_STUDIO',
    name: 'Prometheon Studio',
    description: 'Folder-backed orchestration workspace',
    root_path: rootPath,
    asset_output_subdir: 'outputs',
    linked_folders: [primaryFolder],
    core_instruction: DEFAULT_CORE_INSTRUCTION,
    created_at_utc_ms: 1_760_000_000_000,
    updated_at_utc_ms: 1_760_000_100_000,
    ...overrides,
  };
}

function makeAgentFixture(overrides: Partial<AgentProfile> = {}): AgentProfile {
  return {
    id: 'agt_01J_DEV',
    project_id: null,
    name: 'Code Implementer',
    role: 'Systems Engineer',
    avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness',
      provider: 'ClaudeCode',
      model: 'claude-sonnet-4-6',
      effort: 'High',
      system_prompt: 'Write clean, strictly typed code.',
      main_prompt: 'Deliver {{brief}} inside {{project.root_path}}.',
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
      check_command: 'cargo test',
    },
    budgets: {
      timeout_secs: 300,
      max_turns: 12,
      max_consults: 2,
    },
    created_at_utc_ms: 1_760_000_000_000,
    updated_at_utc_ms: 1_760_000_000_000,
    ...overrides,
  };
}

interface MockFlowApiHarness {
  readonly client: FlowApiClient;
  readonly connectRunEventsMock: ReturnType<
    typeof vi.fn<(runId: string, handlers: RunEventHandlers) => () => void>
  >;
  readonly getActiveHandlers: () => RunEventHandlers | null;
}

function createMockFlowApiClient(): MockFlowApiHarness {
  let activeHandlers: RunEventHandlers | null = null;
  const unsubscribeMock = vi.fn<() => void>();

  const connectRunEventsMock = vi
    .fn<(runId: string, handlers: RunEventHandlers) => () => void>()
    .mockImplementation((_runId: string, handlers: RunEventHandlers) => {
      activeHandlers = handlers;
      handlers.onStateChange?.('connected');
      return unsubscribeMock;
    });

  const client: FlowApiClient = {
    listFlows: vi.fn<() => Promise<FlowSummary[]>>().mockResolvedValue([]),
    getFlow: vi
      .fn<(id: string) => Promise<FlowGraph>>()
      .mockResolvedValue(findBuiltInFlowGraphTemplate('tpl_parallel_fanout')),
    saveFlow: vi
      .fn<(graph: FlowGraph) => Promise<FlowGraph>>()
      .mockImplementation((graph) => Promise.resolve(graph)),
    startRun: vi
      .fn<(flowId: string) => Promise<StartRunResponse>>()
      .mockImplementation((flowId) =>
        Promise.resolve({
          run_id: 'run_graph_01',
          flow_id: flowId,
          status: 'Queued',
        }),
      ),
    getRun: vi
      .fn<(runId: string) => Promise<RunDetailsResponse>>()
      .mockImplementation((runId) =>
        Promise.resolve({
          summary: {
            run_id: runId,
            flow_id: TEST_SINGLE_FLOW_ID,
            status: 'Running',
            started_at_ms: 1_760_000_000_000,
            finished_at_ms: null,
            total_tokens: { input_tokens: 0, output_tokens: 0 },
          },
          nodes: [],
        }),
      ),
    cancelRun: vi
      .fn<(runId: string) => Promise<CancelRunResponse>>()
      .mockImplementation((runId) =>
        Promise.resolve({ run_id: runId, cancelled: true }),
      ),
    assetUrl: (hash: string): string =>
      `http://127.0.0.1:4310/api/assets/${encodeURIComponent(hash)}`,
    fetchAssetText: (): Promise<string> => Promise.resolve(''),
    connectRunEvents: connectRunEventsMock,
  };

  return {
    client,
    connectRunEventsMock,
    getActiveHandlers: (): RunEventHandlers | null => activeHandlers,
  };
}

interface MockSpec002HarnessOptions {
  readonly initialProjects?: readonly Project[];
  readonly initialAgents?: readonly AgentProfile[];
  readonly initialHarnesses?: readonly HarnessOverview[];
  readonly refreshedHarnesses?: readonly HarnessOverview[];
  readonly serverDuplicateName?: string;
}

interface MockSpec002Harness {
  readonly client: Spec002ApiClient;
  readonly harnessClient: HarnessConfigApiClient;
  readonly listHarnessesMock: ReturnType<
    typeof vi.fn<() => Promise<HarnessOverview[]>>
  >;
  readonly refreshHarnessesMock: ReturnType<
    typeof vi.fn<() => Promise<HarnessOverview[]>>
  >;
  readonly listProjectsMock: ReturnType<typeof vi.fn<() => Promise<Project[]>>>;
  readonly createProjectMock: ReturnType<
    typeof vi.fn<(req: CreateProjectRequest) => Promise<Project>>
  >;
  readonly updateProjectMock: ReturnType<
    typeof vi.fn<(id: ProjectId, req: UpdateProjectRequest) => Promise<Project>>
  >;
  readonly updateProjectFlowBindingMock: ReturnType<
    typeof vi.fn<
      (
        projectId: ProjectId,
        flowId: FlowTemplateId,
        req: UpdateFlowBindingRequest,
      ) => Promise<ProjectFlowView>
    >
  >;
  readonly runSingleAgentFlowMock: ReturnType<
    typeof vi.fn<
      (
        projectId: ProjectId,
        req: RunProjectFlowRequest,
        flowId: FlowTemplateId,
      ) => Promise<StartRunResponse>
    >
  >;
  readonly createAgentMock: ReturnType<
    typeof vi.fn<(req: CreateAgentProfileRequest) => Promise<AgentProfile>>
  >;
  readonly deleteAgentMock: ReturnType<
    typeof vi.fn<(id: AgentId) => Promise<void>>
  >;
  readonly copySpecToProjectMock: ReturnType<
    typeof vi.fn<
      (
        specId: SpecId,
        req?: CopySpecToProjectRequest,
      ) => Promise<CopySpecToProjectResponse>
    >
  >;
}

function createStatefulMockSpec002Client(
  options: MockSpec002HarnessOptions = {},
): MockSpec002Harness {
  const templates = makeDefaultTemplates();
  let harnesses: HarnessOverview[] = [
    ...(options.initialHarnesses ?? makeInitialHarnesses()),
  ];
  const refreshedHarnesses = options.refreshedHarnesses;

  let projects: Project[] = [...(options.initialProjects ?? [])];
  let agents: AgentProfile[] = [...(options.initialAgents ?? [])];
  const specsByProject = new Map<ProjectId, ProjectSpecDetail[]>();
  const bindingsByProject = new Map<
    ProjectId,
    Map<FlowTemplateId, Record<string, AgentId>>
  >();

  let idSeq = 1;
  const nextId = (prefix: string): string => {
    const value = `${prefix}_${String(idSeq).padStart(3, '0')}`;
    idSeq += 1;
    return value;
  };

  function ensureBindings(
    projectId: ProjectId,
  ): Map<FlowTemplateId, Record<string, AgentId>> {
    let map = bindingsByProject.get(projectId);
    if (map === undefined) {
      map = new Map<FlowTemplateId, Record<string, AgentId>>();
      for (const tpl of templates) {
        map.set(tpl.id, {});
      }
      bindingsByProject.set(projectId, map);
    }
    return map;
  }

  for (const project of projects) {
    ensureBindings(project.id);
    specsByProject.set(project.id, []);
  }

  function buildFlowView(
    projectId: ProjectId,
    template: FlowTemplate,
    slotAssignments: Record<string, AgentId>,
  ): ProjectFlowView {
    const readiness: SlotReadiness[] = template.role_slots.map((slot) => {
      const assignedId = slotAssignments[slot.slot_key] ?? null;
      if (assignedId === null) {
        return {
          slot_key: slot.slot_key,
          agent_id: null,
          valid: !slot.required,
          issues: slot.required
            ? [
                {
                  field: `slot_assignments.${slot.slot_key}`,
                  code: 'slot_unassigned',
                  message: 'Unassigned required role slot',
                },
              ]
            : [],
        };
      }
      const agent = agents.find((item) => item.id === assignedId);
      if (agent === undefined) {
        return {
          slot_key: slot.slot_key,
          agent_id: assignedId,
          valid: false,
          issues: [
            {
              field: `slot_assignments.${slot.slot_key}`,
              code: 'agent_not_found',
              message: 'Assigned agent no longer exists',
            },
          ],
        };
      }
      const issues: FieldValidationError[] = [];
      if (
        slot.required_output !== undefined &&
        slot.required_output !== null &&
        outputContractKind(agent) !== slot.required_output
      ) {
        issues.push({
          field: `slot_assignments.${slot.slot_key}`,
          code: 'incompatible_output_contract',
          message: `Slot '${slot.slot_key}' requires output kind '${slot.required_output}', but agent '${agent.name}' outputs '${outputContractKind(agent)}'`,
        });
      }
      return {
        slot_key: slot.slot_key,
        agent_id: assignedId,
        valid: issues.length === 0,
        issues,
      };
    });

    const readyToRun = readiness.every((entry) => entry.valid);

    return {
      template,
      binding: {
        project_id: projectId,
        flow_template_id: template.id,
        slot_assignments: { ...slotAssignments },
        updated_at_utc_ms: 1_760_000_200_000,
      },
      ready_to_run: readyToRun,
      slot_readiness: readiness,
    };
  }

  const listHarnessesMock = vi
    .fn<() => Promise<HarnessOverview[]>>()
    .mockImplementation(async () => [...harnesses]);

  const refreshHarnessesMock = vi
    .fn<() => Promise<HarnessOverview[]>>()
    .mockImplementation(async () => {
      if (refreshedHarnesses !== undefined) {
        harnesses = [...refreshedHarnesses];
      }
      return [...harnesses];
    });

  const listProjectsMock = vi
    .fn<() => Promise<Project[]>>()
    .mockImplementation(async () => [...projects]);

  const createProjectMock = vi
    .fn<(req: CreateProjectRequest) => Promise<Project>>()
    .mockImplementation(async (req: CreateProjectRequest) => {
      if (req.root_path.includes('readonly')) {
        throw new Spec002ApiError(
          422,
          'Primary workspace folder is read-only',
          [
            {
              field: 'root_path',
              code: 'folder_not_writable',
              message: `Directory ${req.root_path} is not writable on disk.`,
            },
          ],
        );
      }

      const id = nextId('prj');
      const isNonGit = req.root_path.includes('non-git');
      const now = 1_760_000_500_000 + idSeq * 1000;
      const created: Project = {
        id,
        name: req.name.trim(),
        description: (req.description ?? '').trim(),
        root_path: req.root_path.trim(),
        asset_output_subdir: req.asset_output_subdir?.trim() || 'outputs',
        linked_folders: [
          {
            id: nextId('fld'),
            path: req.root_path.trim(),
            label: 'Primary Root',
            is_primary_output: true,
            access: 'ReadWrite',
            is_writable_on_disk: true,
            git_branch: isNonGit ? null : 'feat/002-projects-flows-agents',
            description: 'Primary deliverable root',
          },
        ],
        core_instruction: DEFAULT_CORE_INSTRUCTION,
        created_at_utc_ms: now,
        updated_at_utc_ms: now,
      };
      projects = [created, ...projects];
      ensureBindings(created.id);
      specsByProject.set(created.id, []);
      return created;
    });

  const updateProjectMock = vi
    .fn<(id: ProjectId, req: UpdateProjectRequest) => Promise<Project>>()
    .mockImplementation(async (id: ProjectId, req: UpdateProjectRequest) => {
      const existing = projects.find((item) => item.id === id);
      if (existing === undefined) {
        throw new Spec002ApiError(404, 'Project not found');
      }
      const nextLinkedFolders: LinkedFolder[] =
        req.linked_folders !== undefined && req.linked_folders !== null
          ? req.linked_folders.map((folderInput) => {
              const matched = existing.linked_folders.find(
                (entry) =>
                  (folderInput.id !== undefined &&
                    folderInput.id !== null &&
                    entry.id === folderInput.id) ||
                  entry.path === folderInput.path,
              );
              return {
                id:
                  folderInput.id !== undefined && folderInput.id !== null
                    ? folderInput.id
                    : nextId('fld'),
                path: folderInput.path,
                label: folderInput.label,
                is_primary_output: folderInput.is_primary_output,
                access: folderInput.access,
                is_writable_on_disk: matched?.is_writable_on_disk ?? true,
                git_branch: matched?.git_branch ?? null,
                description: folderInput.description ?? '',
              };
            })
          : existing.linked_folders;

      const updated: Project = {
        ...existing,
        name: req.name ?? existing.name,
        description: req.description ?? existing.description,
        asset_output_subdir:
          req.asset_output_subdir ?? existing.asset_output_subdir,
        core_instruction: req.core_instruction ?? existing.core_instruction,
        linked_folders: nextLinkedFolders,
        updated_at_utc_ms: existing.updated_at_utc_ms + 1000,
      };
      projects = projects.map((item) => (item.id === id ? updated : item));
      return updated;
    });

  const updateProjectFlowBindingMock = vi
    .fn<
      (
        projectId: ProjectId,
        flowId: FlowTemplateId,
        req: UpdateFlowBindingRequest,
      ) => Promise<ProjectFlowView>
    >()
    .mockImplementation(
      async (
        projectId: ProjectId,
        flowId: FlowTemplateId,
        req: UpdateFlowBindingRequest,
      ) => {
        const template = templates.find((item) => item.id === flowId);
        if (template === undefined) {
          throw new Spec002ApiError(404, 'Flow template not found');
        }
        const nextAssignments: Record<string, AgentId> = {};
        for (const [slotKey, agentId] of Object.entries(req.slot_assignments)) {
          if (agentId !== undefined) {
            nextAssignments[slotKey] = agentId;
          }
        }

        // Validate output contract compatibility per SPEC-002
        for (const slot of template.role_slots) {
          const assignedId = nextAssignments[slot.slot_key];
          if (assignedId === undefined) {
            continue;
          }
          const agent = agents.find((item) => item.id === assignedId);
          if (agent === undefined) {
            throw new Spec002ApiError(422, 'Flow slot binding validation failed', [
              {
                field: `slot_assignments.${slot.slot_key}`,
                code: 'agent_not_found',
                message: `Agent '${assignedId}' not found.`,
              },
            ]);
          }
          if (
            slot.required_output !== undefined &&
            slot.required_output !== null &&
            outputContractKind(agent) !== slot.required_output
          ) {
            throw new Spec002ApiError(422, 'Flow slot binding validation failed', [
              {
                field: `slot_assignments.${slot.slot_key}`,
                code: 'incompatible_output_contract',
                message: `Slot '${slot.slot_key}' requires output kind '${slot.required_output}', but agent '${agent.name}' outputs '${outputContractKind(agent)}'`,
              },
            ]);
          }
        }

        const projectMap = ensureBindings(projectId);
        projectMap.set(flowId, nextAssignments);
        return buildFlowView(projectId, template, nextAssignments);
      },
    );

  const runSingleAgentFlowMock = vi
    .fn<
      (
        projectId: ProjectId,
        req: RunProjectFlowRequest,
        flowId: FlowTemplateId,
      ) => Promise<StartRunResponse>
    >()
    .mockImplementation(async (_projectId, _req, flowId) => ({
      run_id: 'run_01J_SINGLE_LIVE',
      flow_id: flowId,
      status: 'Queued',
    }));

  const createAgentMock = vi
    .fn<(req: CreateAgentProfileRequest) => Promise<AgentProfile>>()
    .mockImplementation(async (req: CreateAgentProfileRequest) => {
      const normalized = req.name.trim().toLowerCase();
      const targetProject = req.project_id ?? null;

      if (
        options.serverDuplicateName !== undefined &&
        normalized === options.serverDuplicateName.trim().toLowerCase()
      ) {
        throw new Spec002ApiError(409, 'Agent name already exists', [
          {
            field: 'name',
            code: 'duplicate_name',
            message: `Agent name "${req.name.trim()}" is already registered on the server.`,
          },
        ]);
      }

      const duplicate = agents.find(
        (item) =>
          (item.project_id ?? null) === targetProject &&
          item.name.trim().toLowerCase() === normalized,
      );
      if (duplicate !== undefined) {
        throw new Spec002ApiError(409, 'Agent name already exists', [
          {
            field: 'name',
            code: 'duplicate_name',
            message: `An agent named "${req.name.trim()}" already exists in this scope.`,
          },
        ]);
      }

      const now = 1_760_000_600_000 + idSeq * 1000;
      const created: AgentProfile = {
        id: nextId('agt'),
        project_id: targetProject,
        name: req.name.trim(),
        role: req.role.trim(),
        avatar_cas_hash: req.avatar_cas_hash ?? null,
        runtime: req.runtime,
        output_contract: req.output_contract,
        budgets: req.budgets,
        created_at_utc_ms: now,
        updated_at_utc_ms: now,
      };
      agents = [...agents, created];
      return created;
    });

  const deleteAgentMock = vi
    .fn<(id: AgentId) => Promise<void>>()
    .mockImplementation(async (id: AgentId) => {
      for (const [projectId, flowMap] of bindingsByProject.entries()) {
        for (const [flowId, assignments] of flowMap.entries()) {
          for (const [slotKey, assignedId] of Object.entries(assignments)) {
            if (assignedId === id) {
              throw new Spec002ApiError(
                409,
                `Agent is bound to ${flowId}.${slotKey} in project ${projectId}. Unassign it before deleting.`,
                [
                  {
                    field: 'id',
                    code: 'agent_in_use',
                    message: `Bound to ${flowId} (${slotKey})`,
                  },
                ],
              );
            }
          }
        }
      }
      agents = agents.filter((item) => item.id !== id);
    });

  const copySpecToProjectMock = vi
    .fn<
      (
        specId: SpecId,
        req?: CopySpecToProjectRequest,
      ) => Promise<CopySpecToProjectResponse>
    >()
    .mockImplementation(
      async (specId: SpecId, req?: CopySpecToProjectRequest) => {
        for (const [projectId, details] of specsByProject.entries()) {
          const found = details.find((item) => item.spec.id === specId);
          if (found !== undefined) {
            const project = projects.find((p) => p.id === projectId);
            const rootPath = project?.root_path ?? '/Users/dev/project';
            const version = req?.version ?? found.spec.current_version;
            const versionEntry = found.versions.find(
              (v) => v.version === version,
            );
            return {
              written_path: `${rootPath}/docs/product-spec.md`,
              version,
              bytes_written: (versionEntry?.markdown_body ?? '').length,
            };
          }
        }
        throw new Spec002ApiError(404, 'Spec not found');
      },
    );

  const client: Spec002ApiClient = {
    listProjects: listProjectsMock,
    createProject: createProjectMock,
    getProject: async (id: ProjectId): Promise<Project> => {
      const found = projects.find((item) => item.id === id);
      if (found === undefined) {
        throw new Spec002ApiError(404, 'Project not found');
      }
      return found;
    },
    updateProject: updateProjectMock,
    deleteProject: async (id: ProjectId): Promise<void> => {
      projects = projects.filter((item) => item.id !== id);
      bindingsByProject.delete(id);
      specsByProject.delete(id);
    },
    listProjectRagStrategies: async () => [],
    listProjectSpecs: async (
      projectId: ProjectId,
      includeArchived?: boolean,
    ): Promise<ProjectSpecSummary[]> => {
      const list = specsByProject.get(projectId) ?? [];
      return list
        .map((item) => item.spec)
        .filter((spec) => includeArchived === true || spec.status !== 'Archived');
    },
    createProjectSpec: async (
      projectId: ProjectId,
      req: CreateProjectSpecRequest,
    ): Promise<ProjectSpecDetail> => {
      const specId = nextId('spc');
      const now = 1_760_000_700_000 + idSeq * 1000;
      const detail: ProjectSpecDetail = {
        spec: {
          id: specId,
          project_id: projectId,
          title: req.title.trim(),
          status: 'Draft',
          current_version: 1,
          updated_at_utc_ms: now,
        },
        versions: [
          {
            id: nextId('spv'),
            spec_id: specId,
            version: 1,
            markdown_body: req.markdown_body,
            author_label: req.author_label ?? 'user',
            created_at_utc_ms: now,
          },
        ],
      };
      const existing = specsByProject.get(projectId) ?? [];
      specsByProject.set(projectId, [detail, ...existing]);
      return detail;
    },
    getSpec: async (specId: SpecId): Promise<ProjectSpecDetail> => {
      for (const details of specsByProject.values()) {
        const found = details.find((item) => item.spec.id === specId);
        if (found !== undefined) {
          return found;
        }
      }
      throw new Spec002ApiError(404, 'Spec not found');
    },
    updateSpec: async (
      specId: SpecId,
      req: UpdateProjectSpecRequest,
    ): Promise<ProjectSpecDetail> => {
      for (const [projectId, details] of specsByProject.entries()) {
        const idx = details.findIndex((item) => item.spec.id === specId);
        if (idx !== -1) {
          const current = details[idx];
          if (current === undefined) {
            break;
          }
          const now = current.spec.updated_at_utc_ms + 1000;
          let nextVersion = current.spec.current_version;
          const nextVersions = [...current.versions];
          if (
            req.markdown_body !== undefined &&
            req.markdown_body !== null
          ) {
            nextVersion += 1;
            nextVersions.push({
              id: nextId('spv'),
              spec_id: specId,
              version: nextVersion,
              markdown_body: req.markdown_body,
              author_label: req.author_label ?? 'user',
              created_at_utc_ms: now,
            });
          }
          const updated: ProjectSpecDetail = {
            spec: {
              ...current.spec,
              title: req.title ?? current.spec.title,
              status: req.status ?? current.spec.status,
              current_version: nextVersion,
              updated_at_utc_ms: now,
            },
            versions: nextVersions,
          };
          const copy = [...details];
          copy[idx] = updated;
          specsByProject.set(projectId, copy);
          return updated;
        }
      }
      throw new Spec002ApiError(404, 'Spec not found');
    },
    copySpecToProject: copySpecToProjectMock,
    listFlowTemplates: async (): Promise<FlowTemplate[]> => [...templates],
    listProjectFlows: async (
      projectId: ProjectId,
    ): Promise<ProjectFlowView[]> => {
      const map = ensureBindings(projectId);
      return templates.map((tpl) =>
        buildFlowView(projectId, tpl, map.get(tpl.id) ?? {}),
      );
    },
    updateProjectFlowBinding: updateProjectFlowBindingMock,
    runSingleAgentFlow: runSingleAgentFlowMock,
    listAgents: async (projectId?: ProjectId): Promise<AgentProfile[]> => {
      if (projectId === undefined) {
        return agents.filter(
          (item) => item.project_id === undefined || item.project_id === null,
        );
      }
      return agents.filter(
        (item) =>
          item.project_id === undefined ||
          item.project_id === null ||
          item.project_id === projectId,
      );
    },
    createAgent: createAgentMock,
    getAgent: async (id: AgentId): Promise<AgentProfile> => {
      const found = agents.find((item) => item.id === id);
      if (found === undefined) {
        throw new Spec002ApiError(404, 'Agent not found');
      }
      return found;
    },
    updateAgent: async (
      id: AgentId,
      req: UpdateAgentProfileRequest,
    ): Promise<AgentProfile> => {
      const existing = agents.find((item) => item.id === id);
      if (existing === undefined) {
        throw new Spec002ApiError(404, 'Agent not found');
      }
      const updated: AgentProfile = {
        ...existing,
        name: req.name.trim(),
        role: req.role.trim(),
        avatar_cas_hash: req.avatar_cas_hash ?? null,
        runtime: req.runtime,
        output_contract: req.output_contract,
        budgets: req.budgets,
        updated_at_utc_ms: existing.updated_at_utc_ms + 1000,
      };
      agents = agents.map((item) => (item.id === id ? updated : item));
      return updated;
    },
    deleteAgent: deleteAgentMock,
  };

  const harnessClient: HarnessConfigApiClient = {
    listHarnesses: listHarnessesMock,
    refreshHarnesses: refreshHarnessesMock,
    seedDefaultAgents: async (): Promise<AgentProfile[]> => [...agents],
    getAgentConfigFile: async (
      agentId: AgentId,
    ): Promise<AgentConfigFileDocument> => ({
      agent_id: agentId,
      backing_kind: 'ConfigFile',
      harness_class: 'ClaudeCodeHarness',
      file_path: `agents/${agentId}.json`,
      config: null,
      raw_json: '{}',
    }),
    runHarnessCommand: async (
      harnessId: HarnessId,
      req: RunHarnessCommandRequest,
    ): Promise<HarnessCommandReport> => ({
      harness_id: harnessId,
      command: req.command,
      invoked: `${harnessId} ${req.command}`,
      exit_code: 0,
      timed_out: false,
      executed_at_utc_ms: 1_760_000_000_000,
      sections: [],
      raw: '',
    }),
    listFlowGraphTemplates: async (): Promise<FlowGraph[]> => [],
  };

  return {
    client,
    harnessClient,
    listHarnessesMock,
    refreshHarnessesMock,
    listProjectsMock,
    createProjectMock,
    updateProjectMock,
    updateProjectFlowBindingMock,
    runSingleAgentFlowMock,
    createAgentMock,
    deleteAgentMock,
    copySpecToProjectMock,
  };
}

function assertZeroCredentialInputs(container: HTMLElement): void {
  expect(container.querySelector('input[type="password"]')).toBeNull();
  const inputs = Array.from(container.querySelectorAll('input, textarea'));
  for (const element of inputs) {
    const name = (element.getAttribute('name') ?? '').toLowerCase();
    const placeholder = (element.getAttribute('placeholder') ?? '').toLowerCase();
    expect(name).not.toMatch(/api[_-]?key|secret|password|oauth/);
    expect(placeholder).not.toMatch(/api[_ ]?key|sk-|secret token/);
  }
}

const SIDEBAR_THEME_PACK: CompiledThemePack = {
  id: 'test-sidebar',
  version: '1.0.0',
  modes: ['light', 'dark'],
  compiled_hash: 'h_sidebar',
  stylesheet: '',
  runtime: { slots: { 'nav.model': 'sidebar' } },
};

beforeEach(() => {
  setActiveThemePack(SIDEBAR_THEME_PACK);
  useNavigationStore.getState().resetNavigation();
  useFlowGraphStore
    .getState()
    .loadFlow(findBuiltInFlowGraphTemplate('tpl_parallel_fanout'));
  useRunTelemetryStore.getState().reset();
  useProjectStore.getState().reset();
  useAgentRosterStore.getState().reset();
});

afterEach(() => {
  cleanup();
  clearActiveThemePack();
  vi.restoreAllMocks();
});

describe('SPEC-002 End-to-End Workspace Shell Integration (1440x900)', () => {
  it('1) creates a folder-backed Project on Home with 422 read-only guard, opens 5-tab ProjectWorkspaceView, and syncs Sidebar Project Switcher', async () => {
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);

    const existingNonGit = makeProjectFixture({
      id: 'prj_existing_assets',
      name: '3D Media Assets',
      root_path: '/Users/dev/media-assets',
      updated_at_utc_ms: 1_760_000_050_000,
      linked_folders: [
        {
          id: 'fld_media_01',
          path: '/Users/dev/media-assets',
          label: 'Primary Assets',
          is_primary_output: true,
          access: 'ReadWrite',
          is_writable_on_disk: true,
          git_branch: null,
          description: 'Non-Git 3D asset root',
        },
      ],
    });

    const flowApi = createMockFlowApiClient();
    const spec002 = createStatefulMockSpec002Client({
      initialProjects: [existingNonGit],
    });
    const spec003: Spec003ApiClient = {
      ...createSpec003ApiClient('http://127.0.0.1:4310'),
      browseDirectory: vi.fn(async () => ({
        current_path: '/Users/dev',
        parent_path: '/Users',
        is_writable_on_disk: true,
        git_branch: null,
        shortcuts: [{ label: 'Dev', path: '/Users/dev' }],
        entries: [
          {
            name: 'prometheon-core',
            path: '/Users/dev/prometheon-core',
            is_writable_on_disk: true,
            git_branch: 'feat/002-projects-flows-agents',
            is_hidden: false,
          },
        ],
      })),
      checkDirectory: vi.fn(async (path: string) => ({
        canonical_path: path,
        is_writable_on_disk: true,
        git_branch: 'feat/002-projects-flows-agents',
      })),
    };

    const { container } = render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={flowApi.client}
        spec002Client={spec002.client}
        spec003Client={spec003}
        harnessClient={spec002.harnessClient}
      />,
    );

    await waitFor(() => {
      expect(spec002.listProjectsMock).toHaveBeenCalledTimes(1);
      expect(spec002.listHarnessesMock).toHaveBeenCalledTimes(1);
    });

    // Sidebar switcher hydrates existing Non-Git workspace
    expect(
      screen.getByTestId('workspace-switcher-item-prj_existing_assets'),
    ).toBeTruthy();
    expect(
      screen.getByTestId('workspace-switcher-git-prj_existing_assets')
        .textContent,
    ).toContain('Non-Git');

    // Navigate to Home -> "Open project" launches FolderPickerModal first, then opens Create Project dialog
    fireEvent.click(screen.getByTestId('nav-item-home'));
    expect(screen.getByTestId('page-home')).toBeTruthy();
    expect(screen.getByTestId('home-overview-page')).toBeTruthy();
    fireEvent.click(screen.getByTestId('home-open-project-button'));
    const pickerModal = await screen.findByTestId('folder-picker-modal');
    await waitFor(() => {
      expect(within(pickerModal).getByText('prometheon-core')).toBeTruthy();
    });
    fireEvent.click(within(pickerModal).getByText('prometheon-core'));
    fireEvent.click(within(pickerModal).getByTestId('folder-picker-confirm'));
    expect(await screen.findByTestId('new-project-form')).toBeTruthy();

    // Attempt creation on read-only folder -> 422 inline field error on root_path
    fireEvent.change(screen.getByLabelText(/Project Name/i), {
      target: { value: 'Readonly Workspace' },
    });
    fireEvent.change(screen.getByLabelText(/Workspace Root Folder/i), {
      target: { value: '/mnt/readonly-folder' },
    });
    fireEvent.click(screen.getByTestId('create-project-submit'));

    await waitFor(() => {
      const rootErr = screen.getByTestId('new-project-root-path-error');
      expect(rootErr.textContent).toContain(
        'Directory /mnt/readonly-folder is not writable on disk.',
      );
    });
    expect(screen.queryByTestId('project-workspace-view')).toBeNull();

    // Fix root_path to writable Git folder -> succeeds and opens 5-tab ProjectWorkspaceView
    fireEvent.change(screen.getByLabelText(/Project Name/i), {
      target: { value: 'Prometheon Core' },
    });
    fireEvent.change(screen.getByLabelText(/Workspace Root Folder/i), {
      target: { value: '/Users/dev/prometheon-core' },
    });
    fireEvent.click(screen.getByTestId('create-project-submit'));

    await waitFor(() => {
      expect(screen.getByTestId('project-workspace-view')).toBeTruthy();
    });

    expect(screen.getByTestId('workspace-project-name').textContent).toBe(
      'Prometheon Core',
    );
    expect(screen.getByTestId('workspace-root-path-badge').textContent).toContain(
      '/Users/dev/prometheon-core',
    );
    expect(screen.getByTestId('workspace-git-branch-pill').textContent).toContain(
      'feat/002-projects-flows-agents',
    );

    // Focused tabs exist (including Overview)
    expect(screen.getByTestId('workspace-tab-overview')).toBeTruthy();
    expect(screen.getByTestId('workspace-tab-flows')).toBeTruthy();
    expect(screen.getByTestId('workspace-tab-agents')).toBeTruthy();
    expect(screen.getByTestId('workspace-tab-specs')).toBeTruthy();
    expect(screen.getByTestId('workspace-tab-instruction')).toBeTruthy();
    expect(screen.getByTestId('workspace-tab-folders')).toBeTruthy();

    // Sidebar switcher lists the new Git project and switches back/forth cleanly
    const createdProjectId = useProjectStore.getState().activeProjectId;
    expect(createdProjectId).not.toBeNull();
    if (createdProjectId !== null) {
      expect(
        screen.getByTestId(`workspace-switcher-root-${createdProjectId}`)
          .textContent,
      ).toBe('/Users/dev/prometheon-core');
      expect(
        screen.getByTestId(`workspace-switcher-git-${createdProjectId}`)
          .textContent,
      ).toContain('feat/002-projects-flows-agents');

      fireEvent.click(screen.getByTestId('back-to-projects-button'));
      await waitFor(() => {
        expect(screen.getByTestId('projects-directory')).toBeTruthy();
      });

      fireEvent.click(
        screen.getByTestId(`workspace-switcher-item-${createdProjectId}`),
      );
      await waitFor(() => {
        expect(screen.getByTestId('project-workspace-view')).toBeTruthy();
      });
    }

    assertZeroCredentialInputs(container);
  });

  it('2) drives Global Agent Library & Project Agents tab: Refresh CLIs, disabled uninstalled CLI, catalog effort vs custom model, 409 duplicate name, create card, and 409 bound delete', async () => {
    const project = makeProjectFixture();
    const boundAgent = makeAgentFixture({
      id: 'agt_bound_worker',
      name: 'Bound Worker',
      role: 'Core Worker',
    });

    const flowApi = createMockFlowApiClient();
    const spec002 = createStatefulMockSpec002Client({
      initialProjects: [project],
      initialAgents: [boundAgent],
      initialHarnesses: makeInitialHarnesses({ antigravityInstalled: false }),
      refreshedHarnesses: makeInitialHarnesses({ antigravityInstalled: true }),
      serverDuplicateName: 'Server Duplicate',
    });

    // Pre-bind boundAgent to Single Agent Flow so Delete triggers 409 agent_in_use
    await spec002.client.updateProjectFlowBinding(
      project.id,
      TEST_SINGLE_FLOW_ID,
      { slot_assignments: { worker: boundAgent.id } },
    );

    const { container } = render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={flowApi.client}
        spec002Client={spec002.client}
        harnessClient={spec002.harnessClient}
      />,
    );

    await waitFor(() => {
      expect(spec002.listHarnessesMock).toHaveBeenCalledTimes(1);
    });

    // Click Global Agent Library shortcut in Left Activity Rail -> opens page-agents
    fireEvent.click(screen.getByTestId('sidebar-global-agent-library'));
    expect(await screen.findByTestId('page-agents')).toBeTruthy();
    expect((await screen.findByTestId('agents-tab')).getAttribute('data-scope')).toBe(
      'global',
    );
    await waitFor(() => {
      expect(
        screen.getByTestId('provider-pill-ClaudeCode').textContent,
      ).toContain('2.1.0');
    });
    expect(
      screen.getByTestId('provider-pill-Antigravity').textContent,
    ).toContain('Not installed');

    // Refresh CLIs -> one call to POST /api/harnesses/refresh (no second GET /api/harnesses)
    fireEvent.click(screen.getByTestId('refresh-clis-button'));
    await waitFor(() => {
      expect(spec002.refreshHarnessesMock).toHaveBeenCalledTimes(1);
      expect(
        screen.getByTestId('provider-pill-Antigravity').textContent,
      ).toContain('1.5.0');
    });
    expect(spec002.listHarnessesMock).toHaveBeenCalledTimes(1);

    // Open "+ New Agent" drawer
    fireEvent.click(screen.getByTestId('new-agent-button'));
    expect(screen.getByTestId('agent-profile-drawer')).toBeTruthy();
    expect(screen.getByTestId('agent-profile-form')).toBeTruthy();
    assertZeroCredentialInputs(container);

    // Uninstalled CLI (Pi) is disabled in native <select>
    const providerSelect = screen.getByLabelText(/^Provider/i);
    const piOption = providerSelect.querySelector('option[value="Pi"]');
    expect(piOption instanceof HTMLOptionElement && piOption.disabled).toBe(
      true,
    );

    // Catalog model with empty supported_efforts disables Effort <select>
    const modelSelect = screen.getByLabelText(/^Model/i);
    fireEvent.change(modelSelect, { target: { value: 'claude-haiku-3-5' } });
    const effortSelect = screen.getByLabelText(/Effort/i);
    expect(
      effortSelect instanceof HTMLSelectElement && effortSelect.disabled,
    ).toBe(true);

    // Catalog model claude-sonnet-4-6 restricts efforts to Low/Medium/High (no Max)
    fireEvent.change(modelSelect, { target: { value: 'claude-sonnet-4-6' } });
    expect(
      effortSelect instanceof HTMLSelectElement && effortSelect.disabled,
    ).toBe(false);
    const sonnetEffortValues = Array.from(
      effortSelect.querySelectorAll('option'),
    ).map((opt) => opt.value);
    expect(sonnetEffortValues).toEqual(['', 'Low', 'Medium', 'High']);
    expect(sonnetEffortValues.includes('Max')).toBe(false);

    // Custom free-text model unlocks all effort levels including Max
    fireEvent.change(modelSelect, { target: { value: '__custom__' } });
    fireEvent.change(screen.getByLabelText(/Custom Model Name/i), {
      target: { value: 'claude-experimental-v2' },
    });
    const customEffortValues = Array.from(
      effortSelect.querySelectorAll('option'),
    ).map((opt) => opt.value);
    expect(customEffortValues).toEqual(['', 'Low', 'Medium', 'High', 'Max']);
    fireEvent.change(effortSelect, { target: { value: 'Max' } });

    // Trigger server 409 duplicate name error inline
    fireEvent.change(screen.getByLabelText(/^Name/i), {
      target: { value: 'Server Duplicate' },
    });
    fireEvent.change(screen.getByLabelText(/^Role/i), {
      target: { value: 'Architect' },
    });
    fireEvent.click(screen.getByTestId('agent-form-submit'));

    await waitFor(() => {
      const nameError = container.querySelector('#agent-name-error');
      expect(nameError?.textContent).toContain('already registered');
    });
    // Drawer stays open on 409
    expect(screen.getByTestId('agent-profile-drawer')).toBeTruthy();

    // Fix name -> succeeds, closes drawer, and renders AgentCard in roster grid
    fireEvent.change(screen.getByLabelText(/^Name/i), {
      target: { value: 'Release Architect' },
    });
    fireEvent.click(screen.getByTestId('agent-form-submit'));

    await waitFor(() => {
      expect(screen.queryByTestId('agent-profile-drawer')).toBeNull();
      expect(screen.getByTestId('agents-roster-grid').textContent).toContain(
        'Release Architect',
      );
    });

    // Attempting to delete the bound agent surfaces 409 agent_in_use banner
    fireEvent.click(screen.getByTestId('agent-actions-menu-agt_bound_worker'));
    fireEvent.click(screen.getByTestId('agent-delete-agt_bound_worker'));
    fireEvent.click(screen.getByTestId('delete-impact-confirm'));
    await waitFor(() => {
      expect(spec002.deleteAgentMock).toHaveBeenCalledWith('agt_bound_worker');
      expect(screen.getByTestId('agents-error-banner').textContent).toContain(
        'Unassign it before deleting',
      );
    });
    expect(screen.getByTestId('agent-card-agt_bound_worker')).toBeTruthy();

    // Switch into Project Agents tab via sidebar project switcher
    fireEvent.click(
      screen.getByTestId(`workspace-switcher-item-${project.id}`),
    );
    await waitFor(() => {
      expect(screen.getByTestId('project-workspace-view')).toBeTruthy();
    });
    fireEvent.click(screen.getByTestId('workspace-tab-agents'));
    expect((await screen.findByTestId('agents-tab')).getAttribute('data-scope')).toBe(
      'project',
    );
    expect(screen.getByTestId('agent-scope-filter-tabs')).toBeTruthy();
    assertZeroCredentialInputs(container);
  });

  it('3) enforces a team flow\'s 422 output check and Run disabled while a slot is unassigned, and runs Single Agent Flow with live WebSocket telemetry streaming into Watch', async () => {
    const project = makeProjectFixture();
    const textAgent = makeAgentFixture({
      id: 'agt_spec_writer',
      name: 'Spec Author',
      role: 'Product Writer',
      output_contract: { kind: 'text', expected_files: ['docs/spec.md'] },
    });
    const codeAgent = makeAgentFixture({
      id: 'agt_code_dev',
      name: 'Rust Developer',
      role: 'Systems Coder',
      output_contract: { kind: 'code', check_command: 'cargo test' },
    });

    const flowApi = createMockFlowApiClient();
    const spec002 = createStatefulMockSpec002Client({
      initialProjects: [project],
      initialAgents: [textAgent, codeAgent],
    });

    const { container } = render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={flowApi.client}
        spec002Client={spec002.client}
        harnessClient={spec002.harnessClient}
      />,
    );

    await waitFor(() => {
      expect(
        screen.getByTestId(`workspace-switcher-item-${project.id}`),
      ).toBeTruthy();
    });

    // Open project workspace -> defaults to Overview tab; switch to Flows tab
    fireEvent.click(
      screen.getByTestId(`workspace-switcher-item-${project.id}`),
    );
    await waitFor(() => {
      expect(screen.getByTestId('project-workspace-view')).toBeTruthy();
    });
    fireEvent.click(screen.getByTestId('workspace-tab-flows'));
    await waitFor(() => {
      expect(screen.getByTestId('flows-tab')).toBeTruthy();
      expect(
        screen.getByTestId(`flow-selector-card-${TEST_SINGLE_FLOW_ID}`),
      ).toBeTruthy();
      expect(
        screen.getByTestId(`flow-selector-card-${TEST_TEAM_FLOW_ID}`),
      ).toBeTruthy();
    });

    // 1. Switch to Software Factory flow definition
    fireEvent.click(
      screen.getByTestId(`flow-selector-card-${TEST_TEAM_FLOW_ID}`),
    );

    const teamRunBtn = screen.getByTestId('run-single-agent-button');
    expect(teamRunBtn instanceof HTMLButtonElement && teamRunBtn.disabled).toBe(
      true,
    );

    // Assign Text agent to developer slot (requires Code) -> 422 error banner
    fireEvent.change(screen.getByTestId('base-flow-slot-select-developer'), {
      target: { value: textAgent.id },
    });
    await waitFor(() => {
      expect(screen.getByTestId('flows-error-banner').textContent).toContain(
        "requires output kind 'Code'",
      );
    });

    // Assign Code agent to developer slot -> succeeds
    fireEvent.change(screen.getByTestId('base-flow-slot-select-developer'), {
      target: { value: codeAgent.id },
    });
    await waitFor(() => {
      expect(
        screen.getByTestId('base-flow-ready-developer').textContent,
      ).toContain('Ready');
    });

    // 2. Switch to Single Agent Flow, bind worker, launch run, and stream telemetry into Watch
    fireEvent.click(
      screen.getByTestId(`flow-selector-card-${TEST_SINGLE_FLOW_ID}`),
    );

    fireEvent.change(screen.getByTestId('base-flow-slot-select-worker'), {
      target: { value: codeAgent.id },
    });
    await waitFor(() => {
      expect(
        screen.getByTestId(`flow-readiness-badge-${TEST_SINGLE_FLOW_ID}`)
          .textContent,
      ).toBe('Ready');
    });

    fireEvent.change(screen.getByTestId('single-agent-brief-input'), {
      target: { value: 'Add deterministic health probe and test suite' },
    });
    fireEvent.click(screen.getByTestId('run-single-agent-button'));

    await waitFor(() => {
      expect(spec002.runSingleAgentFlowMock).toHaveBeenCalledWith(
        project.id,
        {
          brief: 'Add deterministic health probe and test suite',
          spec_id: null,
        },
        TEST_SINGLE_FLOW_ID,
      );
      expect(flowApi.connectRunEventsMock).toHaveBeenCalledWith(
        'run_01J_SINGLE_LIVE',
        expect.any(Object),
      );
      expect(screen.getByTestId('launched-run-id').textContent).toBe(
        'run_01J_SINGLE_LIVE',
      );
    });

    // Stream live RunEvents over mocked WebSocket subscription
    const wsHandlers = flowApi.getActiveHandlers();
    expect(wsHandlers).not.toBeNull();
    const liveEvents: readonly RunEvent[] = [
      {
        RunStateChanged: {
          run_id: 'run_01J_SINGLE_LIVE',
          status: 'Running',
          timestamp_unix_ms: 1_760_000_800_000,
          error: null,
        },
      },
      {
        NodeStateChanged: {
          run_id: 'run_01J_SINGLE_LIVE',
          node_id: 'worker',
          status: 'Running',
          iteration: 1,
          timestamp_unix_ms: 1_760_000_800_100,
          error: null,
        },
      },
      {
        NodeTelemetry: {
          run_id: 'run_01J_SINGLE_LIVE',
          node_id: 'worker',
          iteration: 1,
          token_usage: { input_tokens: 420, output_tokens: 180 },
          run_tokens: { input_tokens: 420, output_tokens: 180 },
          quota_status: 'Healthy',
        },
      },
      {
        NodeLogChunk: {
          run_id: 'run_01J_SINGLE_LIVE',
          node_id: 'worker',
          stream: 'Stdout',
          text: 'Writing src/health.rs into /Users/dev/prometheon-studio',
          timestamp_unix_ms: 1_760_000_800_200,
        },
      },
    ];

    act(() => {
      for (const evt of liveEvents) {
        wsHandlers?.onEvent(evt);
      }
    });

    // Sidebar Watch live indicator dot activates
    expect(screen.getByTestId('nav-watch-live-dot')).toBeTruthy();

    // Click "Watch Telemetry" -> switches to Watch page showing live status, tokens, and logs
    fireEvent.click(screen.getByTestId('watch-launched-run-button'));
    expect(screen.getByTestId('page-watch')).toBeTruthy();
    const watchSummary = screen.getByTestId('watch-active-run');
    expect(watchSummary.textContent).toContain('run_01J_SINGLE_LIVE');
    expect(watchSummary.textContent).toContain('Running');
    expect(watchSummary.textContent).toContain('WS: connected');
    expect(watchSummary.textContent).toContain('420 in');
    expect(watchSummary.textContent).toContain('180 out');
    expect(screen.getByTestId('watch-live-logs').textContent).toContain(
      'Writing src/health.rs into /Users/dev/prometheon-studio',
    );
    assertZeroCredentialInputs(container);
  });

  it('4) exercises Specs (v1 -> v2 -> Copy to project), Instruction (empty headings + >8000 char warning), Folders (root_path + Git + linked folder), and zero credentials', async () => {
    const project = makeProjectFixture();
    const flowApi = createMockFlowApiClient();
    const spec002 = createStatefulMockSpec002Client({
      initialProjects: [project],
    });

    const { container } = render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={flowApi.client}
        spec002Client={spec002.client}
        harnessClient={spec002.harnessClient}
      />,
    );

    await waitFor(() => {
      expect(
        screen.getByTestId(`workspace-switcher-item-${project.id}`),
      ).toBeTruthy();
    });

    fireEvent.click(
      screen.getByTestId(`workspace-switcher-item-${project.id}`),
    );
    await waitFor(() => {
      expect(screen.getByTestId('project-workspace-view')).toBeTruthy();
    });

    // --- SPECS TAB ---
    fireEvent.click(screen.getByTestId('workspace-tab-specs'));
    expect(await screen.findByTestId('specs-tab')).toBeTruthy();

    fireEvent.click(screen.getByTestId('new-spec-button'));
    fireEvent.change(screen.getByLabelText(/^Title/i), {
      target: { value: 'SPEC-002 Integration Spec' },
    });
    fireEvent.change(screen.getByTestId('new-spec-body'), {
      target: { value: '# Version 1\n\nInitial acceptance criteria.' },
    });
    fireEvent.click(screen.getByTestId('new-spec-submit'));

    await waitFor(() => {
      expect(screen.getByTestId('spec-editor-panel')).toBeTruthy();
      expect(screen.getByTestId('specs-list').textContent).toContain(
        'SPEC-002 Integration Spec',
      );
    });

    // Append v2
    fireEvent.change(screen.getByTestId('spec-editor-body'), {
      target: { value: '# Version 2\n\nExpanded deliverables and metrics.' },
    });
    fireEvent.click(screen.getByTestId('spec-save-version-button'));

    await waitFor(() => {
      const versionSelect = screen.getByTestId('spec-version-select');
      expect(versionSelect.textContent).toContain('v2');
      expect(versionSelect.textContent).toContain('v1');
    });

    // Click "Copy to project"
    fireEvent.click(screen.getByTestId('spec-copy-to-project-button'));
    await waitFor(() => {
      expect(spec002.copySpecToProjectMock).toHaveBeenCalledTimes(1);
      expect(screen.getByTestId('spec-copy-confirmation').textContent).toContain(
        '/Users/dev/prometheon-studio/docs/product-spec.md',
      );
    });
    assertZeroCredentialInputs(container);

    // --- INSTRUCTION TAB ---
    fireEvent.click(screen.getByTestId('workspace-tab-instruction'));
    expect(await screen.findByTestId('instruction-tab')).toBeTruthy();

    // Seeded 3 default empty headings -> effectively empty / omitted at runtime
    expect(screen.getByTestId('instruction-status-pill').textContent).toContain(
      'Empty default headings — omitted at runtime',
    );
    expect(screen.getByTestId('composition-layer-2').textContent).toContain(
      'Omitted (0 tokens)',
    );

    // Exceed 8,000 chars -> renders non-blocking warning and saves cleanly
    const longInstruction = `## Global rules\n\n${'X'.repeat(CORE_INSTRUCTION_WARN_CHARS + 50)}`;
    fireEvent.change(screen.getByTestId('instruction-textarea'), {
      target: { value: longInstruction },
    });
    expect(screen.getByTestId('instruction-tab').textContent).toContain(
      'Instruction exceeds 8,000 characters',
    );
    expect(screen.getByTestId('instruction-status-pill').textContent).toContain(
      'Active',
    );

    fireEvent.click(screen.getByTestId('save-instruction-button'));
    await waitFor(() => {
      expect(spec002.updateProjectMock).toHaveBeenCalledWith(project.id, {
        core_instruction: longInstruction,
      });
    });
    assertZeroCredentialInputs(container);

    // --- FOLDERS TAB ---
    fireEvent.click(screen.getByTestId('workspace-tab-folders'));
    expect(await screen.findByTestId('folders-tab')).toBeTruthy();
    expect(screen.getByTestId('primary-root-path').textContent).toBe(
      '/Users/dev/prometheon-studio',
    );
    expect(screen.getByTestId('primary-git-branch-pill').textContent).toContain(
      'feat/002-projects-flows-agents',
    );
    expect(screen.getByTestId('primary-access-badge').textContent).toContain(
      'ReadWrite',
    );

    // Link an additional ReadOnly reference folder
    fireEvent.change(screen.getByLabelText(/Folder Path/i), {
      target: { value: '/Users/dev/shared-design-docs' },
    });
    fireEvent.change(screen.getByLabelText(/^Label/i), {
      target: { value: 'Design Reference' },
    });
    fireEvent.click(screen.getByTestId('link-folder-submit'));

    await waitFor(() => {
      expect(screen.getByTestId('linked-folders-list').textContent).toContain(
        'Design Reference',
      );
      expect(screen.getByTestId('linked-folders-list').textContent).toContain(
        '/Users/dev/shared-design-docs',
      );
    });
    assertZeroCredentialInputs(container);
  });
});
