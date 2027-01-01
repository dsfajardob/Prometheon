import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentId,
  AgentProfile,
  BrowseDirectoryResponse,
  CheckDirectoryResponse,
  ChosenBranch,
  CopySpecToProjectResponse,
  CreateAgentProfileRequest,
  CreateProjectSpecRequest,
  FlowGraph,
  FlowTemplateId,
  HarnessOverview,
  Project,
  ProjectFlowView,
  ProjectId,
  ProjectSpecDetail,
  RunId,
  RunProjectFlowRequest,
  SessionId,
  SessionViewTab,
  SpecId,
  StartRunResponse,
  UpdateAgentProfileRequest,
  UpdateProjectRequest,
  UpdateProjectSpecRequest,
} from '@prometheon/contracts';
import {
  anySidebarItemArchived,
  createContextFilesApiClient,
  useAgentRosterStore,
  useNavigationStore,
  useProjectStore,
  useSessionStore,
} from '@prometheon/domain';
import type {
  EstimateApiClient,
  FlowApiClient,
  GitDeliveryApiClient,
  HarnessConfigApiClient,
  ProjectWorkspaceTab,
  Spec002ApiClient,
  Spec003ApiClient,
  UpdateAgentRequestOptions,
} from '@prometheon/domain';
import {
  ActionMenu,
  Badge,
  Button,
  DropdownMenuItem,
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  ErrorBanner,
  Icon,
  Input,
  PageContainer,
  PageHeader,
  formatNumber,
  part,
  useI18n,
} from '@prometheon/ui';
import type { CreateFolderOptions } from '@prometheon/ui';
import { findLatestSessionForProject } from '../home/homeFormat';
import { isTopSession } from '../home/SessionsInside';
import { resolveApiBaseUrl } from '../origin';
import { formatSessionStand } from '../session/sessionFormatters';
import { FolderUnavailableNote } from '../workspace/FolderUnavailableNote';
import { ProjectWorkspaceView } from '../workspace/ProjectWorkspaceView';
import { ProjectRemoveDialog } from '../workspace/ProjectRemoveDialog';
import { getPrimaryFolder, sortProjectsByRecency } from '../workspace/shared';

export interface ProjectsPageProps {
  readonly spec002Client: Spec002ApiClient;
  readonly apiClient?: FlowApiClient | undefined;
  readonly spec003Client?: Spec003ApiClient | undefined;
  readonly identityClient?: GitDeliveryApiClient | undefined;
  readonly estimateClient?: EstimateApiClient | undefined;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly flows?: readonly FlowGraph[] | undefined;
  /** Opens Sessions, where a run just started shows its agents at work. */
  readonly onOpenSessions: () => void;
  readonly onSelectProject: (projectId: ProjectId | null) => void;
  readonly onBackToDirectory: () => void;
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
  readonly onOpenNewSessionModal?: (() => void) | undefined;
}

/**
 * Dedicated Projects center panel page:
 * - Active Project mode: unified project center panel (`ProjectWorkspaceView` defaulting to `Overview`
 *   with sessions, agents used, metrics, folders, flows, plus all deep workspace tabs & project switcher).
 * - Directory mode (no active project selected): searchable project directory with session/folder
 *   counts, status summary, and explorer-first `+ New Project` CTA.
 */
export function ProjectsPage(props: ProjectsPageProps): ReactElement {
  const {
    spec002Client,
    apiClient,
    spec003Client,
    identityClient,
    estimateClient,
    harnessClient,
    flows,
    onOpenSessions,
    onSelectProject,
    onBackToDirectory,
    onAddProject,
    onRunSingleAgentFlow,
    onBrowseDirectory,
    onCheckDirectory,
    onCreateDirectory,
    onOpenNewSessionModal,
  } = props;
  const { locale, t } = useI18n();

  const projects = useProjectStore((s) => s.projects);
  const activeProjectId = useProjectStore((s) => s.activeProjectId);
  const activeTab = useProjectStore((s) => s.activeTab);
  const specs = useProjectStore((s) => s.specs);
  const activeSpecDetail = useProjectStore((s) => s.activeSpecDetail);
  const includeArchivedSpecs = useProjectStore((s) => s.includeArchivedSpecs);
  const projectFlows = useProjectStore((s) => s.projectFlows);
  const loadingProjects = useProjectStore((s) => s.loadingProjects);
  const loadingWorkspace = useProjectStore((s) => s.loadingWorkspace);
  const projectErrorMessage = useProjectStore((s) => s.errorMessage);
  const projectFieldErrors = useProjectStore((s) => s.fieldErrors);

  const agents = useAgentRosterStore((s) => s.agents);
  const harnesses = useAgentRosterStore((s) => s.harnesses);
  const loadingHarnesses = useAgentRosterStore((s) => s.loadingHarnesses);
  const loadingAgents = useAgentRosterStore((s) => s.loadingAgents);
  const agentErrorMessage = useAgentRosterStore((s) => s.errorMessage);
  const agentFieldErrors = useAgentRosterStore((s) => s.fieldErrors);

  const sessions = useSessionStore((s) => s.sessions);
  const showArchived = useNavigationStore((s) => s.showArchived);

  const contextFilesClient = useMemo(
    () => createContextFilesApiClient(resolveApiBaseUrl()),
    [],
  );

  const [savingProject, setSavingProject] = useState<boolean>(false);
  const [searchQuery, setSearchQuery] = useState<string>('');
  const [deletingProjectId, setDeletingProjectId] = useState<ProjectId | null>(null);
  const [removingProject, setRemovingProject] = useState<Project | null>(null);

  const activeProject = useMemo(
    () => (activeProjectId === null ? null : (projects.find((p) => p.id === activeProjectId) ?? null)),
    [projects, activeProjectId],
  );

  const sortedProjects = useMemo<readonly Project[]>(() => {
    const live = projects.filter(
      (p) => p.deleted_at_utc_ms == null && (showArchived || p.archived_at_utc_ms == null),
    );
    const q = searchQuery.trim().toLowerCase();
    const filtered =
      q.length === 0
        ? live
        : live.filter((p) =>
            `${p.name} ${p.root_path} ${p.description}`.toLowerCase().includes(q),
          );
    return sortProjectsByRecency(filtered);
  }, [projects, showArchived, searchQuery]);

  const hasArchivedProjects = useMemo(
    () => anySidebarItemArchived(projects),
    [projects],
  );

  const sessionStatsByProject = useMemo(() => {
    const map = new Map<ProjectId, { total: number; active: number }>();
    for (const s of sessions) {
      if (!isTopSession(s) || s.deleted_at_utc_ms != null || s.archived_at_utc_ms != null) {
        continue;
      }
      const projectId = s.project_id;
      if (projectId == null || projectId.length === 0) continue;
      const prev = map.get(projectId) ?? { total: 0, active: 0 };
      const isActive =
        s.status === 'Running' ||
        s.status === 'Pausing' ||
        s.status === 'BetweenRounds' ||
        s.status === 'NeedsYou' ||
        s.status === 'BlockedNeedsYou';
      map.set(projectId, {
        total: prev.total + 1,
        active: prev.active + (isActive ? 1 : 0),
      });
    }
    return map;
  }, [sessions]);

  const handleDeleteProject = async (
    projectId: ProjectId,
    deleteBranches?: readonly ChosenBranch[],
  ): Promise<boolean> => {
    setDeletingProjectId(projectId);
    try {
      return await useProjectStore
        .getState()
        .deleteProject(spec002Client, projectId, deleteBranches);
    } finally {
      setDeletingProjectId((cur) => (cur === projectId ? null : cur));
    }
  };

  const handleOpenSession = (sessionId: SessionId, tab?: SessionViewTab): void => {
    useNavigationStore.getState().openSession(sessionId, tab);
  };

  if (activeProject !== null) {
    const projectId = activeProject.id;

    const handleSelectTab = (tab: ProjectWorkspaceTab): void => {
      useProjectStore.getState().clearErrors();
      useAgentRosterStore.getState().clearErrors();
      useProjectStore.getState().setActiveTab(tab);
    };

    const handleAssignFlowSlot = (
      flowTemplateId: FlowTemplateId,
      _slotKey: string,
      _agentId: AgentId | null,
      nextAssignments: Record<string, AgentId>,
    ): Promise<ProjectFlowView | null> =>
      useProjectStore
        .getState()
        .updateFlowBinding(spec002Client, projectId, flowTemplateId, nextAssignments);

    const handleRunSingleAgent = (
      req: RunProjectFlowRequest,
      flowId: FlowTemplateId,
    ): Promise<StartRunResponse> => onRunSingleAgentFlow(projectId, req, flowId);

    const handleOpenRun = (_runId: RunId): void => {
      onOpenSessions();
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

    const handleToggleIncludeArchivedSpecs = (include: boolean): Promise<void> =>
      useProjectStore.getState().setIncludeArchivedSpecs(spec002Client, include);

    const handleSelectSpec = (specId: SpecId): Promise<ProjectSpecDetail | null> =>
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
      useProjectStore.getState().copySpecToProject(spec002Client, specId, version);

    const handleSaveInstruction = async (
      coreInstruction: string,
    ): Promise<Project | null> => {
      setSavingProject(true);
      try {
        return await useProjectStore
          .getState()
          .updateProject(spec002Client, projectId, { core_instruction: coreInstruction });
      } finally {
        setSavingProject(false);
      }
    };

    const handleUpdateProject = async (
      req: UpdateProjectRequest,
    ): Promise<Project | null> => {
      setSavingProject(true);
      try {
        return await useProjectStore.getState().updateProject(spec002Client, projectId, req);
      } finally {
        setSavingProject(false);
      }
    };

    return (
      <div
        data-testid="page-projects"
        className="flex min-h-0 flex-1 flex-col overflow-hidden text-foreground"
      >
        <ProjectWorkspaceView
          project={activeProject}
          projects={projects}
          activeTab={activeTab}
          onSelectTab={handleSelectTab}
          backLabel={t('project.allProjects')}
          onBackToProjects={onBackToDirectory}
          onSwitchProject={(nextId): void => {
            onSelectProject(nextId);
          }}
          onAddProject={onAddProject}
          onRemoveProject={async (deleteBranches): Promise<boolean> => {
            const removed = await handleDeleteProject(activeProject.id, deleteBranches);
            if (removed) onBackToDirectory();
            return removed;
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
          onClearProjectErrors={(): void => {
            useProjectStore.getState().clearErrors();
          }}
          onClearAgentErrors={(): void => {
            useAgentRosterStore.getState().clearErrors();
          }}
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
          flows={flows}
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

  return (
    <div
      data-testid="page-projects"
      className="prometheon-sidebar-scroll min-h-0 flex-1 overflow-y-auto text-foreground"
    >
      <div data-testid="projects-directory">
        <PageContainer width="wide" className="gap-6">
          <PageHeader
            title={t('projectsPage.title')}
            description={t('projectsPage.description')}
            meta={
              <span
                data-testid="projects-directory-count"
                className="text-mid tabular-nums text-muted-foreground"
              >
                {t(
                  sortedProjects.length === 1
                    ? 'projectHome.saved.one'
                    : 'projectHome.saved.other',
                  { n: formatNumber(sortedProjects.length, locale) },
                )}
              </span>
            }
            actions={
              onAddProject !== undefined ? (
                <Button
                  type="button"
                  variant="primary"
                  size="md"
                  testId="projects-page-new-project-button"
                  onClick={onAddProject}
                >
                  <Icon name="folder-plus" className="h-4 w-4" aria-hidden="true" />
                  <span>{t('projectsPage.newProject')}</span>
                </Button>
              ) : undefined
            }
          />

          {projectErrorMessage !== null ? (
            <ErrorBanner
              title={t('home.projectError')}
              messages={[projectErrorMessage]}
              onDismiss={(): void => {
                useProjectStore.getState().clearErrors();
              }}
              testId="projects-directory-error-banner"
            />
          ) : null}

          {projects.length > 0 ? (
            <div className="flex flex-wrap items-center gap-3">
              <div className="relative min-w-60 flex-1 max-w-md">
                <Icon
                  name="search"
                  className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground"
                  aria-hidden="true"
                />
                <Input
                  type="search"
                  value={searchQuery}
                  placeholder={t('projectsPage.searchPlaceholder')}
                  ariaLabel={t('projectsPage.searchPlaceholder')}
                  testId="projects-directory-search"
                  className="pl-8"
                  onChange={(e): void => {
                    setSearchQuery(e.target.value);
                  }}
                />
              </div>
              {hasArchivedProjects ? (
                <label className="inline-flex cursor-pointer items-center gap-1.5 text-xs text-muted-foreground">
                  <input
                    {...part('checkbox')}
                    type="checkbox"
                    data-testid="projects-directory-show-archived"
                    checked={showArchived}
                    onChange={(): void => {
                      useNavigationStore.getState().setShowArchived(!showArchived);
                    }}
                    className="size-3.5 accent-primary"
                  />
                  <span>{t('shell.sidebar.showArchived')}</span>
                </label>
              ) : null}
            </div>
          ) : null}

          {loadingProjects && projects.length === 0 ? (
            <p
              data-testid="projects-directory-loading"
              className="text-mid text-muted-foreground"
            >
              {t('home.projects.loading')}
            </p>
          ) : projects.length === 0 ? (
            <Empty
              testId="projects-directory-empty"
              className="border border-border bg-card shadow-card"
            >
              <EmptyHeader>
                <EmptyMedia variant="icon">
                  <Icon name="folder-git-2" className="size-4" aria-hidden="true" />
                </EmptyMedia>
                <EmptyTitle>{t('projectsPage.emptyTitle')}</EmptyTitle>
                <EmptyDescription>{t('projectsPage.emptyBody')}</EmptyDescription>
              </EmptyHeader>
              {onAddProject !== undefined ? (
                <Button
                  type="button"
                  variant="primary"
                  size="sm"
                  testId="projects-directory-empty-new-project"
                  onClick={onAddProject}
                >
                  <Icon name="folder-plus" className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>{t('projectsPage.newProject')}</span>
                </Button>
              ) : null}
            </Empty>
          ) : sortedProjects.length === 0 ? (
            <p
              data-testid="projects-directory-no-matches"
              className="text-mid text-muted-foreground"
            >
              {t('projectsPage.noMatches', { query: searchQuery.trim() })}
            </p>
          ) : (
            <div
              data-testid="projects-directory-grid"
              className="grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-3"
            >
              {sortedProjects.map((project) => {
                const primaryFolder = getPrimaryFolder(project);
                const gitBranch = primaryFolder?.git_branch ?? null;
                const hasBranch = gitBranch !== null && gitBranch.trim().length > 0;
                const stats = sessionStatsByProject.get(project.id) ?? { total: 0, active: 0 };
                const latestSession = findLatestSessionForProject(project, sessions);
                const folderCount = Math.max(project.linked_folders.length, 1);
                const isDeleting = deletingProjectId === project.id;

                return (
                  <article
                    key={project.id}
                    {...part('card')}
                    data-testid={`projects-directory-card-${project.id}`}
                    className="relative flex flex-col gap-3 rounded-lg border border-border bg-card p-4 text-card-foreground shadow-card transition-colors hover:border-border-strong"
                  >
                    <div className="flex items-start justify-between gap-2">
                      <div className="flex min-w-0 flex-1 items-center gap-2">
                        <Icon
                          name={hasBranch ? 'folder-git-2' : 'folder'}
                          className="h-4 w-4 shrink-0 text-primary"
                          aria-hidden="true"
                        />
                        <h2 className="min-w-0 flex-1 truncate text-sm font-semibold text-card-foreground">
                          <button
                            type="button"
                            {...part('link')}
                            data-testid={`projects-directory-open-${project.id}`}
                            onClick={(): void => {
                              onSelectProject(project.id);
                            }}
                            className="cursor-pointer text-left after:absolute after:inset-0 after:rounded-lg after:content-[''] focus-visible:outline-none focus-visible:after:ring-2 focus-visible:after:ring-ring/50"
                          >
                            {project.name}
                          </button>
                        </h2>
                      </div>
                      <ActionMenu
                        ariaLabel={t('home.projects.more', { name: project.name })}
                        testId={`projects-directory-menu-${project.id}`}
                        className="relative z-10 -mt-1 -mr-1.5"
                      >
                        <DropdownMenuItem
                          testId={`projects-directory-menu-open-${project.id}`}
                          onSelect={(): void => {
                            onSelectProject(project.id);
                          }}
                        >
                          {t('flows.open')}
                        </DropdownMenuItem>
                        <DropdownMenuItem
                          destructive
                          disabled={isDeleting}
                          testId={`projects-directory-menu-remove-${project.id}`}
                          onSelect={(): void => {
                            setRemovingProject(project);
                          }}
                        >
                          <span>
                            {t(isDeleting ? 'home.projects.removing' : 'home.projects.remove')}
                          </span>
                          <span className="text-2xs text-muted-foreground">
                            {t('home.projects.filesStay')}
                          </span>
                        </DropdownMenuItem>
                      </ActionMenu>
                    </div>

                    <p
                      title={project.root_path}
                      className="truncate font-mono text-2xs text-muted-foreground"
                    >
                      {project.root_path}
                    </p>

                    {project.available === false ? (
                      <FolderUnavailableNote
                        testId={`projects-directory-unavailable-${project.id}`}
                      />
                    ) : null}

                    <div className="flex flex-wrap items-center gap-1.5">
                      <Badge tone="neutral">
                        {t(
                          stats.total === 1
                            ? 'projectsPage.sessionCount.one'
                            : 'projectsPage.sessionCount.other',
                          { n: formatNumber(stats.total, locale) },
                        )}
                      </Badge>
                      {stats.active > 0 ? (
                        <Badge tone="info">
                          {t('projectsPage.activeCount', {
                            n: formatNumber(stats.active, locale),
                          })}
                        </Badge>
                      ) : null}
                      <Badge variant="outline">
                        {t(
                          folderCount === 1
                            ? 'projectsPage.folderCount.one'
                            : 'projectsPage.folderCount.other',
                          { n: formatNumber(folderCount, locale) },
                        )}
                      </Badge>
                      {project.archived_at_utc_ms != null ? (
                        <Badge tone="warning">{t('project.archivedBadge')}</Badge>
                      ) : null}
                    </div>

                    <div className="mt-auto flex items-center justify-between gap-2 border-t border-border/70 pt-2.5 text-2xs text-muted-foreground">
                      <span className="min-w-0 flex-1 truncate">
                        {latestSession !== null
                          ? `${latestSession.title} · ${formatSessionStand(latestSession)}`
                          : project.description.trim().length > 0
                            ? project.description
                            : t('shell.sidebar.noSessions')}
                      </span>
                      <span className="inline-flex shrink-0 items-center gap-1 font-mono">
                        {hasBranch ? (
                          <>
                            <Icon name="git-branch" className="h-3 w-3" aria-hidden="true" />
                            <span className="max-w-28 truncate">{gitBranch}</span>
                          </>
                        ) : (
                          <>
                            <Icon name="hard-drive" className="h-3 w-3" aria-hidden="true" />
                            <span>{t('shell.sidebar.nonGit')}</span>
                          </>
                        )}
                      </span>
                    </div>
                  </article>
                );
              })}
            </div>
          )}
          <ProjectRemoveDialog
            project={removingProject}
            onClose={(): void => { setRemovingProject(null); }}
            onRemove={(branches): Promise<boolean> =>
              removingProject === null ? Promise.resolve(false) : handleDeleteProject(removingProject.id, branches)}
            onRestored={(): Promise<unknown> => useProjectStore.getState().loadProjects(spec002Client)}
          />
        </PageContainer>
      </div>
    </div>
  );
}
