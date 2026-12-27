import { useEffect, useMemo, useState } from 'react';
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
  SearchHit,
} from '@prometheon/contracts';
import {
  buildRunPriceLookup,
  createAssetCatalogApiClient,
  createContextFilesApiClient,
  createPlanMeterClient,
  createSearchApiClient,
  createSettingsApiClient,
  computeLast30DaysOverview,
  computeSessionUsage,
  localChatModels,
  selectActiveProjectRecord,
  useAgentRosterStore,
  useCatalogStore,
  useLocalModelsStore,
  useNavigationStore,
  useProjectStore,
  useRunTelemetryStore,
  useSessionStore,
} from '@prometheon/domain';
import { getOfflineBundledAgents } from '../offlineDefinitions';
import { resolveApiBaseUrl } from '../origin';
import { RecentMoneyTile, useRecentUsageTotals } from '../session/RecentMoneyTile';
import { formatBreakReasonText, formatSessionStand } from '../session/sessionFormatters';
import type {
  AppPage,
  AttentionResolutionDecision,
  PlanMeterClient,
  AttentionRow,
  CatalogApiClient,
  EstimateApiClient,
  EventStreamClient,
  FlowApiClient,
  GitDeliveryApiClient,
  HarnessConfigApiClient,
  LibraryApiClient,
  ProjectWorkspaceTab,
  SettingsApiClient,
  Spec002ApiClient,
  Spec003ApiClient,
  StorageApiClient,
  UpdateAgentRequestOptions,
  WorkerApiClient,
} from '@prometheon/domain';
import {
  ActionMenu,
  Badge,
  Button,
  DropdownMenuItem,
  ErrorBoundary,
  NodeStatusBadge,
  PageContainer,
  PageHeader,
  RunStatusBadge,
  SectionHeading,
  StatTile,
  TokenChip,
  formatCurrency,
  formatNumber,
  useI18n,
} from '@prometheon/ui';
import { SearchPage } from '../search/SearchPage';
import type { BadgeTone, Locale, MessageKey } from '@prometheon/ui';
import {
  Activity,
  ArrowRight,
} from 'lucide-react';
import { BuilderPage } from '../builder';
import { HarnessesPage } from '../harness/HarnessesPage';
import { HomeOverviewPage } from '../home';
import { GlossaryPage } from '../help';
import { SessionsInsideCount, insideIndent, isTopSession, useOpenTrees, useSessionsInside, withRowsInside } from '../home/SessionsInside';
import { LibraryPage } from '../library/LibraryPage';
import { SettingsPage } from '../settings/SettingsPage';
import { PlansPage } from '../plans/PlansPage';
import { SessionComparePage } from './SessionComparePage';
import { WatchWallPage } from './WatchWallPage';
import { AgentsTab, ProjectWorkspaceView } from '../workspace';
import type { FlowsStartWith } from '../flows/FlowsOverviewPage';
import { describeSessionRounds } from '../workspace/ProjectSessionsTab';
import { LocalChatModelsProvider } from '@prometheon/nodes';

export interface WorkspacePagesProps {
  readonly activePage: Exclude<AppPage, 'flows'>;
  readonly activeProject: Project | null | undefined;
  readonly savedFlows: readonly FlowSummary[];
  readonly apiClient?: FlowApiClient | undefined;
  readonly spec002Client: Spec002ApiClient;
  readonly spec003Client?: Spec003ApiClient | undefined;
  readonly identityClient?: GitDeliveryApiClient | undefined;
  readonly estimateClient?: EstimateApiClient | undefined;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly workerClient?: WorkerApiClient | undefined;
  readonly storageClient?: StorageApiClient | null | undefined;
  readonly libraryClient?: LibraryApiClient | undefined;
  /** The model catalog, loaded once so removed-model warnings can show on every page. */
  readonly catalogClient?: CatalogApiClient | null | undefined;
  readonly registry: PluginRegistry;
  readonly onOpenFlows: () => void;
  /** Opens Flows with its New flow or Import JSON dialog, as Home's actions ask. */
  readonly onOpenFlowsWith?: ((startWith: FlowsStartWith) => void) | undefined;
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
  /** The Watch wall's second-screen mode, held by the workbench, which hides its sidebar. */
  readonly watchSecondScreen?: boolean | undefined;
  readonly onWatchSecondScreenChange?: ((on: boolean) => void) | undefined;
  /** Goes where a search hit is, as the Cmd-K palette does. */
  readonly onOpenSearchHit?: ((hit: SearchHit) => void) | undefined;
}

/** The Search page, on the daemon of this window. */
function SearchRoute(props: { readonly onOpenHit: (hit: SearchHit) => void }): ReactElement {
  const client = useMemo(() => createSearchApiClient(resolveApiBaseUrl()), []);
  const projects = useProjectStore((state) => state.projects);
  return <SearchPage client={client} projects={projects} onOpenHit={props.onOpenHit} />;
}

function HomePage(props: {
  readonly apiClient?: FlowApiClient | undefined;
  readonly spec002Client: Spec002ApiClient;
  readonly spec003Client?: Spec003ApiClient | undefined;
  readonly identityClient?: GitDeliveryApiClient | undefined;
  readonly estimateClient?: EstimateApiClient | undefined;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly savedFlows: readonly FlowSummary[];
  readonly onSelectFlow: (flowId: FlowId) => void;
  readonly onOpenFlowsWith?: ((startWith: FlowsStartWith) => void) | undefined;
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
    identityClient,
    estimateClient,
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
  const contextFilesClient = useMemo(() => createContextFilesApiClient(resolveApiBaseUrl()), []);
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
    options?: UpdateAgentRequestOptions,
  ): Promise<AgentProfile | null> =>
    useAgentRosterStore.getState().updateAgent(spec002Client, id, req, options);

  const handleDuplicateAgent = (
    agent: AgentProfile,
  ): Promise<AgentProfile | null> =>
    useAgentRosterStore.getState().duplicateAgent(spec002Client, agent);

  const handleDeleteAgent = (id: AgentId): Promise<boolean> =>
    useAgentRosterStore.getState().deleteAgent(spec002Client, id);

  const handleOpenSession = (
    sessionId: SessionId,
    tab?: SessionViewTab,
  ): void => {
    useNavigationStore.getState().openSession(sessionId, tab);
  };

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

    const handleUpdateProject = async (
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
          onRemoveProject={async (): Promise<void> => {
            if (await handleDeleteProject(activeBackendProject.id)) onSelectWorkspaceProject(null);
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
          onUpdateFolders={handleUpdateProject}
          onUpdateProject={handleUpdateProject}
          sessions={sessions}
          onOpenSession={handleOpenSession}
          onOpenNewSessionModal={onOpenNewSessionModal}
          onBrowseDirectory={onBrowseDirectory}
          onCheckDirectory={onCheckDirectory}
          onCreateDirectory={onCreateDirectory}
          apiClient={apiClient}
          spec003Client={spec003Client}
          dashboardClient={spec002Client}
          contextFilesClient={contextFilesClient}
          identityClient={identityClient}
          estimateClient={estimateClient}
          harnessClient={harnessClient}
        />
      </div>
    );
  }

  const handleResolveAttention = (
    item: AttentionRow,
    decision: AttentionResolutionDecision,
  ): Promise<void> =>
    useSessionStore
      .getState()
      .resolveAttentionItem(item, decision, spec003Client);

  return (
    <div
      data-testid="page-home"
      className="flex min-h-0 flex-1 flex-col overflow-hidden text-foreground"
    >
      <HomeOverviewPage
        onOpenCompare={(): void => { useNavigationStore.getState().setActivePage('compare'); }}
        dashboardClient={spec002Client}
        agentsClient={spec002Client}
        activityClient={spec003Client}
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
        identityClient={identityClient}
        definitionUpdatesClient={harnessClient}
        flows={props.savedFlows}
        onOpenFlow={props.onSelectFlow}
        onOpenFlows={props.onOpenFlowsWith}
      />
    </div>
  );
}

function formatCompactTokenCount(tokens: number, locale: Locale): string {
  return formatNumber(tokens, locale, { notation: 'compact', maximumFractionDigits: 1 });
}

function getSessionStatusTone(status: SessionStatus): BadgeTone {
  switch (status) {
    case 'Completed':
      return 'success';
    case 'NeedsYou':
    case 'BlockedNeedsYou':
      return 'warning';
    case 'Failed':
      return 'danger';
    case 'Running':
      return 'info';
    case 'Paused':
    case 'Pausing':
    case 'BetweenRounds':
    case 'Stopped':
    case 'Cancelled':
      return 'neutral';
    case 'StoppedAtLimit':
      return 'warning';
    default:
      return status satisfies never;
  }
}

const SESSION_STATUS_LABELS: Readonly<Record<SessionStatus, MessageKey>> = {
  BetweenRounds: 'workspacePages.sessionStatus.BetweenRounds',
  BlockedNeedsYou: 'workspacePages.sessionStatus.BlockedNeedsYou',
  Cancelled: 'status.cancelled',
  Completed: 'workspacePages.sessionStatus.Completed',
  Failed: 'status.failed',
  NeedsYou: 'workspacePages.sessionStatus.NeedsYou',
  Paused: 'workspacePages.sessionStatus.Paused',
  Pausing: 'workspacePages.sessionStatus.Pausing',
  Running: 'status.running',
  Stopped: 'workspacePages.sessionStatus.Stopped',
  StoppedAtLimit: 'workspacePages.sessionStatus.StoppedAtLimit',
};

/** Header cell recipe for rule-free tables: quiet label, no fill, no caps. */
const TABLE_HEAD_CELL = 'pb-2 pr-4 text-[11px] font-medium text-muted-foreground';

function DashboardActiveRunCard(props: {
  readonly onOpenFlows: () => void;
}): ReactElement | null {
  const activeRunId = useRunTelemetryStore((state) => state.activeRunId);
  const runStatus = useRunTelemetryStore((state) => state.runStatus);
  const totalTokens = useRunTelemetryStore((state) => state.totalTokens);
  const { t } = useI18n();

  if (activeRunId === null) {
    return null;
  }

  return (
    <section
      data-testid="dashboard-active-run"
      aria-label={t('workspacePages.activeRun')}
      className="flex flex-wrap items-center gap-3 rounded-lg border border-border bg-card px-4 py-3 shadow-card"
    >
      <span
        aria-hidden="true"
        className="size-2 shrink-0 animate-pulse rounded-full bg-status-running"
      />
      <span className="text-[13px] font-medium text-foreground">{t('workspacePages.activeRun')}</span>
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
        <span>{t('workspacePages.inspectInFlows')}</span>
        <ArrowRight aria-hidden="true" />
      </Button>
    </section>
  );
}

/** The Watch wall over the daemon's cross-session feed; the reader and stream are kept stable. */
function WatchWallRoute(props: {
  readonly stream: EventStreamClient;
  readonly getWatchActive: NonNullable<Spec003ApiClient['getWatchActive']>;
  readonly spec003Client?: Spec003ApiClient | undefined;
  readonly secondScreen: boolean;
  readonly onSecondScreenChange?: ((on: boolean) => void) | undefined;
}): ReactElement {
  const { getWatchActive, onSecondScreenChange } = props;
  const reader = useMemo(() => ({ getWatchActive }), [getWatchActive]);
  const apiBaseUrl = useMemo(() => resolveApiBaseUrl(), []);
  return (
    <WatchWallPage
      reader={reader}
      stream={props.stream}
      apiBaseUrl={apiBaseUrl}
      loadInvocationDetail={props.spec003Client?.getInvocationDetail}
      secondScreen={props.secondScreen}
      onSecondScreenChange={(on): void => { onSecondScreenChange?.(on); }}
    />
  );
}

/** The compare page over the sessions loaded in the app. */
function ComparePageRoute(props: { readonly spec003Client?: Spec003ApiClient | undefined }): ReactElement {
  const sessions = useSessionStore((state) => state.sessions);
  const apiBaseUrl = useMemo(() => resolveApiBaseUrl().replace(/\/+$/, ''), []);
  const catalogClient = useMemo(() => createAssetCatalogApiClient(apiBaseUrl), [apiBaseUrl]);
  const client = props.spec003Client;
  const { t } = useI18n();
  if (client === undefined) {
    return (
      <div data-testid="page-compare" className="flex flex-col gap-4 p-6">
        <PageHeader title={t('workspacePages.compare')} />
        <p className="text-xs text-muted-foreground">{t('workspacePages.compareNeedsDaemon')}</p>
      </div>
    );
  }
  return (
    <SessionComparePage
      client={client}
      sessions={sessions}
      onOpenSession={(id) => { useNavigationStore.getState().openSession(id); }}
      assetCatalogClient={catalogClient}
      blobUrl={(hash) => `${apiBaseUrl}/api/assets/${encodeURIComponent(hash)}`}
    />
  );
}

function DashboardPage(props: {
  readonly onOpenFlows: () => void;
}): ReactElement {
  const sessions = useSessionStore((state) => state.sessions);
  const harnesses = useAgentRosterStore((state) => state.harnesses);
  const agents = useAgentRosterStore((state) => state.agents);
  const priceOf = useMemo(() => buildRunPriceLookup(harnesses.map((h) => h.descriptor), agents), [harnesses, agents]);
  const overview = computeLast30DaysOverview(sessions, undefined, priceOf);
  const recentTotals = useRecentUsageTotals(sessions.length);
  const totalTokens = overview.totalInputTokens + overview.totalOutputTokens;
  // Top sessions, each followed by its sessions inside when the person shows them.
  const topSessions = sessions.filter(isTopSession);
  const sessionsInside = useSessionsInside(sessions);
  const [openTrees, toggleTree] = useOpenTrees();
  const { locale, t } = useI18n();
  const n = (value: number): string => formatNumber(value, locale);

  return (
    <div
      data-testid="page-dashboard"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto text-foreground"
    >
      <PageContainer>
        <PageHeader
          title={t('workspacePages.dashboard')}
          meta={
            <span className="text-xs text-muted-foreground">{t('workspacePages.last30Days')}</span>
          }
          actions={
            <ActionMenu ariaLabel={t('workspacePages.dashboardMenu')} testId="dashboard-menu">
              <DropdownMenuItem testId="dashboard-open-compare" onSelect={(): void => { useNavigationStore.getState().setActivePage('compare'); }}>
                {t('workspacePages.compare')}
              </DropdownMenuItem>
            </ActionMenu>
          }
        />

        <DashboardActiveRunCard onOpenFlows={props.onOpenFlows} />

        <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-5">
          <StatTile
            label={t('workspacePages.sessionsCompleted')}
            value={`${n(overview.completedSessions)} / ${n(overview.totalSessions)}`}
            hint={t('workspacePages.sessionsHint', { active: n(overview.activeSessions), waiting: n(overview.needsYouCount) })}
          />
          <StatTile
            label={t('workspacePages.turnsCompleted')}
            value={n(overview.turnsCompleted)}
          />
          <StatTile
            label={t('workspacePages.cardsDone')}
            value={`${n(overview.cardsDone)} / ${n(overview.cardsTotal)}`}
          />
          <StatTile
            label={t('workspacePages.col.tokens')}
            value={formatCompactTokenCount(totalTokens, locale)}
            hint={`${t('ui.tokens.in', { count: formatCompactTokenCount(overview.totalInputTokens, locale) })} · ${t('ui.tokens.out', { count: formatCompactTokenCount(overview.totalOutputTokens, locale) })}`}
          />
          <RecentMoneyTile totals={recentTotals} />
        </div>

        <section aria-label={t('workspacePages.usageBySession')} className="space-y-2">
          <SectionHeading
            title={t('workspacePages.usageBySession')}
            count={topSessions.length > 0 ? topSessions.length : undefined}
          />
          {topSessions.length === 0 ? (
            <p className="text-[13px] text-muted-foreground">
              {t('workspacePages.noSessions')}
            </p>
          ) : (
            <div className="overflow-x-auto rounded-lg border border-border bg-card px-4 pt-3 pb-1 shadow-card">
              <table className="w-full border-collapse text-left text-xs">
                <thead>
                  <tr>
                    <th className={TABLE_HEAD_CELL}>{t('workspacePages.col.session')}</th>
                    <th className={TABLE_HEAD_CELL}>{t('workspacePages.col.project')}</th>
                    <th className={TABLE_HEAD_CELL}>{t('workspacePages.col.status')}</th>
                    <th className={`${TABLE_HEAD_CELL} text-right`}>{t('workspacePages.col.turns')}</th>
                    <th className={`${TABLE_HEAD_CELL} text-right`}>{t('workspacePages.col.cards')}</th>
                    <th className={`${TABLE_HEAD_CELL} text-right`}>{t('workspacePages.col.apiEq')}</th>
                    <th className="pb-2">
                      <span className="sr-only">{t('workspacePages.col.actions')}</span>
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {withRowsInside(topSessions, sessionsInside, openTrees).map((session) => {
                    const usage = computeSessionUsage(session, priceOf);
                    const doneTurns = session.turns.filter(
                      (turn) =>
                        turn.status === 'Done' || turn.status === 'Skipped',
                    ).length;
                    const rounds = describeSessionRounds(session);
                    return (
                      <tr key={session.id} data-testid={`dashboard-session-row-${session.id}`} className="border-t border-border">
                        <td className={`max-w-80 py-2 pr-4 font-medium text-foreground ${isTopSession(session) ? '' : insideIndent(session)}`}>
                          <span className="flex min-w-0 items-center gap-2">
                            <span className="truncate">{session.title}</span>
                            <SessionsInsideCount inside={sessionsInside.get(session.id)} open={openTrees.has(session.id)} onToggle={(): void => { toggleTree(session.id); }} testId={`dashboard-session-inside-${session.id}`} />
                          </span>
                        </td>
                        <td className="py-2 pr-4 text-muted-foreground">
                          {session.project_name}
                        </td>
                        <td className="py-2 pr-4">
                          <span className="flex min-w-0 items-center gap-2">
                            <Badge tone={getSessionStatusTone(session.status)}>
                              {t(SESSION_STATUS_LABELS[session.status])}
                            </Badge>
                            {rounds !== null ? (
                              <span
                                data-testid={`dashboard-session-rounds-${session.id}`}
                                title={rounds}
                                className="max-w-72 truncate tabular-nums text-muted-foreground"
                              >
                                {rounds}
                              </span>
                            ) : null}
                          </span>
                        </td>
                        <td className="py-2 pr-4 text-right tabular-nums text-secondary-foreground">
                          {`${n(doneTurns)} / ${n(session.turns.length)}`}
                        </td>
                        <td className="py-2 pr-4 text-right tabular-nums text-secondary-foreground">
                          {`${n(usage.cardsDone)} / ${n(usage.cardsTotal)}`}
                        </td>
                        <td className="py-2 pr-4 text-right tabular-nums text-secondary-foreground">
                          {usage.apiEquivalentUsd === null
                            ? t('workspacePages.noPrice')
                            : formatCurrency(usage.apiEquivalentUsd, locale)}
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
                            <span>{t('workspacePages.openUsage')}</span>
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
    </div>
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
    (s) => isTopSession(s) && (s.status === 'Running' || s.status === 'NeedsYou'),
  );
  const sessionsInside = useSessionsInside(sessions);
  const [openTrees, toggleTree] = useOpenTrees();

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
  const { t } = useI18n();

  return (
    <div
      data-testid="page-watch"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto text-foreground"
    >
      <PageContainer>
        <PageHeader
          title={t('workspacePages.watch')}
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
              <span>{isLive ? t('workspacePages.liveRun') : t('flowGraph.toolbar.idle')}</span>
            </span>
          }
          {...(isLive
            ? {
                actions: (
                  <Button variant="primary" onClick={props.onOpenFlows}>
                    <span>{t('workspacePages.inspectInFlows')}</span>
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
              aria-label={t('workspacePages.activeRun')}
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

            <section aria-label={t('flowGraph.toolbar.nodes')} className="space-y-2">
              <SectionHeading
                title={t('flowGraph.toolbar.nodes')}
                count={nodeSnapshots.length > 0 ? nodeSnapshots.length : undefined}
              />
              {nodeSnapshots.length === 0 ? (
                <p className="text-[13px] text-muted-foreground">
                  {t('workspacePages.waitingFirstNode')}
                </p>
              ) : (
                <div className="overflow-x-auto rounded-lg border border-border bg-card px-4 pt-3 pb-1 shadow-card">
                  <table className="w-full border-collapse text-left text-xs">
                    <thead>
                      <tr>
                        <th className={TABLE_HEAD_CELL}>{t('workspacePages.col.node')}</th>
                        <th className={TABLE_HEAD_CELL}>{t('workspacePages.col.status')}</th>
                        <th className={`${TABLE_HEAD_CELL} text-right`}>{t('workspacePages.col.round')}</th>
                        <th className={TABLE_HEAD_CELL}>{t('workspacePages.col.tokens')}</th>
                        <th className="pb-2 text-[11px] font-medium text-muted-foreground">
                          {t('workspacePages.col.stoppedBecause')}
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
                              ? formatBreakReasonText(snapshot.breakReason)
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
                aria-label={t('workspacePages.liveLogs')}
                className="space-y-2"
              >
                <SectionHeading title={t('workspacePages.liveLogs')} />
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
                {t('workspacePages.noRun')}
              </p>
              <Button variant="secondary" size="sm" onClick={props.onOpenFlows}>
                <span>{t('workspacePages.goToFlows')}</span>
                <ArrowRight aria-hidden="true" />
              </Button>
            </div>

            {liveSessions.length > 0 ? (
              <section aria-label={t('workspacePages.activeSessions')} className="space-y-2">
                <SectionHeading
                  title={t('workspacePages.activeSessions')}
                  count={liveSessions.length}
                />
                <ul className="divide-y divide-border rounded-lg border border-border bg-card shadow-card">
                  {withRowsInside(liveSessions, sessionsInside, openTrees).map((session) => (
                    <li
                      key={session.id}
                      data-testid={`watch-session-row-${session.id}`}
                      className={`flex items-center gap-3 py-3 pr-4 ${insideIndent(session)}${isTopSession(session) ? '' : ' bg-muted/50'}`}
                    >
                      <div className="min-w-0 flex-1">
                        <p className="flex min-w-0 items-center gap-2 text-[13px] font-medium text-foreground">
                          <span className="truncate">{session.title}</span>
                          <SessionsInsideCount inside={sessionsInside.get(session.id)} open={openTrees.has(session.id)} onToggle={(): void => { toggleTree(session.id); }} testId={`watch-session-inside-${session.id}`} />
                        </p>
                        <p className="truncate text-xs text-muted-foreground">
                          {formatSessionStand(session)}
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
                        <span>{t('workspacePages.openGraph')}</span>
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
    </div>
  );
}

function AgentsPage(props: {
  readonly spec002Client: Spec002ApiClient;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly workerClient?: WorkerApiClient | undefined;
  readonly libraryClient?: LibraryApiClient | undefined;
  readonly registry: PluginRegistry;
}): ReactElement {
  const { spec002Client, harnessClient, workerClient, registry } = props;

  const activeHarnessId = useNavigationStore((state) => state.activeHarnessId);
  const agents = useAgentRosterStore((state) => state.agents);
  const harnesses = useAgentRosterStore((state) => state.harnesses);
  const loadingHarnesses = useAgentRosterStore(
    (state) => state.loadingHarnesses,
  );
  const loadingAgents = useAgentRosterStore((state) => state.loadingAgents);
  const errorMessage = useAgentRosterStore((state) => state.errorMessage);
  const fieldErrors = useAgentRosterStore((state) => state.fieldErrors);
  const { t } = useI18n();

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
            : t('workspacePages.starterAgentsFailed');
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
          options?: UpdateAgentRequestOptions,
        ): Promise<AgentProfile | null> =>
          useAgentRosterStore.getState().updateAgent(spec002Client, id, req, options)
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
        spec002Client={spec002Client}
      />
    </div>
  );
}

/** Offers the local server's chat models to every agent form; checks the saved address once when a client is injected. */
export function WorkspacePages(props: WorkspacePagesProps): ReactElement {
  const { workerClient } = props;
  const probe = useLocalModelsStore((s) => s.probe);
  // The page and what is open on it: another session, project or harness lets a crash go.
  const openItem = useNavigationStore((s) => `${s.activeSessionId ?? ''}:${s.activeHarnessId ?? ''}`);
  const openProject = useProjectStore((s) => s.activeProjectId ?? '');
  useEffect((): void => {
    if (workerClient !== undefined && useLocalModelsStore.getState().probe === null) void useLocalModelsStore.getState().check(workerClient);
  }, [workerClient]);
  return (
    <LocalChatModelsProvider models={localChatModels(probe)}>
      {/* Each page in its own boundary: a crash leaves the sidebar and the strips working. */}
      <ErrorBoundary key={props.activePage} resetKey={`${openItem}:${openProject}`} page onHome={(): void => { useNavigationStore.getState().setActivePage('home'); }} testId="page-error-boundary">
        <WorkspacePageSwitch {...props} />
      </ErrorBoundary>
    </LocalChatModelsProvider>
  );
}

function WorkspacePageSwitch(props: WorkspacePagesProps): ReactElement {
  const {
    activePage,
    apiClient,
    spec002Client,
    spec003Client,
    identityClient,
    estimateClient,
    harnessClient,
    workerClient,
    storageClient,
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
    catalogClient,
  } = props;

  useEffect((): void => {
    if (catalogClient !== undefined && catalogClient !== null) useCatalogStore.getState().ensureLoaded(catalogClient);
  }, [catalogClient]);
  const settingsApiClient = useMemo<SettingsApiClient>(() => createSettingsApiClient(resolveApiBaseUrl()), []);
  const planMeterClient = useMemo<PlanMeterClient>(() => createPlanMeterClient(resolveApiBaseUrl()), []);

  switch (activePage) {
    case 'home':
      return (
        <HomePage
          apiClient={apiClient}
          spec002Client={spec002Client}
          spec003Client={spec003Client}
          identityClient={identityClient}
          estimateClient={estimateClient}
          harnessClient={harnessClient}
          savedFlows={props.savedFlows}
          onSelectFlow={props.onSelectFlow}
          onOpenFlowsWith={props.onOpenFlowsWith}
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
    case 'search':
      return <SearchRoute onOpenHit={props.onOpenSearchHit ?? ((): void => {})} />;
    case 'dashboard':
      return <DashboardPage onOpenFlows={onOpenFlows} />;
    case 'watch': {
      const stream = apiClient?.eventStreamClient?.();
      const getWatchActive = spec003Client?.getWatchActive;
      // Without a daemon that serves the wall (tests, an older daemon) the run view stays.
      if (stream === undefined || getWatchActive === undefined) return <WatchPage onOpenFlows={onOpenFlows} />;
      return (
        <WatchWallRoute
          stream={stream}
          getWatchActive={getWatchActive}
          spec003Client={spec003Client}
          secondScreen={props.watchSecondScreen === true}
          onSecondScreenChange={props.onWatchSecondScreenChange}
        />
      );
    }
    case 'agents':
      return (
        <AgentsPage
          spec002Client={spec002Client}
          harnessClient={harnessClient}
          workerClient={workerClient}
          registry={registry}
        />
      );
    case 'library':
      return (
        <LibraryPage
          libraryClient={props.libraryClient}
          activeProjectId={props.activeProject?.id}
          onBrowseDirectory={onBrowseDirectory}
          onCheckDirectory={onCheckDirectory}
          onCreateDirectory={onCreateDirectory}
        />
      );
    case 'builder':
      return (
        <div
          data-testid="page-builder"
          className="flex h-full min-h-0 flex-1 flex-col overflow-hidden bg-canvas text-foreground"
        >
          <BuilderPage
            registry={registry}
            settingsClient={workerClient}
            projectId={props.activeProject?.id}
            savedFlows={props.savedFlows}
            onBrowseDirectory={onBrowseDirectory}
            onCheckDirectory={onCheckDirectory}
            onCreateDirectory={onCreateDirectory}
          />
        </div>
      );
    case 'settings':
      return (
        <SettingsPage
          workerClient={workerClient}
          storageClient={storageClient}
          catalogClient={catalogClient}
          harnessClient={harnessClient}
          onBrowseDirectory={onBrowseDirectory}
          onCheckDirectory={onCheckDirectory}
          onCreateDirectory={onCreateDirectory}
          spec003Client={spec003Client}
          spec002Client={spec002Client}
          settingsApiClient={settingsApiClient}
          registry={registry}
        />
      );
    case 'compare':
      return <ComparePageRoute spec003Client={spec003Client} />;
    case 'glossary':
      return <GlossaryPage />;
    case 'plans':
      return <PlansPage client={workerClient === undefined ? null : planMeterClient} workerClient={workerClient} />;
    default:
      return activePage satisfies never;
  }
}
