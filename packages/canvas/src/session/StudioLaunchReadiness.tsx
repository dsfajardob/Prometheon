import type { ReactElement } from 'react';
import { ASSET_WAYS } from '@prometheon/contracts';
import type {
  AgentProfile,
  AssetWay,
  AutoDisabledNode,
  CreateSessionRequest,
  FlowGraph,
  FlowNode,
  SessionPreflightCheck,
  SessionPreflightReport,
} from '@prometheon/contracts';
import { useAgentRosterStore } from '@prometheon/domain';
import { Field, FieldDescription, FieldLabel, Input, SectionHeading, getLocale, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** The start fails: with the values given, none of the agents a step would use can run. */
const ROUTED_ONLY_DISABLED = 'routed_only_disabled';
/** A node the start turned off is reached, and the session runs without it. */
const AUTO_DISABLED_PREFIX = 'node_auto_disabled:';

/** The ways as the agent card names them. */
const wayLabel = (way: AssetWay): string => tr(`agentCard.way.${way}.long`);

type GivenValues = { [key in string]: string };

/** The fields of a value a flow takes, in words: a name the flow gave in code reads as a question. */
const takeLabel = (name: string): string => (name === 'way' ? tr('studioLaunch.way') : name);

/** The checks this block says in its own words, so the dialog does not repeat them as alerts. */
export function isStartAvailabilityCheck(check: SessionPreflightCheck): boolean {
  return check.id === ROUTED_ONLY_DISABLED || check.id.startsWith(AUTO_DISABLED_PREFIX);
}

/** `given` with `name` set to `value`. An empty value is left out; nothing given is `null`. */
function withGivenValue(given: CreateSessionRequest['given_values'], name: string, value: string): GivenValues | null {
  const next: GivenValues = Object.fromEntries(Object.entries(given ?? {}).filter(([key]) => key !== name));
  if (value.length > 0) next[name] = value;
  return Object.keys(next).length > 0 ? next : null;
}

/** How deep flows inside flows go (the daemon's `MAX_CHILD_DEPTH`). */
const MAX_NESTED_DEPTH = 3;

interface WorkerRow {
  /** The node's id in the top flow; `<flow id>/<node id>` in a flow inside it. */
  readonly key: string;
  readonly node: FlowNode;
  /** The name of the flow inside that holds it; `null` in the top flow. */
  readonly within: string | null;
  readonly provider: string | null;
  readonly ways: readonly AssetWay[];
  readonly off: AutoDisabledNode | undefined;
}

/**
 * The asset workers of `flow` and of the flows it runs inside (each flow once, however many steps
 * run it), and every node the start turns off, with the CLI each runs on: this session's change
 * (top flow only), else the flow's, else the agent's own.
 */
function workerRows(
  flow: FlowGraph,
  flows: readonly FlowGraph[],
  agents: readonly AgentProfile[],
  choices: CreateSessionRequest,
  autoOff: readonly AutoDisabledNode[],
): WorkerRow[] {
  const rowsOf = (graph: FlowGraph, within: string | null): WorkerRow[] =>
    graph.nodes.flatMap((node) => {
      const off = within === null ? autoOff.find((a) => a.node_id === node.id) : undefined;
      const agentNode = 'Agent' in node.kind ? node.kind.Agent : null;
      const runtime = agents.find((a) => a.id === agentNode?.agent_id)?.runtime;
      const cli = runtime?.runtime_kind === 'cli_harness' ? runtime : null;
      const worker = cli?.asset_worker ?? null;
      if (worker === null && off === undefined) return [];
      const session = within === null ? choices.node_overrides?.find((o) => o.node_id === node.id)?.changes.provider : undefined;
      const provider = session ?? node.ui_meta?.override_patch?.provider ?? agentNode?.overrides?.provider ?? cli?.provider ?? null;
      const ways = ASSET_WAYS.filter((way) => worker?.ways.includes(way) === true);
      const key = within === null ? node.id : `${graph.id}/${node.id}`;
      return [{ key, node, within, provider, ways, off }];
    });
  const rows = rowsOf(flow, null);
  const seen = new Set<string>([flow.id]);
  let level: readonly FlowGraph[] = [flow];
  for (let depth = 1; depth <= MAX_NESTED_DEPTH && level.length > 0; depth += 1) {
    const next: FlowGraph[] = [];
    for (const graph of level) {
      for (const node of graph.nodes) {
        const step = 'SubFlow' in node.kind ? node.kind.SubFlow : null;
        if (step === null || seen.has(step.flow_id)) continue;
        seen.add(step.flow_id);
        const inner = flows.find((f) => f.id === step.flow_id);
        if (inner === undefined) continue;
        rows.push(...rowsOf(inner, inner.name));
        next.push(inner);
      }
    }
    level = next;
  }
  return rows;
}

const sentence = (summary: string, remediation: string | null | undefined): string =>
  remediation != null && remediation.length > 0 ? `${summary} ${remediation}` : summary;

/**
 * What a start of `flow` is given and what it can make here: one field per value the flow takes
 * (each change checks the start again), each asset worker of the flow and of the flows inside it
 * with its CLI and ways, the workers this computer cannot run (the session runs without them)
 * and the steps that would reach only those.
 */
export function StudioLaunchReadiness(props: {
  readonly flow: FlowGraph;
  /** The flows the flow may run inside it, to list their asset makers too. */
  readonly flows: readonly FlowGraph[];
  readonly agents: readonly AgentProfile[];
  readonly choices: CreateSessionRequest;
  readonly report: SessionPreflightReport | null;
  /** `typed`: the value was typed (not cleared), so the caller may wait before checking again. */
  readonly onGivenChange: (given: GivenValues | null, typed: boolean) => void;
}): ReactElement | null {
  const { flow, flows, agents, choices, report, onGivenChange } = props;
  const harnesses = useAgentRosterStore((s) => s.harnesses);
  useI18n();
  const takes = flow.ui_meta?.interface?.takes ?? [];
  const rows = workerRows(flow, flows, agents, choices, report?.auto_disabled_nodes ?? []);
  const blocked = (report?.checks ?? []).filter((c) => c.id === ROUTED_ONLY_DISABLED && c.status === 'Fail');
  if (takes.length === 0 && rows.length === 0 && blocked.length === 0) return null;
  // Never a raw CLI id: the descriptor's name, or Unknown CLI while the list does not know it.
  const cliName = (id: string): string => harnesses.find((h) => h.descriptor.harness_id === id)?.descriptor.display_name ?? tr('studioLaunch.unknownCli');
  return (
    <section data-testid="studio-launch-readiness" className="space-y-3">
      {takes.map((take) => {
        const id = `new-session-given-${take.name}`;
        const hint = take.description != null && take.description.length > 0 ? take.description : null;
        return (
          <Field key={take.name}>
            <FieldLabel htmlFor={id} required={take.required === true}>{takeLabel(take.name)}</FieldLabel>
            <Input
              id={id}
              testId={id}
              value={choices.given_values?.[take.name] ?? ''}
              ariaDescribedBy={hint !== null ? `${id}-hint` : undefined}
              onChange={(event): void => {
                const value = event.target.value;
                onGivenChange(withGivenValue(choices.given_values, take.name, value), value.length > 0);
              }}
            />
            {hint !== null ? <FieldDescription id={`${id}-hint`}>{hint}</FieldDescription> : null}
          </Field>
        );
      })}
      {blocked.map((check) => (
        <p
          key={`${check.id}:${check.step_id ?? ''}`}
          role="status"
          data-testid={`studio-launch-blocked-${check.step_id ?? 'flow'}`}
          className="text-xs text-status-error"
        >
          {sentence(check.summary, check.remediation)}
        </p>
      ))}
      {rows.length > 0 ? (
        <div className="space-y-1.5">
          <SectionHeading title={tr('studioLaunch.makers')} count={rows.length} />
          <ul className="space-y-1.5 text-xs">
            {rows.map(({ key, node, within, provider, ways, off }) => (
              <li key={key} data-testid={`studio-launch-worker-${key}`} className="space-y-0.5">
                <p className="flex min-w-0 flex-wrap items-baseline gap-x-1.5">
                  {within !== null ? <span className="text-muted-foreground">{`${within} ›`}</span> : null}
                  <span className={off !== undefined ? 'text-muted-foreground' : 'font-medium text-foreground'}>{node.label}</span>
                  {provider !== null ? <span className="text-muted-foreground">{cliName(provider)}</span> : null}
                  {ways.length > 0 ? <span className="text-muted-foreground">{`· ${ways.map(wayLabel).join(', ')}`}</span> : null}
                  {off !== undefined ? <span className="text-muted-foreground">{tr('studioLaunch.off')}</span> : null}
                </p>
                {off !== undefined ? (
                  <p data-testid={`studio-launch-off-${node.id}`} className="text-muted-foreground">{sentence(off.summary, off.remediation)}</p>
                ) : null}
              </li>
            ))}
          </ul>
        </div>
      ) : null}
    </section>
  );
}
