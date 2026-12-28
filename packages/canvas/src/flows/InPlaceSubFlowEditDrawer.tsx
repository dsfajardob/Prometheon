import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { AgentProfile, FlowGraph, FlowId, FlowNode, FlowTurnDef, FlowUsageRef, HarnessOverview, NodeId, StepId } from '@prometheon/contracts';
import { stepWaitsForMe } from '@prometheon/contracts';
import type { FlowApiClient, HandoversApiClient } from '@prometheon/domain';
import { ModelControl } from '@prometheon/nodes';
import type { ModelControlChange } from '@prometheon/nodes';
import {
  AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
  Button, DrawerShell, ErrorBanner, Input, SectionHeading, cn, formatNumber, part, toast, translate, useI18n,
} from '@prometheon/ui';

// The simple changes of a flow a frame runs, made from the parent's canvas (v5 s9.11): an agent's
// model and effort, a node on or off, a loop's most rounds and a step's "Wait for me", saved as a
// new version of that flow. Everything else is changed in its own editor ("Open this flow").

export interface InPlaceSubFlowEditDrawerProps {
  /** The flow the frame runs, as it was read. */
  readonly flow: FlowGraph;
  /** The version the step runs; a pinned flow is shown, not changed. */
  readonly pinnedVersion: number | null;
  /** The flow the frame is drawn in: when only it runs this flow, a save needs no warning. */
  readonly parentFlowId: FlowId;
  readonly agents: readonly AgentProfile[];
  readonly harnesses: readonly HarnessOverview[];
  readonly flowClient: Pick<FlowApiClient, 'saveFlow' | 'getFlowRevision'>;
  readonly usagesClient: Pick<HandoversApiClient, 'listFlowUsages'>;
  readonly onOpenFlow: (flowId: FlowId) => void;
  readonly onSaved: (saved: FlowGraph) => void;
  readonly onClose: () => void;
}

const CHECKBOX_CLASS = 'size-3.5 shrink-0 accent-primary';

/** A node that can be switched off: the file keeps `enabled` for agents, code nodes, routers and flow steps. */
const switchable = (node: FlowNode): boolean => 'Agent' in node.kind || 'Code' in node.kind || 'Router' in node.kind || 'SubFlow' in node.kind;
const shownHere = (node: FlowNode): boolean => switchable(node) || 'LoopController' in node.kind;

function withNode(graph: FlowGraph, nodeId: NodeId, change: (node: FlowNode) => FlowNode): FlowGraph {
  return { ...graph, nodes: graph.nodes.map((node) => (node.id === nodeId ? change(node) : node)) };
}

function switchNode(graph: FlowGraph, nodeId: NodeId, on: boolean): FlowGraph {
  return withNode(graph, nodeId, (node) => ({ ...node, ui_meta: { ...(node.ui_meta ?? {}), enabled: on ? null : false } }));
}

function setAgentModel(graph: FlowGraph, nodeId: NodeId, next: ModelControlChange): FlowGraph {
  return withNode(graph, nodeId, (node) => ('Agent' in node.kind
    ? { ...node, kind: { Agent: { ...node.kind.Agent, overrides: { ...(node.kind.Agent.overrides ?? {}), model: next.model, effort: next.effort } } } }
    : node));
}

function setLoopMax(graph: FlowGraph, nodeId: NodeId, most: number): FlowGraph {
  return withNode(graph, nodeId, (node) => ('LoopController' in node.kind
    ? { ...node, kind: { LoopController: { policy: { ...node.kind.LoopController.policy, max_iterations: most } } } }
    : node));
}

/** Turning "Wait for me" off also drops the old `pre_turn_wait_for_me` gate, as the editor does. */
function setWaitForMe(graph: FlowGraph, stepId: StepId, on: boolean): FlowGraph {
  const meta = graph.ui_meta;
  if (meta == null) return graph;
  const turns = meta.turns.map((step): FlowTurnDef => (step.id !== stepId ? step : {
    ...step, wait_for_me: on ? true : null, ...(!on && step.gate?.kind === 'pre_turn_wait_for_me' ? { gate: null } : {}),
  }));
  return { ...graph, ui_meta: { ...meta, turns } };
}

export function InPlaceSubFlowEditDrawer(props: InPlaceSubFlowEditDrawerProps): ReactElement {
  const { flow, pinnedVersion, parentFlowId, agents, harnesses, flowClient, usagesClient, onOpenFlow, onSaved, onClose } = props;
  const readOnly = pinnedVersion !== null;
  // The draft starts again from each new read of the flow (after a save, the read of the new version).
  const [draft, setDraft] = useState<{ readonly from: FlowGraph; readonly graph: FlowGraph }>({ from: flow, graph: flow });
  if (draft.from !== flow) setDraft({ from: flow, graph: flow });
  const graph = draft.from === flow ? draft.graph : flow;
  const edit = (next: FlowGraph): void => { setDraft({ from: flow, graph: next }); };
  const [usages, setUsages] = useState<readonly FlowUsageRef[] | null>(null);
  const [isConfirming, setIsConfirming] = useState<boolean>(false);
  const [isSaving, setIsSaving] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);
  const { locale, t } = useI18n();

  useEffect(() => {
    let live = true;
    usagesClient.listFlowUsages(flow.id).then(
      (found) => { if (live) setUsages(found); },
      () => { if (live) setError(translate(locale, 'flowGraph.inPlace.usagesFailed')); },
    );
    return (): void => { live = false; };
  }, [flow.id, locale, usagesClient]);

  // A step pinned to a version keeps it: only the unpinned uses change with a save.
  const unpinned = (usages ?? []).filter((usage) => usage.pinned_version == null);
  const users = [...new Set(unpinned.map((usage) => usage.flow_name))];
  const usedElsewhere = unpinned.some((usage) => usage.flow_id !== parentFlowId);
  const changed = useMemo(() => JSON.stringify(graph) !== JSON.stringify(flow), [flow, graph]);
  const agentsById = useMemo(() => new Map(agents.map((agent) => [agent.id, agent])), [agents]);
  const steps = [...(graph.ui_meta?.turns ?? [])].sort((left, right) => left.order_index - right.order_index);

  const save = async (): Promise<void> => {
    setIsSaving(true);
    setError(null);
    try {
      const saved = await flowClient.saveFlow(graph, { ifMatchRevision: flowClient.getFlowRevision?.(graph.id) ?? undefined });
      toast.success(t('flowGraph.inPlace.saved', { name: flow.name }));
      onSaved(saved);
    } catch (err: unknown) {
      setError(err instanceof Error && err.message.trim().length > 0 ? err.message : t('flowGraph.inPlace.saveFailed'));
    } finally {
      setIsSaving(false);
    }
  };

  const renderNode = (node: FlowNode): ReactElement => {
    const on = node.ui_meta?.enabled !== false;
    const label = node.label.trim() || node.id;
    const profile = 'Agent' in node.kind && node.kind.Agent.agent_id != null ? agentsById.get(node.kind.Agent.agent_id) : undefined;
    const cli = profile?.runtime.runtime_kind === 'cli_harness' ? profile.runtime : null;
    return (
      <li key={node.id} data-testid={`inplace-node-${node.id}`} className="flex flex-col gap-1.5 py-1">
        <div className="flex items-center justify-between gap-2">
          <span className={cn('min-w-0 truncate text-xs font-medium', on ? 'text-foreground' : 'text-muted-foreground')}>{label}</span>
          {switchable(node) ? (
            <label className="flex shrink-0 items-center gap-1.5 text-2xs text-muted-foreground">
              <input {...part('checkbox', { state: { checked: on, disabled: readOnly } })} type="checkbox" checked={on} disabled={readOnly} data-testid={`inplace-node-on-${node.id}`} className={CHECKBOX_CLASS}
                onChange={(event): void => { edit(switchNode(graph, node.id, event.currentTarget.checked)); }} />
              {t('flowGraph.inPlace.on')}
            </label>
          ) : null}
        </div>
        {'Agent' in node.kind && cli !== null ? (
          <ModelControl boundLayer="flow_node" provider={node.kind.Agent.overrides?.provider ?? cli.provider} harnesses={harnesses} disabled={readOnly}
            model={node.kind.Agent.overrides?.model ?? cli.model} effort={node.kind.Agent.overrides?.effort ?? cli.effort ?? null} agentLabel={label}
            modelTestId={`inplace-model-${node.id}`} effortTestId={`inplace-effort-${node.id}`}
            onChange={(next): void => { edit(setAgentModel(graph, node.id, next)); }} />
        ) : null}
        {'LoopController' in node.kind ? (
          <label className="flex items-center justify-between gap-2 text-2xs text-muted-foreground">
            {t('flowGraph.inPlace.roundsMax')}
            <Input type="number" min={1} ariaLabel={t('flowGraph.inPlace.roundsMaxOf', { name: label })} testId={`inplace-loop-max-${node.id}`} disabled={readOnly}
              value={node.kind.LoopController.policy.max_iterations} className="w-20 tabular-nums"
              onChange={(event): void => { edit(setLoopMax(graph, node.id, Math.max(1, Number.parseInt(event.target.value, 10) || 1))); }} />
          </label>
        ) : null}
      </li>
    );
  };

  return (
    <DrawerShell title={flow.name} subtitle={t('flowGraph.inPlace.subtitle')} testId="inplace-subflow-drawer" defaultWidth={420} onClose={onClose}>
      <div className="flex flex-col gap-5">
        {readOnly ? (
          <p {...part('well')} data-testid="inplace-pinned" className="rounded-md bg-muted px-3 py-2 text-xs text-muted-foreground">
            {t('flowGraph.inPlace.pinned', { version: formatNumber(pinnedVersion ?? 0, locale) })}
          </p>
        ) : null}
        {error !== null ? <ErrorBanner title={t('flowGraph.inPlace.notSaved')} messages={[error]} onDismiss={(): void => { setError(null); }} testId="inplace-error" /> : null}
        {steps.map((step) => (
          <section key={step.id} className="flex flex-col gap-1">
            <SectionHeading title={step.title.trim() || step.id} actions={(
              <label className="flex items-center gap-1.5 text-2xs text-muted-foreground">
                <input {...part('checkbox', { state: { checked: stepWaitsForMe(step), disabled: readOnly } })} type="checkbox" checked={stepWaitsForMe(step)} disabled={readOnly} data-testid={`inplace-wait-${step.id}`} className={CHECKBOX_CLASS}
                  onChange={(event): void => { edit(setWaitForMe(graph, step.id, event.currentTarget.checked)); }} />
                {t('flowGraph.inPlace.waitForMe')}
              </label>
            )} />
            <ul className="flex flex-col">{graph.nodes.filter((node) => shownHere(node) && node.ui_meta?.turn_id === step.id).map(renderNode)}</ul>
          </section>
        ))}
        <div className="flex items-center justify-between gap-2">
          <Button variant="secondary" size="sm" testId="inplace-open-flow" onClick={(): void => { onOpenFlow(flow.id); }}>{t('flowGraph.inPlace.openFlow')}</Button>
          {readOnly ? null : (
            <Button variant="primary" size="sm" testId="inplace-save" disabled={!changed || usages === null || isSaving}
              onClick={(): void => { if (usedElsewhere) setIsConfirming(true); else void save(); }}>
              {isSaving ? t('flowGraph.toolbar.saving') : t('flowGraph.toolbar.save')}
            </Button>
          )}
        </div>
      </div>
      <AlertDialog open={isConfirming} onOpenChange={(open): void => { if (!open) setIsConfirming(false); }}>
        <AlertDialogContent testId="inplace-save-dialog">
          <AlertDialogHeader>
            <AlertDialogTitle>{t('flowGraph.inPlace.confirmTitle', { name: flow.name })}</AlertDialogTitle>
            <AlertDialogDescription>{t('flowGraph.inPlace.confirmBody', { name: flow.name, users: new Intl.ListFormat(locale, { type: 'conjunction' }).format(users) })}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="secondary" size="sm" autoFocus onClick={(): void => { setIsConfirming(false); }}>{t('ui.common.cancel')}</Button>
            <Button variant="primary" size="sm" testId="inplace-save-confirm" onClick={(): void => { setIsConfirming(false); void save(); }}>{t('flowGraph.toolbar.save')}</Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </DrawerShell>
  );
}
