import type { ReactElement } from 'react';
import { part, useI18n } from '@prometheon/ui';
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
  /** Latest first; only the first is drawn on the row. */
  readonly settled?: readonly SettledTalk[] | undefined;
  /** Opens the step's Talk (the Turn view). */
  readonly onOpen?: (() => void) | undefined;
  readonly testId?: string | undefined;
}

/**
 * One line on a Graph agent row that says who this agent talks with: while a consult runs, an
 * accent chip ("asks Reviewer" and the first words of the question); after it, a quiet line
 * ("Reviewer · 2 questions"). An agent that never talked draws nothing.
 *
 * Shell landed with the contract: the TALK package owns the body (faces, wording, motion);
 * the Graph package owns where it is mounted.
 */
export function TalkingLine(props: TalkingLineProps): ReactElement | null {
  const { live, settled, onOpen, testId } = props;
  const { t } = useI18n();
  const first = settled?.[0];
  if (live === undefined && first === undefined) return null;
  const peer = live?.peer ?? first?.peer;
  if (peer === undefined) return null;
  const words =
    live !== undefined
      ? t(live.role === 'asks' ? 'talk.line.asks' : 'talk.line.answers', { name: peer.name })
      : t(first?.questions === 1 ? 'talk.line.questions.one' : 'talk.line.questions.other', {
          name: peer.name,
          count: first?.questions ?? 0,
        });
  const title = live?.preview ?? first?.lastAnswer;
  return (
    <button
      type="button"
      data-testid={testId}
      data-talk-live={live === undefined ? undefined : live.role}
      {...part('chip', { tone: live === undefined ? 'neutral' : 'accent' })}
      title={title}
      onClick={(event) => {
        event.stopPropagation();
        onOpen?.();
      }}
      onKeyDown={(event) => {
        if (event.key === 'Enter' || event.key === ' ') event.stopPropagation();
      }}
      className="inline-flex min-w-0 max-w-full items-center gap-1 truncate text-4xs text-muted-foreground"
    >
      <AgentFace agentId={peer.agentId} name={peer.name} size={12} />
      <span className="truncate">{words}</span>
    </button>
  );
}
