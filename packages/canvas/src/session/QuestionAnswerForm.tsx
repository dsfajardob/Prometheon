import { useEffect, useId, useMemo, useRef, useState } from 'react';
import type { KeyboardEvent, ReactElement, RefObject } from 'react';
import type { AnswerQuestionsRequest, CardId, QuestionAnswerInput, SessionId, TurnId, UserQuestion } from '@prometheon/contracts';
import { isQuestionPending, selectCardQuestions, selectTurnQuestions, singleKeyShortcutsEnabled, useQuestionStore } from '@prometheon/domain';
import type { QuestionApiClient, QuestionRefusal, QuestionStoreState } from '@prometheon/domain';
import { Annotation, AttachmentPasteZone, Button, Icon, Textarea, getLocale, part, translate, useAttachmentHost, useI18n, useListHotkeys, useThemeSlot, withAttachmentLinks } from '@prometheon/ui';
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

/** A turn's own questions (those of no card), answered on the session's route, or one card's, answered on its route. */
export type AnswerScope = { readonly kind: 'turn'; readonly turnId: TurnId } | { readonly kind: 'card'; readonly cardId: CardId };

/** The questions of a scope, pending and answered, from the question store. */
export function selectScopeQuestions(sessionId: SessionId, scope: AnswerScope): (state: QuestionStoreState) => readonly UserQuestion[] {
  return scope.kind === 'card' ? selectCardQuestions(sessionId, scope.cardId) : selectTurnQuestions(sessionId, scope.turnId);
}

/**
 * How a send from the form ended: `sent` with the number of the scope's questions that still
 * wait, `refused` with the daemon's reason, or `gone` when nothing waits any more although no
 * answer was sent from here (answered elsewhere, or by the agents meanwhile).
 */
export type AnswerOutcome =
  | { readonly kind: 'sent'; readonly remaining: number }
  | { readonly kind: 'refused'; readonly refusal: QuestionRefusal }
  | { readonly kind: 'gone' };

/** Home's form: no heading, no theme layout, at most `limit` questions, then a way to the session for the others. */
export interface CompactAnswerOptions {
  readonly limit: number;
  /** Names the form for assistive technology (the row's own sentence). */
  readonly label: string;
  /** Opens the session, where the questions past `limit` are answered. */
  readonly onOpenRest: () => void;
  /** Escape: the form closes. */
  readonly onClose: () => void;
}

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

/** A field that takes typed characters: a digit typed there is text, never a pick. Radios and checkboxes take none. */
function takesText(target: HTMLElement): boolean {
  if (target.tagName === 'TEXTAREA' || target.tagName === 'SELECT' || target.isContentEditable || target.closest('[contenteditable="true"]') !== null) return true;
  return target instanceof HTMLInputElement && !['radio', 'checkbox', 'button', 'submit', 'reset'].includes(target.type);
}

/**
 * The digit `1`-`9` pressed with the focus inside the form, outside a text field, picks that
 * option of the question holding the focus (the first one shown otherwise) and nothing else:
 * sending stays Cmd/Ctrl+Enter or the button. Handled on the form itself, so it works in every
 * theme (a guarded surface never follows `list.hotkeys`) and, held back, no window listener of
 * the page (a numbered list of sessions) takes the same key.
 */
function pickByDigit(
  event: KeyboardEvent<HTMLElement>,
  shown: readonly UserQuestion[],
  pick: (questionId: string, value: string) => void,
): void {
  const { target } = event;
  if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey || event.shiftKey || !/^[1-9]$/.test(event.key)) return;
  if (!(target instanceof HTMLElement) || takesText(target) || !singleKeyShortcutsEnabled()) return;
  const holder = target.closest<HTMLElement>('[data-question-id]');
  const question = shown.find((candidate) => candidate.id === holder?.dataset['questionId']) ?? shown[0];
  const option = question === undefined ? undefined : questionOptionsOf(question)[Number(event.key) - 1];
  if (question === undefined || option === undefined) return;
  event.preventDefault();
  pick(question.id, option.value);
  // From a radio of that question the focus follows the pick, as the arrow keys move it.
  if (target instanceof HTMLInputElement && target.type === 'radio' && holder !== null) {
    holder.querySelector<HTMLInputElement>(`input[type="radio"][value="${option.value}"]`)?.focus();
  }
}

interface LayoutSwitchProps extends QuestionViewProps {
  /** Home's form; null in the session. */
  readonly compact: CompactAnswerOptions | null;
  /** The scope's questions that wait past `compact.limit`. */
  readonly hidden: number;
}

/** Renders inside the caller's `<Protected level="guarded">` so `useThemeSlot` honours `THEME_GUARDED_SLOTS`. */
function QuestionLayoutSwitch(props: LayoutSwitchProps): ReactElement {
  const slotLayout = useThemeSlot('question.layout');
  // The theme's spotlight stays in the session; Home's row is always the compact form.
  const layout = props.compact === null ? slotLayout : 'form';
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
    compact,
    hidden,
  } = props;
  return (
    <>
      {compact === null ? (
        <p ref={headingRef} id={`${baseId}-heading`} tabIndex={-1} className="flex items-center gap-2 rounded-sm font-medium text-foreground focus:outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
          <Icon name="message-circle-question-mark" className="size-3.5 shrink-0 text-status-warning" aria-hidden="true" />
          {pending.length === 0 ? tr('answer.nothingWaits') : (
            <span className="tabular-nums">{tr(pending.length === 1 ? 'answer.waits.one' : 'answer.waits.other', { n: pending.length })}</span>
          )}
        </p>
      ) : null}
      {pending.length === 0 ? null : (
        <>
          <div className="max-h-[28rem] space-y-4 overflow-y-auto pr-1">
            {pending.map((question, at) => {
              const id = `${baseId}-${String(at)}`;
              const draft = drafts[question.id] ?? NO_QUESTION_DRAFT;
              const tooLong = draft.pick === 'free_text' && Array.from(withAttachmentLinks(draft.text.trim(), draft.pictures)).length > QUESTION_ANSWER_MAX_CHARS;
              return (
                <div key={question.id} data-testid={`answer-question-${question.id}`} data-question-id={question.id} className="space-y-1.5">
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
          {compact !== null && hidden > 0 ? (
            <Button variant="link" size="xs" testId="answer-open-rest" onClick={compact.onOpenRest}>
              {tr(hidden === 1 ? 'home.needsYou.answer.rest.one' : 'home.needsYou.answer.rest.other', { n: hidden })}
            </Button>
          ) : null}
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
            {cardId === null && compact === null ? (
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

export interface QuestionAnswerFormOptions {
  readonly sessionId: SessionId;
  readonly scope: AnswerScope;
  readonly client: QuestionApiClient;
  /** The question whose form takes the focus once it shows it; null when none asks. */
  readonly focusQuestionId?: string | null | undefined;
  /** Called once the form took the focus asked for. */
  readonly onFocusTaken?: (() => void) | undefined;
  /** Home's form; absent in the session. */
  readonly compact?: CompactAnswerOptions | undefined;
  readonly onOutcome?: ((outcome: AnswerOutcome) => void) | undefined;
}

/** What the caller's `<section>` takes: the form's own handlers and names, and what goes inside it. */
export interface QuestionAnswerForm {
  readonly sectionProps: {
    readonly ref: RefObject<HTMLElement | null>;
    readonly onKeyDown: (event: KeyboardEvent<HTMLElement>) => void;
    readonly 'aria-labelledby'?: string;
    readonly 'aria-label'?: string;
  };
  readonly body: ReactElement;
}

/**
 * The pending questions of a turn or of a card, each with its reason, and the person's answers
 * to them: the session's panel and Home's row draw the same form. It reads the questions from
 * the question store; whoever mounts it keeps the session watched there. The caller draws the
 * frame, a `<section>` inside `<Protected level="guarded">` (a decision surface, which the theme
 * contract names by the file that draws it); null while the form has nothing to show.
 */
export function useQuestionAnswerForm(options: QuestionAnswerFormOptions): QuestionAnswerForm | null {
  const { sessionId, scope, client, focusQuestionId = null, onFocusTaken, onOutcome } = options;
  const compact = options.compact ?? null;
  useI18n();
  const pictureHost = useAttachmentHost();
  const cardId = scope.kind === 'card' ? scope.cardId : null;
  const questions = useQuestionStore(selectScopeQuestions(sessionId, scope));
  const refusal = useQuestionStore((state) => state.sessions[sessionId]?.refusal ?? null);
  const loaded = useQuestionStore((state) => state.sessions[sessionId]?.loaded ?? false);
  const pending = useMemo(() => questions.filter(isQuestionPending), [questions]);
  const shown = useMemo(() => (compact === null ? pending : pending.slice(0, compact.limit)), [compact, pending]);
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
  const callbacks = useRef({ onFocusTaken, onOutcome });
  useEffect(() => { callbacks.current = { onFocusTaken, onOutcome }; });

  useEffect(() => {
    if (sends === 0) return;
    (rootRef.current?.querySelector<HTMLInputElement>('input[type="radio"]') ?? headingRef.current)?.focus();
  }, [sends]);
  useEffect(() => {
    if (focusQuestionId === null || !pending.some((question) => question.id === focusQuestionId)) return;
    rootRef.current?.querySelector<HTMLInputElement>('input[type="radio"]')?.focus();
    callbacks.current.onFocusTaken?.();
  }, [focusQuestionId, pending]);
  // Nothing waits although nothing was sent from here: answered elsewhere, or by the agents.
  useEffect(() => {
    if (loaded && pending.length === 0 && sends === 0 && !sending.current) callbacks.current.onOutcome?.({ kind: 'gone' });
  }, [loaded, pending.length, sends]);

  const own = refusal !== null && sentIds !== null && refusal.cardId === cardId ? refusal : null;
  // Shown while a question waits, and after a send or a refusal from here, to say how it went.
  if (pending.length === 0 && sends === 0 && own === null) return null;

  const answers = shown.flatMap((question) => {
    const answer = answerOf(question, drafts[question.id] ?? NO_QUESTION_DRAFT);
    return answer === null ? [] : [answer];
  });
  const index = /^answers\[(\d+)\]/.exec(own?.field ?? '')?.[1];
  const refusedId = index === undefined ? undefined : sentIds?.[Number(index)];
  const footRefusal = own !== null && !shown.some((question) => question.id === refusedId) ? own.detail : null;
  const asks = new Set(pending.map((question) => question.invocation_id));
  const waitsForAll = answers.length < pending.length
    && (answers.length > 0 || questions.some((question) => !isQuestionPending(question) && asks.has(question.invocation_id)));

  const setDraft = (questionId: string, change: Partial<QuestionDraft>): void => {
    setDrafts((all) => ({ ...all, [questionId]: { ...(all[questionId] ?? NO_QUESTION_DRAFT), ...change } }));
  };
  const send = (rest: boolean): void => {
    if (sending.current || (answers.length === 0 && !rest)) return;
    // The session's route would leave every pending question of the session to the agents: a turn
    // names its own. Questions the form does not show are never decided from it.
    const everyShown = shown.length === pending.length;
    const others = rest && (cardId === null || !everyShown)
      ? shown.filter((question) => !answers.some((answer) => answer.question_id === question.id))
        .map((question): QuestionAnswerInput => ({ question_id: question.id, mode: 'you_decide' }))
      : [];
    const sent = [...answers, ...others];
    const request: AnswerQuestionsRequest = {
      answers: sent,
      ...(rest && cardId !== null && everyShown ? { you_decide_rest: true } : {}),
      ...(askMore && cardId === null && compact === null ? { ask_more: true } : {}),
    };
    sending.current = true;
    setBusy(true);
    setSentIds(sent.map((answer) => answer.question_id));
    const store = useQuestionStore.getState();
    const posted = cardId === null
      ? store.answerQuestions(client, sessionId, request)
      : store.answerCardQuestions(client, sessionId, cardId, request);
    void posted.then((response) => {
      sending.current = false;
      setBusy(false);
      const state = useQuestionStore.getState();
      if (response !== null) {
        setSends((count) => count + 1);
        callbacks.current.onOutcome?.({ kind: 'sent', remaining: selectScopeQuestions(sessionId, scope)(state).filter(isQuestionPending).length });
        return;
      }
      const refused = state.sessions[sessionId]?.refusal ?? null;
      if (refused !== null) callbacks.current.onOutcome?.({ kind: 'refused', refusal: refused });
    });
  };
  const onKeyDown = (event: KeyboardEvent<HTMLElement>): void => {
    if (busy) return;
    // Cmd/Ctrl+Enter sends from anywhere in the form, as it does from a text field.
    if (event.key === 'Enter' && (event.metaKey || event.ctrlKey) && !event.defaultPrevented) {
      event.preventDefault();
      send(false);
      return;
    }
    pickByDigit(event, shown, (questionId, value) => { setDraft(questionId, { pick: value }); });
    if (compact === null || event.key !== 'Escape' || event.defaultPrevented) return;
    // A typed answer is not thrown away by Escape.
    const { target } = event;
    if (target instanceof HTMLTextAreaElement && target.value.trim() !== '') return;
    event.preventDefault();
    compact.onClose();
  };

  return {
    sectionProps: {
      ref: rootRef,
      onKeyDown,
      ...(compact === null ? { 'aria-labelledby': `${baseId}-heading` } : { 'aria-label': compact.label }),
    },
    body: (
      <QuestionLayoutSwitch
        baseId={baseId}
        headingRef={headingRef}
        pending={shown}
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
        compact={compact}
        hidden={pending.length - shown.length}
      />
    ),
  };
}
