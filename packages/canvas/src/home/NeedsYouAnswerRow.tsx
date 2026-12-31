import { useEffect, useMemo, useRef, useState } from 'react';
import type { KeyboardEvent, ReactElement, ReactNode, RefObject } from 'react';
import { createQuestionApiClient, selectQuestionSession, useQuestionStore, useSessionStore } from '@prometheon/domain';
import type { AttentionRow, EventStreamClient, QuestionApiClient } from '@prometheon/domain';
import { Button, Protected, useI18n } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';
import { useQuestionAnswerForm } from '../session/QuestionAnswerForm';
import type { AnswerOutcome, AnswerScope, CompactAnswerOptions } from '../session/QuestionAnswerForm';

/** At most this many questions are answered on Home; the others in their session. */
export const HOME_ANSWER_LIMIT = 3;

/** The questions a Needs-you row stands for: its card's, else its turn's own; null for any other row. */
export function answerScopeOf(item: AttentionRow): AnswerScope | null {
  if (item.kind !== 'AgentQuestion' || item.session_id.length === 0) return null;
  const cardId = item.card_id ?? null;
  if (cardId !== null) return { kind: 'card', cardId };
  const turnId = item.turn_id ?? null;
  return turnId === null ? null : { kind: 'turn', turnId };
}

/** Without the app's socket the questions are read once: nothing follows them live. */
const NO_STREAM: Pick<EventStreamClient, 'openSessionStream'> = {
  openSessionStream: (sessionId) => ({ sessionId, follow: () => {}, unfollow: () => {}, getLastSeq: () => 0, close: () => {} }),
};

type Ending = 'sent' | 'already' | 'ended';

const ENDING_KEYS: Readonly<Record<Ending, MessageKey>> = {
  sent: 'home.needsYou.answer.sent',
  already: 'home.needsYou.answer.already',
  ended: 'home.needsYou.answer.ended',
};

interface CompactFormProps {
  readonly sessionId: AttentionRow['session_id'];
  readonly scope: AnswerScope;
  readonly client: QuestionApiClient;
  readonly compact: CompactAnswerOptions;
  readonly onOutcome: (outcome: AnswerOutcome) => void;
  readonly testId: string;
}

/** The row's form: the same decision surface as the session's, guarded the same way (D-099). */
function CompactForm(props: CompactFormProps): ReactElement | null {
  const { testId, ...options } = props;
  const form = useQuestionAnswerForm(options);
  if (form === null) return null;
  return (
    <Protected level="guarded">
      <section {...form.sectionProps} data-testid={testId} className="space-y-3 text-xs">
        {form.body}
      </section>
    </Protected>
  );
}

interface OpenAnswerProps {
  readonly item: AttentionRow;
  readonly scope: AnswerScope;
  readonly client: QuestionApiClient;
  readonly onOpenSession: () => void;
  readonly onClose: () => void;
  readonly onEnd: (ending: Ending) => void;
  readonly regionRef: RefObject<HTMLDivElement | null>;
}

/** The open form: the session is watched while it shows, so an answer given elsewhere closes it. */
function OpenAnswer(props: OpenAnswerProps): ReactElement {
  const { item, scope, client, onOpenSession, onClose, onEnd, regionRef } = props;
  const { t } = useI18n();
  const sessionId = item.session_id;
  const stream = useSessionStore((state) => state.eventStreamClient);
  useEffect(() => useQuestionStore.getState().watchSession(client, stream ?? NO_STREAM, sessionId), [client, stream, sessionId]);
  const questions = useQuestionStore(selectQuestionSession(sessionId));
  const loaded = questions?.loaded === true;
  const unread = !loaded && (questions?.error ?? null) !== null;
  // Opened, the first choice takes the focus: the digits pick from there.
  useEffect(() => {
    if (loaded) regionRef.current?.querySelector<HTMLInputElement>('input[type="radio"]')?.focus();
  }, [loaded, regionRef]);
  const onOutcome = (outcome: AnswerOutcome): void => {
    switch (outcome.kind) {
      case 'sent':
        if (outcome.remaining === 0) onEnd('sent');
        return;
      case 'gone':
        onEnd('already');
        return;
      case 'refused':
        // A conflict names the question answered meanwhile; without a field the session has ended.
        if (outcome.refusal.kind === 'conflict') onEnd(outcome.refusal.field === null ? 'ended' : 'already');
        return;
      default:
        outcome satisfies never;
    }
  };
  return (
    <div ref={regionRef} className="basis-full pl-5">
      {unread ? (
        <p role="alert" className="text-xs text-status-error">
          {t('home.needsYou.answer.unread')}{' '}
          <Button variant="link" size="xs" testId={`attention-answer-open-${item.id}`} onClick={onOpenSession}>{t('home.needsYou.answer.open')}</Button>
        </p>
      ) : !loaded ? (
        <p role="status" className="text-xs text-muted-foreground">{t('home.needsYou.answer.loading')}</p>
      ) : (
        <CompactForm
          sessionId={sessionId}
          scope={scope}
          client={client}
          compact={{ limit: HOME_ANSWER_LIMIT, label: item.sentence, onOpenRest: onOpenSession, onClose }}
          onOutcome={onOutcome}
          testId={`attention-answer-form-${item.id}`}
        />
      )}
    </div>
  );
}

export interface NeedsYouAnswerRowProps {
  /** A row whose questions `answerScopeOf` names. */
  readonly item: AttentionRow;
  readonly scope: AnswerScope;
  /** Opens the row's session, where the questions past the limit are answered. */
  readonly onOpenSession: () => void;
  /** Reads and answers the questions; without it one is made for the daemon's address. */
  readonly questionClient?: QuestionApiClient | undefined;
  /** The row's dot and words; `open` while the form shows (its first question need not be said twice). */
  readonly children: (open: boolean) => ReactNode;
}

/**
 * A Needs-you row that waits for answers: its button opens the session's own question form in
 * place, at most three questions, so the person answers without leaving Home. Escape or the
 * button closes it. Once answered it says so and leaves with the next attention frame.
 */
export function NeedsYouAnswerRow(props: NeedsYouAnswerRowProps): ReactElement {
  const { item, scope, onOpenSession, questionClient, children } = props;
  const { t } = useI18n();
  const client = useMemo(() => questionClient ?? createQuestionApiClient(resolveApiBaseUrl()), [questionClient]);
  const [open, setOpen] = useState(false);
  // How the last answer ended, for the version of the row it answered: a row that asks again can be answered again.
  const version = `${String(item.waiting_since_utc_ms)}\u0000${item.sentence}\u0000${item.reason ?? ''}`;
  const [ending, setEnding] = useState<{ readonly version: string; readonly kind: Ending } | null>(null);
  const ended = ending !== null && ending.version === version ? ending.kind : null;
  const rowRef = useRef<HTMLLIElement>(null);
  const regionRef = useRef<HTMLDivElement>(null);
  const endingRef = useRef<HTMLParagraphElement>(null);
  // Where the focus goes once the form has closed: back to the row's button, or to how it ended.
  const focusAfter = useRef<'toggle' | 'ending' | null>(null);
  useEffect(() => {
    const target = focusAfter.current;
    if (target === null) return;
    focusAfter.current = null;
    (target === 'ending' ? endingRef.current : rowRef.current?.querySelector<HTMLButtonElement>('button'))?.focus();
  });

  const close = (): void => {
    focusAfter.current = 'toggle';
    setOpen(false);
  };
  const end = (kind: Ending): void => {
    setEnding({ version, kind });
    focusAfter.current = 'ending';
    setOpen(false);
  };
  const toggle = (): void => {
    if (open) close();
    else setOpen(true);
  };
  const onKeyDown = (event: KeyboardEvent<HTMLLIElement>): void => {
    const inForm = event.target instanceof Node && regionRef.current?.contains(event.target) === true;
    if (inForm || event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
    // Enter on the row presses its one button, once (the browser's own press is held back), as on every row.
    if (event.key === 'Enter' && ended === null) {
      event.preventDefault();
      toggle();
      return;
    }
    // While the form shows, a digit belongs to it: the page's numbered lists never take it from the row.
    if (open && /^[1-9]$/.test(event.key)) event.preventDefault();
  };
  return (
    <li ref={rowRef} data-testid={`attention-item-${item.id}`} className="flex flex-wrap items-center gap-3 px-4 py-3" onKeyDown={onKeyDown}>
      {children(open)}
      {ended === null ? (
        <Button
          variant={open ? 'ghost' : 'secondary'}
          size="sm"
          className="shrink-0"
          testId={`attention-answer-${item.id}`}
          onClick={toggle}
        >
          {open ? t('home.needsYou.answer.close') : item.action_label}
        </Button>
      ) : null}
      {open ? <OpenAnswer item={item} scope={scope} client={client} onOpenSession={onOpenSession} onClose={close} onEnd={end} regionRef={regionRef} /> : null}
      {ended !== null ? (
        <p ref={endingRef} role="status" tabIndex={-1} data-testid={`attention-answer-ended-${item.id}`} className="basis-full pl-5 text-xs text-muted-foreground focus:outline-none">
          {t(ENDING_KEYS[ended])}
        </p>
      ) : null}
    </li>
  );
}
