import { useMemo, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import type {
  BrowseDirectoryResponse,
  FlowId,
  FlowSummary,
  Project,
  PluginSurfaceScope,
  ProjectId,
} from '@prometheon/contracts';
import { selectPluginSurfaces } from '@prometheon/contracts';
import {
  APP_PAGES,
  createPlanMeterClient,
  createSpec002ApiClient,
  createSpec003ApiClient,
  useAgentRosterStore,
  useNavigationStore,
  usePluginsStore,
  useProjectStore,
  selectAttentionCount,
  useAttentionStore,
  useRunTelemetryStore,
  useSessionStore,
} from '@prometheon/domain';
import type { AppPage, PlanMeterClient, PluginsApiClient, RecoveryClient, Spec002ApiClient } from '@prometheon/domain';
import { Button, Dialog, DialogContent, FolderPickerModal, ThemeToggle, Tooltip, TooltipContent, TooltipTrigger } from '@prometheon/ui';
import {
  BookOpen,
  Bot,
  ChevronDown,
  ChevronRight,
  Eye,
  Folder,
  FolderGit2,
  FolderOpen,
  FolderPlus,
  GitBranch,
  HardDrive,
  Home,
  GitCompare,
  LayoutDashboard,
  OctagonX,
  PanelLeftClose,
  PanelLeftOpen,
  Plus,
  Puzzle,
  Search,
  Settings,
  Sparkles,
  Trash2,
  Workflow,
  X,
  Gauge,
  Stethoscope,
} from 'lucide-react';
import { resolveApiBaseUrl } from './origin';
import { PlanMeterStrip } from './plans/PlanMeterStrip';
import { defaultPluginsClient, pluginRows, usePluginScopes } from './plugins/AgentPluginsSection';
import { PluginSurfaceView, createPluginHostApi } from './plugins/PluginSlotHost';
import { FolderUnavailableNote } from './workspace/FolderUnavailableNote';
import { getPrimaryFolder, sortProjectsByRecency } from './workspace/shared';

export interface AppSidebarProps {
  readonly savedFlows: readonly FlowSummary[];
  readonly activeFlowId: FlowId;
  readonly onSelectFlow: (flowId: FlowId) => void;
  readonly onCreateNewFlowForProject: (project: Project) => void;
  readonly onApplyProjectRepo: (project: Project) => void;
  readonly onSelectWorkspaceProject?: (projectId: ProjectId | null) => void;
  readonly onOpenAgentLibrary?: () => void;
  readonly spec002Client?: Spec002ApiClient | undefined;
  /** Where Stop everything goes; by default the session store's client, else the daemon here. */
  readonly recoveryClient?: RecoveryClient | undefined;
  /** Reads which plugins are on in the open project, for the plugin pages listed. */
  readonly pluginsClient?: PluginsApiClient | undefined;
  /** The plan windows of the meter strip; by default the daemon here when a daemon client is given. */
  readonly planMeterClient?: PlanMeterClient | null | undefined;
  readonly onBrowseDirectory?:
    | ((
        path?: string,
        includeHidden?: boolean,
      ) => Promise<BrowseDirectoryResponse>)
    | undefined;
  readonly onCreateDirectory?:
    | ((parentPath: string, name: string) => Promise<BrowseDirectoryResponse>)
    | undefined;
}

const APP_SCOPE: PluginSurfaceScope = { kind: 'app' };

interface NavPageMeta {
  readonly label: string;
  readonly testId: string;
  readonly icon: ReactElement;
}

function getNavPageMeta(page: AppPage): NavPageMeta {
  switch (page) {
    case 'home':
      return {
        label: 'Home',
        testId: 'nav-item-home',
        icon: <Home className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'search':
      return {
        label: 'Search',
        testId: 'nav-item-search',
        icon: <Search className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'dashboard':
      return {
        label: 'Dashboard',
        testId: 'nav-item-dashboard',
        icon: (
          <LayoutDashboard className="h-4 w-4 shrink-0" aria-hidden="true" />
        ),
      };
    case 'watch':
      return {
        label: 'Watch',
        testId: 'nav-item-watch',
        icon: <Eye className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'agents':
      return {
        label: 'Agents',
        testId: 'nav-item-agents',
        icon: <Bot className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'library':
      return {
        label: 'Library',
        testId: 'nav-item-library',
        icon: <BookOpen className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'flows':
      return {
        label: 'Flows',
        testId: 'nav-item-flows',
        icon: <GitBranch className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'builder':
      return {
        label: 'Builder',
        testId: 'nav-item-builder',
        icon: <Sparkles className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'settings':
      return {
        label: 'Settings',
        testId: 'nav-item-settings',
        icon: <Settings className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'plans':
      return {
        label: 'Plans',
        testId: 'nav-item-plans',
        icon: <Gauge className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'diagnostics':
      return {
        label: 'Diagnostics',
        testId: 'nav-item-diagnostics',
        icon: <Stethoscope className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'compare':
      return {
        label: 'Compare sessions',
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
  if (!isRunning) {
    return null;
  }
  return (
    <span
      data-testid="nav-watch-live-dot"
      aria-label="Run active"
      className={
        props.compact
          ? 'absolute top-1.5 right-1.5 h-2 w-2 rounded-full bg-status-success animate-pulse ring-2 ring-sidebar'
          : 'ml-auto h-2 w-2 shrink-0 rounded-full bg-status-success animate-pulse'
      }
    />
  );
}

export function AppSidebar(props: AppSidebarProps): ReactElement {
  const {
    savedFlows,
    activeFlowId,
    onSelectFlow,
    onCreateNewFlowForProject,
    onApplyProjectRepo,
    onSelectWorkspaceProject,
    onOpenAgentLibrary,
    spec002Client,
    recoveryClient,
    pluginsClient,
    onBrowseDirectory,
    onCreateDirectory,
  } = props;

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
  const stopHint = stopError !== null ? `Could not stop everything: ${stopError}` : 'Pause every session, cut its runs and hold triggers back';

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
  const [isAddingProject, setIsAddingProject] = useState<boolean>(false);
  const [isFolderPickerOpen, setIsFolderPickerOpen] = useState<boolean>(false);
  const [projectName, setProjectName] = useState<string>('');
  const [projectRepoPath, setProjectRepoPath] = useState<string>('');
  const [projectDescription, setProjectDescription] = useState<string>('');
  const [formError, setFormError] = useState<string | null>(null);

  const normalizedQuery =
    projects.length > 1 ? searchQuery.trim().toLowerCase() : '';
  const filteredProjects =
    normalizedQuery.length === 0
      ? projects
      : projects.filter(
          (project) =>
            project.name.toLowerCase().includes(normalizedQuery) ||
            project.root_path.toLowerCase().includes(normalizedQuery) ||
            project.description.toLowerCase().includes(normalizedQuery),
        );

  const handleToggleAddProject = (): void => {
    setIsAddingProject((prev) => !prev);
    setFormError(null);
  };

  const handleCancelAddProject = (): void => {
    setIsAddingProject(false);
    setProjectName('');
    setProjectRepoPath('');
    setProjectDescription('');
    setFormError(null);
  };

  const handleAddProjectSubmit = async (
    event: FormEvent<HTMLFormElement>,
  ): Promise<void> => {
    event.preventDefault();
    const trimmedName = projectName.trim();
    const trimmedPath = projectRepoPath.trim();
    const trimmedDesc = projectDescription.trim();

    if (trimmedName.length === 0) {
      setFormError('Project name is required.');
      return;
    }
    if (trimmedPath.length === 0) {
      setFormError('Local Git repository path is required.');
      return;
    }

    const created = await useProjectStore
      .getState()
      .createProject(resolvedSpec002Client, {
        name: trimmedName,
        description: trimmedDesc,
        root_path: trimmedPath,
      });
    if (created === null) {
      setFormError(
        useProjectStore.getState().errorMessage ?? 'Failed to add project.',
      );
      return;
    }
    setProjectName('');
    setProjectRepoPath('');
    setProjectDescription('');
    setFormError(null);
    setIsAddingProject(false);
  };

  const browseHandler = useMemo(
    () =>
      onBrowseDirectory ??
      ((): Promise<BrowseDirectoryResponse> =>
        Promise.reject(
          new Error(
            'Unable to reach the local daemon to browse folders. Start the daemon or enter a folder path directly.',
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

  return (
    <aside
      data-testid="app-sidebar"
      data-collapsed={sidebarCollapsed ? 'true' : 'false'}
      className={
        sidebarCollapsed
          ? 'flex h-full w-14 shrink-0 flex-col border-r border-sidebar-border bg-sidebar text-sidebar-foreground select-none transition-[width] duration-150'
          : 'flex h-full w-60 shrink-0 flex-col border-r border-sidebar-border bg-sidebar text-sidebar-foreground select-none transition-[width] duration-150'
      }
    >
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
          data-testid="sidebar-toggle"
          aria-label={sidebarCollapsed ? 'Expand sidebar' : 'Collapse sidebar'}
          title={sidebarCollapsed ? 'Expand sidebar' : 'Collapse sidebar'}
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
      <nav aria-label="Primary navigation" className="shrink-0 space-y-px px-2 pt-1 pb-2">
        {APP_PAGES.map((page) => {
          const meta = getNavPageMeta(page);
          const isActive = activePage === page;
          const ariaCurrent: 'page' | undefined = isActive ? 'page' : undefined;

          return (
            <button
              key={page}
              type="button"
              data-testid={meta.testId}
              title={meta.label}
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
                <span className="truncate">{meta.label}</span>
              ) : null}
              {page === 'home' && attentionCount > 0 ? (
                sidebarCollapsed ? (
                  <span
                    data-testid="nav-home-attention-count"
                    aria-label={`${String(attentionCount)} items need you`}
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

      {/* Folder-Backed Project Switcher & Global Agent Library Shortcut */}
      <section
        data-testid="workspace-project-switcher"
        aria-label="Folder-backed project switcher"
        className={
          sidebarCollapsed
            ? 'hidden'
            : 'shrink-0 space-y-1 px-2 pt-3 pb-2'
        }
      >
        {sidebarCollapsed ? null : (
          <>
            <div className="flex h-6 items-center justify-between pr-0.5 pl-2.5">
              <span className="text-[11px] font-medium text-muted-foreground/80">
                Workspaces
              </span>
              <button
                type="button"
                data-testid="sidebar-all-workspaces-button"
                title="Open Folder / All Project Workspaces"
                onClick={(): void => {
                  handleOpenWorkspaceProject(null);
                }}
                aria-label="Open folder or browse all project workspaces"
                className="inline-flex h-6 w-6 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground"
              >
                <FolderPlus className="h-3.5 w-3.5" aria-hidden="true" />
              </button>
            </div>

            {sortedWorkspaceProjects.length === 0 ? (
              <button
                type="button"
                data-testid="sidebar-open-folder-button"
                onClick={(): void => {
                  handleOpenWorkspaceProject(null);
                }}
                className="flex h-8 w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 text-left text-[13px] text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground"
              >
                <FolderPlus className="h-4 w-4 shrink-0" aria-hidden="true" />
                <span className="truncate">Open a folder…</span>
              </button>
            ) : (
              <div className="prometheon-sidebar-scroll max-h-44 space-y-px overflow-y-auto">
                {sortedWorkspaceProjects.map((workspaceProject) => {
                  const primaryFolder = getPrimaryFolder(workspaceProject);
                  const gitBranch = primaryFolder?.git_branch ?? null;
                  const hasGitBranch =
                    gitBranch !== null && gitBranch.trim().length > 0;
                  const isWorkspaceActive =
                    activePage === 'home' &&
                    activeProjectId === workspaceProject.id;

                  return (
                    <button
                      key={workspaceProject.id}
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
                          ? 'flex w-full cursor-pointer flex-col gap-0.5 rounded-md bg-primary/14 px-2.5 py-1.5 text-left transition-colors'
                          : 'flex w-full cursor-pointer flex-col gap-0.5 rounded-md px-2.5 py-1.5 text-left transition-colors hover:bg-sidebar-accent'
                      }
                    >
                      <div className="flex min-w-0 items-center justify-between gap-1.5">
                        <span className="inline-flex min-w-0 items-center gap-2.5">
                          <FolderGit2
                            className={
                              isWorkspaceActive
                                ? 'h-4 w-4 shrink-0 text-primary'
                                : 'h-4 w-4 shrink-0 text-muted-foreground'
                            }
                            aria-hidden="true"
                          />
                          <span className="truncate text-[13px] font-medium text-sidebar-foreground">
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
                              <span>Non-Git</span>
                            </>
                          )}
                        </span>
                      </div>

                      <span
                        data-testid={`workspace-switcher-root-${workspaceProject.id}`}
                        title={workspaceProject.root_path}
                        className="block max-w-full truncate pl-[26px] font-mono text-[10px] text-muted-foreground/70"
                      >
                        {workspaceProject.root_path}
                      </span>
                      {workspaceProject.available === false ? (
                        <FolderUnavailableNote
                          testId={`workspace-switcher-unavailable-${workspaceProject.id}`}
                          className="block truncate pl-[26px]"
                        />
                      ) : null}
                    </button>
                  );
                })}
              </div>
            )}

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
              <span className="truncate">Global agent library</span>
              <span
                data-testid="sidebar-global-agent-count"
                className="ml-auto text-[11px] leading-none tabular-nums text-muted-foreground/70"
              >
                {String(globalAgentCount)}
              </span>
            </button>
          </>
        )}
      </section>

      {/* Projects Browser */}
      <section
        data-testid="projects-browser"
        aria-label="Projects browser"
        className="flex min-h-0 flex-1 flex-col"
      >
        {sidebarCollapsed ? (
          <div className="flex flex-col items-center px-2">
            <button
              type="button"
              data-testid="projects-expand-button"
              aria-label="Expand sidebar to browse projects"
              title="Projects"
              onClick={(): void => {
                useNavigationStore.getState().setSidebarCollapsed(false);
              }}
              className="flex h-8 w-full cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground"
            >
              <Folder className="h-4 w-4" aria-hidden="true" />
            </button>
          </div>
        ) : (
          <>
            <div className="flex h-6 shrink-0 items-center justify-between pr-2.5 pl-[18px] mt-3 mb-1">
              <span className="text-[11px] font-medium text-muted-foreground/80">
                Projects
              </span>
              <button
                type="button"
                data-testid="projects-add-toggle"
                title="Add local Git project"
                aria-label="Add local Git project"
                onClick={handleToggleAddProject}
                className="inline-flex h-6 w-6 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground"
              >
                {isAddingProject ? (
                  <X className="h-3.5 w-3.5" aria-hidden="true" />
                ) : (
                  <Plus className="h-3.5 w-3.5" aria-hidden="true" />
                )}
              </button>
            </div>

            {projects.length > 1 ? (
              <div className="shrink-0 px-2.5 pb-2">
                <div className="relative flex items-center">
                  <Search
                    className="pointer-events-none absolute left-2 h-3 w-3 text-muted-foreground"
                    aria-hidden="true"
                  />
                  <input
                    type="text"
                    data-testid="projects-search-input"
                    aria-label="Filter projects"
                    value={searchQuery}
                    onChange={(event): void => {
                      setSearchQuery(event.target.value);
                    }}
                    placeholder="Filter projects..."
                    className="h-7 w-full rounded-md border border-input bg-field pr-2 pl-6 text-[11px] text-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
                  />
                </div>
              </div>
            ) : null}

            {isAddingProject ? (
              <form
                data-testid="project-add-form"
                onSubmit={(event): void => {
                  void handleAddProjectSubmit(event);
                }}
                className="mx-2 mb-2 shrink-0 space-y-2 rounded-lg bg-card p-2.5 shadow-card"
              >
                <div className="space-y-1">
                  <label
                    htmlFor="sidebar-project-name"
                    className="block text-[11px] font-medium text-muted-foreground"
                  >
                    Project Name
                  </label>
                  <input
                    id="sidebar-project-name"
                    type="text"
                    data-testid="project-name-input"
                    value={projectName}
                    onChange={(event): void => {
                      setProjectName(event.target.value);
                      if (formError !== null) {
                        setFormError(null);
                      }
                    }}
                    placeholder="e.g. Prometheon Core"
                    className="h-7 w-full rounded-md border border-input bg-field px-2 text-xs text-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
                  />
                </div>

                <div className="space-y-1">
                  <label
                    htmlFor="sidebar-project-path"
                    className="block text-[11px] font-medium text-muted-foreground"
                  >
                    Local Git Repo Path
                  </label>
                  <div className="flex items-center gap-1">
                    <input
                      id="sidebar-project-path"
                      type="text"
                      data-testid="project-path-input"
                      value={projectRepoPath}
                      onChange={(event): void => {
                        setProjectRepoPath(event.target.value);
                        if (formError !== null) {
                          setFormError(null);
                        }
                      }}
                      placeholder="/path/to/local/repo"
                      className="h-7 min-w-0 flex-1 rounded-md border border-input bg-field px-2 font-mono text-[11px] text-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
                    />
                    <button
                      type="button"
                      data-testid="sidebar-project-browse-button"
                      aria-label="Browse folder"
                      title="Browse folder"
                      onClick={(): void => {
                        setIsFolderPickerOpen(true);
                      }}
                      className="inline-flex h-7 w-7 shrink-0 cursor-pointer items-center justify-center rounded-md bg-secondary text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
                    >
                      <FolderOpen className="h-3.5 w-3.5" aria-hidden="true" />
                    </button>
                  </div>
                </div>

                <div className="space-y-1">
                  <label
                    htmlFor="sidebar-project-desc"
                    className="block text-[11px] font-medium text-muted-foreground"
                  >
                    Description (optional)
                  </label>
                  <input
                    id="sidebar-project-desc"
                    type="text"
                    data-testid="project-description-input"
                    value={projectDescription}
                    onChange={(event): void => {
                      setProjectDescription(event.target.value);
                    }}
                    placeholder="Local workspace notes"
                    className="h-7 w-full rounded-md border border-input bg-field px-2 text-[11px] text-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
                  />
                </div>

                {formError !== null ? (
                  <p
                    role="alert"
                    data-testid="project-add-error"
                    className="text-[11px] text-status-error"
                  >
                    {formError}
                  </p>
                ) : null}

                <div className="flex items-center justify-end gap-1.5 pt-0.5">
                  <button
                    type="button"
                    data-testid="project-add-cancel"
                    onClick={handleCancelAddProject}
                    className="h-6 cursor-pointer rounded-md bg-secondary px-2 text-[11px] font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
                  >
                    Cancel
                  </button>
                  <button
                    type="submit"
                    data-testid="project-add-submit"
                    className="h-6 cursor-pointer rounded-md bg-primary-solid px-2.5 text-[11px] font-medium text-primary-solid-foreground transition-opacity hover:opacity-90"
                  >
                    Save
                  </button>
                </div>
              </form>
            ) : null}

            <div className="prometheon-sidebar-scroll min-h-0 flex-1 space-y-px overflow-y-auto px-2 pb-3">
              {projects.length === 0 ? (
                <p
                  data-testid="sidebar-projects-empty"
                  className="px-2.5 py-1.5 text-[11px] text-muted-foreground"
                >
                  No projects yet.
                </p>
              ) : filteredProjects.length === 0 ? (
                <p className="px-2 py-3 text-center text-[11px] text-muted-foreground">
                  No projects match "{searchQuery.trim()}"
                </p>
              ) : (
                filteredProjects.map((project) => {
                  const isActive = project.id === activeProjectId;
                  return (
                    <div
                      key={project.id}
                      data-testid={`project-item-${project.id}`}
                      data-active={isActive ? 'true' : 'false'}
                      className={
                        isActive
                          ? 'rounded-md transition-colors'
                          : 'rounded-md transition-colors hover:bg-sidebar-accent'
                      }
                    >
                      <button
                        type="button"
                        onClick={(): void => {
                          void useProjectStore
                            .getState()
                            .selectProject(resolvedSpec002Client, project.id);
                        }}
                        className="flex w-full cursor-pointer items-start gap-2 rounded-md px-2.5 py-1.5 text-left"
                      >
                        <span className="mt-0.5 shrink-0 text-muted-foreground">
                          {isActive ? (
                            <ChevronDown
                              className="h-3.5 w-3.5 text-foreground"
                              aria-hidden="true"
                            />
                          ) : (
                            <ChevronRight
                              className="h-3.5 w-3.5"
                              aria-hidden="true"
                            />
                          )}
                        </span>
                        <FolderGit2
                          className={
                            isActive
                              ? 'mt-0.5 h-3.5 w-3.5 shrink-0 text-foreground'
                              : 'mt-0.5 h-3.5 w-3.5 shrink-0 text-muted-foreground'
                          }
                          aria-hidden="true"
                        />
                        <div className="min-w-0 flex-1">
                          <div className="truncate text-[13px] font-medium text-sidebar-foreground">
                            {project.name}
                          </div>
                          {project.root_path.trim().length > 0 &&
                          project.root_path.trim() !== '.' ? (
                            <div
                              title={project.root_path}
                              className="truncate font-mono text-[10px] text-muted-foreground/70"
                            >
                              {project.root_path}
                            </div>
                          ) : null}
                        </div>
                      </button>

                      {isActive ? (
                        <div className="ml-[17px] space-y-1.5 border-l border-sidebar-border pt-0.5 pb-2 pl-3">
                          <div className="flex items-center gap-1">
                            <button
                              type="button"
                              data-testid={`project-apply-repo-${project.id}`}
                              onClick={(): void => {
                                onApplyProjectRepo(project);
                              }}
                              className="cursor-pointer rounded-md bg-secondary px-2 py-1 text-[11px] font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
                            >
                              Apply Repo
                            </button>
                            <button
                              type="button"
                              data-testid={`project-new-flow-${project.id}`}
                              onClick={(): void => {
                                onCreateNewFlowForProject(project);
                              }}
                              className="cursor-pointer rounded-md px-2 py-1 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground"
                            >
                              + Flow
                            </button>
                            <button
                              type="button"
                              data-testid={`project-remove-${project.id}`}
                              aria-label={`Remove ${project.name}`}
                              title={`Remove ${project.name}`}
                              onClick={(): void => {
                                void useProjectStore
                                  .getState()
                                  .deleteProject(
                                    resolvedSpec002Client,
                                    project.id,
                                  );
                              }}
                              className="ml-auto inline-flex h-6 w-6 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-status-error/14 hover:text-status-error"
                            >
                              <Trash2
                                className="h-3 w-3"
                                aria-hidden="true"
                              />
                            </button>
                          </div>

                          <div className="space-y-1">
                            <div className="text-[11px] text-muted-foreground/80">
                              Saved flows
                            </div>
                            {savedFlows.length === 0 ? (
                              <p className="text-[11px] text-muted-foreground/60">
                                No saved flows yet
                              </p>
                            ) : (
                              <ul className="space-y-0.5">
                                {savedFlows.map((flow) => {
                                  const isFlowActive = flow.id === activeFlowId;
                                  return (
                                    <li key={flow.id}>
                                      <button
                                        type="button"
                                        data-testid={`project-flow-${flow.id}`}
                                        onClick={(): void => {
                                          onSelectFlow(flow.id);
                                        }}
                                        className={
                                          isFlowActive
                                            ? 'flex w-full cursor-pointer items-center gap-1.5 rounded bg-sidebar-accent px-1.5 py-1 text-left text-[11px] font-medium text-sidebar-accent-foreground'
                                            : 'flex w-full cursor-pointer items-center gap-1.5 rounded px-1.5 py-1 text-left text-[11px] text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground'
                                        }
                                      >
                                        <GitBranch
                                          className="h-3 w-3 shrink-0 text-muted-foreground"
                                          aria-hidden="true"
                                        />
                                        <span className="truncate">
                                          {flow.name}
                                        </span>
                                      </button>
                                    </li>
                                  );
                                })}
                              </ul>
                            )}
                          </div>
                        </div>
                      ) : null}
                    </div>
                  );
                })
              )}
            </div>
          </>
        )}
      </section>

      <PlanMeterStrip client={planMeterClient} compact={sidebarCollapsed} />

      {/* Sidebar Footer: Stop everything, Theme & Settings */}
      {/* Always present, so a failed stop is announced with the sidebar collapsed too. */}
      <p
        role="alert" data-testid="sidebar-stop-everything-error"
        className={sidebarCollapsed || stopError === null ? 'sr-only' : 'shrink-0 px-3 pt-1 text-xs text-status-error'}
      >
        {stopError !== null ? stopHint : ''}
      </p>
      <div
        data-testid="sidebar-theme-footer"
        className={sidebarCollapsed ? 'flex shrink-0 flex-col items-center justify-center gap-1 p-2' : 'flex shrink-0 items-center gap-1 px-2 py-2'}
      >
        <Tooltip>
          <TooltipTrigger>
            <Button
              type="button" variant="ghost" size={sidebarCollapsed ? 'icon' : 'sm'} testId="sidebar-stop-everything"
              ariaLabel="Stop everything" ariaBusy={stopping} disabled={stopping} onClick={handleStopEverything}
              className="relative text-status-error hover:bg-status-error/12 hover:text-status-error"
            >
              <OctagonX aria-hidden="true" />
              {sidebarCollapsed && stopError !== null ? (
                <span data-testid="sidebar-stop-everything-error-dot" aria-hidden="true" className="absolute right-1 top-1 size-1.5 rounded-full bg-status-error" />
              ) : null}
              {sidebarCollapsed ? null : stopping ? 'Stopping…' : 'Stop everything'}
            </Button>
          </TooltipTrigger>
          <TooltipContent side="top" className="left-0! translate-x-0!">{stopHint}</TooltipContent>
        </Tooltip>
        {sidebarCollapsed ? null : <span className="flex-1" />}
        <ThemeToggle compact />
        <button
          type="button" data-testid="nav-item-settings" aria-label="Settings" title="Settings"
          {...(activePage === 'settings' ? { 'aria-current': 'page' as const } : {})}
          onClick={(): void => { useNavigationStore.getState().setActivePage('settings'); }}
          className={activePage === 'settings'
            ? 'inline-flex size-8 cursor-pointer items-center justify-center rounded-md bg-primary/14 text-primary transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40'
            : 'inline-flex size-8 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40'}
        >
          <Settings className="h-4 w-4" aria-hidden="true" />
        </button>
      </div>

      <Dialog open={shownPluginPage !== undefined} onOpenChange={(open): void => { if (!open) setOpenPluginPage(null); }}>
        <DialogContent ariaLabel={shownPluginPage?.surface.title ?? 'Plugin page'} className="max-w-4xl overflow-y-auto p-6" testId="plugin-page">
          {shownPluginPage !== undefined && pluginPageHost !== null ? (
            <PluginSurfaceView selected={shownPluginPage} scope={APP_SCOPE} host={pluginPageHost} unavailable={activeProjectId === null ? 'Open a project to see this.' : null} />
          ) : null}
        </DialogContent>
      </Dialog>

      <FolderPickerModal
        isOpen={isFolderPickerOpen}
        title="Select Local Repository Folder"
        initialPath={
          projectRepoPath.trim().length > 0
            ? projectRepoPath.trim()
            : undefined
        }
        requireWritable={false}
        onBrowse={browseHandler}
        onCreateFolder={createFolderHandler}
        onSelect={(selectedPath, suggestedName): void => {
          setProjectRepoPath(selectedPath);
          if (
            projectName.trim().length === 0 &&
            suggestedName.trim().length > 0
          ) {
            setProjectName(suggestedName);
          }
          setFormError(null);
          setIsFolderPickerOpen(false);
        }}
        onClose={(): void => {
          setIsFolderPickerOpen(false);
        }}
      />
    </aside>
  );
}
