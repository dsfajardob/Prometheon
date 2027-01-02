import { useSyncExternalStore } from 'react';
import type { ReactElement } from 'react';
import type { ThemePartTone, ThemeSlotValues } from '@prometheon/contracts';
import { Button } from '../Button';
import { cn } from '../classNames';
import { useI18n } from '../i18n';
import { StatusIndicator } from '../StatusBadge';
import type { StatusShape } from '../statusGlyphs';
import { part } from '../theming/part';
import { useThemeSlot } from '../theming/runtime';

export type ToastTone = 'info' | 'success' | 'warning' | 'error';

export interface ToastAction {
  readonly label: string;
  readonly onClick: () => void;
}

export interface ToastEntry {
  readonly id: string;
  readonly title: string;
  readonly description?: string | undefined;
  readonly tone: ToastTone;
  readonly action?: ToastAction | undefined;
}

export interface ToastOptions {
  readonly description?: string | undefined;
  readonly tone?: ToastTone | undefined;
  readonly durationMs?: number | undefined;
  readonly action?: ToastAction | undefined;
}

type ToastListener = () => void;

const toastListeners = new Set<ToastListener>();
let toastQueue: readonly ToastEntry[] = [];
let toastCounter = 0;

function emitToastChange(): void {
  for (const listener of toastListeners) {
    listener();
  }
}

export function dismissToast(id: string): void {
  const next = toastQueue.filter((entry) => entry.id !== id);
  if (next.length !== toastQueue.length) {
    toastQueue = next;
    emitToastChange();
  }
}

export function clearToasts(): void {
  if (toastQueue.length > 0) {
    toastQueue = [];
    emitToastChange();
  }
}

function pushToast(title: string, options?: ToastOptions): string {
  toastCounter += 1;
  const id = `toast-${String(toastCounter)}`;
  const entry: ToastEntry = {
    id,
    title,
    description: options?.description,
    tone: options?.tone ?? 'info',
    action: options?.action,
  };
  toastQueue = [...toastQueue.slice(-3), entry];
  emitToastChange();

  const durationMs = options?.durationMs ?? 4500;
  if (durationMs > 0 && typeof setTimeout === 'function') {
    setTimeout(() => {
      dismissToast(id);
    }, durationMs);
  }
  return id;
}

export interface ToastApi {
  (title: string, options?: ToastOptions): string;
  readonly success: (title: string, options?: Omit<ToastOptions, 'tone'>) => string;
  readonly error: (title: string, options?: Omit<ToastOptions, 'tone'>) => string;
  readonly warning: (title: string, options?: Omit<ToastOptions, 'tone'>) => string;
  readonly info: (title: string, options?: Omit<ToastOptions, 'tone'>) => string;
  readonly dismiss: (id: string) => void;
  readonly clear: () => void;
}

function toastCallable(title: string, options?: ToastOptions): string {
  return pushToast(title, options);
}

toastCallable.success = function toastSuccess(
  title: string,
  options?: Omit<ToastOptions, 'tone'>,
): string {
  return pushToast(title, { ...options, tone: 'success' });
};

toastCallable.error = function toastError(
  title: string,
  options?: Omit<ToastOptions, 'tone'>,
): string {
  // An error stays long enough to be read and acted on.
  return pushToast(title, { durationMs: 9000, ...options, tone: 'error' });
};

toastCallable.warning = function toastWarning(
  title: string,
  options?: Omit<ToastOptions, 'tone'>,
): string {
  return pushToast(title, { ...options, tone: 'warning' });
};

toastCallable.info = function toastInfo(
  title: string,
  options?: Omit<ToastOptions, 'tone'>,
): string {
  return pushToast(title, { ...options, tone: 'info' });
};

toastCallable.dismiss = dismissToast;
toastCallable.clear = clearToasts;

export const toast: ToastApi = toastCallable;

function subscribeToasts(listener: ToastListener): () => void {
  toastListeners.add(listener);
  return (): void => {
    toastListeners.delete(listener);
  };
}

function getToastsSnapshot(): readonly ToastEntry[] {
  return toastQueue;
}

/**
 * The glyph of a toast's tone. A shape, not only a colour: several looks share the colours of
 * success and running, or of warning and error.
 */
function toastShape(tone: ToastTone): StatusShape {
  switch (tone) {
    case 'success':
      return 'done';
    case 'warning':
      return 'blocked';
    case 'error':
      return 'failed';
    case 'info':
      return 'idle';
    default:
      return tone satisfies never;
  }
}

/** The tone of the part `toast`: an error toast is the tone `danger`. */
function toastPartTone(tone: ToastTone): ThemePartTone<'toast'> {
  switch (tone) {
    case 'info':
    case 'success':
    case 'warning':
      return tone;
    case 'error':
      return 'danger';
    default:
      return tone satisfies never;
  }
}

function toastCornerClass(corner: ThemeSlotValues['toast.corner']): string {
  switch (corner) {
    case 'bottom-right':
      return 'bottom-4 right-4';
    case 'bottom-left':
      return 'bottom-4 left-4';
    case 'top-right':
      return 'top-4 right-4';
    case 'top-left':
      return 'top-4 left-4';
    case 'bottom-center':
      return 'bottom-4 left-1/2 -translate-x-1/2';
    default:
      return corner satisfies never;
  }
}

/**
 * Pure. The `bottom` of a box fixed to a bottom corner of the window, clear of the dock and the
 * command line below it (in any corner: on a narrow window the dock reaches the corners too).
 */
export function bottomClearance(
  navModel: ThemeSlotValues['nav.model'],
  commandModel: ThemeSlotValues['command.model'],
): string | undefined {
  const below = [navModel === 'dock' ? 'var(--dock-clearance)' : null, commandModel === 'line' ? 'var(--command-line-height)' : null]
    .filter((gap): gap is string => gap !== null);
  return below.length === 0 ? undefined : `calc(${below.join(' + ')} + 1rem)`;
}

/** `bottomClearance` for the theme worn now. */
export function useBottomClearance(): string | undefined {
  return bottomClearance(useThemeSlot('nav.model'), useThemeSlot('command.model'));
}

export function Toaster(): ReactElement | null {
  const entries = useSyncExternalStore(
    subscribeToasts,
    getToastsSnapshot,
    getToastsSnapshot,
  );
  const { t } = useI18n();
  const corner = useThemeSlot('toast.corner');
  const navModel = useThemeSlot('nav.model');
  const commandModel = useThemeSlot('command.model');

  if (entries.length === 0) {
    return null;
  }

  const isBottomCorner =
    corner === 'bottom-center' ||
    corner === 'bottom-left' ||
    corner === 'bottom-right';
  const bottom = isBottomCorner ? bottomClearance(navModel, commandModel) : undefined;
  const dockOffsetStyle = bottom !== undefined ? { bottom } : undefined;

  return (
    <div
      aria-live="polite"
      data-testid="prometheon-toaster"
      data-corner={corner}
      {...(dockOffsetStyle !== undefined ? { style: dockOffsetStyle } : {})}
      className={cn(
        'pointer-events-none fixed z-50 flex max-w-sm flex-col gap-2',
        toastCornerClass(corner),
      )}
    >
      {entries.map((entry) => {
        return (
          <div
            key={entry.id}
            role="status"
            {...part('toast', { tone: toastPartTone(entry.tone) })}
            data-testid={`toast-item-${entry.id}`}
            // `relative isolate`: a theme's decoration stays behind the toast's content (C8).
            className="pointer-events-auto relative isolate flex items-start justify-between gap-3 rounded-lg border border-border bg-popover/95 px-3.5 py-2.5 text-popover-foreground shadow-pop backdrop-blur-md"
          >
            <div className="flex min-w-0 flex-1 items-start gap-2">
              <StatusIndicator shape={toastShape(entry.tone)} className="mt-0.5 shrink-0" />
              {/* The words take the toast's own ink: a look that recolours the part keeps them legible. */}
              <div className="min-w-0 flex-1">
                <p className="text-xs font-medium">
                  {entry.title}
                </p>
                {entry.description !== undefined &&
                entry.description.length > 0 ? (
                  <p className="mt-0.5 text-2xs leading-4 opacity-80">
                    {entry.description}
                  </p>
                ) : null}
              </div>
            </div>
            <div className="flex shrink-0 items-center gap-1">
              {entry.action !== undefined ? (
                <Button
                  variant="secondary"
                  size="xs"
                  testId={`toast-action-${entry.id}`}
                  onClick={(): void => {
                    entry.action?.onClick();
                    dismissToast(entry.id);
                  }}
                >
                  {entry.action.label}
                </Button>
              ) : null}
              <Button
                variant="ghost"
                size="icon-sm"
                ariaLabel={t('ui.toast.dismiss')}
                onClick={(): void => {
                  dismissToast(entry.id);
                }}
                className="size-6"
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
          </div>
        );
      })}
    </div>
  );
}
