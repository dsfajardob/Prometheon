import { useMemo } from 'react';
import type { KeyboardEvent, ReactElement, RefObject } from 'react';
import type { CardId, UserQuestion } from '@prometheon/contracts';
import { singleKeyShortcutsEnabled } from '@prometheon/domain';
import type { QuestionRefusal } from '@prometheon/domain';
import {
  Annotation,
  AttachmentPasteZone,
  Button,
  Icon,
  SlotArt,
  Textarea,
  getLocale,
  part,
  translate,
  useListHotkeys,
  useThemeSlot,
  withAttachmentLinks,
} from '@prometheon/ui';
import type { AttachmentHost, MessageKey, MessageParams, PastedAttachment } from '@prometheon/ui';
import { OfflineGuard } from '../ConnectionStatusStrip';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** The contract's `QUESTION_TEXT_MAX_CHARS`, counted in code points as the daemon counts. */
export const QUESTION_ANSWER_MAX_CHARS = 2_000;

/** `pictures`: pasted into a free-text answer, sent as Markdown picture lines after its text. */
export interface QuestionDraft {
  readonly pick: string;
  readonly text: string;
  readonly pictures: readonly PastedAttachment[];
}

export const NO_QUESTION_DRAFT: QuestionDraft = { pick: '', text: '', pictures: [] };
export const QUESTION_CHOICE_PREFIX = 'choice:';

export interface QuestionOption {
  readonly value: string;
  readonly label: string;
  readonly isDefault: boolean;
}

/** What a question offers, in order. The daemon takes free text for every question, one with choices too. */
export function questionOptionsOf(question: UserQuestion): readonly QuestionOption[] {
  const choices = question.choices.map((choice, index) => ({
    value: `${QUESTION_CHOICE_PREFIX}${String(index)}`,
    label: choice,
    isDefault: choice === question.default_answer,
  }));
  const ownDefault = question.choices.includes(question.default_answer)
    ? []
    : [{ value: 'default', label: tr('answer.defaultIs', { answer: question.default_answer }), isDefault: false }];
  return [
    ...choices,
    ...ownDefault,
    { value: 'free_text', label: tr('answer.somethingElse'), isDefault: false },
    { value: 'you_decide', label: tr('answer.youDecide'), isDefault: false },
  ];
}

/** Arrow keys move the choice inside a question's group, as they do in a radio group. */
export function moveInRadioGroup(event: KeyboardEvent<HTMLDivElement>): void {
  const step = event.key === 'ArrowDown' || event.key === 'ArrowRight'
    ? 1
    : event.key === 'ArrowUp' || event.key === 'ArrowLeft'
      ? -1
      : 0;
  const radios = Array.from(event.currentTarget.querySelectorAll<HTMLInputElement>('input[type="radio"]'));
  const at = radios.findIndex((radio) => radio === event.target);
  const next = radios[(at + step + radios.length) % radios.length];
  if (step === 0 || at < 0 || next === undefined) return;
  event.preventDefault();
  next.focus();
  next.click();
}

export interface QuestionViewProps {
  readonly baseId: string;
  readonly headingRef: RefObject<HTMLParagraphElement | null>;
  readonly pending: readonly UserQuestion[];
  readonly drafts: Readonly<Record<string, QuestionDraft>>;
  readonly busy: boolean;
  readonly askMore: boolean;
  readonly cardId: CardId | null;
  readonly answerCount: number;
  readonly waitsForAll: boolean;
  readonly refusal: QuestionRefusal | null;
  readonly refusedId: string | undefined;
  readonly footRefusal: string | null;
  readonly pictureHost: AttachmentHost | null;
  readonly onDraftChange: (questionId: string, change: Partial<QuestionDraft>) => void;
  readonly onAskMoreChange: (askMore: boolean) => void;
  readonly onSend: (rest: boolean) => void;
}

const SPOTLIGHT_CONTROL_CLASS =
  'size-3.5 shrink-0 cursor-pointer accent-primary focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:cursor-default';

/**
 * Spotlight presentation of pending human-decision questions (`question.layout: spotlight`).
 * Renders inside `QuestionAnswerForm`'s guarded `<section data-testid="answer-panel">` so it keeps
 * the exact same handlers, test ids, accessibility roles, and `<Protected level="guarded">` scope.
 * The digits `1`-`9` are taken by that section for the question marked `data-question-id` that
 * holds the focus; the window keys below are for a theme that numbers the list (`list.hotkeys`).
 */
export function QuestionSpotlight(props: QuestionViewProps): ReactElement {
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
  const artSlot = useThemeSlot('question.art');
  const showArt = artSlot === 'picture';
  const firstPending = pending[0];
  const firstOptions = useMemo(
    () => (firstPending === undefined ? [] : questionOptionsOf(firstPending)),
    [firstPending],
  );
  const hotkeys = useListHotkeys({
    count: firstOptions.length,
    enabled: !busy && firstPending !== undefined,
    canTrigger: singleKeyShortcutsEnabled,
    onSelect: (index): void => {
      if (firstPending === undefined) return;
      const option = firstOptions[index];
      if (option === undefined) return;
      onDraftChange(firstPending.id, { pick: option.value });
    },
  });

  return (
    <div data-question-layout="spotlight" className="space-y-4 py-1">
      <div className="flex items-start justify-between gap-4">
        <p
          ref={headingRef}
          id={`${baseId}-heading`}
          tabIndex={-1}
          className="flex items-center gap-2 rounded-sm font-medium text-foreground focus:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
        >
          <Icon name="message-circle-question-mark" className="size-4 shrink-0 text-status-warning" aria-hidden="true" />
          {pending.length === 0 ? tr('answer.nothingWaits') : (
            <span className="tabular-nums">
              {tr(pending.length === 1 ? 'answer.waits.one' : 'answer.waits.other', { n: pending.length })}
            </span>
          )}
        </p>
        {showArt ? (
          <SlotArt
            slot="question.art"
            alt=""
            testId="question-art"
            className="h-16 w-16 shrink-0 rounded-md object-contain"
          />
        ) : null}
      </div>

      {pending.length === 0 ? null : (
        <>
          <div className="max-h-[36rem] space-y-5 overflow-y-auto pr-1">
            {pending.map((question, at) => {
              const id = `${baseId}-${String(at)}`;
              const draft = drafts[question.id] ?? NO_QUESTION_DRAFT;
              const tooLong = draft.pick === 'free_text'
                && Array.from(withAttachmentLinks(draft.text.trim(), draft.pictures)).length > QUESTION_ANSWER_MAX_CHARS;
              return (
                <div key={question.id} data-testid={`answer-question-${question.id}`} data-question-id={question.id} className="space-y-3">
                  <div className="space-y-1.5">
                    <p
                      id={`${id}-text`}
                      {...part('question-title')}
                      className="whitespace-pre-wrap break-words font-heading text-lg font-semibold leading-snug tracking-tight text-foreground"
                    >
                      {question.prompt_text}
                    </p>
                    <p id={`${id}-why`} className="whitespace-pre-wrap break-words text-xs text-muted-foreground">
                      <span className="font-medium">{tr('answer.why')}</span>
                      {question.rationale}
                    </p>
                  </div>

                  <div
                    role="radiogroup"
                    aria-labelledby={`${id}-text`}
                    aria-describedby={`${id}-why`}
                    onKeyDown={moveInRadioGroup}
                    className="grid grid-cols-2 gap-2.5"
                  >
                    {questionOptionsOf(question).map((option, optionIndex) => {
                      const selected = draft.pick === option.value;
                      const hotkey = at === 0 ? hotkeys.hotkeyFor(optionIndex) : null;
                      return (
                        <label
                          key={option.value}
                          {...part('answer-key', { state: { selected, disabled: busy } })}
                          className={[
                            'flex min-h-12 cursor-pointer items-start gap-2.5 rounded-lg border px-3.5 py-2.5 text-left text-xs transition-colors',
                            selected
                              ? 'border-primary bg-primary/10 text-foreground ring-1 ring-primary/40'
                              : 'border-border bg-secondary text-secondary-foreground hover:border-border-strong',
                            busy ? 'cursor-default opacity-60' : '',
                          ].filter(Boolean).join(' ')}
                        >
                          <input
                            {...part('radio', { state: { checked: selected, disabled: busy } })}
                            type="radio"
                            name={`${id}-answer`}
                            value={option.value}
                            checked={selected}
                            disabled={busy}
                            onChange={() => { onDraftChange(question.id, { pick: option.value }); }}
                            className={`mt-0.5 ${SPOTLIGHT_CONTROL_CLASS}`}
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
                          <span className="min-w-0 flex-1 whitespace-pre-wrap break-words font-medium">
                            {option.label}
                          </span>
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
                    <AttachmentPasteZone
                      upload={pictureHost?.upload ?? null}
                      attachments={draft.pictures}
                      disabled={busy}
                      testId={`answer-pictures-${question.id}`}
                      onAttachmentsChange={(pictures) => { onDraftChange(question.id, { pictures }); }}
                    >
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
                  {refusal !== null && refusedId === question.id ? (
                    <p role="alert" className="whitespace-pre-wrap break-words text-status-error">{refusal.detail}</p>
                  ) : null}
                </div>
              );
            })}
          </div>

          <div className="flex flex-wrap items-center gap-2 pt-1">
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
                <input
                  {...part('checkbox', { state: { checked: askMore, disabled: busy } })}
                  type="checkbox"
                  checked={askMore}
                  disabled={busy}
                  onChange={(event) => { onAskMoreChange(event.target.checked); }}
                  className={SPOTLIGHT_CONTROL_CLASS}
                />
                {tr('answer.askMore')}
              </label>
            ) : null}
          </div>

          {waitsForAll ? <p className="text-muted-foreground">{tr('answer.waitsForAll')}</p> : null}
        </>
      )}

      {footRefusal !== null ? <p role="alert" className="whitespace-pre-wrap break-words text-status-error">{footRefusal}</p> : null}
    </div>
  );
}
