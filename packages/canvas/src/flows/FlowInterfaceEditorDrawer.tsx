import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import {
  ALL_DATA_FIELD_TYPES,
  BROKEN_RETURN_REF,
  MISSING_REQUIRED_GIVEN,
  nodeContracts,
  validateFlowInterface,
} from '@prometheon/contracts';
import type {
  AgentId,
  AgentProfile,
  DataFieldDef,
  FlowInterfaceBreakage,
  FlowInterfaceProblem,
  FlowReturnDef,
  FlowUsageRef,
} from '@prometheon/contracts';
import { useFlowGraphStore } from '@prometheon/domain';
import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Badge,
  Button,
  DATA_FIELD_TYPE_LABELS,
  DataFieldsEditor,
  DrawerShell,
  FieldErrorText,
  Input,
  SectionHeading,
  Select,
  SelectItem,
} from '@prometheon/ui';
import { Trash2 } from 'lucide-react';

export interface FlowInterfaceEditorDrawerProps {
  /** The agents the flow's nodes name, to check the name each return reads. */
  readonly agents: readonly AgentProfile[];
  /** Every flow step of another flow that runs this one; null while they are read. */
  readonly usages: readonly FlowUsageRef[] | null;
  readonly onClose: () => void;
}

function Problems(props: { readonly found: readonly FlowInterfaceProblem[]; readonly testId: string }): ReactElement | null {
  if (props.found.length === 0) return null;
  return (
    <div data-testid={props.testId} className="flex flex-col gap-1">
      {props.found.map((problem, idx) => <FieldErrorText key={idx} message={problem.message} />)}
    </div>
  );
}

/** What the flow takes (`given.<name>`) and returns, and the flows that run it ("Used by"). */
export function FlowInterfaceEditorDrawer(props: FlowInterfaceEditorDrawerProps): ReactElement {
  const { agents, usages, onClose } = props;
  const flowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);
  const nodes = useFlowGraphStore((state) => state.nodes);
  const [takes, setTakes] = useState<DataFieldDef[]>(() => [...(flowUiMeta?.interface?.takes ?? [])]);
  const [returns, setReturns] = useState<FlowReturnDef[]>(() => [...(flowUiMeta?.interface?.returns ?? [])]);
  const contracts = useMemo(
    () => nodeContracts(
      { nodes: [...nodes], ui_meta: flowUiMeta },
      new Map<AgentId, AgentProfile>(agents.map((agent) => [agent.id, agent])),
      (node) => node.ui_meta?.enabled === false,
    ),
    [agents, flowUiMeta, nodes],
  );
  const problems = useMemo(() => validateFlowInterface({ takes, returns }, contracts), [contracts, returns, takes]);
  const setReturn = (at: number, patch: Partial<FlowReturnDef>): void => {
    setReturns(returns.map((each, idx) => (idx === at ? { ...each, ...patch } : each)));
  };

  return (
    <DrawerShell title="Takes & returns" subtitle="What a step that runs this flow hands it and gets back." testId="flow-interface-drawer" defaultWidth={460} onClose={onClose}>
      <div className="flex flex-col gap-6">
        <section className="flex flex-col gap-2">
          <SectionHeading title="Takes" hint="Its agents read each one as given.<name>." />
          <DataFieldsEditor
            fields={takes}
            submitting={false}
            emptyHint="This flow takes nothing of its own."
            getFieldError={(): undefined => undefined}
            onChange={(next): void => { setTakes([...next]); }}
            clearLocalErrors={(): void => undefined}
          />
          <Problems found={problems.filter((p) => p.code === 'flow_takes_invalid')} testId="flow-takes-problems" />
        </section>

        <section className="flex flex-col gap-2">
          <SectionHeading
            title="Returns"
            hint="Each one reads a name of this flow, such as writer.summary."
            actions={
              <Button variant="ghost" size="xs" testId="flow-return-add" onClick={(): void => { setReturns([...returns, { name: '', source: '', field_type: 'text' }]); }}>
                + Add return
              </Button>
            }
          />
          {returns.length === 0 ? <p className="text-[11px] leading-4 text-muted-foreground">It returns what its last step returns.</p> : null}
          {returns.map((ret, idx) => {
            const n = String(idx + 1);
            return (
              <div key={idx} data-testid={`flow-return-row-${n}`} className="grid grid-cols-[minmax(0,1fr)_minmax(0,1.3fr)_7.5rem_auto] items-center gap-1.5">
                <Input ariaLabel={`Return ${n} name`} testId={`flow-return-name-${n}`} value={ret.name} placeholder="name" className="font-mono"
                  onChange={(event): void => { setReturn(idx, { name: event.target.value }); }} />
                <Input ariaLabel={`Return ${n} reads`} testId={`flow-return-source-${n}`} value={ret.source} placeholder="writer.summary" className="font-mono"
                  onChange={(event): void => { setReturn(idx, { source: event.target.value }); }} />
                <Select ariaLabel={`Return ${n} type`} value={ret.field_type} className="w-full"
                  onValueChange={(raw): void => {
                    const type = ALL_DATA_FIELD_TYPES.find((each) => each === raw);
                    if (type !== undefined) setReturn(idx, { field_type: type });
                  }}>
                  {ALL_DATA_FIELD_TYPES.map((type) => <SelectItem key={type} value={type}>{DATA_FIELD_TYPE_LABELS[type]}</SelectItem>)}
                </Select>
                <Button variant="ghost" size="icon-sm" ariaLabel={`Remove return ${n}`} onClick={(): void => { setReturns(returns.filter((_, at) => at !== idx)); }}>
                  <Trash2 className="size-3.5 text-muted-foreground" aria-hidden="true" />
                </Button>
              </div>
            );
          })}
          <Problems found={problems.filter((p) => p.code !== 'flow_takes_invalid')} testId="flow-returns-problems" />
        </section>

        <section className="flex flex-col gap-2">
          <SectionHeading title="Used by" hint="A step pinned to a version keeps it, so no edit here changes it." />
          {usages === null ? (
            <p className="text-xs text-muted-foreground">The flows that run this one are not read yet.</p>
          ) : usages.length === 0 ? (
            <p data-testid="flow-interface-used-by-empty" className="text-xs text-muted-foreground">No other flow runs this one.</p>
          ) : (
            <ul data-testid="flow-interface-used-by" className="flex flex-col gap-1.5">
              {usages.map((usage) => (
                <li key={`${usage.flow_id}/${usage.node_id}`} className="flex items-center justify-between gap-2 text-xs">
                  <span className="min-w-0 truncate">
                    <span className="font-medium text-foreground">{usage.flow_name}</span>
                    <span className="text-muted-foreground">{` · ${usage.node_label}`}</span>
                  </span>
                  {usage.pinned_version != null ? <Badge tone="neutral" className="tabular-nums">{`keeps v${String(usage.pinned_version)}`}</Badge> : null}
                </li>
              ))}
            </ul>
          )}
        </section>

        <div className="flex justify-end gap-2">
          <Button variant="ghost" size="sm" onClick={onClose}>Cancel</Button>
          <Button variant="primary" size="sm" testId="flow-interface-save" disabled={problems.length > 0}
            onClick={(): void => { useFlowGraphStore.getState().setFlowInterface({ takes, returns }); onClose(); }}>
            Save
          </Button>
        </div>
      </div>
    </DrawerShell>
  );
}

/** One line of what an edit breaks in a flow that runs this one, e.g. "Game studio names art.assets". */
export function breakageText(breakage: FlowInterfaceBreakage): string {
  const { flow_name: flow, node_id: step } = breakage.usage;
  if (breakage.code === BROKEN_RETURN_REF) return `${flow} names ${step}.${breakage.name}`;
  if (breakage.code === MISSING_REQUIRED_GIVEN) return `${flow} does not hand ${breakage.name} to ${step}`;
  return `${flow} needs ${breakage.name} from ${step}`;
}

export interface InterfaceBreakageDialogProps {
  /** What the save breaks; the dialog is open while there is any. */
  readonly breakages: readonly FlowInterfaceBreakage[];
  readonly onCancel: () => void;
  readonly onConfirm: () => void;
}

/** Asks before a save breaks the flows that run this one, naming each. */
export function InterfaceBreakageDialog(props: InterfaceBreakageDialogProps): ReactElement {
  const { breakages, onCancel, onConfirm } = props;
  return (
    <AlertDialog open={breakages.length > 0} onOpenChange={(open): void => { if (!open) onCancel(); }}>
      <AlertDialogContent testId="flow-interface-breakage-dialog">
        <AlertDialogHeader>
          <AlertDialogTitle>Save and break the flows that run this one?</AlertDialogTitle>
          <AlertDialogDescription>These flows read what this flow no longer takes or returns. Their step fails until they are changed.</AlertDialogDescription>
        </AlertDialogHeader>
        <ul data-testid="flow-interface-breakages" className="flex list-disc flex-col gap-1 pl-5 text-sm text-foreground">
          {breakages.map((breakage) => (
            <li key={`${breakage.usage.flow_id}/${breakage.usage.node_id}/${breakage.code}/${breakage.name}`}>{breakageText(breakage)}</li>
          ))}
        </ul>
        <AlertDialogFooter>
          <Button variant="secondary" size="sm" autoFocus testId="flow-interface-breakage-cancel" onClick={onCancel}>Cancel</Button>
          <Button variant="danger" size="sm" testId="flow-interface-breakage-confirm" onClick={onConfirm}>Save anyway</Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
