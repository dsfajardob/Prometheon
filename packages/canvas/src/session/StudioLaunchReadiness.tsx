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
import { Field, FieldDescription, FieldLabel, Input, SectionHeading } from '@prometheon/ui';

/** The start fails: with the values given, a step reaches only nodes that are off. */
const ROUTED_ONLY_DISABLED = 'routed_only_disabled';
/** A node the start turned off is reached, and the session runs without it. */
const AUTO_DISABLED_PREFIX = 'node_auto_disabled:';

/** The ways as the agent form names them. */
const WAY_LABELS: Readonly<Record<AssetWay, string>> = {
  template: 'Templates',
  code: 'Code',
  picture: "Its CLI's picture maker",
  tool: 'A tool from the Library',
  by_hand: 'By hand',
};

type GivenValues = { [key in string]: string };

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

interface WorkerRow {
  readonly node: FlowNode;
  readonly provider: string | null;
  readonly ways: readonly AssetWay[];
  readonly off: AutoDisabledNode | undefined;
}

/**
 * The asset workers of `flow`, and every node the start turns off, with the CLI each runs on:
 * this session's change, else the flow's, else the agent's own.
 */
function workerRows(
  flow: FlowGraph,
  agents: readonly AgentProfile[],
  choices: CreateSessionRequest,
  autoOff: readonly AutoDisabledNode[],
): WorkerRow[] {
  return flow.nodes.flatMap((node) => {
    const off = autoOff.find((a) => a.node_id === node.id);
    const agentNode = 'Agent' in node.kind ? node.kind.Agent : null;
    const runtime = agents.find((a) => a.id === agentNode?.agent_id)?.runtime;
    const cli = runtime?.runtime_kind === 'cli_harness' ? runtime : null;
    const worker = cli?.asset_worker ?? null;
    if (worker === null && off === undefined) return [];
    const session = choices.node_overrides?.find((o) => o.node_id === node.id)?.changes.provider;
    const provider = session ?? node.ui_meta?.override_patch?.provider ?? agentNode?.overrides?.provider ?? cli?.provider ?? null;
    const ways = ASSET_WAYS.filter((way) => worker?.ways.includes(way) === true);
    return [{ node, provider, ways, off }];
  });
}

const sentence = (summary: string, remediation: string | null | undefined): string =>
  remediation != null && remediation.length > 0 ? `${summary} ${remediation}` : summary;

/**
 * What a start of `flow` is given and what it can make here: one field per value the flow takes
 * (each change checks the start again), each asset worker with its CLI and ways, the workers this
 * computer cannot run (the session runs without them) and the steps that would reach only those.
 */
export function StudioLaunchReadiness(props: {
  readonly flow: FlowGraph;
  readonly agents: readonly AgentProfile[];
  readonly choices: CreateSessionRequest;
  readonly report: SessionPreflightReport | null;
  /** `typed`: the value was typed (not cleared), so the caller may wait before checking again. */
  readonly onGivenChange: (given: GivenValues | null, typed: boolean) => void;
}): ReactElement | null {
  const { flow, agents, choices, report, onGivenChange } = props;
  const harnesses = useAgentRosterStore((s) => s.harnesses);
  const takes = flow.ui_meta?.interface?.takes ?? [];
  const rows = workerRows(flow, agents, choices, report?.auto_disabled_nodes ?? []);
  const blocked = (report?.checks ?? []).filter((c) => c.id === ROUTED_ONLY_DISABLED && c.status === 'Fail');
  if (takes.length === 0 && rows.length === 0 && blocked.length === 0) return null;
  const cliName = (id: string): string => harnesses.find((h) => h.descriptor.harness_id === id)?.descriptor.display_name ?? id;
  return (
    <section data-testid="studio-launch-readiness" className="space-y-3">
      {takes.map((take) => {
        const id = `new-session-given-${take.name}`;
        const hint = take.description != null && take.description.length > 0 ? take.description : null;
        return (
          <Field key={take.name}>
            <FieldLabel htmlFor={id} required={take.required === true}>{take.name}</FieldLabel>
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
          <SectionHeading title="Asset makers" count={rows.length} />
          <ul className="space-y-1.5 text-xs">
            {rows.map(({ node, provider, ways, off }) => (
              <li key={node.id} data-testid={`studio-launch-worker-${node.id}`} className="space-y-0.5">
                <p className="flex min-w-0 flex-wrap items-baseline gap-x-1.5">
                  <span className={off !== undefined ? 'text-muted-foreground' : 'font-medium text-foreground'}>{node.label}</span>
                  {provider !== null ? <span className="text-muted-foreground">{cliName(provider)}</span> : null}
                  {ways.length > 0 ? <span className="text-muted-foreground">{`· ${ways.map((way) => WAY_LABELS[way]).join(', ')}`}</span> : null}
                  {off !== undefined ? <span className="text-muted-foreground">· Off on this computer</span> : null}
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
