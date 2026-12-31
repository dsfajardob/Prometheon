import { useEffect, useMemo, useState } from 'react';
import type {
  AgentProfile,
  HarnessOverview,
  InvocationDetailResponse,
  InvocationKind,
  PromptPartRecord,
  SessionLaunchSnapshot,
} from '@prometheon/contracts';
import { useAgentRosterStore } from '@prometheon/domain';
import { isWorkerBinding } from '../graph/agentSnapshot';

// Whether a run was asked to use several agents (UIFIX-NODES, R28 2): the line its CLI's way adds
// (`HarnessDescriptor.multi_agent.prompt_line`) is in the prompt the run recorded. A run still going
// has no stored prompt yet (its record is written when it ends), so until then the launch snapshot
// answers with the daemon's rule: the node's switch on, its sub-agents not off, a CLI with a way,
// a work run, a worker (not a gate or a checker).

/** The line the CLI's way adds to a task; `null`: no such CLI, or it has no way. Pure. */
export function multiAgentLine(harnesses: readonly HarnessOverview[], harnessId: string | null): string | null {
  if (harnessId === null) return null;
  const line = harnesses.find((h) => h.descriptor.harness_id === harnessId)?.descriptor.multi_agent?.prompt_line ?? '';
  return line.trim().length > 0 ? line.trim() : null;
}

/** True when the recorded main prompt carries the line: of the run's own CLI, else of any CLI. Pure. */
export function promptAskedForSeveral(
  parts: readonly Pick<PromptPartRecord, 'section' | 'content'>[],
  harnesses: readonly HarnessOverview[],
  harnessId: string | null,
): boolean {
  const own = multiAgentLine(harnesses, harnessId);
  const lines = own !== null
    ? [own]
    : harnesses.map((h) => multiAgentLine(harnesses, h.descriptor.harness_id)).filter((l): l is string => l !== null);
  return lines.length > 0 && parts.some((p) => p.section === 'main' && lines.some((line) => p.content.includes(line)));
}

/** The node's CLI as the launch froze it: the session's change, the flow node's, else its agent's. Pure. */
export function snapshotHarnessId(
  snapshot: SessionLaunchSnapshot | null,
  nodeId: string | null,
  agents: readonly AgentProfile[],
): string | null {
  if (snapshot === null || nodeId === null) return null;
  const binding = snapshot.flow.agents.find((a) => a.node_id === nodeId);
  const session = snapshot.node_overrides?.find((o) => o.node_id === nodeId)?.changes;
  const runtime = agents.find((a) => a.id === binding?.agent_id)?.runtime;
  return session?.provider ?? binding?.overrides?.provider ?? (runtime?.runtime_kind === 'cli_harness' ? runtime.provider : null);
}

/** The daemon's rule on the launch snapshot, for a run whose prompt is not stored yet (workers only). Pure. */
export function snapshotAsksForSeveral(
  snapshot: SessionLaunchSnapshot | null,
  nodeId: string | null,
  kind: InvocationKind | null,
  hasWay: boolean,
  agents: readonly AgentProfile[] = [],
): boolean {
  if (snapshot === null || nodeId === null || kind === 'consult' || !hasWay) return false;
  const binding = snapshot.flow.agents.find((a) => a.node_id === nodeId);
  if (binding !== undefined && !isWorkerBinding(binding, agents)) return false;
  const flow = binding?.overrides;
  const session = snapshot.node_overrides?.find((o) => o.node_id === nodeId)?.changes;
  return (session?.multi_agent ?? flow?.multi_agent) === true && (session?.sub_agents ?? flow?.sub_agents) !== false;
}

export interface AskedForSeveral {
  /** The run was asked to use several agents. */
  readonly asked: boolean;
  /** The run's CLI, when known (for its limits line). */
  readonly harnessId: string | null;
}

interface DetailRead { readonly invocationId: string; readonly detail: InvocationDetailResponse | null }

type LoadDetail = (invocationId: string) => Promise<InvocationDetailResponse>;

/**
 * One read of the inspected run's record for everyone who asks while it is inspected (the drawer
 * and `useAskedForSeveral`): a new inspected run starts afresh, a failed read can be tried again.
 */
export function useSharedInvocationDetail(load: LoadDetail | undefined, inspectedId: string | null): LoadDetail | undefined {
  return useMemo(() => {
    if (load === undefined) return undefined;
    let held: Promise<InvocationDetailResponse> | null = null;
    return (invocationId: string): Promise<InvocationDetailResponse> => {
      if (invocationId !== inspectedId) return load(invocationId);
      if (held !== null) return held;
      const read = load(invocationId);
      held = read;
      read.catch(() => { if (held === read) held = null; });
      return read;
    };
  }, [load, inspectedId]);
}

/** Reads whether one run was asked to use several agents, and its CLI. */
export function useAskedForSeveral(args: {
  readonly invocationId: string | null;
  readonly running: boolean;
  readonly nodeId: string | null;
  readonly kind: InvocationKind | null;
  readonly snapshot: SessionLaunchSnapshot | null;
  readonly loadDetail: ((invocationId: string) => Promise<InvocationDetailResponse>) | undefined;
}): AskedForSeveral {
  const { invocationId, running, nodeId, kind, snapshot, loadDetail } = args;
  const harnesses = useAgentRosterStore((s) => s.harnesses);
  const agents = useAgentRosterStore((s) => s.agents);
  const [read, setRead] = useState<DetailRead | null>(null);
  useEffect(() => {
    if (invocationId === null || running || loadDetail === undefined) return undefined;
    let live = true;
    loadDetail(invocationId).then(
      (detail) => { if (live) setRead({ invocationId, detail }); },
      () => { if (live) setRead({ invocationId, detail: null }); },
    );
    return (): void => { live = false; };
  }, [invocationId, running, loadDetail]);
  if (invocationId === null) return { asked: false, harnessId: null };
  if (running) {
    const harnessId = snapshotHarnessId(snapshot, nodeId, agents);
    return { asked: snapshotAsksForSeveral(snapshot, nodeId, kind, multiAgentLine(harnesses, harnessId) !== null, agents), harnessId };
  }
  const detail = read?.invocationId === invocationId ? read.detail : null;
  const harnessId = detail?.harness_id ?? snapshotHarnessId(snapshot, nodeId, agents);
  return { asked: detail !== null && promptAskedForSeveral(detail.prompt_parts ?? [], harnesses, detail.harness_id ?? null), harnessId };
}
