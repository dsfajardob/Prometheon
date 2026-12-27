import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import {
  ALL_DATA_FIELD_TYPES,
  BROKEN_RETURN_REF,
  MISSING_REQUIRED_GIVEN,
  flowInterfaceFindings,
  nodeContracts,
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
  dataFieldTypeLabel,
  DataFieldsEditor,
  DrawerShell,
  FieldErrorText,
  Input,
  SectionHeading,
  Select,
  SelectItem,
  formatNumber,
  useI18n,
} from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { Trash2 } from 'lucide-react';
import { formatFlowInterfaceFinding } from './subflowProblemWords';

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
  const { locale, t } = useI18n();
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
  const findings = useMemo(() => flowInterfaceFindings({ takes, returns }, contracts), [contracts, returns, takes]);
  // Worded at each render, so the sentences follow the chosen language.
  const problems: readonly FlowInterfaceProblem[] = findings.map((f) => ({ code: f.code, message: formatFlowInterfaceFinding(f) }));
  const setReturn = (at: number, patch: Partial<FlowReturnDef>): void => {
    setReturns(returns.map((each, idx) => (idx === at ? { ...each, ...patch } : each)));
  };

  return (
    <DrawerShell title={t('flowGraph.toolbar.takesReturns')} subtitle={t('flowGraph.interface.subtitle')} testId="flow-interface-drawer" defaultWidth={460} onClose={onClose}>
      <div className="flex flex-col gap-6">
        <section className="flex flex-col gap-2">
          <SectionHeading title={t('flowGraph.interface.takes')} hint={t('flowGraph.interface.takesHint')} />
          <DataFieldsEditor
            fields={takes}
            submitting={false}
            emptyHint={t('flowGraph.interface.takesEmpty')}
            getFieldError={(): undefined => undefined}
            onChange={(next): void => { setTakes([...next]); }}
            clearLocalErrors={(): void => undefined}
          />
          <Problems found={problems.filter((p) => p.code === 'flow_takes_invalid')} testId="flow-takes-problems" />
        </section>

        <section className="flex flex-col gap-2">
          <SectionHeading
            title={t('flowGraph.interface.returns')}
            hint={t('flowGraph.interface.returnsHint')}
            actions={
              <Button variant="ghost" size="xs" testId="flow-return-add" onClick={(): void => { setReturns([...returns, { name: '', source: '', field_type: 'text' }]); }}>
                {t('flowGraph.interface.addReturn')}
              </Button>
            }
          />
          {returns.length === 0 ? <p className="text-[11px] leading-4 text-muted-foreground">{t('flowGraph.interface.returnsEmpty')}</p> : null}
          {returns.map((ret, idx) => {
            const n = formatNumber(idx + 1, locale);
            return (
              <div key={idx} data-testid={`flow-return-row-${String(idx + 1)}`} className="grid grid-cols-[minmax(0,1fr)_minmax(0,1.3fr)_7.5rem_auto] items-center gap-1.5">
                <Input ariaLabel={t('flowGraph.interface.returnName', { n })} testId={`flow-return-name-${String(idx + 1)}`} value={ret.name} placeholder={t('flowGraph.interface.namePlaceholder')} className="font-mono"
                  onChange={(event): void => { setReturn(idx, { name: event.target.value }); }} />
                <Input ariaLabel={t('flowGraph.interface.returnReads', { n })} testId={`flow-return-source-${String(idx + 1)}`} value={ret.source} placeholder="writer.summary" className="font-mono"
                  onChange={(event): void => { setReturn(idx, { source: event.target.value }); }} />
                <Select ariaLabel={t('flowGraph.interface.returnType', { n })} value={ret.field_type} className="w-full"
                  onValueChange={(raw): void => {
                    const type = ALL_DATA_FIELD_TYPES.find((each) => each === raw);
                    if (type !== undefined) setReturn(idx, { field_type: type });
                  }}>
                  {ALL_DATA_FIELD_TYPES.map((type) => <SelectItem key={type} value={type}>{dataFieldTypeLabel(type)}</SelectItem>)}
                </Select>
                <Button variant="ghost" size="icon-sm" ariaLabel={t('flowGraph.interface.removeReturn', { n })} onClick={(): void => { setReturns(returns.filter((_, at) => at !== idx)); }}>
                  <Trash2 className="size-3.5 text-muted-foreground" aria-hidden="true" />
                </Button>
              </div>
            );
          })}
          <Problems found={problems.filter((p) => p.code !== 'flow_takes_invalid')} testId="flow-returns-problems" />
        </section>

        <section className="flex flex-col gap-2">
          <SectionHeading title={t('flowGraph.interface.usedBy')} hint={t('flowGraph.interface.usedByHint')} />
          {usages === null ? (
            <p className="text-xs text-muted-foreground">{t('flowGraph.interface.usedByLoading')}</p>
          ) : usages.length === 0 ? (
            <p data-testid="flow-interface-used-by-empty" className="text-xs text-muted-foreground">{t('flowGraph.interface.usedByEmpty')}</p>
          ) : (
            <ul data-testid="flow-interface-used-by" className="flex flex-col gap-1.5">
              {usages.map((usage) => (
                <li key={`${usage.flow_id}/${usage.node_id}`} className="flex items-center justify-between gap-2 text-xs">
                  <span className="min-w-0 truncate">
                    <span className="font-medium text-foreground">{usage.flow_name}</span>
                    <span className="text-muted-foreground">{` · ${usage.node_label}`}</span>
                  </span>
                  {usage.pinned_version != null ? <Badge tone="neutral" className="tabular-nums">{t('flowGraph.interface.keepsVersion', { version: formatNumber(usage.pinned_version, locale) })}</Badge> : null}
                </li>
              ))}
            </ul>
          )}
        </section>

        <div className="flex justify-end gap-2">
          <Button variant="ghost" size="sm" onClick={onClose}>{t('ui.common.cancel')}</Button>
          <Button variant="primary" size="sm" testId="flow-interface-save" disabled={problems.length > 0}
            onClick={(): void => { useFlowGraphStore.getState().setFlowInterface({ takes, returns }); onClose(); }}>
            {t('flowGraph.toolbar.save')}
          </Button>
        </div>
      </div>
    </DrawerShell>
  );
}

/** One line of what an edit breaks in a flow that runs this one, e.g. "Game studio names art.assets". */
export function breakageText(breakage: FlowInterfaceBreakage, t: (key: MessageKey, params?: MessageParams) => string): string {
  const params = { flow: breakage.usage.flow_name, step: breakage.usage.node_id, name: breakage.name };
  if (breakage.code === BROKEN_RETURN_REF) return t('flowGraph.interface.breaksReturn', params);
  if (breakage.code === MISSING_REQUIRED_GIVEN) return t('flowGraph.interface.breaksGiven', params);
  return t('flowGraph.interface.breaksNeeds', params);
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
  const { t } = useI18n();
  return (
    <AlertDialog open={breakages.length > 0} onOpenChange={(open): void => { if (!open) onCancel(); }}>
      <AlertDialogContent testId="flow-interface-breakage-dialog">
        <AlertDialogHeader>
          <AlertDialogTitle>{t('flowGraph.interface.breakTitle')}</AlertDialogTitle>
          <AlertDialogDescription>{t('flowGraph.interface.breakBody')}</AlertDialogDescription>
        </AlertDialogHeader>
        <ul data-testid="flow-interface-breakages" className="flex list-disc flex-col gap-1 pl-5 text-sm text-foreground">
          {breakages.map((breakage) => (
            <li key={`${breakage.usage.flow_id}/${breakage.usage.node_id}/${breakage.code}/${breakage.name}`}>{breakageText(breakage, t)}</li>
          ))}
        </ul>
        <AlertDialogFooter>
          <Button variant="secondary" size="sm" autoFocus testId="flow-interface-breakage-cancel" onClick={onCancel}>{t('ui.common.cancel')}</Button>
          <Button variant="danger" size="sm" testId="flow-interface-breakage-confirm" onClick={onConfirm}>{t('flowGraph.interface.saveAnyway')}</Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
