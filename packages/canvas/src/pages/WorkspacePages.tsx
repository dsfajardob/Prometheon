import { useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentId,
  AgentProfile,
  BrowseDirectoryResponse,
  CheckDirectoryResponse,
  CopySpecToProjectResponse,
  CreateAgentProfileRequest,
  CreateProjectRequest,
  CreateProjectSpecRequest,
  FlowId,
  FlowSummary,
  FlowTemplateId,
  HarnessId,
  HarnessOverview,
  PluginRegistry,
  Project,
  ProjectFlowView,
  ProjectId,
  ProjectSpecDetail,
  RunId,
  RunProjectFlowRequest,
  Session,
  SessionId,
  SessionStatus,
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
  describeSessionStand,
  formatBreakReason,
  selectActiveProjectRecord,
  useAgentRosterStore,
  useNavigationStore,
  useProjectStore,
  useRunTelemetryStore,
  useSessionStore,
} from '@prometheon/domain';
import { getOfflineBundledAgents } from '../offlineDefinitions';
import type {
  AppPage,
  AttentionResolutionDecision,
  FlowApiClient,
  HarnessConfigApiClient,
  ProjectEntry,
  ProjectWorkspaceTab,
  Spec002ApiClient,
  Spec003ApiClient,
  WorkerApiClient,
} from '@prometheon/domain';
import {
  Badge,
  Button,
  NodeStatusBadge,
  PageContainer,
  PageHeader,
  RunStatusBadge,
  SectionHeading,
  StatTile,
  TokenChip,
} from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';
import {
  Activity,
  ArrowRight,
  Bot,
  Boxes,
  Layers,
  Users,
  Workflow,
} from 'lucide-react';
import { HarnessesPage } from '../harness/HarnessesPage';
import { HomeOverviewPage } from '../home';
import { AgentsTab, ProjectWorkspaceView } from '../workspace';

export interface WorkspacePagesProps {
  readonly activePage: Exclude<AppPage, 'flows'>;
  readonly activeProject: ProjectEntry | undefined;
  readonly savedFlows: readonly FlowSummary[];
  readonly apiClient?: FlowApiClient | undefined;
  readonly spec002Client: Spec002ApiClient;
  readonly spec003Client?: Spec003ApiClient | undefined;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly workerClient?: WorkerApiClient | undefined;
  readonly registry: PluginRegistry;
  readonly onOpenFlows: () => void;
  readonly onOpenWatch: () => void;
  readonly onSelectFlow: (flowId: FlowId) => void;
  readonly onSelectWorkspaceProject: (projectId: ProjectId | null) => void;
  readonly onRunSingleAgentFlow: (
    projectId: ProjectId,
    req: RunProjectFlowRequest,
    flowId: FlowTemplateId,
  ) => Promise<StartRunResponse>;
  readonly onBrowseDirectory?:
    | ((
        path?: string,
        includeHidden?: boolean,
      ) => Promise<BrowseDirectoryResponse>)
    | undefined;
  readonly onCheckDirectory?:
    | ((path: string) => Promise<CheckDirectoryResponse>)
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
  readonly apiClient?: FlowApiClient | undefined;
  readonly spec002Client: Spec002ApiClient;
  readonly spec003Client?: Spec003ApiClient | undefined;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly onOpenWatch: () => void;
  readonly onSelectWorkspaceProject: (projectId: ProjectId | null) => void;
  readonly onRunSingleAgentFlow: (
    projectId: ProjectId,
    req: RunProjectFlowRequest,
    flowId: FlowTemplateId,
  ) => Promise<StartRunResponse>;
  readonly onBrowseDirectory?:
    | ((
        path?: string,
        includeHidden?: boolean,
      ) => Promise<BrowseDirectoryResponse>)
    | undefined;
  readonly onCheckDirectory?:
    | ((path: string) => Promise<CheckDirectoryResponse>)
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
    apiClient,
    spec002Client,
    spec003Client,
    harnessClient,
    onOpenWatch,
    onSelectWorkspaceProject,
    onRunSingleAgentFlow,
    onBrowseDirectory,
    onCheckDirectory,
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
  const harnesses = useAgentRosterStore((state) => state.harnesses);
  const loadingHarnesses = useAgentRosterStore(
    (state) => state.loadingHarnesses,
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
        className="flex min-h-0 flex-1 flex-col overflow-hidden text-foreground"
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

  const handleRefreshHarnesses = (): Promise<readonly HarnessOverview[] | undefined> =>
    harnessClient !== undefined
      ? useAgentRosterStore.getState().loadHarnesses(harnessClient, true)
      : Promise.resolve(undefined);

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
      req: RunProjectFlowRequest,
      flowId: FlowTemplateId,
    ): Promise<StartRunResponse> =>
      onRunSingleAgentFlow(projectId, req, flowId);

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
        className="flex min-h-0 flex-1 flex-col overflow-hidden text-foreground"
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
          harnesses={harnesses}
          specs={specs}
          activeSpecDetail={activeSpecDetail}
          includeArchivedSpecs={includeArchivedSpecs}
          loadingWorkspace={loadingWorkspace}
          loadingHarnesses={loadingHarnesses}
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
          onRefreshHarnesses={handleRefreshHarnesses}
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
          onCheckDirectory={onCheckDirectory}
          onCreateDirectory={onCreateDirectory}
          apiClient={apiClient}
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
      className="flex min-h-0 flex-1 flex-col overflow-hidden text-foreground"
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
        onCheckDirectory={onCheckDirectory}
        onCreateDirectory={onCreateDirectory}
      />
    </div>
  );
}

function formatCompactTokenCount(tokens: number): string {
  if (tokens >= 1_000_000) {
    return `${(tokens / 1_000_000).toFixed(1)}M`;
  }
  if (tokens >= 1_000) {
    return `${(tokens / 1_000).toFixed(1)}k`;
  }
  return String(tokens);
}

function getSessionStatusTone(status: SessionStatus): BadgeTone {
  switch (status) {
    case 'Completed':
      return 'success';
    case 'NeedsYou':
      return 'warning';
    case 'Failed':
      return 'danger';
    case 'Running':
      return 'info';
    case 'Paused':
      return 'neutral';
    default:
      return status satisfies never;
  }
}

function getSessionStatusLabel(status: SessionStatus): string {
  switch (status) {
    case 'NeedsYou':
      return 'Needs you';
    case 'Completed':
    case 'Failed':
    case 'Running':
    case 'Paused':
      return status;
    default:
      return status satisfies never;
  }
}

/** Header cell recipe for rule-free tables: quiet label, no fill, no caps. */
const TABLE_HEAD_CELL = 'pb-2 pr-4 text-[11px] font-medium text-muted-foreground';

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
    <section
      data-testid="dashboard-active-run"
      aria-label="Active run"
      className="flex flex-wrap items-center gap-3 rounded-lg border border-border bg-card px-4 py-3 shadow-card"
    >
      <span
        aria-hidden="true"
        className="size-2 shrink-0 animate-pulse rounded-full bg-status-running"
      />
      <span className="text-[13px] font-medium text-foreground">Active run</span>
      <span
        title={activeRunId}
        className="min-w-0 truncate font-mono text-[11px] text-muted-foreground"
      >
        {activeRunId}
      </span>
      {runStatus !== null ? <RunStatusBadge status={runStatus} /> : null}
      <TokenChip
        inputTokens={totalTokens.input_tokens}
        outputTokens={totalTokens.output_tokens}
      />
      <Button
        variant="primary"
        size="sm"
        onClick={props.onOpenFlows}
        className="ml-auto"
      >
        <span>Inspect in Flows</span>
        <ArrowRight aria-hidden="true" />
      </Button>
    </section>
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
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto text-foreground"
    >
      <PageContainer>
        <PageHeader
          title="Dashboard"
          meta={
            <span className="text-xs text-muted-foreground">Last 30 days</span>
          }
        />

        <DashboardActiveRunCard onOpenFlows={props.onOpenFlows} />

        <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-5">
          <StatTile
            label="Sessions completed"
            value={`${String(overview.completedSessions)} / ${String(overview.totalSessions)}`}
            hint={`${String(overview.activeSessions)} active · ${String(overview.needsYouCount)} waiting`}
          />
          <StatTile
            label="Turns completed"
            value={String(overview.turnsCompleted)}
          />
          <StatTile
            label="Cards done"
            value={`${String(overview.cardsDone)} / ${String(overview.cardsTotal)}`}
          />
          <StatTile
            label="Tokens"
            value={formatCompactTokenCount(totalTokens)}
            hint={`${formatCompactTokenCount(overview.totalInputTokens)} in · ${formatCompactTokenCount(overview.totalOutputTokens)} out`}
          />
          <StatTile
            label="Cost"
            value={`$${overview.billedUsd.toFixed(2)}`}
            hint={`$${overview.apiEquivalentUsd.toFixed(2)} API-equivalent`}
          />
        </div>

        <section aria-label="Usage by session" className="space-y-2">
          <SectionHeading
            title="Usage by session"
            count={sessions.length > 0 ? sessions.length : undefined}
          />
          {sessions.length === 0 ? (
            <p className="text-[13px] text-muted-foreground">
              No sessions yet. Usage per turn and agent shows up here once a
              session runs.
            </p>
          ) : (
            <div className="overflow-x-auto rounded-lg border border-border bg-card px-4 pt-3 pb-1 shadow-card">
              <table className="w-full border-collapse text-left text-xs">
                <thead>
                  <tr>
                    <th className={TABLE_HEAD_CELL}>Session</th>
                    <th className={TABLE_HEAD_CELL}>Project</th>
                    <th className={TABLE_HEAD_CELL}>Status</th>
                    <th className={`${TABLE_HEAD_CELL} text-right`}>Turns</th>
                    <th className={`${TABLE_HEAD_CELL} text-right`}>Cards</th>
                    <th className={`${TABLE_HEAD_CELL} text-right`}>API-eq</th>
                    <th className="pb-2">
                      <span className="sr-only">Actions</span>
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {sessions.map((session) => {
                    const usage = computeSessionUsage(session);
                    const doneTurns = session.turns.filter(
                      (turn) =>
                        turn.status === 'Done' || turn.status === 'Skipped',
                    ).length;
                    return (
                      <tr key={session.id} className="border-t border-border">
                        <td className="max-w-80 truncate py-2 pr-4 font-medium text-foreground">
                          {session.title}
                        </td>
                        <td className="py-2 pr-4 text-muted-foreground">
                          {session.project_name}
                        </td>
                        <td className="py-2 pr-4">
                          <Badge tone={getSessionStatusTone(session.status)}>
                            {getSessionStatusLabel(session.status)}
                          </Badge>
                        </td>
                        <td className="py-2 pr-4 text-right tabular-nums text-secondary-foreground">
                          {`${String(doneTurns)} / ${String(session.turns.length)}`}
                        </td>
                        <td className="py-2 pr-4 text-right tabular-nums text-secondary-foreground">
                          {`${String(usage.cardsDone)} / ${String(usage.cardsTotal)}`}
                        </td>
                        <td className="py-2 pr-4 text-right tabular-nums text-secondary-foreground">
                          {`$${usage.apiEquivalentUsd.toFixed(2)}`}
                        </td>
                        <td className="py-1.5 text-right">
                          <Button
                            variant="ghost"
                            size="sm"
                            onClick={(): void => {
                              useNavigationStore
                                .getState()
                                .openSession(session.id, 'usage');
                            }}
                          >
                            <span>Open usage</span>
                            <ArrowRight aria-hidden="true" />
                          </Button>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
        </section>
      </PageContainer>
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
  const isLive = activeRunId !== null;

  return (
    <main
      data-testid="page-watch"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto text-foreground"
    >
      <PageContainer>
        <PageHeader
          title="Watch"
          meta={
            <span className="inline-flex items-center gap-1.5 text-xs text-muted-foreground">
              <span
                aria-hidden="true"
                className={
                  isLive
                    ? 'size-2 animate-pulse rounded-full bg-status-running'
                    : 'size-2 rounded-full bg-status-idle'
                }
              />
              <span>{isLive ? 'Live run' : 'Idle'}</span>
            </span>
          }
          {...(isLive
            ? {
                actions: (
                  <Button variant="primary" onClick={props.onOpenFlows}>
                    <span>Inspect in Flows</span>
                    <ArrowRight aria-hidden="true" />
                  </Button>
                ),
              }
            : {})}
        />

        {activeRunId !== null ? (
          <>
            <section
              data-testid="watch-active-run"
              aria-label="Active run"
              className="flex flex-wrap items-center gap-3 rounded-lg border border-border bg-card px-4 py-3 shadow-card"
            >
              <Activity
                className="size-4 shrink-0 text-status-running"
                aria-hidden="true"
              />
              <span
                title={activeRunId}
                className="min-w-0 truncate font-mono text-xs text-foreground"
              >
                {activeRunId}
              </span>
              {runStatus !== null ? <RunStatusBadge status={runStatus} /> : null}
              <span className="font-mono text-[11px] text-muted-foreground">
                {`WS: ${wsState}`}
              </span>
              <TokenChip
                inputTokens={totalTokens.input_tokens}
                outputTokens={totalTokens.output_tokens}
              />
            </section>

            <section aria-label="Nodes" className="space-y-2">
              <SectionHeading
                title="Nodes"
                count={nodeSnapshots.length > 0 ? nodeSnapshots.length : undefined}
              />
              {nodeSnapshots.length === 0 ? (
                <p className="text-[13px] text-muted-foreground">
                  Waiting for the first node to start…
                </p>
              ) : (
                <div className="overflow-x-auto rounded-lg border border-border bg-card px-4 pt-3 pb-1 shadow-card">
                  <table className="w-full border-collapse text-left text-xs">
                    <thead>
                      <tr>
                        <th className={TABLE_HEAD_CELL}>Node</th>
                        <th className={TABLE_HEAD_CELL}>Status</th>
                        <th className={`${TABLE_HEAD_CELL} text-right`}>Round</th>
                        <th className={TABLE_HEAD_CELL}>Tokens</th>
                        <th className="pb-2 text-[11px] font-medium text-muted-foreground">
                          Stopped because
                        </th>
                      </tr>
                    </thead>
                    <tbody>
                      {nodeSnapshots.map((snapshot) => (
                        <tr key={snapshot.nodeId} className="border-t border-border">
                          <td className="py-2 pr-4 font-mono text-[11px] text-foreground">
                            {snapshot.nodeId}
                          </td>
                          <td className="py-2 pr-4">
                            <NodeStatusBadge status={snapshot.status} />
                          </td>
                          <td className="py-2 pr-4 text-right tabular-nums text-secondary-foreground">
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
            </section>

            {logEntries.length > 0 ? (
              <section
                data-testid="watch-live-logs"
                aria-label="Live logs"
                className="space-y-2"
              >
                <SectionHeading title="Live logs" />
                <div className="max-h-72 space-y-1 overflow-y-auto rounded-lg bg-muted p-3 font-mono text-[11px] leading-relaxed text-foreground">
                  {logEntries.map((entry) => (
                    <div key={entry.key} className="flex items-start gap-2">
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
              </section>
            ) : null}
          </>
        ) : (
          <div data-testid="watch-idle-placeholder" className="space-y-6">
            <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
              <p className="text-[13px] text-muted-foreground">
                No flow run is streaming. Start one from a project or the Flows
                editor.
              </p>
              <Button variant="secondary" size="sm" onClick={props.onOpenFlows}>
                <span>Go to Flows</span>
                <ArrowRight aria-hidden="true" />
              </Button>
            </div>

            {liveSessions.length > 0 ? (
              <section aria-label="Active sessions" className="space-y-2">
                <SectionHeading
                  title="Active sessions"
                  count={liveSessions.length}
                />
                <ul className="divide-y divide-border rounded-lg border border-border bg-card shadow-card">
                  {liveSessions.map((session) => (
                    <li
                      key={session.id}
                      className="flex items-center gap-3 px-4 py-3"
                    >
                      <div className="min-w-0 flex-1">
                        <p className="truncate text-[13px] font-medium text-foreground">
                          {session.title}
                        </p>
                        <p className="truncate text-xs text-muted-foreground">
                          {describeSessionStand(session)}
                        </p>
                      </div>
                      <Button
                        variant="ghost"
                        size="sm"
                        onClick={(): void => {
                          useNavigationStore
                            .getState()
                            .openSession(session.id, 'graph');
                        }}
                      >
                        <span>Open graph</span>
                        <ArrowRight aria-hidden="true" />
                      </Button>
                    </li>
                  ))}
                </ul>
              </section>
            ) : null}
          </div>
        )}
      </PageContainer>
    </main>
  );
}

function AgentsPage(props: {
  readonly spec002Client: Spec002ApiClient;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly workerClient?: WorkerApiClient | undefined;
  readonly onBrowseDirectory?: WorkspacePagesProps['onBrowseDirectory'];
  readonly onCheckDirectory?: WorkspacePagesProps['onCheckDirectory'];
  readonly onCreateDirectory?: WorkspacePagesProps['onCreateDirectory'];
  readonly registry: PluginRegistry;
}): ReactElement {
  const { spec002Client, harnessClient, workerClient, onBrowseDirectory, onCheckDirectory, onCreateDirectory, registry } = props;

  const activeHarnessId = useNavigationStore((state) => state.activeHarnessId);
  const agents = useAgentRosterStore((state) => state.agents);
  const harnesses = useAgentRosterStore((state) => state.harnesses);
  const loadingHarnesses = useAgentRosterStore(
    (state) => state.loadingHarnesses,
  );
  const loadingAgents = useAgentRosterStore((state) => state.loadingAgents);
  const errorMessage = useAgentRosterStore((state) => state.errorMessage);
  const fieldErrors = useAgentRosterStore((state) => state.fieldErrors);

  const handleLoadStarterAgents = async (): Promise<void> => {
    if (harnessClient !== undefined) {
      try {
        const seeded = await harnessClient.seedDefaultAgents();
        useAgentRosterStore.setState({
          agents: seeded,
          errorMessage: null,
          fieldErrors: {},
        });
      } catch (err: unknown) {
        const message =
          err instanceof Error && err.message.trim().length > 0
            ? err.message
            : 'Failed to load starter agents.';
        useAgentRosterStore.setState({
          errorMessage: message,
          fieldErrors: {},
        });
      }
      return;
    }

    const starterList = getOfflineBundledAgents(harnessClient);
    useAgentRosterStore.setState({
      agents: [...starterList],
      errorMessage: null,
      fieldErrors: {},
    });
  };

  if (activeHarnessId !== null) {
    return (
      <div
        data-testid="page-agents"
        className="flex min-h-0 flex-1 flex-col overflow-hidden text-foreground"
      >
        <HarnessesPage
          harnessId={activeHarnessId}
          harnesses={harnesses.length > 0 ? harnesses : undefined}
          harnessClient={harnessClient}
          registry={registry}
          onBack={(): void => {
            useNavigationStore.getState().closeHarness();
          }}
        />
      </div>
    );
  }

  return (
    <div
      data-testid="page-agents"
      className="flex min-h-0 flex-1 flex-col overflow-hidden text-foreground"
    >
      <AgentsTab
        projectId={null}
        agents={agents}
        harnesses={
          harnesses.length > 0 || loadingHarnesses ? harnesses : undefined
        }
        loadingHarnesses={loadingHarnesses}
        loadingAgents={loadingAgents}
        errorMessage={errorMessage}
        fieldErrors={fieldErrors}
        onLoadStarterAgents={handleLoadStarterAgents}
        onRefreshHarnesses={(): Promise<readonly HarnessOverview[] | undefined> =>
          harnessClient !== undefined
            ? useAgentRosterStore.getState().loadHarnesses(harnessClient, true)
            : Promise.resolve(undefined)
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
        onOpenHarness={(harnessId: HarnessId): void => {
          useNavigationStore.getState().openHarness(harnessId);
        }}
        harnessClient={harnessClient}
        workerClient={workerClient}
        onBrowseDirectory={onBrowseDirectory}
        onCheckDirectory={onCheckDirectory}
        onCreateDirectory={onCreateDirectory}
      />
    </div>
  );
}

/** Starter-pack card: one outline, icon + title, quiet tag, blurb, one action. */
const LIBRARY_PACK_CARD =
  'flex flex-col gap-3 rounded-lg border border-border bg-card p-4 shadow-card';

function LibraryPage(props: {
  readonly harnessClient: HarnessConfigApiClient | undefined;
  readonly onOpenFlows: () => void;
  readonly onOpenNewSession?: (() => void) | undefined;
}): ReactElement {
  const rosterAgents = useAgentRosterStore((state) => state.agents);
  const agentDefinitions =
    props.harnessClient !== undefined
      ? rosterAgents
      : getOfflineBundledAgents(props.harnessClient);
  const cliDefinitionCount = agentDefinitions.filter(
    (agent) => agent.ui_meta?.category === 'Cli',
  ).length;
  const roleDefinitionCount = agentDefinitions.length - cliDefinitionCount;

  return (
    <main
      data-testid="page-library"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto text-foreground"
    >
      <PageContainer>
        <PageHeader
          title="Library"
          description="Ready-made flows and agents to start from."
        />

        <section aria-label="Starter packs" className="space-y-2">
          <SectionHeading title="Starter packs" />
          <div className="grid grid-cols-1 gap-3 md:grid-cols-3">
            <article
              data-testid="library-pack-single-agent"
              className={LIBRARY_PACK_CARD}
            >
              <div className="flex items-center gap-2">
                <Workflow
                  className="size-4 shrink-0 text-muted-foreground"
                  aria-hidden="true"
                />
                <h3 className="min-w-0 flex-1 truncate text-sm font-semibold text-card-foreground">
                  Single Agent Flow
                </h3>
                <span className="shrink-0 text-[11px] tabular-nums text-muted-foreground">
                  1 role
                </span>
              </div>
              <p className="flex-1 text-xs leading-relaxed text-muted-foreground">
                Run one CLI or specialist agent against a brief or spec and
                write the results straight into your project folder.
              </p>
              <Button
                variant="secondary"
                size="sm"
                onClick={props.onOpenFlows}
                testId="library-open-flows"
                className="self-start"
              >
                <span>Open in Flows</span>
                <ArrowRight aria-hidden="true" />
              </Button>
            </article>

            <article
              data-testid="library-pack-software-team"
              className={LIBRARY_PACK_CARD}
            >
              <div className="flex items-center gap-2">
                <Users
                  className="size-4 shrink-0 text-muted-foreground"
                  aria-hidden="true"
                />
                <h3 className="min-w-0 flex-1 truncate text-sm font-semibold text-card-foreground">
                  Turn-based software team
                </h3>
                <span className="shrink-0 text-[11px] tabular-nums text-muted-foreground">
                  4 roles
                </span>
              </div>
              <p className="flex-1 text-xs leading-relaxed text-muted-foreground">
                Spec, plan, implement, review and integrate in turns, backed by
                a board and human review gates.
              </p>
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
                <span>Start a team session</span>
                <ArrowRight aria-hidden="true" />
              </Button>
            </article>

            <article
              data-testid="library-pack-starter-agents"
              className={LIBRARY_PACK_CARD}
            >
              <div className="flex items-center gap-2">
                <Bot
                  className="size-4 shrink-0 text-muted-foreground"
                  aria-hidden="true"
                />
                <h3 className="min-w-0 flex-1 truncate text-sm font-semibold text-card-foreground">
                  Starter agents
                </h3>
                <span className="shrink-0 text-[11px] text-muted-foreground">
                  No API keys
                </span>
              </div>
              <p className="flex-1 text-xs leading-relaxed text-muted-foreground">
                {`${String(cliDefinitionCount)} CLI harness and ${String(roleDefinitionCount)} role agent definitions ready to use in your flows.`}
              </p>
              <Button
                variant="secondary"
                size="sm"
                onClick={(): void => {
                  useNavigationStore.getState().setActivePage('agents');
                }}
                testId="library-browse-agents"
                className="self-start"
              >
                <span>Browse agents</span>
                <ArrowRight aria-hidden="true" />
              </Button>
            </article>
          </div>
        </section>

        <section aria-label="Coming soon" className="space-y-2">
          <SectionHeading title="Coming soon" />
          <ul className="space-y-3">
            <li className="flex items-start gap-3">
              <Layers
                className="mt-0.5 size-4 shrink-0 text-muted-foreground"
                aria-hidden="true"
              />
              <div className="min-w-0">
                <p className="text-[13px] font-medium text-foreground">
                  Reusable subflows
                </p>
                <p className="text-xs text-muted-foreground">
                  Save and share parameterized turn sequences and verification
                  pipelines across your projects.
                </p>
              </div>
            </li>
            <li className="flex items-start gap-3">
              <Boxes
                className="mt-0.5 size-4 shrink-0 text-muted-foreground"
                aria-hidden="true"
              />
              <div className="min-w-0">
                <p className="text-[13px] font-medium text-foreground">
                  Asset catalog
                </p>
                <p className="text-xs text-muted-foreground">
                  Browse the diffs, logs, images and 3D models produced by
                  earlier sessions and runs.
                </p>
              </div>
            </li>
          </ul>
        </section>
      </PageContainer>
    </main>
  );
}

export function WorkspacePages(props: WorkspacePagesProps): ReactElement {
  const {
    activePage,
    apiClient,
    spec002Client,
    spec003Client,
    harnessClient,
    workerClient,
    registry,
    onOpenFlows,
    onOpenWatch,
    onSelectWorkspaceProject,
    onRunSingleAgentFlow,
    onBrowseDirectory,
    onCheckDirectory,
    onCreateDirectory,
    renderSessionWorkspace,
    onOpenNewSessionModal,
  } = props;

  switch (activePage) {
    case 'home':
      return (
        <HomePage
          apiClient={apiClient}
          spec002Client={spec002Client}
          spec003Client={spec003Client}
          harnessClient={harnessClient}
          onOpenWatch={onOpenWatch}
          onSelectWorkspaceProject={onSelectWorkspaceProject}
          onRunSingleAgentFlow={onRunSingleAgentFlow}
          onBrowseDirectory={onBrowseDirectory}
          onCheckDirectory={onCheckDirectory}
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
          workerClient={workerClient}
          onBrowseDirectory={onBrowseDirectory}
          onCheckDirectory={onCheckDirectory}
          onCreateDirectory={onCreateDirectory}
          registry={registry}
        />
      );
    case 'library':
      return (
        <LibraryPage
          harnessClient={harnessClient}
          onOpenFlows={onOpenFlows}
          onOpenNewSession={onOpenNewSessionModal}
        />
      );
    default:
      return activePage satisfies never;
  }
}
