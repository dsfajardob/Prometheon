import { useCallback, useEffect, useRef, useState } from 'react';
import type { KeyboardEvent, MouseEvent as ReactMouseEvent, ReactElement, ReactNode } from 'react';
import { Button } from './Button';
import { useI18n } from './i18n';
import { cn, isDialogOpen, isEditableElementFocused } from './classNames';
import { trapTab, useFocusReturn } from './focusTrap';
import { part } from './theming/part';
import { useThemeSlot } from './theming/runtime';

export interface DrawerShellProps {
  readonly title: string;
  readonly subtitle?: string | undefined;
  readonly onClose: () => void;
  readonly headerActions?: ReactNode | undefined;
  readonly children: ReactNode;
  readonly testId?: string | undefined;
  readonly resizable?: boolean | undefined;
  readonly defaultWidth?: number | undefined;
  readonly minWidth?: number | undefined;
  readonly maxWidth?: number | undefined;
  /**
   * Remembers the width in localStorage under this key (one key per kind of drawer). With it the
   * drawer may grow up to the window minus the app's sidebar; without it nothing is stored.
   */
  readonly storageKey?: string | undefined;
  /**
   * The drawer covers the page content: it takes the focus on open and keeps Tab inside until it
   * closes. A drawer docked beside the canvas (the default) does neither.
   */
  readonly overlay?: boolean | undefined;
  /** Which side the drawer docks against; defaults to the `inspector.side` theme slot. */
  readonly side?: 'left' | 'right' | undefined;
}

/** The app sidebar's width (`w-60`): a remembered width never covers it on wide screens. */
const SIDEBAR_PX = 240;
/** Rail/collapsed chrome clearance when the full sidebar is collapsed or the drawer overlays the page. */
const NARROW_CHROME_PX = 56;
const WIDE_BREAKPOINT_PX = 768;
const KEYBOARD_RESIZE_STEP_PX = 16;

/** The widest a drawer may be: its `maxWidth`, and with a `storageKey` the room the window leaves. */
function upperWidth(
  maxWidth: number,
  minWidth: number,
  storageKey: string | undefined,
  overlay: boolean,
): number {
  if (storageKey === undefined) return maxWidth;
  const reserved = overlay || window.innerWidth < WIDE_BREAKPOINT_PX ? NARROW_CHROME_PX : SIDEBAR_PX;
  return Math.max(minWidth, Math.min(maxWidth, window.innerWidth - reserved));
}

function persistWidth(storageKey: string | undefined, width: number): void {
  if (storageKey === undefined) return;
  try {
    localStorage.setItem(storageKey, String(width));
  } catch {
    // Storage refused: the width lasts until the drawer closes.
  }
}

/** The stored width, clamped; a missing or unreadable value is ignored. */
function readWidth(storageKey: string | undefined, fallback: number, min: number, max: number): number {
  if (storageKey === undefined) return fallback;
  let stored = Number.NaN;
  try {
    stored = Number.parseInt(localStorage.getItem(storageKey) ?? '', 10);
  } catch {
    // Storage refused: the default width.
  }
  return Math.max(min, Math.min(max, Number.isFinite(stored) ? stored : fallback));
}

/**
 * The drawers mounted now, oldest first. Escape closes only the newest (DESIGN §5.5): a drawer
 * opened over another one is dismissed before it, whichever registered its listener first.
 */
const openDrawers: object[] = [];

export function DrawerShell(props: DrawerShellProps): ReactElement {
  const { t } = useI18n();
  const {
    title,
    subtitle,
    onClose,
    headerActions,
    children,
    testId,
    resizable = true,
    defaultWidth = 420,
    minWidth = 320,
    maxWidth = 560,
    storageKey,
    overlay = false,
  } = props;

  const slotSide = useThemeSlot('inspector.side');
  const side = props.side ?? slotSide;
  const isLeft = side === 'left';
  const [dragging, setDragging] = useState(false);

  const currentUpper = upperWidth(maxWidth, minWidth, storageKey, overlay);

  const [widthPx, setWidthPx] = useState<number>(() =>
    readWidth(storageKey, defaultWidth, minWidth, currentUpper),
  );
  const dragStateRef = useRef<{ startX: number; startWidth: number } | null>(
    null,
  );
  const dragCleanupRef = useRef<(() => void) | null>(null);

  useEffect(() => (): void => {
    dragCleanupRef.current?.();
  }, []);

  // On close the focus goes back to the opener when it was inside the drawer.
  const panelRef = useRef<HTMLElement>(null);
  useFocusReturn(panelRef, overlay ? (panel): HTMLElement => panel : null);

  const onCloseRef = useRef(onClose);
  useEffect(() => {
    onCloseRef.current = onClose;
  }, [onClose]);

  // Registered once per mount, so a new `onClose` on each render never makes a drawer newer.
  useEffect(() => {
    const self = {};
    openDrawers.push(self);
    function handleKeyDown(event: globalThis.KeyboardEvent): void {
      if (event.key !== 'Escape' || event.defaultPrevented) {
        return;
      }
      if (openDrawers.at(-1) !== self || isEditableElementFocused(event.target)) {
        return;
      }
      if (isDialogOpen()) {
        return;
      }
      event.preventDefault();
      onCloseRef.current();
    }

    window.addEventListener('keydown', handleKeyDown);
    return (): void => {
      window.removeEventListener('keydown', handleKeyDown);
      const at = openDrawers.indexOf(self);
      if (at >= 0) openDrawers.splice(at, 1);
    };
  }, []);

  const handleResizeStart = useCallback(
    (event: ReactMouseEvent<HTMLDivElement>): void => {
      if (!resizable) {
        return;
      }
      event.preventDefault();
      dragStateRef.current = {
        startX: event.clientX,
        startWidth: widthPx,
      };
      const upper = upperWidth(maxWidth, minWidth, storageKey, overlay);
      let latest = widthPx;

      setDragging(true);

      function handleMouseMove(moveEvent: globalThis.MouseEvent): void {
        const drag = dragStateRef.current;
        if (drag === null) {
          return;
        }
        const delta = isLeft
          ? moveEvent.clientX - drag.startX
          : drag.startX - moveEvent.clientX;
        const clamped = Math.max(
          minWidth,
          Math.min(upper, Math.round(drag.startWidth + delta)),
        );
        latest = clamped;
        setWidthPx(clamped);
      }

      function handleMouseUp(): void {
        dragStateRef.current = null;
        dragCleanupRef.current = null;
        setDragging(false);
        persistWidth(storageKey, latest);
        window.removeEventListener('mousemove', handleMouseMove);
        window.removeEventListener('mouseup', handleMouseUp);
      }

      dragCleanupRef.current = (): void => {
        window.removeEventListener('mousemove', handleMouseMove);
        window.removeEventListener('mouseup', handleMouseUp);
      };
      window.addEventListener('mousemove', handleMouseMove);
      window.addEventListener('mouseup', handleMouseUp);
    },
    [isLeft, maxWidth, minWidth, overlay, resizable, storageKey, widthPx],
  );

  const handleResizeKeyDown = useCallback(
    (event: KeyboardEvent<HTMLDivElement>): void => {
      if (!resizable) {
        return;
      }
      const upper = upperWidth(maxWidth, minWidth, storageKey, overlay);
      const step = event.shiftKey ? KEYBOARD_RESIZE_STEP_PX * 3 : KEYBOARD_RESIZE_STEP_PX;
      let next: number | null = null;
      if (event.key === 'ArrowLeft') {
        next = widthPx + (isLeft ? -step : step);
      } else if (event.key === 'ArrowRight') {
        next = widthPx + (isLeft ? step : -step);
      } else if (event.key === 'Home') {
        next = minWidth;
      } else if (event.key === 'End') {
        next = upper;
      }
      if (next === null) {
        return;
      }
      event.preventDefault();
      const clamped = Math.max(minWidth, Math.min(upper, Math.round(next)));
      setWidthPx(clamped);
      persistWidth(storageKey, clamped);
    },
    [isLeft, maxWidth, minWidth, overlay, resizable, storageKey, widthPx],
  );

  return (
    // The part `drawer`, open (it is drawn only while open), docked beside the page or over it.
    <aside
      ref={panelRef}
      {...part('drawer', { variant: overlay ? 'overlay' : 'inline', state: 'open' })}
      data-side={side}
      {...(overlay
        ? {
            tabIndex: -1,
            onKeyDown: (event: KeyboardEvent<HTMLElement>): void => {
              trapTab(event, panelRef.current);
            },
          }
        : {})}
      aria-label={title}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      style={{ width: `${String(widthPx)}px` }}
      className={cn(
        'relative flex h-full shrink-0 flex-col outline-none border-border bg-background text-foreground shadow-pop',
        isLeft ? 'border-r' : 'border-l',
        overlay
          ? 'max-w-[calc(100vw-3.5rem)]'
          : storageKey === undefined
            ? 'max-w-[45vw]'
            : 'max-w-[calc(100vw-3.5rem)] md:max-w-[calc(100vw-15rem)]',
      )}
    >
      <header className="flex items-start justify-between gap-3 border-b border-border px-4 py-3">
        <div className="min-w-0 flex-1">
          <h2 className="truncate text-sm font-semibold tracking-tight text-card-foreground">
            {title}
          </h2>
          {subtitle !== undefined && subtitle.length > 0 ? (
            <p className="mt-0.5 truncate font-mono text-xs text-muted-foreground">
              {subtitle}
            </p>
          ) : null}
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          {headerActions !== undefined ? (
            <div className="flex items-center gap-1.5">{headerActions}</div>
          ) : null}
          <Button
            variant="ghost"
            size="icon-sm"
            onClick={(): void => {
              onClose();
            }}
            ariaLabel={t('ui.drawer.close')}
            title={t('ui.drawer.closeHint')}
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
        </div>
      </header>
      {resizable ? (
        <div
          role="separator"
          tabIndex={0}
          aria-orientation="vertical"
          aria-label={t('ui.drawer.resize')}
          aria-valuemin={minWidth}
          aria-valuemax={currentUpper}
          aria-valuenow={widthPx}
          data-testid="drawer-resize-handle"
          {...part('resize-handle', { variant: 'vertical', state: dragging ? 'dragging' : undefined })}
          onMouseDown={handleResizeStart}
          onKeyDown={handleResizeKeyDown}
          className={cn(
            'absolute inset-y-0 w-2 cursor-col-resize transition-colors hover:bg-primary/30 focus-visible:bg-primary/40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45 active:bg-primary/50',
            isLeft ? '-right-1' : '-left-1',
          )}
        />
      ) : null}
      <div className="prometheon-sidebar-scroll min-h-0 flex-1 overflow-y-auto overscroll-contain p-4">
        {children}
      </div>
    </aside>
  );
}
