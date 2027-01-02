import { createContext, useCallback, useContext, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { KeyboardEvent, MouseEvent, ReactElement, ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { Button } from '../Button';
import { cn } from '../classNames';
import { focusablesIn, trapTab, useFocusReturn } from '../focusTrap';
import { useI18n } from '../i18n';
import { Protected, slotFollowsTheme, useProtectedLevel } from '../theming/Protected';
import { part } from '../theming/part';
import { useThemeSlot } from '../theming/runtime';
import { useOverlayLayer } from './layers';

interface DialogContextValue {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly titleId: string;
  readonly descriptionId: string;
  readonly hasDescription: boolean;
  readonly registerDescription: () => () => void;
}

const DialogContext = createContext<DialogContextValue | null>(null);

export interface DialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly children: ReactNode;
}

export function Dialog(props: DialogProps): ReactElement | null {
  const titleId = useId();
  const descriptionId = useId();
  const [descriptionCount, setDescriptionCount] = useState<number>(0);
  const { open, onOpenChange, children } = props;

  const registerDescription = useCallback((): (() => void) => {
    setDescriptionCount((count) => count + 1);
    return (): void => {
      setDescriptionCount((count) => Math.max(0, count - 1));
    };
  }, []);

  const contextValue = useMemo(
    (): DialogContextValue => ({
      open,
      onOpenChange,
      titleId,
      descriptionId,
      hasDescription: descriptionCount > 0,
      registerDescription,
    }),
    [descriptionCount, descriptionId, onOpenChange, open, registerDescription, titleId],
  );

  const layer = useOverlayLayer(open);
  useEffect(() => {
    if (!open) {
      return undefined;
    }
    function handleKeyDown(event: globalThis.KeyboardEvent): void {
      // A menu or a hint open inside the dialog closes first; the next Escape closes the dialog.
      if (event.key === 'Escape' && layer.ownsKeys()) {
        event.preventDefault();
        event.stopPropagation();
        onOpenChange(false);
      }
    }
    window.addEventListener('keydown', handleKeyDown, true);
    return (): void => {
      window.removeEventListener('keydown', handleKeyDown, true);
    };
  }, [onOpenChange, open, layer]);

  if (!open) {
    return null;
  }

  return (
    <DialogContext.Provider value={contextValue}>
      {children}
    </DialogContext.Provider>
  );
}

export interface DialogContentProps {
  readonly role?: 'dialog' | 'alertdialog' | undefined;
  readonly ariaLabel?: string | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly showCloseButton?: boolean | undefined;
  readonly children: ReactNode;
}

/**
 * The open dialog keeps the focus: it starts where the caller put it (`autoFocus`) or on the
 * first control, Tab and Shift+Tab go round inside, and on close it goes back to the control
 * that had it before the dialog opened, while that control is still in the document.
 *
 * The panel is the part `dialog` (open), on the part `scrim`. With the role `alertdialog` (an
 * `AlertDialogContent`, a destructive confirmation) the whole surface is guarded (§4.3), from the
 * scrim down. The role does not change while a dialog is open, so the mark is never put on or
 * taken off around a live subtree.
 */
export function DialogContent(props: DialogContentProps): ReactElement {
  const {
    role = 'dialog',
    ariaLabel,
    className,
    testId,
    showCloseButton = true,
    children,
  } = props;
  const ctx = useContext(DialogContext);
  const protectedLevel = useProtectedLevel();
  const { t } = useI18n();
  const rawPlacement = useThemeSlot('dialog.placement');
  const placement =
    role === 'alertdialog' && !slotFollowsTheme('guarded', 'dialog.placement')
      ? 'center'
      : rawPlacement;
  const panelRef = useRef<HTMLDivElement>(null);
  useFocusReturn(panelRef, (panel) => focusablesIn(panel)[0] ?? panel.parentElement);

  const keepFocusInside = (event: KeyboardEvent<HTMLDivElement>): void => {
    trapTab(event, panelRef.current);
  };

  // The backdrop takes the keys too, so a click on it does not let Tab reach the page behind.
  // `m-0`: a dialog rendered inside a `space-y-*` list would take its margin and stop short of the edge.
  const backdrop = {
    ...part('scrim'),
    'data-placement': placement,
    ...(role !== 'alertdialog' && protectedLevel !== null ? { 'data-protected': protectedLevel } : {}),
    className: cn(
      'fixed inset-0 z-50 m-0 flex justify-center overflow-y-auto overscroll-contain bg-scrim p-4 outline-none backdrop-blur-xs',
      placement === 'top' ? 'items-start pt-4 sm:pt-12 lg:pt-16' : 'items-center',
    ),
    tabIndex: -1,
    onKeyDown: keepFocusInside,
    onClick: (event: MouseEvent<HTMLDivElement>): void => {
      if (event.target === event.currentTarget && role !== 'alertdialog') {
        ctx?.onOpenChange(false);
      }
    },
  };

  const panel = (
    <div
      ref={panelRef}
      {...part('dialog', { state: 'open' })}
      data-placement={placement}
      role={role}
      aria-modal="true"
      {...(ariaLabel !== undefined
        ? { 'aria-label': ariaLabel }
        : ctx !== null
          ? { 'aria-labelledby': ctx.titleId }
          : {})}
      {...(ctx !== null && ctx.hasDescription
        ? { 'aria-describedby': ctx.descriptionId }
        : {})}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      className={cn(
        // `isolate`: a theme's decoration stays behind the panel's content (C8).
        'relative isolate flex w-full flex-col overflow-hidden overscroll-contain rounded-xl border border-border bg-popover text-popover-foreground shadow-pop',
        placement === 'top'
          ? 'max-h-[calc(100dvh-2rem)] sm:max-h-[calc(100dvh-4rem)] lg:max-h-[calc(100dvh-5rem)]'
          : 'max-h-[calc(100dvh-2rem)]',
        // `cn` joins without merging, so a caller's own width must replace the default, not compete with it.
        className?.includes('max-w-') === true ? null : 'max-w-lg',
        className,
      )}
    >
      {children}
      {showCloseButton && role !== 'alertdialog' ? (
        <Button
          variant="ghost"
          size="icon-sm"
          ariaLabel={t('ui.dialog.close')}
          onClick={(): void => {
            ctx?.onOpenChange(false);
          }}
          className="absolute right-3 top-3"
        >
          <svg
            aria-hidden="true"
            viewBox="0 0 16 16"
            fill="none"
            stroke="currentColor"
            strokeWidth={1.75}
            strokeLinecap="round"
          >
            <path d="M4 4l8 8M12 4l-8 8" />
          </svg>
        </Button>
      ) : null}
    </div>
  );

  const surface =
    role === 'alertdialog' ? (
      <Protected level="guarded">
        <div {...backdrop}>{panel}</div>
      </Protected>
    ) : (
      <div {...backdrop}>{panel}</div>
    );

  return typeof document !== 'undefined' ? createPortal(surface, document.body) : surface;
}

export interface DialogSectionProps {
  readonly className?: string | undefined;
  readonly children: ReactNode;
}

export function DialogHeader(props: DialogSectionProps): ReactElement {
  return (
    <div
      {...part('dialog-header')}
      className={cn(
        'flex flex-col gap-1 border-b border-border px-5 py-4 pr-10',
        props.className,
      )}
    >
      {props.children}
    </div>
  );
}

export function DialogTitle(props: DialogSectionProps): ReactElement {
  const ctx = useContext(DialogContext);
  return (
    <h2
      {...(ctx !== null ? { id: ctx.titleId } : {})}
      className={cn(
        'text-sm font-semibold tracking-tight text-card-foreground',
        props.className,
      )}
    >
      {props.children}
    </h2>
  );
}

export function DialogDescription(props: DialogSectionProps): ReactElement {
  const ctx = useContext(DialogContext);
  const registerDescription = ctx?.registerDescription;
  useLayoutEffect(() => registerDescription?.(), [registerDescription]);
  return (
    <p
      {...(ctx !== null ? { id: ctx.descriptionId } : {})}
      className={cn('text-xs leading-relaxed text-muted-foreground', props.className)}
    >
      {props.children}
    </p>
  );
}

export function DialogFooter(props: DialogSectionProps): ReactElement {
  return (
    <div
      className={cn(
        'flex items-center justify-end gap-2 border-t border-border px-5 py-3',
        props.className,
      )}
    >
      {props.children}
    </div>
  );
}
