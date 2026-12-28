import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import { getFlowNodeAgentId } from '@prometheon/contracts';
import type {
  AgentId, DashboardPinSource, DashboardValueKind, FlowDefaultPinDef, FlowNode, FlowTurnDef, QuestionAskingPolicy,
} from '@prometheon/contracts';
import { findSecretPatternMatches, isFlowNodeDisabled } from '@prometheon/domain';
import type { FlowSessionDefaultsPatch } from '@prometheon/domain';
import {
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Field,
  FieldLabel,
  Icon,
  Input,
  Select,
  SelectItem,
  getLocale,
  part,
  translate,
  useI18n,
} from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';

/** The words of who may ask the person, here and in the step inspector. */
const ASKING_TEXT: { readonly mayAsk: MessageKey; readonly atOnce: MessageKey; readonly sameAsFlow: MessageKey } = {
  mayAsk: 'flowPins.mayAsk', atOnce: 'flowPins.atOnce', sameAsFlow: 'flowPins.sameAsFlow',
};
const POLICY_WORDS: Readonly<Record<QuestionAskingPolicy, MessageKey>> = { never: 'flowPins.never', when_unclear: 'flowPins.whenUnclear', always: 'flowPins.always' };
const say = (key: MessageKey, params?: Record<string, string>): string => translate(getLocale(), key, params);
const POLICIES: readonly QuestionAskingPolicy[] = ['never', 'when_unclear', 'always'];
/** The contract's `QUESTIONS_PER_ASKING_DEFAULT` and `QUESTIONS_PER_ASKING_MAX`. */
const QUESTIONS_AT_ONCE_DEFAULT = 5;
const QUESTIONS_AT_ONCE_CHOICES: readonly string[] = ['1', '2', '3', '4', '5', '6', '7', '8'];

const isQuestionPolicy = (value: string): value is QuestionAskingPolicy => Object.hasOwn(POLICY_WORDS, value);
const letsAgentsAsk = (value: string | null | undefined): boolean => value === 'when_unclear' || value === 'always';

export interface QuestionPolicyFieldProps {
  readonly id: string;
  /** A policy; `''` for "Same as the flow" when `sameAsFlow`; a name this screen does not know is shown as it is. */
  readonly value: string;
  readonly sameAsFlow?: boolean | undefined;
  readonly selectClassName: string;
  readonly onChange: (value: QuestionAskingPolicy | '') => void;
}

/** "Agents may ask you": the flow's choice in its Session defaults, a step's own in the step inspector. */
export function QuestionPolicyField(props: QuestionPolicyFieldProps): ReactElement {
  const { id, value, sameAsFlow = false, selectClassName, onChange } = props;
  const isUnknown = value !== '' && !isQuestionPolicy(value);
  const { t } = useI18n();
  return (
    <Field orientation="horizontal">
      <FieldLabel htmlFor={id}>{t(ASKING_TEXT.mayAsk)}</FieldLabel>
      <Select id={id} testId={id} className={selectClassName} value={value} onValueChange={(next): void => { if (next === '' || isQuestionPolicy(next)) onChange(next); }}>
        {sameAsFlow ? <SelectItem value="">{t(ASKING_TEXT.sameAsFlow)}</SelectItem> : null}
        {isUnknown ? <SelectItem value={value}>{value}</SelectItem> : null}
        {POLICIES.map((p) => <SelectItem key={p} value={p}>{t(POLICY_WORDS[p])}</SelectItem>)}
      </Select>
    </Field>
  );
}

/** The flow-level settings of the sessions a flow starts: who answers their chat, who may ask, and the pins of every round. */
export interface FlowDefaultPinsDialogProps {
  readonly isOpen: boolean;
  readonly defaultPins: readonly FlowDefaultPinDef[];
  /** The flow's `default_responder_agent_id`; none: the app's orchestrator answers. */
  readonly defaultResponderAgentId?: AgentId | null | undefined;
  /** The flow's `question_policy`; none: its agents never ask (shown as "Never", and no key is written unless changed). */
  readonly questionPolicy?: QuestionAskingPolicy | null | undefined;
  /** The flow's `max_questions_per_asking`; none: 5. */
  readonly maxQuestionsPerAsking?: number | null | undefined;
  readonly steps: readonly FlowTurnDef[];
  readonly nodes: readonly FlowNode[];
  /** Only what the user changed; an empty patch when nothing was. */
  readonly onSave: (patch: FlowSessionDefaultsPatch) => void;
  readonly onClose: () => void;
}

interface ResponderOption { readonly agentId: AgentId; readonly label: string }

/** The agents of this flow that may answer its sessions' chat: enabled agent nodes that are no gate, one per agent. */
function chatResponderOptions(nodes: readonly FlowNode[]): readonly ResponderOption[] {
  const byAgent = new Map<AgentId, string>();
  for (const node of nodes) {
    const agentId = getFlowNodeAgentId(node);
    if (agentId === null || byAgent.has(agentId) || isFlowNodeDisabled(node) || (node.ui_meta?.gate_role ?? null) !== null) continue;
    byAgent.set(agentId, node.label);
  }
  return [...byAgent].map(([agentId, label]) => ({ agentId, label }));
}

interface PinDraft {
  readonly key: string;
  readonly name: string;
  readonly label: string;
  readonly sourceKind: DashboardPinSource['kind'];
  readonly kpiName: string;
  readonly stepId: string;
  readonly nodeId: string;
  readonly fieldPath: string;
  readonly valueKind: DashboardValueKind | '';
  readonly unit: string;
}

const VALUE_KINDS: readonly { readonly value: DashboardValueKind | ''; readonly label: MessageKey }[] = [
  { value: '', label: 'flowPins.kind.auto' },
  { value: 'number', label: 'flowPins.kind.number' },
  { value: 'list', label: 'stepInspector.field.list' },
  { value: 'text', label: 'stepInspector.field.text' },
  { value: 'boolean', label: 'flowPins.kind.boolean' },
  { value: 'json', label: 'flowPins.kind.json' },
];

const isProducingNode = (n: FlowNode): boolean =>
  'Agent' in n.kind || 'Harness' in n.kind || 'LoopController' in n.kind || 'Router' in n.kind || 'Code' in n.kind;

function toDraft(pin: FlowDefaultPinDef, idx: number, stepId: string, nodeId: string): PinDraft {
  return {
    key: `pin-${String(idx)}-${pin.name}`, name: pin.name, label: pin.label ?? '', sourceKind: pin.source.kind,
    kpiName: pin.source.kind === 'kpi' ? pin.source.kpi_name : '',
    stepId: pin.source.kind === 'step_output' ? pin.source.step_id : stepId,
    nodeId: pin.source.kind === 'node_output' ? pin.source.node_id : nodeId,
    fieldPath: pin.source.kind === 'kpi' ? '' : pin.source.field_path,
    valueKind: pin.value_kind ?? '', unit: pin.unit ?? '',
  };
}

const MAX_PIN_NAME_BYTES = 128;
const MAX_PIN_LABEL_BYTES = 128;
const MAX_PIN_KPI_NAME_BYTES = 128;
const MAX_PIN_UNIT_BYTES = 64;
const UTF8_ENCODER = new TextEncoder();
const utf8ByteLength = (text: string): number => UTF8_ENCODER.encode(text).length;

function validateAndConvert(
  drafts: readonly PinDraft[], stepIds: ReadonlySet<string>, nodeIds: ReadonlySet<string>,
): { readonly pins: FlowDefaultPinDef[]; readonly error: string | null } {
  const seen = new Set<string>();
  const pins: FlowDefaultPinDef[] = [];
  for (let i = 0; i < drafts.length; i += 1) {
    const d = drafts[i];
    if (d === undefined) continue;
    const name = d.name.trim();
    if (name.length === 0) return { pins: [], error: say('flowPins.err.needsName', { n: String(i + 1) }) };
    if (findSecretPatternMatches(name).length > 0) return { pins: [], error: say('flowPins.err.nameSecret', { n: String(i + 1) }) };
    if (utf8ByteLength(name) > MAX_PIN_NAME_BYTES) return { pins: [], error: say('flowPins.err.nameLong', { n: String(i + 1), max: String(MAX_PIN_NAME_BYTES) }) };
    if (seen.has(name)) return { pins: [], error: say('flowPins.err.duplicate', { name }) };
    seen.add(name);
    const label = d.label.trim();
    if (label.length > 0 && findSecretPatternMatches(label).length > 0) return { pins: [], error: say('flowPins.err.labelSecret', { name }) };
    if (utf8ByteLength(label) > MAX_PIN_LABEL_BYTES) return { pins: [], error: say('flowPins.err.labelLong', { name, max: String(MAX_PIN_LABEL_BYTES) }) };
    const unit = d.unit.trim();
    if (unit.length > 0 && findSecretPatternMatches(unit).length > 0) return { pins: [], error: say('flowPins.err.unitSecret', { name }) };
    if (utf8ByteLength(unit) > MAX_PIN_UNIT_BYTES) return { pins: [], error: say('flowPins.err.unitLong', { name, max: String(MAX_PIN_UNIT_BYTES) }) };
    let source: DashboardPinSource;
    if (d.sourceKind === 'kpi') {
      const kpiName = d.kpiName.trim();
      if (kpiName.length === 0) return { pins: [], error: say('flowPins.err.needsKpi', { name }) };
      if (findSecretPatternMatches(kpiName).length > 0) return { pins: [], error: say('flowPins.err.kpiSecret', { name }) };
      if (utf8ByteLength(kpiName) > MAX_PIN_KPI_NAME_BYTES) return { pins: [], error: say('flowPins.err.kpiLong', { name, max: String(MAX_PIN_KPI_NAME_BYTES) }) };
      source = { kind: 'kpi', kpi_name: kpiName };
    } else if (d.sourceKind === 'step_output') {
      if (!stepIds.has(d.stepId)) return { pins: [], error: say('flowPins.err.needsStep', { name }) };
      const fieldPath = d.fieldPath.trim();
      if (fieldPath.length === 0) return { pins: [], error: say('flowPins.err.needsPath', { name }) };
      if (findSecretPatternMatches(fieldPath).length > 0) return { pins: [], error: say('flowPins.err.pathSecret', { name }) };
      source = { kind: 'step_output', step_id: d.stepId, field_path: fieldPath };
    } else {
      if (!nodeIds.has(d.nodeId)) return { pins: [], error: say('flowPins.err.needsNode', { name }) };
      const fieldPath = d.fieldPath.trim();
      if (fieldPath.length === 0) return { pins: [], error: say('flowPins.err.needsPath', { name }) };
      if (findSecretPatternMatches(fieldPath).length > 0) return { pins: [], error: say('flowPins.err.pathSecret', { name }) };
      source = { kind: 'node_output', node_id: d.nodeId, field_path: fieldPath };
    }
    pins.push({
      name, ...(label.length > 0 ? { label } : {}), source,
      ...(d.valueKind !== '' ? { value_kind: d.valueKind } : {}),
      ...(unit.length > 0 ? { unit } : {}),
    });
  }
  return { pins, error: null };
}

function FlowDefaultPinsBody(props: Omit<FlowDefaultPinsDialogProps, 'isOpen'>): ReactElement {
  const { defaultPins, defaultResponderAgentId, questionPolicy, maxQuestionsPerAsking, steps, nodes, onSave, onClose } = props;
  const { t } = useI18n();
  const producingNodes = useMemo(() => nodes.filter(isProducingNode), [nodes]);
  const responderOptions = useMemo(() => chatResponderOptions(nodes), [nodes]);
  const storedResponder = defaultResponderAgentId ?? '';
  // An id that matches none of this flow's agents stays chosen until the user picks another one.
  const isStoredResponderGone = storedResponder !== '' && !responderOptions.some((o) => o.agentId === storedResponder);
  const [responder, setResponder] = useState<string>(storedResponder);
  // Unset shows as "Never" and a cap of 5; a value written by hand outside the choices is shown as it is and kept.
  const shownPolicy: string = questionPolicy ?? 'never';
  const [policy, setPolicy] = useState<string>(shownPolicy);
  const shownCap = String(maxQuestionsPerAsking ?? QUESTIONS_AT_ONCE_DEFAULT);
  const [cap, setCap] = useState<string>(shownCap);
  const capChoices = QUESTIONS_AT_ONCE_CHOICES.includes(shownCap) ? QUESTIONS_AT_ONCE_CHOICES : [...QUESTIONS_AT_ONCE_CHOICES, shownCap];
  // The cap also bounds the questions of a step that lets its agents ask while the flow does not.
  const mayAsk = letsAgentsAsk(policy) || steps.some((s) => letsAgentsAsk(s.question_policy));
  const fallbackStepId = steps[0]?.id ?? '';
  const fallbackNodeId = producingNodes[0]?.id ?? '';
  const [initialDrafts] = useState<readonly PinDraft[]>(() => defaultPins.map((p, i) => toDraft(p, i, fallbackStepId, fallbackNodeId)));
  const [drafts, setDrafts] = useState<readonly PinDraft[]>(initialDrafts);
  const [nextSeq, setNextSeq] = useState<number>(defaultPins.length + 1);
  const [error, setError] = useState<string | null>(null);

  const updateRow = (idx: number, patch: Partial<PinDraft>): void => {
    setError(null);
    setDrafts((prev) => prev.map((row, i) => (i === idx ? { ...row, ...patch } : row)));
  };
  const handleAdd = (): void => {
    setError(null);
    setDrafts((prev) => [...prev, { key: `new-${String(nextSeq)}`, name: '', label: '', sourceKind: 'kpi', kpiName: '', stepId: fallbackStepId, nodeId: fallbackNodeId, fieldPath: '', valueKind: '', unit: '' }]);
    setNextSeq((n) => n + 1);
  };
  const handleSave = (): void => {
    const res = validateAndConvert(drafts, new Set(steps.map((s) => s.id)), new Set(producingNodes.map((n) => n.id)));
    if (res.error !== null) { setError(res.error); return; }
    // Only what the user changed is written, so a flow nobody touched keeps its file as it was.
    onSave({
      ...(drafts !== initialDrafts ? { default_pins: res.pins.length > 0 ? res.pins : null } : {}),
      ...(responder !== storedResponder ? { default_responder_agent_id: responder === '' ? null : responder } : {}),
      ...(policy !== shownPolicy && isQuestionPolicy(policy) ? { question_policy: policy } : {}),
      ...(mayAsk && cap !== shownCap ? { max_questions_per_asking: Number(cap) } : {}),
    });
    onClose();
  };

  return (
    <DialogContent testId="flow-default-pins-dialog" className="max-w-2xl">
      <DialogHeader>
        <DialogTitle>{t('flowPins.title')}</DialogTitle>
        <DialogDescription>{t('flowPins.description')}</DialogDescription>
      </DialogHeader>
      <div className="max-h-[60vh] space-y-3 overflow-y-auto px-5 py-4">
        <Field orientation="horizontal">
          <FieldLabel htmlFor="flow-chat-responder">{t('flowPins.responder')}</FieldLabel>
          <Select id="flow-chat-responder" testId="flow-chat-responder" className="w-56" value={responder} onValueChange={setResponder}>
            <SelectItem value="">{t('flowPins.orchestrator')}</SelectItem>
            {isStoredResponderGone ? <SelectItem value={storedResponder}>{t('flowPins.gone')}</SelectItem> : null}
            {responderOptions.map((o) => <SelectItem key={o.agentId} value={o.agentId}>{o.label}</SelectItem>)}
          </Select>
        </Field>
        <QuestionPolicyField id="flow-agents-may-ask" value={policy} selectClassName="w-56" onChange={setPolicy} />
        {mayAsk ? (
          <Field orientation="horizontal">
            <FieldLabel htmlFor="flow-questions-at-once">{t(ASKING_TEXT.atOnce)}</FieldLabel>
            <Select id="flow-questions-at-once" testId="flow-questions-at-once" className="w-20 tabular-nums" value={cap} onValueChange={setCap}>
              {capChoices.map((n) => <SelectItem key={n} value={n}>{n}</SelectItem>)}
            </Select>
          </Field>
        ) : null}
        {error !== null ? <p role="alert" data-testid="default-pins-error" className="text-xs text-status-error">{error}</p> : null}
        {drafts.length === 0 ? (
          <p data-testid="default-pins-empty" className="text-xs text-muted-foreground">{t('flowPins.empty')}</p>
        ) : (
          <div className="space-y-3">
            {drafts.map((row, idx) => (
              <div {...part('card')} key={row.key} data-testid={`default-pin-row-${String(idx)}`} className="space-y-2 rounded-lg border border-border bg-card p-3 text-card-foreground">
                <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
                  <Field><FieldLabel htmlFor={`pin-name-${row.key}`}>{t('flowPins.pinName')}</FieldLabel><Input id={`pin-name-${row.key}`} testId={`default-pin-name-${String(idx)}`} value={row.name} onChange={(e): void => { updateRow(idx, { name: e.target.value }); }} placeholder="pass_rate" /></Field>
                  <Field><FieldLabel htmlFor={`pin-label-${row.key}`}>{t('flowPins.label')}</FieldLabel><Input id={`pin-label-${row.key}`} testId={`default-pin-label-${String(idx)}`} value={row.label} onChange={(e): void => { updateRow(idx, { label: e.target.value }); }} placeholder={t('flowPins.labelPlaceholder')} /></Field>
                  <Field><FieldLabel htmlFor={`pin-unit-${row.key}`}>{t('flowPins.unit')}</FieldLabel><Input id={`pin-unit-${row.key}`} testId={`default-pin-unit-${String(idx)}`} value={row.unit} onChange={(e): void => { updateRow(idx, { unit: e.target.value }); }} placeholder={t('flowPins.unitPlaceholder')} /></Field>
                </div>
                <div className="grid grid-cols-1 gap-2 sm:grid-cols-4">
                  <Field>
                    <FieldLabel htmlFor={`pin-source-${row.key}`}>{t('flowList.col.source')}</FieldLabel>
                    <Select id={`pin-source-${row.key}`} testId={`default-pin-source-kind-${String(idx)}`} value={row.sourceKind} onValueChange={(v): void => { if (v === 'kpi' || v === 'step_output' || v === 'node_output') updateRow(idx, { sourceKind: v }); }}>
                      <SelectItem value="kpi">{t('flowPins.agentKpi')}</SelectItem>
                      <SelectItem value="step_output" disabled={steps.length === 0}>{t('stepInspector.stepOutput')}</SelectItem>
                      <SelectItem value="node_output" disabled={producingNodes.length === 0}>{t('flowPins.nodeOutput')}</SelectItem>
                    </Select>
                  </Field>
                  {row.sourceKind === 'kpi' ? (
                    <Field className="sm:col-span-2"><FieldLabel htmlFor={`pin-kpi-${row.key}`}>{t('flowPins.kpiName')}</FieldLabel><Input id={`pin-kpi-${row.key}`} testId={`default-pin-kpi-name-${String(idx)}`} value={row.kpiName} onChange={(e): void => { updateRow(idx, { kpiName: e.target.value }); }} placeholder="report_kpi metric name" /></Field>
                  ) : (
                    <>
                      <Field>
                        <FieldLabel htmlFor={`pin-target-${row.key}`}>{t(row.sourceKind === 'step_output' ? 'flowList.col.step' : 'flowList.col.node')}</FieldLabel>
                        {row.sourceKind === 'step_output' ? (
                          <Select id={`pin-target-${row.key}`} testId={`default-pin-step-id-${String(idx)}`} value={row.stepId} onValueChange={(v): void => { updateRow(idx, { stepId: v }); }}>
                            {steps.map((s) => <SelectItem key={s.id} value={s.id}>{s.title}</SelectItem>)}
                          </Select>
                        ) : (
                          <Select id={`pin-target-${row.key}`} testId={`default-pin-node-id-${String(idx)}`} value={row.nodeId} onValueChange={(v): void => { updateRow(idx, { nodeId: v }); }}>
                            {producingNodes.map((n) => <SelectItem key={n.id} value={n.id}>{n.label}</SelectItem>)}
                          </Select>
                        )}
                      </Field>
                      <Field><FieldLabel htmlFor={`pin-path-${row.key}`}>{t('flowPins.fieldPath')}</FieldLabel><Input id={`pin-path-${row.key}`} testId={`default-pin-field-path-${String(idx)}`} value={row.fieldPath} onChange={(e): void => { updateRow(idx, { fieldPath: e.target.value }); }} placeholder="metrics.score" /></Field>
                    </>
                  )}
                  <div className="flex items-end gap-1.5">
                    <Field className="min-w-0 flex-1">
                      <FieldLabel htmlFor={`pin-kind-${row.key}`}>{t('flowPins.kind')}</FieldLabel>
                      <Select id={`pin-kind-${row.key}`} testId={`default-pin-value-kind-${String(idx)}`} value={row.valueKind} onValueChange={(v): void => { if (v === '' || v === 'number' || v === 'list' || v === 'text' || v === 'boolean' || v === 'json') updateRow(idx, { valueKind: v }); }}>
                        {VALUE_KINDS.map((opt) => <SelectItem key={opt.value || 'auto'} value={opt.value}>{t(opt.label)}</SelectItem>)}
                      </Select>
                    </Field>
                    <Button variant="ghost" size="icon-sm" ariaLabel={t('flowPins.removePin', { name: row.name || String(idx + 1) })} testId={`default-pin-remove-${String(idx)}`} onClick={(): void => { setError(null); setDrafts((p) => p.filter((_, i) => i !== idx)); }}>
                      <Icon name="trash-2" className="size-3.5 text-muted-foreground" aria-hidden="true" />
                    </Button>
                  </div>
                </div>
              </div>
            ))}
          </div>
        )}
        <Button variant="secondary" size="sm" testId="default-pins-add-btn" onClick={handleAdd}>
          <Icon name="plus" className="size-3.5" aria-hidden="true" /><span>{t('flowPins.add')}</span>
        </Button>
      </div>
      <DialogFooter>
        <Button variant="ghost" size="sm" onClick={onClose}>{t('ui.common.cancel')}</Button>
        <Button variant="primary" size="sm" testId="default-pins-save-btn" onClick={handleSave}>{t('flowGraph.toolbar.save')}</Button>
      </DialogFooter>
    </DialogContent>
  );
}

export function FlowDefaultPinsDialog(props: FlowDefaultPinsDialogProps): ReactElement | null {
  const { isOpen, onClose, ...rest } = props;
  return (
    <Dialog open={isOpen} onOpenChange={(open): void => { if (!open) onClose(); }}>
      {isOpen ? <FlowDefaultPinsBody {...rest} onClose={onClose} /> : null}
    </Dialog>
  );
}
