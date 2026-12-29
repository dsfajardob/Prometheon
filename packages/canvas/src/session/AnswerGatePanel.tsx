import { createContext, useContext, useEffect, useId, useMemo, useRef, useState } from 'react';
import type { Context, ReactElement } from 'react';
import type { AnswerQuestionsRequest, CardId, QuestionAnswerInput, SessionId, TurnId, UserQuestion } from '@prometheon/contracts';
import { isQuestionPending, selectCardQuestions, selectTurnQuestions, singleKeyShortcutsEnabled, useQuestionStore } from '@prometheon/domain';
import type { QuestionApiClient } from '@prometheon/domain';
import { Annotation, AttachmentPasteZone, Button, Icon, Protected, Textarea, getLocale, part, translate, useAttachmentHost, useI18n, useListHotkeys, useThemeSlot, withAttachmentLinks } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { OfflineGuard } from '../ConnectionStatusStrip';
import {
  NO_QUESTION_DRAFT,
  QUESTION_ANSWER_MAX_CHARS,
  QUESTION_CHOICE_PREFIX,
  QuestionSpotlight,
  moveInRadioGroup,
  questionOptionsOf,
} from './QuestionSpotlight';
import type { QuestionDraft, QuestionViewProps } from './QuestionSpotlight';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

const BOX_CLASS = 'size-3.5 shrink-0 cursor-pointer accent-primary focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:cursor-default';

export interface AnswerContextValue {
  readonly client: QuestionApiClient;
  /** The question whose panel takes the focus once it shows it. */
  readonly focusQuestionId: string | null;
  /** Asks for the focus on the panel of a question; null once a panel took it. */
  readonly focusQuestion: (questionId: string | null) => void;
}

/** Given by the session screen; without it no panel shows. */
export const AnswerContext: Context<AnswerContextValue | null> = createContext<AnswerContextValue | null>(null);

/** Whether the CLI run `invocationId` asked the person something: such a run ends as a cancelled run, and is never called so. */
export function invocationAsked(questions: readonly UserQuestion[], invocationId: string): boolean {
  return questions.some((question) => question.invocation_id === invocationId);
}

/** A turn's own questions (those of no card), answered on the session's route, or one card's, answered on its route. */
export type AnswerScope = { readonly kind: 'turn'; readonly turnId: TurnId } | { readonly kind: 'card'; readonly cardId: CardId };

/** The answer a draft makes; null while it makes none (nothing chosen, or a text that is empty or too long). */
function answerOf(question: UserQuestion, draft: QuestionDraft): QuestionAnswerInput | null {
  const { pick } = draft;
  const text = withAttachmentLinks(draft.text.trim(), draft.pictures);
  switch (pick) {
    case '':
      return null;
    case 'free_text':
      return text !== '' && Array.from(text).length <= QUESTION_ANSWER_MAX_CHARS ? { question_id: question.id, mode: 'free_text', answer: text } : null;
    case 'default':
    case 'you_decide':
      return { question_id: question.id, mode: pick };
    default: {
      const choice = pick.startsWith(QUESTION_CHOICE_PREFIX) ? question.choices[Number(pick.slice(QUESTION_CHOICE_PREFIX.length))] : undefined;
      return choice === undefined ? null : { question_id: question.id, mode: 'choice', answer: choice };
    }
  }
}

/** Must render inside `<Protected level="guarded">` so `useThemeSlot` honours `THEME_GUARDED_SLOTS`. */
function QuestionLayoutSwitch(props: QuestionViewProps): ReactElement {
  const layout = useThemeSlot('question.layout');
  const firstPending = props.pending[0];
  const firstOptions = useMemo(
    () => (firstPending === undefined ? [] : questionOptionsOf(firstPending)),
    [firstPending],
  );
  const hotkeys = useListHotkeys({
    count: firstOptions.length,
    enabled: layout !== 'spotlight' && !props.busy && firstPending !== undefined,
    canTrigger: singleKeyShortcutsEnabled,
    onSelect: (index): void => {
      if (firstPending === undefined) return;
      const option = firstOptions[index];
      if (option === undefined) return;
      props.onDraftChange(firstPending.id, { pick: option.value });
    },
  });
  if (layout === 'spotlight') {
    return <QuestionSpotlight {...props} />;
  }
  const {
    baseId,
    headingRef,
    pending,
    drafts,
    busy,
    askMore,
    cardId,
    answerCount,
    waitsForAll,
    refusal,
    refusedId,
    footRefusal,
    pictureHost,
    onDraftChange,
    onAskMoreChange,
    onSend,
  } = props;
  return (
    <>
      <p ref={headingRef} id={`${baseId}-heading`} tabIndex={-1} className="flex items-center gap-2 rounded-sm font-medium text-foreground focus:outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
        <Icon name="message-circle-question-mark" className="size-3.5 shrink-0 text-status-warning" aria-hidden="true" />
        {pending.length === 0 ? tr('answer.nothingWaits') : (
          <span className="tabular-nums">{tr(pending.length === 1 ? 'answer.waits.one' : 'answer.waits.other', { n: pending.length })}</span>
        )}
      </p>
      {pending.length === 0 ? null : (
        <>
          <div className="max-h-[28rem] space-y-4 overflow-y-auto pr-1">
            {pending.map((question, at) => {
              const id = `${baseId}-${String(at)}`;
              const draft = drafts[question.id] ?? NO_QUESTION_DRAFT;
              const tooLong = draft.pick === 'free_text' && Array.from(withAttachmentLinks(draft.text.trim(), draft.pictures)).length > QUESTION_ANSWER_MAX_CHARS;
              return (
                <div key={question.id} data-testid={`answer-question-${question.id}`} className="space-y-1.5">
                  <p id={`${id}-text`} className="whitespace-pre-wrap break-words font-medium text-foreground">{question.prompt_text}</p>
                  <p id={`${id}-why`} className="whitespace-pre-wrap break-words text-muted-foreground">
                    <span className="font-medium">{tr('answer.why')}</span>{question.rationale}
                  </p>
                  <div role="radiogroup" aria-labelledby={`${id}-text`} aria-describedby={`${id}-why`} onKeyDown={moveInRadioGroup} className="space-y-1">
                    {questionOptionsOf(question).map((option, optionIndex) => {
                      const hotkey = at === 0 ? hotkeys.hotkeyFor(optionIndex) : null;
                      return (
                        <label key={option.value} className="flex cursor-pointer items-start gap-2 text-foreground">
                          <input
                            {...part('radio', { state: { checked: draft.pick === option.value, disabled: busy } })}
                            type="radio"
                            name={`${id}-answer`}
                            value={option.value}
                            checked={draft.pick === option.value}
                            disabled={busy}
                            onChange={() => { onDraftChange(question.id, { pick: option.value }); }}
                            className={`mt-0.5 ${BOX_CLASS}`}
                          />
                          {hotkey !== null ? (
                            <kbd
                              {...part('kbd')}
                              data-list-hotkey={hotkey}
                              title={tr('ui.listHotkey', { n: hotkey })}
                              aria-hidden="true"
                              className="inline-flex h-4 min-w-4 shrink-0 items-center justify-center rounded-sm border border-border bg-muted px-1 font-mono text-4xs font-medium text-muted-foreground tabular-nums select-none"
                            >
                              {hotkey}
                            </kbd>
                          ) : null}
                          <span className="min-w-0 whitespace-pre-wrap break-words">{option.label}</span>
                          {option.isDefault ? (
                            <span className="flex shrink-0 items-center gap-1.5">
                              <span className="text-2xs text-muted-foreground">{tr('answer.default')}</span>
                              <Annotation
                                anchor="question.recommended"
                                arrow="left"
                                repeatsVisibleText
                                testId={`annotation-question-recommended-${question.id}`}
                              />
                            </span>
                          ) : null}
                        </label>
                      );
                    })}
                  </div>
                  {draft.pick === 'free_text' ? (
                    <AttachmentPasteZone upload={pictureHost?.upload ?? null} attachments={draft.pictures} disabled={busy} testId={`answer-pictures-${question.id}`} onAttachmentsChange={(pictures) => { onDraftChange(question.id, { pictures }); }}>
                    <Textarea
                      ariaLabel={tr('answer.yours')}
                      ariaDescribedBy={`${id}-text`}
                      ariaInvalid={tooLong}
                      rows={2}
                      value={draft.text}
                      disabled={busy}
                      testId={`answer-text-${question.id}`}
                      onChange={(event) => { onDraftChange(question.id, { text: event.target.value }); }}
                      onKeyDown={(event) => {
                        if (event.key !== 'Enter' || !(event.metaKey || event.ctrlKey)) return;
                        event.preventDefault();
                        onSend(false);
                      }}
                    />
                    </AttachmentPasteZone>
                  ) : null}
                  {tooLong ? <p className="text-muted-foreground">{tr('answer.tooLong', { n: QUESTION_ANSWER_MAX_CHARS })}</p> : null}
                  {refusal !== null && refusedId === question.id ? <p role="alert" className="whitespace-pre-wrap break-words text-status-error">{refusal.detail}</p> : null}
                </div>
              );
            })}
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <OfflineGuard control="answer-submit">{(offline) => (
              <Button variant="primary" size="sm" testId="answer-send" disabled={busy || offline || answerCount === 0} onClick={() => { onSend(false); }}>
                {tr('answer.send')}
              </Button>
            )}</OfflineGuard>
            <OfflineGuard control="answer-submit">{(offline) => (
              <Button variant="ghost" size="sm" testId="answer-you-decide-rest" disabled={busy || offline} onClick={() => { onSend(true); }}>
                {tr('answer.rest')}
              </Button>
            )}</OfflineGuard>
            {cardId === null ? (
              <label className="ml-auto inline-flex cursor-pointer items-center gap-2 text-muted-foreground">
                <input {...part('checkbox', { state: { checked: askMore, disabled: busy } })} type="checkbox" checked={askMore} disabled={busy} onChange={(event) => { onAskMoreChange(event.target.checked); }} className={BOX_CLASS} />
                {tr('answer.askMore')}
              </label>
            ) : null}
          </div>
          {waitsForAll ? <p className="text-muted-foreground">{tr('answer.waitsForAll')}</p> : null}
        </>
      )}
      {footRefusal !== null ? <p role="alert" className="whitespace-pre-wrap break-words text-status-error">{footRefusal}</p> : null}
    </>
  );
}

export interface AnswerGatePanelProps {
  readonly sessionId: SessionId;
  readonly scope: AnswerScope;
}

/** The pending questions of a turn or of a card, each with its reason, and the person's answers to them. */
export function AnswerGatePanel(props: AnswerGatePanelProps): ReactElement | null {
  const { sessionId, scope } = props;
  useI18n();
  const context = useContext(AnswerContext);
  const pictureHost = useAttachmentHost();
  const cardId = scope.kind === 'card' ? scope.cardId : null;
  const questions = useQuestionStore(scope.kind === 'card' ? selectCardQuestions(sessionId, scope.cardId) : selectTurnQuestions(sessionId, scope.turnId));
  const refusal = useQuestionStore((state) => state.sessions[sessionId]?.refusal ?? null);
  const pending = useMemo(() => questions.filter(isQuestionPending), [questions]);
  const [drafts, setDrafts] = useState<Readonly<Record<string, QuestionDraft>>>({});
  const [askMore, setAskMore] = useState(false);
  const [busy, setBusy] = useState(false);
  const sending = useRef(false);
  // The ids of the last request sent from here, in its order: a refusal's `answers[i]` is the i-th.
  const [sentIds, setSentIds] = useState<readonly string[] | null>(null);
  const [sends, setSends] = useState(0);
  const rootRef = useRef<HTMLElement>(null);
  const headingRef = useRef<HTMLParagraphElement>(null);
  const baseId = useId();
  const focusId = context?.focusQuestionId ?? null;

  useEffect(() => {
    if (sends === 0) return;
    (rootRef.current?.querySelector<HTMLInputElement>('input[type="radio"]') ?? headingRef.current)?.focus();
  }, [sends]);
  useEffect(() => {
    if (focusId === null || !pending.some((question) => question.id === focusId)) return;
    rootRef.current?.querySelector<HTMLInputElement>('input[type="radio"]')?.focus();
    context?.focusQuestion(null);
  }, [focusId, pending, context]);

  const own = refusal !== null && sentIds !== null && refusal.cardId === cardId ? refusal : null;
  // Shown while a question waits, and after a send or a refusal from here, to say how it went.
  if (context === null || (pending.length === 0 && sends === 0 && own === null)) return null;

  const answers = pending.flatMap((question) => {
    const answer = answerOf(question, drafts[question.id] ?? NO_QUESTION_DRAFT);
    return answer === null ? [] : [answer];
  });
  const index = /^answers\[(\d+)\]/.exec(own?.field ?? '')?.[1];
  const refusedId = index === undefined ? undefined : sentIds?.[Number(index)];
  const footRefusal = own !== null && !pending.some((question) => question.id === refusedId) ? own.detail : null;
  const asks = new Set(pending.map((question) => question.invocation_id));
  const waitsForAll = answers.length < pending.length
    && (answers.length > 0 || questions.some((question) => !isQuestionPending(question) && asks.has(question.invocation_id)));

  const setDraft = (questionId: string, change: Partial<QuestionDraft>): void => {
    setDrafts((all) => ({ ...all, [questionId]: { ...(all[questionId] ?? NO_QUESTION_DRAFT), ...change } }));
  };
  const send = (rest: boolean): void => {
    if (sending.current || (answers.length === 0 && !rest)) return;
    // The session's route would leave every pending question of the session to the agents: a turn names its own.
    const others = rest && cardId === null
      ? pending.filter((question) => !answers.some((answer) => answer.question_id === question.id))
        .map((question): QuestionAnswerInput => ({ question_id: question.id, mode: 'you_decide' }))
      : [];
    const sent = [...answers, ...others];
    const request: AnswerQuestionsRequest = {
      answers: sent,
      ...(rest && cardId !== null ? { you_decide_rest: true } : {}),
      ...(askMore && cardId === null ? { ask_more: true } : {}),
    };
    sending.current = true;
    setBusy(true);
    setSentIds(sent.map((answer) => answer.question_id));
    const store = useQuestionStore.getState();
    const posted = cardId === null
      ? store.answerQuestions(context.client, sessionId, request)
      : store.answerCardQuestions(context.client, sessionId, cardId, request);
    void posted.then((response) => {
      sending.current = false;
      setBusy(false);
      if (response !== null) setSends((count) => count + 1);
    });
  };

  return (
    <Protected level="guarded">
      <section ref={rootRef} aria-labelledby={`${baseId}-heading`} data-testid="answer-panel" className="space-y-3 rounded-lg border border-status-warning/30 bg-status-warning/10 px-3.5 py-2.5 text-xs">
        <QuestionLayoutSwitch
          baseId={baseId}
          headingRef={headingRef}
          pending={pending}
          drafts={drafts}
          busy={busy}
          askMore={askMore}
          cardId={cardId}
          answerCount={answers.length}
          waitsForAll={waitsForAll}
          refusal={own}
          refusedId={refusedId}
          footRefusal={footRefusal}
          pictureHost={pictureHost}
          onDraftChange={setDraft}
          onAskMoreChange={setAskMore}
          onSend={send}
        />
      </section>
    </Protected>
  );
}
