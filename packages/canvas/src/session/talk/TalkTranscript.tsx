import { useMemo, useRef, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type { AgentProfile, InvocationRecord, Session, SessionTurn, UserQuestion } from '@prometheon/contracts';
import { useAppSettingsStore } from '@prometheon/domain';
import type { RunningInvocation } from '@prometheon/domain';
import { Badge, Icon, StatusIndicator, TextWithPictures, cn, part, useAttachmentHost, useI18n } from '@prometheon/ui';
import type { UseI18nResult } from '@prometheon/ui';
import { ConversationCounter, useConversations } from '../ConversationThreadsPanel';
import { formatClockTime, formatDateTimeStamp } from '../sessionFormatters';
import { timelineTone, tonePresentation } from '../timelineTone';
import { useKeepReadingPlace } from '../useKeepReadingPlace';
import { AgentFace } from './AgentFace';
import { buildTalk, closingRuns, newestFirstTalk, talkWhoIs } from './talkModel';
import type { TalkLine, TalkNote, TalkRunOutcome, TalkSayLine, TalkSpeaker, TalkVerb, TalkWaiting, TalkWho, TalkWork } from './talkModel';
import { useClosingWords } from './useClosingWords';
import { liveTalkOf, useLiveTalk } from './useLiveTalk';

const FACE = 20;
const NO_RUNS: readonly InvocationRecord[] = [];
/** A text this long, or of more lines than the clamp shows, gets "Show more". */
const LONG_TEXT = 320;
const CLAMP_LINES = 4;

export interface TalkTranscriptProps {
  readonly session: Session;
  readonly turn: SessionTurn;
  /** The questions this step's agents asked the person. */
  readonly questions: readonly UserQuestion[];
  /** The profiles faces and names are looked up in. */
  readonly agents: readonly AgentProfile[];
  /** The session's runs going on now. */
  readonly running?: readonly RunningInvocation[] | undefined;
  /** The step's stored runs: each agent that ran says its closing words, and hands its work on. */
  readonly invocations?: readonly InvocationRecord[] | undefined;
  /** Prefix of the person's answer test ids (`<prefix>-<question id>`). */
  readonly answersTestId?: string | undefined;
}

type T = UseI18nResult['t'];

function agentName(who: TalkWho, t: T): string {
  return who.name.trim().length > 0 ? who.name : t('talk.anAgent');
}

/** The person's own mark beside their lines: one plain glyph, the same in every look. */
function PersonFace(props: { readonly name: string }): ReactElement {
  return (
    <span
      {...part('avatar')}
      role="img"
      aria-label={props.name}
      className="inline-flex size-5 shrink-0 items-center justify-center rounded-full bg-secondary text-secondary-foreground"
    >
      <Icon name="user" className="size-3" aria-hidden="true" />
    </span>
  );
}

function verbText(verb: TalkVerb, t: T): string | null {
  switch (verb.kind) {
    case 'asks':
      return t('talk.asked', { name: agentName(verb.to, t) });
    case 'answers':
      return t('talk.answered', { name: agentName(verb.to, t) });
    case 'asks-you':
      return t('talk.askedYou');
    case 'answers-for-you':
      return t('talk.answeredForYou', { name: agentName(verb.to, t) });
    case 'says':
      return null;
    default: {
      const unreachable: never = verb;
      return unreachable;
    }
  }
}

/** Names a card of the session by its code; `null`: not one of its cards. */
type CardCode = (cardId: string) => string | null;

/** Which work a run's line is about ("C-2 · Round 2"); `null`: nothing to tell apart. */
function workText(work: TalkWork | undefined, cardCode: CardCode, t: T): string | null {
  if (work === undefined) return null;
  const parts = [
    work.cardId === null ? null : cardCode(work.cardId),
    work.round === null ? null : t('turn.iteration', { n: work.round }),
  ].filter((p): p is string => p !== null && p.length > 0);
  return parts.length === 0 ? null : parts.join(' · ');
}

/** How a run that said something ended, beside its name; `null`: it ended well. */
function outcomeText(outcome: TalkRunOutcome | undefined, t: T): string | null {
  return outcome === 'failed' ? t('talk.failedVerb') : outcome === 'stopped' ? t('talk.stoppedVerb') : null;
}

function noteText(note: TalkNote, t: T): string {
  switch (note.kind) {
    case 'limit':
      return t('conversations.pair', { from: agentName(note.from, t), to: agentName(note.to, t) });
    case 'ended':
      return t(note.outcome === 'failed' ? 'talk.ended.failed' : note.outcome === 'stopped' ? 'talk.ended.stopped' : 'talk.ended.finished', { name: agentName(note.who, t) });
    case 'handoff':
      return t(`talk.handoff.${note.handed}`, { from: agentName(note.from, t), to: agentName(note.to, t) });
    case 'brief':
      return t('talk.brief', { text: note.text });
    case 'no-answer':
      return t('talk.noAnswer', { name: agentName(note.who, t) });
    case 'default':
      return t('talk.tookDefault', { name: agentName(note.who, t), answer: note.answer });
    case 'left-to':
      return t('talk.leftTo', { name: agentName(note.who, t) });
    default: {
      const unreachable: never = note;
      return unreachable;
    }
  }
}

function Stamp(props: { readonly at: number }): ReactElement {
  return (
    <time dateTime={new Date(props.at).toISOString()} title={formatDateTimeStamp(props.at)} className="shrink-0 tabular-nums">
      {formatClockTime(props.at, false)}
    </time>
  );
}

/** A text clamped to four lines, with "Show more" when it may be longer. */
function ClampedText(props: { readonly text: string }): ReactElement {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const long = props.text.length > LONG_TEXT || props.text.split('\n').length > CLAMP_LINES;
  return (
    <>
      <p className={cn('whitespace-pre-wrap break-words', long && !open ? 'line-clamp-4' : '')}>{props.text}</p>
      {long ? (
        <button
          type="button"
          {...part('button', { variant: 'link', size: 'xs' })}
          aria-expanded={open}
          onClick={() => { setOpen((v) => !v); }}
          className="mt-1 cursor-pointer text-2xs text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45"
        >
          {open ? t('talk.showLess') : t('talk.showMore')}
        </button>
      ) : null}
    </>
  );
}

function Face(props: { readonly speaker: TalkSpeaker; readonly name: string; readonly agents: readonly AgentProfile[] }): ReactElement {
  const { speaker, name, agents } = props;
  return speaker.kind === 'you'
    ? <PersonFace name={name} />
    : <AgentFace agentId={speaker.who.agentId} name={name} agents={agents} size={FACE} />;
}

function SayLine(props: {
  readonly line: TalkSayLine;
  readonly youName: string;
  readonly agents: readonly AgentProfile[];
  readonly answersTestId: string;
  readonly pictureUrl: ((hash: string) => string) | null;
  readonly cardCode: CardCode;
}): ReactElement {
  const { line, youName, agents, answersTestId, pictureUrl, cardCode } = props;
  const { t } = useI18n();
  const name = line.speaker.kind === 'you'
    ? (line.speaker.name === null || line.speaker.name === 'You' ? youName : line.speaker.name)
    : agentName(line.speaker.who, t);
  const verb = verbText(line.verb, t);
  const ended = outcomeText(line.outcome, t);
  const about = workText(line.work, cardCode, t);
  const personAnswer = line.speaker.kind === 'you' && line.question !== undefined;
  const tone = timelineTone({ kind: 'talk', outcome: line.outcome });
  return (
    <li
      data-testid={`talk-line-${line.id}`}
      data-talk-kind={line.verb.kind}
      data-live={line.live ? 'true' : undefined}
      data-outcome={line.outcome}
      data-tone={tone}
      className={cn('flex gap-2.5', line.grouped ? 'mt-1' : 'mt-3 first:mt-0')}
    >
      <span className="w-5 shrink-0">{line.grouped ? null : <Face speaker={line.speaker} name={name} agents={agents} />}</span>
      <div className="min-w-0 flex-1">
        {line.grouped ? null : (
          <div
            data-testid={line.thread?.first === true ? `conversation-thread-${line.thread.threadId}` : undefined}
            className="flex items-baseline gap-2 text-2xs text-muted-foreground"
          >
            <span className="min-w-0 truncate">
              <span className="font-medium text-secondary-foreground">{name}</span>
              {verb === null ? null : <span>{` ${verb}`}</span>}
              {ended === null ? null : <span className={tonePresentation(tone).text ?? undefined}>{` ${ended}`}</span>}
            </span>
            {about === null ? null : <span className="shrink-0 tabular-nums">{about}</span>}
            <Stamp at={line.at} />
          </div>
        )}
        <div
          {...part('chat-bubble', { kind: line.bubble })}
          title={line.grouped ? formatDateTimeStamp(line.at) : undefined}
          className={cn(
            'mt-0.5 w-fit max-w-full rounded-md px-3 py-2 text-xs text-foreground',
            line.bubble === 'user' ? 'bg-primary/12' : 'bg-muted/60',
          )}
        >
          {personAnswer
            ? <TextWithPictures text={line.text} pictureUrl={pictureUrl} testId={`${answersTestId}-${line.question?.id ?? ''}`} />
            : <ClampedText text={line.text} />}
        </div>
        {line.waitsForYou ? <p className="mt-0.5 text-2xs text-status-warning">{t('talk.waitsForYou')}</p> : null}
      </div>
    </li>
  );
}

function NoteLine(props: { readonly line: TalkLine & { readonly type: 'note' }; readonly cardCode: CardCode }): ReactElement {
  const { line, cardCode } = props;
  const { t } = useI18n();
  const about = line.note.kind === 'ended' ? workText(line.note.work, cardCode, t) : null;
  const limit = line.note.kind === 'limit' ? line.note.conversation : null;
  const tone = timelineTone({ kind: 'talk', note: line.note.kind, outcome: line.note.kind === 'ended' ? line.note.outcome : undefined });
  const look = tonePresentation(tone);
  return (
    <li
      data-testid={limit === null ? `talk-line-${line.id}` : `conversation-group-${limit.id}`}
      data-talk-kind={line.note.kind}
      data-outcome={line.note.kind === 'ended' ? line.note.outcome : undefined}
      data-tone={tone}
      className="mt-3 flex gap-2.5 first:mt-0"
    >
      <span className="flex w-5 shrink-0 justify-center">
        {look.icon !== null && look.label !== null ? <Icon name={look.icon} aria-label={t(look.label)} className={cn('mt-px size-3', look.glyph)} /> : null}
      </span>
      <p {...part('chat-bubble', { kind: 'system' })} className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5 text-2xs text-muted-foreground">
        <span className={cn('min-w-0 break-words', look.text ?? '')}>{noteText(line.note, t)}</span>
        {about === null ? null : <span className="tabular-nums">{about}</span>}
        {limit === null ? null : (
          <>
            <ConversationCounter conversation={limit} testId={`conversation-counter-${limit.id}`} />
            <Badge tone="warning" testId={`conversation-limit-${limit.id}`}>{t('conversations.limit')}</Badge>
          </>
        )}
        <Stamp at={line.at} />
      </p>
    </li>
  );
}

function WaitingRow(props: { readonly waiting: TalkWaiting; readonly agents: readonly AgentProfile[] }): ReactElement {
  const { waiting, agents } = props;
  const { t } = useI18n();
  const name = agentName(waiting.who, t);
  return (
    <li data-testid={`talk-waiting-${waiting.key}`} className="mt-3 flex items-center gap-2.5 text-2xs text-muted-foreground first:mt-0">
      <AgentFace agentId={waiting.who.agentId} name={name} agents={agents} size={FACE} />
      <StatusIndicator shape="running" className="size-3" />
      <span>{t('talk.answering', { name })}</span>
    </li>
  );
}

/**
 * A step's talk as one list, newest first, each line with its speaker's face: agents asking and
 * answering each other, their questions to the person and the answers, the step's notes, and
 * each agent's closing words once its run ended (read once per run, kept for the session). An
 * agent answering now is on top; a question asked now shows the moment its frame arrives; the
 * stored words replace the preview. Failures are red, alerts yellow (`timelineTone`).
 */
export function TalkTranscript(props: TalkTranscriptProps): ReactElement {
  const { session, turn, questions, agents, running, invocations = NO_RUNS, answersTestId = 'turn-person-answers' } = props;
  const { t } = useI18n();
  const pictureUrl = useAttachmentHost()?.url ?? null;
  const displayName = useAppSettingsStore((state) => state.settings.profile?.display_name?.trim() ?? '');
  const youName = displayName.length > 0 ? displayName : t('talk.you');
  const stepRunning = turn.status === 'Running';
  const liveState = useLiveTalk(session.id);
  const listing = useConversations({ sessionId: session.id, turnId: turn.id }, stepRunning, liveState.tick);
  const closingIds = useMemo(() => closingRuns(invocations, questions).map((run) => run.id), [invocations, questions]);
  const words = useClosingWords(session.id, closingIds);
  const talk = useMemo(() => {
    const conversations = listing?.conversations ?? [];
    const live = liveTalkOf(liveState, turn.id, new Set(conversations.map((c) => c.id)));
    const runs = { records: invocations, words, connections: session.launch_snapshot?.flow.connections };
    return newestFirstTalk(buildTalk(turn, listing, questions, talkWhoIs(session, turn, conversations, agents), { live, running, runs }));
  }, [session, turn, listing, questions, agents, liveState, running, invocations, words]);

  const cardCode: CardCode = (cardId) => session.cards.find((c) => c.id === cardId)?.code ?? null;
  // Newest on top: a reader further down keeps their place when a line comes or the live one grows.
  const listRef = useRef<HTMLOListElement>(null);
  const top = talk.lines[0];
  useKeepReadingPlace(listRef, `${String(talk.lines.length)}|${String(talk.waiting.length)}|${top?.id ?? ''}|${top?.type === 'say' ? String(top.text.length) : ''}`);
  if (talk.lines.length === 0 && talk.waiting.length === 0) {
    return <p data-testid="turn-talk-empty" className="text-mid text-muted-foreground">{t('turn.noConversation')}</p>;
  }
  const rows: ReactNode[] = talk.lines.map((line) => (line.type === 'say'
    ? <SayLine key={line.id} line={line} youName={youName} agents={agents} answersTestId={answersTestId} pictureUrl={pictureUrl} cardCode={cardCode} />
    : <NoteLine key={line.id} line={line} cardCode={cardCode} />));
  return (
    <ol ref={listRef} data-testid="conversation-threads-panel" aria-label={t('talk.title')}>
      {talk.waiting.map((w) => <WaitingRow key={w.key} waiting={w} agents={agents} />)}
      {rows}
    </ol>
  );
}
