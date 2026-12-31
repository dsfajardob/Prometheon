import { useEffect, useRef } from 'react';
import type { ReactElement } from 'react';
import { Button } from './Button';
import { useI18n } from './i18n';
import { toast } from './overlays/Toast';
import { Protected } from './theming/Protected';
import { part } from './theming/part';

export interface ErrorBannerProps {
  readonly title?: string | undefined;
  readonly messages: readonly string[];
  readonly onDismiss?: (() => void) | undefined;
  readonly testId?: string | undefined;
  /** The dismiss button's test id; `${testId}-dismiss` when a test id is given. */
  readonly dismissTestId?: string | undefined;
}

/**
 * An error the person cannot see where it appears (scrolled away, under a fold) is also raised
 * as an error toast, with a button that brings the banner into view: a failed action is never
 * told only off-screen. A banner that is not drawn at all (a hidden tab) raises nothing; the
 * toast goes when the banner does.
 */
function useOffscreenToast(ref: { readonly current: HTMLElement | null }, title: string, text: string, showLabel: string): void {
  useEffect(() => {
    const el = ref.current;
    if (el === null || text.length === 0 || typeof IntersectionObserver === 'undefined') return undefined;
    let raised: string | null = null;
    const observer = new IntersectionObserver((entries) => {
      observer.disconnect();
      if (entries.some((entry) => entry.isIntersecting) || el.getClientRects().length === 0) return;
      raised = toast.error(title, {
        description: text,
        action: {
          label: showLabel,
          onClick: (): void => {
            el.scrollIntoView({ block: 'center' });
          },
        },
      });
    });
    observer.observe(el);
    return (): void => {
      observer.disconnect();
      if (raised !== null) toast.dismiss(raised);
    };
  }, [ref, title, text, showLabel]);
}

interface KeyedMessage {
  readonly key: string;
  readonly text: string;
}

function buildKeyedMessages(
  messages: readonly string[],
): readonly KeyedMessage[] {
  const occurrences = new Map<string, number>();
  const keyed: KeyedMessage[] = [];

  for (const text of messages) {
    const count = occurrences.get(text) ?? 0;
    occurrences.set(text, count + 1);
    keyed.push({
      key: count === 0 ? text : `${text}#${String(count)}`,
      text,
    });
  }

  return keyed;
}

/** An error or a refusal: guarded (§4.3), marked on its own alert, which keeps its place. */
export function ErrorBanner(props: ErrorBannerProps): ReactElement | null {
  const { title = 'Error', messages, onDismiss, testId, dismissTestId } = props;
  const { t } = useI18n();
  const ref = useRef<HTMLDivElement>(null);
  useOffscreenToast(ref, title, messages.join('\n'), t('failure.action.show'));

  if (messages.length === 0) {
    return null;
  }

  const keyedMessages = buildKeyedMessages(messages);

  return (
    <Protected level="guarded">
      <div
        ref={ref}
        role="alert"
        {...part('alert', { tone: 'danger' })}
        {...(testId !== undefined ? { 'data-testid': testId } : {})}
        className="rounded-lg border border-destructive/40 bg-destructive/10 px-3.5 py-2.5 text-foreground"
      >
        <div className="flex items-start justify-between gap-3">
          <div className="flex min-w-0 flex-1 items-start gap-2">
            <svg
              aria-hidden="true"
              viewBox="0 0 16 16"
              fill="none"
              stroke="currentColor"
              strokeWidth={1.75}
              strokeLinecap="round"
              strokeLinejoin="round"
              className="mt-0.5 size-4 shrink-0 text-destructive"
            >
              <circle cx={8} cy={8} r={6.25} />
              <path d="M8 4.75V8.5" />
              <circle cx={8} cy={11.25} r={0.5} fill="currentColor" />
            </svg>
            <div className="min-w-0 flex-1">
              <p className="text-xs font-semibold tracking-tight text-destructive">
                {title}
              </p>
              <ul className="mt-1 flex list-disc flex-col gap-0.5 pl-4 text-xs leading-relaxed text-foreground/90">
                {keyedMessages.map((entry) => (
                  <li key={entry.key} className="break-words">
                    {entry.text}
                  </li>
                ))}
              </ul>
            </div>
          </div>
          {onDismiss !== undefined ? (
            <Button
              variant="ghost"
              size="icon-sm"
              onClick={(): void => {
                onDismiss();
              }}
              ariaLabel={t('ui.error.dismiss')}
              title={t('ui.common.dismiss')}
              testId={dismissTestId ?? (testId !== undefined ? `${testId}-dismiss` : undefined)}
              className="shrink-0 text-destructive hover:bg-destructive/15 hover:text-destructive"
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
      </div>
    </Protected>
  );
}
