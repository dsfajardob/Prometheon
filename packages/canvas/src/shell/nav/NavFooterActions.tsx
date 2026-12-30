import type { ReactElement } from 'react';
import { Button, Icon, Protected, Tooltip, TooltipContent, TooltipTrigger, useI18n, useThemeSlot } from '@prometheon/ui';
import { SidebarFooter } from '../../SidebarFooter';
import type { NavSectionProps } from './navPageMeta';
import type { StopEverything } from './useStopEverything';

export interface NavFooterActionsProps extends NavSectionProps {
  /** From `useStopEverything`, called by the navigation that draws this. */
  readonly stop: StopEverything;
  /** Explicit placement for the Help menu (`'below'` for top bars, `'above'` for bottom sidebars). */
  readonly menuSide?: 'above' | 'below' | undefined;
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
  const { orientation, compact, stop } = props;
  const { t } = useI18n();
  // Read outside `<Protected>` so a theme requesting `stop.model: round` styles the guarded button.
  const stopModel = useThemeSlot('stop.model');
  const tooltipText = stop.stopping
    ? t('shell.sidebar.stopping')
    : stop.error !== null
      ? stop.hint
      : t('shell.sidebar.stopEverythingHint', { hint: stop.hint });

  if (stopModel === 'round') {
    const isHorizontal = orientation === 'horizontal';
    return (
      <Protected level="guarded" as="span">
        <span
          data-stop-model="round"
          className={isHorizontal
            ? 'inline-flex shrink-0 flex-col items-center gap-0.5'
            : 'inline-flex shrink-0 flex-col items-center gap-1'}
        >
          <Tooltip>
            <TooltipTrigger>
              <Button
                type="button" variant="destructive" size="icon" testId="sidebar-stop-everything"
                ariaLabel={t('shell.sidebar.stopEverything')} ariaBusy={stop.stopping} disabled={stop.stopping} onClick={stop.stop}
                className={isHorizontal
                  ? 'relative size-7 rounded-full bg-destructive text-destructive-foreground shadow-sm hover:bg-destructive/90 active:bg-destructive/80'
                  : 'relative size-11 rounded-full bg-destructive text-destructive-foreground shadow-sm hover:bg-destructive/90 active:bg-destructive/80'}
              >
                <Icon name="octagon-x" className={isHorizontal ? 'h-3.5 w-3.5' : 'h-5 w-5'} aria-hidden="true" />
                {compact && stop.error !== null ? (
                  <span
                    data-testid="sidebar-stop-everything-error-dot"
                    aria-hidden="true"
                    className={isHorizontal
                      ? 'absolute top-0.5 right-0.5 size-1.5 rounded-full bg-destructive-foreground ring-1 ring-destructive'
                      : 'absolute top-1.5 right-1.5 size-2 rounded-full bg-destructive-foreground ring-2 ring-destructive'}
                  />
                ) : null}
              </Button>
            </TooltipTrigger>
            <TooltipContent side="top">{tooltipText}</TooltipContent>
          </Tooltip>
          <span
            aria-hidden="true"
            className={isHorizontal
              ? 'max-w-14 truncate text-center text-4xs leading-none font-medium text-destructive'
              : 'max-w-14 truncate text-center text-4xs leading-tight font-medium text-destructive'}
          >
            {t('shell.sidebar.stopEverything')}
          </span>
        </span>
      </Protected>
    );
  }

  return (
    <Protected level="guarded" as="span">
      <Tooltip>
        <TooltipTrigger>
          <Button
            type="button" variant="ghost" size="icon" testId="sidebar-stop-everything"
            ariaLabel={t('shell.sidebar.stopEverything')} ariaBusy={stop.stopping} disabled={stop.stopping} onClick={stop.stop}
            className="relative text-status-error hover:bg-status-error/12 hover:text-status-error"
          >
            <Icon name="octagon-x" aria-hidden="true" />
            {compact && stop.error !== null ? (
              <span data-testid="sidebar-stop-everything-error-dot" aria-hidden="true" className="absolute right-1 top-1 size-1.5 rounded-full bg-status-error" />
            ) : null}
          </Button>
        </TooltipTrigger>
        <TooltipContent side="top">{tooltipText}</TooltipContent>
      </Tooltip>
    </Protected>
  );
}

/** Stop everything with its alert, then the local server, Plans, Help, Theme and Settings. */
export function NavFooterActions(props: NavFooterActionsProps): ReactElement {
  const { orientation, compact, menuSide } = props;
  const resolvedMenuSide = menuSide ?? (orientation === 'horizontal' ? 'below' : 'above');
  return (
    <>
      <NavStopAlert {...props} />
      {/* A bar keeps its actions in one row, compact or not. */}
      <SidebarFooter compact={orientation === 'vertical' && compact} menuSide={resolvedMenuSide}>
        <NavStopButton {...props} />
      </SidebarFooter>
    </>
  );
}
