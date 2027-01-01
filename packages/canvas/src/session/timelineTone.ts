import type {
  ActivityLevel,
  AdapterErrorClass,
  CardMoveReason,
  CardTimelineEntry,
  ThemeIconName,
  TimelineMark,
  TimelineSpanKind,
} from '@prometheon/contracts';
import type { MessageKey } from '@prometheon/ui';

/**
 * How loudly one entry of a timeline speaks, the one rule of every timeline (the session's, a
 * card's, Talk and the activity lists): red for a failure, orange for work that did not land (not
 * merged, a conflict, a blocked card), yellow for an alert (a warning, a new try, a limit), and
 * the normal ink for everything that went as planned.
 */
export type TimelineTone = 'error' | 'caution' | 'warning' | 'normal';

/** What an entry is, in the words of the timeline that shows it. */
export type TimelineToneSource =
  | { readonly kind: 'card'; readonly entry: Pick<CardTimelineEntry, 'kind' | 'succeeded' | 'column' | 'label'> & { readonly reason?: CardMoveReason | null | undefined; readonly error_class?: AdapterErrorClass | null | undefined } }
  | { readonly kind: 'span'; readonly span: TimelineSpanKind; readonly succeeded?: boolean | null | undefined; readonly errorClass?: AdapterErrorClass | null | undefined }
  | { readonly kind: 'mark'; readonly mark: Pick<TimelineMark, 'kind' | 'succeeded'> }
  | { readonly kind: 'talk'; readonly outcome?: 'succeeded' | 'failed' | 'stopped' | undefined; readonly note?: TalkNoteKind | undefined }
  | { readonly kind: 'activity'; readonly text: string; readonly level?: ActivityLevel | null | undefined };

/** A run that did not succeed: stopped (by the person or the run) is an alert, anything else a failure. */
function runTone(succeeded: boolean | null | undefined, errorClass: AdapterErrorClass | null | undefined): TimelineTone | null {
  if (succeeded !== false) return null;
  return errorClass === 'cancelled' ? 'warning' : 'error';
}

/** The kinds of a step's notes in Talk (`TalkNote['kind']`). */
export type TalkNoteKind = 'limit' | 'ended' | 'handoff' | 'brief' | 'no-answer' | 'default' | 'left-to';

/** Why a card moved, by how loud it is: a failure, work that did not land, a new round of work. */
function moveTone(reason: CardMoveReason): TimelineTone {
  switch (reason) {
    case 'failed':
      return 'error';
    case 'merge_blocked':
    case 'prerequisite_blocked':
    case 'sent_back_to_fix':
      return 'caution';
    case 'findings_returned':
    case 'checks_not_passed':
    case 'next_round':
    case 'sent_back':
      return 'warning';
    case 'finished':
    case 'requeued':
    case 'returned':
    case 'started':
    case 'checking':
    case 'passed_checks':
      return 'normal';
    default:
      return reason satisfies never;
  }
}

function cardTone(entry: Extract<TimelineToneSource, { readonly kind: 'card' }>['entry']): TimelineTone {
  switch (entry.kind) {
    case 'Error':
      return 'error';
    case 'Invocation':
    case 'Consult':
      return runTone(entry.succeeded, entry.error_class) ?? 'normal';
    case 'OutputCheck':
    // A re-test that failed or could not run is worth a look: its builder fixes it, nothing broke.
    case 'Retest':
      return entry.succeeded === false ? 'warning' : 'normal';
    case 'Integration':
    case 'Merge':
      return entry.succeeded === false ? 'caution' : 'normal';
    case 'Limit':
      return 'warning';
    case 'Moved':
      if (entry.reason != null) return moveTone(entry.reason);
      return entry.column === 'Blocked' ? 'caution' : 'normal';
    case 'HumanAction':
      return entry.label === 'send_back' ? 'warning' : entry.label === 'stop' ? 'caution' : 'normal';
    case 'Brief':
    case 'Artifact':
      return 'normal';
    default:
      return entry.kind satisfies never;
  }
}

function spanTone(span: TimelineSpanKind): TimelineTone {
  switch (span) {
    case 'Stuck':
      return 'error';
    case 'Retry':
    case 'FallbackModel':
      return 'warning';
    case 'Work':
    case 'QuestionAnswer':
    case 'CodeNode':
    case 'GateWait':
    case 'InstructionUpdated':
    case 'QueueWait':
      return 'normal';
    default:
      return span satisfies never;
  }
}

function talkTone(source: Extract<TimelineToneSource, { readonly kind: 'talk' }>): TimelineTone {
  if (source.outcome === 'failed') return 'error';
  if (source.outcome === 'stopped') return 'warning';
  switch (source.note) {
    case 'limit':
    case 'no-answer':
    case 'default':
      return 'warning';
    case 'ended':
    case 'handoff':
    case 'brief':
    case 'left-to':
    case undefined:
      return 'normal';
    default:
      return source.note satisfies never;
  }
}

function levelTone(level: ActivityLevel): TimelineTone {
  switch (level) {
    case 'error':
      return 'error';
    case 'held_up':
      return 'caution';
    case 'warning':
      return 'warning';
    case 'info':
      return 'normal';
    default:
      return level satisfies never;
  }
}

// A line kept before lines said their level is read from the daemon's English words. The
// screens' own notes name a step or a card in them ("Completed Error handling"): never guessed.
const ACTIVITY_PLAIN = /^(?:Started|Completed|Operator sent note in|Reviewer posted preview note in|Retry asked for|Start it again asked for|Spec revised to|Skipped:) /;
const ACTIVITY_ERROR = /\b(?:failed|fails|failure|errors?|crashed|did not succeed)\b/i;
const ACTIVITY_CAUTION = /\b(?:conflicts?|not merged|could not (?:be )?merged?|(?:was|could) not (?:be )?put on|not delivered|blocked|on hold|interrupted)\b/i;
const ACTIVITY_WARNING = /\b(?:retried|new try|warnings?|limit (?:hit|reached)|quota|stuck|timed out|took the default|process cleanup|over (?:its|the) appetite|not recorded)\b/i;

function activityTone(text: string, level: ActivityLevel | null | undefined): TimelineTone {
  if (level != null) return levelTone(level);
  if (ACTIVITY_PLAIN.test(text)) return 'normal';
  if (ACTIVITY_ERROR.test(text)) return 'error';
  if (ACTIVITY_CAUTION.test(text)) return 'caution';
  if (ACTIVITY_WARNING.test(text)) return 'warning';
  return 'normal';
}

/** The tone of one timeline entry: the one mapping every timeline draws its colours from. */
export function timelineTone(source: TimelineToneSource): TimelineTone {
  switch (source.kind) {
    case 'card':
      return cardTone(source.entry);
    case 'span':
      return source.span === 'Stuck' ? 'error' : runTone(source.succeeded, source.errorClass) ?? spanTone(source.span);
    case 'mark':
      if (source.mark.kind === 'Delivery') return source.mark.succeeded === false ? 'caution' : 'normal';
      return source.mark.kind === 'Limit' ? 'warning' : 'normal';
    case 'talk':
      return talkTone(source);
    case 'activity':
      return activityTone(source.text, source.level);
    default:
      return source satisfies never;
  }
}

/** How a tone is drawn: semantic status colours only, and a glyph so it never reads by colour alone. */
export interface TonePresentation {
  /** The fill of a dot or a bar; `null`: the entry's own colour. */
  readonly mark: string | null;
  /** The colour of a drawn glyph. */
  readonly glyph: string | null;
  /** The colour of the entry's words. */
  readonly text: string | null;
  readonly icon: ThemeIconName | null;
  /** What the glyph says to a screen reader and in its tooltip. */
  readonly label: MessageKey | null;
}

// Orange has no status colour of its own: the `prometheon-tone-caution-*` rules (styles.css) mix
// the warning and error status colours, so each look's values and their contrast carry over.
const PRESENTATION: Readonly<Record<TimelineTone, TonePresentation>> = {
  error: { mark: 'bg-status-error', glyph: 'text-status-error-glyph', text: 'text-status-error', icon: 'x-circle', label: 'timeline.tone.error' },
  caution: { mark: 'prometheon-tone-caution-mark', glyph: 'prometheon-tone-caution-glyph', text: 'prometheon-tone-caution-text', icon: 'alert-triangle', label: 'timeline.tone.caution' },
  warning: { mark: 'bg-status-warning', glyph: 'text-status-warning-glyph', text: 'text-status-warning', icon: 'alert-circle', label: 'timeline.tone.warning' },
  normal: { mark: null, glyph: null, text: null, icon: null, label: null },
};

/** The share of a lane a bar needs before its tone glyph fits in it. */
export const GLYPH_MIN_WIDTH_PCT: number = 2.5;

/** How a run's bar on a lane looks: its tone, its fill and the word for how it ended. */
export interface SpanLook {
  readonly tone: TimelineTone;
  /** A run that failed or was stopped is filled in its tone, never the colour of work done. */
  readonly fill: string;
  readonly label: MessageKey | null;
}

export function spanLook(
  span: { readonly kind: TimelineSpanKind; readonly succeeded?: boolean | null | undefined; readonly error_class?: AdapterErrorClass | null | undefined },
  barClass: string,
): SpanLook {
  const tone = span.succeeded === false ? timelineTone({ kind: 'span', span: span.kind, succeeded: span.succeeded, errorClass: span.error_class }) : 'normal';
  const look = tonePresentation(tone);
  return { tone, fill: look.mark === null ? barClass : `${look.mark} hover:opacity-90`, label: look.label };
}

export function tonePresentation(tone: TimelineTone): TonePresentation {
  return PRESENTATION[tone];
}

/** Newest first, the order of every timeline list (Replay alone plays in time order); equal times keep their given order reversed. */
export function newestFirst<T>(items: readonly T[], at: (item: T) => number): readonly T[] {
  return items
    .map((item, index) => ({ item, index }))
    .sort((a, b) => at(b.item) - at(a.item) || b.index - a.index)
    .map(({ item }) => item);
}
