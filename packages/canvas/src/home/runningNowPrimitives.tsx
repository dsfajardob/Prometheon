import { useMemo } from 'react';
import type { ReactElement } from 'react';
import type { AgentId, AgentProfile, TurnStatus } from '@prometheon/contracts';
import { useAgentRosterStore } from '@prometheon/domain';
import { IdenticonAvatar, agentAvatarSrc, cn, useAgentAvatarUrls } from '@prometheon/ui';
import type { SegmentState } from '@prometheon/ui';
import { daemonAgentAvatarUrls } from '../agentAvatarUrls';
import { RUNNING_LINE_TONE_CLASS } from './runningLine';
import type { RunningLine } from './runningLine';

export interface AgentAvatarStackProps {
  readonly agentIds: readonly AgentId[];
  /** The profiles to read names and pictures from; the roster when left out. */
  readonly agents?: readonly AgentProfile[] | undefined;
  readonly size?: number | undefined;
  readonly max?: number | undefined;
  readonly testId?: string | undefined;
}

/** Small overlapping avatars of the agents named, at most `max`, then "+N". Nothing without agents. */
export function AgentAvatarStack(props: AgentAvatarStackProps): ReactElement | null {
  const { agentIds, size = 16, max = 4, testId } = props;
  const roster = useAgentRosterStore((state) => state.agents);
  const agents = props.agents ?? roster;
  const given = useAgentAvatarUrls();
  const urls = useMemo(() => given ?? daemonAgentAvatarUrls(), [given]);
  if (agentIds.length === 0) return null;
  const shown = agentIds.slice(0, max);
  const extra = agentIds.length - shown.length;
  return (
    <span data-testid={testId} className="inline-flex shrink-0 items-center -space-x-1">
      {shown.map((id) => {
        const agent = agents.find((a) => a.id === id);
        return (
          <IdenticonAvatar
            key={id}
            seed={id}
            name={agent?.name ?? id}
            avatarUrl={agentAvatarSrc(agent, urls)}
            size={size}
            className="rounded-full ring-1 ring-background"
            testId={testId === undefined ? undefined : `${testId}-${id}`}
          />
        );
      })}
      {extra > 0 ? <span className="pl-1.5 text-2xs tabular-nums text-muted-foreground">{`+${String(extra)}`}</span> : null}
    </span>
  );
}

export interface RunningLineTextProps {
  /** Nothing yet: the box is drawn empty, at its height. */
  readonly line: RunningLine | undefined;
  readonly id?: string | undefined;
  readonly testId?: string | undefined;
  readonly className?: string | undefined;
}

/** A running session's line: one truncated line in a box of one height, so nothing moves as it changes. */
export function RunningLineText(props: RunningLineTextProps): ReactElement {
  const { line, id, testId, className } = props;
  return (
    <span
      id={id}
      data-testid={testId}
      data-tone={line?.tone}
      title={line?.title}
      className={cn('block h-4 min-w-0 truncate text-xs leading-4', RUNNING_LINE_TONE_CLASS[line?.tone ?? 'live'], className)}
    >
      {line?.text}
    </span>
  );
}

/** Elapsed time to the minute, as the minute clock reads it: "12 min", "1 h 5 min", "3 d 2 h". */
export function formatElapsed(ms: number): string {
  const minutes = Math.floor(ms / 60_000);
  if (minutes < 1) return '< 1 min';
  if (minutes < 60) return `${String(minutes)} min`;
  const hours = Math.floor(minutes / 60);
  return hours < 24 ? `${String(hours)} h ${String(minutes % 60)} min` : `${String(Math.floor(hours / 24))} d ${String(hours % 24)} h`;
}

/** Maps a turn status into the segment state used by the turn progress meter. */
export function turnSegmentState(status: TurnStatus): SegmentState {
  switch (status) {
    case 'Done':
    case 'Skipped':
      return 'ran';
    case 'Running':
    case 'WaitingForYou':
      return 'current';
    case 'Failed':
    case 'Pending':
      return 'pending';
    default:
      return status satisfies never;
  }
}
