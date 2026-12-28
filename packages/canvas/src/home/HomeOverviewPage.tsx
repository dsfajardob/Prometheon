import { useEffect, useMemo, useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import type {
  AgentProfile,
  BrowseDirectoryResponse,
  CheckDirectoryResponse,
  CreateProjectRequest,
  FlowGraph,
  FlowId,
  FlowSummary,
  PictureRequest,
  Project,
  ProjectId,
  Session,
  SessionId,
  SessionStatus,
  SessionTurn,
  SessionViewTab,
  TurnStatus,
  HomeStripResponse,
} from '@prometheon/contracts';
import {
  buildRunPriceLookup,
  computeContinueSessions,
  computeLast30DaysOverview,
  computeRunningNowStrips,
  createBuilderApiClient,
  createPictureRequestApiClient,
  differingFolders,
  instantiateTemplateWithFallback,
  listBuiltInFlowGraphTemplates,
  sortFlowTemplates,
  useAgentRosterStore,
  useAttentionStore,
  useBuilderStore,
  useFlowGraphStore,
  useNavigationStore,
  usePictureRequestStore,
  useSessionStore,
} from '@prometheon/domain';
import type {
  AttentionResolutionDecision,
  AttentionRow,
  BuilderApiClient,
  GitDeliveryApiClient,
  HarnessConfigApiClient,
  InstantiateTemplateResponse,
  PictureRequestApiClient,
  PlatformApiClient,
  Spec002ApiClient,
} from '@prometheon/domain';
import {
  ActionMenu,
  Button,
  DropdownMenuItem,
  ErrorBanner,
  FieldErrorText,
  FolderPickerModal,
  PageContainer,
  PageHeader,
  SectionHeading,
  VirtualList,
  formatCurrency,
  formatNumber,
  getLocale,
  groupByMonth,
  StatTile,
  translate,
  useI18n,
} from '@prometheon/ui';
import type { Locale } from '@prometheon/ui';
import { formatSessionStand, formatSessionStop } from '../session/sessionFormatters';
import { PictureRequestDialog } from '../session/PictureRequestDialog';
import { ActivityCalendarSection } from './ActivityCalendarSection';
import type { ActivityCalendarClient } from './ActivityCalendarSection';
import {
  Folder,
  FolderOpen,
  GitBranch,
  HardDrive,
  Play,
  Plus,
  Sparkles,
  Upload,
} from 'lucide-react';
import { resolveApiBaseUrl } from '../origin';
import { RecentMoneyTile, useRecentUsageTotals } from '../session/RecentMoneyTile';
import { HomeRecentConsumption, OpenDashboardButton } from '../dashboard/dashboardLinks';
import { FlowTemplateGallery } from '../flows/FlowTemplateGallery';
import { FlowRunFacts } from '../flows/FlowsOverviewPage';
import type { FlowsStartWith } from '../flows/FlowsOverviewPage';
import { RunningNowSection } from './RunningNowSection';
import { useDefinitionUpdates } from '../flows/useDefinitionUpdates';
import { FolderUnavailableNote } from '../workspace/FolderUnavailableNote';
import { CommitIdentityChip, ProjectIdentityNote, useIdentityOverviews } from './CommitIdentityChip';
import { NeedsYouSection } from './NeedsYouSection';
import { BrowserOnlyNotificationsNotice } from '../platform/PlatformServicesPanel';
import { FlowStepSegments, SessionsInsideCount, isTopSession, useSessionsInside } from './SessionsInside';
import { WhatHappenedSection } from './WhatHappenedSection';
import {
  buildInputClassName,
  extractSubmissionError,
  getPrimaryFolder,
  mergeFieldErrors,
  sortProjectsByRecency,
} from '../workspace/shared';

export interface HomeOverviewPageProps {
  /** The daemon client of the 30-day strip; without one (tests) the strip is computed here. */
  readonly dashboardClient?: Pick<Spec002ApiClient, 'getHomeStrip'> | undefined;
  /** Reads a project's agents, for the pictures of Running now's project agents. */
  readonly agentsClient?: Pick<Spec002ApiClient, 'listAgents'> | undefined;
  /** Opens the compare page; without it Home offers no comparison. */
  readonly onOpenCompare?: (() => void) | undefined;
  /** The daemon client of the activity calendar; without one no calendar is shown. */
  readonly activityClient?: ActivityCalendarClient | undefined;
  readonly sessions: readonly Session[];
  readonly agents: readonly AgentProfile[];
  readonly projects: readonly Project[];
  readonly activeProjectId?: ProjectId | null | undefined;
  readonly loadingProjects?: boolean | undefined;
  readonly projectErrorMessage?: string | null | undefined;
  readonly projectFieldErrors?: Readonly<Record<string, string>> | undefined;
  readonly onOpenNewSession?: (() => void) | undefined;
  readonly onOpenSession: (
    sessionId: SessionId,
    tab?: SessionViewTab,
  ) => void;
  readonly onResolveAttention?:
    | ((
        item: AttentionRow,
        decision: AttentionResolutionDecision,
      ) => void | Promise<void>)
    | undefined;
  readonly onOpenProject: (projectId: ProjectId) => void | Promise<void>;
  readonly onCreateProject: (
    req: CreateProjectRequest,
  ) => Promise<Project | null | void>;
  readonly onDeleteProject: (
    projectId: ProjectId,
  ) => Promise<boolean | void> | void;
  readonly onClearProjectErrors?: (() => void) | undefined;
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
  readonly templates?: readonly FlowGraph[] | undefined;
  /** The flows the daemon lists, with their run counts; none listed without it. */
  readonly flows?: readonly FlowSummary[] | undefined;
  readonly onOpenFlow?: ((flowId: FlowId) => void) | undefined;
  /** Opens Flows, with its New flow or Import JSON dialog; without it Home offers neither. */
  readonly onOpenFlows?: ((startWith: FlowsStartWith) => void) | undefined;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  /** Reads the offers of newer shipped templates; without it none are read. */
  readonly definitionUpdatesClient?: HarnessConfigApiClient | undefined;
  readonly builderClient?: BuilderApiClient | undefined;
  /** Reads the commit identity; without one nothing is read and no chip shows. */
  readonly identityClient?: GitDeliveryApiClient | undefined;
  /** Reads and fulfils the pictures agents asked for; without it one is made for the daemon's address. */
  readonly pictureClient?: PictureRequestApiClient | undefined;
  /** Reads what this computer provides; without it no browser-only notification notice shows. */
  readonly platformClient?: Pick<PlatformApiClient, 'getCapabilities'> | undefined;
  readonly onOpenBuilder?: (() => void) | undefined;
  readonly onUseTemplate?:
    | ((template: FlowGraph) => void | Promise<void>)
    | undefined;
  readonly onTemplateInstantiated?:
    | ((result: InstantiateTemplateResponse) => void | Promise<void>)
    | undefined;
}

function formatCompactTokens(tokens: number, locale: Locale): string {
  const one = (n: number): string => formatNumber(n, locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 });
  if (tokens >= 1_000_000) return `${one(tokens / 1_000_000)}M`;
  if (tokens >= 1_000) return `${one(tokens / 1_000)}k`;
  return formatNumber(tokens, locale);
}

/** The last 30 days as the daemon kept them: the numbers of the sessions that finished. */
export function HomeStrip(props: { readonly client: Pick<Spec002ApiClient, 'getHomeStrip'> }): ReactElement | null {
  const load = props.client.getHomeStrip;
  const [strip, setStrip] = useState<HomeStripResponse | null>(null);
  const { locale, t } = useI18n();
  useEffect(() => {
    if (load === undefined) return undefined;
    let live = true;
    load().then((next) => { if (live) setStrip(next); }, () => { /* Nothing is shown rather than made up. */ });
    return (): void => { live = false; };
  }, [load]);
  if (strip === null) return null;
  const minutes = Math.round(strip.duration_ms / 60_000);
  return (
    <div data-testid="home-strip" className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-5">
      <StatTile label={t('home.strip.succeeded')} valueTestId="home-strip-sessions" value={`${formatNumber(strip.succeeded, locale)} / ${formatNumber(strip.sessions, locale)}`} hint={t('home.strip.didNot', { count: formatNumber(strip.failed, locale) })} />
      <StatTile label={t('home.cardsDone')} valueTestId="home-strip-cards" value={formatNumber(strip.cards_done, locale)} />
      <StatTile label={t('home.tokens')} valueTestId="home-strip-tokens" value={formatCompactTokens(strip.tokens, locale)} />
      <StatTile label={t('home.strip.time')} valueTestId="home-strip-time" value={t('home.strip.minutes', { count: formatNumber(minutes, locale) })} />
      <StatTile label={t('home.strip.cost')} valueTestId="home-strip-cost" value={strip.reported_cost_usd == null ? t('home.strip.notReported') : formatCurrency(strip.reported_cost_usd, locale)} hint={t('home.strip.costHint')} />
    </div>
  );
}

function getSessionStatusLightClass(status: SessionStatus): string {
  switch (status) {
    case 'NeedsYou':
    case 'BlockedNeedsYou':
      return 'bg-status-warning';
    case 'Running':
      return 'bg-status-success animate-pulse';
    case 'Failed':
      return 'bg-status-error';
    case 'Paused':
    case 'Pausing':
    case 'BetweenRounds':
      return 'bg-status-idle';
    case 'Completed':
      return 'bg-status-success';
    case 'Stopped':
    case 'Cancelled':
      return 'bg-status-idle';
    case 'StoppedAtLimit':
      return 'bg-status-warning';
    default:
      return status satisfies never;
  }
}

function getTurnDotClass(
  turn: SessionTurn,
  isCurrent: boolean,
): string {
  if (isCurrent) {
    return 'h-2.5 w-2.5 rounded-full bg-primary ring-2 ring-primary/30';
  }
  const status: TurnStatus = turn.status;
  switch (status) {
    case 'Done':
    case 'Skipped':
      return 'h-2 w-2 rounded-full bg-status-success';
    case 'Running':
    case 'WaitingForYou':
      return 'h-2.5 w-2.5 rounded-full bg-primary ring-2 ring-primary/30';
    case 'Failed':
      return 'h-2 w-2 rounded-full bg-status-error';
    case 'Pending':
      return 'h-2 w-2 rounded-full bg-border-strong';
    default:
      return status satisfies never;
  }
}

function findLatestSessionForProject(
  project: Project,
  sessions: readonly Session[],
): Session | null {
  const matching = sessions.filter(
    (session) =>
      isTopSession(session) &&
      (session.project_id === project.id ||
        session.project_name.trim().toLowerCase() ===
          project.name.trim().toLowerCase()),
  );
  if (matching.length === 0) {
    return null;
  }
  const sorted = [...matching].sort(
    (a, b) => b.updated_at_utc_ms - a.updated_at_utc_ms,
  );
  return sorted[0] ?? null;
}

export function HomeOverviewPage(props: HomeOverviewPageProps): ReactElement {
  const { locale, t } = useI18n();
  const {
    dashboardClient,
    agentsClient,
    activityClient,
    onOpenCompare,
    sessions,
    agents,
    projects,
    activeProjectId = null,
    loadingProjects = false,
    projectErrorMessage,
    projectFieldErrors,
    onOpenNewSession,
    onOpenSession,
    onResolveAttention,
    onOpenProject,
    onCreateProject,
    onDeleteProject,
    onClearProjectErrors,
    onBrowseDirectory,
    onCheckDirectory,
    onCreateDirectory,
    templates,
    flows = [],
    onOpenFlow,
    onOpenFlows,
    harnessClient,
    definitionUpdatesClient,
    builderClient,
    identityClient,
    pictureClient: pictureClientProp,
    platformClient,
    onOpenBuilder,
    onUseTemplate,
    onTemplateInstantiated,
  } = props;

  const pictureClient = useMemo<PictureRequestApiClient>(() => pictureClientProp ?? createPictureRequestApiClient(resolveApiBaseUrl()), [pictureClientProp]);
  const [wantedPicture, setWantedPicture] = useState<{ readonly rowId: string; readonly request: PictureRequest } | null>(null);
  // A wanted picture's row opens the dialog of its request, read fresh; one already handed in leaves the list.
  const handInPicture = async (item: AttentionRow): Promise<void> => {
    await usePictureRequestStore.getState().load(pictureClient, item.session_id);
    const read = usePictureRequestStore.getState().bySession[item.session_id];
    if (read?.status === 'error') throw new Error(read.error ?? 'Could not read the picture requests.');
    // The daemon names the row after its request: `att_pic_<request id>`.
    const request = read?.requests.find((r) => `att_pic_${r.id}` === item.id);
    if (request === undefined || request.state.state !== 'pending') {
      useAttentionStore.getState().dropItem(item.id);
      return;
    }
    setWantedPicture({ rowId: item.id, request });
  };

  const identityProjectIds = useMemo(() => projects.filter((p) => p.available !== false).map((p) => p.id), [projects]);
  const identity = useIdentityOverviews(identityClient, identityProjectIds);

  const [pendingTemplateId, setPendingTemplateId] = useState<FlowId | null>(null);
  const definitionUpdates = useDefinitionUpdates(definitionUpdatesClient);
  const [builderPrompt, setBuilderPrompt] = useState<string>('');
  const [launchingBuilder, setLaunchingBuilder] = useState<boolean>(false);
  const [showNewProjectForm, setShowNewProjectForm] = useState<boolean>(false);
  const [isFolderPickerOpen, setIsFolderPickerOpen] = useState<boolean>(false);
  const [name, setName] = useState<string>('');
  const [rootPath, setRootPath] = useState<string>('');
  const [description, setDescription] = useState<string>('');
  const [assetOutputSubdir, setAssetOutputSubdir] = useState<string>('outputs');
  const [submittingProject, setSubmittingProject] = useState<boolean>(false);
  const [deletingProjectId, setDeletingProjectId] = useState<ProjectId | null>(
    null,
  );
  const [localErrorMessage, setLocalErrorMessage] = useState<string | null>(
    null,
  );
  const [localFieldErrors, setLocalFieldErrors] = useState<
    Record<string, string>
  >({});

  const sessionErrorMessage = useSessionStore((state) => state.errorMessage);

  const sortedStarterTemplates = useMemo<readonly FlowGraph[]>(
    () => sortFlowTemplates(templates ?? listBuiltInFlowGraphTemplates()),
    [templates],
  );

  const handleUseStarterTemplate = async (template: FlowGraph): Promise<void> => {
    if (onUseTemplate !== undefined) {
      await onUseTemplate(template);
      return;
    }
    setPendingTemplateId(template.id);
    try {
      const result = await instantiateTemplateWithFallback(template, harnessClient);
      if (onTemplateInstantiated !== undefined) {
        await onTemplateInstantiated(result);
      } else {
        useFlowGraphStore.getState().loadFlow(result.flow);
        useNavigationStore.getState().setActivePage('flows');
      }
    } finally {
      setPendingTemplateId(null);
    }
  };

  // A session stopped at a gate does not go on, so it is not offered under Continue.
  // A session inside is counted under its top session, never listed on its own.
  // A session that Running now lists is not listed again under Continue.
  const resumableSessions = useMemo<readonly Session[]>(() => {
    const running = new Set(computeRunningNowStrips(sessions, 0).map((strip) => strip.session.id));
    return sessions.filter((session) => session.status !== 'Stopped' && isTopSession(session) && !running.has(session.id));
  }, [sessions]);
  const sessionsInside = useSessionsInside(sessions);

  const continueSessions = useMemo<readonly Session[]>(
    () => computeContinueSessions(resumableSessions),
    [resumableSessions],
  );

  // Every session, newest change first, 50 more at a time (SEARCH-05).
  const [historyShown, setHistoryShown] = useState(0);
  const history = useMemo(() => {
    const all = [...sessions].sort((a, b) => b.updated_at_utc_ms - a.updated_at_utc_ms);
    const page = all.slice(0, historyShown);
    return { page, total: all.length, months: groupByMonth(page.map((s) => s.updated_at_utc_ms)) };
  }, [sessions, historyShown]);

  const displayedSessions = useMemo<readonly Session[]>(() => {
    if (continueSessions.length > 0) {
      return continueSessions.slice(0, 3);
    }
    return [...resumableSessions]
      .sort((a, b) => b.updated_at_utc_ms - a.updated_at_utc_ms)
      .slice(0, 3);
  }, [continueSessions, resumableSessions]);

  const harnesses = useAgentRosterStore((state) => state.harnesses);
  const recentTotals = useRecentUsageTotals(sessions.length);
  const overview = useMemo(
    () =>
      computeLast30DaysOverview(
        sessions,
        undefined,
        buildRunPriceLookup(harnesses.map((h) => h.descriptor), agents),
      ),
    [sessions, harnesses, agents],
  );

  // The flows used last first, at most five; an archived or deleted one is not offered here.
  const visibleFlows = useMemo<readonly FlowSummary[]>(
    () =>
      flows
        .filter((f) => f.archived_at_utc_ms == null && f.deleted_at_utc_ms == null)
        .sort((a, b) => (b.last_run_at_utc_ms ?? b.updated_at_ms) - (a.last_run_at_utc_ms ?? a.updated_at_ms))
        .slice(0, 5),
    [flows],
  );

  const sortedProjects = useMemo<readonly Project[]>(
    // The store holds archived projects too; Home lists the live ones (the sidebar can show the rest).
    () => sortProjectsByRecency(projects.filter((p) => p.archived_at_utc_ms == null)),
    [projects],
  );

  const mergedFieldErrors = useMemo<Record<string, string>>(
    () => mergeFieldErrors(projectFieldErrors, localFieldErrors),
    [projectFieldErrors, localFieldErrors],
  );

  const hasCreateFieldError =
    mergedFieldErrors['name'] !== undefined ||
    mergedFieldErrors['root_path'] !== undefined ||
    mergedFieldErrors['description'] !== undefined ||
    mergedFieldErrors['asset_output_subdir'] !== undefined;

  const isCreateFormVisible = showNewProjectForm || hasCreateFieldError;

  const resolvedErrorMessage =
    localErrorMessage ??
    (projectErrorMessage !== undefined &&
    projectErrorMessage !== null &&
    projectErrorMessage.trim().length > 0
      ? projectErrorMessage
      : null);

  const maxBucketActivity = useMemo<number>(() => {
    let maxVal = 1;
    for (const bucket of overview.dailyBuckets) {
      const score =
        bucket.totalTokens > 0
          ? bucket.totalTokens
          : bucket.turnsCompleted * 1000;
      if (score > maxVal) {
        maxVal = score;
      }
    }
    return maxVal;
  }, [overview.dailyBuckets]);

  function clearLocalFieldError(field: string): void {
    setLocalFieldErrors((prev) => {
      if (prev[field] === undefined) {
        return prev;
      }
      const next: Record<string, string> = {};
      for (const [key, value] of Object.entries(prev)) {
        if (key !== field) {
          next[key] = value;
        }
      }
      return next;
    });
  }

  function handleDismissError(): void {
    setLocalErrorMessage(null);
    setLocalFieldErrors({});
    onClearProjectErrors?.();
  }

  async function submitCreateProject(): Promise<void> {
    const trimmedName = name.trim();
    const trimmedRootPath = rootPath.trim();
    const trimmedDescription = description.trim();
    const trimmedSubdir = assetOutputSubdir.trim();

    const validationErrors: Record<string, string> = {};
    if (trimmedName.length === 0) {
      validationErrors['name'] = t('home.newProject.nameRequired');
    }
    if (trimmedRootPath.length === 0) {
      validationErrors['root_path'] = t('home.newProject.rootRequired');
    }

    if (Object.keys(validationErrors).length > 0) {
      setLocalFieldErrors(validationErrors);
      setLocalErrorMessage(t('home.newProject.fixFields'));
      return;
    }

    setLocalErrorMessage(null);
    setLocalFieldErrors({});
    onClearProjectErrors?.();
    setSubmittingProject(true);

    try {
      const created = await onCreateProject({
        name: trimmedName,
        description: trimmedDescription,
        root_path: trimmedRootPath,
        asset_output_subdir: trimmedSubdir.length > 0 ? trimmedSubdir : '.',
      });
      if (created !== null && created !== undefined) {
        setName('');
        setRootPath('');
        setDescription('');
        setAssetOutputSubdir('outputs');
        setShowNewProjectForm(false);
      }
    } catch (err: unknown) {
      const extracted = extractSubmissionError(err);
      setLocalErrorMessage(extracted.errorMessage);
      setLocalFieldErrors(extracted.fieldErrors);
    } finally {
      setSubmittingProject(false);
    }
  }

  function handleProjectFormSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    void submitCreateProject();
  }

  async function handleBuilderStarterSubmit(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    const trimmed = builderPrompt.trim();
    if (trimmed.length === 0 || launchingBuilder) return;
    setLaunchingBuilder(true);
    try {
      const client = builderClient ?? createBuilderApiClient(resolveApiBaseUrl());
      const store = useBuilderStore.getState();
      const created = await store.startChat(client, {
        title: trimmed.slice(0, 48),
        ...(activeProjectId !== null ? { project_id: activeProjectId } : {}),
        initial_message: trimmed,
      });
      if (created !== null) {
        await store.sendChatMessage(
          client,
          created.id,
          trimmed,
          activeProjectId !== null ? { projectId: activeProjectId } : undefined,
        );
      }
      setBuilderPrompt('');
      if (onOpenBuilder !== undefined) onOpenBuilder();
      else useNavigationStore.getState().setActivePage('builder');
    } finally {
      setLaunchingBuilder(false);
    }
  }

  async function runDeleteProject(projectId: ProjectId): Promise<void> {
    setLocalErrorMessage(null);
    setDeletingProjectId(projectId);
    try {
      await onDeleteProject(projectId);
    } catch (err: unknown) {
      const extracted = extractSubmissionError(err);
      setLocalErrorMessage(extracted.errorMessage);
    } finally {
      setDeletingProjectId((current) =>
        current === projectId ? null : current,
      );
    }
  }

  const browseHandler = useMemo(
    () =>
      onBrowseDirectory ??
      ((): Promise<BrowseDirectoryResponse> =>
        Promise.reject(
          new Error(
            translate(getLocale(), 'home.newProject.noDaemon'),
          ),
        )),
    [onBrowseDirectory],
  );

  const createFolderHandler = useMemo(
    () =>
      onCreateDirectory !== undefined
        ? (
            parentPath: string,
            folderName: string,
          ): Promise<BrowseDirectoryResponse> =>
            onCreateDirectory(parentPath, folderName)
        : undefined,
    [onCreateDirectory],
  );

  const nameError = mergedFieldErrors['name'];
  const rootPathError = mergedFieldErrors['root_path'];
  const descriptionError = mergedFieldErrors['description'];
  const subdirError = mergedFieldErrors['asset_output_subdir'];

  return (
    <div
      data-testid="home-overview-page"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto text-foreground"
    >
      <PageContainer>
        <PageHeader
          title={t('shell.page.home')}
          actions={
            <>
              {onOpenCompare !== undefined ? (
                <ActionMenu ariaLabel={t('home.menu')} testId="home-menu">
                  <DropdownMenuItem testId="home-open-compare" onSelect={(): void => { onOpenCompare(); }}>
                    {t('shell.page.compare')}
                  </DropdownMenuItem>
                </ActionMenu>
              ) : null}
              <CommitIdentityChip
                global={identity.global}
                anyFolderDiffers={Object.values(identity.byProject).some((o) => differingFolders(o, 1).shown.length > 0)}
                checking={identity.checking}
                onCheckAgain={identity.checkAgain}
              />
              <Button
                variant="primary"
                size="md"
                onClick={(): void => {
                  onOpenNewSession?.();
                }}
                testId="home-new-session-button"
              >
                <Plus aria-hidden="true" />
                <span>{t('palette.newSession')}</span>
              </Button>
            </>
          }
        />

        {resolvedErrorMessage !== null ? (
          <ErrorBanner
            title={t('home.projectError')}
            messages={[resolvedErrorMessage]}
            onDismiss={handleDismissError}
            testId="project-home-error-banner"
          />
        ) : null}

        <section
          data-testid="home-builder-starter"
          aria-label={t('home.builder.label')}
          className="rounded-lg border border-border bg-card p-3.5 shadow-card"
        >
          <form onSubmit={(e): void => { void handleBuilderStarterSubmit(e); }} className="flex flex-wrap items-center gap-2">
            <Sparkles className="size-4 shrink-0 text-primary" aria-hidden="true" />
            <input
              type="text"
              data-testid="home-builder-prompt-input"
              aria-label={t('home.builder.prompt')}
              value={builderPrompt}
              disabled={launchingBuilder}
              onChange={(e): void => { setBuilderPrompt(e.currentTarget.value); }}
              placeholder={t('home.builder.placeholder')}
              className={buildInputClassName(false, 'min-w-[240px] flex-1')}
            />
            <Button
              type="submit"
              variant="secondary"
              size="md"
              disabled={launchingBuilder || builderPrompt.trim().length === 0}
              testId="home-builder-prompt-submit"
            >
              <span>{t(launchingBuilder ? 'home.builder.opening' : 'home.builder.start')}</span>
            </Button>
          </form>
        </section>

        {isCreateFormVisible ? (
          <section
            data-testid="new-project-form-panel"
            aria-labelledby="home-new-project-heading"
            className="rounded-lg border border-border bg-card p-5 shadow-card"
          >
            <div className="mb-4 space-y-0.5">
              <h2
                id="home-new-project-heading"
                className="text-sm font-semibold tracking-tight text-card-foreground"
              >
                {t('home.newProject.title')}
              </h2>
              <p className="text-xs text-muted-foreground">
                {t('home.newProject.note')}
              </p>
            </div>

            <form
              onSubmit={handleProjectFormSubmit}
              noValidate
              className="space-y-4"
              data-testid="new-project-form"
            >
              <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
                <div className="flex flex-col gap-1.5">
                  <label
                    htmlFor="home-new-project-root-path"
                    className="flex items-center gap-1 text-xs font-medium text-foreground"
                  >
                    <span>{t('home.newProject.root')}</span>
                    <span aria-hidden="true" className="text-status-error">
                      *
                    </span>
                  </label>
                  <div className="flex items-stretch gap-2">
                    <input
                      id="home-new-project-root-path"
                      name="root_path"
                      type="text"
                      required
                      value={rootPath}
                      disabled={submittingProject}
                      onChange={(event: ChangeEvent<HTMLInputElement>): void => {
                        setRootPath(event.currentTarget.value);
                        clearLocalFieldError('root_path');
                      }}
                      placeholder={t('home.newProject.rootPlaceholder')}
                      aria-invalid={rootPathError !== undefined}
                      aria-describedby={
                        rootPathError !== undefined
                          ? 'home-new-project-root-path-hint new-project-root-path-error'
                          : 'home-new-project-root-path-hint'
                      }
                      className={buildInputClassName(
                        rootPathError !== undefined,
                        'font-mono text-xs',
                      )}
                    />
                    {/* Raw button so it stretches to the field's height. */}
                    <button
                      type="button"
                      disabled={submittingProject}
                      data-testid="browse-root-folder-button"
                      onClick={(): void => {
                        setIsFolderPickerOpen(true);
                      }}
                      className="inline-flex shrink-0 cursor-pointer items-center gap-1.5 rounded-md bg-secondary px-3 text-xs font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-45"
                    >
                      {t('home.newProject.browse')}
                    </button>
                  </div>
                  <p
                    id="home-new-project-root-path-hint"
                    className="text-[11px] leading-4 text-muted-foreground"
                  >
                    {t('home.newProject.rootHint')}
                  </p>
                  <FieldErrorText
                    id="new-project-root-path-error"
                    message={rootPathError}
                    testId="new-project-root-path-error"
                  />
                </div>

                <div className="flex flex-col gap-1.5">
                  <label
                    htmlFor="home-new-project-name"
                    className="flex items-center gap-1 text-xs font-medium text-foreground"
                  >
                    <span>{t('home.newProject.name')}</span>
                    <span aria-hidden="true" className="text-status-error">
                      *
                    </span>
                  </label>
                  <input
                    id="home-new-project-name"
                    name="name"
                    type="text"
                    required
                    value={name}
                    disabled={submittingProject}
                    onChange={(event: ChangeEvent<HTMLInputElement>): void => {
                      setName(event.currentTarget.value);
                      clearLocalFieldError('name');
                    }}
                    placeholder={t('home.newProject.namePlaceholder')}
                    aria-invalid={nameError !== undefined}
                    {...(nameError !== undefined
                      ? { 'aria-describedby': 'new-project-name-error' }
                      : {})}
                    className={buildInputClassName(nameError !== undefined)}
                  />
                  <FieldErrorText
                    id="new-project-name-error"
                    message={nameError}
                    testId="new-project-name-error"
                  />
                </div>

                <div className="flex flex-col gap-1.5">
                  <label
                    htmlFor="home-new-project-description"
                    className="text-xs font-medium text-foreground"
                  >
                    {t('home.newProject.description')}
                  </label>
                  <input
                    id="home-new-project-description"
                    name="description"
                    type="text"
                    value={description}
                    disabled={submittingProject}
                    onChange={(event: ChangeEvent<HTMLInputElement>): void => {
                      setDescription(event.currentTarget.value);
                      clearLocalFieldError('description');
                    }}
                    placeholder={t('home.newProject.descriptionPlaceholder')}
                    aria-invalid={descriptionError !== undefined}
                    {...(descriptionError !== undefined
                      ? {
                          'aria-describedby': 'new-project-description-error',
                        }
                      : {})}
                    className={buildInputClassName(
                      descriptionError !== undefined,
                    )}
                  />
                  <FieldErrorText
                    id="new-project-description-error"
                    message={descriptionError}
                    testId="new-project-description-error"
                  />
                </div>

                <div className="flex flex-col gap-1.5">
                  <label
                    htmlFor="home-new-project-subdir"
                    className="text-xs font-medium text-foreground"
                  >
                    {t('home.newProject.subdir')}
                  </label>
                  <input
                    id="home-new-project-subdir"
                    name="asset_output_subdir"
                    type="text"
                    value={assetOutputSubdir}
                    disabled={submittingProject}
                    onChange={(event: ChangeEvent<HTMLInputElement>): void => {
                      setAssetOutputSubdir(event.currentTarget.value);
                      clearLocalFieldError('asset_output_subdir');
                    }}
                    placeholder="outputs"
                    aria-invalid={subdirError !== undefined}
                    {...(subdirError !== undefined
                      ? { 'aria-describedby': 'new-project-subdir-error' }
                      : {})}
                    className={buildInputClassName(
                      subdirError !== undefined,
                      'font-mono text-xs',
                    )}
                  />
                  <FieldErrorText
                    id="new-project-subdir-error"
                    message={subdirError}
                    testId="new-project-subdir-error"
                  />
                </div>
              </div>

              <div className="flex items-center justify-end gap-2">
                <Button
                  type="button"
                  variant="ghost"
                  size="md"
                  onClick={(): void => {
                    setShowNewProjectForm(false);
                  }}
                >
                  {t('home.cancel')}
                </Button>
                <Button
                  type="submit"
                  variant="secondary"
                  size="md"
                  disabled={submittingProject}
                  testId="create-project-submit"
                >
                  {t(submittingProject ? 'home.newProject.creating' : 'home.newProject.create')}
                </Button>
              </div>
            </form>
          </section>
        ) : null}

        {platformClient !== undefined ? <BrowserOnlyNotificationsNotice client={platformClient} /> : null}
        {/* 1. Needs you, then what happened */}
        <NeedsYouSection
          sessions={sessions}
          projects={projects}
          onOpenSession={onOpenSession}
          onOpenProject={onOpenProject}
          onResolveAttention={onResolveAttention}
          onHandInPicture={handInPicture}
        />
        {wantedPicture !== null ? (
          <PictureRequestDialog
            request={wantedPicture.request}
            client={pictureClient}
            assetUrl={(hash) => `${resolveApiBaseUrl().replace(/\/+$/, '')}/api/assets/${encodeURIComponent(hash)}`}
            onFulfilled={(done) => {
              usePictureRequestStore.getState().receive(done);
              useAttentionStore.getState().dropItem(wantedPicture.rowId);
              setWantedPicture(null);
            }}
            onClose={() => { setWantedPicture(null); }}
          />
        ) : null}
        <RunningNowSection sessions={sessions} agents={agents} agentsClient={agentsClient} onOpenSession={onOpenSession} />

        {/* 2. Continue: left out when there is nothing to continue and nothing went wrong */}
        {displayedSessions.length === 0 && (sessionErrorMessage === null || sessionErrorMessage.trim().length === 0) ? null : (
        <section
          data-testid="home-section-continue"
          aria-label={t('home.continue')}
          className="space-y-1"
        >
          <SectionHeading
            title={t('home.continue')}
            count={
              displayedSessions.length > 0 ? displayedSessions.length : undefined
            }
          />

          {displayedSessions.length === 0 ? (
            sessionErrorMessage !== null &&
            sessionErrorMessage.trim().length > 0 ? (
              <p
                role="alert"
                data-testid="home-continue-error"
                title={sessionErrorMessage}
                className="text-[13px] text-muted-foreground"
              >
                {t('home.continue.offline')}
              </p>
            ) : (
              null
            )
          ) : (
            <ul>
              {displayedSessions.map((session) => {
                // A stopped session says where and why in place of where it stands.
                const standSummary = formatSessionStop(session) ?? formatSessionStand(session);

                return (
                  <li
                    key={session.id}
                    data-testid={`home-continue-card-${session.id}`}
                    className="flex items-center gap-3 rounded-md px-2 py-1.5"
                  >
                    <span
                      aria-hidden="true"
                      className={`size-2 shrink-0 rounded-full ${getSessionStatusLightClass(session.status)}`}
                    />
                    <div className="flex min-w-0 flex-1 items-baseline gap-2.5">
                      <button
                        type="button"
                        title={session.title}
                        onClick={(): void => {
                          onOpenSession(session.id);
                        }}
                        className="min-w-0 max-w-[60%] shrink-0 cursor-pointer truncate rounded-sm text-left text-[13px] font-medium text-card-foreground transition-colors hover:text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                      >
                        {session.title}
                      </button>
                      <span
                        title={`${session.project_name} · ${standSummary}`}
                        className="min-w-0 truncate text-xs tabular-nums text-muted-foreground"
                      >
                        {`${session.project_name} · ${standSummary}`}
                      </span>
                      <SessionsInsideCount inside={sessionsInside.get(session.id)} testId={`home-continue-inside-${session.id}`} />
                    </div>

                    {session.turns.length > 0 ? (
                      <div
                        role="group"
                        aria-label={t('home.continue.turns', { title: session.title })}
                        className="hidden shrink-0 items-center gap-0.5 sm:flex"
                      >
                        {session.turns.map((turn) => {
                          const isCurrent =
                            turn.id === session.active_turn_id ||
                            turn.status === 'Running' ||
                            turn.status === 'WaitingForYou';
                          return (
                            <button
                              key={turn.id}
                              type="button"
                              title={`${turn.title} (${turn.status})`}
                              aria-label={t('home.continue.openTurn', { title: turn.title })}
                              data-testid={`continue-turn-dot-${session.id}-${turn.id}`}
                              onClick={(): void => {
                                onOpenSession(session.id, 'turn');
                              }}
                              className="inline-flex size-4 cursor-pointer items-center justify-center rounded-full transition-transform hover:scale-125 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                            >
                              <span className={getTurnDotClass(turn, isCurrent)} />
                            </button>
                          );
                        })}
                      </div>
                    ) : null}
                    <FlowStepSegments top={session} inside={sessionsInside.get(session.id)} />

                    <Button
                      variant="ghost"
                      size="sm"
                      testId={`home-continue-session-${session.id}`}
                      onClick={(): void => {
                        onOpenSession(session.id);
                      }}
                    >
                      <Play aria-hidden="true" />
                      <span>{t('home.continue')}</span>
                    </Button>
                  </li>
                );
              })}
            </ul>
          )}
          {sessions.length > 0 ? (
            historyShown === 0 ? (
              <Button variant="ghost" size="sm" testId="home-history-show" onClick={(): void => { setHistoryShown(50); }}>
                <span className="tabular-nums">{t('home.history.show', { count: formatNumber(sessions.length, locale) })}</span>
              </Button>
            ) : (
              <VirtualList
                items={history.page} months={history.months} rowHeight={40} ariaLabel={t('home.history')} testId="home-history"
                className="h-[420px]" rowKey={(session): string => session.id}
                hasMore={history.page.length < history.total}
                onLoadMore={(): void => { setHistoryShown((n) => n + 50); }}
                renderRow={(session): ReactElement => (
                  <button
                    type="button" data-testid={`home-history-row-${session.id}`} onClick={(): void => { onOpenSession(session.id); }}
                    className="flex h-full w-full cursor-pointer items-center gap-3 px-4 text-left text-[13px] transition-colors hover:bg-muted/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                  >
                    <span aria-hidden="true" className={`size-2 shrink-0 rounded-full ${getSessionStatusLightClass(session.status)}`} />
                    <span className="min-w-0 truncate font-medium text-card-foreground">{session.title}</span>
                    <span className="ml-auto min-w-0 shrink-0 truncate text-xs text-muted-foreground">{session.project_name}</span>
                  </button>
                )}
              />
            )
          ) : null}
        </section>
        )}

        {/* 3. The last 30 days */}
        <section
          data-testid="home-section-last-30-days"
          aria-label={t('home.last30')}
          className="space-y-2"
        >
          <SectionHeading
            title={t('home.last30')}
            actions={<OpenDashboardButton params={{ level: 'all' }} testId="home-open-dashboard" />}
          />

          {dashboardClient?.getHomeStrip !== undefined ? <HomeStrip client={dashboardClient} /> : null}
          <HomeRecentConsumption changedAt={sessions.length} />
          {overview.totalSessions === 0 ? (
            <p
              data-testid="home-last-30-days-empty"
              className="text-[13px] text-muted-foreground"
            >
              {t('home.last30.empty')}
            </p>
          ) : (
            <>
              <div hidden={dashboardClient?.getHomeStrip !== undefined} className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-5">
                <StatTile
                  label={t('home.last30.sessions')}
                  value={`${String(overview.completedSessions)} / ${String(overview.totalSessions)}`}
                  hint={`${String(overview.activeSessions)} active`}
                />
                <StatTile
                  label={t('home.last30.turns')}
                  value={String(overview.turnsCompleted)}
                />
                <StatTile
                  label={t('home.cardsDone')}
                  value={`${String(overview.cardsDone)} / ${String(overview.cardsTotal)}`}
                />
                <StatTile
                  label={t('home.tokens')}
                  value={formatCompactTokens(
                    overview.totalInputTokens + overview.totalOutputTokens, locale,
                  )}
                  hint={t('home.last30.tokensHint', { input: formatCompactTokens(overview.totalInputTokens, locale), output: formatCompactTokens(overview.totalOutputTokens, locale) })}
                />
                <RecentMoneyTile totals={recentTotals} />
              </div>

              <div className="grid grid-cols-1 gap-3 lg:grid-cols-5">
                <div className="flex flex-col gap-3 rounded-lg border border-border bg-card p-4 shadow-card lg:col-span-2">
                  <h3 className="text-xs font-medium text-muted-foreground">
                    {t('home.last30.daily')}
                  </h3>
                  <div
                    aria-label={t('home.last30.sparkline')}
                    className="flex h-16 items-end gap-1"
                  >
                    {overview.dailyBuckets.map((bucket) => {
                      const score =
                        bucket.totalTokens > 0
                          ? bucket.totalTokens
                          : bucket.turnsCompleted * 1000;
                      const heightPercent =
                        score === 0
                          ? 6
                          : Math.max(
                              18,
                              Math.round((score / maxBucketActivity) * 100),
                            );
                      const hasActivity =
                        bucket.totalTokens > 0 || bucket.turnsCompleted > 0;
                      return (
                        <div
                          key={bucket.dayIso}
                          title={t('home.last30.day', { day: bucket.dayIso, turns: formatNumber(bucket.turnsCompleted, locale), tokens: formatCompactTokens(bucket.totalTokens, locale) })}
                          style={{ height: `${String(heightPercent)}%` }}
                          className={
                            hasActivity
                              ? 'flex-1 rounded-xs bg-primary/85 transition-colors hover:bg-primary'
                              : 'flex-1 rounded-xs bg-accent'
                          }
                        />
                      );
                    })}
                  </div>
                </div>

                <div className="flex flex-col gap-3 rounded-lg border border-border bg-card p-4 shadow-card lg:col-span-3">
                  <h3 className="text-xs font-medium text-muted-foreground">
                    {t('home.last30.whatHappened')}
                  </h3>
                  {overview.recentActivity.length === 0 ? (
                    <p className="text-[13px] text-muted-foreground">
                      {t('home.last30.noTurns')}
                    </p>
                  ) : (
                    <ul className="space-y-1.5">
                      {overview.recentActivity.slice(0, 5).map((entry) => (
                        <li
                          key={entry.id}
                          className="flex items-center justify-between gap-3 text-xs"
                        >
                          <div className="flex min-w-0 flex-1 items-center gap-2">
                            <span
                              aria-hidden="true"
                              className="size-1.5 shrink-0 rounded-full bg-status-idle"
                            />
                            <span className="truncate text-card-foreground">
                              {entry.text}
                            </span>
                          </div>
                          <button
                            type="button"
                            onClick={(): void => {
                              onOpenSession(entry.sessionId);
                            }}
                            className="max-w-[40%] shrink-0 cursor-pointer truncate text-[11px] text-muted-foreground transition-colors hover:text-foreground"
                          >
                            {entry.sessionTitle}
                          </button>
                        </li>
                      ))}
                    </ul>
                  )}
                </div>
              </div>
            </>
          )}
          {activityClient?.getActivityCalendar !== undefined ? (
            <ActivityCalendarSection client={activityClient} onOpenSession={(id) => { onOpenSession(id); }} />
          ) : null}
        </section>

        {/* 4. Projects */}
        <section
          data-testid="home-section-projects"
          aria-label={t('shell.sidebar.projects')}
          className="space-y-2"
        >
          <SectionHeading
            title={t('shell.sidebar.projects')}
            count={sortedProjects.length > 0 ? sortedProjects.length : undefined}
            countTestId="project-count-badge"
            actions={
              <Button
                variant="ghost"
                size="sm"
                ariaPressed={isCreateFormVisible}
                onClick={(): void => {
                  setShowNewProjectForm((prev) => !prev);
                }}
                testId="home-open-project-button"
              >
                <FolderOpen aria-hidden="true" />
                <span>{t('home.projects.open')}</span>
              </Button>
            }
          />

          {loadingProjects ? (
            <p
              data-testid="projects-loading"
              className="text-[13px] text-muted-foreground"
            >
              {t('home.projects.loading')}
            </p>
          ) : sortedProjects.length === 0 ? (
            <p
              data-testid="projects-empty-state"
              className="text-[13px] text-muted-foreground"
            >
              {t('home.projects.empty')}
            </p>
          ) : (
            <div data-testid="projects-list">
              {sortedProjects.map((project) => {
                const primaryFolder = getPrimaryFolder(project);
                const gitBranch = primaryFolder?.git_branch ?? null;
                const hasGitBranch =
                  gitBranch !== null && gitBranch.trim().length > 0;
                const isActive = activeProjectId === project.id;
                const isDeleting = deletingProjectId === project.id;
                const isUnavailable = project.available === false;
                const latestSession = findLatestSessionForProject(
                  project,
                  sessions,
                );

                return (
                  <article
                    key={project.id}
                    data-testid={`project-card-${project.id}`}
                    data-available={isUnavailable ? 'false' : 'true'}
                    className={
                      isActive
                        ? 'relative flex flex-col gap-0.5 rounded-md bg-accent/60 px-2 py-1.5'
                        : 'relative flex flex-col gap-0.5 rounded-md px-2 py-1.5 transition-colors hover:bg-accent/60'
                    }
                  >
                    <div className="flex items-center gap-2">
                      <Folder
                        className="size-4 shrink-0 text-muted-foreground"
                        aria-hidden="true"
                      />
                      <h3 className="min-w-0 flex-1 truncate text-sm font-semibold text-card-foreground">
                        <button
                          type="button"
                          data-testid={`open-project-${project.id}`}
                          aria-label={t('home.projects.openNamed', { name: project.name })}
                          title={t('home.projects.openTitle', { name: project.name })}
                          onClick={(): void => {
                            void onOpenProject(project.id);
                          }}
                          className="cursor-pointer text-left after:absolute after:inset-0 after:rounded-md after:content-[''] focus-visible:outline-none focus-visible:after:ring-2 focus-visible:after:ring-ring/50"
                        >
                          {project.name}
                        </button>
                      </h3>
                      <span
                        data-testid={`project-git-badge-${project.id}`}
                        className="inline-flex shrink-0 items-center gap-1 text-[11px] text-muted-foreground"
                      >
                        {hasGitBranch ? (
                          <>
                            <GitBranch className="size-3" aria-hidden="true" />
                            <span className="font-mono">{gitBranch}</span>
                          </>
                        ) : (
                          <>
                            <HardDrive className="size-3" aria-hidden="true" />
                            <span>{t('shell.sidebar.nonGit')}</span>
                          </>
                        )}
                      </span>
                      <ActionMenu
                        ariaLabel={t('home.projects.more', { name: project.name })}
                        testId={`project-menu-${project.id}`}
                        className="relative z-10 -my-1 -mr-1.5"
                      >
                        <DropdownMenuItem
                          destructive
                          disabled={isDeleting}
                          testId={`remove-project-${project.id}`}
                          onSelect={(): void => {
                            void runDeleteProject(project.id);
                          }}
                        >
                          <span>{t(isDeleting ? 'home.projects.removing' : 'home.projects.remove')}</span>
                          <span className="text-[11px] text-muted-foreground">
                            {t('home.projects.filesStay')}
                          </span>
                        </DropdownMenuItem>
                      </ActionMenu>
                    </div>

                    <p
                      data-testid={`project-root-badge-${project.id}`}
                      title={project.root_path}
                      className="truncate font-mono text-[11px] text-muted-foreground"
                    >
                      {project.root_path}
                    </p>

                    {isUnavailable ? (
                      <FolderUnavailableNote
                        testId={`project-unavailable-${project.id}`}
                        className="block truncate"
                      />
                    ) : (
                      <p className="truncate text-xs text-muted-foreground">
                        {latestSession !== null
                          ? `${latestSession.title} · ${formatSessionStand(latestSession)}`
                          : project.description.trim().length > 0
                            ? project.description
                            : t('shell.sidebar.noSessions')}
                      </p>
                    )}
                    <ProjectIdentityNote projectId={project.id} overview={identity.byProject[project.id]} />
                  </article>
                );
              })}
            </div>
          )}
        </section>

        {/* 5. Flows and templates */}
        <section
          data-testid="home-section-flows"
          aria-label={t('home.flows')}
          className="space-y-2"
        >
          <SectionHeading
            title={t('home.flows')}
            actions={
              onOpenFlows !== undefined ? (
                <>
                  <Button variant="ghost" size="sm" testId="home-import-flow" onClick={(): void => { onOpenFlows('import_json'); }}>
                    <Upload aria-hidden="true" />
                    <span>{t('home.flows.import')}</span>
                  </Button>
                  <Button variant="ghost" size="sm" testId="home-new-flow" onClick={(): void => { onOpenFlows('new_flow'); }}>
                    <Plus aria-hidden="true" />
                    <span>{t('home.flows.new')}</span>
                  </Button>
                </>
              ) : undefined
            }
          />
          {visibleFlows.length > 0 ? (
            <ul data-testid="home-flows-list">
              {visibleFlows.map((flow) => (
                <li key={flow.id} data-testid={`home-flow-${flow.id}`} className="flex items-center gap-3 rounded-md px-2 py-1.5 text-[13px]">
                  <button
                    type="button"
                    title={flow.name}
                    disabled={onOpenFlow === undefined}
                    onClick={(): void => { onOpenFlow?.(flow.id); }}
                    className="min-w-0 flex-1 cursor-pointer truncate rounded-sm text-left font-medium text-foreground transition-colors hover:text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-default"
                  >
                    {flow.name}
                  </button>
                  <FlowRunFacts flowId={flow.id} summary={flow} graph={null} />
                </li>
              ))}
            </ul>
          ) : null}
          <FlowTemplateGallery
            templates={sortedStarterTemplates}
            compact
            pendingTemplateId={pendingTemplateId}
            onUseTemplate={handleUseStarterTemplate}
            updates={definitionUpdates.updates?.flow_templates}
            onInstallUpdate={(tpl, offer): Promise<void> => definitionUpdates.install('flow_template', offer, tpl.name)}
          />
        </section>

        {/* 6. What happened */}
        <WhatHappenedSection onOpenSession={onOpenSession} />
      </PageContainer>

      <FolderPickerModal
        isOpen={isFolderPickerOpen}
        title={t('home.newProject.pickRoot')}
        initialPath={rootPath.trim().length > 0 ? rootPath.trim() : undefined}
        requireWritable={true}
        onBrowse={browseHandler}
        onCheckFolder={onCheckDirectory}
        onCreateFolder={createFolderHandler}
        onSelect={(selectedPath, suggestedName): void => {
          setRootPath(selectedPath);
          clearLocalFieldError('root_path');
          if (name.trim().length === 0 && suggestedName.trim().length > 0) {
            setName(suggestedName);
            clearLocalFieldError('name');
          }
          setIsFolderPickerOpen(false);
        }}
        onClose={(): void => {
          setIsFolderPickerOpen(false);
        }}
      />
    </div>
  );
}
