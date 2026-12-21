import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import { getFlowNodeAgentId } from '@prometheon/contracts';
import type { AgentId, DashboardPinSource, DashboardValueKind, FlowDefaultPinDef, FlowNode, FlowTurnDef } from '@prometheon/contracts';
import { findSecretPatternMatches, isFlowNodeDisabled } from '@prometheon/domain';
import {
  Button, Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader,
  DialogTitle, Field, FieldLabel, Input, Select, SelectItem,
} from '@prometheon/ui';
import { Plus, Trash2 } from 'lucide-react';

/** The flow-level settings of the sessions a flow starts: who answers their chat, and the pins of every round. */
export interface FlowDefaultPinsDialogProps {
  readonly isOpen: boolean;
  readonly defaultPins: readonly FlowDefaultPinDef[];
  /** The flow's `default_responder_agent_id`; none: the app's orchestrator answers. */
  readonly defaultResponderAgentId?: AgentId | null | undefined;
  readonly steps: readonly FlowTurnDef[];
  readonly nodes: readonly FlowNode[];
  readonly onSave: (pins: readonly FlowDefaultPinDef[], defaultResponderAgentId: AgentId | null) => void;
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

const VALUE_KINDS: readonly { readonly value: DashboardValueKind | ''; readonly label: string }[] = [
  { value: '', label: 'Auto' },
  { value: 'number', label: 'Number (chart)' },
  { value: 'list', label: 'List' },
  { value: 'text', label: 'Text' },
  { value: 'boolean', label: 'Boolean' },
  { value: 'json', label: 'JSON' },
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
    if (name.length === 0) return { pins: [], error: `Pin #${String(i + 1)} needs a name.` };
    if (findSecretPatternMatches(name).length > 0) return { pins: [], error: `Pin #${String(i + 1)} name contains a forbidden secret pattern.` };
    if (utf8ByteLength(name) > MAX_PIN_NAME_BYTES) return { pins: [], error: `Pin #${String(i + 1)} name exceeds ${String(MAX_PIN_NAME_BYTES)} bytes.` };
    if (seen.has(name)) return { pins: [], error: `Duplicate pin name "${name}".` };
    seen.add(name);
    const label = d.label.trim();
    if (label.length > 0 && findSecretPatternMatches(label).length > 0) return { pins: [], error: `Pin "${name}" label contains a forbidden secret pattern.` };
    if (utf8ByteLength(label) > MAX_PIN_LABEL_BYTES) return { pins: [], error: `Pin "${name}" label exceeds ${String(MAX_PIN_LABEL_BYTES)} bytes.` };
    const unit = d.unit.trim();
    if (unit.length > 0 && findSecretPatternMatches(unit).length > 0) return { pins: [], error: `Pin "${name}" unit contains a forbidden secret pattern.` };
    if (utf8ByteLength(unit) > MAX_PIN_UNIT_BYTES) return { pins: [], error: `Pin "${name}" unit exceeds ${String(MAX_PIN_UNIT_BYTES)} bytes.` };
    let source: DashboardPinSource;
    if (d.sourceKind === 'kpi') {
      const kpiName = d.kpiName.trim();
      if (kpiName.length === 0) return { pins: [], error: `Pin "${name}" needs a KPI name.` };
      if (findSecretPatternMatches(kpiName).length > 0) return { pins: [], error: `Pin "${name}" KPI name contains a forbidden secret pattern.` };
      if (utf8ByteLength(kpiName) > MAX_PIN_KPI_NAME_BYTES) return { pins: [], error: `Pin "${name}" KPI name exceeds ${String(MAX_PIN_KPI_NAME_BYTES)} bytes.` };
      source = { kind: 'kpi', kpi_name: kpiName };
    } else if (d.sourceKind === 'step_output') {
      if (!stepIds.has(d.stepId)) return { pins: [], error: `Pin "${name}" must select a step.` };
      const fieldPath = d.fieldPath.trim();
      if (fieldPath.length === 0) return { pins: [], error: `Pin "${name}" needs a field path.` };
      if (findSecretPatternMatches(fieldPath).length > 0) return { pins: [], error: `Pin "${name}" field path contains a forbidden secret pattern.` };
      source = { kind: 'step_output', step_id: d.stepId, field_path: fieldPath };
    } else {
      if (!nodeIds.has(d.nodeId)) return { pins: [], error: `Pin "${name}" must select a node.` };
      const fieldPath = d.fieldPath.trim();
      if (fieldPath.length === 0) return { pins: [], error: `Pin "${name}" needs a field path.` };
      if (findSecretPatternMatches(fieldPath).length > 0) return { pins: [], error: `Pin "${name}" field path contains a forbidden secret pattern.` };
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
  const { defaultPins, defaultResponderAgentId, steps, nodes, onSave, onClose } = props;
  const producingNodes = useMemo(() => nodes.filter(isProducingNode), [nodes]);
  const responderOptions = useMemo(() => chatResponderOptions(nodes), [nodes]);
  const storedResponder = defaultResponderAgentId ?? '';
  // An id that matches none of this flow's agents stays chosen until the user picks another one.
  const isStoredResponderGone = storedResponder !== '' && !responderOptions.some((o) => o.agentId === storedResponder);
  const [responder, setResponder] = useState<string>(storedResponder);
  const fallbackStepId = steps[0]?.id ?? '';
  const fallbackNodeId = producingNodes[0]?.id ?? '';
  const [drafts, setDrafts] = useState<readonly PinDraft[]>(() => defaultPins.map((p, i) => toDraft(p, i, fallbackStepId, fallbackNodeId)));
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
    onSave(res.pins, responder === '' ? null : responder);
    onClose();
  };

  return (
    <DialogContent testId="flow-default-pins-dialog" className="max-w-2xl">
      <DialogHeader>
        <DialogTitle>Session defaults</DialogTitle>
        <DialogDescription>Who answers the chat in sessions of this flow, and the KPIs or output fields they pin every round.</DialogDescription>
      </DialogHeader>
      <div className="max-h-[60vh] space-y-3 overflow-y-auto px-5 py-4">
        <Field orientation="horizontal">
          <FieldLabel htmlFor="flow-chat-responder">Answers the chat</FieldLabel>
          <Select id="flow-chat-responder" testId="flow-chat-responder" className="w-56" value={responder} onValueChange={setResponder}>
            <SelectItem value="">Orchestrator</SelectItem>
            {isStoredResponderGone ? <SelectItem value={storedResponder}>No longer in this flow</SelectItem> : null}
            {responderOptions.map((o) => <SelectItem key={o.agentId} value={o.agentId}>{o.label}</SelectItem>)}
          </Select>
        </Field>
        {error !== null ? <p role="alert" data-testid="default-pins-error" className="text-xs text-status-error">{error}</p> : null}
        {drafts.length === 0 ? (
          <p data-testid="default-pins-empty" className="text-xs text-muted-foreground">No default pins configured. Add a pin to chart numeric KPIs or list fields across rounds.</p>
        ) : (
          <div className="space-y-3">
            {drafts.map((row, idx) => (
              <div key={row.key} data-testid={`default-pin-row-${String(idx)}`} className="space-y-2 rounded-lg border border-border bg-card p-3 text-card-foreground">
                <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
                  <Field><FieldLabel htmlFor={`pin-name-${row.key}`}>Pin name</FieldLabel><Input id={`pin-name-${row.key}`} testId={`default-pin-name-${String(idx)}`} value={row.name} onChange={(e): void => { updateRow(idx, { name: e.target.value }); }} placeholder="pass_rate" /></Field>
                  <Field><FieldLabel htmlFor={`pin-label-${row.key}`}>Label</FieldLabel><Input id={`pin-label-${row.key}`} testId={`default-pin-label-${String(idx)}`} value={row.label} onChange={(e): void => { updateRow(idx, { label: e.target.value }); }} placeholder="Optional display title" /></Field>
                  <Field><FieldLabel htmlFor={`pin-unit-${row.key}`}>Unit</FieldLabel><Input id={`pin-unit-${row.key}`} testId={`default-pin-unit-${String(idx)}`} value={row.unit} onChange={(e): void => { updateRow(idx, { unit: e.target.value }); }} placeholder="%, ms, items…" /></Field>
                </div>
                <div className="grid grid-cols-1 gap-2 sm:grid-cols-4">
                  <Field>
                    <FieldLabel htmlFor={`pin-source-${row.key}`}>Source</FieldLabel>
                    <Select id={`pin-source-${row.key}`} testId={`default-pin-source-kind-${String(idx)}`} value={row.sourceKind} onValueChange={(v): void => { if (v === 'kpi' || v === 'step_output' || v === 'node_output') updateRow(idx, { sourceKind: v }); }}>
                      <SelectItem value="kpi">Agent KPI</SelectItem>
                      <SelectItem value="step_output" disabled={steps.length === 0}>Step output</SelectItem>
                      <SelectItem value="node_output" disabled={producingNodes.length === 0}>Node output</SelectItem>
                    </Select>
                  </Field>
                  {row.sourceKind === 'kpi' ? (
                    <Field className="sm:col-span-2"><FieldLabel htmlFor={`pin-kpi-${row.key}`}>KPI name</FieldLabel><Input id={`pin-kpi-${row.key}`} testId={`default-pin-kpi-name-${String(idx)}`} value={row.kpiName} onChange={(e): void => { updateRow(idx, { kpiName: e.target.value }); }} placeholder="report_kpi metric name" /></Field>
                  ) : (
                    <>
                      <Field>
                        <FieldLabel htmlFor={`pin-target-${row.key}`}>{row.sourceKind === 'step_output' ? 'Step' : 'Node'}</FieldLabel>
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
                      <Field><FieldLabel htmlFor={`pin-path-${row.key}`}>Field path</FieldLabel><Input id={`pin-path-${row.key}`} testId={`default-pin-field-path-${String(idx)}`} value={row.fieldPath} onChange={(e): void => { updateRow(idx, { fieldPath: e.target.value }); }} placeholder="metrics.score" /></Field>
                    </>
                  )}
                  <div className="flex items-end gap-1.5">
                    <Field className="min-w-0 flex-1">
                      <FieldLabel htmlFor={`pin-kind-${row.key}`}>Kind</FieldLabel>
                      <Select id={`pin-kind-${row.key}`} testId={`default-pin-value-kind-${String(idx)}`} value={row.valueKind} onValueChange={(v): void => { if (v === '' || v === 'number' || v === 'list' || v === 'text' || v === 'boolean' || v === 'json') updateRow(idx, { valueKind: v }); }}>
                        {VALUE_KINDS.map((opt) => <SelectItem key={opt.value || 'auto'} value={opt.value}>{opt.label}</SelectItem>)}
                      </Select>
                    </Field>
                    <Button variant="ghost" size="icon-sm" ariaLabel={`Remove pin ${row.name || String(idx + 1)}`} testId={`default-pin-remove-${String(idx)}`} onClick={(): void => { setError(null); setDrafts((p) => p.filter((_, i) => i !== idx)); }}>
                      <Trash2 className="size-3.5 text-muted-foreground" aria-hidden="true" />
                    </Button>
                  </div>
                </div>
              </div>
            ))}
          </div>
        )}
        <Button variant="secondary" size="sm" testId="default-pins-add-btn" onClick={handleAdd}>
          <Plus className="size-3.5" aria-hidden="true" /><span>Add default pin</span>
        </Button>
      </div>
      <DialogFooter>
        <Button variant="ghost" size="sm" onClick={onClose}>Cancel</Button>
        <Button variant="primary" size="sm" testId="default-pins-save-btn" onClick={handleSave}>Save</Button>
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
