import type { ReactElement, ReactNode } from 'react';
import { useConnectionStore, useNavigationStore } from '@prometheon/domain';
import type { AppPage, ConnectionReach } from '@prometheon/domain';
import { StatusIndicator, ThemeToggle } from '@prometheon/ui';
import type { StatusShape } from '@prometheon/ui';
import { CircleQuestionMark, Gauge, Settings } from 'lucide-react';

const REACH: Readonly<Record<ConnectionReach, { readonly shape: StatusShape; readonly label: string }>> = {
  online: { shape: 'done', label: 'Local server: connected' },
  connecting: { shape: 'waiting', label: 'Local server: connecting' },
  offline: { shape: 'failed', label: 'Local server: not reachable' },
};

const LINKS: readonly { readonly page: AppPage; readonly label: string; readonly testId: string; readonly icon: ReactElement }[] = [
  { page: 'plans', label: 'Plans', testId: 'nav-item-plans', icon: <Gauge className="h-4 w-4" aria-hidden="true" /> },
  // Help is the Glossary page: the words the app uses, explained.
  { page: 'glossary', label: 'Help', testId: 'nav-item-glossary', icon: <CircleQuestionMark className="h-4 w-4" aria-hidden="true" /> },
];

const SETTINGS_LINK = { page: 'settings', label: 'Settings', testId: 'nav-item-settings', icon: <Settings className="h-4 w-4" aria-hidden="true" /> } as const;

export interface SidebarFooterProps {
  readonly compact: boolean;
  /** Drawn first: the sidebar's Stop everything. */
  readonly children?: ReactNode;
}

/** The sidebar's last row: the local server's state, Plans, Help, the theme and Settings. Reads nothing of its own. */
export function SidebarFooter(props: SidebarFooterProps): ReactElement {
  const { compact, children } = props;
  const activePage = useNavigationStore((state) => state.activePage);
  const reach = useConnectionStore((state) => state.reach);
  const link = (item: (typeof LINKS)[number] | typeof SETTINGS_LINK): ReactElement => (
    <button
      key={item.page} type="button" data-testid={item.testId} aria-label={item.label} title={item.label}
      {...(activePage === item.page ? { 'aria-current': 'page' as const } : {})}
      onClick={(): void => { useNavigationStore.getState().setActivePage(item.page); }}
      className={activePage === item.page
        ? 'inline-flex size-8 cursor-pointer items-center justify-center rounded-md bg-primary/14 text-primary transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40'
        : 'inline-flex size-8 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40'}
    >
      {item.icon}
    </button>
  );
  return (
    <div
      data-testid="sidebar-theme-footer"
      className={compact ? 'flex shrink-0 flex-col items-center justify-center gap-1 p-2' : 'flex shrink-0 items-center gap-px px-1.5 py-2'}
    >
      {children}
      <span
        role="img" data-testid="sidebar-server-status" data-reach={reach} aria-label={REACH[reach].label} title={REACH[reach].label}
        className="inline-flex size-5 shrink-0 items-center justify-center"
      >
        <StatusIndicator shape={REACH[reach].shape} />
      </span>
      {compact ? null : <span className="flex-1" />}
      {LINKS.map(link)}
      <ThemeToggle compact />
      {link(SETTINGS_LINK)}
    </div>
  );
}
