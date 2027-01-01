import { Suspense, useContext, useDeferredValue, useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  ChosenBranch,
  AgentId,
  AgentProfile,
  BrowseDirectoryResponse,
  CheckDirectoryResponse,
  CreateAgentProfileRequest,
  CreateProjectRequest,
  FlowGraph,
  FlowId,
  FlowSummary,
  FlowTemplateId,
  HarnessId,
  HarnessOverview,
  PluginRegistry,
  Project,
  ProjectId,
  RunProjectFlowRequest,
  Session,
  SessionId,
  SessionStatus,
  SessionViewTab,
  StartRunResponse,
  UpdateAgentProfileRequest,
  SearchHit,
} from '@prometheon/contracts';
import {
  Spec002ApiError,
  buildRunPriceLookup,
  leaveGoneSession,
  useConnectionStore,
  createAssetCatalogApiClient,
  createDiagnosticsApiClient,
  createPlatformApiClient,
  createPlanMeterClient,
  createSearchApiClient,
  createSettingsApiClient,
  computeSessionUsage,
  useAgentRosterStore,
  useCatalogStore,
  useLocalModelsStore,
  useNavigationStore,
  useProjectStore,
  useRunTelemetryStore,
  useSessionStore,
} from '@prometheon/domain';
import { loadOfflineBundledAgents } from '../offlineDefinitions';
import { resolveApiBaseUrl } from '../origin';
import { useAsideSessionStore } from '../shell/nav/OpenSessionHeading';
import { getSessionStatusTone } from '../session/sessionFormatters';
import type {
  AppPage,
  AttentionResolutionDecision,
  DiagnosticsApiClient,
  PlanMeterClient,
  AttentionRow,
  CatalogApiClient,
  EstimateApiClient,
  EventStreamClient,
  FlowApiClient,
  GitDeliveryApiClient,
  HarnessConfigApiClient,
  LibraryApiClient,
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
  Icon,
  PageHeader,
  RunStatusBadge,
  SectionHeading,
  TokenChip,
  formatCurrency,
  formatNumber,
  part,
  useI18n,
} from '@prometheon/ui';
import type { CreateFolderOptions, MessageKey } from '@prometheon/ui';
import { GlossaryPage } from '../help/GlossaryPage';
import { HomeOverviewPage } from '../home';
import { ActivityCalendarSection } from '../home/ActivityCalendarSection';
import { SessionsInsideCount, insideIndent, isTopSession, useOpenTrees, useSessionsInside, withRowsInside } from '../home/SessionsInside';
import type { FlowsStartWith } from '../flows/FlowRunFacts';
import {
  LazyAgentsTab,
  LazyBuilderPage,
  LazyDashboardPage,
  LazyDiagnosticsPage,
  LazyHarnessesPage,
  LazyLibraryPage,
  LazyPlansPage,
  LazyProjectsPage,
  LazySearchPage,
  LazySessionComparePage,
  LazySettingsPage,
  LazySessionsPage,
} from '../lazyRoutes';
import { describeSessionRounds } from '../session/describeSessionRounds';
import { DashboardClientContext } from '../dashboard/dashboardClientContext';

export interface WorkspacePagesProps {
  readonly activePage: Exclude<AppPage, 'flows'>;
  readonly activeProject: Project | null | undefined;
  readonly savedFlows: readonly FlowSummary[];
  readonly flowTemplates?: readonly FlowGraph[] | undefined;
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
  /** Opens Sessions, where the agents at work show. */
  readonly onOpenSessions: () => void;
  readonly onSelectFlow: (flowId: FlowId) => void;
  readonly onSelectWorkspaceProject: (projectId: ProjectId | null) => void;
  /** Leaves the active project while staying on the dedicated Projects directory. */
  readonly onBackToProjectsDirectory?: (() => void) | undefined;
  /** Opens the shell-level folder explorer to create or open a project. */
  readonly onAddProject?: (() => void) | undefined;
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
    | ((
        parentPath: string,
        name: string,
        options?: CreateFolderOptions,
      ) => Promise<BrowseDirectoryResponse>)
    | undefined;
  readonly renderSessionWorkspace?:
    | ((session: Session) => ReactElement)
    | undefined;
  readonly onOpenNewSessionModal?: (() => void) | undefined;
  /** Monotonic one-shot trigger opening the Agents page directly into the create-agent editor. */
  readonly createAgentRequestSeq?: number | undefined;
  /** Goes where a search hit is, as the Cmd-K palette does. */
  readonly onOpenSearchHit?: ((hit: SearchHit) => void) | undefined;
  /** True when the caller already wraps this switch in a persistent outer `<Suspense>` boundary. */
  readonly hasOuterSuspense?: boolean | undefined;
}

/** The Search page, on the daemon of this window. */
function SearchRoute(props: { readonly onOpenHit: (hit: SearchHit) => void }): ReactElement {
  const client = useMemo(() => createSearchApiClient(resolveApiBaseUrl()), []);
  const projects = useProjectStore((state) => state.projects);
  return <LazySearchPage client={client} projects={projects} onOpenHit={props.onOpenHit} />;
}

/** While a session's folder cannot be opened, its read is tried again this often. */
const FOLDER_RETRY_MS = 30_000;

function HomePage(props: {
  readonly spec002Client: Spec002ApiClient;
  readonly spec003Client?: Spec003ApiClient | undefined;
  readonly identityClient?: GitDeliveryApiClient | undefined;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly savedFlows: readonly FlowSummary[];
  readonly flowTemplates?: readonly FlowGraph[] | undefined;
  readonly onSelectFlow: (flowId: FlowId) => void;
  readonly onOpenFlowsWith?: ((startWith: FlowsStartWith) => void) | undefined;
  readonly onSelectWorkspaceProject: (projectId: ProjectId | null) => void;
  readonly onAddProject?: (() => void) | undefined;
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
    | ((
        parentPath: string,
        name: string,
        options?: CreateFolderOptions,
      ) => Promise<BrowseDirectoryResponse>)
    | undefined;
  readonly renderSessionWorkspace?:
    | ((session: Session) => ReactElement)
    | undefined;
  readonly onOpenNewSessionModal?: (() => void) | undefined;
}): ReactElement {
  const {
    spec002Client,
    spec003Client,
    identityClient,
    harnessClient,
    onSelectWorkspaceProject,
    onAddProject,
    onBrowseDirectory,
    onCheckDirectory,
    onCreateDirectory,
    renderSessionWorkspace,
    onOpenNewSessionModal,
  } = props;

  const projects = useProjectStore((state) => state.projects);
  const platformClient = useMemo(() => createPlatformApiClient(resolveApiBaseUrl()), []);
  const activeBackendProjectId = useProjectStore(
    (state) => state.activeProjectId,
  );
  const loadingProjects = useProjectStore((state) => state.loadingProjects);
  const projectErrorMessage = useProjectStore((state) => state.errorMessage);
  const projectFieldErrors = useProjectStore((state) => state.fieldErrors);

  const { t } = useI18n();
  const agents = useAgentRosterStore((state) => state.agents);
  const sessions = useSessionStore((state) => state.sessions);
  const activeSessionId = useNavigationStore((state) => state.activeSessionId);
  const deferredSessionId = useDeferredValue(activeSessionId);

  const listedSession =
    deferredSessionId !== null
      ? (sessions.find((session) => session.id === deferredSessionId) ?? null)
      : null;
  // An archived session is not in the everyday list: opened from Show archived, it is read on
  // its own instead of the page falling back to Home.
  const [readAside, setReadAside] = useState<Session | null>(null);
  // The last copy the list held of a session shown here: it stays on screen while the list leaves
  // the session out (its folder cannot be opened for a moment), rather than Home.
  const [lastListed, setLastListed] = useState<Session | null>(null);
  if (listedSession !== null && listedSession !== lastListed) setLastListed(listedSession);
  const needsReading = deferredSessionId !== null && listedSession === null;
  const reach = useConnectionStore((state) => state.reach);
  const shownCopy = (copy: Session | null): Session | null => (copy !== null && copy.id === deferredSessionId ? copy : null);
  // The session's project, when a copy of it is known: the daemon then looks in that folder only.
  const projectHint = (shownCopy(readAside) ?? shownCopy(lastListed))?.project_id ?? null;
  // The session whose folder cannot be opened now (its read answers 409).
  const [folderUnavailable, setFolderUnavailable] = useState<string | null>(null);
  useEffect(() => {
    if (!needsReading || deferredSessionId === null || spec003Client === undefined || reach === 'offline') return undefined;
    let live = true;
    let reading = false;
    let retry: ReturnType<typeof setTimeout> | null = null;
    let stopWatchingList: (() => void) | null = null;
    const read = (): void => {
      if (!live || reading) return;
      reading = true;
      spec003Client.getSession(deferredSessionId, projectHint).then(
        (session) => {
          if (!live) return;
          setFolderUnavailable(null);
          setReadAside(session);
        },
        (err: unknown) => {
          if (!live || !(err instanceof Spec002ApiError)) return;
          // Only a session the daemon does not know (deleted, a wrong link: 404) closes, back to
          // where it was opened from. An unreachable daemon keeps the page; it is read again once
          // the daemon answers.
          if (err.status === 404) { leaveGoneSession(deferredSessionId); return; }
          if (err.status !== 409) return;
          // Its folder cannot be opened now: said plainly, read again every 30 s and whenever the list changes.
          setFolderUnavailable(deferredSessionId);
          retry ??= setTimeout(() => { retry = null; read(); }, FOLDER_RETRY_MS);
          stopWatchingList ??= useSessionStore.subscribe((next, prev) => { if (next.sessions !== prev.sessions) read(); });
        },
      ).finally(() => { reading = false; });
    };
    read();
    return (): void => {
      live = false;
      if (retry !== null) clearTimeout(retry);
      stopWatchingList?.();
    };
  }, [needsReading, deferredSessionId, spec003Client, reach, projectHint]);
  const activeSession = listedSession ?? shownCopy(readAside) ?? shownCopy(lastListed);
  const unavailableLine = needsReading && folderUnavailable === deferredSessionId ? (
    <p data-testid="session-folder-unavailable" role="status" className="px-4 py-2 text-mid text-muted-foreground">{t('session.folderUnavailable')}</p>
  ) : null;
  // The top bar names a session read on its own too (an archived one the list does not hold).
  const asideShown = listedSession === null ? activeSession : null;
  useEffect(() => {
    useAsideSessionStore.setState({ session: asideShown });
    return (): void => { useAsideSessionStore.setState({ session: null }); };
  }, [asideShown]);

  if (activeSession !== null && renderSessionWorkspace !== undefined) {
    return (
      <div
        data-testid="page-home"
        className="flex min-h-0 flex-1 flex-col overflow-hidden text-foreground"
      >
        {unavailableLine}
        {renderSessionWorkspace(activeSession)}
      </div>
    );
  }
  // No copy of it to show: the plain line, not a silent Home.
  if (unavailableLine !== null) {
    return <div data-testid="page-home" className="flex min-h-0 flex-1 flex-col text-foreground">{unavailableLine}</div>;
  }

  const handleCreateProject = (
    req: CreateProjectRequest,
  ): Promise<Project | null> =>
    useProjectStore.getState().createProject(spec002Client, req);

  const handleDeleteProject = (projectId: ProjectId, deleteBranches?: readonly ChosenBranch[]): Promise<boolean> =>
    useProjectStore.getState().deleteProject(spec002Client, projectId, deleteBranches);

  const handleClearProjectErrors = (): void => {
    useProjectStore.getState().clearErrors();
  };

  const handleOpenSession = (
    sessionId: SessionId,
    tab?: SessionViewTab,
  ): void => {
    useNavigationStore.getState().openSession(sessionId, tab);
  };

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
        onAddProject={onAddProject}
        onCreateProject={handleCreateProject}
        onDeleteProject={handleDeleteProject}
        onClearProjectErrors={handleClearProjectErrors}
        onBrowseDirectory={onBrowseDirectory}
        onCheckDirectory={onCheckDirectory}
        onCreateDirectory={onCreateDirectory}
        identityClient={identityClient}
        definitionUpdatesClient={harnessClient}
        templates={props.flowTemplates}
        flows={props.savedFlows}
        onOpenFlow={props.onSelectFlow}
        onOpenFlows={props.onOpenFlowsWith}
        platformClient={platformClient}
      />
    </div>
  );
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
const TABLE_HEAD_CELL = 'pb-2 pr-4 text-2xs font-medium text-muted-foreground';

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
      {...part('card')}
      data-testid="dashboard-active-run"
      aria-label={t('workspacePages.activeRun')}
      className="flex flex-wrap items-center gap-3 rounded-lg border border-border bg-card px-4 py-3 shadow-card"
    >
      <span
        aria-hidden="true"
        className="size-2 shrink-0 animate-pulse rounded-full bg-status-running"
      />
      <span className="text-mid font-medium text-foreground">{t('workspacePages.activeRun')}</span>
      <span
        title={activeRunId}
        className="min-w-0 truncate font-mono text-2xs text-muted-foreground"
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
        <Icon name="arrow-right" aria-hidden="true" />
      </Button>
    </section>
  );
}

/**
 * Sessions: every session the app holds, with the agents at work read from the daemon's
 * cross-session feed when it serves one; the reader is kept stable.
 */
function SessionsRoute(props: {
  readonly stream: EventStreamClient | undefined;
  readonly getWatchActive: Spec003ApiClient['getWatchActive'];
  readonly spec003Client?: Spec003ApiClient | undefined;
  readonly onNewSession?: (() => void) | undefined;
  readonly onOpenFlows: () => void;
}): ReactElement {
  const { getWatchActive, stream } = props;
  const sessions = useSessionStore((state) => state.sessions);
  const loading = useSessionStore((state) => state.loading);
  const reader = useMemo(() => (getWatchActive === undefined ? undefined : { getWatchActive }), [getWatchActive]);
  const apiBaseUrl = useMemo(() => resolveApiBaseUrl(), []);
  return (
    <LazySessionsPage
      sessions={sessions}
      loading={loading}
      reader={reader}
      stream={reader === undefined ? undefined : stream}
      apiBaseUrl={apiBaseUrl}
      loadInvocationDetail={props.spec003Client?.getInvocationDetail}
      onOpenSession={(id, tab): void => { useNavigationStore.getState().openSession(id, tab); }}
      onNewSession={props.onNewSession}
      onOpenFlows={props.onOpenFlows}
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
    <LazySessionComparePage
      client={client}
      sessions={sessions}
      onOpenSession={(id) => { useNavigationStore.getState().openSession(id); }}
      assetCatalogClient={catalogClient}
      blobUrl={(hash) => `${apiBaseUrl}/api/assets/${encodeURIComponent(hash)}`}
    />
  );
}

/** The Dashboard: what runs used at four levels, then the sessions with their live states. */
function DashboardRoute(props: { readonly onOpenFlows: () => void }): ReactElement {
  const client = useContext(DashboardClientContext);
  // The activity calendar lives here, with the other numbers, not on Home.
  const activityClient = useSessionStore((state) => state.client);
  const { t } = useI18n();
  return (
    <div data-testid="page-dashboard" className="prometheon-sidebar-scroll min-h-0 flex-1 overflow-y-auto text-foreground">
      <LazyDashboardPage
        client={client}
        onWatch={(): void => { useNavigationStore.getState().setActivePage('sessions'); }}
        actions={(
          <ActionMenu ariaLabel={t('workspacePages.dashboardMenu')} testId="dashboard-menu">
            <DropdownMenuItem testId="dashboard-open-compare" onSelect={(): void => { useNavigationStore.getState().setActivePage('compare'); }}>
              {t('workspacePages.compare')}
            </DropdownMenuItem>
          </ActionMenu>
        )}
      >
        {activityClient?.getActivityCalendar !== undefined ? (
          <ActivityCalendarSection client={activityClient} onOpenSession={(id): void => { useNavigationStore.getState().openSession(id); }} />
        ) : null}
        <DashboardSessions onOpenFlows={props.onOpenFlows} />
      </LazyDashboardPage>
    </div>
  );
}

/** The sessions under the Dashboard's figures: a run going now, then each top session with those inside it. */
function DashboardSessions(props: { readonly onOpenFlows: () => void }): ReactElement {
  const sessions = useSessionStore((state) => state.sessions);
  const harnesses = useAgentRosterStore((state) => state.harnesses);
  const agents = useAgentRosterStore((state) => state.agents);
  const priceOf = useMemo(() => buildRunPriceLookup(harnesses.map((h) => h.descriptor), agents), [harnesses, agents]);
  // Top sessions, each followed by its sessions inside when the person shows them.
  const topSessions = sessions.filter(isTopSession);
  const sessionsInside = useSessionsInside(sessions);
  const [openTrees, toggleTree] = useOpenTrees();
  const { locale, t } = useI18n();
  const n = (value: number): string => formatNumber(value, locale);

  return (
    <div className="space-y-4">
      <DashboardActiveRunCard onOpenFlows={props.onOpenFlows} />
        <section aria-label={t('workspacePages.usageBySession')} className="space-y-2">
          <SectionHeading
            title={t('workspacePages.usageBySession')}
            count={topSessions.length > 0 ? topSessions.length : undefined}
          />
          {topSessions.length === 0 ? (
            <p className="text-mid text-muted-foreground">
              {t('workspacePages.noSessions')}
            </p>
          ) : (
            <div {...part('card')} className="overflow-x-auto rounded-lg border border-border bg-card px-4 pt-3 pb-1 shadow-card">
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
                            <Icon name="arrow-right" aria-hidden="true" />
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
    </div>
  );
}

function AgentsPage(props: {
  readonly spec002Client: Spec002ApiClient;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly workerClient?: WorkerApiClient | undefined;
  readonly libraryClient?: LibraryApiClient | undefined;
  readonly registry: PluginRegistry;
  readonly createAgentRequestSeq?: number | undefined;
}): ReactElement {
  const { spec002Client, harnessClient, workerClient, registry, createAgentRequestSeq } = props;

  const activeHarnessId = useNavigationStore((state) => state.activeHarnessId);
  const deferredHarnessId = useDeferredValue(activeHarnessId);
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

    const starterList = await loadOfflineBundledAgents(harnessClient);
    useAgentRosterStore.setState({
      agents: [...starterList],
      errorMessage: null,
      fieldErrors: {},
    });
  };

  if (deferredHarnessId !== null) {
    return (
      <div
        data-testid="page-agents"
        className="flex min-h-0 flex-1 flex-col overflow-hidden text-foreground"
      >
        <LazyHarnessesPage
          harnessId={deferredHarnessId}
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
      <LazyAgentsTab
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
        createAgentRequestSeq={createAgentRequestSeq}
      />
    </div>
  );
}

/** Offers the local server's chat models to every agent form; checks the saved address once when a client is injected. */
export function WorkspacePages(props: WorkspacePagesProps): ReactElement {
  const { workerClient, hasOuterSuspense = false } = props;
  const deferredPage = useDeferredValue(props.activePage);
  // The page and what is open on it: another session, project or harness lets a crash go.
  const openItem = useNavigationStore((s) => `${s.activeSessionId ?? ''}:${s.activeHarnessId ?? ''}`);
  const openProject = useProjectStore((s) => s.activeProjectId ?? '');
  useEffect((): void => {
    if (workerClient !== undefined && useLocalModelsStore.getState().probe === null) void useLocalModelsStore.getState().check(workerClient);
  }, [workerClient]);
  const content = (
    /* Each page in its own boundary: a crash leaves the sidebar and the strips working. */
    <ErrorBoundary key={deferredPage} resetKey={`${openItem}:${openProject}`} page onHome={(): void => { useNavigationStore.getState().setActivePage('home'); }} testId="page-error-boundary">
      <WorkspacePageSwitch {...props} activePage={deferredPage} />
    </ErrorBoundary>
  );
  return hasOuterSuspense ? content : <Suspense fallback={null}>{content}</Suspense>;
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
    onOpenSessions,
    onSelectWorkspaceProject,
    onAddProject,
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
  const diagnosticsClient = useMemo<DiagnosticsApiClient>(() => createDiagnosticsApiClient(resolveApiBaseUrl()), []);

  switch (activePage) {
    case 'home':
      return (
        <HomePage
          spec002Client={spec002Client}
          spec003Client={spec003Client}
          identityClient={identityClient}
          harnessClient={harnessClient}
          savedFlows={props.savedFlows}
          flowTemplates={props.flowTemplates}
          onSelectFlow={props.onSelectFlow}
          onOpenFlowsWith={props.onOpenFlowsWith}
          onSelectWorkspaceProject={onSelectWorkspaceProject}
          onAddProject={onAddProject}
          onBrowseDirectory={onBrowseDirectory}
          onCheckDirectory={onCheckDirectory}
          onCreateDirectory={onCreateDirectory}
          renderSessionWorkspace={renderSessionWorkspace}
          onOpenNewSessionModal={onOpenNewSessionModal}
        />
      );
    case 'projects':
      return (
        <LazyProjectsPage
          spec002Client={spec002Client}
          apiClient={apiClient}
          spec003Client={spec003Client}
          identityClient={identityClient}
          estimateClient={estimateClient}
          harnessClient={harnessClient}
          flows={props.flowTemplates}
          onOpenSessions={onOpenSessions}
          onSelectProject={onSelectWorkspaceProject}
          onBackToDirectory={
            props.onBackToProjectsDirectory ??
            ((): void => {
              void useProjectStore.getState().selectProject(spec002Client, null);
              useNavigationStore.getState().setActivePage('projects');
            })
          }
          onAddProject={onAddProject}
          onRunSingleAgentFlow={onRunSingleAgentFlow}
          onBrowseDirectory={onBrowseDirectory}
          onCheckDirectory={onCheckDirectory}
          onCreateDirectory={onCreateDirectory}
          onOpenNewSessionModal={onOpenNewSessionModal}
        />
      );
    case 'search':
      return <SearchRoute onOpenHit={props.onOpenSearchHit ?? ((): void => {})} />;
    case 'dashboard':
      return <DashboardRoute onOpenFlows={onOpenFlows} />;
    case 'sessions':
      // Without a daemon that serves the agents at work (tests, an older daemon) it lists the sessions only.
      return (
        <SessionsRoute
          stream={apiClient?.eventStreamClient?.()}
          getWatchActive={spec003Client?.getWatchActive}
          spec003Client={spec003Client}
          onNewSession={onOpenNewSessionModal}
          onOpenFlows={onOpenFlows}
        />
      );
    case 'agents':
      return (
        <AgentsPage
          spec002Client={spec002Client}
          harnessClient={harnessClient}
          workerClient={workerClient}
          registry={registry}
          createAgentRequestSeq={props.createAgentRequestSeq}
        />
      );
    case 'library':
      return (
        <LazyLibraryPage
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
          <LazyBuilderPage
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
        <LazySettingsPage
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
      return <LazyPlansPage client={workerClient === undefined && apiClient === undefined ? null : planMeterClient} workerClient={workerClient} />;
    case 'diagnostics':
      return <LazyDiagnosticsPage client={workerClient === undefined ? null : diagnosticsClient} />;
    default:
      return activePage satisfies never;
  }
}
