import type { ReactElement } from 'react';
import { Button } from './Button';

export interface ErrorBannerProps {
  readonly title?: string;
  readonly messages: readonly string[];
  readonly onDismiss?: () => void;
  readonly testId?: string;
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

export function ErrorBanner(props: ErrorBannerProps): ReactElement | null {
  const { title = 'Error', messages, onDismiss, testId } = props;

  if (messages.length === 0) {
    return null;
  }

  const keyedMessages = buildKeyedMessages(messages);

  return (
    <div
      role="alert"
      data-testid={testId}
      className="rounded-lg border border-rose-500/40 bg-rose-950/55 px-3.5 py-2.5 text-rose-100"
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
            className="mt-0.5 h-4 w-4 shrink-0 text-rose-400"
          >
            <circle cx={8} cy={8} r={6.25} />
            <path d="M8 4.75V8.5" />
            <circle cx={8} cy={11.25} r={0.5} fill="currentColor" />
          </svg>
          <div className="min-w-0 flex-1">
            <p className="text-xs font-semibold tracking-wide text-rose-200">
              {title}
            </p>
            <ul className="mt-1 list-disc space-y-0.5 pl-4 text-xs leading-relaxed text-rose-200/90">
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
            size="sm"
            onClick={onDismiss}
            ariaLabel="Dismiss error"
            title="Dismiss"
            className="shrink-0 px-1.5 text-rose-300 hover:bg-rose-500/20 hover:text-rose-100"
          >
            <svg
              aria-hidden="true"
              viewBox="0 0 16 16"
              fill="none"
              stroke="currentColor"
              strokeWidth={1.75}
              strokeLinecap="round"
              className="h-3.5 w-3.5"
            >
              <path d="M4 4l8 8M12 4l-8 8" />
            </svg>
          </Button>
        ) : null}
      </div>
    </div>
  );
}
