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
import type {
  AgentConfigFile,
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  AttentionItem,
  BrowseDirectoryResponse,
  CheckDirectoryResponse,
  CancelRunResponse,
  CardId,
  CreateDirectoryRequest,
  CreateProjectRequest,
  CreateProjectSpecRequest,
  CreateSessionCardRequest,
  CreateSessionRequest,
  CreateSessionTurnInput,
  DetectedProvider,
  FlowConfigFile,
  FlowConfigFileDocument,
  FlowGraph,
  FlowId,
  FlowSummary,
  FlowTemplate,
  FlowTemplateId,
  HarnessCapabilities,
  HarnessCommandReport,
  HarnessId,
  HarnessOverview,
  Project,
  ProjectFlowView,
  ProjectId,
  ProjectSpecDetail,
  ProjectSpecSummary,
  RunDetailsResponse,
  RunHarnessCommandRequest,
  RunSingleAgentFlowRequest,
  Session,
  SessionCard,
  SessionId,
  SessionTemplateConfigFile,
  SessionTemplateDocument,
  SessionTurn,
  SpecId,
  StartRunResponse,
  SyncTurnCardsRequest,
  TurnId,
  UpdateAgentProfileRequest,
  UpdateFlowBindingRequest,
  UpdateProjectRequest,
  UpdateProjectSpecRequest,
  UpdateSessionCardRequest,
  UpdateSessionRequest,
  UpdateSessionTurnRequest,
} from '@prometheon/contracts';
import {
  createStarterAgents,
  defaultDefinitionRegistry,
  deriveEndTerminationTurnId,
  findBuiltInFlowGraphTemplate,
  listBuiltInFlowGraphTemplates,
  listBuiltInSessionTemplates,
  parseAgentConfigFile,
  synchronizeSessionTurnCards,
  turnRoundFlowEngine,
  useAgentRosterStore,
  useFlowGraphStore,
  useNavigationStore,
  useProjectStore,
  useRunTelemetryStore,
  useSessionStore,
} from '@prometheon/domain';
import type {
  FlowApiClient,
  HarnessConfigApiClient,
  RunEventHandlers,
  Spec002ApiClient,
  Spec003ApiClient,
} from '@prometheon/domain';
import { FlowWorkbench } from './FlowWorkbench';

const NOW_MS = 1_765_500_000_000;

function makeDetectedProviders(): readonly DetectedProvider[] {
  return [
    {
      id: 'ClaudeCode',
      display_name: 'Claude Code',
      binary_name: 'claude',
      installed: true,
      version: '2.1.0',
      resolved_path: '/usr/local/bin/claude',
      catalog_models: [
        {
          id: 'claude-sonnet-4-6',
          label: 'Claude Sonnet 4.6',
          supported_efforts: ['Low', 'Medium', 'High'],
        },
      ],
    },
    {
      id: 'Codex',
      display_name: 'Codex',
      binary_name: 'codex',
      installed: true,
      version: '0.9.4',
      resolved_path: '/usr/local/bin/codex',
      catalog_models: [
        {
          id: 'gpt-5.4',
          label: 'GPT-5.4',
          supported_efforts: ['Low', 'Medium', 'High', 'Max'],
        },
      ],
    },
    {
      id: 'Antigravity',
      display_name: 'Antigravity',
      binary_name: 'agy',
      installed: true,
      version: '2.0.0',
      resolved_path: '/usr/local/bin/agy',
      catalog_models: [
        {
          id: 'gemini-3-pro',
          label: 'Gemini 3 Pro',
          supported_efforts: ['Low', 'Medium', 'High'],
        },
      ],
    },
  ];
}

function makeStarterProject(): Project {
  return {
    id: 'prj_e2e_factory',
    name: 'Prometheon E2E',
    description: 'Full-stack E2E validation workspace',
    root_path: '/tmp/prometheon-e2e',
    asset_output_subdir: 'outputs',
    linked_folders: [],
    core_instruction: 'Strict types and deterministic tests.',
    created_at_utc_ms: NOW_MS - 100_000,
    updated_at_utc_ms: NOW_MS - 50_000,
  };
}

function cloneGraph(graph: FlowGraph): FlowGraph {
  return structuredClone(graph);
}

function cloneSession(session: Session): Session {
  return structuredClone(session);
}

interface E2EClientsBundle {
  readonly apiClient: FlowApiClient;
  readonly spec002Client: Spec002ApiClient;
  readonly spec003Client: Spec003ApiClient;
  readonly harnessClient: HarnessConfigApiClient;
  readonly saveFlowSpy: ReturnType<
    typeof vi.fn<(graph: FlowGraph) => Promise<FlowGraph>>
  >;
  readonly getFlowSpy: ReturnType<
    typeof vi.fn<(id: FlowId) => Promise<FlowGraph>>
  >;
  readonly importAgentConfigSpy: ReturnType<
    typeof vi.fn<(config: AgentConfigFile) => Promise<AgentProfile>>
  >;
  readonly importFlowConfigSpy: ReturnType<
    typeof vi.fn<(config: FlowConfigFile, asTemplate?: boolean) => Promise<FlowGraph>>
  >;
  readonly syncTurnCardsSpy: ReturnType<
    typeof vi.fn<
      (
        sessionId: SessionId,
        turnId: TurnId,
        req: SyncTurnCardsRequest,
      ) => Promise<Session>
    >
  >;
  readonly getSavedFlow: (flowId: FlowId) => FlowGraph | undefined;
  readonly getSessionsSnapshot: () => readonly Session[];
}

function createE2EClientsBundle(): E2EClientsBundle {
  const agents: AgentProfile[] = [...createStarterAgents(NOW_MS)];
  const projects: Project[] = [makeStarterProject()];
  const savedFlowsById = new Map<FlowId, FlowGraph>();
  const flowTemplates: FlowGraph[] = [...listBuiltInFlowGraphTemplates()];
  const sessions: Session[] = [];
  const sessionTemplates: SessionTemplateDocument[] = [
    ...listBuiltInSessionTemplates(agents, flowTemplates),
  ];

  let nextSessionSeq = 1;

  const saveFlowSpy = vi
    .fn<(graph: FlowGraph) => Promise<FlowGraph>>()
    .mockImplementation(async (graph) => {
      const persisted = cloneGraph(graph);
      savedFlowsById.set(persisted.id, persisted);
      return cloneGraph(persisted);
    });

  const getFlowSpy = vi
    .fn<(id: FlowId) => Promise<FlowGraph>>()
    .mockImplementation(async (id) => {
      const saved = savedFlowsById.get(id);
      if (saved !== undefined) {
        return cloneGraph(saved);
      }
      return findBuiltInFlowGraphTemplate('tpl_parallel_fanout');
    });

  const apiClient: FlowApiClient = {
    listFlows: async (): Promise<FlowSummary[]> =>
      Array.from(savedFlowsById.values()).map((flow) => ({
        id: flow.id,
        name: flow.name,
        description: flow.description,
        node_count: flow.nodes.length,
        edge_count: flow.edges.length,
        updated_at_ms: NOW_MS,
      })),
    getFlow: getFlowSpy,
    saveFlow: saveFlowSpy,
    startRun: async (flowId: FlowId): Promise<StartRunResponse> => ({
      run_id: `run_e2e_${flowId}`,
      flow_id: flowId,
      status: 'Queued',
    }),
    getRun: async (runId: string): Promise<RunDetailsResponse> => ({
      summary: {
        run_id: runId,
        flow_id: useFlowGraphStore.getState().flowId,
        status: 'Running',
        started_at_ms: NOW_MS,
        finished_at_ms: null,
        total_tokens: { input_tokens: 0, output_tokens: 0 },
      },
      nodes: [],
    }),
    cancelRun: async (runId: string): Promise<CancelRunResponse> => ({
      run_id: runId,
      cancelled: true,
    }),
    assetUrl: (hash: string): string =>
      `http://127.0.0.1:4310/api/assets/${encodeURIComponent(hash)}`,
    fetchAssetText: async (): Promise<string> => '',
    connectRunEvents: (
      _runId: string,
      handlers: RunEventHandlers,
    ): (() => void) => {
      handlers.onStateChange?.('connected');
      return (): void => undefined;
    },
  };

  const spec002Client: Spec002ApiClient = {
    getProviders: async (): Promise<DetectedProvider[]> => [
      ...makeDetectedProviders(),
    ],
    listProjects: async (): Promise<Project[]> => [...projects],
    createProject: async (req: CreateProjectRequest): Promise<Project> => {
      const created: Project = {
        id: `prj_${String(projects.length + 1)}`,
        name: req.name,
        description: req.description,
        root_path: req.root_path,
        asset_output_subdir: req.asset_output_subdir ?? 'outputs',
        linked_folders: [],
        core_instruction: '',
        created_at_utc_ms: NOW_MS,
        updated_at_utc_ms: NOW_MS,
      };
      projects.push(created);
      return created;
    },
    getProject: async (id: ProjectId): Promise<Project> => {
      const found = projects.find((p) => p.id === id);
      if (found === undefined) {
        throw new Error(`Project "${id}" not found`);
      }
      return found;
    },
    updateProject: async (
      id: ProjectId,
      _req: UpdateProjectRequest,
    ): Promise<Project> => {
      const found = projects.find((p) => p.id === id);
      if (found === undefined) {
        throw new Error(`Project "${id}" not found`);
      }
      return found;
    },
    deleteProject: async (): Promise<void> => undefined,
    listProjectSpecs: async (): Promise<ProjectSpecSummary[]> => [],
    createProjectSpec: async (
      _projectId: ProjectId,
      _req: CreateProjectSpecRequest,
    ): Promise<ProjectSpecDetail> => {
      throw new Error('Not used in E2E');
    },
    getSpec: async (): Promise<ProjectSpecDetail> => {
      throw new Error('Not used in E2E');
    },
    updateSpec: async (
      _specId: SpecId,
      _req: UpdateProjectSpecRequest,
    ): Promise<ProjectSpecDetail> => {
      throw new Error('Not used in E2E');
    },
    copySpecToProject: async () => {
      throw new Error('Not used in E2E');
    },
    listFlowTemplates: async (): Promise<FlowTemplate[]> => [],
    listProjectFlows: async (): Promise<ProjectFlowView[]> => [],
    updateProjectFlowBinding: async (
      _projectId: ProjectId,
      _flowId: FlowTemplateId,
      _req: UpdateFlowBindingRequest,
    ): Promise<ProjectFlowView> => {
      throw new Error('Not used in E2E');
    },
    runSingleAgentFlow: async (
      _projectId: ProjectId,
      _req: RunSingleAgentFlowRequest,
    ): Promise<StartRunResponse> => {
      throw new Error('Not used in E2E');
    },
    listAgents: async (): Promise<AgentProfile[]> => [...agents],
    createAgent: async () => {
      throw new Error('Not used in E2E');
    },
    getAgent: async (id: AgentId): Promise<AgentProfile> => {
      const found = agents.find((a) => a.id === id);
      if (found === undefined) {
        throw new Error(`Agent "${id}" not found`);
      }
      return found;
    },
    updateAgent: async (
      id: AgentId,
      _req: UpdateAgentProfileRequest,
    ): Promise<AgentProfile> => {
      const found = agents.find((a) => a.id === id);
      if (found === undefined) {
        throw new Error(`Agent "${id}" not found`);
      }
      return found;
    },
    deleteAgent: async (): Promise<void> => undefined,
  };

  const syncTurnCardsSpy = vi
    .fn<
      (
        sessionId: SessionId,
        turnId: TurnId,
        req: SyncTurnCardsRequest,
      ) => Promise<Session>
    >()
    .mockImplementation(async (sessionId, turnId, req) => {
      const idx = sessions.findIndex((s) => s.id === sessionId);
      if (idx < 0) {
        throw new Error(`Session "${sessionId}" not found`);
      }
      const target = sessions[idx];
      if (target === undefined) {
        throw new Error(`Session "${sessionId}" not found`);
      }
      const synced = synchronizeSessionTurnCards(target, turnId, req, NOW_MS + 10);
      if (!synced.ok) {
        throw new Error(synced.error);
      }
      const stored = cloneSession(synced.session);
      sessions[idx] = stored;
      return cloneSession(stored);
    });

  const spec003Client: Spec003ApiClient = {
    browseDirectory: async (): Promise<BrowseDirectoryResponse> => ({
      current_path: '/tmp/prometheon-e2e',
      parent_path: '/tmp',
      is_writable_on_disk: true,
      git_branch: 'main',
      entries: [],
      shortcuts: [],
    }),
    checkDirectory: async (path: string): Promise<CheckDirectoryResponse> => ({
      canonical_path: path,
      is_writable_on_disk: true,
      git_branch: 'main',
    }),
    createDirectory: async (
      req: CreateDirectoryRequest,
    ): Promise<BrowseDirectoryResponse> => ({
      current_path: `${req.parent_path}/${req.name}`,
      parent_path: req.parent_path,
      is_writable_on_disk: true,
      git_branch: 'main',
      entries: [],
      shortcuts: [],
    }),
    listSessions: async (): Promise<Session[]> =>
      sessions.map((s) => cloneSession(s)),
    createSession: async (req: CreateSessionRequest): Promise<Session> => {
      const sessionId: SessionId = `ses_e2e_${String(nextSessionSeq)}`;
      nextSessionSeq += 1;

      const builtTurns: SessionTurn[] = req.turns.map(
        (turnInput: CreateSessionTurnInput, idx: number): SessionTurn => {
          const turnId: TurnId = `trn_${sessionId}_${String(idx + 1)}`;
          return {
            id: turnId,
            session_id: sessionId,
            order_index: idx,
            round: turnInput.round,
            title: turnInput.title,
            requires: turnInput.requires,
            output_spec: {
              requirement: turnInput.output_spec.requirement,
              expected_kind: turnInput.output_spec.expected_kind ?? null,
              description: turnInput.output_spec.description,
            },
            human_gate: turnInput.human_gate,
            loop_label: turnInput.loop_label ?? null,
            status: 'Pending',
            started_at_utc_ms: null,
            ended_at_utc_ms: null,
            duration_ms: 0,
            tokens: { input_tokens: 0, output_tokens: 0 },
            agents: turnInput.agent_names.map((agentName) => {
              const matched = agents.find(
                (a) =>
                  a.name.trim().toLowerCase() === agentName.trim().toLowerCase(),
              );
              return {
                agent_id: matched?.id ?? null,
                agent_name: matched?.name ?? agentName,
                agent_role: matched?.role ?? 'Agent',
                model_label:
                  matched !== undefined &&
                  matched.runtime.runtime_kind === 'cli_harness'
                    ? matched.runtime.model
                    : 'default',
                status: 'Pending',
                duration_ms: 0,
                tokens: { input_tokens: 0, output_tokens: 0 },
                cached_tokens: 0,
                note: null,
                consult_targets: [],
                incomplete_metrics: false,
              };
            }),
            outputs: [],
            conversation: [],
            activity: [],
          };
        },
      );

      const created: Session = {
        id: sessionId,
        project_id: req.project_id ?? null,
        flow_id: req.flow_id ?? null,
        project_name: req.project_name ?? 'Prometheon E2E',
        title: req.title,
        brief: req.brief,
        status: 'Running',
        yolo_enabled: req.yolo_enabled,
        delivered_round: 0,
        current_round: 1,
        delivery_policy: 'AfterEachRoundIntegration',
        commit_author_mode: 'KeepAgentName',
        active_turn_id: builtTurns[0]?.id ?? null,
        linked_run_id: null,
        turns: builtTurns,
        cards: [],
        timeline: [],
        assets: [],
        created_at_utc_ms: NOW_MS,
        updated_at_utc_ms: NOW_MS,
      };
      sessions.unshift(cloneSession(created));
      return cloneSession(created);
    },
    getSession: async (sessionId: SessionId): Promise<Session> => {
      const found = sessions.find((s) => s.id === sessionId);
      if (found === undefined) {
        throw new Error(`Session "${sessionId}" not found`);
      }
      return cloneSession(found);
    },
    updateSession: async (
      sessionId: SessionId,
      req: UpdateSessionRequest,
    ): Promise<Session> => {
      const idx = sessions.findIndex((s) => s.id === sessionId);
      const current = sessions[idx];
      if (current === undefined) {
        throw new Error(`Session "${sessionId}" not found`);
      }
      const next: Session = {
        ...current,
        title: req.title ?? current.title,
        status: req.status ?? current.status,
        yolo_enabled: req.yolo_enabled ?? current.yolo_enabled,
        delivered_round: req.delivered_round ?? current.delivered_round,
        current_round: req.current_round ?? current.current_round,
        delivery_policy: req.delivery_policy ?? current.delivery_policy,
        commit_author_mode: req.commit_author_mode ?? current.commit_author_mode,
        active_turn_id:
          (req.active_turn_id !== undefined
            ? req.active_turn_id
            : current.active_turn_id) ?? null,
        updated_at_utc_ms: NOW_MS + 1,
      };
      sessions[idx] = cloneSession(next);
      return cloneSession(next);
    },
    deleteSession: async (sessionId: SessionId): Promise<void> => {
      const idx = sessions.findIndex((s) => s.id === sessionId);
      if (idx >= 0) {
        sessions.splice(idx, 1);
      }
    },
    addSessionTurn: async (
      sessionId: SessionId,
      _req: CreateSessionTurnInput,
    ): Promise<Session> => {
      const found = sessions.find((s) => s.id === sessionId);
      if (found === undefined) {
        throw new Error(`Session "${sessionId}" not found`);
      }
      return cloneSession(found);
    },
    updateSessionTurn: async (
      sessionId: SessionId,
      _turnId: TurnId,
      _req: UpdateSessionTurnRequest,
    ): Promise<Session> => {
      const found = sessions.find((s) => s.id === sessionId);
      if (found === undefined) {
        throw new Error(`Session "${sessionId}" not found`);
      }
      return cloneSession(found);
    },
    deleteSessionTurn: async (
      sessionId: SessionId,
      _turnId: TurnId,
    ): Promise<Session> => {
      const found = sessions.find((s) => s.id === sessionId);
      if (found === undefined) {
        throw new Error(`Session "${sessionId}" not found`);
      }
      return cloneSession(found);
    },
    createSessionCard: async (
      sessionId: SessionId,
      req: CreateSessionCardRequest,
    ): Promise<Session> => {
      const idx = sessions.findIndex((s) => s.id === sessionId);
      const current = sessions[idx];
      if (current === undefined) {
        throw new Error(`Session "${sessionId}" not found`);
      }
      const nextCode = req.code ?? `C-${String(current.cards.length + 1)}`;
      const newCard: SessionCard = {
        id: `crd_${sessionId}_${nextCode}`,
        session_id: sessionId,
        code: nextCode,
        title: req.title,
        brief: req.brief,
        acceptance_criteria: req.acceptance_criteria ?? null,
        column: req.column,
        group_name: req.group_name ?? null,
        tags: [...req.tags],
        depends_on_codes: [...req.depends_on_codes],
        assigned_agent_name: req.assigned_agent_name ?? null,
        author_name: req.author_name ?? 'You',
        round: req.round ?? current.current_round,
        iteration: 1,
        max_iterations: 3,
        size: req.size ?? 'M',
        branch_name: null,
        commits_count: 0,
        passed_qa_first_try: true,
        sent_back_count: 0,
        total_tokens: 0,
        updated_at_utc_ms: NOW_MS + 2,
      };
      const updated: Session = {
        ...current,
        cards: [...current.cards, newCard],
        updated_at_utc_ms: NOW_MS + 2,
      };
      sessions[idx] = cloneSession(updated);
      return cloneSession(updated);
    },
    updateSessionCard: async (
      sessionId: SessionId,
      cardId: CardId,
      req: UpdateSessionCardRequest,
    ): Promise<Session> => {
      const idx = sessions.findIndex((s) => s.id === sessionId);
      const current = sessions[idx];
      if (current === undefined) {
        throw new Error(`Session "${sessionId}" not found`);
      }
      const updated: Session = {
        ...current,
        cards: current.cards.map((card) =>
          card.id === cardId
            ? {
                ...card,
                title: req.title ?? card.title,
                brief: req.brief ?? card.brief,
                column: req.column ?? card.column,
                updated_at_utc_ms: NOW_MS + 3,
              }
            : card,
        ),
        updated_at_utc_ms: NOW_MS + 3,
      };
      sessions[idx] = cloneSession(updated);
      return cloneSession(updated);
    },
    deleteSessionCard: async (
      sessionId: SessionId,
      cardId: CardId,
    ): Promise<Session> => {
      const idx = sessions.findIndex((s) => s.id === sessionId);
      const current = sessions[idx];
      if (current === undefined) {
        throw new Error(`Session "${sessionId}" not found`);
      }
      const updated: Session = {
        ...current,
        cards: current.cards.filter((c) => c.id !== cardId),
      };
      sessions[idx] = cloneSession(updated);
      return cloneSession(updated);
    },
    syncTurnCards: syncTurnCardsSpy,
    listSessionTemplates: async (): Promise<SessionTemplateDocument[]> => [
      ...sessionTemplates,
    ],
    importSessionTemplate: async (
      config: SessionTemplateConfigFile,
    ): Promise<SessionTemplateDocument> => {
      const parsed = defaultDefinitionRegistry.registerSessionTemplateJson(
        JSON.stringify(config),
      );
      if (!parsed.ok) {
        throw new Error(parsed.errors.join('; '));
      }
      sessionTemplates.push(parsed.document);
      return parsed.document;
    },
    exportSessionTemplate: async (
      id: string,
    ): Promise<SessionTemplateConfigFile> => {
      const found = sessionTemplates.find((tpl) => tpl.template_id === id);
      if (found === undefined) {
        throw new Error(`Template "${id}" not found`);
      }
      return found.config;
    },
    listAttention: async (): Promise<AttentionItem[]> => [],
  };

  const importAgentConfigSpy = vi
    .fn<(config: AgentConfigFile) => Promise<AgentProfile>>()
    .mockImplementation(async (config) => {
      const result = defaultDefinitionRegistry.registerAgentJson(
        JSON.stringify(config),
        NOW_MS,
      );
      if (!result.ok) {
        throw new Error(result.errors.join('; '));
      }
      const existingIdx = agents.findIndex((a) => a.id === result.profile.id);
      if (existingIdx >= 0) {
        agents[existingIdx] = result.profile;
      } else {
        agents.push(result.profile);
      }
      return result.profile;
    });

  const importFlowConfigSpy = vi
    .fn<(config: FlowConfigFile, asTemplate?: boolean) => Promise<FlowGraph>>()
    .mockImplementation(async (config, asTemplate) => {
      const resolvedConfig: FlowConfigFile =
        asTemplate !== undefined && asTemplate !== config.is_template
          ? { ...config, is_template: asTemplate }
          : config;
      const compiled = turnRoundFlowEngine.compileConfigToGraph(resolvedConfig);
      if (resolvedConfig.is_template) {
        flowTemplates.push(cloneGraph(compiled));
      } else {
        savedFlowsById.set(compiled.id, cloneGraph(compiled));
      }
      return cloneGraph(compiled);
    });

  const emptyCapabilities: HarnessCapabilities = {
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
  };

  const harnessClient: HarnessConfigApiClient = {
    listHarnesses: async (): Promise<HarnessOverview[]> =>
      defaultDefinitionRegistry.listHarnesses().map((def) => ({
        descriptor: {
          harness_id: def.harness_id,
          harness_class: def.harness_class,
          display_name: def.display_name,
          binary_name: def.binary_name,
          capabilities: emptyCapabilities,
          commands: [
            ...defaultDefinitionRegistry.listHarnessCommands(def.harness_id),
          ],
          models: def.models.map((m) => ({ ...m, efforts: [...m.efforts] })),
          ...(def.default_model !== undefined
            ? { default_model: def.default_model }
            : {}),
          ...(def.install_hint !== undefined
            ? { install_hint: def.install_hint }
            : {}),
          ...(def.checked_versions !== undefined
            ? { checked_versions: def.checked_versions }
            : {}),
        },
        detection: {
          harness_id: def.harness_id,
          installed: true,
          version: '1.0.0',
          resolved_path: `/usr/local/bin/${def.binary_name}`,
          login: 'unknown',
        },
      })),
    seedDefaultAgents: async (): Promise<AgentProfile[]> => [...agents],
    getAgentConfigFile: async (
      agentId: AgentId,
    ): Promise<AgentConfigFileDocument> => {
      const target = agents.find((a) => a.id === agentId);
      if (target === undefined) {
        throw new Error(`Agent "${agentId}" not found`);
      }
      const exported = defaultDefinitionRegistry.exportAgentJson(target);
      const isClass =
        target.ui_meta?.backing_kind === 'CliHarnessClass' || exported === null;
      const harnessClass = target.ui_meta?.harness_class ?? 'UnknownHarness';
      return {
        agent_id: target.id,
        backing_kind: isClass ? 'CliHarnessClass' : 'ConfigFile',
        harness_class: harnessClass,
        file_path: isClass ? null : `agents/${target.id}.json`,
        config:
          exported !== null
            ? parseAgentConfigFile(JSON.parse(exported))
            : null,
        raw_json:
          exported ??
          JSON.stringify(
            {
              agent_id: target.id,
              backing_kind: 'CliHarnessClass',
              harness_class: harnessClass,
            },
            null,
            2,
          ),
      };
    },
    runHarnessCommand: async (
      harnessId: HarnessId,
      req: RunHarnessCommandRequest,
    ): Promise<HarnessCommandReport> => ({
      harness_id: harnessId,
      command: req.command,
      invoked: `${harnessId} ${req.command}`,
      exit_code: 0,
      timed_out: false,
      executed_at_utc_ms: 1_765_000_000_000,
      sections: [],
      raw: `ok ${req.command}`,
    }),
    listFlowGraphTemplates: async (): Promise<FlowGraph[]> => [
      ...flowTemplates,
    ],
    getFlowConfigFile: async (
      flowId: FlowId,
    ): Promise<FlowConfigFileDocument> => {
      const graph = savedFlowsById.get(flowId);
      if (graph === undefined) {
        throw new Error(`Flow "${flowId}" not found`);
      }
      const config = turnRoundFlowEngine.extractConfigFile(graph, {
        isTemplate: false,
      });
      return {
        flow_id: flowId,
        is_template: false,
        engine_class: turnRoundFlowEngine.className,
        file_path: `flows/${flowId}.json`,
        config,
        raw_json: JSON.stringify(config, null, 2),
      };
    },
    importFlowConfig: importFlowConfigSpy,
    importAgentConfig: importAgentConfigSpy,
  };

  return {
    apiClient,
    spec002Client,
    spec003Client,
    harnessClient,
    saveFlowSpy,
    getFlowSpy,
    importAgentConfigSpy,
    importFlowConfigSpy,
    syncTurnCardsSpy,
    getSavedFlow: (flowId: FlowId): FlowGraph | undefined =>
      savedFlowsById.get(flowId),
    getSessionsSnapshot: (): readonly Session[] => sessions,
  };
}

function buildCustomBacklogArchitectAgentConfig(): AgentConfigFile {
  return {
    schema_version: 1,
    agent_id: 'agt_custom_backlog_architect',
    name: 'Backlog Architect',
    role: 'Decomposes briefs into dependency-ordered Kanban cards',
    category: 'Product',
    backing_kind: 'ConfigFile',
    harness_class: 'ClaudeCodeHarness',
    provider: 'ClaudeCode',
    model: 'claude-sonnet-4-6',
    effort: 'High',
    system_prompt:
      'You decompose user specifications into typed structured Kanban cards.',
    main_prompt: 'Create backlog cards for {{brief}} in {{project.name}}.',
    output_contract: { kind: 'cards' },
    tools: {
      read: true,
      edit: false,
      shell: false,
      web: true,
      library_item_ids: [],
    },
    fallback_models: [],
    fallback_when_judging: false,
    capabilities: ['structured-cards', 'kanban-planning'],
    budgets: {
      timeout_secs: 300,
      max_turns: 12,
      max_consults: 4,
    },
    icon_glyph: 'BA',
    icon_color: '#8b5cf6',
  };
}

function buildCustomCardsFactoryFlowConfig(): FlowConfigFile {
  return {
    schema_version: 1,
    flow_id: 'flw_custom_cards_factory',
    name: 'Custom Cards Factory',
    description:
      '3-turn custom factory using Backlog Architect (Cards), bounded Backend/QA loop, and delivery notes.',
    is_template: false,
    template_badge: null,
    engine_class: 'TurnRoundFlowEngine',
    start_node: {
      node_id: 'node-start',
      label: 'Start',
      position: { x: 40, y: 260 },
    },
    end_node: {
      node_id: 'node-end',
      label: 'End',
      position: { x: 2400, y: 260 },
    },
    rounds: [
      {
        id: 'round_1',
        order_index: 1,
        short_label: 'R1',
        title: 'Delivery Round',
        turn_ids: ['turn_1_plan', 'turn_2_build', 'turn_3_ship'],
        auto_advance: true,
      },
    ],
    turns: [
      {
        id: 'turn_1_plan',
        order_index: 1,
        title: '1 Plan',
        description: 'Produce structured Kanban backlog cards',
      },
      {
        id: 'turn_2_build',
        order_index: 2,
        title: '2 Build Loop',
        description: 'Bounded implementation and QA loop',
      },
      {
        id: 'turn_3_ship',
        order_index: 3,
        title: '3 Ship',
        description: 'Deliver release documentation',
      },
    ],
    inputs: [
      {
        node_id: 'input-workspace',
        label: 'Workspace',
        media_kind: 'Workspace',
        value: {
          Workspace: {
            repo_root: '.',
            commit_sha: 'HEAD',
            hidden_ref: 'HEAD',
            diff_asset: null,
          },
        },
        turn_id: 'turn_1_plan',
        position: { x: 260, y: 240 },
      },
    ],
    agents: [
      {
        node_id: 'agent-backlog-architect',
        label: 'Backlog Architect',
        agent_id: 'agt_custom_backlog_architect',
        agent_name: 'Backlog Architect',
        agent_role: 'Decomposes briefs into dependency-ordered Kanban cards',
        output_kind: 'Cards',
        overrides: { main_prompt: 'Produce backlog cards JSON for {{brief}}.' },
        turn_id: 'turn_1_plan',
        round_id: 'round_1',
        parent_loop_id: null,
        gate_role: null,
        consult_agent_names: null,
        output_globs: ['docs/backlog-cards.json'],
        position: { x: 640, y: 240 },
      },
      {
        node_id: 'agent-backend-dev',
        label: 'Backend Dev',
        agent_id: 'agt_starter_backend',
        agent_name: 'Backend Dev',
        agent_role: 'Backend Engineer',
        output_kind: 'Code',
        overrides: {
          main_prompt:
            'Implement backend crates cleanly with zero unsafe code.',
        },
        turn_id: 'turn_2_build',
        round_id: 'round_1',
        parent_loop_id: 'dev-loop',
        gate_role: null,
        consult_agent_names: ['Backlog Architect'],
        output_globs: ['crates/**/*.rs'],
        position: { x: 1140, y: 240 },
      },
      {
        node_id: 'agent-qa',
        label: 'QA',
        agent_id: 'agt_starter_qa',
        agent_name: 'QA',
        agent_role: 'Quality Assurance',
        output_kind: 'Verdict',
        overrides: {
          main_prompt: 'Run test suites and emit /tests_passed verdict.',
        },
        turn_id: 'turn_2_build',
        round_id: 'round_1',
        parent_loop_id: 'dev-loop',
        gate_role: null,
        consult_agent_names: null,
        output_globs: ['qa-verdict.json'],
        position: { x: 1520, y: 240 },
      },
      {
        node_id: 'agent-writer',
        label: 'Technical Writer',
        agent_id: 'agt_starter_writer',
        agent_name: 'Technical Writer',
        agent_role: 'Integration & Docs',
        output_kind: 'Text',
        overrides: { main_prompt: 'Summarize verified delivery changes.' },
        turn_id: 'turn_3_ship',
        round_id: 'round_1',
        parent_loop_id: null,
        gate_role: null,
        consult_agent_names: null,
        output_globs: ['docs/release.md'],
        position: { x: 2020, y: 240 },
      },
    ],
    loops: [
      {
        node_id: 'dev-loop',
        label: 'dev-loop',
        turn_id: 'turn_2_build',
        round_id: 'round_1',
        member_node_ids: ['agent-backend-dev', 'agent-qa'],
        policy: {
          max_iterations: 4,
          max_duration_ms: 180_000,
          max_loop_tokens: 80_000,
          max_run_tokens: null,
          break_on_quota_warning: true,
          until_data: [
            {
              JsonPointerTruthy: {
                port: 'feedback',
                pointer: '/tests_passed',
              },
            },
          ],
        },
        position: { x: 1080, y: 120 },
      },
    ],
    connections: [
      {
        id: 'edge-ws-architect',
        from_node: 'input-workspace',
        from_port: 'out',
        to_node: 'agent-backlog-architect',
        to_port: 'workspace',
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-architect-loop',
        from_node: 'agent-backlog-architect',
        from_port: 'result',
        to_node: 'dev-loop',
        to_port: 'in',
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-ws-backend',
        from_node: 'input-workspace',
        from_port: 'out',
        to_node: 'agent-backend-dev',
        to_port: 'workspace',
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-loop-backend',
        from_node: 'dev-loop',
        from_port: 'continue',
        to_node: 'agent-backend-dev',
        to_port: 'feedback',
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-ws-qa',
        from_node: 'input-workspace',
        from_port: 'out',
        to_node: 'agent-qa',
        to_port: 'workspace',
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-backend-qa',
        from_node: 'agent-backend-dev',
        from_port: 'text',
        to_node: 'agent-qa',
        to_port: 'prompt',
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-qa-loopback',
        from_node: 'agent-qa',
        from_port: 'result',
        to_node: 'dev-loop',
        to_port: 'feedback',
        kind: 'LoopBack',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-ws-writer',
        from_node: 'input-workspace',
        from_port: 'out',
        to_node: 'agent-writer',
        to_port: 'workspace',
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
      {
        id: 'edge-loop-writer',
        from_node: 'dev-loop',
        from_port: 'exit',
        to_node: 'agent-writer',
        to_port: 'feedback',
        kind: 'Forward',
        interaction: 'OutputHandoff',
      },
    ],
  };
}

describe('Full-Workbench E2E Multi-Feature Journey (1440x900 desktop baseline)', () => {
  beforeEach(() => {
    defaultDefinitionRegistry.reset();
    useNavigationStore.getState().resetNavigation();
    useProjectStore.getState().reset();
    useAgentRosterStore.getState().reset();
    useFlowGraphStore.getState().loadFlow(findBuiltInFlowGraphTemplate('tpl_parallel_fanout'));
    useRunTelemetryStore.getState().reset();
    useSessionStore.getState().reset();
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    defaultDefinitionRegistry.reset();
    useNavigationStore.getState().resetNavigation();
    useProjectStore.getState().reset();
    useAgentRosterStore.getState().reset();
    useRunTelemetryStore.getState().reset();
    useSessionStore.getState().reset();
  });

  it('exercises external JSON import (Agent + Flow + Session templates), side-panel node replacement + save persistence, conditional Kanban sync, and session isolation', async () => {
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);

    const clients = createE2EClientsBundle();

    const { container } = render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={clients.apiClient}
        spec002Client={clients.spec002Client}
        spec003Client={clients.spec003Client}
        harnessClient={clients.harnessClient}
      />,
    );

    await waitFor(() => {
      expect(useAgentRosterStore.getState().agents).toHaveLength(15);
      expect(useProjectStore.getState().projects).toHaveLength(1);
    });

    // Zero-credential policy invariant across entire workbench
    expect(container.querySelector('input[type="password"]')).toBeNull();

    // ─── STAGE 1A: Zero-code-change Declarative Agent JSON Import + Secret Rejection ───
    fireEvent.click(screen.getByTestId('nav-item-agents'));
    const agentsPage = screen.getByTestId('page-agents');
    expect(agentsPage).toBeTruthy();

    const validAgentConfig = buildCustomBacklogArchitectAgentConfig();
    const invalidSecretAgentConfig: AgentConfigFile = {
      ...validAgentConfig,
      agent_id: 'agt_bad_secret',
      system_prompt: 'Do not embed sk-ant-api03-leak12345 in JSON configs.',
    };

    fireEvent.click(screen.getByTestId('agents-more-actions'));
    fireEvent.click(screen.getByTestId('agents-import-json-button'));
    const agentImportModal = screen.getByTestId('agent-import-json-modal');

    // Reject secret-bearing agent JSON with actionable error
    fireEvent.change(
      within(agentImportModal).getByTestId('agent-import-json-textarea'),
      { target: { value: JSON.stringify(invalidSecretAgentConfig, null, 2) } },
    );
    fireEvent.click(within(agentImportModal).getByTestId('agent-import-submit'));

    const agentErrorBanner = within(agentImportModal).getByTestId(
      'agent-import-error-banner',
    );
    expect(agentErrorBanner.textContent).toContain('sk-ant-');
    expect(screen.getByTestId('agent-import-json-modal')).toBeTruthy();

    // Import valid agt_custom_backlog_architect with Cards contract
    fireEvent.change(
      within(agentImportModal).getByTestId('agent-import-json-textarea'),
      { target: { value: JSON.stringify(validAgentConfig, null, 2) } },
    );
    fireEvent.click(within(agentImportModal).getByTestId('agent-import-submit'));

    await waitFor(() => {
      expect(clients.importAgentConfigSpy).toHaveBeenCalledTimes(1);
      expect(screen.queryByTestId('agent-import-json-modal')).toBeNull();
    });

    const backlogArchitectCard = screen.getByTestId(
      'agent-card-agt_custom_backlog_architect',
    );
    expect(backlogArchitectCard.textContent).toContain('Backlog Architect');
    const backlogOutputBadge = within(backlogArchitectCard).getByTestId(
      'agent-output-badge-agt_custom_backlog_architect',
    );
    expect(backlogOutputBadge.textContent).toBe('Cards');
    expect(backlogArchitectCard.textContent ?? '').not.toMatch(/placeholder/i);

    // ─── STAGE 1B: Zero-code-change Declarative Flow JSON Import + End-Edge Rejection ───
    fireEvent.click(screen.getByTestId('nav-item-flows'));
    expect(screen.getByTestId('flows-overview-page')).toBeTruthy();

    const validFactoryConfig = buildCustomCardsFactoryFlowConfig();
    const invalidEndFactoryConfig: FlowConfigFile = {
      ...validFactoryConfig,
      connections: [
        ...validFactoryConfig.connections,
        {
          id: 'edge-invalid-end',
          from_node: 'agent-writer',
          from_port: 'text',
          to_node: 'node-end',
          to_port: 'in',
          kind: 'Forward',
          interaction: 'OutputHandoff',
        },
      ],
    };

    fireEvent.click(screen.getByTestId('flows-import-json-button'));
    const flowImportModal = screen.getByTestId('flow-import-json-modal');

    // Reject flow JSON containing edge to node-end
    fireEvent.change(
      within(flowImportModal).getByTestId('flow-import-json-textarea'),
      { target: { value: JSON.stringify(invalidEndFactoryConfig, null, 2) } },
    );
    fireEvent.click(within(flowImportModal).getByTestId('flow-import-submit'));

    const flowImportErrorBanner = within(flowImportModal).getByTestId(
      'flow-import-error-banner',
    );
    expect(flowImportErrorBanner.textContent).toContain('node-end');
    expect(screen.getByTestId('flow-import-json-modal')).toBeTruthy();

    // Import valid flw_custom_cards_factory -> opens directly in DedicatedFlowGraphView as Valid
    fireEvent.change(
      within(flowImportModal).getByTestId('flow-import-json-textarea'),
      { target: { value: JSON.stringify(validFactoryConfig, null, 2) } },
    );
    fireEvent.click(within(flowImportModal).getByTestId('flow-import-submit'));

    await waitFor(() => {
      expect(clients.importFlowConfigSpy).toHaveBeenCalledTimes(1);
      expect(screen.queryByTestId('flow-import-json-modal')).toBeNull();
    });

    expect(screen.getByTestId('dedicated-flow-graph-view')).toBeTruthy();
    expect(screen.getByTestId('toolbar-validation-status').textContent).toBe(
      'Valid',
    );

    const importedGraphState = useFlowGraphStore.getState();
    expect(importedGraphState.flowId).toBe('flw_custom_cards_factory');
    expect(importedGraphState.validationErrors).toHaveLength(0);
    expect(importedGraphState.flowUiMeta?.turns).toHaveLength(3);
    expect(
      importedGraphState.edges.some(
        (edge) =>
          edge.source_node === 'node-end' || edge.target_node === 'node-end',
      ),
    ).toBe(false);

    const canvas = screen.getByTestId('flow-canvas');
    expect(within(canvas).getByTestId('node-card-node-start')).toBeTruthy();
    expect(within(canvas).getByTestId('node-card-node-end')).toBeTruthy();
    expect(
      within(canvas).getByTestId('node-card-agent-backlog-architect'),
    ).toBeTruthy();
    expect(within(canvas).getByTestId('node-card-agent-backend-dev')).toBeTruthy();
    expect(within(canvas).getByTestId('node-card-agent-qa')).toBeTruthy();
    expect(within(canvas).getByTestId('loop-package-grid-dev-loop')).toBeTruthy();

    // Verify visual End anchor termination is derived cleanly from the final turn (turn_3_ship)
    const importedGraph = importedGraphState.toFlowGraph();
    expect(deriveEndTerminationTurnId(importedGraph)).toBe('turn_3_ship');
    expect(canvas.getAttribute('data-visual-end-edge-id')).toBe(
      '__visual_turn_to_end__',
    );

    // Verify in List view that End is strictly visual termination (Final turn) with zero connectable ports
    fireEvent.click(screen.getByTestId('flow-view-mode-list'));
    const listView = screen.getByTestId('flow-graph-list-view');
    expect(
      within(listView).getByTestId('flow-list-node-row-node-end').textContent,
    ).toContain('Visual termination · Final turn');
    fireEvent.click(screen.getByTestId('flow-list-back-to-graph'));
    const activeCanvas = screen.getByTestId('flow-canvas');

    // ─── STAGE 2: Side-Panel Agent & Node Replacement + Save & Reload Persistence ───
    const backendNodeBefore = importedGraphState.nodes.find(
      (n) => n.id === 'agent-backend-dev',
    );
    expect(backendNodeBefore).toBeDefined();
    if (backendNodeBefore === undefined) {
      return;
    }
    const initialPosition = { ...backendNodeBefore.position };
    const initialIncomingIds = importedGraphState.edges
      .filter((e) => e.target_node === 'agent-backend-dev')
      .map((e) => e.id)
      .sort();
    const initialOutgoingIds = importedGraphState.edges
      .filter((e) => e.source_node === 'agent-backend-dev')
      .map((e) => e.id)
      .sort();
    expect(initialIncomingIds.length).toBeGreaterThan(0);
    expect(initialOutgoingIds.length).toBeGreaterThan(0);

    // Click Backend Dev node on canvas -> LazyInspectorHost opens
    fireEvent.click(
      within(activeCanvas).getByTestId('node-card-agent-backend-dev'),
    );
    const inspectorHost = screen.getByTestId('lazy-inspector-host');
    expect(inspectorHost.getAttribute('data-node-id')).toBe(
      'agent-backend-dev',
    );

    // Switch to Replace tab
    fireEvent.click(screen.getByTestId('inspector-host-tab-replace'));
    expect(screen.getByTestId('node-replace-drawer')).toBeTruthy();

    // Verify non-preservable config notice renders for Frontend Dev candidate
    const lostConfigNotice = screen.getByTestId(
      'replace-lost-config-agent:agt_starter_frontend',
    );
    expect(lostConfigNotice.textContent).not.toContain('prompt template');
    expect(lostConfigNotice.textContent).toContain('crates/**/*.rs');

    // Expand incompatible candidates and verify Workspace Input is disabled with upstream/downstream explanations
    fireEvent.click(screen.getByTestId('replace-incompatible-toggle'));
    const workspaceDisabledBtn = screen.getByTestId(
      'replace-disabled-input:Workspace',
    );
    expect(workspaceDisabledBtn.hasAttribute('disabled')).toBe(true);
    expect(workspaceDisabledBtn.getAttribute('aria-disabled')).toBe('true');
    const workspaceIncompatibleCard = screen.getByTestId(
      'replace-incompatible-input:Workspace',
    );
    expect(workspaceIncompatibleCard.textContent).toContain('has no input ports');

    // Apply Frontend Dev replacement
    fireEvent.click(
      screen.getByTestId('replace-apply-agent:agt_starter_frontend'),
    );

    const stateAfterReplace = useFlowGraphStore.getState();
    expect(stateAfterReplace.isDirty).toBe(true);
    expect(stateAfterReplace.selectedNodeId).toBe('agent-backend-dev');
    expect(stateAfterReplace.validationErrors).toHaveLength(0);

    const replacedNode = stateAfterReplace.nodes.find(
      (n) => n.id === 'agent-backend-dev',
    );
    expect(replacedNode?.label).toBe('Frontend Dev');
    expect(replacedNode?.position).toEqual(initialPosition);
    expect(replacedNode?.ui_meta?.turn_id).toBe('turn_2_build');
    expect(replacedNode?.ui_meta?.parent_loop_id).toBe('dev-loop');
    expect(replacedNode?.ui_meta?.agent_id).toBeNull();
    expect(
      replacedNode !== undefined &&
        'Agent' in replacedNode.kind &&
        replacedNode.kind.Agent.agent_id,
    ).toBe('agt_starter_frontend');
    expect(
      replacedNode !== undefined &&
        'Agent' in replacedNode.kind &&
        replacedNode.kind.Agent.overrides?.main_prompt,
    ).toBe('Implement backend crates cleanly with zero unsafe code.');

    const replacedIncomingIds = stateAfterReplace.edges
      .filter((e) => e.target_node === 'agent-backend-dev')
      .map((e) => e.id)
      .sort();
    const replacedOutgoingIds = stateAfterReplace.edges
      .filter((e) => e.source_node === 'agent-backend-dev')
      .map((e) => e.id)
      .sort();
    expect(replacedIncomingIds).toEqual(initialIncomingIds);
    expect(replacedOutgoingIds).toEqual(initialOutgoingIds);

    expect(
      screen.getByTestId('lazy-inspector-host').getAttribute('data-node-id'),
    ).toBe('agent-backend-dev');
    expect(
      screen.getByTestId('replace-confirmation-banner').textContent,
    ).toContain('Frontend Dev');

    // Click Save -> verify saveFlow receives updated Frontend Dev node
    fireEvent.click(screen.getByTestId('toolbar-save'));
    await waitFor(() => {
      expect(clients.saveFlowSpy).toHaveBeenCalledTimes(1);
      expect(useFlowGraphStore.getState().isDirty).toBe(false);
    });

    const savedPayload = clients.saveFlowSpy.mock.calls[0]?.[0];
    const savedReplacedNode = savedPayload?.nodes.find(
      (n) => n.id === 'agent-backend-dev',
    );
    expect(savedReplacedNode?.label).toBe('Frontend Dev');
    expect(
      savedReplacedNode !== undefined &&
        'Agent' in savedReplacedNode.kind &&
        savedReplacedNode.kind.Agent.agent_id,
    ).toBe('agt_starter_frontend');

    // Simulate reload via getFlow (switch active store temporarily, then re-select saved flow from toolbar)
    act(() => {
      useFlowGraphStore.getState().loadFlow(findBuiltInFlowGraphTemplate('tpl_parallel_fanout'));
    });
    expect(useFlowGraphStore.getState().flowId).toBe('tpl_parallel_fanout');

    await waitFor(() => {
      expect(
        screen.getByTestId('toolbar-saved-flows').textContent,
      ).toContain('Custom Cards Factory');
    });

    fireEvent.change(screen.getByTestId('toolbar-saved-flows'), {
      target: { value: 'flw_custom_cards_factory' },
    });
    await waitFor(() => {
      expect(clients.getFlowSpy).toHaveBeenCalledWith(
        'flw_custom_cards_factory',
      );
      expect(useFlowGraphStore.getState().flowId).toBe(
        'flw_custom_cards_factory',
      );
    });
    const reloadedNode = useFlowGraphStore
      .getState()
      .nodes.find((n) => n.id === 'agent-backend-dev');
    expect(reloadedNode?.label).toBe('Frontend Dev');
    expect(
      reloadedNode !== undefined &&
        'Agent' in reloadedNode.kind &&
        reloadedNode.kind.Agent.agent_id,
    ).toBe('agt_starter_frontend');

    // ─── STAGE 3: Conditional Kanban Board, Structured Card Sync, Updates & Session Isolation ───
    fireEvent.click(screen.getByTestId('nav-item-home'));
    expect(screen.getByTestId('home-overview-page')).toBeTruthy();

    fireEvent.click(screen.getByTestId('home-new-session-button'));
    const modalA = screen.getByTestId('new-session-modal');

    // Verify declarative template Kanban badges
    expect(
      within(modalA).getByTestId(
        'new-session-template-tpl_session_software_factory',
      ),
    ).toBeTruthy();
    expect(
      within(modalA).getByTestId(
        'new-session-template-kanban-tpl_session_software_factory',
      ).textContent,
    ).toContain('Kanban Board');
    expect(
      within(modalA).getByTestId(
        'new-session-template-tpl_session_code_verification',
      ),
    ).toBeTruthy();
    expect(
      within(modalA).queryByTestId(
        'new-session-template-kanban-tpl_session_code_verification',
      ),
    ).toBeNull();

    // Create Session A using tpl_session_software_factory (starts with cards: [])
    fireEvent.click(
      within(modalA).getByTestId(
        'new-session-template-tpl_session_software_factory',
      ),
    );
    fireEvent.change(within(modalA).getByTestId('new-session-project'), {
      target: { value: 'prj_e2e_factory' },
    });
    fireEvent.change(within(modalA).getByTestId('new-session-title'), {
      target: { value: 'Session A Cards Factory' },
    });
    fireEvent.change(within(modalA).getByTestId('new-session-brief'), {
      target: { value: 'Implement wave-ordered Kanban card sync' },
    });
    fireEvent.click(within(modalA).getByTestId('new-session-submit'));

    await waitFor(() => {
      expect(screen.queryByTestId('new-session-modal')).toBeNull();
      expect(screen.getByTestId('session-workspace')).toBeTruthy();
    });

    expect(screen.getByTestId('session-title').textContent).toBe(
      'Session A Cards Factory',
    );
    const sessionAId = useNavigationStore.getState().activeSessionId;
    expect(sessionAId).not.toBeNull();

    // Board tab IS visible -> open Board -> verify empty state
    const sessionABoardTab = screen.getByTestId('session-tab-board');
    expect(sessionABoardTab).toBeTruthy();
    fireEvent.click(sessionABoardTab);
    expect(await screen.findByTestId('session-view-board')).toBeTruthy();
    expect(screen.getByTestId('board-empty-state')).toBeTruthy();

    // Switch to Turn (2 Planning) via Turn line / tab and sync C-1 and C-2 (depends on C-1)
    fireEvent.click(screen.getByTestId('board-empty-open-planning-turn'));
    expect(await screen.findByTestId('session-view-turn')).toBeTruthy();

    const sessionAObj = useSessionStore
      .getState()
      .sessions.find((s) => s.id === sessionAId);
    const planningTurn = sessionAObj?.turns.find((t) =>
      t.title.includes('Planning'),
    );
    expect(planningTurn).toBeDefined();
    if (planningTurn !== undefined) {
      fireEvent.click(screen.getByTestId(`turn-line-node-${planningTurn.id}`));
    }
    expect(screen.getByTestId('turn-structured-cards-panel')).toBeTruthy();

    const initialCardsPayload = JSON.stringify({
      cards: [
        {
          code: 'C-1',
          title: 'Build domain Kanban parser',
          brief: 'Validate card schemas and cycles',
          acceptance_criteria: 'Unit tests pass with zero warnings',
          tags: ['domain'],
          depends_on_codes: [],
          size: 'M',
        },
        {
          code: 'C-2',
          title: 'Render synchronized Board cards',
          brief: 'Display wave badges and unmet dependency guards',
          acceptance_criteria: 'Wave 2 blocks until C-1 completes',
          tags: ['ui'],
          depends_on_codes: ['C-1'],
          size: 'M',
        },
      ],
    });

    fireEvent.change(screen.getByTestId('turn-cards-json-input'), {
      target: { value: initialCardsPayload },
    });
    fireEvent.click(screen.getByTestId('turn-sync-cards-submit'));

    await waitFor(() => {
      expect(clients.syncTurnCardsSpy).toHaveBeenCalledTimes(1);
      expect(screen.getByTestId('turn-output-open-board')).toBeTruthy();
    });
    expect(screen.getByText('Kanban Cards')).toBeTruthy();

    // Verify Board view shows both C-1 (Wave 1) and C-2 (Wave 2, Waiting on C-1)
    fireEvent.click(screen.getByTestId('turn-output-open-board'));
    expect(screen.getByTestId('session-view-board')).toBeTruthy();
    expect(screen.getByTestId('board-card-C-1')).toBeTruthy();
    expect(screen.getByTestId('board-card-wave-C-1').textContent).toBe(
      'Wave 1',
    );
    expect(screen.getByTestId('board-card-C-2')).toBeTruthy();
    expect(screen.getByTestId('board-card-wave-C-2').textContent).toBe(
      'Wave 2',
    );
    expect(screen.getByTestId('board-card-blocked-deps-C-2').textContent).toBe(
      'Waiting on C-1',
    );

    // Switch back to Turn and re-sync C-1 with updated title & acceptance criteria -> updates in place
    fireEvent.click(screen.getByTestId('session-tab-turn'));
    const updatedC1Payload = JSON.stringify({
      cards: [
        {
          code: 'C-1',
          title: 'Build domain Kanban parser v2',
          brief: 'Validate card schemas, cycles, and updates',
          acceptance_criteria: 'Strict TS7 + Rust tests pass',
          tags: ['domain'],
          depends_on_codes: [],
          size: 'M',
        },
      ],
    });
    fireEvent.change(screen.getByTestId('turn-cards-json-input'), {
      target: { value: updatedC1Payload },
    });
    fireEvent.click(screen.getByTestId('turn-sync-cards-submit'));

    await waitFor(() => {
      expect(clients.syncTurnCardsSpy).toHaveBeenCalledTimes(2);
      const updatedSessionA = useSessionStore
        .getState()
        .sessions.find((s) => s.id === sessionAId);
      expect(updatedSessionA?.cards).toHaveLength(2);
      const updatedC1 = updatedSessionA?.cards.find((c) => c.code === 'C-1');
      expect(updatedC1?.title).toBe('Build domain Kanban parser v2');
      expect(updatedC1?.acceptance_criteria).toBe(
        'Strict TS7 + Rust tests pass',
      );
    });

    fireEvent.click(screen.getByTestId('session-tab-board'));
    expect(screen.getByTestId('board-card-C-1').textContent).toContain(
      'Build domain Kanban parser v2',
    );
    expect(screen.getByTestId('board-card-ac-C-1').textContent).toBe(
      'Strict TS7 + Rust tests pass',
    );

    // Return Home and create Session B using tpl_session_code_verification (no Cards contract)
    fireEvent.click(screen.getByTestId('session-back-home'));
    expect(screen.getByTestId('home-overview-page')).toBeTruthy();

    fireEvent.click(screen.getByTestId('home-new-session-button'));
    const modalB = screen.getByTestId('new-session-modal');
    fireEvent.click(
      within(modalB).getByTestId(
        'new-session-template-tpl_session_code_verification',
      ),
    );
    fireEvent.change(within(modalB).getByTestId('new-session-project'), {
      target: { value: 'prj_e2e_factory' },
    });
    fireEvent.change(within(modalB).getByTestId('new-session-title'), {
      target: { value: 'Session B Code Verification' },
    });
    fireEvent.change(within(modalB).getByTestId('new-session-brief'), {
      target: { value: 'Verify module invariants without Kanban cards' },
    });
    fireEvent.click(within(modalB).getByTestId('new-session-submit'));

    await waitFor(() => {
      expect(screen.queryByTestId('new-session-modal')).toBeNull();
      expect(screen.getByTestId('session-title').textContent).toBe(
        'Session B Code Verification',
      );
    });

    // Session B has NO Board tab and 0 cards (strict isolation from Session A)
    expect(screen.queryByTestId('session-tab-board')).toBeNull();
    const sessionBId = useNavigationStore.getState().activeSessionId;
    expect(sessionBId).not.toBe(sessionAId);

    const sessionBState = useSessionStore
      .getState()
      .sessions.find((s) => s.id === sessionBId);
    const sessionAStateAfter = useSessionStore
      .getState()
      .sessions.find((s) => s.id === sessionAId);
    expect(sessionBState?.cards).toHaveLength(0);
    expect(sessionAStateAfter?.cards).toHaveLength(2);
    expect(container.querySelector('input[type="password"]')).toBeNull();
  });

  it('activates Board strictly from imported agent and flow Cards contracts without any PM reference', async () => {
    const clients = createE2EClientsBundle();

    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={clients.apiClient}
        spec002Client={clients.spec002Client}
        spec003Client={clients.spec003Client}
        harnessClient={clients.harnessClient}
      />,
    );

    await waitFor(() => {
      expect(useAgentRosterStore.getState().agents).toHaveLength(15);
      expect(useProjectStore.getState().projects).toHaveLength(1);
    });

    // Import agt_custom_backlog_architect (Cards contract)
    fireEvent.click(screen.getByTestId('nav-item-agents'));
    fireEvent.click(screen.getByTestId('agents-more-actions'));
    fireEvent.click(screen.getByTestId('agents-import-json-button'));
    const agentModal = screen.getByTestId('agent-import-json-modal');
    fireEvent.change(
      within(agentModal).getByTestId('agent-import-json-textarea'),
      {
        target: {
          value: JSON.stringify(buildCustomBacklogArchitectAgentConfig()),
        },
      },
    );
    fireEvent.click(within(agentModal).getByTestId('agent-import-submit'));
    await waitFor(() => {
      expect(screen.queryByTestId('agent-import-json-modal')).toBeNull();
    });

    // Import flw_custom_cards_factory
    fireEvent.click(screen.getByTestId('nav-item-flows'));
    fireEvent.click(screen.getByTestId('flows-import-json-button'));
    const flowModal = screen.getByTestId('flow-import-json-modal');
    fireEvent.change(within(flowModal).getByTestId('flow-import-json-textarea'), {
      target: { value: JSON.stringify(buildCustomCardsFactoryFlowConfig()) },
    });
    fireEvent.click(within(flowModal).getByTestId('flow-import-submit'));
    await waitFor(() => {
      expect(screen.queryByTestId('flow-import-json-modal')).toBeNull();
    });

    // Switch active canvas graph to Parallel Fan-Out so flow-linked Kanban resolution relies on knownFlows
    act(() => {
      useFlowGraphStore.getState().loadFlow(findBuiltInFlowGraphTemplate('tpl_parallel_fanout'));
    });

    // Return Home -> NewSessionModal -> import custom SessionTemplateConfigFile with NO PM & expected_kind: Text
    fireEvent.click(screen.getByTestId('nav-item-home'));
    fireEvent.click(screen.getByTestId('home-new-session-button'));
    const sessionModal = screen.getByTestId('new-session-modal');

    const customSessionTemplate: SessionTemplateConfigFile = {
      schema_version: 1,
      template_id: 'tpl_session_custom_backlog',
      name: 'Backlog Architect Session',
      description: 'Contract-driven Cards session without PM',
      flow_id: 'flw_custom_cards_factory',
      delivery_policy: 'AfterFinalTurn',
      commit_author_mode: 'KeepAgentName',
      yolo_default: false,
      turns: [
        {
          id: 'trn_arch_cards',
          order_index: 1,
          round: 1,
          title: '1 Architecture Decomposition',
          requires: 'Brief',
          output_spec: {
            requirement: 'Required',
            expected_kind: 'Text',
            description: 'Turn spec says Text; agent and linked flow emit Cards',
          },
          human_gate: false,
          loop_label: null,
          agent_ids: ['agt_custom_backlog_architect'],
        },
      ],
    };

    fireEvent.click(
      within(sessionModal).getByTestId('new-session-import-template-toggle'),
    );
    fireEvent.change(
      within(sessionModal).getByTestId('new-session-import-template-input'),
      { target: { value: JSON.stringify(customSessionTemplate) } },
    );
    fireEvent.click(
      within(sessionModal).getByTestId('new-session-import-template-submit'),
    );

    expect(
      within(sessionModal).getByTestId(
        'new-session-template-kanban-tpl_session_custom_backlog',
      ).textContent,
    ).toContain('Kanban Board');

    fireEvent.change(within(sessionModal).getByTestId('new-session-project'), {
      target: { value: 'prj_e2e_factory' },
    });
    fireEvent.change(within(sessionModal).getByTestId('new-session-title'), {
      target: { value: 'Backlog Architect Session Run' },
    });
    fireEvent.click(within(sessionModal).getByTestId('new-session-submit'));

    await waitFor(() => {
      expect(screen.queryByTestId('new-session-modal')).toBeNull();
      expect(screen.getByTestId('session-workspace')).toBeTruthy();
    });

    expect(screen.getByTestId('session-tab-board')).toBeTruthy();
    fireEvent.click(screen.getByTestId('session-tab-turn'));
    const cardsPanel = await screen.findByTestId('turn-structured-cards-panel');
    expect(cardsPanel.textContent).toContain('author: Backlog Architect');
  });
});
