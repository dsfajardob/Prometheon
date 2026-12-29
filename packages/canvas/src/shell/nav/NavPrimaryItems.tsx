import type { ReactElement } from 'react';
import type { ProjectId, ThemePartVariant } from '@prometheon/contracts';
import {
  APP_PAGES,
  selectAttentionCount,
  useAttentionStore,
  useNavigationStore,
  useRunTelemetryStore,
} from '@prometheon/domain';
import { part, useI18n } from '@prometheon/ui';
import { preloadForAppPage } from '../../lazyRoutes';
import { getNavPageMeta, navItemClassName, resolveNavLabelPlacement } from './navPageMeta';
import type { NavLabelPlacement, NavSectionProps } from './navPageMeta';

// Isolated subscriber so 30 Hz run telemetry never re-renders the sidebar navigation shell.
function WatchLiveIndicator(props: {
  readonly placement: NavLabelPlacement;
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
        props.placement !== 'beside'
          ? 'absolute top-1.5 right-1.5 h-2 w-2 rounded-full bg-status-success animate-pulse ring-2 ring-sidebar'
          : 'ml-auto h-2 w-2 shrink-0 rounded-full bg-status-success animate-pulse'
      }
    />
  );
}

export interface NavPrimaryItemsProps extends NavSectionProps {
  /** Home pressed while Home is open leaves the open project: it is called with null. */
  readonly onOpenProject: (projectId: ProjectId | null) => void;
  /** Contract `nav-item` variant (`'sidebar'` by default; `'rail'` / `'dock'` / `'topbar'` for other nav models). */
  readonly itemVariant?: ThemePartVariant<'nav-item'> | undefined;
  /** Marks each rendered item as a `[` shortcut focus target (`data-nav-focus-target="true"`). */
  readonly focusTarget?: boolean | undefined;
}

/** Every page of `APP_PAGES`, with Home's count of what needs you and Watch's live dot. */
export function NavPrimaryItems(props: NavPrimaryItemsProps): ReactElement {
  const { onOpenProject, itemVariant = 'sidebar', focusTarget = false } = props;
  const { t } = useI18n();
  const activePage = useNavigationStore((state) => state.activePage);
  const attentionCount = useAttentionStore(selectAttentionCount);
  const placement = resolveNavLabelPlacement(props);
  const showLabel = placement !== 'none';

  return (
    <>
      {APP_PAGES.map((page) => {
        const meta = getNavPageMeta(page);
        const label = t(meta.label);
        const isActive = activePage === page;
        const hasAttention = page === 'home' && attentionCount > 0;

        return (
          <button
            key={page}
            type="button"
            {...part('nav-item', { variant: itemVariant, state: { current: isActive, attention: hasAttention } })}
            {...(focusTarget ? { 'data-nav-focus-target': 'true' } : {})}
            data-testid={meta.testId}
            title={label}
            {...(!showLabel ? { 'aria-label': label } : {})}
            onPointerEnter={(): void => { preloadForAppPage(page); }}
            onFocus={(): void => { preloadForAppPage(page); }}
            onClick={(): void => {
              useNavigationStore.getState().setActivePage(page);
              if (
                page === 'home' &&
                useNavigationStore.getState().activePage === 'home'
              ) {
                onOpenProject(null);
              }
            }}
            className={navItemClassName(props, isActive)}
            {...(isActive ? { 'aria-current': 'page' as const } : {})}
          >
            {meta.icon}
            {showLabel ? (
              <span className={placement === 'under' ? 'max-w-full truncate' : 'truncate'}>{label}</span>
            ) : null}
            {hasAttention ? (
              placement === 'none' ? (
                <span
                  data-testid="nav-home-attention-count"
                  aria-label={t('shell.sidebar.needYou', { count: attentionCount })}
                  className="absolute top-1.5 right-1.5 h-2 w-2 rounded-full bg-status-warning ring-2 ring-sidebar"
                />
              ) : placement === 'under' ? (
                <span
                  data-testid="nav-home-attention-count"
                  aria-label={t('shell.sidebar.needYou', { count: attentionCount })}
                  className="absolute top-1 right-1 rounded-full bg-status-warning/16 px-1 py-0.5 text-4xs leading-none font-medium tabular-nums text-status-warning"
                >
                  {String(attentionCount)}
                </span>
              ) : (
                <span
                  data-testid="nav-home-attention-count"
                  className="ml-auto rounded-full bg-status-warning/16 px-1.5 py-0.5 text-3xs leading-none font-medium tabular-nums text-status-warning"
                >
                  {String(attentionCount)}
                </span>
              )
            ) : null}
            {page === 'watch' ? (
              <WatchLiveIndicator placement={placement} />
            ) : null}
          </button>
        );
      })}
    </>
  );
}
