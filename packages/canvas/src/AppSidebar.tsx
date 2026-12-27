import { useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  FlowId,
  FlowSummary,
  Project,
  PluginSurfaceScope,
  ProjectId,
  Session,
  SessionStatus,
  TriggerConfig,
} from '@prometheon/contracts';
import { selectPluginSurfaces } from '@prometheon/contracts';
import {
  APP_PAGES,
  SIDEBAR_WIDTH_MAX_PX,
  SIDEBAR_WIDTH_MIN_PX,
  anySidebarItemArchived,
  createPlanMeterClient,
  createSpec002ApiClient,
  createSpec003ApiClient,
  projectRowSessions,
  sidebarListItems,
  useAgentRosterStore,
  useNavigationStore,
  usePluginsStore,
  useProjectStore,
  selectAttentionCount,
  useAttentionStore,
  useRunTelemetryStore,
  useSessionStore,
} from '@prometheon/domain';
import type { AppPage, PlanMeterClient, PluginsApiClient, RecoveryClient, Spec002ApiClient, Spec003ApiClient } from '@prometheon/domain';
import { Button, Dialog, DialogContent, StatusIndicator, Tooltip, TooltipContent, TooltipTrigger, useI18n } from '@prometheon/ui';
import type { MessageKey, StatusShape } from '@prometheon/ui';
import {
  Archive,
  BookA,
  BookOpen,
  Bot,
  ChevronDown,
  ChevronRight,
  Eye,
  Folder,
  FolderGit2,
  FolderPlus,
  GitBranch,
  HardDrive,
  Home,
  GitCompare,
  LayoutDashboard,
  OctagonX,
  PanelLeftClose,
  PanelLeftOpen,
  Pin,
  Puzzle,
  Search,
  Settings,
  Sparkles,
  Workflow,
  Zap,
  Gauge,
  Stethoscope,
} from 'lucide-react';
import { resolveApiBaseUrl } from './origin';
import { PlanMeterStrip } from './plans/PlanMeterStrip';
import { defaultPluginsClient, pluginRows, usePluginScopes } from './plugins/AgentPluginsSection';
import { PluginSurfaceView, createPluginHostApi } from './plugins/PluginSlotHost';
import { SidebarFooter } from './SidebarFooter';
import { FolderUnavailableNote } from './workspace/FolderUnavailableNote';
import { getPrimaryFolder, sortProjectsByRecency } from './workspace/shared';

export interface AppSidebarProps {
  readonly savedFlows: readonly FlowSummary[];
  readonly activeFlowId: FlowId;
  readonly onSelectFlow: (flowId: FlowId) => void;
  readonly onSelectWorkspaceProject?: (projectId: ProjectId | null) => void;
  readonly onOpenAgentLibrary?: () => void;
  readonly spec002Client?: Spec002ApiClient | undefined;
  /** Where Stop everything goes; by default the session store's client, else the daemon here. */
  readonly recoveryClient?: RecoveryClient | undefined;
  /** Reads which plugins are on in the open project, for the plugin pages listed. */
  readonly pluginsClient?: PluginsApiClient | undefined;
  /** The plan windows of the meter strip; by default the daemon here when a daemon client is given. */
  readonly planMeterClient?: PlanMeterClient | null | undefined;
  /** Reads an expanded project's triggers; by default the session store's client. */
  readonly triggersClient?: Pick<Spec003ApiClient, 'listProjectTriggers'> | undefined;
}

/** Below this many projects and flows together, the list is short enough to need no search. */
const SEARCH_FROM_ITEMS = 5;
/** Sessions an expanded project row shows before "Show all". */
const ROW_SESSIONS = 3;
const RESIZE_STEP_PX = 16;

const SESSION_SHAPE: Readonly<Record<SessionStatus, StatusShape>> = {
  Running: 'running',
  Pausing: 'idle',
  BetweenRounds: 'waiting',
  NeedsYou: 'blocked',
  BlockedNeedsYou: 'blocked',
  Paused: 'idle',
  Completed: 'done',
  Failed: 'failed',
  Stopped: 'skipped',
  StoppedAtLimit: 'stuck',
  Cancelled: 'skipped',
};

function PinToggle(props: { readonly pinned: boolean; readonly name: string; readonly testId: string; readonly onToggle: () => void }): ReactElement {
  const { t } = useI18n();
  const label = t(props.pinned ? 'shell.sidebar.unpin' : 'shell.sidebar.pin', { name: props.name });
  return (
    <button
      type="button" data-testid={props.testId} aria-pressed={props.pinned} aria-label={label} title={label} onClick={props.onToggle}
      className={props.pinned
        ? 'mt-1.5 inline-flex h-5 w-5 shrink-0 cursor-pointer items-center justify-center self-start rounded text-foreground transition-colors hover:bg-sidebar-accent'
        : 'mt-1.5 inline-flex h-5 w-5 shrink-0 cursor-pointer items-center justify-center self-start rounded text-muted-foreground opacity-0 transition-[opacity,color] group-hover:opacity-100 hover:bg-sidebar-accent hover:text-sidebar-accent-foreground focus-visible:opacity-100'}
    >
      <Pin className="h-3 w-3" aria-hidden="true" />
    </button>
  );
}

const ROW_LINK = 'flex h-6 w-full cursor-pointer items-center gap-2 rounded px-1.5 text-left text-[11px] text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground';

/** An expanded project row: its sessions (those still going on first) and its triggers. */
function ProjectRowDetail(props: {
  readonly project: Project;
  readonly sessions: readonly Session[];
  readonly triggers: readonly TriggerConfig[];
  readonly onOpenProject: (projectId: ProjectId) => void;
}): ReactElement {
  const { project, triggers, onOpenProject } = props;
  const { shown, total } = projectRowSessions(props.sessions, project.id, ROW_SESSIONS);
  const { t } = useI18n();
  return (
    <div data-testid={`sidebar-project-detail-${project.id}`} className="space-y-px pb-1 pl-6">
      {shown.map((session) => {
        const done = session.cards.filter((card) => card.column === 'Done').length;
        return (
          <button
            key={session.id} type="button" data-testid={`sidebar-session-${session.id}`}
            onClick={(): void => { useNavigationStore.getState().openSession(session.id); }} className={ROW_LINK}
          >
            <StatusIndicator shape={SESSION_SHAPE[session.status]} testId={`sidebar-session-status-${session.id}`} />
            <span className="min-w-0 flex-1 truncate">{session.title}</span>
            {session.cards.length > 0 ? (
              <span data-testid={`sidebar-session-cards-${session.id}`} aria-label={t('shell.sidebar.cardsDone', { done, total: session.cards.length })} className="shrink-0 tabular-nums text-muted-foreground/70">
                {`${String(done)}/${String(session.cards.length)}`}
              </span>
            ) : null}
          </button>
        );
      })}
      {total > shown.length ? (
        <button
          type="button" data-testid={`sidebar-project-show-all-${project.id}`} className={`${ROW_LINK} text-primary`}
          onClick={(): void => { useProjectStore.getState().setActiveTab('sessions'); onOpenProject(project.id); }}
        >
          {t('shell.sidebar.showAll', { count: total })}
        </button>
      ) : null}
      {triggers.map((trigger) => (
        <button
          key={trigger.id} type="button" data-testid={`sidebar-trigger-${trigger.id}`} data-enabled={trigger.enabled ? 'true' : 'false'}
          onClick={(): void => { useProjectStore.getState().focusTrigger(trigger.id); onOpenProject(project.id); }} className={ROW_LINK}
        >
          <Zap className={trigger.enabled ? 'h-3 w-3 shrink-0 text-status-accent' : 'h-3 w-3 shrink-0'} aria-hidden="true" />
          <span className="truncate">{trigger.name}</span>
        </button>
      ))}
      {total === 0 && triggers.length === 0 ? <p className="px-1.5 py-1 text-[11px] text-muted-foreground/70">{t('shell.sidebar.noSessions')}</p> : null}
    </div>
  );
}

const APP_SCOPE: PluginSurfaceScope = { kind: 'app' };

interface NavPageMeta {
  readonly label: MessageKey;
  readonly testId: string;
  readonly icon: ReactElement;
}

function getNavPageMeta(page: AppPage): NavPageMeta {
  switch (page) {
    case 'home':
      return {
        label: 'shell.page.home',
        testId: 'nav-item-home',
        icon: <Home className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'search':
      return {
        label: 'shell.page.search',
        testId: 'nav-item-search',
        icon: <Search className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'dashboard':
      return {
        label: 'shell.page.dashboard',
        testId: 'nav-item-dashboard',
        icon: (
          <LayoutDashboard className="h-4 w-4 shrink-0" aria-hidden="true" />
        ),
      };
    case 'watch':
      return {
        label: 'shell.page.watch',
        testId: 'nav-item-watch',
        icon: <Eye className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'agents':
      return {
        label: 'shell.page.agents',
        testId: 'nav-item-agents',
        icon: <Bot className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'library':
      return {
        label: 'shell.page.library',
        testId: 'nav-item-library',
        icon: <BookOpen className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'flows':
      return {
        label: 'shell.page.flows',
        testId: 'nav-item-flows',
        icon: <GitBranch className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'builder':
      return {
        label: 'shell.page.builder',
        testId: 'nav-item-builder',
        icon: <Sparkles className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'settings':
      return {
        label: 'shell.page.settings',
        testId: 'nav-item-settings',
        icon: <Settings className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'glossary':
      return {
        label: 'shell.page.glossary',
        testId: 'nav-item-glossary',
        icon: <BookA className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'plans':
      return {
        label: 'shell.page.plans',
        testId: 'nav-item-plans',
        icon: <Gauge className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'diagnostics':
      return {
        label: 'shell.page.diagnostics',
        testId: 'nav-item-diagnostics',
        icon: <Stethoscope className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'compare':
      return {
        label: 'shell.page.compare',
        testId: 'nav-item-compare',
        icon: <GitCompare className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    default:
      return page satisfies never;
  }
}

// Isolated subscriber so 30 Hz run telemetry never re-renders the sidebar navigation shell.
function WatchLiveIndicator(props: {
  readonly compact: boolean;
}): ReactElement | null {
  const isRunning = useRunTelemetryStore(
    (state) => state.runStatus === 'Running',
  );
  const { t } = useI18n();
  if (!isRunning) {
    return null;
  }
  return (
    <span
      data-testid="nav-watch-live-dot"
      aria-label={t('shell.sidebar.runActive')}
      className={
        props.compact
          ? 'absolute top-1.5 right-1.5 h-2 w-2 rounded-full bg-status-success animate-pulse ring-2 ring-sidebar'
          : 'ml-auto h-2 w-2 shrink-0 rounded-full bg-status-success animate-pulse'
      }
    />
  );
}

/** The sidebar's fold button: `[` folds the sidebar and leaves the focus here, as a click does. */
export const SIDEBAR_TOGGLE_ID = 'app-sidebar-toggle';

/** `[`: folds or opens the sidebar and puts the focus on its fold button. */
export function toggleSidebarFromKeyboard(): void {
  useNavigationStore.getState().toggleSidebar();
  document.getElementById(SIDEBAR_TOGGLE_ID)?.focus();
}

export function AppSidebar(props: AppSidebarProps): ReactElement {
  const {
    savedFlows,
    activeFlowId,
    onSelectFlow,
    onSelectWorkspaceProject,
    onOpenAgentLibrary,
    spec002Client,
    recoveryClient,
    pluginsClient,
  } = props;
  const { t } = useI18n();

  const activePage = useNavigationStore((state) => state.activePage);
  const sidebarCollapsed = useNavigationStore(
    (state) => state.sidebarCollapsed,
  );
  const projects = useProjectStore((state) => state.projects);
  const activeProjectId = useProjectStore((state) => state.activeProjectId);
  const allAgents = useAgentRosterStore((state) => state.agents);
  // One entry per page a plugin that is on declares; none with nothing installed. A page reads
  // the open project's data, so with a project open it is listed by that project's choice.
  const installedPlugins = usePluginsStore((state) => state.installed);
  const resolvedPluginsClient = useMemo<PluginsApiClient>(() => pluginsClient ?? defaultPluginsClient(), [pluginsClient]);
  // Without a daemon client (tests, an offline page) the strip reads nothing.
  const planMeterClient = useMemo<PlanMeterClient | null>(
    () => props.planMeterClient ?? (spec002Client === undefined ? null : createPlanMeterClient(resolveApiBaseUrl())),
    [props.planMeterClient, spec002Client],
  );
  const anyPluginPage = installedPlugins.some((e) => (e.manifest.contributes?.surfaces ?? []).some((s) => s.slot === 'app_page'));
  const pageProjectId = anyPluginPage ? activeProjectId : null;
  const { entries: projectPluginScopes } = usePluginScopes(resolvedPluginsClient, pageProjectId);
  const pluginPages = useMemo(
    () => selectPluginSurfaces(
      pageProjectId === null ? installedPlugins.map((entry) => ({ entry }))
        : pluginRows(installedPlugins, projectPluginScopes).map(({ entry, scope }) => ({ entry, effective: scope.effective })),
      'app_page', APP_SCOPE,
    ),
    [installedPlugins, pageProjectId, projectPluginScopes],
  );
  const pluginPagesLoading = pageProjectId !== null && projectPluginScopes === null;
  const [openPluginPage, setOpenPluginPage] = useState<{ readonly pluginId: string; readonly surfaceId: string } | null>(null);
  // A page belongs to the project it was opened in: switching project closes it, so it never
  // closes while the new project's answer loads and then reopens by itself.
  const [pageOpenedIn, setPageOpenedIn] = useState(activeProjectId);
  if (pageOpenedIn !== activeProjectId) {
    setPageOpenedIn(activeProjectId);
    setOpenPluginPage(null);
  }
  const shownPluginPage = pluginPages.find(
    (p) => p.entry.manifest.plugin_id === openPluginPage?.pluginId && p.surface.id === openPluginPage.surfaceId,
  );
  // A page whose plugin went off is closed, so turning the plugin on again does not reopen it.
  if (openPluginPage !== null && shownPluginPage === undefined && !pluginPagesLoading) setOpenPluginPage(null);
  const shownPluginId = shownPluginPage?.entry.manifest.plugin_id ?? null;
  const pluginPageHost = useMemo(
    () => (shownPluginId === null ? null : createPluginHostApi(resolveApiBaseUrl(), shownPluginId, activeProjectId, (surfaceId) => {
      setOpenPluginPage({ pluginId: shownPluginId, surfaceId });
    })),
    [shownPluginId, activeProjectId],
  );
  const resolvedSpec002Client = useMemo<Spec002ApiClient>(
    () => spec002Client ?? createSpec002ApiClient(resolveApiBaseUrl()),
    [spec002Client],
  );

  const sessionClient = useSessionStore((state) => state.client);
  const stopClient = useMemo<RecoveryClient>(
    () => recoveryClient ?? sessionClient ?? createSpec003ApiClient(resolveApiBaseUrl()),
    [recoveryClient, sessionClient],
  );
  const [stopping, setStopping] = useState<boolean>(false);
  const [stopError, setStopError] = useState<string | null>(null);
  // No confirmation: one click stops every session, cuts its runs and holds triggers back.
  const handleStopEverything = (): void => {
    setStopping(true);
    setStopError(null);
    void useSessionStore.getState().recoveryAction('emergency-stop', stopClient).then((error): void => {
      setStopping(false);
      setStopError(error);
    });
  };
  const stopHint = stopError !== null ? t('shell.sidebar.stopFailed', { error: stopError }) : t('shell.sidebar.stopHint');

  const attentionCount = useAttentionStore(selectAttentionCount);

  const sortedWorkspaceProjects = useMemo<readonly Project[]>(
    () => sortProjectsByRecency(projects),
    [projects],
  );

  const globalAgentCount = useMemo<number>(
    () =>
      allAgents.filter(
        (agent) => agent.project_id === undefined || agent.project_id === null,
      ).length,
    [allAgents],
  );

  const handleOpenWorkspaceProject = (projectId: ProjectId | null): void => {
    if (onSelectWorkspaceProject !== undefined) {
      onSelectWorkspaceProject(projectId);
      return;
    }
    void useProjectStore
      .getState()
      .selectProject(resolvedSpec002Client, projectId);
    useNavigationStore.getState().setActivePage('home');
  };

  const handleOpenGlobalAgentLibrary = (): void => {
    if (onOpenAgentLibrary !== undefined) {
      onOpenAgentLibrary();
      return;
    }
    useNavigationStore.getState().setActivePage('agents');
  };

  const [searchQuery, setSearchQuery] = useState<string>('');
  const sidebarWidthPx = useNavigationStore((state) => state.sidebarWidthPx);
  const pinnedProjectIds = useNavigationStore((state) => state.pinnedProjectIds);
  const pinnedFlowIds = useNavigationStore((state) => state.pinnedFlowIds);
  const expandedProjectIds = useNavigationStore((state) => state.expandedProjectIds);
  const showArchived = useNavigationStore((state) => state.showArchived);
  const sessions = useSessionStore((state) => state.sessions);
  const normalizedQuery = searchQuery.trim().toLowerCase();
  const shownProjects = sidebarListItems(sortedWorkspaceProjects, {
    query: normalizedQuery, showArchived, pinnedIds: pinnedProjectIds,
    searchText: (project) => `${project.root_path} ${project.description}`,
  });
  const shownFlows = sidebarListItems(savedFlows, { query: normalizedQuery, showArchived, pinnedIds: pinnedFlowIds });
  // No dead control: Show archived appears only once something listed is archived.
  const archivedListed = anySidebarItemArchived(projects) || anySidebarItemArchived(savedFlows);

  // A project's triggers are read once, when its row is first expanded (or was left expanded).
  const triggersClient = props.triggersClient ?? sessionClient;
  const [projectTriggers, setProjectTriggers] = useState<Readonly<Record<string, readonly TriggerConfig[]>>>({});
  const requestedTriggers = useRef<Set<string>>(new Set());
  useEffect((): void => {
    const client = triggersClient;
    if (client?.listProjectTriggers === undefined) return;
    for (const projectId of expandedProjectIds) {
      if (requestedTriggers.current.has(projectId)) continue;
      requestedTriggers.current.add(projectId);
      client.listProjectTriggers(projectId).then((triggers): void => {
        setProjectTriggers((prev) => ({ ...prev, [projectId]: triggers }));
      }, (): void => undefined);
    }
  }, [expandedProjectIds, triggersClient]);

  const drag = useRef<{ readonly startX: number; readonly startWidth: number } | null>(null);
  // A drag saves the width once, when it ends, not at every pointer move.
  const endDrag = (): void => {
    if (drag.current === null) return;
    drag.current = null;
    useNavigationStore.getState().setSidebarWidth(useNavigationStore.getState().sidebarWidthPx);
  };

  return (
    <aside
      data-testid="app-sidebar"
      data-collapsed={sidebarCollapsed ? 'true' : 'false'}
      className={
        sidebarCollapsed
          ? 'flex h-full w-14 shrink-0 flex-col border-r border-sidebar-border bg-sidebar text-sidebar-foreground select-none transition-[width] duration-150'
          : 'relative flex h-full shrink-0 flex-col border-r border-sidebar-border bg-sidebar text-sidebar-foreground select-none'
      }
      {...(sidebarCollapsed ? {} : { style: { width: `${String(sidebarWidthPx)}px` } })}
    >
      {sidebarCollapsed ? null : (
        <div
          role="separator" aria-orientation="vertical" aria-label={t('shell.sidebar.width')} tabIndex={0} data-testid="sidebar-resize-handle"
          aria-valuemin={SIDEBAR_WIDTH_MIN_PX} aria-valuemax={SIDEBAR_WIDTH_MAX_PX} aria-valuenow={sidebarWidthPx}
          onPointerDown={(event): void => {
            drag.current = { startX: event.clientX, startWidth: sidebarWidthPx };
            event.currentTarget.setPointerCapture?.(event.pointerId);
          }}
          onPointerMove={(event): void => {
            const start = drag.current;
            if (start !== null) useNavigationStore.getState().setSidebarWidth(start.startWidth + event.clientX - start.startX, false);
          }}
          onPointerUp={endDrag}
          onPointerCancel={endDrag}
          onKeyDown={(event): void => {
            const step = event.key === 'ArrowRight' ? RESIZE_STEP_PX : event.key === 'ArrowLeft' ? -RESIZE_STEP_PX : 0;
            if (step === 0) return;
            event.preventDefault();
            useNavigationStore.getState().setSidebarWidth(sidebarWidthPx + step);
          }}
          className="absolute inset-y-0 -right-1 z-10 w-2 cursor-col-resize transition-colors hover:bg-ring/20 focus-visible:bg-ring/40 focus-visible:outline-none"
        />
      )}
      {/* Top Header */}
      <div
        className={
          sidebarCollapsed
            ? 'flex h-12 shrink-0 items-center justify-center px-2'
            : 'flex h-12 shrink-0 items-center justify-between pr-2 pl-3'
        }
      >
        {!sidebarCollapsed ? (
          <div className="flex min-w-0 items-center gap-2">
            <span
              aria-hidden="true"
              className="flex h-6 w-6 shrink-0 items-center justify-center rounded-md bg-primary-solid text-primary-solid-foreground shadow-primary"
            >
              <Workflow className="h-3.5 w-3.5" />
            </span>
            <span className="truncate text-[13px] font-semibold tracking-tight text-sidebar-foreground">
              Prometheon
            </span>
          </div>
        ) : null}

        <button
          type="button"
          id={SIDEBAR_TOGGLE_ID}
          data-testid="sidebar-toggle"
          aria-label={t(sidebarCollapsed ? 'shell.sidebar.expand' : 'shell.sidebar.collapse')}
          title={t(sidebarCollapsed ? 'shell.sidebar.expand' : 'shell.sidebar.collapse')}
          onClick={(): void => {
            useNavigationStore.getState().toggleSidebar();
          }}
          className="inline-flex h-7 w-7 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
        >
          {sidebarCollapsed ? (
            <PanelLeftOpen className="h-4 w-4" aria-hidden="true" />
          ) : (
            <PanelLeftClose className="h-4 w-4" aria-hidden="true" />
          )}
        </button>
      </div>

      {/* Primary Navigation */}
      <nav aria-label={t('shell.sidebar.primary')} className="shrink-0 space-y-px px-2 pt-1 pb-2">
        {APP_PAGES.map((page) => {
          const meta = getNavPageMeta(page);
          const isActive = activePage === page;
          const ariaCurrent: 'page' | undefined = isActive ? 'page' : undefined;

          return (
            <button
              key={page}
              type="button"
              data-testid={meta.testId}
              title={t(meta.label)}
              onClick={(): void => {
                useNavigationStore.getState().setActivePage(page);
                if (
                  page === 'home' &&
                  useNavigationStore.getState().activePage === 'home'
                ) {
                  handleOpenWorkspaceProject(null);
                }
              }}
              className={
                sidebarCollapsed
                  ? isActive
                    ? 'relative flex h-8 w-full cursor-pointer items-center justify-center rounded-md bg-primary/14 text-primary transition-colors'
                    : 'relative flex h-8 w-full cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground'
                  : isActive
                    ? 'relative flex h-8 w-full cursor-pointer items-center gap-2.5 rounded-md bg-primary/14 px-2.5 text-[13px] font-medium text-foreground transition-colors [&>svg]:text-primary'
                    : 'relative flex h-8 w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 text-[13px] text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground'
              }
              {...(ariaCurrent !== undefined
                ? { 'aria-current': ariaCurrent }
                : {})}
            >
              {meta.icon}
              {!sidebarCollapsed ? (
                <span className="truncate">{t(meta.label)}</span>
              ) : null}
              {page === 'home' && attentionCount > 0 ? (
                sidebarCollapsed ? (
                  <span
                    data-testid="nav-home-attention-count"
                    aria-label={t('shell.sidebar.needYou', { count: attentionCount })}
                    className="absolute top-1.5 right-1.5 h-2 w-2 rounded-full bg-status-warning ring-2 ring-sidebar"
                  />
                ) : (
                  <span
                    data-testid="nav-home-attention-count"
                    className="ml-auto rounded-full bg-status-warning/16 px-1.5 py-0.5 text-[10px] leading-none font-medium tabular-nums text-status-warning"
                  >
                    {String(attentionCount)}
                  </span>
                )
              ) : null}
              {page === 'watch' ? (
                <WatchLiveIndicator compact={sidebarCollapsed} />
              ) : null}
            </button>
          );
        })}
        {pluginPages.map(({ entry, surface }) => (
          <button
            key={`${entry.manifest.plugin_id}/${surface.id}`}
            type="button"
            data-testid={`nav-item-plugin-${entry.manifest.plugin_id}-${surface.id}`}
            title={surface.title}
            onClick={(): void => { setOpenPluginPage({ pluginId: entry.manifest.plugin_id, surfaceId: surface.id }); }}
            className={
              sidebarCollapsed
                ? 'relative flex h-8 w-full cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground'
                : 'relative flex h-8 w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 text-[13px] text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground'
            }
          >
            <Puzzle className="h-4 w-4 shrink-0" aria-hidden="true" />
            {!sidebarCollapsed ? <span className="truncate">{surface.title}</span> : null}
          </button>
        ))}
      </nav>

      {/* One project list: each row opens its project, and expands to its sessions and triggers; flows below. */}
      <section
        data-testid="workspace-project-switcher"
        aria-label={t('shell.sidebar.projectsAndFlows')}
        className="flex min-h-0 flex-1 flex-col"
      >
        {sidebarCollapsed ? (
          <div className="flex flex-col items-center px-2">
            <button
              type="button"
              data-testid="projects-expand-button"
              aria-label={t('shell.sidebar.expandToBrowse')}
              title={t('shell.sidebar.projects')}
              onClick={(): void => {
                useNavigationStore.getState().setSidebarCollapsed(false);
              }}
              className="flex h-8 w-full cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground"
            >
              <Folder className="h-4 w-4" aria-hidden="true" />
            </button>
          </div>
        ) : (
          <div className="prometheon-sidebar-scroll min-h-0 flex-1 space-y-px overflow-y-auto px-2 pt-3 pb-3">
            <div className="flex h-6 items-center justify-between pr-0.5 pl-2.5">
              <span className="text-[11px] font-medium text-muted-foreground/80">{t('shell.sidebar.projects')}</span>
              <button
                type="button"
                data-testid="sidebar-all-workspaces-button"
                title={t('shell.sidebar.openFolderTitle')}
                onClick={(): void => {
                  handleOpenWorkspaceProject(null);
                }}
                aria-label={t('shell.sidebar.openFolderLabel')}
                className="inline-flex h-6 w-6 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground"
              >
                <FolderPlus className="h-3.5 w-3.5" aria-hidden="true" />
              </button>
            </div>

            {projects.length + savedFlows.length > SEARCH_FROM_ITEMS ? (
              <div className="relative flex items-center px-0.5 pb-1">
                <Search className="pointer-events-none absolute left-2.5 h-3 w-3 text-muted-foreground" aria-hidden="true" />
                <input
                  type="text"
                  data-testid="sidebar-search-input"
                  aria-label={t('shell.sidebar.search')}
                  value={searchQuery}
                  onChange={(event): void => {
                    setSearchQuery(event.target.value);
                  }}
                  placeholder={t('shell.sidebar.search')}
                  className="h-7 w-full rounded-md border border-input bg-field pr-2 pl-6 text-[11px] text-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
                />
              </div>
            ) : null}

            {projects.length === 0 ? (
              <button
                type="button"
                data-testid="sidebar-open-folder-button"
                onClick={(): void => {
                  handleOpenWorkspaceProject(null);
                }}
                className="flex h-8 w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 text-left text-[13px] text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground"
              >
                <FolderPlus className="h-4 w-4 shrink-0" aria-hidden="true" />
                <span className="truncate">{t('shell.sidebar.openFolder')}</span>
              </button>
            ) : null}
            {shownProjects.map((workspaceProject) => {
              const primaryFolder = getPrimaryFolder(workspaceProject);
              const gitBranch = primaryFolder?.git_branch ?? null;
              const hasGitBranch =
                gitBranch !== null && gitBranch.trim().length > 0;
              const isWorkspaceActive =
                activePage === 'home' &&
                activeProjectId === workspaceProject.id;
              const expanded = expandedProjectIds.includes(workspaceProject.id);

              return (
                <div key={workspaceProject.id} data-archived={workspaceProject.archived_at_utc_ms != null ? 'true' : 'false'}>
                  <div className="group flex items-start gap-0.5">
                    <button
                      type="button"
                      data-testid={`sidebar-project-expand-${workspaceProject.id}`}
                      aria-expanded={expanded}
                      aria-label={t(expanded ? 'shell.sidebar.hideSessions' : 'shell.sidebar.showSessions', { name: workspaceProject.name })}
                      onClick={(): void => {
                        useNavigationStore.getState().toggleExpandedProject(workspaceProject.id);
                      }}
                      className="mt-1.5 inline-flex h-5 w-5 shrink-0 cursor-pointer items-center justify-center rounded text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground"
                    >
                      {expanded ? <ChevronDown className="h-3.5 w-3.5" aria-hidden="true" /> : <ChevronRight className="h-3.5 w-3.5" aria-hidden="true" />}
                    </button>
                    <button
                      type="button"
                      data-testid={`workspace-switcher-item-${workspaceProject.id}`}
                      data-active={isWorkspaceActive ? 'true' : 'false'}
                      data-available={
                        workspaceProject.available === false ? 'false' : 'true'
                      }
                      onClick={(): void => {
                        handleOpenWorkspaceProject(workspaceProject.id);
                      }}
                      className={
                        isWorkspaceActive
                          ? 'flex min-w-0 flex-1 cursor-pointer flex-col gap-0.5 rounded-md bg-primary/14 px-1.5 py-1.5 text-left transition-colors'
                          : 'flex min-w-0 flex-1 cursor-pointer flex-col gap-0.5 rounded-md px-1.5 py-1.5 text-left transition-colors hover:bg-sidebar-accent'
                      }
                    >
                      <div className="flex min-w-0 items-center justify-between gap-1.5">
                        <span className="inline-flex min-w-0 items-center gap-2">
                          <FolderGit2
                            className={
                              isWorkspaceActive
                                ? 'h-4 w-4 shrink-0 text-primary'
                                : 'h-4 w-4 shrink-0 text-muted-foreground'
                            }
                            aria-hidden="true"
                          />
                          <span className={workspaceProject.archived_at_utc_ms != null ? 'truncate text-[13px] font-medium text-muted-foreground' : 'truncate text-[13px] font-medium text-sidebar-foreground'}>
                            {workspaceProject.name}
                          </span>
                        </span>

                        <span
                          data-testid={`workspace-switcher-git-${workspaceProject.id}`}
                          className={
                            hasGitBranch
                              ? 'inline-flex shrink-0 items-center gap-1 font-mono text-[10px] text-muted-foreground'
                              : 'inline-flex shrink-0 items-center gap-1 font-mono text-[10px] text-muted-foreground/70'
                          }
                        >
                          {hasGitBranch ? (
                            <>
                              <GitBranch
                                className="h-2.5 w-2.5 shrink-0"
                                aria-hidden="true"
                              />
                              <span className="max-w-[72px] truncate">
                                {gitBranch}
                              </span>
                            </>
                          ) : (
                            <>
                              <HardDrive
                                className="h-2.5 w-2.5 shrink-0"
                                aria-hidden="true"
                              />
                              <span>{t('shell.sidebar.nonGit')}</span>
                            </>
                          )}
                        </span>
                      </div>

                      <span
                        data-testid={`workspace-switcher-root-${workspaceProject.id}`}
                        title={workspaceProject.root_path}
                        className="block max-w-full truncate pl-6 font-mono text-[10px] text-muted-foreground/70"
                      >
                        {workspaceProject.root_path}
                      </span>
                      {workspaceProject.available === false ? (
                        <FolderUnavailableNote
                          testId={`workspace-switcher-unavailable-${workspaceProject.id}`}
                          className="block truncate pl-6"
                        />
                      ) : null}
                    </button>
                    <PinToggle
                      pinned={pinnedProjectIds.includes(workspaceProject.id)} name={workspaceProject.name}
                      testId={`sidebar-pin-project-${workspaceProject.id}`}
                      onToggle={(): void => { useNavigationStore.getState().togglePinnedProject(workspaceProject.id); }}
                    />
                  </div>
                  {expanded ? (
                    <ProjectRowDetail
                      project={workspaceProject}
                      sessions={sessions}
                      triggers={projectTriggers[workspaceProject.id] ?? []}
                      onOpenProject={handleOpenWorkspaceProject}
                    />
                  ) : null}
                </div>
              );
            })}
            {projects.length > 0 && shownProjects.length === 0 && normalizedQuery.length > 0 ? (
              <p className="px-2.5 py-1.5 text-[11px] text-muted-foreground">{t('shell.sidebar.noMatch', { query: searchQuery.trim() })}</p>
            ) : null}

            <button
              type="button"
              data-testid="sidebar-global-agent-library"
              onClick={handleOpenGlobalAgentLibrary}
              className={
                activePage === 'agents'
                  ? 'flex h-8 w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 text-[13px] text-sidebar-foreground transition-colors hover:bg-sidebar-accent'
                  : 'flex h-8 w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 text-[13px] text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground'
              }
            >
              <Bot className="h-4 w-4 shrink-0" aria-hidden="true" />
              <span className="truncate">{t('shell.sidebar.agentLibrary')}</span>
              <span
                data-testid="sidebar-global-agent-count"
                className="ml-auto text-[11px] leading-none tabular-nums text-muted-foreground/70"
              >
                {String(globalAgentCount)}
              </span>
            </button>

            {shownFlows.length > 0 ? (
              <div className="flex h-6 items-center pt-3 pl-2.5 text-[11px] font-medium text-muted-foreground/80">{t('shell.page.flows')}</div>
            ) : null}
            {shownFlows.map((flow) => (
              <div key={flow.id} data-archived={flow.archived_at_utc_ms != null ? 'true' : 'false'} className="group flex items-center gap-0.5">
                <button
                  type="button"
                  data-testid={`sidebar-flow-${flow.id}`}
                  onClick={(): void => {
                    onSelectFlow(flow.id);
                  }}
                  className={
                    activePage === 'flows' && flow.id === activeFlowId
                      ? 'flex h-7 min-w-0 flex-1 cursor-pointer items-center gap-2 rounded-md bg-primary/14 px-2.5 text-left text-[12px] font-medium text-foreground'
                      : 'flex h-7 min-w-0 flex-1 cursor-pointer items-center gap-2 rounded-md px-2.5 text-left text-[12px] text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground'
                  }
                >
                  <GitBranch className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                  <span className="truncate">{flow.name}</span>
                </button>
                <PinToggle
                  pinned={pinnedFlowIds.includes(flow.id)} name={flow.name} testId={`sidebar-pin-flow-${flow.id}`}
                  onToggle={(): void => { useNavigationStore.getState().togglePinnedFlow(flow.id); }}
                />
              </div>
            ))}

            {archivedListed ? (
              <button
                type="button"
                data-testid="sidebar-show-archived"
                aria-pressed={showArchived}
                onClick={(): void => { useNavigationStore.getState().setShowArchived(!showArchived); }}
                className="mt-2 flex h-7 w-full cursor-pointer items-center gap-2 rounded-md px-2.5 text-left text-[11px] text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground"
              >
                <Archive className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                {t(showArchived ? 'shell.sidebar.hideArchived' : 'shell.sidebar.showArchived')}
              </button>
            ) : null}
          </div>
        )}
      </section>

      <PlanMeterStrip client={planMeterClient} compact={sidebarCollapsed} />

      {/* Sidebar footer: Stop everything, the local server, Plans, Help, Theme and Settings */}
      {/* Always present, so a failed stop is announced with the sidebar collapsed too. */}
      <p
        role="alert" data-testid="sidebar-stop-everything-error"
        className={sidebarCollapsed || stopError === null ? 'sr-only' : 'shrink-0 px-3 pt-1 text-xs text-status-error'}
      >
        {stopError !== null ? stopHint : ''}
      </p>
      <SidebarFooter compact={sidebarCollapsed}>
        <Tooltip>
          <TooltipTrigger>
            <Button
              type="button" variant="ghost" size="icon" testId="sidebar-stop-everything"
              ariaLabel={t('shell.sidebar.stopEverything')} ariaBusy={stopping} disabled={stopping} onClick={handleStopEverything}
              className="relative text-status-error hover:bg-status-error/12 hover:text-status-error"
            >
              <OctagonX aria-hidden="true" />
              {sidebarCollapsed && stopError !== null ? (
                <span data-testid="sidebar-stop-everything-error-dot" aria-hidden="true" className="absolute right-1 top-1 size-1.5 rounded-full bg-status-error" />
              ) : null}
            </Button>
          </TooltipTrigger>
          <TooltipContent side="top">{stopping ? t('shell.sidebar.stopping') : stopError !== null ? stopHint : t('shell.sidebar.stopEverythingHint', { hint: stopHint })}</TooltipContent>
        </Tooltip>
      </SidebarFooter>

      <Dialog open={shownPluginPage !== undefined} onOpenChange={(open): void => { if (!open) setOpenPluginPage(null); }}>
        <DialogContent ariaLabel={shownPluginPage?.surface.title ?? t('shell.sidebar.pluginPage')} className="max-w-4xl overflow-y-auto p-6" testId="plugin-page">
          {shownPluginPage !== undefined && pluginPageHost !== null ? (
            <PluginSurfaceView selected={shownPluginPage} scope={APP_SCOPE} host={pluginPageHost} unavailable={activeProjectId === null ? t('shell.sidebar.pluginNeedsProject') : null} />
          ) : null}
        </DialogContent>
      </Dialog>
    </aside>
  );
}
