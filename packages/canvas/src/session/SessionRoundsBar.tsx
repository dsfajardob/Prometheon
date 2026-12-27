import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { FlowRepeat, Session, StopWhen } from '@prometheon/contracts';
import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Button,
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
  getLocale,
  translate,
  useI18n,
} from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { ChevronDown, Repeat } from 'lucide-react';
import { OfflineGuard } from '../ConnectionStatusStrip';
import { formatSessionStop, formatTokensCompact, isSessionEnded, repeatRoundCount, sessionRepeat } from './sessionFormatters';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

export interface SessionRoundsBarProps {
  readonly session: Session;
  readonly busy: boolean;
  readonly onStartNow: () => void;
  readonly onStop: (when: StopWhen) => void;
}

/** "0:42", or "1:05:00" from an hour: what is left of the wait, rounded up to the second. */
function formatCountdown(ms: number): string {
  const total = Math.ceil(Math.max(0, ms) / 1_000);
  const hours = Math.floor(total / 3_600);
  const minutes = Math.floor((total % 3_600) / 60);
  const seconds = String(total % 60).padStart(2, '0');
  return hours > 0 ? `${String(hours)}:${String(minutes).padStart(2, '0')}:${seconds}` : `${String(minutes)}:${seconds}`;
}

/** "45 s", "12 min", "1 h", "1 h 30 min". */
function formatSpan(ms: number): string {
  const safe = Math.max(0, ms);
  const minutes = Math.floor(safe / 60_000);
  if (minutes < 1) return `${String(Math.floor(safe / 1_000))} s`;
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  if (hours === 0) return `${String(rest)} min`;
  return rest === 0 ? `${String(hours)} h` : `${String(hours)} h ${String(rest)} min`;
}

/** What the session used of each limit of its repeat, as the daemon counts it between steps. */
function limitsUsed(session: Session, repeat: FlowRepeat, now: number): readonly string[] {
  const used: string[] = [];
  if (repeat.max_duration_ms != null) {
    used.push(tr('roundsBar.time', { used: formatSpan(now - session.created_at_utc_ms), max: formatSpan(repeat.max_duration_ms) }));
  }
  if (repeat.max_tokens != null) {
    const tokens = session.turns.reduce((n, t) => n + t.tokens.input_tokens + t.tokens.output_tokens, 0);
    used.push(tr('roundsBar.tokens', { used: formatTokensCompact(tokens), max: formatTokensCompact(repeat.max_tokens) }));
  }
  return used;
}

/** The clock, read again each second while `ticking`; nothing else, so a countdown asks the daemon nothing. */
function useNow(ticking: boolean): number {
  const [now, setNow] = useState<number>(() => Date.now());
  useEffect(() => {
    if (!ticking) return undefined;
    const id = window.setInterval(() => { setNow(Date.now()); }, 1_000);
    return (): void => { window.clearInterval(id); };
  }, [ticking]);
  return now;
}

/**
 * One line under the header of a session that repeats: its round and what it used of each limit,
 * the wait to the next round with Start now and Stop, or where and why it stopped. A session
 * that runs once shows nothing.
 */
export function SessionRoundsBar(props: SessionRoundsBarProps): ReactElement | null {
  const { session, busy, onStartNow, onStop } = props;
  useI18n();
  const repeat = sessionRepeat(session);
  const ended = isSessionEnded(session.status);
  const nextAt = session.status === 'BetweenRounds' ? session.repeat_state?.next_round_at_utc_ms ?? null : null;
  const now = useNow(repeat !== null && !ended && (nextAt !== null || repeat.max_duration_ms != null));
  const [confirmNow, setConfirmNow] = useState<boolean>(false);
  if (repeat === null) return null;

  const stopped = formatSessionStop(session);
  const round = Math.max(1, session.current_round);
  const lead = stopped ?? (nextAt !== null
    ? tr('roundsBar.startsIn', { round: round + 1, wait: formatCountdown(nextAt - now) })
    : tr('roundsBar.roundOf', { round, max: repeatRoundCount(repeat.mode) }));
  const parts = [lead, ...(ended ? [] : limitsUsed(session, repeat, now))];
  const stopAsked = session.repeat_state?.stop_after_round != null;

  return (
    <div data-testid="session-rounds-bar" className="mx-4 mt-1 flex min-h-8 items-center justify-between gap-3 text-xs text-muted-foreground">
      <span className="flex min-w-0 items-center gap-2">
        <Repeat className="size-3.5 shrink-0" aria-hidden="true" />
        <span data-testid="session-rounds-text" title={parts.join(' · ')} className={`truncate tabular-nums ${stopped !== null ? 'text-foreground' : ''}`}>
          {parts.join(' · ')}
        </span>
        {stopAsked && !ended ? <span className="shrink-0 text-status-warning">{tr('roundsBar.stopsAfter')}</span> : null}
      </span>
      {ended ? null : nextAt !== null ? (
        <span className="flex shrink-0 items-center gap-1.5">
          <OfflineGuard control="rounds-start-now">{(offline) => (
            <Button variant="secondary" size="sm" testId="session-rounds-start-now" disabled={busy || offline} onClick={onStartNow}>
              {tr('roundsBar.startNow')}
            </Button>
          )}</OfflineGuard>
          {/* Between rounds nothing runs: Stop ends the session as it is, so it asks nothing. */}
          <OfflineGuard control="stop">{(offline) => (
            <Button variant="ghost" size="sm" testId="session-rounds-stop" disabled={busy || offline} onClick={(): void => { onStop('after_round'); }}>
              {tr('pause.cost.stop')}
            </Button>
          )}</OfflineGuard>
        </span>
      ) : (
        <OfflineGuard control="stop">{(offline) => (
        <DropdownMenu>
          <DropdownMenuTrigger variant="ghost" testId="session-rounds-stop" className="h-7 px-2">
            {tr('pause.cost.stop')}
            <ChevronDown className="size-3 opacity-70" />
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" testId="session-rounds-stop-menu">
            <DropdownMenuItem testId="session-rounds-stop-after" disabled={busy || stopAsked || offline} onSelect={(): void => { onStop('after_round'); }}>
              {tr('roundsBar.afterRound')}
            </DropdownMenuItem>
            <DropdownMenuItem testId="session-rounds-stop-now" destructive disabled={busy || offline} onSelect={(): void => { setConfirmNow(true); }}>
              {tr('roundsBar.now')}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
        )}</OfflineGuard>
      )}
      <AlertDialog open={confirmNow} onOpenChange={(open): void => { if (!open) setConfirmNow(false); }}>
        <AlertDialogContent testId="session-rounds-stop-confirm">
          <AlertDialogHeader>
            <AlertDialogTitle>{tr('roundsBar.confirmTitle')}</AlertDialogTitle>
            <AlertDialogDescription>{tr('roundsBar.confirmBody')}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="ghost" size="sm" autoFocus testId="session-rounds-stop-keep" onClick={(): void => { setConfirmNow(false); }}>
              {tr('pause.confirm.keep')}
            </Button>
            <Button variant="destructive" size="sm" testId="session-rounds-stop-go" onClick={(): void => { setConfirmNow(false); onStop('now'); }}>
              {tr('pause.stopNow')}
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
