import { useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { Project, ProjectId, Session, SessionStatus, TriggerConfig } from '@prometheon/contracts';
import {
  createSpec002ApiClient,
  projectRowSessions,
  sidebarListItems,
  useNavigationStore,
  useProjectStore,
  useSessionStore,
} from '@prometheon/domain';
import type { Spec002ApiClient, Spec003ApiClient } from '@prometheon/domain';
import { Icon, StatusIndicator, part, useI18n } from '@prometheon/ui';
import type { StatusShape } from '@prometheon/ui';
import { preloadProjectWorkspace, preloadSessionWorkspace } from '../../lazyRoutes';
import { resolveApiBaseUrl } from '../../origin';
import { FolderUnavailableNote } from '../../workspace/FolderUnavailableNote';
import { getPrimaryFolder, sortProjectsByRecency } from '../../workspace/shared';
import type { NavSectionProps } from './navPageMeta';

/** Below this many projects and flows together, the list is short enough to need no search. */
const SEARCH_FROM_ITEMS = 5;
/** Sessions an expanded project row shows before "Show all". */
const ROW_SESSIONS = 3;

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

export function PinToggle(props: { readonly pinned: boolean; readonly name: string; readonly testId: string; readonly onToggle: () => void }): ReactElement {
  const { t } = useI18n();
  const label = t(props.pinned ? 'shell.sidebar.unpin' : 'shell.sidebar.pin', { name: props.name });
  return (
    <button
      type="button"
      {...part('button', { variant: 'ghost', size: 'icon-sm' })}
      data-testid={props.testId} aria-pressed={props.pinned} aria-label={label} title={label} onClick={props.onToggle}
      className={props.pinned
        ? 'mt-0.5 inline-flex h-6 w-6 shrink-0 cursor-pointer items-center justify-center self-start rounded-sm text-foreground transition-colors hover:bg-sidebar-accent'
        : 'mt-0.5 inline-flex h-6 w-6 shrink-0 cursor-pointer items-center justify-center self-start rounded-sm text-muted-foreground opacity-0 transition-[opacity,color] group-hover:opacity-100 hover:bg-sidebar-accent hover:text-sidebar-accent-foreground focus-visible:opacity-100'}
    >
      <Icon name="pin" className="h-3 w-3" aria-hidden="true" />
    </button>
  );
}

const ROW_LINK = 'flex h-6 w-full cursor-pointer items-center gap-2 rounded-sm px-1.5 text-left text-2xs text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground';

/** An expanded project row: its sessions (those still going on first) and its triggers. */
export function ProjectRowDetail(props: {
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
            key={session.id} type="button"
            {...part('row')}
            data-testid={`sidebar-session-${session.id}`}
            onPointerEnter={preloadSessionWorkspace}
            onFocus={preloadSessionWorkspace}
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
          type="button"
          {...part('row')}
          data-testid={`sidebar-project-show-all-${project.id}`} className={`${ROW_LINK} text-primary`}
          onPointerEnter={preloadProjectWorkspace}
          onFocus={preloadProjectWorkspace}
          onClick={(): void => { useProjectStore.getState().setActiveTab('sessions'); onOpenProject(project.id); }}
        >
          {t('shell.sidebar.showAll', { count: total })}
        </button>
      ) : null}
      {triggers.map((trigger) => (
        <button
          key={trigger.id} type="button"
          {...part('row')}
          data-testid={`sidebar-trigger-${trigger.id}`} data-enabled={trigger.enabled ? 'true' : 'false'}
          onClick={(): void => { useProjectStore.getState().focusTrigger(trigger.id); onOpenProject(project.id); }} className={ROW_LINK}
        >
          <Icon name="zap" className={trigger.enabled ? 'h-3 w-3 shrink-0 text-status-accent' : 'h-3 w-3 shrink-0'} aria-hidden="true" />
          <span className="truncate">{trigger.name}</span>
        </button>
      ))}
      {total === 0 && triggers.length === 0 ? <p className="px-1.5 py-1 text-2xs text-muted-foreground/70">{t('shell.sidebar.noSessions')}</p> : null}
    </div>
  );
}

/**
 * Opens a project, or with null leaves it for the projects on Home: the shell's own handler
 * when it gives one, else the project store through `spec002Client` (by default the daemon here).
 */
export function useOpenProject(
  onSelectWorkspaceProject: ((projectId: ProjectId | null) => void) | undefined,
  spec002Client: Spec002ApiClient | undefined,
): (projectId: ProjectId | null) => void {
  const resolvedSpec002Client = useMemo<Spec002ApiClient>(
    () => spec002Client ?? createSpec002ApiClient(resolveApiBaseUrl()),
    [spec002Client],
  );
  return (projectId: ProjectId | null): void => {
    if (onSelectWorkspaceProject !== undefined) {
      onSelectWorkspaceProject(projectId);
      return;
    }
    void useProjectStore
      .getState()
      .selectProject(resolvedSpec002Client, projectId);
    useNavigationStore.getState().setActivePage(projectId === null ? 'home' : 'projects');
  };
}

/**
 * Each project's triggers, read once, when its row is first expanded (or was left expanded).
 * By default through the session store's client.
 */
const MAX_CACHED_PROJECT_TRIGGERS = 32;
const EMPTY_PROJECT_TRIGGERS: Readonly<Record<string, readonly TriggerConfig[]>> = {};

export function useProjectTriggers(
  triggersClient: Pick<Spec003ApiClient, 'listProjectTriggers'> | undefined,
): Readonly<Record<string, readonly TriggerConfig[]>> {
  const sessionClient = useSessionStore((state) => state.client);
  const expandedProjectIds = useNavigationStore((state) => state.expandedProjectIds);
  const resolvedTriggersClient = triggersClient ?? sessionClient;
  const loadTriggers = resolvedTriggersClient?.listProjectTriggers;
  const [triggersState, setTriggersState] = useState<{
    readonly loader: Spec003ApiClient['listProjectTriggers'] | undefined;
    readonly entries: Readonly<Record<string, readonly TriggerConfig[]>>;
  }>(() => ({ loader: loadTriggers, entries: EMPTY_PROJECT_TRIGGERS }));
  const mountedRef = useRef<boolean>(true);
  useEffect(() => {
    mountedRef.current = true;
    return (): void => {
      mountedRef.current = false;
    };
  }, []);
  const requestedState = useRef<{
    loader: Spec003ApiClient['listProjectTriggers'] | undefined;
    ids: Set<string>;
  }>({ loader: loadTriggers, ids: new Set() });
  useEffect((): void => {
    if (requestedState.current.loader !== loadTriggers) {
      requestedState.current = { loader: loadTriggers, ids: new Set() };
    }
    if (loadTriggers === undefined) return;
    for (const projectId of expandedProjectIds) {
      if (requestedState.current.ids.has(projectId)) continue;
      requestedState.current.ids.add(projectId);
      loadTriggers(projectId).then((triggers): void => {
        if (
          !mountedRef.current ||
          requestedState.current.loader !== loadTriggers ||
          !requestedState.current.ids.has(projectId)
        ) {
          return;
        }
        const activeExpanded = new Set<string>(useNavigationStore.getState().expandedProjectIds);
        const evicted = new Set<string>();
        if (requestedState.current.ids.size > MAX_CACHED_PROJECT_TRIGGERS) {
          for (const id of requestedState.current.ids) {
            if (requestedState.current.ids.size <= MAX_CACHED_PROJECT_TRIGGERS) break;
            if (id === projectId || activeExpanded.has(id)) continue;
            requestedState.current.ids.delete(id);
            evicted.add(id);
          }
        }
        setTriggersState((prev) => {
          const base = prev.loader === loadTriggers ? prev.entries : EMPTY_PROJECT_TRIGGERS;
          if (evicted.size === 0) {
            return { loader: loadTriggers, entries: { ...base, [projectId]: triggers } };
          }
          const pruned: Record<string, readonly TriggerConfig[]> = {};
          for (const [id, list] of Object.entries(base)) {
            if (!evicted.has(id)) pruned[id] = list;
          }
          pruned[projectId] = triggers;
          return { loader: loadTriggers, entries: pruned };
        });
      }, (): void => undefined);
    }
  }, [expandedProjectIds, loadTriggers]);
  return triggersState.loader === loadTriggers
    ? triggersState.entries
    : EMPTY_PROJECT_TRIGGERS;
}

export interface NavProjectsProps extends NavSectionProps {
  /** The search box's text. It filters the saved flows too, so the navigation keeps it. */
  readonly query: string;
  readonly onQueryChange: (query: string) => void;
  /** How many saved flows the search also covers: the box shows once the two lists are long. */
  readonly flowCount: number;
  /** From `useProjectTriggers`. */
  readonly triggers: Readonly<Record<string, readonly TriggerConfig[]>>;
  /** With null: Open folder, the projects on Home. */
  readonly onOpenProject: (projectId: ProjectId | null) => void;
  /** Opens the folder explorer (native OS dialog or FolderPickerModal) to create or open a project. */
  readonly onAddProject?: (() => void) | undefined;
  /** Compact form only: the one key, which asks the navigation to show the whole list. */
  readonly onExpand: () => void;
}

/**
 * One project list: each row opens its project and expands to its sessions and triggers, with
 * Open folder and the search above. The same in both orientations, since a bar shows the list
 * in a panel; in compact form, one key that asks for it.
 */
export function NavProjects(props: NavProjectsProps): ReactElement {
  const { orientation, compact, query, onQueryChange, flowCount, triggers, onOpenProject, onAddProject, onExpand } = props;
  const { t } = useI18n();
  const activePage = useNavigationStore((state) => state.activePage);
  const projects = useProjectStore((state) => state.projects);
  const activeProjectId = useProjectStore((state) => state.activeProjectId);
  const pinnedProjectIds = useNavigationStore((state) => state.pinnedProjectIds);
  const expandedProjectIds = useNavigationStore((state) => state.expandedProjectIds);
  const showArchived = useNavigationStore((state) => state.showArchived);
  const sessions = useSessionStore((state) => state.sessions);
  const sortedWorkspaceProjects = useMemo<readonly Project[]>(
    () => sortProjectsByRecency(projects),
    [projects],
  );

  if (compact) {
    return (
      <div className="flex flex-col items-center px-2">
        <button
          type="button"
          {...part('nav-item', { variant: 'sidebar' })}
          data-testid="projects-expand-button"
          aria-label={t('shell.sidebar.expandToBrowse')}
          title={t('shell.sidebar.projects')}
          onClick={onExpand}
          className={`flex h-8 ${orientation === 'vertical' ? 'w-full' : 'w-8'} cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground`}
        >
          <Icon name="folder" className="h-4 w-4" aria-hidden="true" />
        </button>
      </div>
    );
  }

  const normalizedQuery = query.trim().toLowerCase();
  const shownProjects = sidebarListItems(sortedWorkspaceProjects, {
    query: normalizedQuery, showArchived, pinnedIds: pinnedProjectIds,
    searchText: (project) => `${project.root_path} ${project.description}`,
  });

  return (
    <>
      <div className="flex h-6 items-center justify-between pr-0.5 pl-2.5">
        <span className="text-2xs font-medium text-muted-foreground/80">{t('shell.sidebar.projects')}</span>
        <button
          type="button"
          {...part('button', { variant: 'ghost', size: 'icon-sm' })}
          data-testid="sidebar-all-workspaces-button"
          title={t('shell.sidebar.openFolderTitle')}
          onClick={(): void => {
            if (onAddProject !== undefined) {
              onAddProject();
              return;
            }
            onOpenProject(null);
          }}
          aria-label={t('shell.sidebar.openFolderLabel')}
          className="inline-flex h-6 w-6 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground"
        >
          <Icon name="folder-plus" className="h-3.5 w-3.5" aria-hidden="true" />
        </button>
      </div>

      {projects.length + flowCount > SEARCH_FROM_ITEMS ? (
        <div className="relative flex items-center px-0.5 pb-1">
          <Icon name="search" className="pointer-events-none absolute left-2.5 h-3 w-3 text-muted-foreground" aria-hidden="true" />
          <input
            type="text"
            {...part('field', { size: 'sm' })}
            data-testid="sidebar-search-input"
            aria-label={t('shell.sidebar.search')}
            value={query}
            onChange={(event): void => {
              onQueryChange(event.target.value);
            }}
            placeholder={t('shell.sidebar.search')}
            className="h-7 w-full rounded-md border border-input bg-field pr-2 pl-6 text-2xs text-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
          />
        </div>
      ) : null}

      {projects.length === 0 ? (
        <button
          type="button"
          {...part('nav-item', { variant: 'sidebar' })}
          data-testid="sidebar-open-folder-button"
          onClick={(): void => {
            if (onAddProject !== undefined) {
              onAddProject();
              return;
            }
            onOpenProject(null);
          }}
          className="flex h-8 w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 text-left text-mid text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground"
        >
          <Icon name="folder-plus" className="h-4 w-4 shrink-0" aria-hidden="true" />
          <span className="truncate">{t('shell.sidebar.openFolder')}</span>
        </button>
      ) : null}
      {shownProjects.map((workspaceProject) => {
        const primaryFolder = getPrimaryFolder(workspaceProject);
        const gitBranch = primaryFolder?.git_branch ?? null;
        const hasGitBranch =
          gitBranch !== null && gitBranch.trim().length > 0;
        const isWorkspaceActive =
          (activePage === 'projects' || activePage === 'home') &&
          activeProjectId === workspaceProject.id;
        const expanded = expandedProjectIds.includes(workspaceProject.id);

        return (
          <div key={workspaceProject.id} data-archived={workspaceProject.archived_at_utc_ms != null ? 'true' : 'false'}>
            <div className="group flex items-start gap-0.5">
              <button
                type="button"
                {...part('button', { variant: 'ghost', size: 'icon-sm' })}
                data-testid={`sidebar-project-expand-${workspaceProject.id}`}
                aria-expanded={expanded}
                aria-label={t(expanded ? 'shell.sidebar.hideSessions' : 'shell.sidebar.showSessions', { name: workspaceProject.name })}
                onClick={(): void => {
                  useNavigationStore.getState().toggleExpandedProject(workspaceProject.id);
                }}
                className="mt-1 inline-flex h-6 w-6 shrink-0 cursor-pointer items-center justify-center rounded-sm text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground"
              >
                {expanded ? <Icon name="chevron-down" className="h-3.5 w-3.5" aria-hidden="true" /> : <Icon name="chevron-right" className="h-3.5 w-3.5" aria-hidden="true" />}
              </button>
              <button
                type="button"
                {...part('nav-item', { variant: 'sidebar', state: { current: isWorkspaceActive } })}
                data-testid={`workspace-switcher-item-${workspaceProject.id}`}
                data-active={isWorkspaceActive ? 'true' : 'false'}
                data-available={
                  workspaceProject.available === false ? 'false' : 'true'
                }
                onClick={(): void => {
                  onOpenProject(workspaceProject.id);
                }}
                className={
                  isWorkspaceActive
                    ? 'flex min-w-0 flex-1 cursor-pointer flex-col gap-0.5 rounded-md bg-primary/14 px-1.5 py-1.5 text-left transition-colors'
                    : 'flex min-w-0 flex-1 cursor-pointer flex-col gap-0.5 rounded-md px-1.5 py-1.5 text-left transition-colors hover:bg-sidebar-accent'
                }
              >
                <div className="flex min-w-0 items-center justify-between gap-1.5">
                  <span className="inline-flex min-w-0 items-center gap-2">
                    <Icon name="folder-git-2"
                      className={
                        isWorkspaceActive
                          ? 'h-4 w-4 shrink-0 text-primary'
                          : 'h-4 w-4 shrink-0 text-muted-foreground'
                      }
                      aria-hidden="true"
                    />
                    <span className={workspaceProject.archived_at_utc_ms != null ? 'truncate text-mid font-medium text-muted-foreground' : 'truncate text-mid font-medium text-sidebar-foreground'}>
                      {workspaceProject.name}
                    </span>
                  </span>

                  <span
                    data-testid={`workspace-switcher-git-${workspaceProject.id}`}
                    className={
                      hasGitBranch
                        ? 'inline-flex shrink-0 items-center gap-1 font-mono text-3xs text-muted-foreground'
                        : 'inline-flex shrink-0 items-center gap-1 font-mono text-3xs text-muted-foreground/70'
                    }
                  >
                    {hasGitBranch ? (
                      <>
                        <Icon name="git-branch"
                          className="h-2.5 w-2.5 shrink-0"
                          aria-hidden="true"
                        />
                        <span className="max-w-[72px] truncate">
                          {gitBranch}
                        </span>
                      </>
                    ) : (
                      <>
                        <Icon name="hard-drive"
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
                  className="block max-w-full truncate pl-6 font-mono text-3xs text-muted-foreground/70"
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
                triggers={triggers[workspaceProject.id] ?? []}
                onOpenProject={onOpenProject}
              />
            ) : null}
          </div>
        );
      })}
      {projects.length > 0 && shownProjects.length === 0 && normalizedQuery.length > 0 ? (
        <p className="px-2.5 py-1.5 text-2xs text-muted-foreground">{t('shell.sidebar.noMatch', { query: query.trim() })}</p>
      ) : null}
    </>
  );
}
