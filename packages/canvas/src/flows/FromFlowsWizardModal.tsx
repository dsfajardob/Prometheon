import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import { CANONICAL_PORTS, STEP_NAME_MAX_CHARS, returnKindOk, trimStepText } from '@prometheon/contracts';
import type { FlowConfigFile, FlowConnectionDef, FlowGraph, FlowId, FlowSubFlowBindingDef, FlowSummary, FlowTurnDef } from '@prometheon/contracts';
import { createBlankTurnAwareFlow, turnRoundFlowEngine } from '@prometheon/domain';
import {
  Badge, Button, Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, ErrorBanner, Input, cn, formatNumber, part, useI18n,
} from '@prometheon/ui';

// New flow ▸ From flows (v5 s9.12): flows chosen in an order become a custom flow with one step each,
// wired by the default input. The searchable list is shared with the palette's flow picker.

/** One flow a list offers; `reason` says in plain words why it cannot be chosen here. */
export interface FlowChoice {
  readonly id: FlowId;
  readonly name: string;
  readonly reason?: string | null | undefined;
  /** Its place among the flows chosen so far, from 1. */
  readonly order?: number | null | undefined;
}

export interface FlowChoiceListProps {
  readonly choices: readonly FlowChoice[];
  readonly onChoose: (flowId: FlowId) => void;
  readonly testId: string;
}

/** A searchable list of flows; one that cannot be chosen is grey and says why. */
export function FlowChoiceList(props: FlowChoiceListProps): ReactElement {
  const { choices, onChoose, testId } = props;
  const { t } = useI18n();
  const [query, setQuery] = useState<string>('');
  const needle = query.trim().toLowerCase();
  const shown = needle === '' ? choices : choices.filter((choice) => choice.name.toLowerCase().includes(needle));
  return (
    <div className="flex min-h-0 flex-col gap-2">
      <Input type="search" ariaLabel={t('fromFlows.search')} testId={`${testId}-search`} value={query} placeholder={t('fromFlows.search')} autoFocus
        onChange={(event): void => { setQuery(event.target.value); }} />
      <ul data-testid={testId} className="prometheon-sidebar-scroll flex max-h-80 flex-col gap-0.5 overflow-y-auto">
        {shown.map((choice) => {
          const refused = choice.reason != null;
          return (
            <li key={choice.id}>
              <button {...part('row', { state: { selected: choice.order != null, disabled: refused } })} type="button" disabled={refused} aria-pressed={choice.order != null} data-testid={`${testId}-${choice.id}`}
                onClick={(): void => { onChoose(choice.id); }}
                className={cn(
                  'flex w-full items-start justify-between gap-2 rounded-md px-2 py-1.5 text-left transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
                  refused ? 'cursor-not-allowed opacity-50' : 'cursor-pointer hover:bg-accent',
                )}>
                <span className="min-w-0">
                  <span className="block truncate text-xs font-medium text-foreground">{choice.name}</span>
                  {refused ? <span className="block text-2xs leading-4 text-muted-foreground">{choice.reason}</span> : null}
                </span>
                {choice.order != null ? <Badge tone="neutral" className="tabular-nums">{String(choice.order)}</Badge> : null}
              </button>
            </li>
          );
        })}
      </ul>
      {shown.length === 0 ? (
        <p className="px-2 text-xs text-muted-foreground">{choices.length === 0 ? t('fromFlows.none') : t('fromFlows.noMatch', { query: query.trim() })}</p>
      ) : null}
    </div>
  );
}

/** A flow chosen for the new flow, with its file when it could be read. */
export interface ChosenFlow {
  readonly id: FlowId;
  readonly name: string;
  readonly config?: FlowConfigFile | undefined;
}

const STEP_GAP = 280;
const stepNodeId = (n: string): string => `flow-step-${n}`;

function wire(n: string, from: string, fromPort: string, to: string, toPort: string): FlowConnectionDef {
  return { id: `edge-${n}`, from_node: from, from_port: fromPort, to_node: to, to_port: toPort, kind: 'Forward', interaction: 'OutputHandoff' };
}

/**
 * A new flow named `name` with one step per chosen flow, in order, each a flow step with no text of
 * its own, so it is briefed by the default input. The workspace goes to the first; each hands the
 * next its code when its flow can return code, else its text.
 */
export function buildFlowFromFlows(name: string, chosen: readonly ChosenFlow[]): FlowGraph {
  const base = turnRoundFlowEngine.extractConfigFile(createBlankTurnAwareFlow(name));
  const steps = chosen.map((flow, at) => ({
    flow, at, n: String(at + 1), code: flow.config !== undefined && returnKindOk(flow.config, 'Code'),
  }));
  const entry = base.inputs[0];
  const connections = steps.flatMap(({ n }, at): FlowConnectionDef[] => {
    const before = steps[at - 1];
    if (before === undefined) return entry === undefined ? [] : [wire(n, entry.node_id, CANONICAL_PORTS.INPUT_OUT, stepNodeId(n), CANONICAL_PORTS.HARNESS_IN_WORKSPACE)];
    return [before.code
      ? wire(n, stepNodeId(before.n), CANONICAL_PORTS.HARNESS_OUT_WORKSPACE, stepNodeId(n), CANONICAL_PORTS.HARNESS_IN_WORKSPACE)
      : wire(n, stepNodeId(before.n), CANONICAL_PORTS.HARNESS_OUT_TEXT, stepNodeId(n), CANONICAL_PORTS.HARNESS_IN_PROMPT)];
  });
  return turnRoundFlowEngine.compileConfigToGraph({
    ...base,
    turns: steps.map(({ flow, at, n, code }): FlowTurnDef => ({
      id: `turn_${n}`, order_index: at + 1, title: `${n} ${trimStepText(flow.name)}`.slice(0, STEP_NAME_MAX_CHARS).trim(), description: '',
      ...(code ? { output_kind: 'Code' } : {}),
    })),
    subflow_nodes: steps.map(({ flow, at, n, code }): FlowSubFlowBindingDef => ({
      node_id: stepNodeId(n), label: trimStepText(flow.name) || flow.id, flow_id: flow.id, output_kind: code ? 'Code' : 'Any',
      turn_id: `turn_${n}`, position: { x: 360 + at * STEP_GAP, y: 120 },
    })),
    connections,
    end_node: { ...base.end_node, position: { x: 360 + steps.length * STEP_GAP, y: 120 } },
  });
}

export interface FromFlowsWizardModalProps {
  readonly flows: readonly FlowSummary[];
  /** The name typed in New flow; empty for the default name. */
  readonly flowName: string;
  /** Reads a flow's file, to know whether it can return code; `undefined` when it cannot be read. */
  readonly loadConfig: (flowId: FlowId) => Promise<FlowConfigFile | undefined>;
  readonly onBack: () => void;
  readonly onCreate: (graph: FlowGraph) => void | Promise<void>;
}

export function FromFlowsWizardModal(props: FromFlowsWizardModalProps): ReactElement {
  const { flows, flowName, loadConfig, onBack, onCreate } = props;
  const { locale, t } = useI18n();
  const [chosen, setChosen] = useState<readonly FlowId[]>([]);
  const [isCreating, setIsCreating] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);
  const choices = useMemo<readonly FlowChoice[]>(
    () => flows.filter((flow) => flow.archived_at_utc_ms == null).map((flow) => {
      const at = chosen.indexOf(flow.id);
      return { id: flow.id, name: trimStepText(flow.name) || flow.id, order: at < 0 ? null : at + 1 };
    }),
    [chosen, flows],
  );

  const create = async (): Promise<void> => {
    setIsCreating(true);
    setError(null);
    try {
      const picked = await Promise.all(chosen.map(async (id): Promise<ChosenFlow> => ({
        id, name: choices.find((choice) => choice.id === id)?.name ?? id, config: await loadConfig(id).catch(() => undefined),
      })));
      await onCreate(buildFlowFromFlows(flowName, picked));
    } catch (err: unknown) {
      setError(err instanceof Error && err.message.trim().length > 0 ? err.message : t('fromFlows.failed'));
    } finally {
      setIsCreating(false);
    }
  };

  return (
    <Dialog open onOpenChange={(open): void => { if (!open && !isCreating) onBack(); }}>
      <DialogContent testId="from-flows-wizard" className="max-w-xl">
        <DialogHeader>
          <DialogTitle>{t('fromFlows.title')}</DialogTitle>
          <DialogDescription>{t('fromFlows.description')}</DialogDescription>
        </DialogHeader>
        <div className="flex min-h-0 flex-col gap-3 px-5 py-4">
          {error !== null ? <ErrorBanner title={t('fromFlows.failedTitle')} messages={[error]} onDismiss={(): void => { setError(null); }} testId="from-flows-error" /> : null}
          <FlowChoiceList choices={choices} testId="from-flows-choice"
            onChoose={(id): void => { setChosen((prev) => (prev.includes(id) ? prev.filter((each) => each !== id) : [...prev, id])); }} />
        </div>
        <DialogFooter>
          <span data-testid="from-flows-count" className="mr-auto text-xs tabular-nums text-muted-foreground">{t('fromFlows.chosen', { n: formatNumber(chosen.length, locale) })}</span>
          <Button variant="ghost" size="sm" disabled={isCreating} onClick={onBack}>{t('fromFlows.back')}</Button>
          <Button variant="primary" size="sm" testId="from-flows-create" disabled={isCreating || chosen.length === 0} onClick={(): void => { void create(); }}>
            {t(isCreating ? 'fromFlows.making' : 'fromFlows.make')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
