import { createContext, useContext } from 'react';
import type { Context, ReactElement, ReactNode } from 'react';
import type { AgentProfile, FlowNode, HarnessOverview, MultiAgentWay, OutputKind } from '@prometheon/contracts';
import { getOutputContractKind } from '@prometheon/contracts';
import { Field, FieldLabel, isMessageKey, joinClassNames, part, useI18n } from '@prometheon/ui';

// The node's Multi-agent switch (UIFIX-NODES, R27): one switch and one muted sentence that says
// what is added for the node's CLI, worded from the way `GET /api/harnesses` serves for it
// (`HarnessDescriptor.multi_agent`). A CLI with no way shows the sentence alone. Multi-agent is
// for workers only (decision U3): a gate or a checker draws nothing, and the run adds no line there.

/** The CLIs as the daemon served them, for flow nodes that speak of a CLI by its own name. */
export const NodeHarnessesContext: Context<readonly HarnessOverview[]> = createContext<readonly HarnessOverview[]>([]);

export function NodeHarnessesProvider(props: {
  readonly harnesses: readonly HarnessOverview[];
  readonly children: ReactNode;
}): ReactElement {
  return <NodeHarnessesContext value={props.harnesses}>{props.children}</NodeHarnessesContext>;
}

/** The served CLIs; empty outside a provider (or before they are read). */
export function useNodeHarnesses(): readonly HarnessOverview[] {
  return useContext(NodeHarnessesContext);
}

/**
 * The output a node says it returns: its step's own kind for it, else the node's, else its agent's.
 * `null`: none declared.
 */
export function declaredOutputKind(node: FlowNode, agents: readonly AgentProfile[] = []): OutputKind | null {
  if (!('Agent' in node.kind)) return null;
  const stepId = node.ui_meta?.turn_id ?? null;
  const forStep = stepId === null ? null : (node.ui_meta?.turn_tasks?.find((task) => task.turn_id === stepId)?.output_kind ?? null);
  const agentId = node.kind.Agent.agent_id ?? null;
  const agent = agentId === null ? undefined : agents.find((entry) => entry.id === agentId);
  return forStep ?? node.kind.Agent.required_output ?? (agent === undefined ? null : getOutputContractKind(agent.output_contract));
}

/**
 * Multi-agent is for workers only (decision U3, the daemon's rule in `apply_multi_agent`): not a
 * gate (any gate role) and not a checker (it returns a Verdict). Pure.
 */
export function isMultiAgentWorker(node: FlowNode, agents: readonly AgentProfile[] = []): boolean {
  return (node.ui_meta?.gate_role ?? null) === null && declaredOutputKind(node, agents) !== 'Verdict';
}

/** What the switch can do for one CLI. */
export type MultiAgentAvailability =
  /** No CLI chosen, or not in the served list (not read yet): nothing is shown. */
  | { readonly kind: 'unknown' }
  /** The CLI is known and has no way to be asked for several agents. */
  | { readonly kind: 'none'; readonly harnessId: string; readonly cli: string }
  | { readonly kind: 'way'; readonly harnessId: string; readonly cli: string; readonly way: MultiAgentWay };

/** Reads the CLI's way from the served list. Pure. */
export function multiAgentAvailability(
  harnesses: readonly HarnessOverview[],
  harnessId: string | null | undefined,
): MultiAgentAvailability {
  if (harnessId === null || harnessId === undefined || harnessId.length === 0) return { kind: 'unknown' };
  const descriptor = harnesses.find((entry) => entry.descriptor.harness_id === harnessId)?.descriptor;
  if (descriptor === undefined) return { kind: 'unknown' };
  const cli = descriptor.display_name.trim().length > 0 ? descriptor.display_name : harnessId;
  const way = descriptor.multi_agent ?? null;
  return way === null ? { kind: 'none', harnessId, cli } : { kind: 'way', harnessId, cli, way };
}

export interface MultiAgentControlProps {
  /** The node's CLI. */
  readonly harnessId: string | null | undefined;
  /** The node it belongs to: a gate or a checker draws nothing (`isMultiAgentWorker`). */
  readonly node?: FlowNode | undefined;
  /** The roster, for a node whose output is declared only by its agent. */
  readonly agents?: readonly AgentProfile[] | undefined;
  /** The served CLIs; the provider's when left out. */
  readonly harnesses?: readonly HarnessOverview[] | undefined;
  /** On, as this layer and the ones below resolve it. */
  readonly checked: boolean;
  /** The node's sub-agents are turned off (`sub_agents: false`): the switch cannot apply. */
  readonly subAgentsOff?: boolean | undefined;
  readonly onCheckedChange: (next: boolean) => void;
  /** Unique per mount (the switch's `id`). */
  readonly idBase: string;
  readonly testId?: string | undefined;
  readonly className?: string | undefined;
  /**
   * For a list of nodes (the New session dialog): one checkbox line like its neighbours, the
   * sentence in its title and shown only while on (or when off sub-agents say why it cannot
   * be), and nothing at all for a CLI with no way, so the list does not repeat one sentence.
   */
  readonly compact?: boolean | undefined;
}

/**
 * One switch, "Multi-agent", with one muted sentence for the node's CLI ("Claude Code is asked to
 * split the work between its own sub-agents."); its title quotes the line the run adds. A CLI with
 * no way shows only the sentence ("Pi has no sub-agents of its own."). Off sub-agents disable it,
 * the sentence saying why.
 */
export function MultiAgentControl(props: MultiAgentControlProps): ReactElement | null {
  const { harnessId, checked, subAgentsOff = false, onCheckedChange, idBase, testId = 'multi-agent', className, compact = false } = props;
  const { t } = useI18n();
  const provided = useNodeHarnesses();
  const availability = multiAgentAvailability(props.harnesses ?? provided, harnessId);
  if (availability.kind === 'unknown') return null;
  if (props.node !== undefined && !isMultiAgentWorker(props.node, props.agents)) return null;
  if (availability.kind === 'none') {
    if (compact) return null;
    // A CLI may carry its own sentence (`nodes.multiAgent.none.<harness id>`); the others share one.
    const own = `nodes.multiAgent.none.${availability.harnessId}`;
    return (
      <p data-testid={`${testId}-none`} className={joinClassNames('text-2xs text-muted-foreground', className)}>
        {isMessageKey(own) ? t(own) : t('nodes.multiAgent.none', { cli: availability.cli })}
      </p>
    );
  }
  const { way, cli } = availability;
  const own = `nodes.multiAgent.asks.${availability.harnessId}`;
  const asks = isMessageKey(own) ? t(own) : t('nodes.multiAgent.asks', { cli });
  const sentence = subAgentsOff
    ? t('nodes.multiAgent.subAgentsOff')
    : way.quota_heavy === true ? `${asks} ${t('nodes.multiAgent.quotaHeavy')}` : asks;
  const on = checked && !subAgentsOff;
  const switchId = `${idBase}-switch`;
  const descriptionId = `${idBase}-desc`;
  const addsTitle = t('nodes.multiAgent.addsTitle', { line: way.prompt_line });
  if (compact) {
    const showSentence = on || subAgentsOff;
    return (
      <div className={joinClassNames('text-xs', className)}>
        <label
          title={sentence}
          className={joinClassNames('flex items-center gap-2 text-foreground', subAgentsOff ? 'cursor-not-allowed opacity-50' : 'cursor-pointer')}
        >
          <input
            {...part('checkbox', { state: { checked: on, disabled: subAgentsOff } })}
            id={switchId}
            data-testid={`${testId}-switch`}
            type="checkbox"
            role="switch"
            aria-checked={on}
            aria-describedby={showSentence ? descriptionId : undefined}
            checked={on}
            disabled={subAgentsOff}
            onChange={(event): void => { onCheckedChange(event.currentTarget.checked); }}
            className="size-3.5 accent-primary disabled:cursor-not-allowed"
          />
          <span>{t('nodes.multiAgent.label')}</span>
        </label>
        {showSentence ? (
          <p id={descriptionId} data-testid={`${testId}-sentence`} title={addsTitle} className="pl-5.5 text-2xs leading-4 text-muted-foreground">
            {sentence}
          </p>
        ) : null}
      </div>
    );
  }
  return (
    <Field disabled={subAgentsOff} className={className}>
      <div className="flex items-center justify-between gap-3">
        <FieldLabel htmlFor={switchId}>{t('nodes.multiAgent.label')}</FieldLabel>
        <input
          {...part('switch', { state: { checked: on, disabled: subAgentsOff } })}
          id={switchId}
          data-testid={`${testId}-switch`}
          type="checkbox"
          role="switch"
          aria-checked={on}
          aria-describedby={descriptionId}
          checked={on}
          disabled={subAgentsOff}
          onChange={(event): void => { onCheckedChange(event.currentTarget.checked); }}
          className="size-3.5 shrink-0 cursor-pointer accent-primary focus:ring-ring disabled:cursor-not-allowed disabled:opacity-50"
        />
      </div>
      <p
        id={descriptionId}
        data-testid={`${testId}-sentence`}
        title={addsTitle}
        className="text-2xs leading-4 text-muted-foreground"
      >
        {sentence}
      </p>
    </Field>
  );
}
