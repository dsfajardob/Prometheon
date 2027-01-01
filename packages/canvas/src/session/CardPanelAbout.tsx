import { useEffect, useRef, useState } from 'react';
import type { KeyboardEvent, ReactElement } from 'react';
import type { Session, SessionCard, UpdateSessionCardRequest } from '@prometheon/contracts';
import { useProjectStore, useSessionStore } from '@prometheon/domain';
import { Button, FIELD_CLASS, Icon, cn, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { formatBoardColumnLabel } from './sessionFormatters';
import { CardEstimateCompare, cardNumbers, useSessionEstimateRead } from './EstimateRanges';
import { useRunningInvocations } from './LiveActivityLine';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** A list mark a criterion line may start with: `-`, `*`, `•`, `[ ]`, `[x]`, `1.` or `1)` (one or two digits: `2024.` is a year). */
const LIST_MARK = /^(?:[-*•+]\s+|\[[ xX]\]\s*|\d{1,2}[.)]\s+)/u;
/** A Markdown heading line (`# Acceptance criteria`): not a criterion. */
const HEADING = /^#{1,6}\s/u;

/** One line without its list marks, however many lead it (`- [ ] It loads`). */
function withoutMarks(line: string): string {
  let text = line.trim();
  for (let next = text.replace(LIST_MARK, '').trim(); next !== text; next = text.replace(LIST_MARK, '').trim()) text = next;
  return text;
}

/** The acceptance criteria as a list: one per line that holds text, its list marks and headings left out. */
export function criteriaLines(text: string | null | undefined): string[] {
  return (text ?? '').split('\n').filter((line) => !HEADING.test(line.trim())).map(withoutMarks).filter((line) => line.length > 0);
}

/**
 * What a person may change of what the card asks (its description and acceptance criteria):
 * anything before its work starts, the same once it left the Backlog (the note says when it is
 * worked to), and nothing once it is Done. The daemon holds the same rule.
 */
export type CardAskEdit = 'free' | 'later_run' | 'read_only';

export function cardAskEdit(card: SessionCard): CardAskEdit {
  if (card.column === 'Done') return 'read_only';
  return card.column === 'Backlog' ? 'free' : 'later_run';
}

/**
 * When a change to what a card out of the Backlog asks is worked to, as it stands: a run going
 * on does not see it and the card runs again after it; work waiting for review was done before
 * it; otherwise the card's next run reads it. Null for a Backlog or Done card.
 */
export function askChangeNote(card: SessionCard, running: boolean): string | null {
  if (cardAskEdit(card) !== 'later_run') return null;
  if (running) return tr('cardPanel.changeLive');
  return card.column === 'HumanReview' ? tr('cardPanel.changeReview') : tr('cardPanel.changeNextRun');
}

/** What the card's checks said, as one line: passed, approved though they did not pass, not passed; null while nothing checked it. */
export function checksVerdict(card: SessionCard): { readonly text: string; readonly passed: boolean } | null {
  if (card.qa_passed === true) return { text: tr('cardPanel.checksPassed'), passed: true };
  if (card.qa_passed !== false) return null;
  if (card.column !== 'Done') return { text: tr('cardPanel.checksNotPassed'), passed: false };
  return { text: card.auto_approved === true ? tr('cardPanel.approvedByYoloNotPassed') : tr('cardPanel.approvedNotPassed'), passed: false };
}

/** Whether a run of the card is going now. */
function useCardRunning(session: Session, card: SessionCard): boolean {
  const running = useRunningInvocations(session.id);
  return running.some((run) => run.cardId === card.id);
}

/** The tinted pill of a card's column. */
export function cardColumnPillClass(card: SessionCard): string {
  switch (card.column) {
    case 'Done': return 'bg-status-success/14 text-status-success';
    case 'Blocked': return 'bg-status-error/14 text-status-error';
    case 'HumanReview': return 'bg-status-warning/14 text-status-warning';
    case 'Backlog':
    case 'InProgress':
    case 'ToTest': return 'bg-secondary text-secondary-foreground';
    default: return card.column satisfies never;
  }
}

/**
 * Why the card is put off for later, or null while it is in the plan. `laterCodes` are the plan's
 * cards put off (its own and those waiting on one); without a plan read only the card's own mark counts.
 */
export function laterReason(card: SessionCard, laterCodes: ReadonlySet<string> | null): string | null {
  if (card.chat_draft === true) return tr('plan.later.draft');
  if (laterCodes === null) return card.later === true ? tr('plan.later.putOff') : null;
  if (!laterCodes.has(card.code)) return null;
  // The person, the planner or the size limit put it off: the card does not record which.
  if (card.later === true) return tr('plan.later.putOff');
  const waitsOn = card.depends_on_codes.filter((code) => laterCodes.has(code));
  return waitsOn.length === 0 ? tr('plan.later.putOff') : tr('plan.later.waitsFor', { codes: waitsOn.join(', ') });
}

/** The line under the panel's title: the card's column, its owner and its size. */
export function CardPanelMeta(props: { readonly card: SessionCard }): ReactElement {
  const { card } = props;
  const { t } = useI18n();
  return (
    <>
      <span data-testid="card-panel-column" className={`rounded-sm px-1.5 py-0.5 text-2xs font-medium ${cardColumnPillClass(card)}`}>{formatBoardColumnLabel(card.column)}</span>
      <span>{card.assigned_agent_name ?? t('plan.noOwner')}</span>
      <span aria-hidden="true">·</span>
      <span>{t('plan.size', { size: card.size })}</span>
    </>
  );
}

function CriteriaList(props: { readonly lines: readonly string[] }): ReactElement {
  const { lines } = props;
  return (
    <ul data-testid="card-panel-criteria" className="list-disc space-y-1 pl-4 text-sm leading-snug text-foreground marker:text-muted-foreground">
      {lines.map((line, i) => (
        // Two criteria may read the same: their place tells them apart.
        <li key={`${String(i)}-${line}`} data-testid={`card-panel-criterion-${String(i)}`} className="whitespace-pre-line">{line}</li>
      ))}
    </ul>
  );
}

function sameLines(a: readonly string[], b: readonly string[]): boolean {
  return a.length === b.length && a.every((line, i) => line === b[i]);
}

/**
 * Edits the description and the acceptance criteria against what they read when it opened, and
 * sends only what the person changed. Escape closes it, not the panel.
 */
function AboutEditor(props: {
  readonly session: Session;
  readonly card: SessionCard;
  readonly running: boolean;
  readonly onDone: (savedNote: string | null) => void;
}): ReactElement {
  const { session, card, running, onDone } = props;
  const { t } = useI18n();
  // What the card asked when the editor opened: the change is read against it, not the live card.
  const [opened] = useState(() => ({ brief: card.brief, lines: criteriaLines(card.acceptance_criteria) }));
  const [brief, setBrief] = useState(card.brief);
  const [lines, setLines] = useState<readonly string[]>(() => (opened.lines.length > 0 ? opened.lines : ['']));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const briefRef = useRef<HTMLTextAreaElement | null>(null);
  const inputs = useRef<(HTMLInputElement | null)[]>([]);
  useEffect(() => { briefRef.current?.focus(); }, []);
  const done = card.column === 'Done';
  const note = askChangeNote(card, running);
  const focusLater = (at: number): void => { requestAnimationFrame(() => { inputs.current[at]?.focus(); }); };
  const setLine = (at: number, text: string): void => { setLines((prev) => prev.map((line, i) => (i === at ? text : line))); };
  const addLine = (after: number): void => {
    setLines((prev) => [...prev.slice(0, after + 1), '', ...prev.slice(after + 1)]);
    focusLater(after + 1);
  };
  const removeLine = (at: number): void => {
    setLines((prev) => (prev.length <= 1 ? [''] : prev.filter((_, i) => i !== at)));
    focusLater(Math.max(0, at - 1));
  };
  const onLineKey = (at: number, event: KeyboardEvent<HTMLInputElement>): void => {
    if (event.key === 'Enter') { event.preventDefault(); addLine(at); }
    else if (event.key === 'Backspace' && (lines[at] ?? '').length === 0 && lines.length > 1) { event.preventDefault(); removeLine(at); }
  };
  const save = async (): Promise<void> => {
    if (done) return;
    const criteria = lines.map((line) => line.trim()).filter((line) => line.length > 0);
    const req: UpdateSessionCardRequest = {
      ...(brief.trim() !== opened.brief.trim() ? { brief: brief.trim() } : {}),
      ...(!sameLines(criteria, opened.lines) ? { acceptance_criteria: criteria.join('\n') } : {}),
    };
    if (Object.keys(req).length === 0) { onDone(null); return; }
    setBusy(true);
    setError(null);
    // Kept by the daemon or not at all: a refusal, or no daemon, leaves the card as it was.
    const refused = await useSessionStore.getState().saveCard(session.id, card.id, req);
    setBusy(false);
    if (refused === null) onDone(note);
    else setError(refused);
  };
  return (
    <form data-testid="card-panel-editor" className="space-y-3" onSubmit={(e) => { e.preventDefault(); void save(); }}
      onKeyDown={(e) => { if (e.key === 'Escape' && !busy) { e.preventDefault(); onDone(null); } }}>
      <label className="flex flex-col gap-1 text-xs font-medium text-foreground">
        {t('cardPanel.description')}
        <textarea {...part('field')} ref={briefRef} data-testid="card-panel-edit-brief" rows={3} value={brief} disabled={busy || done} onChange={(e) => { setBrief(e.target.value); }}
          placeholder={t('cardEdit.briefPlaceholder')} className={`${FIELD_CLASS} min-h-16 py-1.5 font-normal`} />
      </label>
      <fieldset className="space-y-1.5">
        <legend className="mb-1 text-xs font-medium text-foreground">{t('cardEdit.acceptance')}</legend>
        {lines.map((line, i) => (
          // A criterion being typed has no id but its place.
          <div key={i} className="flex items-center gap-1.5">
            <input {...part('field')} ref={(el) => { inputs.current[i] = el; }} data-testid={`card-panel-edit-criterion-${String(i)}`} value={line} disabled={busy || done}
              aria-label={t('cardPanel.criterion', { n: i + 1 })} placeholder={t('cardPanel.criterionPlaceholder')}
              onChange={(e) => { setLine(i, e.target.value); }} onKeyDown={(e) => { onLineKey(i, e); }} className={cn(FIELD_CLASS, 'min-w-0 flex-1')} />
            <Button variant="ghost" size="icon-sm" testId={`card-panel-remove-criterion-${String(i)}`} ariaLabel={t('cardPanel.removeCriterion', { n: i + 1 })} disabled={busy || done} onClick={() => { removeLine(i); }}>
              <Icon name="x" className="size-3.5" aria-hidden="true" />
            </Button>
          </div>
        ))}
        <Button variant="ghost" size="xs" testId="card-panel-add-criterion" disabled={busy || done} onClick={() => { addLine(lines.length - 1); }}>{t('cardPanel.addCriterion')}</Button>
      </fieldset>
      {done ? <p role="status" data-testid="card-panel-done-now" className="text-xs text-muted-foreground">{t('cardPanel.doneNow')}</p> : null}
      {!done && note !== null ? <p data-testid="card-panel-change-note" className="text-xs text-muted-foreground">{note}</p> : null}
      {error !== null ? <p role="alert" data-testid="card-panel-edit-error" className="text-xs text-status-error">{error}</p> : null}
      <div className="flex items-center gap-2">
        <Button type="submit" variant="primary" size="sm" testId="card-panel-save" disabled={busy || done}>{t('plans.save')}</Button>
        <Button variant="ghost" size="sm" testId="card-panel-cancel" disabled={busy} onClick={() => { onDone(null); }}>{done ? t('ui.common.close') : t('ui.common.cancel')}</Button>
      </div>
    </form>
  );
}

/** What the card waits for and what waits for it, its folder, its estimate and whether it is put off. */
function CardPlanFacts(props: { readonly session: Session; readonly card: SessionCard }): ReactElement | null {
  const { session, card } = props;
  const { t } = useI18n();
  const projects = useProjectStore((state) => state.projects);
  const { actuals } = useSessionEstimateRead(session);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const codes = new Set(session.cards.map((c) => c.code));
  const waitsFor = card.depends_on_codes;
  const neededBy = session.cards.filter((c) => c.id !== card.id && c.depends_on_codes.includes(card.code)).map((c) => c.code);
  const missing = waitsFor.filter((code) => !codes.has(code));
  const folder = card.folder_id ? (projects.find((p) => p.id === session.project_id)?.linked_folders ?? []).find((f) => f.id === card.folder_id)?.label ?? card.folder_id : null;
  // The card's own mark, which every view has: not the plan, which only Plan reads again.
  const later = laterReason(card, null);
  const forecast = session.current_estimate ?? null;
  const hasForecast = forecast !== null && Object.keys(forecast.cards).length > 0;
  const act = (run: () => Promise<string | null>): void => {
    if (busy) return;
    setBusy(true);
    setRefusal(null);
    void run().then((why) => { setRefusal(why); }).finally(() => { setBusy(false); });
  };
  const removeMissing = (code: string): void => {
    act(() => useSessionStore.getState().editCardDependency(session.id, card.id, code, true));
  };
  const setLater = (value: boolean): void => {
    act(() => useSessionStore.getState().saveCard(session.id, card.id, { later: value }));
  };
  const row = (label: string, value: string, testId: string): ReactElement => (
    <div data-testid={testId} className="flex gap-3"><dt className="w-24 shrink-0 text-muted-foreground">{label}</dt><dd className="min-w-0 tabular-nums text-foreground">{value}</dd></div>
  );
  return (
    <div data-testid="card-panel-plan" className="space-y-3 text-xs">
      <dl className="space-y-1.5">
        {row(t('planCard.waitsFor'), waitsFor.length > 0 ? waitsFor.join(', ') : t('planCard.nothing'), 'card-panel-waits-for')}
        {row(t('planCard.neededBy'), neededBy.length > 0 ? neededBy.join(', ') : t('planCard.nothing'), 'card-panel-needed-by')}
        {folder !== null ? row(t('dashboard.folder'), folder, 'card-panel-folder') : null}
      </dl>
      <CardEstimateCompare card={card} numbers={cardNumbers(session, card.id, actuals)} hasForecast={hasForecast} />
      {missing.length > 0 ? (
        <div data-testid="card-panel-missing" className="space-y-1.5">
          <p className="text-status-error">{t('planCard.missing')}</p>
          {missing.map((code) => (
            <div key={code} className="flex items-center justify-between gap-2">
              <span className="font-mono text-muted-foreground">{code}</span>
              <Button variant="secondary" size="sm" testId={`card-panel-remove-${code}`} disabled={busy} onClick={() => { removeMissing(code); }}>{t('project.remove')}</Button>
            </div>
          ))}
        </div>
      ) : null}
      {later !== null ? <p data-testid="card-panel-later" className="text-muted-foreground">{later}</p> : null}
      {card.column === 'Backlog' && card.chat_draft !== true ? (
        <Button variant="secondary" size="sm" testId="card-panel-later-toggle" disabled={busy} onClick={() => { setLater(card.later !== true); }}>
          {card.later === true ? t('planCard.putBack') : t('planCard.putOff')}
        </Button>
      ) : null}
      {refusal !== null ? <p role="alert" data-testid="card-panel-plan-error" className="text-status-error">{refusal}</p> : null}
    </div>
  );
}

/**
 * The top of the card panel that Board and Plan share: what the card asks (its description and
 * its acceptance criteria, first and easy to read, editable while the card is not Done) with
 * what its checks said, then where it stands in the plan.
 */
export function CardPanelAbout(props: { readonly session: Session; readonly card: SessionCard }): ReactElement {
  const { session, card } = props;
  const { t } = useI18n();
  const running = useCardRunning(session, card);
  const [editing, setEditing] = useState(false);
  // Once the editor closes the focus goes back to Edit.
  const [returnFocus, setReturnFocus] = useState(false);
  // A change saved out of the Backlog says once when it is worked to.
  const [savedNote, setSavedNote] = useState<string | null>(null);
  const edit = cardAskEdit(card);
  const criteria = criteriaLines(card.acceptance_criteria);
  const verdict = checksVerdict(card);
  return (
    <section data-testid="card-panel-about" aria-label={t('cardPanel.about')} className="mb-4 space-y-4 border-b border-border pb-4">
      {editing ? (
        <AboutEditor session={session} card={card} running={running} onDone={(note) => { setEditing(false); setReturnFocus(true); setSavedNote(note); }} />
      ) : (
        <div className="space-y-3">
          {card.brief.trim().length > 0 ? <p data-testid="card-panel-brief" className="whitespace-pre-line text-sm leading-relaxed text-foreground">{card.brief}</p> : null}
          <div className="space-y-2">
            <div className="flex items-center gap-2">
              <h3 className="text-xs font-medium text-foreground">{t('cardEdit.acceptance')}</h3>
              {criteria.length > 0 ? <span data-testid="card-panel-criteria-count" className="text-xs tabular-nums text-muted-foreground">{String(criteria.length)}</span> : null}
              {edit !== 'read_only' ? (
                <Button variant="ghost" size="xs" testId="card-panel-edit" className="ml-auto" autoFocus={returnFocus} onClick={() => { setSavedNote(null); setEditing(true); }}>
                  <Icon name="pencil" className="size-3" aria-hidden="true" />{t('board.edit')}
                </Button>
              ) : null}
            </div>
            {criteria.length > 0 ? <CriteriaList lines={criteria} /> : <p data-testid="card-panel-no-criteria" className="text-xs text-muted-foreground">{t('cardPanel.noCriteria')}</p>}
            {verdict !== null ? (
              <p data-testid="card-panel-checks" className={cn('flex items-center gap-1.5 text-xs', verdict.passed ? 'text-status-success' : 'text-status-warning')}>
                <Icon name={verdict.passed ? 'check' : 'alert-triangle'} className="size-3.5 shrink-0" aria-hidden="true" />{verdict.text}
              </p>
            ) : null}
            {savedNote !== null ? <p data-testid="card-panel-saved" className="text-xs text-muted-foreground">{t('cardPanel.saved', { note: savedNote })}</p> : null}
          </div>
        </div>
      )}
      <CardPlanFacts session={session} card={card} />
    </section>
  );
}
