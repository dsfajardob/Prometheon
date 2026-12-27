import type { ReactElement } from 'react';
import type { ProjectId } from '@prometheon/contracts';
import {
  APP_PAGES,
  selectAttentionCount,
  useAttentionStore,
  useNavigationStore,
  useRunTelemetryStore,
} from '@prometheon/domain';
import { useI18n } from '@prometheon/ui';
import { getNavPageMeta, navItemClassName } from './navPageMeta';
import type { NavSectionProps } from './navPageMeta';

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

export interface NavPrimaryItemsProps extends NavSectionProps {
  /** Home pressed while Home is open leaves the open project: it is called with null. */
  readonly onOpenProject: (projectId: ProjectId | null) => void;
}

/** Every page of `APP_PAGES`, with Home's count of what needs you and Watch's live dot. */
export function NavPrimaryItems(props: NavPrimaryItemsProps): ReactElement {
  const { compact, onOpenProject } = props;
  const { t } = useI18n();
  const activePage = useNavigationStore((state) => state.activePage);
  const attentionCount = useAttentionStore(selectAttentionCount);

  return (
    <>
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
                onOpenProject(null);
              }
            }}
            className={navItemClassName(props, isActive)}
            {...(ariaCurrent !== undefined
              ? { 'aria-current': ariaCurrent }
              : {})}
          >
            {meta.icon}
            {!compact ? (
              <span className="truncate">{t(meta.label)}</span>
            ) : null}
            {page === 'home' && attentionCount > 0 ? (
              compact ? (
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
              <WatchLiveIndicator compact={compact} />
            ) : null}
          </button>
        );
      })}
    </>
  );
}
