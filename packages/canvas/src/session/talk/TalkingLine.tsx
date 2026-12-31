import type { ReactElement } from 'react';
import { cn, part, useEffectsLevel, useI18n } from '@prometheon/ui';
import { AgentFace } from './AgentFace';

/** Who an agent talks with: the id gives the face, the name the words. */
export interface TalkPeer {
  readonly agentId?: string | undefined;
  readonly name: string;
}

/** A consult going on now that involves this agent. */
export interface LiveTalk {
  /** `asks`: this agent asked `peer` and waits; `answers`: `peer` asked this agent. */
  readonly role: 'asks' | 'answers';
  readonly peer: TalkPeer;
  /** The first words of the question, from the live event's `preview`. */
  readonly preview?: string | undefined;
}

/** What this agent asked one peer in this step, once the consults ended. */
export interface SettledTalk {
  readonly peer: TalkPeer;
  readonly questions: number;
  /** The first words of the last answer, for the title. */
  readonly lastAnswer?: string | undefined;
}

export interface TalkingLineProps {
  readonly live?: LiveTalk | undefined;
  /** Latest first; the first is drawn on the row, the others are counted and named in the title. */
  readonly settled?: readonly SettledTalk[] | undefined;
  /** Opens the step's Talk (the Turn view). */
  readonly onOpen?: (() => void) | undefined;
  readonly testId?: string | undefined;
}

/** How much of a question the chip shows; the whole preview is in its title. */
const PREVIEW_CHARS = 60;

function firstWords(text: string | undefined): string {
  const flat = (text ?? '').replace(/\s+/g, ' ').trim();
  if (flat.length <= PREVIEW_CHARS) return flat;
  const cut = flat.slice(0, PREVIEW_CHARS + 1);
  const space = cut.lastIndexOf(' ');
  return `${(space > PREVIEW_CHARS / 2 ? cut.slice(0, space) : cut.slice(0, PREVIEW_CHARS)).replace(/[\s,.;:]+$/, '')}…`;
}

/**
 * One line on a Graph agent row that says who this agent talks with: while a consult runs, an
 * accent chip with the peer's face, "asks Reviewer" and the first words of the question, its dot
 * pulsing; after it, a quiet line ("Reviewer · 2 questions") in the row's own ink at 70%, whose
 * title holds the last answer.
 * An agent that never talked draws nothing. A click opens the step's Talk, and never reaches the
 * card under it.
 */
export function TalkingLine(props: TalkingLineProps): ReactElement | null {
  const { live, settled, onOpen, testId } = props;
  const { t } = useI18n();
  const effects = useEffectsLevel();
  const first = settled?.[0];
  if (live === undefined && first === undefined) return null;
  const peer = live?.peer ?? first?.peer;
  if (peer === undefined) return null;

  const questionsText = (talk: SettledTalk): string =>
    t(talk.questions === 1 ? 'talk.line.questions.one' : 'talk.line.questions.other', { name: talk.peer.name, count: talk.questions });
  const words = live !== undefined
    ? t(live.role === 'asks' ? 'talk.line.asks' : 'talk.line.answers', { name: peer.name })
    : questionsText(first ?? { peer, questions: 0 });
  const preview = live === undefined ? '' : firstWords(live.preview);
  const others = live === undefined ? (settled ?? []).slice(1) : [];
  const title = live !== undefined
    ? [words, live.preview?.trim() ?? ''].filter((s) => s.length > 0).join(': ')
    : [first?.lastAnswer?.trim() ?? '', ...others.map(questionsText)].filter((s) => s.length > 0).join('\n') || words;

  return (
    <button
      type="button"
      data-testid={testId}
      data-talk-live={live === undefined ? undefined : live.role}
      {...part('chip', { tone: live === undefined ? 'neutral' : 'accent' })}
      title={title}
      aria-label={preview.length > 0 ? `${words}: ${preview}` : words}
      onClick={(event) => {
        event.stopPropagation();
        onOpen?.();
      }}
      onKeyDown={(event) => {
        if (event.key === 'Enter' || event.key === ' ') event.stopPropagation();
      }}
      className={cn(
        'inline-flex min-w-0 max-w-full cursor-pointer items-center gap-1 self-start rounded-full text-4xs transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45',
        live === undefined
          // The row's own ink, softer: a theme that fills a selected row keeps it readable.
          ? 'px-0.5 text-current/70 hover:text-current'
          : 'bg-status-accent/14 px-1.5 py-px font-medium text-status-accent hover:bg-status-accent/22',
      )}
    >
      {live === undefined ? null : (
        <span
          aria-hidden="true"
          data-testid={testId === undefined ? undefined : `${testId}-pulse`}
          className={cn('size-1.5 shrink-0 rounded-full bg-status-accent', effects === 'reduced' ? '' : 'animate-pulse')}
        />
      )}
      <AgentFace agentId={peer.agentId} name={peer.name} size={12} />
      <span className="min-w-0 truncate">{words}</span>
      {preview.length > 0 ? <span className="min-w-0 flex-1 truncate font-normal opacity-85">{`· ${preview}`}</span> : null}
      {others.length > 0 ? <span className="shrink-0 tabular-nums">{`+${String(others.length)}`}</span> : null}
    </button>
  );
}
