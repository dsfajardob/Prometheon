import type { BoardColumn, CardMoveReason, CardTimelineEntry, CardTimelineIteration, CardTimelineResponse, LiveWorkerState, SessionCard } from '@prometheon/contracts';
import { toolKeyArgument, toolKind, toolSentence } from '@prometheon/inspectors';
import { getLocale, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { newestFirst } from './timelineTone';

// ─── Checkpoints ────────────────────────────────────────────────────────────

/** The marks a card passes on its way, in order; Human review only on a card that went there. */
export type CheckpointId = 'Backlog' | 'InProgress' | 'ToTest' | 'HumanReview' | 'Done';

/**
 * One mark of the card's stepper. `done`: passed; `skipped`: the card went past it without
 * stopping there (In progress straight to Done); `current`: the card is there now; `todo`: not
 * reached (again); `stopped`: where the card stands blocked or failed, drawn in red.
 */
export interface Checkpoint {
  readonly id: CheckpointId | 'Blocked' | 'Failed';
  readonly state: 'done' | 'skipped' | 'current' | 'todo' | 'stopped';
  /** When the card last got there; `null`: not known or not reached. */
  readonly atMs: number | null;
}

const ORDER: readonly CheckpointId[] = ['Backlog', 'InProgress', 'ToTest', 'HumanReview', 'Done'];

interface Move {
  readonly column: BoardColumn;
  readonly atMs: number;
  readonly reason: CardMoveReason | null;
}

function movesOf(timeline: CardTimelineResponse | null): readonly Move[] {
  if (timeline === null) return [];
  const moves: Move[] = [];
  for (const iteration of timeline.iterations) {
    for (const entry of iteration.entries) {
      if (entry.kind === 'Moved' && entry.column != null) moves.push({ column: entry.column, atMs: entry.at_utc_ms, reason: entry.reason ?? null });
    }
  }
  return moves.sort((a, b) => a.atMs - b.atMs);
}

/**
 * The card's checkpoints, from its column now and the moves of its timeline: Backlog, In progress,
 * To test, Human review (only when it went there), Done, each with the last time it got there; a
 * mark before the card's place it never stood on is `skipped`. A blocked card shows where it
 * stopped, after the last mark it reached (Backlog when it never moved before): `Failed` when its
 * run failed, else `Blocked`. Without a timeline (not read yet) the card's column alone places it,
 * a blocked one in progress, and every mark before it reads as passed.
 */
export function cardCheckpoints(card: Pick<SessionCard, 'column' | 'column_entered_at_utc_ms'>, timeline: CardTimelineResponse | null): readonly Checkpoint[] {
  const moves = movesOf(timeline);
  const lastAt = new Map<BoardColumn, number>();
  for (const move of moves) lastAt.set(move.column, move.atMs);
  const enteredNow = card.column_entered_at_utc_ms ?? lastAt.get(card.column) ?? null;
  const reviewed = card.column === 'HumanReview' || lastAt.has('HumanReview');
  const marks = ORDER.filter((id) => id !== 'HumanReview' || reviewed);

  let place: CheckpointId;
  let stop: Checkpoint | null = null;
  if (card.column === 'Blocked') {
    // Where it was when it got blocked: the column of the move before the last move to Blocked.
    const blockedAt = moves.findLastIndex((m) => m.column === 'Blocked');
    const before = blockedAt > 0 ? moves.slice(0, blockedAt).findLast((m) => m.column !== 'Blocked') : undefined;
    place = before === undefined || before.column === 'Blocked' ? (timeline === null ? 'InProgress' : 'Backlog') : before.column;
    const reason = blockedAt >= 0 ? moves[blockedAt]?.reason ?? null : null;
    stop = { id: reason === 'failed' ? 'Failed' : 'Blocked', state: 'stopped', atMs: enteredNow };
  } else {
    place = card.column;
  }
  const placeIndex = Math.max(0, marks.indexOf(place));
  // A card starts in the backlog; with its story read, any other mark it never stood on was skipped.
  const stoodOn = (id: CheckpointId): boolean => timeline === null || id === 'Backlog' || lastAt.has(id);
  const result: Checkpoint[] = [];
  marks.forEach((id, index) => {
    if (index < placeIndex) result.push({ id, state: stoodOn(id) ? 'done' : 'skipped', atMs: lastAt.get(id) ?? null });
    else if (index === placeIndex) {
      // Blocked: the place was reached and left for the stop; else the card is there now.
      result.push(stop === null ? { id, state: card.column === 'Done' ? 'done' : 'current', atMs: enteredNow } : { id, state: 'done', atMs: lastAt.get(id) ?? null });
      if (stop !== null) result.push(stop);
    } else result.push({ id, state: 'todo', atMs: null });
  });
  return result;
}

// ─── Live activity words ────────────────────────────────────────────────────

/** A silence this long reads "quiet for …, still running", in the warning tone. */
export const QUIET_AFTER_MS = 120_000;

/** How fresh the agent's last sign of life is, in words. `quiet`: long enough to say so. */
export interface SilenceWords {
  readonly key: MessageKey;
  readonly params: MessageParams;
  readonly quiet: boolean;
}

export function silenceWords(quietMs: number): SilenceWords {
  const ms = Math.max(0, quietMs);
  if (ms < 5_000) return { key: 'cardLive.updatedNow', params: {}, quiet: false };
  if (ms < 60_000) return { key: 'cardLive.updatedSeconds', params: { n: Math.floor(ms / 1_000) }, quiet: false };
  const minutes = Math.floor(ms / 60_000);
  if (ms < QUIET_AFTER_MS) return { key: 'cardLive.updatedMinutes', params: { n: minutes }, quiet: false };
  return { key: minutes >= 60 ? 'cardLive.quietHours' : 'cardLive.quiet', params: { n: minutes >= 60 ? Math.floor(minutes / 60) : minutes }, quiet: true };
}

/** Whether the agent's own state already says it waits on purpose: a silence then is no alarm. */
export function waitsOnPurpose(state: LiveWorkerState | null): boolean {
  return state?.kind === 'waiting_answer' || state?.kind === 'waiting_plan' || state?.kind === 'checking_output';
}

// A test runner at the head of the command (after a `cd … &&`, variables and a package runner):
// `ls tests/` or `git add src/spec/a.ts` only name tests.
const TEST_COMMAND = /^(?:cd\s+\S+\s*&&\s*)?(?:\w+=\S*\s+)*(?:(?:npx|bunx|pnpm(?:\s+exec)?|yarn|uv\s+run|poetry\s+run|python3?\s+-m)\s+)?(?:vitest|jest|pytest|mocha|rspec|phpunit|playwright\s+test|(?:cargo|go|dotnet|mvn|gradle|deno|bun|make|swift)\s+test|(?:npm|pnpm|yarn)\s+(?:run\s+)?test(?::\S+)?)(?:\s|$)/i;

/**
 * What a tool call does, in the inspector's words ("Reading src/app.ts", "Searching: TODO"); a
 * command that runs tests says so ("Running tests: pnpm vitest run").
 */
export function toolCallWords(name: string, summary: string | null | undefined): string {
  const arg = toolKeyArgument(summary);
  if (arg !== null && toolKind(name) === 'command' && TEST_COMMAND.test(arg)) return translate(getLocale(), 'cardLive.doing.test', { what: arg });
  return toolSentence(name, arg);
}

/** The last lines of a streamed text, at most `chars` characters, cut at a line or a word. */
export function lastLines(text: string, lines: number, chars: number): string {
  const kept = text.trimEnd().split('\n').filter((line) => line.trim().length > 0).slice(-lines).join('\n');
  if (kept.length <= chars) return kept;
  const cut = kept.slice(kept.length - chars);
  const space = cut.search(/\s/);
  return `…${space >= 0 && space < 24 ? cut.slice(space + 1) : cut}`;
}

// ─── Order ──────────────────────────────────────────────────────────────────

/** The card's story newest first: the latest iteration on top, and in each the latest entry on top. */
export function cardTimelineNewestFirst(timeline: CardTimelineResponse): readonly CardTimelineIteration[] {
  return [...timeline.iterations]
    .sort((a, b) => b.iteration - a.iteration)
    .map((group) => ({ ...group, entries: [...newestFirst(group.entries, (entry: CardTimelineEntry) => entry.seq)] }));
}
