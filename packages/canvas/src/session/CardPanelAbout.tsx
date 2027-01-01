import { useRef, useState } from 'react';
import type { KeyboardEvent, ReactElement } from 'react';
import type { Session, SessionCard, UpdateSessionCardRequest } from '@prometheon/contracts';
import { useProjectStore, useSessionStore } from '@prometheon/domain';
import { Button, FIELD_CLASS, Icon, cn, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { formatBoardColumnLabel } from './sessionFormatters';
import { CardEstimateCompare, cardNumbers, useSessionEstimateRead } from './EstimateRanges';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** A list mark a criterion line may start with: `-`, `*`, `•`, `[ ]`, `[x]`, `1.` or `1)`. */
const LIST_MARK = /^(?:[-*•]\s+|\[[ xX]\]\s*|\d+[.)]\s+)/u;

/** The acceptance criteria as a list: one per line that holds text, its list mark left out. */
export function criteriaLines(text: string | null | undefined): string[] {
  return (text ?? '').split('\n').map((line) => line.trim().replace(LIST_MARK, '').trim()).filter((line) => line.length > 0);
}

/**
 * What a person may change of what the card asks (its description and acceptance criteria):
 * anything before its work starts, the same while it is worked on (its next try reads it), and
 * nothing once it is Done. The daemon holds the same rule.
 */
export type CardAskEdit = 'free' | 'next_try' | 'read_only';

export function cardAskEdit(card: SessionCard): CardAskEdit {
  if (card.column === 'Done') return 'read_only';
  return card.column === 'Backlog' ? 'free' : 'next_try';
}

/** Whether the criteria are known to be met: the card was approved, or its last check passed. Null while nobody has said. */
export function criteriaMet(card: SessionCard): boolean | null {
  return card.column === 'Done' || card.qa_passed === true ? true : null;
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

function CriteriaList(props: { readonly lines: readonly string[]; readonly met: boolean | null }): ReactElement {
  const { lines, met } = props;
  return (
    <ul data-testid="card-panel-criteria" className="space-y-1.5">
      {lines.map((line, i) => (
        // Two criteria may read the same: their place tells them apart.
        <li key={`${String(i)}-${line}`} data-testid={`card-panel-criterion-${String(i)}`} data-met={met === true ? 'true' : undefined} className="flex items-start gap-2 text-sm leading-snug text-foreground">
          {met === true
            ? <Icon name="check" aria-label={tr('cardPanel.met')} className="mt-0.5 size-3.5 shrink-0 text-status-success" />
            : <Icon name="square" aria-label={tr('cardPanel.notChecked')} className="mt-0.5 size-3.5 shrink-0 text-muted-foreground" />}
          <span className="min-w-0 flex-1 whitespace-pre-line">{line}</span>
        </li>
      ))}
    </ul>
  );
}

/** Edits the description and the acceptance criteria; sends only what changed. */
function AboutEditor(props: { readonly session: Session; readonly card: SessionCard; readonly onDone: (saved: boolean) => void }): ReactElement {
  const { session, card, onDone } = props;
  const { t } = useI18n();
  const [brief, setBrief] = useState(card.brief);
  const [lines, setLines] = useState<readonly string[]>(() => {
    const found = criteriaLines(card.acceptance_criteria);
    return found.length > 0 ? found : [''];
  });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inputs = useRef<(HTMLInputElement | null)[]>([]);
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
    const criteria = lines.map((line) => line.trim()).filter((line) => line.length > 0).join('\n');
    const req: UpdateSessionCardRequest = {
      ...(brief.trim() !== card.brief.trim() ? { brief: brief.trim() } : {}),
      ...(criteria !== criteriaLines(card.acceptance_criteria).join('\n') ? { acceptance_criteria: criteria } : {}),
    };
    if (Object.keys(req).length === 0) { onDone(false); return; }
    setBusy(true);
    setError(null);
    const store = useSessionStore.getState();
    const saved = await store.updateCard(session.id, card.id, req);
    setBusy(false);
    if (saved !== null) { onDone(true); return; }
    // The refusal shows here, in the daemon's own words, and not again on the board.
    const now = useSessionStore.getState();
    setError(now.errorMessage ?? now.ownerRouteRefusal ?? t('cardPanel.notSaved'));
    now.clearError();
  };
  return (
    <form data-testid="card-panel-editor" className="space-y-3" onSubmit={(e) => { e.preventDefault(); void save(); }}>
      <label className="flex flex-col gap-1 text-xs font-medium text-foreground">
        {t('cardPanel.description')}
        <textarea {...part('field')} data-testid="card-panel-edit-brief" rows={3} value={brief} disabled={busy} onChange={(e) => { setBrief(e.target.value); }}
          placeholder={t('cardEdit.briefPlaceholder')} className={`${FIELD_CLASS} min-h-16 py-1.5 font-normal`} />
      </label>
      <fieldset className="space-y-1.5">
        <legend className="mb-1 text-xs font-medium text-foreground">{t('cardEdit.acceptance')}</legend>
        {lines.map((line, i) => (
          // A criterion being typed has no id but its place.
          <div key={i} className="flex items-center gap-1.5">
            <input {...part('field')} ref={(el) => { inputs.current[i] = el; }} data-testid={`card-panel-edit-criterion-${String(i)}`} value={line} disabled={busy}
              aria-label={t('cardPanel.criterion', { n: i + 1 })} placeholder={t('cardPanel.criterionPlaceholder')}
              onChange={(e) => { setLine(i, e.target.value); }} onKeyDown={(e) => { onLineKey(i, e); }} className={cn(FIELD_CLASS, 'min-w-0 flex-1')} />
            <Button variant="ghost" size="icon-sm" testId={`card-panel-remove-criterion-${String(i)}`} ariaLabel={t('cardPanel.removeCriterion', { n: i + 1 })} disabled={busy} onClick={() => { removeLine(i); }}>
              <Icon name="x" className="size-3.5" aria-hidden="true" />
            </Button>
          </div>
        ))}
        <Button variant="ghost" size="xs" testId="card-panel-add-criterion" disabled={busy} onClick={() => { addLine(lines.length - 1); }}>{t('cardPanel.addCriterion')}</Button>
      </fieldset>
      {cardAskEdit(card) === 'next_try' ? <p data-testid="card-panel-next-try" className="text-xs text-status-warning">{t('cardPanel.nextTry')}</p> : null}
      {error !== null ? <p role="alert" data-testid="card-panel-edit-error" className="text-xs text-status-error">{error}</p> : null}
      <div className="flex items-center gap-2">
        <Button type="submit" variant="primary" size="sm" testId="card-panel-save" disabled={busy}>{t('plans.save')}</Button>
        <Button variant="ghost" size="sm" testId="card-panel-cancel" disabled={busy} onClick={() => { onDone(false); }}>{t('ui.common.cancel')}</Button>
      </div>
    </form>
  );
}

/** What the card waits for and what waits for it, its folder, its estimate and whether it is put off. */
function CardPlanFacts(props: { readonly session: Session; readonly card: SessionCard }): ReactElement | null {
  const { session, card } = props;
  const { t } = useI18n();
  const plan = useSessionStore((state) => state.plans[session.id]) ?? null;
  const projects = useProjectStore((state) => state.projects);
  const { actuals } = useSessionEstimateRead(session);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const codes = new Set(session.cards.map((c) => c.code));
  const waitsFor = card.depends_on_codes;
  const neededBy = session.cards.filter((c) => c.id !== card.id && c.depends_on_codes.includes(card.code)).map((c) => c.code);
  const missing = waitsFor.filter((code) => !codes.has(code));
  const folder = card.folder_id ? (projects.find((p) => p.id === session.project_id)?.linked_folders ?? []).find((f) => f.id === card.folder_id)?.label ?? card.folder_id : null;
  const later = laterReason(card, plan === null ? null : new Set(plan.later_codes));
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
    act(async () => {
      const saved = await useSessionStore.getState().updateCard(session.id, card.id, { later: value });
      if (saved !== null) return null;
      const now = useSessionStore.getState();
      const why = now.errorMessage ?? t('cardPanel.notSaved');
      now.clearError();
      return why;
    });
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
 * its acceptance criteria, first and easy to read, editable while the card is not Done), then
 * where it stands in the plan.
 */
export function CardPanelAbout(props: { readonly session: Session; readonly card: SessionCard }): ReactElement {
  const { session, card } = props;
  const { t } = useI18n();
  const [editing, setEditing] = useState(false);
  // A change saved while the card was worked on says once when it applies.
  const [savedForNextTry, setSavedForNextTry] = useState(false);
  const edit = cardAskEdit(card);
  const criteria = criteriaLines(card.acceptance_criteria);
  const met = criteriaMet(card);
  const metCount = met === true ? criteria.length : null;
  return (
    <section data-testid="card-panel-about" aria-label={t('cardPanel.about')} className="mb-4 space-y-4 border-b border-border pb-4">
      {editing && edit !== 'read_only' ? (
        <AboutEditor session={session} card={card} onDone={(saved) => { setEditing(false); setSavedForNextTry(saved && edit === 'next_try'); }} />
      ) : (
        <div className="space-y-3">
          {card.brief.trim().length > 0 ? <p data-testid="card-panel-brief" className="whitespace-pre-line text-sm leading-relaxed text-foreground">{card.brief}</p> : null}
          <div className="space-y-2">
            <div className="flex items-center gap-2">
              <h3 className="text-xs font-medium text-foreground">{t('cardEdit.acceptance')}</h3>
              {criteria.length > 0 ? (
                <span data-testid="card-panel-criteria-count" className="text-xs tabular-nums text-muted-foreground">
                  {metCount !== null ? t('cardPanel.metCount', { met: metCount, total: criteria.length }) : String(criteria.length)}
                </span>
              ) : null}
              {edit !== 'read_only' ? (
                <Button variant="ghost" size="xs" testId="card-panel-edit" className="ml-auto" onClick={() => { setSavedForNextTry(false); setEditing(true); }}>
                  <Icon name="pencil" className="size-3" aria-hidden="true" />{t('board.edit')}
                </Button>
              ) : null}
            </div>
            {criteria.length > 0 ? <CriteriaList lines={criteria} met={met} /> : <p data-testid="card-panel-no-criteria" className="text-xs text-muted-foreground">{t('cardPanel.noCriteria')}</p>}
            {savedForNextTry ? <p data-testid="card-panel-saved-next-try" className="text-xs text-muted-foreground">{t('cardPanel.savedNextTry')}</p> : null}
          </div>
        </div>
      )}
      <CardPlanFacts session={session} card={card} />
    </section>
  );
}
