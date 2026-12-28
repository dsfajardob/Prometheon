import type { ReactElement } from 'react';
import { Button, Protected, Tooltip, TooltipContent, TooltipTrigger, useI18n } from '@prometheon/ui';
import { OctagonX } from 'lucide-react';
import { SidebarFooter } from '../../SidebarFooter';
import type { NavSectionProps } from './navPageMeta';
import type { StopEverything } from './useStopEverything';

export interface NavFooterActionsProps extends NavSectionProps {
  /** From `useStopEverything`, called by the navigation that draws this. */
  readonly stop: StopEverything;
}

/** Announces a failed stop. Always present, so it is announced in compact form too. */
export function NavStopAlert(props: NavFooterActionsProps): ReactElement {
  const { compact, stop } = props;
  return (
    <Protected level="guarded">
      <p
        role="alert" data-testid="sidebar-stop-everything-error"
        className={compact || stop.error === null ? 'sr-only' : 'shrink-0 px-3 pt-1 text-xs text-status-error'}
      >
        {stop.error !== null ? stop.hint : ''}
      </p>
    </Protected>
  );
}

/** Stop everything, in the destructive color; in compact form a failed stop puts a dot on it. */
export function NavStopButton(props: NavFooterActionsProps): ReactElement {
  const { compact, stop } = props;
  const { t } = useI18n();
  return (
    <Protected level="guarded" as="span">
      <Tooltip>
        <TooltipTrigger>
          <Button
            type="button" variant="ghost" size="icon" testId="sidebar-stop-everything"
            ariaLabel={t('shell.sidebar.stopEverything')} ariaBusy={stop.stopping} disabled={stop.stopping} onClick={stop.stop}
            className="relative text-status-error hover:bg-status-error/12 hover:text-status-error"
          >
            <OctagonX aria-hidden="true" />
            {compact && stop.error !== null ? (
              <span data-testid="sidebar-stop-everything-error-dot" aria-hidden="true" className="absolute right-1 top-1 size-1.5 rounded-full bg-status-error" />
            ) : null}
          </Button>
        </TooltipTrigger>
        <TooltipContent side="top">{stop.stopping ? t('shell.sidebar.stopping') : stop.error !== null ? stop.hint : t('shell.sidebar.stopEverythingHint', { hint: stop.hint })}</TooltipContent>
      </Tooltip>
    </Protected>
  );
}

/** Stop everything with its alert, then the local server, Plans, Help, Theme and Settings. */
export function NavFooterActions(props: NavFooterActionsProps): ReactElement {
  const { orientation, compact } = props;
  return (
    <>
      <NavStopAlert {...props} />
      {/* A bar keeps its actions in one row, compact or not. */}
      <SidebarFooter compact={orientation === 'vertical' && compact}>
        <NavStopButton {...props} />
      </SidebarFooter>
    </>
  );
}
