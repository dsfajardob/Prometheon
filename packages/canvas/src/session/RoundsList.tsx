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
        <span className="ml-auto shrink-0 tabular-nums" title="What the steps returned. The other details of this round were removed.">
          {kept.outputs === 0 ? 'Nothing returned' : `${String(kept.outputs)} ${kept.outputs === 1 ? 'output' : 'outputs'} returned, ${formatByteSize(kept.output_bytes)}`}
        </span>
      ) : null}
    </li>
  );
}

/** The rounds of a session as the daemon answered them, or why they could not be read. */
export interface SessionRoundsAnswer {
  readonly data: SessionRoundsResponse | null;
  readonly error: string | null;
}

/**
 * Reads the rounds of `session` while `enabled` (a session that repeats), again when a round
 * starts or the session changes state; `null` until the answer for this session is in.
 */
export function useSessionRounds(
  session: Session,
  enabled: boolean,
  client?: Pick<Spec003ApiClient, 'getSessionRounds'> | null,
): SessionRoundsAnswer | null {
  const storeClient = useSessionStore((state) => state.client);
  const load = enabled ? (client !== undefined ? client : storeClient)?.getSessionRounds : undefined;
  const [answer, setAnswer] = useState<(SessionRoundsAnswer & { readonly sessionId: SessionId }) | null>(null);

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

  return answer?.sessionId === session.id ? answer : null;
}

/** The rounds of a session that repeats, newest first: number, time, how each ended and why. */
export function RoundsList(props: { readonly answer: SessionRoundsAnswer | null }): ReactElement | null {
  const current = props.answer;
  const [showAll, setShowAll] = useState<boolean>(false);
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

/**
 * What the latest finished round of a session that repeats returned, step by step: each round
 * runs the same steps again, so the outputs of earlier rounds are not listed with it.
 */
export function LatestRoundOutputs(props: { readonly session: Session; readonly answer: SessionRoundsAnswer | null }): ReactElement | null {
  const { session, answer } = props;
  if (answer?.data == null) return null;
  const last = [...answer.data.rounds].reverse().find((r) => r.ended_at_utc_ms != null);
  if (last === undefined) return <p className="text-[13px] text-muted-foreground">No round has finished yet.</p>;
  const ended = last.ended_at_utc_ms ?? last.started_at_utc_ms;
  const rows = session.turns.flatMap((turn) => {
    const outputs = turn.outputs.filter((o) => o.created_at_utc_ms >= last.started_at_utc_ms && o.created_at_utc_ms <= ended);
    return outputs.length > 0 ? [{ turn, outputs }] : [];
  });
  return (
    <div data-testid="summary-round-outputs" className="space-y-1.5">
      <p className="text-xs tabular-nums text-muted-foreground">{`From round ${String(last.number)}, the latest that finished.`}</p>
      {rows.length === 0 ? (
        <p className="text-[13px] text-muted-foreground">It returned nothing.</p>
      ) : (
        <ul className="space-y-1.5 text-xs text-secondary-foreground">
          {rows.map(({ turn, outputs }) => (
            <li key={turn.id} className="flex items-start gap-2">
              <span className="mt-1.5 size-1 shrink-0 rounded-full bg-status-success" />
              <span>
                <span className="font-medium text-foreground">{turn.title}</span>{' '}&middot;{' '}
                <span className="text-muted-foreground">{outputs.map((o) => `${o.label} (${o.kind})`).join(', ')}</span>
              </span>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
