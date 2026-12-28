import type { ReactElement, ReactNode } from 'react';
import { Icon, Protected, cn, part } from '@prometheon/ui';

export interface PackNoticeProps {
  /** Notice heading (e.g. `Install the theme "Phosphor"?`). */
  readonly title: string;
  /** Who made the pack and that Prometheon did not make or review it. */
  readonly authorLine: string;
  /** Optional update details (version change, new touches, author change). */
  readonly updateLines?: readonly string[] | undefined;
  /** Plain-language summary of what the pack changes, its limits, and how to recover. */
  readonly summaryLines?: readonly string[] | undefined;
  /** Extra locked blocks (e.g. raw CSS notice, compatibility note, or plugin trust review). */
  readonly children?: ReactNode;
  readonly testId?: string | undefined;
  readonly className?: string | undefined;
}

/**
 * Shared locked third-party pack notice (§6.8, §10.1, D-099). Always wears the built-in look
 * (`<Protected level="locked">`) and renders manifest text strictly as plain text.
 */
export function PackNotice(props: PackNoticeProps): ReactElement {
  const {
    title,
    authorLine,
    updateLines = [],
    summaryLines = [],
    children,
    testId = 'pack-notice',
    className,
  } = props;

  return (
    <Protected level="locked">
      <section
        aria-label={title}
        data-testid={testId}
        {...part('well')}
        className={cn(
          'space-y-2.5 rounded-lg border border-border bg-muted/50 p-4 text-xs text-foreground',
          className,
        )}
      >
        <div className="flex items-start gap-2.5">
          <Icon name="shield-alert" aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-status-warning" />
          <div className="min-w-0 flex-1 space-y-1.5">
            <h3 className="text-sm font-semibold tracking-tight text-foreground" data-testid={`${testId}-title`}>
              {title}
            </h3>
            <p className="text-muted-foreground" data-testid={`${testId}-author`}>
              {authorLine}
            </p>
            {updateLines.length > 0 ? (
              <div className="space-y-1 pt-0.5 text-foreground" data-testid={`${testId}-updates`}>
                {updateLines.map((line, idx) => (
                  <p key={`${idx}:${line}`} className="font-medium">
                    {line}
                  </p>
                ))}
              </div>
            ) : null}
            {summaryLines.length > 0 ? (
              <div className="space-y-1 pt-0.5 text-foreground" data-testid={`${testId}-summary`}>
                {summaryLines.map((line, idx) => (
                  <p key={`${idx}:${line}`}>{line}</p>
                ))}
              </div>
            ) : null}
            {children !== undefined && children !== null ? (
              <div className="space-y-2 pt-1">{children}</div>
            ) : null}
          </div>
        </div>
      </section>
    </Protected>
  );
}
