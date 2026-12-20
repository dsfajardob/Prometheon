import type { ReactElement } from 'react';
import type { NodeRunStatus, RunStatus } from '@prometheon/contracts';
import { Badge } from './Badge';
import type { BadgeTone } from './Badge';
import { cn } from './classNames';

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
  readonly label: string;
  readonly dotClass: string;
}

function getRunStatusPresentation(status: UiRunStatus): StatusPresentation {
  switch (status) {
    case 'Queued':
      return {
        tone: 'neutral',
        label: 'Queued',
        dotClass: 'bg-status-idle',
      };
    case 'Running':
      return {
        tone: 'info',
        label: 'Running',
        dotClass: 'bg-status-running animate-pulse',
      };
    case 'Succeeded':
      return {
        tone: 'success',
        label: 'Succeeded',
        dotClass: 'bg-status-success',
      };
    case 'Failed':
      return {
        tone: 'danger',
        label: 'Failed',
        dotClass: 'bg-status-error',
      };
    case 'Cancelled':
      return {
        tone: 'neutral',
        label: 'Cancelled',
        dotClass: 'bg-status-idle',
      };
    case 'Interrupted':
      return {
        tone: 'warning',
        label: 'Interrupted',
        dotClass: 'bg-status-warning',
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
        dotClass: 'bg-status-idle',
      };
    case 'Running':
      return {
        tone: 'info',
        label: 'Running',
        dotClass: 'bg-status-running animate-pulse',
      };
    case 'Succeeded':
      return {
        tone: 'success',
        label: 'Succeeded',
        dotClass: 'bg-status-success',
      };
    case 'Skipped':
      return {
        tone: 'neutral',
        label: 'Skipped',
        dotClass: 'bg-status-idle',
      };
    case 'Failed':
      return {
        tone: 'danger',
        label: 'Failed',
        dotClass: 'bg-status-error',
      };
    case 'Cancelled':
      return {
        tone: 'neutral',
        label: 'Cancelled',
        dotClass: 'bg-status-idle',
      };
    case 'RolledBack':
      return {
        tone: 'warning',
        label: 'Rolled Back',
        dotClass: 'bg-status-warning',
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
        dotClass: 'bg-status-success',
      };
    case 'Warning':
      return {
        tone: 'warning',
        label: 'Quota Warning',
        dotClass: 'bg-status-warning',
      };
    case 'Exhausted':
      return {
        tone: 'danger',
        label: 'Quota Exhausted',
        dotClass: 'bg-status-error',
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
        className={cn(
          'size-2 shrink-0 rounded-full',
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
        className={cn(
          'size-2 shrink-0 rounded-full',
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
        className={cn(
          'size-2 shrink-0 rounded-full',
          presentation.dotClass,
        )}
      />
      <span>{presentation.label}</span>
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
