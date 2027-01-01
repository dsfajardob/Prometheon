import type { ReactElement } from 'react';
import {
  flowRunGoesOn, selectNavSection, sessionsGroupOf, useNavigationStore, useRunTelemetryStore, useRunningLinesStore, useSessionStore,
  useWatchWallStore,
} from '@prometheon/domain';
import type { AppPage } from '@prometheon/domain';
import { Icon } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';

/**
 * A page's nav item pressed. Home always leaves the open project; pressed again, a page goes back
 * to its first screen: Projects to the list of projects, Flows from a flow to the list of flows
 * (both used to do nothing). A leave guard that holds the page holds the rest too.
 */
export function goToNavPage(page: AppPage, openProject: (projectId: null) => void): void {
  const wasOn = useNavigationStore.getState().activePage === page;
  useNavigationStore.getState().setActivePage(page);
  if (useNavigationStore.getState().activePage !== page) return;
  if (wasOn) useNavigationStore.getState().reselectPage();
  if (page === 'home' || (page === 'projects' && wasOn)) openProject(null);
}

/** The navigation item of the page shown: a session lights Sessions, wherever it was opened from. */
export function useNavSection(): AppPage {
  return useNavigationStore(selectNavSection);
}

/**
 * Whether work goes on now: a session runs, an agent works (in a session waiting for the person
 * too, as Sessions or Home read them), or a flow run waits or runs. Sessions' live dot reads it;
 * each read is a boolean, so an update re-renders the dot only when this answer changes.
 */
export function useWorkGoesOn(): boolean {
  const runGoesOn = useRunTelemetryStore((state) => flowRunGoesOn(state.runStatus));
  const sessionRuns = useSessionStore((state) => state.sessions.some((session) =>
    session.child_of == null && session.deleted_at_utc_ms == null && sessionsGroupOf(session.status) === 'running'));
  const agentsOnWall = useWatchWallStore((state) => state.agents.length > 0);
  const agentsOnHome = useRunningLinesStore((state) => Object.values(state.bySession).some((agents) => agents.length > 0));
  return runGoesOn || sessionRuns || agentsOnWall || agentsOnHome;
}

/** How a navigation lays out its sections: a column (sidebar, rail) or a bar (top bar, dock). */
export type NavOrientation = 'vertical' | 'horizontal';

/** Where an item's label sits relative to its icon: beside (sidebar, topbar), under (rail, dock), or hidden. */
export type NavLabelPlacement = 'beside' | 'under' | 'none';

/**
 * What every navigation section is told about where it is drawn. A section holds no width,
 * collapse or resize logic: those belong to the navigation that places it.
 */
export interface NavSectionProps {
  readonly orientation: NavOrientation;
  /** Icons without labels, as the folded sidebar draws them. */
  readonly compact: boolean;
  /** Label placement relative to the icon; defaults to `'none'` when `compact`, else `'beside'`. */
  readonly labels?: NavLabelPlacement | undefined;
}

/** Resolves effective label placement from `NavSectionProps`. */
export function resolveNavLabelPlacement(layout: NavSectionProps): NavLabelPlacement {
  if (layout.labels !== undefined) return layout.labels;
  return layout.compact ? 'none' : 'beside';
}

export interface NavPageMeta {
  readonly label: MessageKey;
  readonly testId: string;
  readonly icon: ReactElement;
}

export function getNavPageMeta(page: AppPage): NavPageMeta {
  switch (page) {
    case 'home':
      return {
        label: 'shell.page.home',
        testId: 'nav-item-home',
        icon: <Icon name="home" className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'projects':
      return {
        label: 'shell.page.projects',
        testId: 'nav-item-projects',
        icon: <Icon name="folder-git-2" className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'search':
      return {
        label: 'shell.page.search',
        testId: 'nav-item-search',
        icon: <Icon name="search" className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'dashboard':
      return {
        label: 'shell.page.dashboard',
        testId: 'nav-item-dashboard',
        icon: (
          <Icon name="layout-dashboard" className="h-4 w-4 shrink-0" aria-hidden="true" />
        ),
      };
    case 'sessions':
      return {
        label: 'shell.page.sessions',
        testId: 'nav-item-sessions',
        icon: <Icon name="activity" className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'agents':
      return {
        label: 'shell.page.agents',
        testId: 'nav-item-agents',
        icon: <Icon name="bot" className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'library':
      return {
        label: 'shell.page.library',
        testId: 'nav-item-library',
        icon: <Icon name="book-open" className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'flows':
      return {
        label: 'shell.page.flows',
        testId: 'nav-item-flows',
        icon: <Icon name="git-branch" className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'builder':
      return {
        label: 'shell.page.builder',
        testId: 'nav-item-builder',
        icon: <Icon name="sparkles" className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'settings':
      return {
        label: 'shell.page.settings',
        testId: 'nav-item-settings',
        icon: <Icon name="settings" className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'glossary':
      return {
        label: 'shell.page.glossary',
        testId: 'nav-item-glossary',
        icon: <Icon name="book-a" className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'plans':
      return {
        label: 'shell.page.plans',
        testId: 'nav-item-plans',
        icon: <Icon name="gauge" className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'diagnostics':
      return {
        label: 'shell.page.diagnostics',
        testId: 'nav-item-diagnostics',
        icon: <Icon name="stethoscope" className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    case 'compare':
      return {
        label: 'shell.page.compare',
        testId: 'nav-item-compare',
        icon: <Icon name="git-compare" className="h-4 w-4 shrink-0" aria-hidden="true" />,
      };
    default:
      return page satisfies never;
  }
}

/**
 * One place in a navigation, a page of the app or a plugin page: full width in a column, its own
 * width in a bar, stacked icon-over-label (`under`), or a square icon key (`none` / `compact`).
 */
export function navItemClassName(layout: NavSectionProps, active: boolean): string {
  const placement = resolveNavLabelPlacement(layout);
  const focus = 'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40';
  switch (placement) {
    case 'none': {
      const width = layout.orientation === 'vertical' ? 'w-full' : 'w-9 shrink-0';
      const height = layout.orientation === 'vertical' ? 'h-8' : 'h-10';
      return active
        ? `relative isolate flex ${height} ${width} cursor-pointer items-center justify-center rounded-md bg-primary/14 text-primary transition-colors ${focus}`
        : `relative isolate flex ${height} ${width} cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground ${focus}`;
    }
    case 'under': {
      const width = layout.orientation === 'vertical' ? 'w-full' : 'min-w-14 shrink-0';
      return active
        ? `relative isolate flex min-h-10 ${width} cursor-pointer flex-col items-center justify-center gap-0.5 rounded-lg bg-primary/14 px-2.5 py-1 text-3xs leading-tight font-medium text-foreground transition-colors ${focus} [&>svg]:text-primary`
        : `relative isolate flex min-h-10 ${width} cursor-pointer flex-col items-center justify-center gap-0.5 rounded-lg px-2.5 py-1 text-3xs leading-tight text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground ${focus}`;
    }
    case 'beside': {
      const width = layout.orientation === 'vertical' ? 'w-full' : 'shrink-0';
      return active
        ? `relative isolate flex h-8 ${width} cursor-pointer items-center gap-2.5 rounded-md bg-primary/14 px-2.5 text-mid font-medium text-foreground transition-colors ${focus} [&>svg]:text-primary`
        : `relative isolate flex h-8 ${width} cursor-pointer items-center gap-2.5 rounded-md px-2.5 text-mid text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground ${focus}`;
    }
    default:
      return placement satisfies never;
  }
}
