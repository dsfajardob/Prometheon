import type { NodeRunStatus } from '@prometheon/contracts';
import { formatDurationShort, getLocale, translate } from './i18n';
import type { Locale } from './i18n';

/**
 * What a Code node's time line is read from: its run now, how long it took here before and the
 * loop it sits in. The card, the inspector, the session Graph and the Turn view all read it.
 */
export interface CodeLatencyFacts {
  /** The node's state in the run shown; `null`: no run shown. */
  readonly status: NodeRunStatus | null;
  /** When the round that runs now started (Unix ms); read only while it runs. */
  readonly startedAtMs: number | null;
  /** The clock now (Unix ms). */
  readonly nowMs: number;
  /** The round it is in or last ran; 1 outside a loop. */
  readonly round: number;
  /** The round cap of the loop it sits in; `null` outside a loop. */
  readonly maxRounds: number | null;
  /** How long its last ended run (in a loop, its last round) took. */
  readonly lastMs: number | null;
  /**
   * How long it usually takes here (the median of its last runs that succeeded): `null` when it
   * has not run here yet, `undefined` when nobody asked (the flow editor has no project's history).
   */
  readonly typicalMs?: number | null | undefined;
  /** When it is stopped, in seconds. */
  readonly timeoutSecs: number;
}

/** Which line a Code node's time shows (the four states of the contract, plus "no history asked"). */
export type CodeLatencyState = 'running' | 'done' | 'waiting' | 'never' | 'unknown';

const ENDED: ReadonlySet<NodeRunStatus> = new Set<NodeRunStatus>(['Succeeded', 'Failed', 'Cancelled', 'RolledBack']);

/** The state of `facts`: running with a start, ended with a time, has history, never ran here, or history unknown. */
export function codeLatencyState(facts: CodeLatencyFacts): CodeLatencyState {
  if (facts.status === 'Running' && facts.startedAtMs !== null) return 'running';
  if (facts.status !== null && ENDED.has(facts.status) && facts.lastMs !== null) return 'done';
  if (facts.typicalMs != null) return 'waiting';
  return facts.typicalMs === null ? 'never' : 'unknown';
}

/** A running time as a clock (`0:07`, `1:03`, `1:02:03`): a ticking count keeps its width in `tabular-nums`. */
export function formatElapsedClock(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1_000));
  const hours = Math.floor(total / 3_600), minutes = Math.floor((total % 3_600) / 60);
  const seconds = String(total % 60).padStart(2, '0');
  return hours > 0 ? `${String(hours)}:${String(minutes).padStart(2, '0')}:${seconds}` : `${String(minutes)}:${seconds}`;
}

/** A time said roughly, for "about" and "stops after": `under 1 s`, `4 s`, `5 min`, `2 h`. */
export function formatAboutDuration(ms: number, locale: Locale = getLocale()): string {
  const secs = Math.round(Math.max(0, ms) / 1_000);
  if (secs < 1) return translate(locale, 'codeLatency.underSecond');
  if (secs < 120) return translate(locale, 'codeLatency.secs', { n: secs });
  const mins = Math.round(secs / 60);
  if (mins < 120) return translate(locale, 'codeLatency.mins', { n: mins });
  return translate(locale, 'codeLatency.hours', { n: Math.round(mins / 60) });
}

/**
 * The most a loop may still take while round `round` runs `elapsedMs` in: `typical` for this round
 * and each one after it up to the cap (`code_timing::rounds_left_ms` with the rounds done), less
 * what this round already took. Never below zero.
 */
export function codeRoundsLeftMs(typicalMs: number, maxRounds: number, round: number, elapsedMs: number): number {
  const roundsNotDone = Math.max(0, maxRounds - Math.max(0, round - 1));
  return Math.max(0, typicalMs * roundsNotDone - Math.max(0, elapsedMs));
}

/** How the line is said: `sayRound: false` leaves the round out where the place already shows it (the card's run row). */
export interface CodeLatencyOptions {
  readonly sayRound?: boolean | undefined;
  readonly locale?: Locale | undefined;
}

/** The Code node's time line in plain words (`0:07 · usually about 4 s`). */
export function codeLatencyText(facts: CodeLatencyFacts, options: CodeLatencyOptions = {}): string {
  const locale = options.locale ?? getLocale();
  const sayRound = options.sayRound !== false;
  const about = (ms: number): string => formatAboutDuration(ms, locale);
  const timeout = about(facts.timeoutSecs * 1_000);
  const loop = facts.maxRounds;
  const typical = facts.typicalMs ?? null;
  const state = codeLatencyState(facts);
  switch (state) {
    case 'running': {
      const elapsed = facts.nowMs - (facts.startedAtMs ?? facts.nowMs);
      const clock = formatElapsedClock(elapsed);
      // Past the usual time (less than a second left) nothing is left to say of it: the plain line.
      const left = typical !== null && loop !== null ? codeRoundsLeftMs(typical, loop, facts.round, elapsed) : 0;
      const sayLeft = left >= 1_000;
      if (loop !== null && !sayRound) {
        return sayLeft
          ? translate(locale, 'codeLatency.runningLeft', { clock, left: about(left) })
          : translate(locale, 'codeLatency.runningPlain', { clock, timeout });
      }
      if (loop !== null) {
        return sayLeft
          ? translate(locale, 'codeLatency.runningRound', { n: facts.round, max: loop, clock, left: about(left) })
          : translate(locale, 'codeLatency.runningRoundPlain', { n: facts.round, max: loop, clock });
      }
      return typical !== null
        ? translate(locale, 'codeLatency.running', { clock, typical: about(typical) })
        : translate(locale, 'codeLatency.runningPlain', { clock, timeout });
    }
    case 'done': {
      const last = formatDurationShort(facts.lastMs ?? 0, locale);
      return loop !== null && facts.round > 1 && sayRound
        ? translate(locale, 'codeLatency.tookRounds', { n: facts.round, last })
        : translate(locale, 'codeLatency.took', { last });
    }
    case 'waiting':
      return loop !== null
        ? translate(locale, 'codeLatency.usuallyRound', { typical: about(typical ?? 0), max: loop })
        : translate(locale, 'codeLatency.usually', { typical: about(typical ?? 0) });
    case 'never':
      return translate(locale, 'codeLatency.never', { timeout });
    case 'unknown':
      return translate(locale, 'codeLatency.stopsAfter', { timeout });
    default:
      return state satisfies never;
  }
}
