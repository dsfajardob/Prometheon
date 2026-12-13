import type { ReactElement } from 'react';
import { Badge } from './Badge';
import type { BadgeTone } from './Badge';
import { joinClassNames } from './classNames';

export type UiRunStatus =
  | 'Queued'
  | 'Running'
  | 'Succeeded'
  | 'Failed'
  | 'Cancelled';

export type UiNodeStatus =
  | 'Pending'
  | 'Running'
  | 'Succeeded'
  | 'Skipped'
  | 'Failed'
  | 'Cancelled'
  | 'RolledBack';

export type UiQuotaKind = 'Healthy' | 'Warning' | 'Exhausted';

export interface RunStatusBadgeProps {
  readonly status: UiRunStatus;
  readonly testId?: string;
}

export interface NodeStatusBadgeProps {
  readonly status: UiNodeStatus;
  readonly testId?: string;
}

export interface QuotaStatusBadgeProps {
  readonly kind: UiQuotaKind;
  readonly detail?: string;
  readonly testId?: string;
}

interface StatusPresentation {
  readonly tone: BadgeTone;
  readonly label: string;
  readonly dotClass: string;
}

function getRunStatusPresentation(status: UiRunStatus): StatusPresentation {
  switch (status) {
    case 'Queued':
      return {
        tone: 'neutral',
        label: 'Queued',
        dotClass: 'bg-slate-400',
      };
    case 'Running':
      return {
        tone: 'info',
        label: 'Running',
        dotClass: 'bg-cyan-400 animate-pulse',
      };
    case 'Succeeded':
      return {
        tone: 'success',
        label: 'Succeeded',
        dotClass: 'bg-emerald-400',
      };
    case 'Failed':
      return {
        tone: 'danger',
        label: 'Failed',
        dotClass: 'bg-rose-400',
      };
    case 'Cancelled':
      return {
        tone: 'neutral',
        label: 'Cancelled',
        dotClass: 'bg-slate-500',
      };
    default:
      return status satisfies never;
  }
}

function getNodeStatusPresentation(status: UiNodeStatus): StatusPresentation {
  switch (status) {
    case 'Pending':
      return {
        tone: 'neutral',
        label: 'Pending',
        dotClass: 'bg-slate-400',
      };
    case 'Running':
      return {
        tone: 'info',
        label: 'Running',
        dotClass: 'bg-cyan-400 animate-pulse',
      };
    case 'Succeeded':
      return {
        tone: 'success',
        label: 'Succeeded',
        dotClass: 'bg-emerald-400',
      };
    case 'Skipped':
      return {
        tone: 'neutral',
        label: 'Skipped',
        dotClass: 'bg-slate-500',
      };
    case 'Failed':
      return {
        tone: 'danger',
        label: 'Failed',
        dotClass: 'bg-rose-400',
      };
    case 'Cancelled':
      return {
        tone: 'neutral',
        label: 'Cancelled',
        dotClass: 'bg-slate-500',
      };
    case 'RolledBack':
      return {
        tone: 'warning',
        label: 'Rolled Back',
        dotClass: 'bg-amber-400',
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
        label: 'Quota Healthy',
        dotClass: 'bg-emerald-400',
      };
    case 'Warning':
      return {
        tone: 'warning',
        label: 'Quota Warning',
        dotClass: 'bg-amber-400',
      };
    case 'Exhausted':
      return {
        tone: 'danger',
        label: 'Quota Exhausted',
        dotClass: 'bg-rose-400',
      };
    default:
      return kind satisfies never;
  }
}

export function RunStatusBadge(props: RunStatusBadgeProps): ReactElement {
  const { status, testId } = props;
  const presentation = getRunStatusPresentation(status);

  return (
    <Badge
      tone={presentation.tone}
      {...(testId !== undefined ? { testId } : {})}
    >
      <span
        aria-hidden="true"
        className={joinClassNames(
          'h-1.5 w-1.5 shrink-0 rounded-full',
          presentation.dotClass,
        )}
      />
      <span>{presentation.label}</span>
    </Badge>
  );
}

export function NodeStatusBadge(props: NodeStatusBadgeProps): ReactElement {
  const { status, testId } = props;
  const presentation = getNodeStatusPresentation(status);

  return (
    <Badge
      tone={presentation.tone}
      {...(testId !== undefined ? { testId } : {})}
    >
      <span
        aria-hidden="true"
        className={joinClassNames(
          'h-1.5 w-1.5 shrink-0 rounded-full',
          presentation.dotClass,
        )}
      />
      <span>{presentation.label}</span>
    </Badge>
  );
}

export function QuotaStatusBadge(props: QuotaStatusBadgeProps): ReactElement {
  const { kind, detail, testId } = props;
  const presentation = getQuotaPresentation(kind);
  const trimmedDetail = detail?.trim();

  return (
    <Badge
      tone={presentation.tone}
      {...(testId !== undefined ? { testId } : {})}
    >
      <span
        aria-hidden="true"
        className={joinClassNames(
          'h-1.5 w-1.5 shrink-0 rounded-full',
          presentation.dotClass,
        )}
      />
      <span>{presentation.label}</span>
      {trimmedDetail !== undefined && trimmedDetail.length > 0 ? (
        <span
          className="max-w-[180px] truncate font-mono text-[10px] opacity-80"
          title={trimmedDetail}
        >
          {trimmedDetail}
        </span>
      ) : null}
    </Badge>
  );
}
