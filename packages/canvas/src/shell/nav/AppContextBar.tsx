import { useMemo } from 'react';
import type { ReactElement } from 'react';
import { createPlanMeterClient, useNavigationStore, useProjectStore } from '@prometheon/domain';
import type { PlanMeterClient, Spec002ApiClient } from '@prometheon/domain';
import { IconContext, part, useI18n } from '@prometheon/ui';
import { SessionDuration } from '../../components/SessionDuration';
import type { AppSidebarProps } from '../../AppSidebar';
import { SidebarFooter } from '../../SidebarFooter';
import { resolveApiBaseUrl } from '../../origin';
import { ContextBarQuotaStrip } from './ContextBarQuotaStrip';
import { NavBrand } from './NavBrand';
import { NavFooterActions } from './NavFooterActions';
import { SessionStatusDot, useOpenSession } from './OpenSessionHeading';
import { getNavPageMeta } from './navPageMeta';
import { useStopEverything } from './useStopEverything';

export interface AppContextBarProps extends AppSidebarProps {
  /** Omits Stop everything when paired with a rail that draws Stop everything at its own foot. */
  readonly hideStop?: boolean | undefined;
}

/** Container layout class when `NavFooterActions` / `SidebarFooter` sits in a top bar. */
export const TOP_FOOTER_WRAP_CLASS: string = 'flex shrink-0 items-center';

export function resolveNavPlanMeterClient(
  planMeterClient: PlanMeterClient | null | undefined,
  spec002Client: Spec002ApiClient | undefined,
): PlanMeterClient | null {
  if (planMeterClient !== undefined) return planMeterClient;
  return spec002Client === undefined ? null : createPlanMeterClient(resolveApiBaseUrl());
}

/**
 * The bar's title: the open session's name with its status dot and live duration (a session
 * page), else the page's or project's name. Its own component, so a session's refresh re-renders
 * it alone.
 */
function ContextBarHeading(props: { readonly screenTitle: string }): ReactElement {
  const session = useOpenSession();
  const title = session !== null ? session.title : props.screenTitle;
  return (
    <span data-testid="context-bar-heading" className="flex min-w-16 flex-1 items-center gap-2">
      {session !== null ? <SessionStatusDot session={session} testId="context-bar-session-dot" /> : null}
      <span data-testid="context-bar-title" title={title} className="min-w-0 truncate text-mid font-semibold tracking-tight">
        {title}
      </span>
      {session !== null ? (
        <SessionDuration session={session} testId="context-bar-session-duration" className="text-xs opacity-75" />
      ) : null}
    </span>
  );
}

/**
 * Purely informative top context bar for `rail` and `dock`: brand mark, current screen title (an
 * open session's with its status dot and live duration), live Claude / Antigravity / Codex quota
 * strip, Stop everything, and utility actions.
 */
export function AppContextBar(props: AppContextBarProps): ReactElement {
  const { spec002Client, recoveryClient, hideStop = false } = props;
  const { t } = useI18n();
  const activePage = useNavigationStore((s) => s.activePage);
  const projects = useProjectStore((s) => s.projects);
  const activeProjectId = useProjectStore((s) => s.activeProjectId);

  const planMeterClient = useMemo<PlanMeterClient | null>(
    () => resolveNavPlanMeterClient(props.planMeterClient, spec002Client),
    [props.planMeterClient, spec002Client],
  );
  const stop = useStopEverything(recoveryClient);

  const activeProject = useMemo(
    () => projects.find((p) => p.id === activeProjectId) ?? null,
    [projects, activeProjectId],
  );
  const pageLabel = t(getNavPageMeta(activePage).label);
  const screenTitle = activePage === 'projects' && activeProject !== null ? activeProject.name : pageLabel;

  return (
    <header
      {...part('context-bar')}
      data-testid="app-context-bar"
      aria-label={t('shell.contextBar.label')}
      style={{ height: 'var(--nav-bar-height)' }}
      className="relative z-30 isolate flex w-full min-w-0 shrink-0 items-center gap-1.5 border-b border-sidebar-border bg-sidebar px-2 text-sidebar-foreground select-none min-[860px]:gap-2 min-[860px]:px-3"
    >
      <IconContext context="nav">
        {/* In rail mode AppRail renders NavBrand at its top; in dock mode mount the compact brand mark here. */}
        {!hideStop ? (
          <span className="flex shrink-0 items-center">
            <NavBrand orientation="horizontal" compact />
          </span>
        ) : null}
        {/* The title takes the bar's ink, which a theme may set on the part. */}
        <ContextBarHeading screenTitle={screenTitle} />

        <ContextBarQuotaStrip client={planMeterClient} />

        <div className={TOP_FOOTER_WRAP_CLASS}>
          {hideStop ? (
            <SidebarFooter compact={false} menuSide="below" />
          ) : (
            <NavFooterActions orientation="horizontal" compact menuSide="below" stop={stop} />
          )}
        </div>
      </IconContext>
    </header>
  );
}
