import { useEffect, useRef } from 'react';
import type { KeyboardEvent as ReactKeyboardEvent, MouseEvent as ReactMouseEvent, PointerEvent as ReactPointerEvent, ReactElement, ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { Button, Icon, isEditableElementFocused, part, trapTab, useFocusReturn, useI18n } from '@prometheon/ui';

/** One Unified/Split and wrap choice for every reviewer: a card's and a step's. */
export const REVIEWER_LAYOUT_KEY = 'prometheon.card-diff.layout.v1';

export interface ReviewerOverlayProps {
  readonly title: ReactNode;
  /** A quiet line beside the title: a card code, a folder and its two commits. */
  readonly subtitle?: ReactNode | undefined;
  /** Controls at the end of the header, before Close. */
  readonly headerActions?: ReactNode | undefined;
  readonly ariaLabel: string;
  readonly onClose: () => void;
  readonly testId?: string | undefined;
  readonly children: ReactNode;
}

/** Whether `panel` is the newest dialog on the page: a dialog opened over it keeps Escape. */
function isNewestDialog(panel: HTMLElement | null): boolean {
  if (panel === null) return false;
  const dialogs = document.querySelectorAll('[role="dialog"], [role="alertdialog"]');
  return dialogs[dialogs.length - 1] === panel;
}

/** Whether a comment, a note or another text box inside `panel` holds text the person typed, or a picture they pasted. */
export function holdsDraft(panel: HTMLElement | null): boolean {
  if (panel === null) return false;
  if (panel.querySelector('[data-draft-attachment]') !== null) return true;
  return [...panel.querySelectorAll('textarea')].some((box) => box.value.trim().length > 0);
}

/**
 * The reviewer as almost a page: it covers the window but a small margin, over a scrim, with its
 * title and actions on one row and the reviewer below. Escape or a click on the scrim (pressed
 * and released there) closes it, except while a field has the focus, a text box holds a draft or
 * a dialog is open over it; Close always does. Tab stays inside.
 */
export function ReviewerOverlay(props: ReviewerOverlayProps): ReactElement {
  const { title, subtitle, headerActions, ariaLabel, onClose, testId, children } = props;
  const { t } = useI18n();
  const panelRef = useRef<HTMLDivElement>(null);
  const onCloseRef = useRef(onClose);
  /** The press began on the scrim: a press inside that ends on the margin is not a click outside. */
  const pressedOnScrimRef = useRef(false);
  useEffect(() => { onCloseRef.current = onClose; }, [onClose]);
  useFocusReturn(panelRef, (panel) => panel);

  useEffect(() => {
    const onKey = (event: KeyboardEvent): void => {
      if (event.key !== 'Escape' || event.defaultPrevented || isEditableElementFocused(event.target)) return;
      if (!isNewestDialog(panelRef.current) || holdsDraft(panelRef.current)) return;
      event.preventDefault();
      onCloseRef.current();
    };
    window.addEventListener('keydown', onKey);
    return (): void => { window.removeEventListener('keydown', onKey); };
  }, []);

  const surface = (
    <div
      {...part('scrim')}
      className="fixed inset-0 z-50 m-0 flex bg-scrim p-2 outline-none backdrop-blur-xs sm:p-4"
      onPointerDown={(event: ReactPointerEvent<HTMLDivElement>): void => { pressedOnScrimRef.current = event.target === event.currentTarget; }}
      onClick={(event: ReactMouseEvent<HTMLDivElement>): void => {
        const outside = pressedOnScrimRef.current && event.target === event.currentTarget;
        pressedOnScrimRef.current = false;
        if (outside && !holdsDraft(panelRef.current)) onClose();
      }}
    >
      <div
        ref={panelRef}
        {...part('dialog', { state: 'open' })}
        role="dialog"
        aria-modal="true"
        aria-label={ariaLabel}
        tabIndex={-1}
        data-testid={testId}
        onKeyDown={(event: ReactKeyboardEvent<HTMLDivElement>): void => { trapTab(event, panelRef.current); }}
        className="relative isolate flex min-h-0 w-full flex-col overflow-hidden rounded-xl border border-border bg-popover text-popover-foreground shadow-pop outline-none"
      >
        <header className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1 px-4 py-2.5">
          <h2 className="min-w-0 truncate text-sm font-semibold tracking-tight text-foreground">{title}</h2>
          {subtitle !== undefined ? <span className="min-w-0 truncate font-mono text-xs tabular-nums text-muted-foreground">{subtitle}</span> : null}
          <div className="ml-auto flex items-center gap-2">
            {headerActions}
            <Button variant="ghost" size="icon-sm" testId={testId === undefined ? undefined : `${testId}-close`} ariaLabel={t('cardDiff.closeReview')} title={t('cardDiff.closeReview')} onClick={onClose}>
              <Icon name="x" />
            </Button>
          </div>
        </header>
        <div className="flex min-h-0 flex-1 flex-col bg-background">{children}</div>
      </div>
    </div>
  );
  return typeof document !== 'undefined' ? createPortal(surface, document.body) : surface;
}
