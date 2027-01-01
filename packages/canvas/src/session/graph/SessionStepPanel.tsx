import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import { FLOW_INPUT_SOURCE } from '@prometheon/contracts';
import type { FlowTurnDef, OutputKind, Session, SessionTurn, StepInputDef, UpdateSessionStepRequest } from '@prometheon/contracts';
import { CONVERSATION_TURNS_MAX, CONVERSATION_TURNS_MIN, cleanOutputName, useSessionStore } from '@prometheon/domain';
import { Button, FieldErrorText, Icon, Input, NativeSelect, ToggleGroup, ToggleGroupItem, part, toast, useI18n } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { StepRelationsSection } from '../../steps/StepRelationsSection';
import type { StepRelationEditor } from '../../steps/StepRelationsSection';
import { canConverse, inputTakeOf, sessionStepLock, stepRelations, withInputTake, worldFromConfig } from '../../steps/stepRelations';
import type { InputTake, SessionStepLock, StepRelations } from '../../steps/stepRelations';

const OUTPUT_KINDS: readonly OutputKind[] = ['Text', 'Cards', 'Code', 'Verdict', 'Asset', 'Data', 'Any'];
const TAKE_KEYS: Readonly<Record<InputTake, MessageKey>> = {
  whole: 'stepInspector.everything',
  selected_fields: 'stepInspector.someFields',
  none: 'stepInspector.nothing',
};

/** A step's unsaved changes in the panel. */
export interface StepDraft {
  readonly outputName: string;
  readonly outputKind: OutputKind | null;
  readonly optional: boolean;
  /** 0: none, each agent works once. */
  readonly turns: number;
  /**
   * The takes rows the person changed, by source. Laid over the step as it is now, so a handoff
   * changed meanwhile (its narrowing gone with it) does not come back with the draft.
   */
  readonly takes: Readonly<Record<string, { readonly take: InputTake; readonly fields: readonly string[] }>>;
  /** The fields being typed for a source, read into `takes` on blur or Enter. */
  readonly fieldText: Readonly<Record<string, string>>;
}

const draftOf = (step: FlowTurnDef): StepDraft => ({
  outputName: step.output_name ?? '',
  outputKind: step.output_kind ?? null,
  optional: step.optional === true,
  turns: step.conversation_turns ?? 0,
  takes: {},
  fieldText: {},
});

/** What the step takes with the draft's rows laid over it, for the sources that still reach it. */
function draftInputs(step: FlowTurnDef, draft: StepDraft, sources: ReadonlySet<string>): StepInputDef[] {
  let inputs: StepInputDef[] = [...(step.inputs ?? [])];
  for (const [source, row] of Object.entries(draft.takes)) {
    if (sources.has(source)) inputs = withInputTake(inputs, source, row.take, row.fields);
  }
  return inputs;
}

const sameInputs = (a: readonly StepInputDef[], b: readonly StepInputDef[]): boolean => JSON.stringify(a) === JSON.stringify(b);

/**
 * What the draft changes of the step, for `PATCH /api/sessions/{id}/steps/{step_id}`; null when
 * nothing. What the step takes is sent only when one of its rows changed it.
 */
export function stepChangeOf(step: FlowTurnDef, draft: StepDraft, sources: ReadonlySet<string>): UpdateSessionStepRequest | null {
  const was = draftOf(step);
  const req: UpdateSessionStepRequest = {};
  // The name as the daemon and the flow editor keep it.
  const name = cleanOutputName(draft.outputName);
  if (name !== was.outputName) req.output_name = name;
  if (draft.outputKind !== null && draft.outputKind !== was.outputKind) req.output_kind = draft.outputKind;
  if (draft.optional !== was.optional) req.output_optional = draft.optional;
  if (draft.turns !== was.turns) req.conversation_turns = draft.turns;
  const inputs = draftInputs(step, draft, sources);
  if (!sameInputs(inputs, step.inputs ?? [])) req.inputs = inputs;
  return Object.keys(req).length === 0 ? null : req;
}

/** A value that reaches the step, for its Takes list: its name and type, and where it comes from. */
interface TakeRow {
  readonly source: string;
  readonly name: string;
  readonly from: string;
}

function takeRowsOf(relations: StepRelations, whatYouAsked: string, fromStep: (step: string) => string, fromStart: string): TakeRow[] {
  const rows: TakeRow[] = [];
  for (const row of relations.incoming) {
    const source = row.from.isStart ? FLOW_INPUT_SOURCE : row.from.id;
    if (rows.some((r) => r.source === source)) continue;
    if (row.otherStep !== null) {
      const name = row.otherStep.outputName ?? row.from.label;
      rows.push({ source, name: row.otherStep.outputKind === null ? name : `${name} · ${row.otherStep.outputKind}`, from: fromStep(row.otherStep.title) });
    } else {
      rows.push({ source, name: row.from.isStart ? whatYouAsked : row.from.label, from: fromStart });
    }
  }
  return rows;
}

export interface SessionStepPanelProps {
  readonly session: Session;
  readonly turn: SessionTurn;
  /** The step's unsaved changes, kept by the Graph while the person looks at an agent. */
  readonly draft: StepDraft | null;
  readonly onDraft: (draft: StepDraft | null) => void;
}

/** Why the step does not change, in words. */
function lockKey(lock: SessionStepLock): MessageKey {
  return `stepPanel.locked.${lock}`;
}

/**
 * The step of a session's Graph: what it takes (named and typed, and from where), its output, its
 * relationships and its talking turns. A step that has not started changes here (the daemon checks
 * the change and the session runs the step that way); one that started says why it does not.
 */
export function SessionStepPanel(props: SessionStepPanelProps): ReactElement {
  const { session, turn, draft: kept, onDraft: setDraft } = props;
  const { t } = useI18n();
  const updateStep = useSessionStore((state) => state.updateStep);
  const flow = session.launch_snapshot?.flow;
  const step = flow?.turns.find((s) => s.id === turn.step_id);
  const world = useMemo(() => (flow === undefined ? null : worldFromConfig(flow)), [flow]);
  const relations = world === null || step === undefined ? null : stepRelations(world, step.id);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [saving, setSaving] = useState<boolean>(false);
  // Changes not saved before the step started are dropped once the lock shows, and said while
  // the panel stays open: the draft the lock met is kept here, the Graph's is cleared.
  const locked = step !== undefined && sessionStepLock(session, turn) !== null;
  const [lostDraft, setLostDraft] = useState<StepDraft | null>(null);
  if (locked && kept !== null && lostDraft !== kept) setLostDraft(kept);
  useEffect(() => {
    if (locked && kept !== null) setDraft(null);
  }, [locked, kept, setDraft]);
  const saysLost = step !== undefined && lostDraft !== null && stepChangeOf(step, lostDraft, new Set(Object.keys(lostDraft.takes))) !== null;

  if (flow === undefined || step === undefined || world === null || relations === null) {
    return (
      <p {...part('well')} data-testid="graph-step-panel" className="rounded-md bg-muted/50 p-3 text-2xs text-muted-foreground">
        {t('stepPanel.noFlowStep')}
      </p>
    );
  }
  const lock = sessionStepLock(session, turn);
  const editable = lock === null;
  const lockText = lock === null ? undefined : t(lockKey(lock), { round: Math.max(1, session.current_round - 1) });
  // Once the step starts, what it runs with is what it shows.
  const draft = editable ? kept : null;
  const converses = canConverse(relations);
  const started = new Set<string>();
  for (const other of session.turns) {
    if (other.step_id != null && sessionStepLock(session, other) !== null) started.add(other.step_id);
  }
  const shown = draft ?? draftOf(step);
  const takes = takeRowsOf(relations, t('stepInspector.whatYouAsked'), (title) => t('stepPanel.fromStep', { step: title }), t('stepPanel.fromStart'));
  const sources = new Set(takes.map((row) => row.source));
  const shownInputs = draftInputs(step, shown, sources);
  const change = draft === null ? null : stepChangeOf(step, draft, sources);
  const edit = (patch: Partial<StepDraft>): void => { setDraft({ ...shown, ...patch }); setRefusal(null); };
  const setTake = (source: string, take: InputTake, fields: readonly string[], fieldText: Readonly<Record<string, string>> = shown.fieldText): void => {
    edit({ takes: { ...shown.takes, [source]: { take, fields } }, fieldText });
  };
  const commitFields = (source: string, text: string): void => {
    const { [source]: _typed, ...rest } = shown.fieldText;
    setTake(source, 'selected_fields', text.split(',').map((f) => f.trim()).filter((f) => f.length > 0), rest);
  };
  const send = async (req: UpdateSessionStepRequest): Promise<string | null> => updateStep(session.id, step.id, req);
  const editor: StepRelationEditor | null = !editable ? null : {
    addLink: (from, to) => send({ add_links: [{ from_node: from, to_node: to }] }),
    removeLink: (row) => send({ remove_link_ids: [row.id] }),
    setWhole: (row, whole) => send({ set_handoffs: [{ link_id: row.id, handoff_mode: whole ? 'pass_through' : 'brief' }] }),
    addTalk: (a, b) => send({ add_talk_lines: [{ from_node: a, to_node: b }] }),
    removeTalk: (row) => send({ remove_talk_line_ids: [row.id] }),
    canRemoveTalk: (row) => !row.named,
  };
  const save = (): void => {
    if (change === null) return;
    setSaving(true);
    void send(change).then((why) => {
      setSaving(false);
      setRefusal(why);
      if (why === null) {
        setDraft(null);
        toast.success(t('stepPanel.saved'));
      }
    });
  };
  const outputText = shown.outputName.length > 0
    ? `${shown.outputName} · ${shown.outputKind ?? 'Any'}`
    : shown.outputKind ?? t('stepPanel.noOutput');

  return (
    <div {...part('well')} data-testid="graph-step-panel" data-editable={editable ? 'true' : 'false'} className="grid gap-4 rounded-md bg-muted/50 p-3 md:grid-cols-2">
      {lockText !== undefined ? (
        <p data-testid="graph-step-panel-locked" className="flex items-center gap-1.5 text-2xs text-muted-foreground md:col-span-2">
          <Icon name="lock" className="size-3 shrink-0" aria-hidden="true" />
          {lockText}
          {saysLost ? <span data-testid="graph-step-panel-draft-lost">{` ${t('stepPanel.draftLost')}`}</span> : null}
        </p>
      ) : null}

      <div className="min-w-0 space-y-3">
        <section className="space-y-1.5" data-testid="graph-step-panel-takes">
          <h4 className="text-xs font-medium text-muted-foreground">{t('stepInspector.takes')}</h4>
          {takes.length === 0 ? <p className="text-2xs text-muted-foreground">{t('stepPanel.takesNothing')}</p> : (
            <ul className="space-y-1.5">
              {takes.map((row) => {
                const take = inputTakeOf(shownInputs, row.source);
                return (
                  <li key={row.source} data-testid={`graph-step-panel-take-${row.source}`} className="space-y-1">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <span className="min-w-0 text-xs">
                        <span className="font-mono text-foreground">{row.name}</span>
                        <span className="text-muted-foreground">{` ${row.from}`}</span>
                      </span>
                      {editable ? (
                        <NativeSelect
                          id={`graph-step-panel-take-${row.source}-mode`}
                          label={t('stepInspector.takesOf', { label: row.name })}
                          labelHidden
                          value={take.take}
                          testId={`graph-step-panel-take-${row.source}-mode`}
                          onChange={(next): void => {
                            const mode: InputTake = next === 'none' ? 'none' : next === 'selected_fields' ? 'selected_fields' : 'whole';
                            setTake(row.source, mode, take.fields.length > 0 ? take.fields : ['summary']);
                          }}
                          options={(['whole', 'selected_fields', 'none'] as const).map((mode) => ({ value: mode, label: t(TAKE_KEYS[mode]) }))}
                          className="w-36"
                        />
                      ) : (
                        <span className="text-2xs text-muted-foreground">{t(TAKE_KEYS[take.take])}</span>
                      )}
                    </div>
                    {take.take === 'selected_fields' ? (
                      editable ? (
                        <Input
                          ariaLabel={t('stepInspector.fieldsOf', { label: row.name })}
                          placeholder={t('stepInspector.fieldsPlaceholder')}
                          value={shown.fieldText[row.source] ?? take.fields.join(', ')}
                          testId={`graph-step-panel-take-${row.source}-fields`}
                          onChange={(event): void => { edit({ fieldText: { ...shown.fieldText, [row.source]: event.currentTarget.value } }); }}
                          onBlur={(event): void => { commitFields(row.source, event.currentTarget.value); }}
                          onKeyDown={(event): void => {
                            if (event.key === 'Enter') { event.preventDefault(); commitFields(row.source, event.currentTarget.value); }
                          }}
                        />
                      ) : <p className="font-mono text-2xs text-muted-foreground">{take.fields.join(', ')}</p>
                    ) : null}
                  </li>
                );
              })}
            </ul>
          )}
        </section>

        <section className="space-y-1.5" data-testid="graph-step-panel-output">
          <h4 className="text-xs font-medium text-muted-foreground">{t('stepInspector.stepOutput')}</h4>
          {editable ? (
            <div className="flex flex-wrap items-end gap-2">
              <Input
                ariaLabel={t('stepPanel.outputName')}
                value={shown.outputName}
                testId="graph-step-panel-output-name"
                onChange={(event): void => { edit({ outputName: event.currentTarget.value }); }}
                className="w-40 font-mono"
              />
              <NativeSelect
                id="graph-step-panel-output-kind"
                label={t('stepPanel.outputKind')}
                labelHidden
                value={shown.outputKind ?? ''}
                placeholder={t('stepPanel.noOutput')}
                testId="graph-step-panel-output-kind"
                onChange={(next): void => {
                  const kind = OUTPUT_KINDS.find((k) => k === next);
                  if (kind !== undefined) edit({ outputKind: kind });
                }}
                options={OUTPUT_KINDS.map((kind) => ({ value: kind, label: kind }))}
                className="w-28"
              />
              <ToggleGroup
                size="xs"
                value={shown.optional ? 'optional' : 'required'}
                ariaLabel={t('stepPanel.outputRequirement')}
                testId="graph-step-panel-output-requirement"
                onValueChange={(next): void => { edit({ optional: next === 'optional' }); }}
              >
                <ToggleGroupItem value="required">{t('stepPanel.required')}</ToggleGroupItem>
                <ToggleGroupItem value="optional">{t('stepPanel.optional')}</ToggleGroupItem>
              </ToggleGroup>
            </div>
          ) : (
            <p data-testid="graph-step-panel-output-text" className="text-xs">
              <span className="font-mono text-foreground">{outputText}</span>
              <span className="text-muted-foreground">{` · ${t(shown.optional || shown.outputKind === null ? 'stepPanel.optional' : 'stepPanel.required')}`}</span>
            </p>
          )}
        </section>
      </div>

      <div className="min-w-0 space-y-3">
        <StepRelationsSection
          world={world}
          relations={relations}
          editor={editor}
          startedStepIds={started}
          entryLabel={t('stepInspector.whatYouAsked')}
          readOnlyReason={lockText}
          testId="graph-step-relations"
        />

        <section className="space-y-1.5" data-testid="graph-step-panel-turns">
          <h4 className="text-xs font-medium text-muted-foreground">{t('stepPanel.talkingTurns')}</h4>
          {editable ? (
            <div className="flex flex-wrap items-center gap-2">
              <ToggleGroup
                size="xs"
                value={shown.turns === 0 ? 'none' : 'some'}
                ariaLabel={t('stepPanel.talkingTurns')}
                testId="graph-step-panel-turns-mode"
                onValueChange={(next): void => {
                  if (next === 'none') edit({ turns: 0 });
                  else if (converses) edit({ turns: Math.max(CONVERSATION_TURNS_MIN, shown.turns || 4) });
                }}
              >
                <ToggleGroupItem value="none">{t('stepPanel.talkingTurns.none')}</ToggleGroupItem>
                <ToggleGroupItem value="some" disabled={!converses && shown.turns === 0}>{t('stepPanel.talkingTurns.some')}</ToggleGroupItem>
              </ToggleGroup>
              {shown.turns > 0 ? (
                <input
                  {...part('field', { size: 'sm' })}
                  type="number"
                  min={CONVERSATION_TURNS_MIN}
                  max={CONVERSATION_TURNS_MAX}
                  aria-label={t('stepPanel.talkingTurns.count')}
                  data-testid="graph-step-panel-turns-count"
                  value={String(shown.turns)}
                  onChange={(event): void => {
                    const n = Math.floor(Number(event.currentTarget.value));
                    if (Number.isFinite(n)) edit({ turns: Math.min(CONVERSATION_TURNS_MAX, Math.max(CONVERSATION_TURNS_MIN, n)) });
                  }}
                  className="h-7 w-14 rounded-md border border-input bg-field px-2 text-right text-xs tabular-nums text-foreground focus:border-ring focus:ring-2 focus:ring-ring/25 focus:outline-none"
                />
              ) : null}
            </div>
          ) : (
            <p className="text-xs tabular-nums text-foreground">{shown.turns === 0 ? t('stepPanel.talkingTurns.none') : String(shown.turns)}</p>
          )}
          <p data-testid="graph-step-panel-turns-meaning" className="text-2xs text-muted-foreground">
            {shown.turns === 0 ? t('stepPanel.talkingTurns.meaningNone') : t('stepPanel.talkingTurns.meaningSome', { n: shown.turns })}
          </p>
          {editable && !converses ? (
            // The engine holds no conversation here, so talking turns would do nothing.
            <p data-testid="graph-step-panel-turns-why" className="text-2xs text-muted-foreground">{t('stepPanel.talkingTurns.cannot')}</p>
          ) : null}
        </section>
      </div>

      {editable && (change !== null || refusal !== null) ? (
        <div className="flex flex-wrap items-center justify-end gap-2 md:col-span-2">
          {refusal !== null ? <FieldErrorText id="graph-step-panel-refusal" message={refusal} className="mr-auto" /> : null}
          {change !== null ? (
            <>
              <Button variant="ghost" size="sm" testId="graph-step-panel-discard" onClick={(): void => { setDraft(null); setRefusal(null); }}>{t('stepPanel.discard')}</Button>
              <Button variant="primary" size="sm" testId="graph-step-panel-save" disabled={saving} onClick={save}>{t('stepPanel.save')}</Button>
            </>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
