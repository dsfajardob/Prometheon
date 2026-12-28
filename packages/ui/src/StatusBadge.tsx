import type { ReactElement } from 'react';
import type { NodeRunStatus, RunStatus, ThemePartStatus } from '@prometheon/contracts';
import { Badge } from './Badge';
import type { BadgeTone } from './Badge';
import { cn } from './classNames';
import { useI18n } from './i18n';
import type { MessageKey } from './i18n';
import { part } from './theming/part';

export type UiRunStatus = RunStatus;

export type UiNodeStatus = NodeRunStatus;

export type UiQuotaKind = 'Healthy' | 'Warning' | 'Exhausted';

export interface RunStatusBadgeProps {
  readonly status: UiRunStatus;
  readonly testId?: string | undefined;
}

export interface NodeStatusBadgeProps {
  readonly status: UiNodeStatus;
  readonly testId?: string | undefined;
}

export interface QuotaStatusBadgeProps {
  readonly kind: UiQuotaKind;
  readonly detail?: string | undefined;
  readonly testId?: string | undefined;
}

interface StatusPresentation {
  readonly tone: BadgeTone;
  readonly label: MessageKey;
  readonly dotClass: string;
}

interface ShapedPresentation {
  readonly tone: BadgeTone;
  readonly label: MessageKey;
  readonly shape: StatusShape;
}

/** One geometric shape per state, so a state reads without its color. */
export type StatusShape =
  | 'running'
  | 'done'
  | 'waiting'
  | 'blocked'
  | 'failed'
  | 'skipped'
  | 'stuck'
  | 'idle';

export interface StatusIndicatorProps {
  readonly shape: StatusShape;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

const STROKE = {
  fill: 'none',
  stroke: 'currentColor',
  strokeWidth: 2,
  strokeLinecap: 'round',
  strokeLinejoin: 'round',
} as const;

function shapeColor(shape: StatusShape): string {
  switch (shape) {
    case 'running':
      return 'text-status-running animate-pulse';
    case 'done':
      return 'text-status-success';
    case 'failed':
      return 'text-status-error';
    case 'blocked':
    case 'stuck':
      return 'text-status-warning';
    case 'waiting':
    case 'skipped':
    case 'idle':
      return 'text-status-idle';
    default:
      return shape satisfies never;
  }
}

/**
 * The run status a shape stands for, as the theme contract folds them (`statuses`): the paint is
 * shared, the shape and its word stay.
 */
function shapeStatus(shape: StatusShape): ThemePartStatus<'status-glyph'> {
  switch (shape) {
    case 'idle':
    case 'waiting':
    case 'skipped':
      return 'idle';
    case 'running':
      return 'running';
    case 'blocked':
    case 'stuck':
      return 'blocked';
    case 'done':
      return 'done';
    case 'failed':
      return 'failed';
    default:
      return shape satisfies never;
  }
}

function shapeArt(shape: StatusShape): ReactElement {
  switch (shape) {
    case 'running':
      return <circle cx={6} cy={6} r={5} fill="currentColor" />;
    case 'done':
      return <path d="M2 6.5 4.8 9.2 10 3" {...STROKE} />;
    case 'waiting':
      return (
        <>
          <circle cx={6} cy={6} r={4.5} {...STROKE} strokeWidth={1.5} />
          <path d="M6 1.5a4.5 4.5 0 0 0 0 9Z" fill="currentColor" />
        </>
      );
    case 'blocked':
      return <rect x={1.5} y={1.5} width={9} height={9} rx={1.5} fill="currentColor" />;
    case 'failed':
      return <path d="M2.5 2.5 9.5 9.5M9.5 2.5 2.5 9.5" {...STROKE} />;
    case 'skipped':
      return <rect x={1.5} y={5} width={9} height={2} rx={1} fill="currentColor" />;
    case 'stuck':
      return <path d="M6 1.2 11 10.5H1Z" fill="currentColor" />;
    case 'idle':
      return <circle cx={6} cy={6} r={4.25} {...STROKE} strokeWidth={1.5} />;
    default:
      return shape satisfies never;
  }
}

/** A small shape in its semantic status color; only `running` pulses. */
export function StatusIndicator(props: StatusIndicatorProps): ReactElement {
  const { shape, className, testId } = props;
  return (
    <svg
      aria-hidden="true"
      viewBox="0 0 12 12"
      {...part('status-glyph', { status: shapeStatus(shape) })}
      data-shape={shape}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      className={cn('size-2.5 shrink-0', shapeColor(shape), className)}
    >
      {shapeArt(shape)}
    </svg>
  );
}

function getRunStatusPresentation(status: UiRunStatus): ShapedPresentation {
  switch (status) {
    case 'Queued':
      return {
        tone: 'neutral',
        label: 'status.queued',
        shape: 'waiting',
      };
    case 'Running':
      return {
        tone: 'info',
        label: 'status.running',
        shape: 'running',
      };
    case 'Succeeded':
      return {
        tone: 'success',
        label: 'status.succeeded',
        shape: 'done',
      };
    case 'Failed':
      return {
        tone: 'danger',
        label: 'status.failed',
        shape: 'failed',
      };
    case 'Cancelled':
      return {
        tone: 'neutral',
        label: 'status.cancelled',
        shape: 'skipped',
      };
    case 'Interrupted':
      return {
        tone: 'warning',
        label: 'status.interrupted',
        shape: 'stuck',
      };
    default:
      return status satisfies never;
  }
}

function getNodeStatusPresentation(status: UiNodeStatus): ShapedPresentation {
  switch (status) {
    case 'Pending':
      return {
        tone: 'neutral',
        label: 'status.pending',
        shape: 'idle',
      };
    case 'Running':
      return {
        tone: 'info',
        label: 'status.running',
        shape: 'running',
      };
    case 'Succeeded':
      return {
        tone: 'success',
        label: 'status.succeeded',
        shape: 'done',
      };
    case 'Skipped':
      return {
        tone: 'neutral',
        label: 'status.skipped',
        shape: 'skipped',
      };
    case 'Failed':
      return {
        tone: 'danger',
        label: 'status.failed',
        shape: 'failed',
      };
    case 'Cancelled':
      return {
        tone: 'neutral',
        label: 'status.cancelled',
        shape: 'skipped',
      };
    case 'RolledBack':
      return {
        tone: 'warning',
        label: 'status.rolledBack',
        shape: 'blocked',
      };
    default:
      return status satisfies never;
  }
}

function getQuotaPresentation(kind: UiQuotaKind): StatusPresentation {
  switch (kind) {
    case 'Healthy':
      return {
        tone: 'success',
        label: 'status.quotaHealthy',
        dotClass: 'bg-status-success',
      };
    case 'Warning':
      return {
        tone: 'warning',
        label: 'status.quotaWarning',
        dotClass: 'bg-status-warning',
      };
    case 'Exhausted':
      return {
        tone: 'danger',
        label: 'status.quotaExhausted',
        dotClass: 'bg-status-error',
      };
    default:
      return kind satisfies never;
  }
}

export function RunStatusBadge(props: RunStatusBadgeProps): ReactElement {
  const { status, testId } = props;
  const { t } = useI18n();
  const presentation = getRunStatusPresentation(status);

  return (
    <Badge
      tone={presentation.tone}
      {...(testId !== undefined ? { testId } : {})}
    >
      <StatusIndicator shape={presentation.shape} />
      <span>{t(presentation.label)}</span>
    </Badge>
  );
}

export function NodeStatusBadge(props: NodeStatusBadgeProps): ReactElement {
  const { status, testId } = props;
  const { t } = useI18n();
  const presentation = getNodeStatusPresentation(status);

  return (
    <Badge
      tone={presentation.tone}
      {...(testId !== undefined ? { testId } : {})}
    >
      <StatusIndicator shape={presentation.shape} />
      <span>{t(presentation.label)}</span>
    </Badge>
  );
}

export function QuotaStatusBadge(props: QuotaStatusBadgeProps): ReactElement {
  const { kind, detail, testId } = props;
  const { t } = useI18n();
  const presentation = getQuotaPresentation(kind);
  const trimmedDetail = detail?.trim();

  return (
    <Badge
      tone={presentation.tone}
      {...(testId !== undefined ? { testId } : {})}
    >
      <span
        aria-hidden="true"
        {...part('status-glyph', { tone: presentation.tone })}
        className={cn(
          'size-2 shrink-0 rounded-full',
          presentation.dotClass,
        )}
      />
      <span>{t(presentation.label)}</span>
      {trimmedDetail !== undefined && trimmedDetail.length > 0 ? (
        <span
          className="max-w-[180px] truncate font-mono text-[10px] opacity-85"
          title={trimmedDetail}
        >
          {trimmedDetail}
        </span>
      ) : null}
    </Badge>
  );
}
