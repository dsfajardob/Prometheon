import { useEffect, useRef, useState } from 'react';
import type { KeyboardEvent, ReactElement } from 'react';
import type { Session, SessionCard, UpdateSessionCardRequest } from '@prometheon/contracts';
import { useProjectStore, useSessionStore } from '@prometheon/domain';
import { Button, FIELD_CLASS, Icon, cn, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { formatBoardColumnLabel } from './sessionFormatters';
import { CardEstimateCompare, cardNumbers, useSessionEstimateRead } from './EstimateRanges';
import { cardLanding, useDeliveryFolders } from './cardLanding';
import { AgentFace } from './talk/AgentFace';
import { StageGlyph } from './board/StageGlyph';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** A list mark a criterion line may start with: `-`, `*`, `•`, `[ ]`, `[x]`, `1.` or `1)` (one or two digits: `2024.` is a year). */
const LIST_MARK = /^(?:[-*•+]\s+|\[[ xX]\]\s*|\d{1,2}[.)]\s+)/u;
/** A Markdown heading line (`# Acceptance criteria`): not a criterion. */
const HEADING = /^#{1,6}\s/u;
/** A numbered list mark, to number a criterion added after it. */
const NUMBERED = /^(\s*)(\d{1,2})([.)]\s+)$/u;

/** One line without its list marks, however many lead it (`- [ ] It loads`). */
function withoutMarks(line: string): string {
  let text = line.trim();
  for (let next = text.replace(LIST_MARK, '').trim(); next !== text; next = text.replace(LIST_MARK, '').trim()) text = next;
  return text;
}

/** One line of the acceptance criteria as written: a heading, a blank line, or a criterion with the marks before it. */
export type CriteriaRow =
  | { readonly kind: 'heading'; readonly raw: string }
  | { readonly kind: 'blank'; readonly raw: string }
  | { readonly kind: 'item'; readonly raw: string; readonly prefix: string; readonly text: string };

/** The acceptance criteria line by line, as written: each criterion apart from its list marks. */
export function criteriaRows(text: string | null | undefined): CriteriaRow[] {
  return (text ?? '').split('\n').map((raw): CriteriaRow => {
    const trimmed = raw.trim();
    if (trimmed.length === 0) return { kind: 'blank', raw };
    if (HEADING.test(trimmed)) return { kind: 'heading', raw };
    const body = withoutMarks(raw);
    const end = raw.trimEnd();
    return { kind: 'item', raw, prefix: end.slice(0, end.length - body.length), text: body };
  });
}

/** The acceptance criteria as a list: one per line that holds text, its list marks and headings left out. */
export function criteriaLines(text: string | null | undefined): string[] {
  return criteriaRows(text).flatMap((row) => (row.kind === 'item' ? [row.text] : []));
}

/** A heading's words without its `#` marks. */
function headingText(raw: string): string {
  return raw.trim().replace(/^#{1,6}\s+/u, '');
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
 * When a change to what a card out of the Backlog asks is worked to. The run holds the card
 * from In progress to Human review, queued for a place or at a review of its own: the work
 * going on does not see the change, and the card's next run reads it, whether this run passes
 * (the card runs again before it is Done) or fails. Work waiting for the person's review was
 * done before it; a Blocked card's next run reads it. Null for a Backlog or Done card.
 */
export function askChangeNote(card: SessionCard): string | null {
  switch (card.column) {
    case 'InProgress':
    case 'ToTest': return tr('cardPanel.changeLive');
    case 'HumanReview': return tr('cardPanel.changeReview');
    case 'Blocked': return tr('cardPanel.changeNextRun');
    case 'Backlog':
    case 'Done': return null;
    default: return card.column satisfies never;
  }
}

/**
 * What the card's checks said, as one line: passed, approved though they did not pass, not
 * passed (and that what it asks changed since); null while nothing checked it.
 */
export function checksVerdict(card: SessionCard): { readonly text: string; readonly passed: boolean } | null {
  if (card.qa_passed === true) return { text: tr('cardPanel.checksPassed'), passed: true };
  if (card.qa_passed !== false) return null;
  if (card.column !== 'Done') {
    const text = card.asks_changed === true ? tr('cardPanel.checksNotPassedChanged') : tr('cardPanel.checksNotPassed');
    return { text, passed: false };
  }
  return { text: card.auto_approved === true ? tr('cardPanel.approvedByYoloNotPassed') : tr('cardPanel.approvedNotPassed'), passed: false };
}

/**
 * What happens to a card whose brief or criteria changed after its work read them: approved at
 * its review, it runs again with the new text instead of going Done; anywhere else its next run
 * reads them. Null when nothing changed since.
 */
export function asksChangedLine(card: SessionCard): string | null {
  if (card.asks_changed !== true) return null;
  return card.column === 'HumanReview' ? tr('cardPanel.asksChangedReview') : tr('cardPanel.asksChangedRun');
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

/** The line under the panel's title: the card's column (and, once Done, where its work lands), its owner and its size. */
export function CardPanelMeta(props: { readonly session: Session; readonly card: SessionCard }): ReactElement {
  const { session, card } = props;
  const { t } = useI18n();
  const landing = cardLanding(session, card, useDeliveryFolders(session.id));
  const owner = card.assigned_agent_name ?? null;
  // The owner's face is looked up by name among the session's agents, as the Board's card does.
  const ownerId = owner === null ? undefined : session.turns.flatMap((turn) => turn.agents).find((agent) => agent.agent_name === owner)?.agent_id ?? undefined;
  return (
    <>
      {/* The stage as the Board draws it: its glyph in the stage's colour, then its name. */}
      <span data-testid="card-panel-column" className="inline-flex items-center gap-1.5 text-xs text-foreground">
        <StageGlyph column={card.column} chosenForRound={card.column === 'Backlog' && card.chosen_for_round === true} size="header" testId="card-panel-column-glyph" />
        {formatBoardColumnLabel(card.column)}
      </span>
      {landing !== null ? <span data-testid="card-panel-landing" data-landing={landing.state} className={landing.state === 'held' ? 'text-status-warning' : undefined}>{landing.text}</span> : null}
      {landing !== null ? <span aria-hidden="true">·</span> : null}
      {owner === null ? <span>{t('plan.noOwner')}</span> : (
        <span data-testid="card-panel-owner" className="inline-flex items-center gap-1.5">
          <AgentFace agentId={ownerId} name={owner} size={16} />
          {owner}
        </span>
      )}
      <span aria-hidden="true">·</span>
      <span>{t('plan.size', { size: card.size })}</span>
    </>
  );
}

function CriteriaList(props: { readonly rows: readonly CriteriaRow[] }): ReactElement {
  const { rows } = props;
  // Each criterion's number among the criteria alone.
  const numbers = rows.map((_, i) => rows.slice(0, i).filter((row) => row.kind === 'item').length);
  return (
    <ul data-testid="card-panel-criteria" className="list-disc space-y-1 pl-4 text-sm leading-snug text-foreground marker:text-muted-foreground">
      {rows.map((row, i) => {
        // Two criteria may read the same: their place tells them apart.
        const key = `${String(i)}-${row.raw}`;
        if (row.kind === 'blank') return null;
        if (row.kind === 'heading') return <li key={key} data-testid="card-panel-criteria-heading" className="-ml-4 list-none pt-1 text-xs font-medium text-muted-foreground">{headingText(row.raw)}</li>;
        const at = numbers[i] ?? 0;
        return (
          <li key={key} data-testid={`card-panel-criterion-${String(at)}`} className="whitespace-pre-line">{row.text}</li>
        );
      })}
    </ul>
  );
}

/** A row of the editor: a heading or blank line kept as written, or a criterion being edited (`raw`: as written, null for a new one). */
interface ItemRow { readonly id: number; readonly kind: 'item'; readonly raw: string | null; readonly prefix: string; readonly text: string }
type EditRow =
  | { readonly id: number; readonly kind: 'heading'; readonly raw: string }
  | { readonly id: number; readonly kind: 'blank'; readonly raw: string }
  | ItemRow;

/** What the editor holds: what the card asked when it opened, and the person's changes. */
interface EditorDraft {
  readonly opened: { readonly brief: string; readonly lines: readonly string[] };
  readonly brief: string;
  readonly rows: readonly EditRow[];
}

/**
 * The open editors' drafts by card, so a draft outlives the panel while the review page takes
 * its place and comes back with it; dropped once saved or cancelled.
 */
const drafts = new Map<string, EditorDraft>();
/** Forgets every draft (tests start from none). */
export function forgetCardDrafts(): void { drafts.clear(); }
const draftKey = (session: Session, card: SessionCard): string => `${session.id}\n${card.id}`;
/** Forgets the card's draft: the person closed its panel. */
export function forgetCardDraft(session: Session, card: SessionCard): void { drafts.delete(draftKey(session, card)); }
let nextRowId = 0;
const rowId = (): number => { nextRowId += 1; return nextRowId; };

function freshDraft(card: SessionCard): EditorDraft {
  const rows: EditRow[] = criteriaRows(card.acceptance_criteria).map((row) => ({ ...row, id: rowId() }));
  if (card.acceptance_criteria == null || card.acceptance_criteria.trim() === '') rows.length = 0;
  const lines = criteriaLines(card.acceptance_criteria);
  return { opened: { brief: card.brief, lines }, brief: card.brief, rows: lines.length > 0 ? rows : [...rows, newItem('')] };
}

function newItem(prefix: string): ItemRow {
  return { id: rowId(), kind: 'item', raw: null, prefix, text: '' };
}

/** The mark of a criterion added after one marked `prefix`: the same, or the next number. */
function markAfter(prefix: string): string {
  const numbered = NUMBERED.exec(prefix);
  if (numbered === null) return prefix;
  const [, lead = '', n = '0', tail = '. '] = numbered;
  return `${lead}${String(Number(n) + 1)}${tail}`;
}

function sameLines(a: readonly string[], b: readonly string[]): boolean {
  return a.length === b.length && a.every((line, i) => line === b[i]);
}

/** The criteria the editor's rows hold, as the list reads them. */
function itemTexts(rows: readonly EditRow[]): string[] {
  return rows.flatMap((row) => (row.kind === 'item' && row.text.trim().length > 0 ? [row.text.trim()] : []));
}

/** Whether the person changed anything in the editor since it opened. */
function edited(draft: EditorDraft): boolean {
  return draft.brief.trim() !== draft.opened.brief.trim() || !sameLines(itemTexts(draft.rows), draft.opened.lines);
}

/**
 * The editor for `card`: its kept draft, or a fresh one. A draft opened over text the card no
 * longer holds (its run or someone else changed it meanwhile) is rebased: what the person did
 * not change takes the card's text as it is now, and what they changed stays theirs.
 */
function draftFor(key: string, card: SessionCard): EditorDraft {
  const kept = drafts.get(key);
  const now = freshDraft(card);
  if (kept === undefined) return now;
  const briefMoved = card.brief !== kept.opened.brief;
  const linesMoved = !sameLines(now.opened.lines, kept.opened.lines);
  if (!briefMoved && !linesMoved) return kept;
  const briefEdited = kept.brief.trim() !== kept.opened.brief.trim();
  const linesEdited = !sameLines(itemTexts(kept.rows), kept.opened.lines);
  return { opened: now.opened, brief: briefEdited ? kept.brief : now.brief, rows: linesEdited ? kept.rows : now.rows };
}

/** The criteria text the editor's rows write: headings, blank lines and criteria left as they were, as written. */
function rowsText(rows: readonly EditRow[]): string {
  return rows.flatMap((row) => {
    if (row.kind !== 'item') return [row.raw];
    const text = row.text.trim();
    if (text.length === 0) return [];
    return [row.raw !== null && withoutMarks(row.raw) === text ? row.raw : `${row.prefix}${text}`];
  }).join('\n');
}

/**
 * Edits the description and the acceptance criteria against what they read when it opened, and
 * sends only what the person changed: a criterion changed is rewritten alone, with its mark,
 * and headings stay. Escape closes it, not the panel.
 */
function AboutEditor(props: {
  readonly session: Session;
  readonly card: SessionCard;
  readonly onDone: (savedNote: string | null) => void;
}): ReactElement {
  const { session, card, onDone } = props;
  const { t } = useI18n();
  const key = draftKey(session, card);
  const [draft, setDraft] = useState<EditorDraft>(() => draftFor(key, card));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const briefRef = useRef<HTMLTextAreaElement | null>(null);
  const inputs = useRef(new Map<number, HTMLInputElement>());
  useEffect(() => { briefRef.current?.focus(); }, []);
  // Kept only once it holds a change: an editor opened and left as it was keeps nothing.
  useEffect(() => { if (edited(draft)) drafts.set(key, draft); else drafts.delete(key); }, [key, draft]);
  const { opened, brief, rows } = draft;
  const done = card.column === 'Done';
  const note = askChangeNote(card);
  const items = rows.filter((row): row is ItemRow => row.kind === 'item');
  const finish = (savedNote: string | null): void => { drafts.delete(key); onDone(savedNote); };
  const focusLater = (id: number | undefined): void => {
    if (id !== undefined) requestAnimationFrame(() => { inputs.current.get(id)?.focus(); });
  };
  const setRows = (change: (prev: readonly EditRow[]) => readonly EditRow[]): void => { setDraft((d) => ({ ...d, rows: change(d.rows) })); };
  const setText = (id: number, text: string): void => {
    setRows((prev) => prev.map((row) => (row.id === id && row.kind === 'item' ? { ...row, text } : row)));
  };
  const addAfter = (id: number | null): void => {
    const at = id === null ? -1 : rows.findIndex((row) => row.id === id);
    const before = at >= 0 ? rows[at] : items.at(-1);
    const added = newItem(before?.kind === 'item' ? markAfter(before.prefix) : '');
    setRows((prev) => (at >= 0 ? [...prev.slice(0, at + 1), added, ...prev.slice(at + 1)] : [...prev, added]));
    focusLater(added.id);
  };
  const remove = (id: number): void => {
    const at = items.findIndex((row) => row.id === id);
    setRows((prev) => {
      const kept = prev.filter((row) => row.id !== id);
      return kept.some((row) => row.kind === 'item') ? kept : [...kept, newItem('')];
    });
    focusLater((items[at - 1] ?? items[at + 1])?.id);
  };
  const onLineKey = (id: number, text: string, event: KeyboardEvent<HTMLInputElement>): void => {
    if (event.key === 'Enter') { event.preventDefault(); addAfter(id); }
    else if (event.key === 'Backspace' && text.length === 0 && items.length > 1) { event.preventDefault(); remove(id); }
  };
  const save = async (): Promise<void> => {
    if (done) return;
    const criteria = itemTexts(rows);
    const req: UpdateSessionCardRequest = {
      ...(brief.trim() !== opened.brief.trim() ? { brief: brief.trim() } : {}),
      ...(!sameLines(criteria, opened.lines) ? { acceptance_criteria: rowsText(rows) } : {}),
    };
    if (Object.keys(req).length === 0) { finish(null); return; }
    setBusy(true);
    setError(null);
    // Kept by the daemon or not at all: a refusal, or no daemon, leaves the card as it was.
    const refused = await useSessionStore.getState().saveCard(session.id, card.id, req);
    setBusy(false);
    if (refused === null) finish(note);
    else setError(refused);
  };
  return (
    <form data-testid="card-panel-editor" className="space-y-3" onSubmit={(e) => { e.preventDefault(); void save(); }}
      onKeyDown={(e) => { if (e.key === 'Escape' && !busy) { e.preventDefault(); finish(null); } }}>
      <label className="flex flex-col gap-1 text-xs font-medium text-foreground">
        {t('cardPanel.description')}
        <textarea {...part('field')} ref={briefRef} data-testid="card-panel-edit-brief" rows={3} value={brief} disabled={busy || done}
          onChange={(e) => { const next = e.target.value; setDraft((d) => ({ ...d, brief: next })); }}
          placeholder={t('cardEdit.briefPlaceholder')} className={`${FIELD_CLASS} min-h-16 py-1.5 font-normal`} />
      </label>
      <fieldset className="space-y-1.5">
        <legend className="mb-1 text-xs font-medium text-foreground">{t('cardEdit.acceptance')}</legend>
        {rows.map((row) => {
          if (row.kind === 'blank') return null;
          if (row.kind === 'heading') return <p key={row.id} data-testid="card-panel-edit-heading" className="pt-1 text-xs font-medium text-muted-foreground">{headingText(row.raw)}</p>;
          const n = items.indexOf(row);
          return (
            <div key={row.id} className="flex items-center gap-1.5">
              <input {...part('field')} ref={(el) => { if (el === null) inputs.current.delete(row.id); else inputs.current.set(row.id, el); }}
                data-testid={`card-panel-edit-criterion-${String(n)}`} value={row.text} disabled={busy || done}
                aria-label={t('cardPanel.criterion', { n: n + 1 })} placeholder={t('cardPanel.criterionPlaceholder')}
                onChange={(e) => { setText(row.id, e.target.value); }} onKeyDown={(e) => { onLineKey(row.id, row.text, e); }} className={cn(FIELD_CLASS, 'min-w-0 flex-1')} />
              <Button variant="ghost" size="icon-sm" testId={`card-panel-remove-criterion-${String(n)}`} ariaLabel={t('cardPanel.removeCriterion', { n: n + 1 })} disabled={busy || done} onClick={() => { remove(row.id); }}>
                <Icon name="x" className="size-3.5" aria-hidden="true" />
              </Button>
            </div>
          );
        })}
        <Button variant="ghost" size="xs" testId="card-panel-add-criterion" disabled={busy || done} onClick={() => { addAfter(items.at(-1)?.id ?? null); }}>{t('cardPanel.addCriterion')}</Button>
      </fieldset>
      {done ? <p role="status" data-testid="card-panel-done-now" className="text-xs text-muted-foreground">{t('cardPanel.doneNow')}</p> : null}
      {!done && note !== null ? <p data-testid="card-panel-change-note" className="text-xs text-muted-foreground">{note}</p> : null}
      {error !== null ? <p role="alert" data-testid="card-panel-edit-error" className="text-xs text-status-error">{error}</p> : null}
      <div className="flex items-center gap-2">
        <Button type="submit" variant="primary" size="sm" testId="card-panel-save" disabled={busy || done}>{t('plans.save')}</Button>
        <Button variant="ghost" size="sm" testId="card-panel-cancel" disabled={busy} onClick={() => { finish(null); }}>{done ? t('ui.common.close') : t('ui.common.cancel')}</Button>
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
  // An editor left open while the review page took the panel's place opens again with its draft.
  const [editing, setEditing] = useState(() => drafts.has(draftKey(session, card)));
  // Once the editor closes the focus goes back to Edit.
  const [returnFocus, setReturnFocus] = useState(false);
  // A change saved out of the Backlog says once when it is worked to.
  const [savedNote, setSavedNote] = useState<string | null>(null);
  const edit = cardAskEdit(card);
  const rows = criteriaRows(card.acceptance_criteria);
  const count = rows.filter((row) => row.kind === 'item').length;
  const verdict = checksVerdict(card);
  const changed = asksChangedLine(card);
  return (
    <section data-testid="card-panel-about" aria-label={t('cardPanel.about')} className="mb-4 space-y-4 border-b border-border pb-4">
      {editing ? (
        <AboutEditor session={session} card={card} onDone={(note) => { setEditing(false); setReturnFocus(true); setSavedNote(note); }} />
      ) : (
        <div className="space-y-3">
          {card.brief.trim().length > 0 ? <p data-testid="card-panel-brief" className="whitespace-pre-line text-sm leading-relaxed text-foreground">{card.brief}</p> : null}
          <div className="space-y-2">
            <div className="flex items-center gap-2">
              <h3 className="text-xs font-medium text-foreground">{t('cardEdit.acceptance')}</h3>
              {count > 0 ? <span data-testid="card-panel-criteria-count" className="text-xs tabular-nums text-muted-foreground">{String(count)}</span> : null}
              {edit !== 'read_only' ? (
                <Button variant="ghost" size="xs" testId="card-panel-edit" className="ml-auto" autoFocus={returnFocus} onClick={() => { setSavedNote(null); setEditing(true); }}>
                  <Icon name="pencil" className="size-3" aria-hidden="true" />{t('board.edit')}
                </Button>
              ) : null}
            </div>
            {count > 0 ? <CriteriaList rows={rows} /> : <p data-testid="card-panel-no-criteria" className="text-xs text-muted-foreground">{t('cardPanel.noCriteria')}</p>}
            {verdict !== null ? (
              <p data-testid="card-panel-checks" className={cn('flex items-center gap-1.5 text-xs', verdict.passed ? 'text-status-success' : 'text-status-warning')}>
                <Icon name={verdict.passed ? 'check' : 'alert-triangle'} className="size-3.5 shrink-0" aria-hidden="true" />{verdict.text}
              </p>
            ) : null}
            {changed !== null ? <p data-testid="card-panel-asks-changed" className="text-xs text-status-warning">{changed}</p> : null}
            {savedNote !== null ? <p data-testid="card-panel-saved" className="text-xs text-muted-foreground">{t('cardPanel.saved', { note: savedNote })}</p> : null}
          </div>
        </div>
      )}
      <CardPlanFacts session={session} card={card} />
    </section>
  );
}
