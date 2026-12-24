import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { RoundEnding, Session, SessionId, SessionRoundRecord, SessionRoundsResponse } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import type { Spec003ApiClient } from '@prometheon/domain';
import { Button, SectionHeading } from '@prometheon/ui';
import { formatByteSize, formatDateTimeStamp, formatDurationCompact } from './sessionFormatters';

/** The rounds shown before "Show all". */
const FIRST_SHOWN = 20;

function endingLabel(ending: RoundEnding | null | undefined): string {
  if (ending == null) return 'Running';
  switch (ending) {
    case 'completed':
      return 'Completed';
    case 'ended_by_rule':
      return 'Ended by a rule';
    case 'failed':
      return 'Failed';
    case 'stopped':
      return 'Stopped';
    default:
      return ending satisfies never;
  }
}

function endingClass(ending: RoundEnding | null | undefined): string {
  return ending === 'failed' ? 'text-status-error' : ending === 'stopped' ? 'text-status-warning' : 'text-foreground';
}

function RoundRow(props: { readonly round: SessionRoundRecord }): ReactElement {
  const { round } = props;
  const took = round.ended_at_utc_ms == null ? null : formatDurationCompact(round.ended_at_utc_ms - round.started_at_utc_ms);
  const kept = round.summary;
  return (
    <li data-testid={`session-round-${String(round.number)}`} className="flex items-baseline gap-2 text-xs text-muted-foreground">
      <span className="w-16 shrink-0 font-medium tabular-nums text-foreground">{`Round ${String(round.number)}`}</span>
      <span className="shrink-0 tabular-nums">{took === null ? formatDateTimeStamp(round.started_at_utc_ms) : `${formatDateTimeStamp(round.started_at_utc_ms)} · ${took}`}</span>
      <span className={`shrink-0 ${endingClass(round.ending)}`}>{endingLabel(round.ending)}</span>
      {round.reason != null && round.reason.length > 0 ? (
        <span className="min-w-0 truncate" title={round.reason}>{round.reason}</span>
      ) : null}
      {kept != null ? (
        <span className="ml-auto shrink-0 tabular-nums" title="The details of this round were removed; this line is what is kept.">
          {`${String(kept.outputs)} ${kept.outputs === 1 ? 'output' : 'outputs'}, ${formatByteSize(kept.output_bytes)}`}
        </span>
      ) : null}
    </li>
  );
}

export interface RoundsListProps {
  readonly session: Session;
  /** Reads the rounds; without one the store's client does. */
  readonly client?: Pick<Spec003ApiClient, 'getSessionRounds'> | null | undefined;
}

/** The rounds of a session that repeats, newest first: number, time, how each ended and why. */
export function RoundsList(props: RoundsListProps): ReactElement | null {
  const { session } = props;
  const storeClient = useSessionStore((state) => state.client);
  const load = (props.client !== undefined ? props.client : storeClient)?.getSessionRounds;
  const [answer, setAnswer] = useState<{ readonly sessionId: SessionId; readonly data: SessionRoundsResponse | null; readonly error: string | null } | null>(null);
  const [showAll, setShowAll] = useState<boolean>(false);

  useEffect(() => {
    if (load === undefined) return undefined;
    let live = true;
    load(session.id).then(
      (data) => { if (live) setAnswer({ sessionId: session.id, data, error: null }); },
      (err: unknown) => { if (live) setAnswer({ sessionId: session.id, data: null, error: err instanceof Error ? err.message : 'The rounds could not be read.' }); },
    );
    return (): void => { live = false; };
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- read again when a round starts or the session changes state
  }, [load, session.id, session.current_round, session.status]);

  const current = answer?.sessionId === session.id ? answer : null;
  const rounds = [...(current?.data?.rounds ?? [])].reverse();
  const shown = showAll ? rounds : rounds.slice(0, FIRST_SHOWN);
  return (
    <section data-testid="session-rounds-list" className="space-y-2">
      <SectionHeading title="Rounds" count={rounds.length > 0 ? rounds.length : undefined} />
      {current?.error != null ? (
        <p role="alert" className="text-xs text-status-error">{current.error}</p>
      ) : current === null ? null : rounds.length === 0 ? (
        <p className="text-[13px] text-muted-foreground">No round has started yet.</p>
      ) : (
        <ul className="space-y-1">
          {shown.map((round) => <RoundRow key={round.number} round={round} />)}
        </ul>
      )}
      {rounds.length > shown.length ? (
        <Button variant="ghost" size="sm" testId="session-rounds-show-all" onClick={(): void => { setShowAll(true); }}>
          {`Show all ${String(rounds.length)} rounds`}
        </Button>
      ) : null}
    </section>
  );
}
