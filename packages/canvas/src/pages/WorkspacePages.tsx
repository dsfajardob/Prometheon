import { useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentId,
  AgentProfile,
  BrowseDirectoryResponse,
  CopySpecToProjectResponse,
  CreateAgentProfileRequest,
  CreateProjectRequest,
  CreateProjectSpecRequest,
  FlowId,
  FlowSummary,
  FlowTemplateId,
  Project,
  ProjectFlowView,
  ProjectId,
  ProjectSpecDetail,
  RunId,
  RunSingleAgentFlowRequest,
  Session,
  SessionId,
  SessionViewTab,
  SpecId,
  StartRunResponse,
  UpdateAgentProfileRequest,
  UpdateProjectRequest,
  UpdateProjectSpecRequest,
} from '@prometheon/contracts';
import {
  computeLast30DaysOverview,
  computeSessionUsage,
  createStarterAgents,
  describeSessionStand,
  formatBreakReason,
  selectActiveProjectRecord,
  useAgentRosterStore,
  useNavigationStore,
  useProjectStore,
  useRunTelemetryStore,
  useSessionStore,
} from '@prometheon/domain';
import type {
  AppPage,
  AttentionResolutionDecision,
  HarnessConfigApiClient,
  ProjectEntry,
  ProjectWorkspaceTab,
  Spec002ApiClient,
  Spec003ApiClient,
} from '@prometheon/domain';
import {
  Badge,
  Button,
  NodeStatusBadge,
  Panel,
  RunStatusBadge,
  TokenChip,
} from '@prometheon/ui';
import {
  Activity,
  ArrowRight,
  BookOpen,
  Bot,
  Boxes,
  Eye,
  Layers,
  LayoutDashboard,
  Terminal,
  Users,
  Workflow,
} from 'lucide-react';
import { HomeOverviewPage } from '../home';
import { AgentsTab, ProjectWorkspaceView } from '../workspace';

export interface WorkspacePagesProps {
  readonly activePage: Exclude<AppPage, 'flows'>;
  readonly activeProject: ProjectEntry | undefined;
  readonly savedFlows: readonly FlowSummary[];
  readonly spec002Client: Spec002ApiClient;
  readonly spec003Client?: Spec003ApiClient | undefined;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly onOpenFlows: () => void;
  readonly onOpenWatch: () => void;
  readonly onSelectFlow: (flowId: FlowId) => void;
  readonly onSelectWorkspaceProject: (projectId: ProjectId | null) => void;
  readonly onRunSingleAgentFlow: (
    projectId: ProjectId,
    req: RunSingleAgentFlowRequest,
  ) => Promise<StartRunResponse>;
  readonly onBrowseDirectory?:
    | ((
        path?: string,
        includeHidden?: boolean,
      ) => Promise<BrowseDirectoryResponse>)
    | undefined;
  readonly onCreateDirectory?:
    | ((parentPath: string, name: string) => Promise<BrowseDirectoryResponse>)
    | undefined;
  readonly renderSessionWorkspace?:
    | ((session: Session) => ReactElement)
    | undefined;
  readonly onOpenNewSessionModal?: (() => void) | undefined;
}

function HomePage(props: {
  readonly spec002Client: Spec002ApiClient;
  readonly spec003Client?: Spec003ApiClient | undefined;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly onOpenWatch: () => void;
  readonly onSelectWorkspaceProject: (projectId: ProjectId | null) => void;
  readonly onRunSingleAgentFlow: (
    projectId: ProjectId,
    req: RunSingleAgentFlowRequest,
  ) => Promise<StartRunResponse>;
  readonly onBrowseDirectory?:
    | ((
        path?: string,
        includeHidden?: boolean,
      ) => Promise<BrowseDirectoryResponse>)
    | undefined;
  readonly onCreateDirectory?:
    | ((parentPath: string, name: string) => Promise<BrowseDirectoryResponse>)
    | undefined;
  readonly renderSessionWorkspace?:
    | ((session: Session) => ReactElement)
    | undefined;
  readonly onOpenNewSessionModal?: (() => void) | undefined;
}): ReactElement {
  const {
    spec002Client,
    spec003Client,
    harnessClient,
    onOpenWatch,
    onSelectWorkspaceProject,
    onRunSingleAgentFlow,
    onBrowseDirectory,
    onCreateDirectory,
    renderSessionWorkspace,
    onOpenNewSessionModal,
  } = props;

  const projects = useProjectStore((state) => state.projects);
  const activeBackendProjectId = useProjectStore(
    (state) => state.activeProjectId,
  );
  const activeBackendProject = useProjectStore(selectActiveProjectRecord);
  const activeTab = useProjectStore((state) => state.activeTab);
  const specs = useProjectStore((state) => state.specs);
  const activeSpecDetail = useProjectStore((state) => state.activeSpecDetail);
  const includeArchivedSpecs = useProjectStore(
    (state) => state.includeArchivedSpecs,
  );
  const projectFlows = useProjectStore((state) => state.projectFlows);
  const loadingProjects = useProjectStore((state) => state.loadingProjects);
  const loadingWorkspace = useProjectStore((state) => state.loadingWorkspace);
  const projectErrorMessage = useProjectStore((state) => state.errorMessage);
  const projectFieldErrors = useProjectStore((state) => state.fieldErrors);

  const agents = useAgentRosterStore((state) => state.agents);
  const providers = useAgentRosterStore((state) => state.providers);
  const loadingProviders = useAgentRosterStore(
    (state) => state.loadingProviders,
  );
  const loadingAgents = useAgentRosterStore((state) => state.loadingAgents);
  const agentErrorMessage = useAgentRosterStore((state) => state.errorMessage);
  const agentFieldErrors = useAgentRosterStore((state) => state.fieldErrors);

  const sessions = useSessionStore((state) => state.sessions);
  const activeSessionId = useNavigationStore((state) => state.activeSessionId);

  const [savingProject, setSavingProject] = useState<boolean>(false);

  const activeSession =
    activeSessionId !== null
      ? (sessions.find((session) => session.id === activeSessionId) ?? null)
      : null;

  if (activeSession !== null && renderSessionWorkspace !== undefined) {
    return (
      <div
        data-testid="page-home"
        className="flex min-h-0 flex-1 flex-col overflow-hidden bg-background text-foreground"
      >
        {renderSessionWorkspace(activeSession)}
      </div>
    );
  }

  const handleSelectTab = (tab: ProjectWorkspaceTab): void => {
    useProjectStore.getState().clearErrors();
    useAgentRosterStore.getState().clearErrors();
    useProjectStore.getState().setActiveTab(tab);
  };

  const handleCreateProject = (
    req: CreateProjectRequest,
  ): Promise<Project | null> =>
    useProjectStore.getState().createProject(spec002Client, req);

  const handleDeleteProject = (projectId: ProjectId): Promise<boolean> =>
    useProjectStore.getState().deleteProject(spec002Client, projectId);

  const handleClearProjectErrors = (): void => {
    useProjectStore.getState().clearErrors();
  };

  const handleClearAgentErrors = (): void => {
    useAgentRosterStore.getState().clearErrors();
  };

  const handleRefreshProviders = (): Promise<readonly unknown[]> =>
    useAgentRosterStore.getState().loadProviders(spec002Client, true);

  const handleCreateAgent = (
    req: CreateAgentProfileRequest,
  ): Promise<AgentProfile | null> =>
    useAgentRosterStore.getState().createAgent(spec002Client, req);

  const handleUpdateAgent = (
    id: AgentId,
    req: UpdateAgentProfileRequest,
  ): Promise<AgentProfile | null> =>
    useAgentRosterStore.getState().updateAgent(spec002Client, id, req);

  const handleDuplicateAgent = (
    agent: AgentProfile,
  ): Promise<AgentProfile | null> =>
    useAgentRosterStore.getState().duplicateAgent(spec002Client, agent);

  const handleDeleteAgent = (id: AgentId): Promise<boolean> =>
    useAgentRosterStore.getState().deleteAgent(spec002Client, id);

  if (activeBackendProject !== null) {
    const projectId = activeBackendProject.id;

    const handleAssignFlowSlot = (
      flowTemplateId: FlowTemplateId,
      _slotKey: string,
      _agentId: AgentId | null,
      nextAssignments: Record<string, AgentId>,
    ): Promise<ProjectFlowView | null> =>
      useProjectStore
        .getState()
        .updateFlowBinding(
          spec002Client,
          projectId,
          flowTemplateId,
          nextAssignments,
        );

    const handleRunSingleAgent = (
      req: RunSingleAgentFlowRequest,
    ): Promise<StartRunResponse> => onRunSingleAgentFlow(projectId, req);

    const handleOpenRun = (_runId: RunId): void => {
      onOpenWatch();
    };

    const handleToggleIncludeArchivedSpecs = (include: boolean): Promise<void> =>
      useProjectStore
        .getState()
        .setIncludeArchivedSpecs(spec002Client, include);

    const handleSelectSpec = (
      specId: SpecId,
    ): Promise<ProjectSpecDetail | null> =>
      useProjectStore.getState().selectSpec(spec002Client, specId);

    const handleCreateSpec = (
      req: CreateProjectSpecRequest,
    ): Promise<ProjectSpecDetail | null> =>
      useProjectStore.getState().createSpec(spec002Client, projectId, req);

    const handleUpdateSpec = (
      specId: SpecId,
      req: UpdateProjectSpecRequest,
    ): Promise<ProjectSpecDetail | null> =>
      useProjectStore.getState().updateSpec(spec002Client, specId, req);

    const handleCopySpecToProject = (
      specId: SpecId,
      version?: number,
    ): Promise<CopySpecToProjectResponse | null> =>
      useProjectStore
        .getState()
        .copySpecToProject(spec002Client, specId, version);

    const handleSaveInstruction = async (
      coreInstruction: string,
    ): Promise<Project | null> => {
      setSavingProject(true);
      try {
        return await useProjectStore
          .getState()
          .updateProject(spec002Client, projectId, {
            core_instruction: coreInstruction,
          });
      } finally {
        setSavingProject(false);
      }
    };

    const handleUpdateFolders = async (
      req: UpdateProjectRequest,
    ): Promise<Project | null> => {
      setSavingProject(true);
      try {
        return await useProjectStore
          .getState()
          .updateProject(spec002Client, projectId, req);
      } finally {
        setSavingProject(false);
      }
    };

    return (
      <div
        data-testid="page-home"
        className="flex min-h-0 flex-1 flex-col overflow-hidden bg-background text-foreground"
      >
        <ProjectWorkspaceView
          project={activeBackendProject}
          activeTab={activeTab}
          onSelectTab={handleSelectTab}
          onBackToProjects={(): void => {
            onSelectWorkspaceProject(null);
          }}
          projectFlows={projectFlows}
          agents={agents}
          providers={providers}
          specs={specs}
          activeSpecDetail={activeSpecDetail}
          includeArchivedSpecs={includeArchivedSpecs}
          loadingWorkspace={loadingWorkspace}
          loadingProviders={loadingProviders}
          loadingAgents={loadingAgents}
          savingProject={savingProject}
          projectErrorMessage={projectErrorMessage}
          projectFieldErrors={projectFieldErrors}
          agentErrorMessage={agentErrorMessage}
          agentFieldErrors={agentFieldErrors}
          onClearProjectErrors={handleClearProjectErrors}
          onClearAgentErrors={handleClearAgentErrors}
          onAssignFlowSlot={handleAssignFlowSlot}
          onRunSingleAgentFlow={handleRunSingleAgent}
          onOpenRun={handleOpenRun}
          onRefreshProviders={(): Promise<void> =>
            handleRefreshProviders().then((): void => undefined)
          }
          onCreateAgent={handleCreateAgent}
          onUpdateAgent={handleUpdateAgent}
          onDuplicateAgent={handleDuplicateAgent}
          onDeleteAgent={handleDeleteAgent}
          onToggleIncludeArchivedSpecs={handleToggleIncludeArchivedSpecs}
          onSelectSpec={handleSelectSpec}
          onCreateSpec={handleCreateSpec}
          onUpdateSpec={handleUpdateSpec}
          onCopySpecToProject={handleCopySpecToProject}
          onSaveInstruction={handleSaveInstruction}
          onUpdateFolders={handleUpdateFolders}
          onBrowseDirectory={onBrowseDirectory}
          onCreateDirectory={onCreateDirectory}
          harnessClient={harnessClient}
        />
      </div>
    );
  }

  const handleOpenSession = (
    sessionId: SessionId,
    tab?: SessionViewTab,
  ): void => {
    useNavigationStore.getState().openSession(sessionId, tab);
  };

  const handleResolveAttention = (
    itemId: string,
    decision: AttentionResolutionDecision,
  ): Promise<void> =>
    useSessionStore
      .getState()
      .resolveAttentionItem(itemId, decision, spec003Client);

  return (
    <div
      data-testid="page-home"
      className="flex min-h-0 flex-1 flex-col overflow-hidden bg-background text-foreground"
    >
      <HomeOverviewPage
        sessions={sessions}
        agents={agents}
        projects={projects}
        activeProjectId={activeBackendProjectId}
        loadingProjects={loadingProjects}
        projectErrorMessage={projectErrorMessage}
        projectFieldErrors={projectFieldErrors}
        onOpenNewSession={onOpenNewSessionModal}
        onOpenSession={handleOpenSession}
        onResolveAttention={handleResolveAttention}
        onOpenProject={onSelectWorkspaceProject}
        onCreateProject={handleCreateProject}
        onDeleteProject={handleDeleteProject}
        onClearProjectErrors={handleClearProjectErrors}
        onBrowseDirectory={onBrowseDirectory}
        onCreateDirectory={onCreateDirectory}
      />
    </div>
  );
}

function DashboardActiveRunCard(props: {
  readonly onOpenFlows: () => void;
}): ReactElement | null {
  const activeRunId = useRunTelemetryStore((state) => state.activeRunId);
  const runStatus = useRunTelemetryStore((state) => state.runStatus);
  const totalTokens = useRunTelemetryStore((state) => state.totalTokens);

  if (activeRunId === null) {
    return null;
  }

  return (
    <Panel title="Active Run Telemetry" testId="dashboard-active-run">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex flex-wrap items-center gap-2.5">
          <span className="font-mono text-xs tabular-nums text-secondary-foreground">
            {activeRunId}
          </span>
          {runStatus !== null ? <RunStatusBadge status={runStatus} /> : null}
          <TokenChip
            inputTokens={totalTokens.input_tokens}
            outputTokens={totalTokens.output_tokens}
          />
        </div>
        <Button variant="primary" size="sm" onClick={props.onOpenFlows}>
          <span>Inspect in Flows</span>
          <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
        </Button>
      </div>
    </Panel>
  );
}

function DashboardPage(props: {
  readonly onOpenFlows: () => void;
}): ReactElement {
  const sessions = useSessionStore((state) => state.sessions);
  const overview = computeLast30DaysOverview(sessions);
  const totalTokens = overview.totalInputTokens + overview.totalOutputTokens;

  return (
    <main
      data-testid="page-dashboard"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto bg-background p-8 text-foreground"
    >
      <div className="mx-auto max-w-5xl space-y-6">
        <header className="flex flex-wrap items-start justify-between gap-4 border-b border-border pb-6">
          <div className="space-y-2">
            <div className="flex items-center gap-2.5">
              <span
                aria-hidden="true"
                className="flex h-8 w-8 items-center justify-center rounded-lg border border-border bg-card text-secondary-foreground shadow-2xs"
              >
                <LayoutDashboard className="h-4 w-4" />
              </span>
              <h1 className="text-xl font-semibold tracking-tight text-foreground">
                Dashboard
              </h1>
              <Badge tone="neutral">Last 30 days</Badge>
            </div>
            <p className="max-w-2xl text-sm text-muted-foreground">
              Cross-session usage, turn progress, and zero-credential host CLI
              consumption across your projects.
            </p>
          </div>
          <Button variant="secondary" onClick={props.onOpenFlows}>
            <span>Open Flows</span>
            <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
          </Button>
        </header>

        <DashboardActiveRunCard onOpenFlows={props.onOpenFlows} />

        <div className="grid grid-cols-2 gap-3 md:grid-cols-5">
          <div className="rounded-xl border border-border bg-card p-4 shadow-2xs">
            <div className="text-[11px] font-medium text-muted-foreground">
              Sessions
            </div>
            <div className="mt-1 text-xl font-semibold tabular-nums text-card-foreground">
              {`${String(overview.completedSessions)} / ${String(overview.totalSessions)}`}
            </div>
            <div className="mt-0.5 text-[11px] tabular-nums text-muted-foreground">
              {`${String(overview.activeSessions)} active · ${String(overview.needsYouCount)} waiting`}
            </div>
          </div>

          <div className="rounded-xl border border-border bg-card p-4 shadow-2xs">
            <div className="text-[11px] font-medium text-muted-foreground">
              Turns Completed
            </div>
            <div className="mt-1 text-xl font-semibold tabular-nums text-card-foreground">
              {String(overview.turnsCompleted)}
            </div>
            <div className="mt-0.5 text-[11px] text-muted-foreground">
              Personalized turns
            </div>
          </div>

          <div className="rounded-xl border border-border bg-card p-4 shadow-2xs">
            <div className="text-[11px] font-medium text-muted-foreground">
              Cards Done
            </div>
            <div className="mt-1 text-xl font-semibold tabular-nums text-card-foreground">
              {`${String(overview.cardsDone)} / ${String(overview.cardsTotal)}`}
            </div>
            <div className="mt-0.5 text-[11px] text-muted-foreground">
              Board deliverables
            </div>
          </div>

          <div className="rounded-xl border border-border bg-card p-4 shadow-2xs">
            <div className="text-[11px] font-medium text-muted-foreground">
              Tokens
            </div>
            <div className="mt-1 text-xl font-semibold tabular-nums text-card-foreground">
              {totalTokens >= 1_000_000
                ? `${(totalTokens / 1_000_000).toFixed(1)}M`
                : totalTokens >= 1_000
                  ? `${(totalTokens / 1_000).toFixed(1)}k`
                  : String(totalTokens)}
            </div>
            <div className="mt-0.5 text-[11px] text-muted-foreground">
              Host CLI telemetry
            </div>
          </div>

          <div className="rounded-xl border border-border bg-card p-4 shadow-2xs">
            <div className="text-[11px] font-medium text-muted-foreground">
              Billed · API-eq
            </div>
            <div className="mt-1 text-xl font-semibold tabular-nums text-card-foreground">
              $0.00
            </div>
            <div className="mt-0.5 text-[11px] tabular-nums text-muted-foreground">
              {`$${overview.apiEquivalentUsd.toFixed(2)} API-equivalent`}
            </div>
          </div>
        </div>

        <Panel title="Sessions Usage Breakdown">
          {sessions.length === 0 ? (
            <p className="text-xs text-muted-foreground">
              No sessions recorded yet. Start a session from Home to track
              per-turn and per-agent consumption.
            </p>
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full border-collapse text-left text-xs">
                <thead>
                  <tr className="border-b border-border text-[10px] uppercase tracking-wider text-muted-foreground">
                    <th className="py-2 pr-4 font-medium">Session</th>
                    <th className="py-2 pr-4 font-medium">Project</th>
                    <th className="py-2 pr-4 font-medium">Status</th>
                    <th className="py-2 pr-4 font-medium">Turns</th>
                    <th className="py-2 pr-4 font-medium">Cards</th>
                    <th className="py-2 pr-4 font-medium">API-eq</th>
                    <th className="py-2 text-right font-medium">Inspect</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-border">
                  {sessions.map((session) => {
                    const usage = computeSessionUsage(session);
                    const doneTurns = session.turns.filter(
                      (turn) =>
                        turn.status === 'Done' || turn.status === 'Skipped',
                    ).length;
                    return (
                      <tr key={session.id}>
                        <td className="py-2.5 pr-4 font-medium text-foreground">
                          {session.title}
                        </td>
                        <td className="py-2.5 pr-4 text-muted-foreground">
                          {session.project_name}
                        </td>
                        <td className="py-2.5 pr-4">
                          <Badge
                            tone={
                              session.status === 'Completed'
                                ? 'success'
                                : session.status === 'NeedsYou'
                                  ? 'warning'
                                  : session.status === 'Failed'
                                    ? 'danger'
                                    : 'neutral'
                            }
                          >
                            {session.status}
                          </Badge>
                        </td>
                        <td className="py-2.5 pr-4 font-mono tabular-nums text-secondary-foreground">
                          {`${String(doneTurns)} / ${String(session.turns.length)}`}
                        </td>
                        <td className="py-2.5 pr-4 font-mono tabular-nums text-secondary-foreground">
                          {`${String(usage.cardsDone)} / ${String(usage.cardsTotal)}`}
                        </td>
                        <td className="py-2.5 pr-4 font-mono tabular-nums text-secondary-foreground">
                          {`$${usage.apiEquivalentUsd.toFixed(2)}`}
                        </td>
                        <td className="py-2.5 text-right">
                          <Button
                            variant="ghost"
                            size="sm"
                            onClick={(): void => {
                              useNavigationStore
                                .getState()
                                .openSession(session.id, 'usage');
                            }}
                          >
                            <span>Open Usage</span>
                            <ArrowRight
                              className="h-3 w-3"
                              aria-hidden="true"
                            />
                          </Button>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
        </Panel>
      </div>
    </main>
  );
}

function WatchPage(props: { readonly onOpenFlows: () => void }): ReactElement {
  const activeRunId = useRunTelemetryStore((state) => state.activeRunId);
  const runStatus = useRunTelemetryStore((state) => state.runStatus);
  const totalTokens = useRunTelemetryStore((state) => state.totalTokens);
  const nodesById = useRunTelemetryStore((state) => state.nodesById);
  const logsByNodeId = useRunTelemetryStore((state) => state.logsByNodeId);
  const wsState = useRunTelemetryStore((state) => state.wsState);
  const sessions = useSessionStore((state) => state.sessions);
  const liveSessions = sessions.filter(
    (s) => s.status === 'Running' || s.status === 'NeedsYou',
  );

  const nodeSnapshots = Object.values(nodesById);
  const logEntries = Object.entries(logsByNodeId).flatMap(([nodeId, lines]) =>
    lines.map((line, index) => ({
      key: `${nodeId}-${String(line.timestampUnixMs)}-${String(index)}`,
      nodeId,
      stream: line.stream,
      text: line.text,
    })),
  );

  return (
    <main
      data-testid="page-watch"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto bg-background p-8 text-foreground"
    >
      <div className="mx-auto max-w-5xl space-y-6">
        <header className="flex flex-wrap items-start justify-between gap-4 border-b border-border pb-6">
          <div className="space-y-2">
            <div className="flex items-center gap-2.5">
              <span
                aria-hidden="true"
                className="flex h-8 w-8 items-center justify-center rounded-lg border border-border bg-card text-secondary-foreground shadow-2xs"
              >
                <Eye className="h-4 w-4" />
              </span>
              <h1 className="text-xl font-semibold tracking-tight text-foreground">
                Watch
              </h1>
              {activeRunId !== null ? (
                <Badge tone="info">Live Run</Badge>
              ) : (
                <Badge tone="neutral">Idle</Badge>
              )}
            </div>
            <p className="max-w-2xl text-sm text-muted-foreground">
              Live execution monitor for active node telemetry, loop iterations,
              and host CLI session streams.
            </p>
          </div>
          <Button variant="primary" onClick={props.onOpenFlows}>
            <span>
              {activeRunId !== null ? 'Inspect in Flows' : 'Go to Flows'}
            </span>
            <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
          </Button>
        </header>

        {activeRunId !== null ? (
          <div className="space-y-4">
            <Panel title="Active Run Summary" testId="watch-active-run">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="flex flex-wrap items-center gap-2.5">
                  <Activity
                    className="h-4 w-4 text-status-success"
                    aria-hidden="true"
                  />
                  <span className="font-mono text-xs tabular-nums text-foreground">
                    {activeRunId}
                  </span>
                  {runStatus !== null ? (
                    <RunStatusBadge status={runStatus} />
                  ) : null}
                  <Badge tone="neutral">{`WS: ${wsState}`}</Badge>
                </div>
                <TokenChip
                  inputTokens={totalTokens.input_tokens}
                  outputTokens={totalTokens.output_tokens}
                />
              </div>
            </Panel>

            <Panel title="Per-Node Runtime Status">
              {nodeSnapshots.length === 0 ? (
                <p className="text-xs text-muted-foreground">
                  Waiting for node execution events...
                </p>
              ) : (
                <div className="overflow-x-auto">
                  <table className="w-full border-collapse text-left text-xs">
                    <thead>
                      <tr className="border-b border-border text-[10px] uppercase tracking-wider text-muted-foreground">
                        <th className="py-2 pr-4 font-semibold">Node</th>
                        <th className="py-2 pr-4 font-semibold">Status</th>
                        <th className="py-2 pr-4 font-semibold">Iteration</th>
                        <th className="py-2 pr-4 font-semibold">Tokens</th>
                        <th className="py-2 font-semibold">Break Reason</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-border">
                      {nodeSnapshots.map((snapshot) => (
                        <tr key={snapshot.nodeId}>
                          <td className="py-2 pr-4 font-mono text-foreground">
                            {snapshot.nodeId}
                          </td>
                          <td className="py-2 pr-4">
                            <NodeStatusBadge status={snapshot.status} />
                          </td>
                          <td className="py-2 pr-4 font-mono tabular-nums text-secondary-foreground">
                            {String(snapshot.iteration)}
                          </td>
                          <td className="py-2 pr-4">
                            <TokenChip
                              inputTokens={snapshot.tokenUsage.input_tokens}
                              outputTokens={snapshot.tokenUsage.output_tokens}
                              compact
                            />
                          </td>
                          <td className="py-2 text-muted-foreground">
                            {snapshot.breakReason !== null
                              ? formatBreakReason(snapshot.breakReason)
                              : '—'}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
            </Panel>

            {logEntries.length > 0 ? (
              <Panel title="Live Stream Logs" testId="watch-live-logs">
                <div className="max-h-64 space-y-1 overflow-y-auto rounded-md border border-border bg-muted p-3 font-mono text-[11px] leading-relaxed text-foreground">
                  {logEntries.map((entry) => (
                    <div key={entry.key} className="flex items-start gap-2">
                      <Terminal
                        className="mt-0.5 h-3 w-3 shrink-0 text-muted-foreground"
                        aria-hidden="true"
                      />
                      <span className="shrink-0 text-muted-foreground">
                        {`[${entry.nodeId}]`}
                      </span>
                      <span
                        className={
                          entry.stream === 'Stderr'
                            ? 'text-status-warning'
                            : 'text-foreground'
                        }
                      >
                        {entry.text}
                      </span>
                    </div>
                  ))}
                </div>
              </Panel>
            ) : null}
          </div>
        ) : (
          <Panel title="Multi-Run Watch Stream" testId="watch-idle-placeholder">
            <div className="flex flex-col items-start gap-3 py-2">
              <p className="text-xs leading-relaxed text-muted-foreground">
                No raw flow graph run is streaming right now. Start a flow from
                a Project Workspace or the Flows editor, or inspect an active
                turn-based session below.
              </p>
              {liveSessions.length > 0 ? (
                <div className="w-full space-y-2 pt-1">
                  {liveSessions.map((session) => (
                    <div
                      key={session.id}
                      className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-border bg-muted px-3.5 py-2.5"
                    >
                      <div className="min-w-0 space-y-0.5">
                        <div className="truncate text-xs font-medium text-foreground">
                          {session.title}
                        </div>
                        <div className="truncate text-[11px] text-muted-foreground">
                          {describeSessionStand(session)}
                        </div>
                      </div>
                      <Button
                        variant="secondary"
                        size="sm"
                        onClick={(): void => {
                          useNavigationStore
                            .getState()
                            .openSession(session.id, 'graph');
                        }}
                      >
                        <span>Open Session Graph</span>
                        <ArrowRight
                          className="h-3.5 w-3.5"
                          aria-hidden="true"
                        />
                      </Button>
                    </div>
                  ))}
                </div>
              ) : null}
              <Button variant="secondary" size="sm" onClick={props.onOpenFlows}>
                <span>Go to Flows</span>
                <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
              </Button>
            </div>
          </Panel>
        )}
      </div>
    </main>
  );
}

function AgentsPage(props: {
  readonly spec002Client: Spec002ApiClient;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
}): ReactElement {
  const { spec002Client, harnessClient } = props;

  const agents = useAgentRosterStore((state) => state.agents);
  const providers = useAgentRosterStore((state) => state.providers);
  const loadingProviders = useAgentRosterStore(
    (state) => state.loadingProviders,
  );
  const loadingAgents = useAgentRosterStore((state) => state.loadingAgents);
  const errorMessage = useAgentRosterStore((state) => state.errorMessage);
  const fieldErrors = useAgentRosterStore((state) => state.fieldErrors);

  const handleLoadStarterAgents = async (): Promise<void> => {
    const starterList = createStarterAgents();
    const installedProviders = new Set(
      providers.filter((item) => item.installed).map((item) => item.id),
    );
    let createdCount = 0;
    for (const preset of starterList) {
      if (
        preset.runtime.runtime_kind === 'cli_harness' &&
        installedProviders.size > 0 &&
        !installedProviders.has(preset.runtime.provider)
      ) {
        continue;
      }
      const created = await useAgentRosterStore
        .getState()
        .createAgent(spec002Client, {
          project_id: null,
          name: preset.name,
          role: preset.role,
          avatar_cas_hash: preset.avatar_cas_hash ?? null,
          runtime: preset.runtime,
          output_contract: preset.output_contract,
          budgets: preset.budgets,
          ui_meta: preset.ui_meta ?? null,
        });
      if (created !== null) {
        createdCount += 1;
      }
    }
    if (createdCount === 0 && useAgentRosterStore.getState().agents.length === 0) {
      useAgentRosterStore.setState({
        agents: [...starterList],
        errorMessage: null,
        fieldErrors: {},
      });
    }
  };

  return (
    <div
      data-testid="page-agents"
      className="flex min-h-0 flex-1 flex-col overflow-hidden bg-background text-foreground"
    >
      <AgentsTab
        projectId={null}
        agents={agents}
        providers={providers}
        loadingProviders={loadingProviders}
        loadingAgents={loadingAgents}
        errorMessage={errorMessage}
        fieldErrors={fieldErrors}
        onLoadStarterAgents={handleLoadStarterAgents}
        onRefreshProviders={(): Promise<void> =>
          useAgentRosterStore
            .getState()
            .loadProviders(spec002Client, true)
            .then((): void => undefined)
        }
        onCreateAgent={(
          req: CreateAgentProfileRequest,
        ): Promise<AgentProfile | null> =>
          useAgentRosterStore.getState().createAgent(spec002Client, req)
        }
        onUpdateAgent={(
          id: AgentId,
          req: UpdateAgentProfileRequest,
        ): Promise<AgentProfile | null> =>
          useAgentRosterStore.getState().updateAgent(spec002Client, id, req)
        }
        onDuplicateAgent={(
          agent: AgentProfile,
        ): Promise<AgentProfile | null> =>
          useAgentRosterStore
            .getState()
            .duplicateAgent(spec002Client, agent, null)
        }
        onDeleteAgent={(id: AgentId): Promise<boolean> =>
          useAgentRosterStore.getState().deleteAgent(spec002Client, id)
        }
        onClearErrors={(): void => {
          useAgentRosterStore.getState().clearErrors();
        }}
        harnessClient={harnessClient}
      />
    </div>
  );
}

function LibraryPage(props: {
  readonly onOpenFlows: () => void;
  readonly onOpenNewSession?: (() => void) | undefined;
}): ReactElement {
  return (
    <main
      data-testid="page-library"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto bg-background p-8 text-foreground"
    >
      <div className="mx-auto max-w-5xl space-y-6">
        <header className="flex flex-wrap items-start justify-between gap-4 border-b border-border pb-6">
          <div className="space-y-2">
            <div className="flex items-center gap-2.5">
              <span
                aria-hidden="true"
                className="flex h-8 w-8 items-center justify-center rounded-lg border border-border bg-card text-secondary-foreground shadow-2xs"
              >
                <BookOpen className="h-4 w-4" />
              </span>
              <h1 className="text-xl font-semibold tracking-tight text-foreground">
                Library
              </h1>
              <Badge tone="neutral">Starter Packs</Badge>
            </div>
            <p className="max-w-2xl text-sm text-muted-foreground">
              Built-in flow and agent starter packs ready to use in your
              sessions and project workspaces, plus reusable subflows and CAS
              asset catalogs.
            </p>
          </div>
        </header>

        <Panel title="Built-in Flow & Agent Starter Packs">
          <div className="grid grid-cols-1 gap-4 md:grid-cols-3">
            <div
              data-testid="library-pack-single-agent"
              className="flex flex-col justify-between gap-4 rounded-xl border border-border bg-muted/60 p-4"
            >
              <div className="space-y-2">
                <div className="flex items-center justify-between gap-2">
                  <span className="inline-flex items-center gap-2 text-sm font-semibold text-foreground">
                    <Workflow
                      className="h-4 w-4 text-secondary-foreground"
                      aria-hidden="true"
                    />
                    <span>Single Agent Flow</span>
                  </span>
                  <Badge tone="neutral">1 Role</Badge>
                </div>
                <p className="text-xs leading-relaxed text-muted-foreground">
                  Run one configured CLI or specialist agent against a brief or
                  spec and write deliverables directly into your project folder.
                </p>
              </div>
              <Button
                variant="secondary"
                size="sm"
                onClick={props.onOpenFlows}
                testId="library-open-flows"
                className="self-start"
              >
                <span>Open Flow Editor</span>
                <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
              </Button>
            </div>

            <div
              data-testid="library-pack-software-team"
              className="flex flex-col justify-between gap-4 rounded-xl border border-border bg-muted/60 p-4"
            >
              <div className="space-y-2">
                <div className="flex items-center justify-between gap-2">
                  <span className="inline-flex items-center gap-2 text-sm font-semibold text-foreground">
                    <Users
                      className="h-4 w-4 text-secondary-foreground"
                      aria-hidden="true"
                    />
                    <span>Turn-Based Software Team</span>
                  </span>
                  <Badge tone="info">4 Roles</Badge>
                </div>
                <p className="text-xs leading-relaxed text-muted-foreground">
                  Coordinated Spec, Planning, Implementation, Review, and
                  Integration turns backed by a Kanban board and human review
                  gates.
                </p>
              </div>
              <Button
                variant="secondary"
                size="sm"
                onClick={(): void => {
                  if (props.onOpenNewSession !== undefined) {
                    props.onOpenNewSession();
                  } else {
                    useNavigationStore.getState().setActivePage('home');
                  }
                }}
                testId="library-start-team-session"
                className="self-start"
              >
                <span>Start Team Session</span>
                <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
              </Button>
            </div>

            <div
              data-testid="library-pack-starter-agents"
              className="flex flex-col justify-between gap-4 rounded-xl border border-border bg-muted/60 p-4"
            >
              <div className="space-y-2">
                <div className="flex items-center justify-between gap-2">
                  <span className="inline-flex items-center gap-2 text-sm font-semibold text-foreground">
                    <Bot
                      className="h-4 w-4 text-secondary-foreground"
                      aria-hidden="true"
                    />
                    <span>Starter CLI &amp; Role Agents</span>
                  </span>
                  <Badge tone="success">Zero Credentials</Badge>
                </div>
                <p className="text-xs leading-relaxed text-muted-foreground">
                  Preconfigured host CLI harnesses plus Architect, Backend Dev,
                  Frontend Dev, PM, QA, and Artist templates.
                </p>
              </div>
              <Button
                variant="secondary"
                size="sm"
                onClick={(): void => {
                  useNavigationStore.getState().setActivePage('agents');
                }}
                testId="library-browse-agents"
                className="self-start"
              >
                <span>Browse Agents</span>
                <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
              </Button>
            </div>
          </div>
        </Panel>

        <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
          <Panel title="Reusable Subflows">
            <div className="flex items-center justify-between gap-2">
              <p className="text-xs text-muted-foreground">
                Save and share parameterized turn sequences and verification
                pipelines across local projects.
              </p>
              <Layers
                className="h-4 w-4 shrink-0 text-muted-foreground"
                aria-hidden="true"
              />
            </div>
          </Panel>
          <Panel title="CAS Asset Catalog">
            <div className="flex items-center justify-between gap-2">
              <p className="text-xs text-muted-foreground">
                Browse content-addressed diffs, logs, images, and 3D models
                produced by prior sessions and runs.
              </p>
              <Boxes
                className="h-4 w-4 shrink-0 text-muted-foreground"
                aria-hidden="true"
              />
            </div>
          </Panel>
        </div>
      </div>
    </main>
  );
}

export function WorkspacePages(props: WorkspacePagesProps): ReactElement {
  const {
    activePage,
    spec002Client,
    spec003Client,
    harnessClient,
    onOpenFlows,
    onOpenWatch,
    onSelectWorkspaceProject,
    onRunSingleAgentFlow,
    onBrowseDirectory,
    onCreateDirectory,
    renderSessionWorkspace,
    onOpenNewSessionModal,
  } = props;

  switch (activePage) {
    case 'home':
      return (
        <HomePage
          spec002Client={spec002Client}
          spec003Client={spec003Client}
          harnessClient={harnessClient}
          onOpenWatch={onOpenWatch}
          onSelectWorkspaceProject={onSelectWorkspaceProject}
          onRunSingleAgentFlow={onRunSingleAgentFlow}
          onBrowseDirectory={onBrowseDirectory}
          onCreateDirectory={onCreateDirectory}
          renderSessionWorkspace={renderSessionWorkspace}
          onOpenNewSessionModal={onOpenNewSessionModal}
        />
      );
    case 'dashboard':
      return <DashboardPage onOpenFlows={onOpenFlows} />;
    case 'watch':
      return <WatchPage onOpenFlows={onOpenFlows} />;
    case 'agents':
      return (
        <AgentsPage
          spec002Client={spec002Client}
          harnessClient={harnessClient}
        />
      );
    case 'library':
      return (
        <LibraryPage
          onOpenFlows={onOpenFlows}
          onOpenNewSession={onOpenNewSessionModal}
        />
      );
    default:
      return activePage satisfies never;
  }
}
