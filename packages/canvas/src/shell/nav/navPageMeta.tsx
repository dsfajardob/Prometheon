import type { ReactElement } from 'react';
import type { AppPage } from '@prometheon/domain';
import { Icon } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';

/** How a navigation lays out its sections: a column (sidebar, rail) or a bar (top bar, dock). */
export type NavOrientation = 'vertical' | 'horizontal';

/**
 * What every navigation section is told about where it is drawn. A section holds no width,
 * collapse or resize logic: those belong to the navigation that places it.
 */
export interface NavSectionProps {
  readonly orientation: NavOrientation;
  /** Icons without labels, as the folded sidebar draws them. */
  readonly compact: boolean;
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
    case 'watch':
      return {
        label: 'shell.page.watch',
        testId: 'nav-item-watch',
        icon: <Icon name="eye" className="h-4 w-4 shrink-0" aria-hidden="true" />,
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
 * width in a bar, and a square icon key in compact form.
 */
export function navItemClassName(layout: NavSectionProps, active: boolean): string {
  const width = layout.orientation === 'vertical' ? 'w-full' : layout.compact ? 'w-8 shrink-0' : 'shrink-0';
  if (layout.compact) {
    return active
      ? `relative flex h-8 ${width} cursor-pointer items-center justify-center rounded-md bg-primary/14 text-primary transition-colors`
      : `relative flex h-8 ${width} cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground`;
  }
  return active
    ? `relative flex h-8 ${width} cursor-pointer items-center gap-2.5 rounded-md bg-primary/14 px-2.5 text-mid font-medium text-foreground transition-colors [&>svg]:text-primary`
    : `relative flex h-8 ${width} cursor-pointer items-center gap-2.5 rounded-md px-2.5 text-mid text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground`;
}
