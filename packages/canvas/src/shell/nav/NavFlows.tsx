import { useMemo } from 'react';
import type { ReactElement } from 'react';
import type { FlowId, FlowSummary } from '@prometheon/contracts';
import {
  anySidebarItemArchived,
  sidebarListItems,
  useAgentRosterStore,
  useNavigationStore,
  useProjectStore,
} from '@prometheon/domain';
import { Icon, part, useI18n } from '@prometheon/ui';
import { preloadAgentsPage, preloadFlowGraph } from '../../lazyRoutes';
import type { NavSectionProps } from './navPageMeta';
import { PinToggle } from './NavProjects';

// The rows under the project list: the agent library, the saved flows and Show archived. Each is
// the same in both orientations, since a bar shows them in a panel, and draws nothing in compact
// form, where the navigation offers a key that shows them.

export interface NavAgentLibraryProps extends NavSectionProps {
  /** The shell's own way to open the library; by default the Agents page. */
  readonly onOpenAgentLibrary?: (() => void) | undefined;
}

/** The global agent library, with how many agents belong to no project. */
export function NavAgentLibrary(props: NavAgentLibraryProps): ReactElement | null {
  const { orientation, compact, onOpenAgentLibrary } = props;
  const { t } = useI18n();
  const activePage = useNavigationStore((state) => state.activePage);
  const allAgents = useAgentRosterStore((state) => state.agents);
  const globalAgentCount = useMemo<number>(
    () =>
      allAgents.filter(
        (agent) => agent.project_id === undefined || agent.project_id === null,
      ).length,
    [allAgents],
  );
  if (compact) {
    return null;
  }

  const handleOpenGlobalAgentLibrary = (): void => {
    if (onOpenAgentLibrary !== undefined) {
      onOpenAgentLibrary();
      return;
    }
    useNavigationStore.getState().setActivePage('agents');
  };

  const isHorizontal = orientation === 'horizontal';
  const label = t('shell.sidebar.agentLibrary');

  return (
    <button
      type="button"
      {...part('nav-item', { variant: 'sidebar', state: { current: activePage === 'agents' } })}
      data-testid="sidebar-global-agent-library"
      {...(isHorizontal ? { 'aria-label': label, title: label } : {})}
      onPointerEnter={preloadAgentsPage}
      onFocus={preloadAgentsPage}
      onClick={handleOpenGlobalAgentLibrary}
      className={
        activePage === 'agents'
          ? isHorizontal
            ? 'flex h-8 w-full cursor-pointer items-center gap-1.5 rounded-md px-2 text-mid text-sidebar-foreground transition-colors hover:bg-sidebar-accent min-[860px]:gap-2.5 min-[860px]:px-2.5'
            : 'flex h-8 w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 text-mid text-sidebar-foreground transition-colors hover:bg-sidebar-accent'
          : isHorizontal
            ? 'flex h-8 w-full cursor-pointer items-center gap-1.5 rounded-md px-2 text-mid text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground min-[860px]:gap-2.5 min-[860px]:px-2.5'
            : 'flex h-8 w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 text-mid text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground'
      }
    >
      <Icon name="bot" className="h-4 w-4 shrink-0" aria-hidden="true" />
      <span className={isHorizontal ? 'hidden truncate min-[860px]:inline' : 'truncate'}>{label}</span>
      <span
        data-testid="sidebar-global-agent-count"
        className="ml-auto text-2xs leading-none tabular-nums text-muted-foreground/70"
      >
        {String(globalAgentCount)}
      </span>
    </button>
  );
}

export interface NavFlowsProps extends NavSectionProps {
  readonly savedFlows: readonly FlowSummary[];
  readonly activeFlowId: FlowId;
  readonly onSelectFlow: (flowId: FlowId) => void;
  /** The project list's search text, which filters the flows too. */
  readonly query: string;
}

/** The saved flows, pinned ones first, under their own heading when there are any. */
export function NavFlows(props: NavFlowsProps): ReactElement | null {
  const { compact, savedFlows, activeFlowId, onSelectFlow, query } = props;
  const { t } = useI18n();
  const activePage = useNavigationStore((state) => state.activePage);
  const pinnedFlowIds = useNavigationStore((state) => state.pinnedFlowIds);
  const showArchived = useNavigationStore((state) => state.showArchived);
  if (compact) {
    return null;
  }
  const shownFlows = sidebarListItems(savedFlows, { query: query.trim().toLowerCase(), showArchived, pinnedIds: pinnedFlowIds });

  return (
    <>
      {shownFlows.length > 0 ? (
        <div {...part('nav-section-label')} className="flex h-6 items-center pt-3 pl-2.5 text-2xs font-medium text-muted-foreground/80">{t('shell.page.flows')}</div>
      ) : null}
      {shownFlows.map((flow) => (
        <div key={flow.id} data-archived={flow.archived_at_utc_ms != null ? 'true' : 'false'} className="group flex items-center gap-0.5">
          <button
            type="button"
            {...part('nav-item', { variant: 'sidebar', state: { current: activePage === 'flows' && flow.id === activeFlowId } })}
            data-testid={`sidebar-flow-${flow.id}`}
            onPointerEnter={preloadFlowGraph}
            onFocus={preloadFlowGraph}
            onClick={(): void => {
              onSelectFlow(flow.id);
            }}
            className={
              activePage === 'flows' && flow.id === activeFlowId
                ? 'flex h-7 min-w-0 flex-1 cursor-pointer items-center gap-2 rounded-md bg-primary/14 px-2.5 text-left text-xs font-medium text-foreground'
                : 'flex h-7 min-w-0 flex-1 cursor-pointer items-center gap-2 rounded-md px-2.5 text-left text-xs text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground'
            }
          >
            <Icon name="git-branch" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
            <span className="truncate">{flow.name}</span>
          </button>
          <PinToggle
            pinned={pinnedFlowIds.includes(flow.id)} name={flow.name} testId={`sidebar-pin-flow-${flow.id}`}
            onToggle={(): void => { useNavigationStore.getState().togglePinnedFlow(flow.id); }}
          />
        </div>
      ))}
    </>
  );
}

export interface NavShowArchivedProps extends NavSectionProps {
  readonly savedFlows: readonly FlowSummary[];
}

/** Shows or hides archived projects and flows. No dead control: only once something listed is archived. */
export function NavShowArchived(props: NavShowArchivedProps): ReactElement | null {
  const { compact, savedFlows } = props;
  const { t } = useI18n();
  const projects = useProjectStore((state) => state.projects);
  const showArchived = useNavigationStore((state) => state.showArchived);
  if (compact || !(anySidebarItemArchived(projects) || anySidebarItemArchived(savedFlows))) {
    return null;
  }
  return (
    <button
      type="button"
      {...part('button', { variant: 'ghost', size: 'sm' })}
      data-testid="sidebar-show-archived"
      aria-pressed={showArchived}
      onClick={(): void => { useNavigationStore.getState().setShowArchived(!showArchived); }}
      className="mt-2 flex h-7 w-full cursor-pointer items-center gap-2 rounded-md px-2.5 text-left text-2xs text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground"
    >
      <Icon name="archive" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
      {t(showArchived ? 'shell.sidebar.hideArchived' : 'shell.sidebar.showArchived')}
    </button>
  );
}
