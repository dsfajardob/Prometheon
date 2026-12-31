import { useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import { describeFailure, failureDetailsText } from '@prometheon/contracts';
import type { FailureDescription, FailureInfo } from '@prometheon/contracts';
import { Button } from './Button';
import { useI18n } from './i18n';
import type { MessageKey, MessageParams } from './i18n/types';
import { Protected } from './theming/Protected';
import { part } from './theming/part';
import { cn } from './classNames';

export interface FailureNoticeProps {
  readonly failure: FailureInfo;
  /** What failed, in one line (e.g. "Step 'Spec' failed"); the catalog's title follows it. */
  readonly heading?: string | undefined;
  /** The main next actions (e.g. Retry step, Open the log), drawn after the explanation. */
  readonly actions?: ReactNode | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

type Translate = (key: MessageKey, params?: MessageParams) => string;

/** The next step, naming the failure's own detail (a program, a branch, a reset time) when it has one. */
export function failureNextText(description: FailureDescription, t: Translate, locale: string): string {
  const next = description.nextWith;
  if (next === null) return t(description.keys.next);
  if (next.key === 'failure.rate_limit.nextWith') {
    const time = new Date(next.params.time).toLocaleString(locale, {
      weekday: 'short',
      hour: '2-digit',
      minute: '2-digit',
    });
    return t(next.key, { time });
  }
  return t(next.key, { ...next.params });
}

function AlertGlyph(): ReactElement {
  return (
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
  );
}

/** The raw words behind a failure, with a copy button: what the problem said, its exit status
 * and the last lines of its log. */
function FailureDetails(props: { readonly failure: FailureInfo; readonly testId: string }): ReactElement {
  const { failure, testId } = props;
  const { t } = useI18n();
  const [copied, setCopied] = useState(false);
  // Each line of what it said once: the detail often repeats the summary among its lines.
  const raw = [failure.summary, ...(failure.detail ?? '').split('\n')].map((x) => x.trim()).filter((x) => x !== '');
  const exitCode = failure.exit_code ?? null;
  const tail = failure.log_tail ?? [];
  const said = [...new Set(raw)].join('\n');
  return (
    <div {...part('well')} data-testid={`${testId}-details`} className="mt-2 flex flex-col gap-2 rounded-md bg-muted/50 p-2.5">
      <pre className="whitespace-pre-wrap break-words font-mono text-2xs leading-relaxed text-foreground/90">
        {said}
      </pre>
      {exitCode !== null ? (
        <p className="text-2xs text-muted-foreground tabular-nums">
          {t('failure.exitCode', { code: exitCode })}
        </p>
      ) : null}
      {tail.length > 0 ? (
        <div className="flex flex-col gap-1">
          <p className="text-2xs font-medium text-muted-foreground">{t('failure.logTail')}</p>
          <pre
            data-testid={`${testId}-log-tail`}
            className="max-h-48 overflow-auto whitespace-pre-wrap break-words font-mono text-2xs leading-relaxed text-muted-foreground"
          >
            {tail.join('\n')}
          </pre>
        </div>
      ) : null}
      <div>
        <Button
          variant="ghost"
          size="xs"
          testId={`${testId}-copy`}
          onClick={(): void => {
            void navigator.clipboard?.writeText(failureDetailsText(failure)).then(
              () => {
                setCopied(true);
              },
              () => {
                setCopied(false);
              },
            );
          }}
        >
          {copied ? t('failure.copied') : t('failure.copy')}
        </Button>
      </div>
    </div>
  );
}

/**
 * Why something failed, in plain words: what failed and the catalog's title, why it usually
 * happens, what to do next and the main actions; the problem's own words, its exit status and log
 * tail stay behind "Details". Guarded like every error (§4.3): a theme colors it, never hides it.
 */
export function FailureNotice(props: FailureNoticeProps): ReactElement {
  const { failure, heading, actions, className, testId = 'failure-notice' } = props;
  const { t, locale } = useI18n();
  const [open, setOpen] = useState(false);
  const description = describeFailure(failure);
  const title = t(description.keys.title);
  return (
    <Protected level="guarded">
      <div
        role="alert"
        {...part('alert', { tone: 'danger' })}
        data-testid={testId}
        data-failure-kind={failure.kind}
        className={cn(
          'rounded-lg border border-destructive/40 bg-destructive/10 px-3.5 py-3 text-foreground',
          className,
        )}
      >
        <div className="flex items-start gap-2.5">
          <AlertGlyph />
          <div className="flex min-w-0 flex-1 flex-col gap-1">
            <p data-testid={`${testId}-title`} className="text-sm font-semibold tracking-tight text-destructive">
              {heading !== undefined ? `${heading}: ` : ''}
              <span className="text-foreground">{title}</span>
            </p>
            {description.said !== null ? (
              <p data-testid={`${testId}-said`} className="line-clamp-2 break-words text-xs text-foreground/90">
                <span className="text-muted-foreground">{t('failure.saidLabel')}: </span>
                {description.said}
              </p>
            ) : null}
            <p data-testid={`${testId}-why`} className="text-xs leading-relaxed text-muted-foreground">
              <span className="font-medium text-foreground/80">{t('failure.whyLabel')}: </span>
              {t(description.keys.why)}
            </p>
            <p data-testid={`${testId}-next`} className="text-xs leading-relaxed text-foreground">
              <span className="font-medium">{t('failure.nextLabel')}: </span>
              {failureNextText(description, t, locale)}
            </p>
            <div className="mt-1.5 flex flex-wrap items-center gap-2">
              {actions}
              {description.hasDetails ? (
                <Button
                  variant="ghost"
                  size="xs"
                  ariaPressed={open}
                  testId={`${testId}-details-toggle`}
                  onClick={(): void => {
                    setOpen((was) => !was);
                  }}
                >
                  {open ? t('failure.hideDetails') : t('failure.details')}
                </Button>
              ) : null}
            </div>
            {open ? <FailureDetails failure={failure} testId={testId} /> : null}
          </div>
        </div>
      </div>
    </Protected>
  );
}

export interface FailureReasonLineProps {
  readonly failure: FailureInfo;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

/** One quiet line for a row or a card: the kind's short label, then the problem's own words. The
 * whole explanation is on its title (hover) for a reader who wants it without opening anything. */
export function FailureReasonLine(props: FailureReasonLineProps): ReactElement {
  const { failure, className, testId } = props;
  const { t, locale } = useI18n();
  const description = describeFailure(failure);
  const short = t(description.keys.short);
  const tip = [t(description.keys.title), description.said, failureNextText(description, t, locale)]
    .filter((x): x is string => x !== null && x !== '')
    .join('\n');
  return (
    <span
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      data-failure-kind={failure.kind}
      title={tip}
      className={cn('block min-w-0 truncate text-2xs text-status-error', className)}
    >
      {short}
      {description.said !== null ? <span className="text-muted-foreground"> · {description.said}</span> : null}
    </span>
  );
}
