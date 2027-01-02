import type { ReactElement, ReactNode } from 'react';
import { useConnectionStore, useDisclaimerStore, useNavigationStore } from '@prometheon/domain';
import type { ConnectionReach } from '@prometheon/domain';
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger, Icon, StatusIndicator, ThemeToggle, part, useI18n } from '@prometheon/ui';
import type { MessageKey, StatusShape } from '@prometheon/ui';
import { preloadForAppPage } from './lazyRoutes';
import { openKeyboardShortcuts } from './search/appShortcuts';

const REACH: Readonly<Record<ConnectionReach, { readonly shape: StatusShape; readonly label: MessageKey }>> = {
  online: { shape: 'done', label: 'shell.server.online' },
  connecting: { shape: 'waiting', label: 'shell.server.connecting' },
  offline: { shape: 'failed', label: 'shell.server.offline' },
};

const PLANS_LINK = { page: 'plans', label: 'shell.page.plans', testId: 'nav-item-plans', icon: <Icon name="gauge" className="h-4 w-4" aria-hidden="true" /> } as const;

const SETTINGS_LINK = { page: 'settings', label: 'shell.page.settings', testId: 'nav-item-settings', icon: <Icon name="settings" className="h-4 w-4" aria-hidden="true" /> } as const;

export interface SidebarFooterProps {
  readonly compact: boolean;
  /** Direction the Help menu prefers to open: `'above'` in bottom-anchored sidebars, `'below'` in top bars. */
  readonly menuSide?: 'above' | 'below' | undefined;
  /** Drawn first: the sidebar's Stop everything. */
  readonly children?: ReactNode;
}

/** The sidebar's last row: the local server's state, Plans, the Help menu, the theme and Settings. */
export function SidebarFooter(props: SidebarFooterProps): ReactElement {
  const { compact, menuSide = 'above', children } = props;
  const activePage = useNavigationStore((state) => state.activePage);
  const reach = useConnectionStore((state) => state.reach);
  const { t } = useI18n();
  const serverStatusLabel = t(REACH[reach].label);
  const link = (item: typeof PLANS_LINK | typeof SETTINGS_LINK): ReactElement => (
    <button
      key={item.page} type="button"
      {...part('nav-item', { variant: 'sidebar', state: { current: activePage === item.page } })}
      data-testid={item.testId} aria-label={t(item.label)} title={t(item.label)}
      {...(activePage === item.page ? { 'aria-current': 'page' as const } : {})}
      onPointerEnter={(): void => { preloadForAppPage(item.page); }}
      onFocus={(): void => { preloadForAppPage(item.page); }}
      onClick={(): void => { useNavigationStore.getState().setActivePage(item.page); }}
      className={activePage === item.page
        ? 'inline-flex size-8 cursor-pointer items-center justify-center rounded-md bg-primary/14 text-primary transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
        : 'inline-flex size-8 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'}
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
      <button
        type="button"
        {...part('nav-item', { variant: 'sidebar', state: { current: activePage === 'diagnostics' } })}
        data-testid="sidebar-server-status"
        data-reach={reach}
        aria-label={serverStatusLabel}
        title={t('shell.server.openDiagnostics', { status: serverStatusLabel })}
        {...(activePage === 'diagnostics' ? { 'aria-current': 'page' as const } : {})}
        onPointerEnter={(): void => { preloadForAppPage('diagnostics'); }}
        onFocus={(): void => { preloadForAppPage('diagnostics'); }}
        onClick={(): void => { useNavigationStore.getState().setActivePage('diagnostics'); }}
        className={activePage === 'diagnostics'
          ? 'inline-flex size-8 shrink-0 cursor-pointer items-center justify-center rounded-md bg-primary/14 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
          : 'inline-flex size-8 shrink-0 cursor-pointer items-center justify-center rounded-md transition-colors hover:bg-sidebar-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'}
      >
        <StatusIndicator shape={REACH[reach].shape} />
      </button>
      {compact ? null : <span className="flex-1" />}
      {link(PLANS_LINK)}
      {/* Help: the Glossary, the execution disclaimer and the keyboard shortcuts. */}
      <DropdownMenu>
        <DropdownMenuTrigger
          variant="ghost" ariaLabel={t('shell.help')} testId="nav-help-menu"
          className={`size-8! justify-center px-0! ${activePage === 'glossary' ? 'bg-primary/14 text-primary' : 'hover:bg-sidebar-accent hover:text-sidebar-accent-foreground'}`}
        >
          <Icon name="help-circle" className="h-4 w-4" aria-hidden="true" />
        </DropdownMenuTrigger>
        <DropdownMenuContent testId="nav-help-menu-content" side={menuSide} align="end">
          <div role="menu" aria-label={t('shell.help')} className="flex flex-col gap-0.5">
            <DropdownMenuItem testId="help-menu-glossary" onSelect={(): void => { useNavigationStore.getState().openGlossary(null); }}>{t('shell.page.glossary')}</DropdownMenuItem>
            <DropdownMenuItem testId="help-menu-disclaimer" onSelect={(): void => { useDisclaimerStore.getState().openPrompt(); }}>{t('shell.help.disclaimer')}</DropdownMenuItem>
            <DropdownMenuItem testId="help-menu-shortcuts" onSelect={openKeyboardShortcuts}>{t('shell.help.shortcuts')}</DropdownMenuItem>
          </div>
        </DropdownMenuContent>
      </DropdownMenu>
      <ThemeToggle compact />
      {link(SETTINGS_LINK)}
    </div>
  );
}
