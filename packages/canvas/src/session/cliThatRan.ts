import type { AgentProfile, HarnessOverview, InvocationRecord, Session, SessionTurn } from '@prometheon/contracts';
import { snapshotHarnessId } from './subagents/askedForSeveral';

/** The CLI a node's run went to when the launch sent it to another than its agent's own. */
export interface CliThatRan {
  /** The CLI's name ("Codex"). */
  readonly name: string;
  /** The agent is a CLI itself ("Claude Code"): it then goes by the CLI that ran. */
  readonly agentIsTheCli: boolean;
  /** The model the change named; `''`: none (the CLI's own default, never the agent's old model). */
  readonly model: string;
}

/**
 * The node an agent's work in a step ran as: its run's record, else the launch's one binding of
 * that agent to that step. Pure.
 */
export function stepAgentNodeId(
  session: Pick<Session, 'launch_snapshot'>,
  turn: Pick<SessionTurn, 'step_id'>,
  agentId: string | null,
  record: Pick<InvocationRecord, 'node_id'> | null,
): string | null {
  if (record !== null) return record.node_id;
  if (agentId === null) return null;
  const stepId = turn.step_id ?? null;
  const bound = (session.launch_snapshot?.flow.agents ?? [])
    .filter((b) => b.agent_id === agentId && (stepId === null || b.turn_id === stepId));
  return bound.length === 1 ? (bound[0]?.node_id ?? null) : null;
}

/** A CLI's name: its own agent's ("Claude Code"), else the roster's, else its id. Pure. */
export function cliName(harnessId: string, agents: readonly AgentProfile[], harnesses: readonly HarnessOverview[]): string {
  const own = agents.find((a) => a.ui_meta?.backing_kind === 'CliHarnessClass' && a.runtime.runtime_kind === 'cli_harness' && a.runtime.provider === harnessId);
  return own?.name ?? harnesses.find((h) => h.descriptor.harness_id === harnessId)?.descriptor.display_name ?? harnessId;
}

/**
 * The CLI the node's run went to, when a session's or the flow node's change sent it to another
 * than its agent's own (#37: "Claude Code" sent to Codex); `null` when it kept its own. Pure.
 */
export function cliThatRan(
  session: Pick<Session, 'launch_snapshot'>,
  nodeId: string | null,
  agentId: string | null,
  agents: readonly AgentProfile[],
  harnesses: readonly HarnessOverview[],
): CliThatRan | null {
  const ran = snapshotHarnessId(session.launch_snapshot ?? null, nodeId, agents);
  if (ran === null) return null;
  const profile = agents.find((a) => a.id === agentId);
  const own = profile?.runtime.runtime_kind === 'cli_harness' ? profile.runtime.provider : null;
  if (own === null || ran === own) return null;
  const snapshot = session.launch_snapshot ?? null;
  const model = snapshot?.node_overrides?.find((o) => o.node_id === nodeId)?.changes.model
    ?? snapshot?.flow.agents.find((a) => a.node_id === nodeId)?.overrides?.model
    ?? '';
  return { name: cliName(ran, agents, harnesses), agentIsTheCli: profile?.ui_meta?.backing_kind === 'CliHarnessClass', model };
}
