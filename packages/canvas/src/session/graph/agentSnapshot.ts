import type {
  AgentOverride,
  AgentProfile,
  FlowAgentBindingDef,
  FlowConfigFile,
  FlowTurnDef,
  HarnessDescriptor,
  InvocationRecord,
  NodeId,
  Session,
  SessionTurn,
  TurnAgentExecution,
} from '@prometheon/contracts';
import { getOutputContractKind } from '@prometheon/contracts';

// What a session froze at launch about one agent of one step, read for the Graph: the flow nodes
// that run it, their two layers of changes (the flow node's own, then the session's), its CLI,
// model and effort, who it may talk with along the flow's talk lines, and the Multi-agent switch.
// Pure: every function reads only what it is given.

/** The flow nodes of `turn`'s step that run `exec`: by agent id, else by label. A node of another step is not one. */
export function bindingsOfExec(session: Session, turn: SessionTurn, exec: TurnAgentExecution): readonly FlowAgentBindingDef[] {
  const stepId = turn.step_id ?? null;
  const agentId = exec.agent_id ?? null;
  return (session.launch_snapshot?.flow.agents ?? []).filter((binding) => {
    if ((binding.turn_id ?? null) !== null && stepId !== null && binding.turn_id !== stepId) return false;
    return agentId !== null && (binding.agent_id ?? null) !== null ? binding.agent_id === agentId : binding.label === exec.agent_name;
  });
}

/**
 * A flow node Multi-agent applies to (decision U3, the daemon's rule): not a gate (any gate role)
 * and not a checker (its declared output is a Verdict: its step's kind for it, else the node's,
 * else its agent's). Pure.
 */
export function isWorkerBinding(binding: FlowAgentBindingDef, agents: readonly AgentProfile[] = []): boolean {
  if ((binding.gate_role ?? null) !== null) return false;
  const stepId = binding.turn_id ?? null;
  const forStep = stepId === null ? null : (binding.turn_tasks?.find((task) => task.turn_id === stepId)?.output_kind ?? null);
  const agent = (binding.agent_id ?? null) === null ? undefined : agents.find((entry) => entry.id === binding.agent_id);
  const declared = forStep ?? binding.output_kind ?? (agent === undefined ? null : getOutputContractKind(agent.output_contract));
  return declared !== 'Verdict';
}

/** The changes to the agent of `nodeIds`, lowest layer first: each flow node's own, then the session's at launch. */
export function overrideLayersOf(session: Session, bindings: readonly FlowAgentBindingDef[]): readonly AgentOverride[] {
  const ids = new Set<NodeId>(bindings.map((binding) => binding.node_id));
  const nodeLayers = bindings.flatMap((binding) => (binding.overrides == null ? [] : [binding.overrides]));
  const sessionLayers = (session.launch_snapshot?.node_overrides ?? []).filter((o) => ids.has(o.node_id)).map((o) => o.changes);
  return [...nodeLayers, ...sessionLayers];
}

/** The value of `key` in the topmost layer that sets it. */
function topValue<K extends keyof AgentOverride>(layers: readonly AgentOverride[], key: K): NonNullable<AgentOverride[K]> | undefined {
  for (let i = layers.length - 1; i >= 0; i -= 1) {
    const value = layers[i]?.[key];
    if (value !== undefined && value !== null) return value;
  }
  return undefined;
}

/** What an agent row says about its agent and its run, beside the name. */
export interface AgentRowFactsData {
  /** The CLI it runs on (`ClaudeCode`); `null` for an agent that runs no CLI known here. */
  readonly provider: string | null;
  /** That CLI's name as people read it ("Claude Code"). */
  readonly cli: string | null;
  readonly model: string | null;
  readonly effort: string | null;
  readonly durationMs: number;
  readonly tokens: number;
  /** How many times it did this step's work; "Try 2" from the second on. */
  readonly tries: number;
  /** Its Multi-agent switch as the session froze it (the session's layer over the flow node's); never on a gate or a checker. */
  readonly multiAgent: boolean;
}

export interface AgentRowFactsInput {
  readonly session: Session;
  readonly turn: SessionTurn;
  readonly exec: TurnAgentExecution;
  readonly profile: AgentProfile | undefined;
  /** CLI names by harness id, from `GET /api/harnesses`. */
  readonly harnessNames: ReadonlyMap<string, string>;
  readonly tries: number;
  /** `false` for an agent that never ran: no time is shown for it. */
  readonly ran: boolean;
}

/** The facts of one agent row: the session's layers first, then the agent's own settings, then what the turn recorded. */
export function agentRowFactsOf(input: AgentRowFactsInput): AgentRowFactsData {
  const { session, turn, exec, profile, harnessNames, tries, ran } = input;
  const bindings = bindingsOfExec(session, turn, exec);
  const layers = overrideLayersOf(session, bindings);
  const worker = bindings.every((binding) => isWorkerBinding(binding, profile === undefined ? [] : [profile]));
  const runtime = profile?.runtime;
  const own = runtime?.runtime_kind === 'cli_harness' ? runtime : undefined;
  const provider = topValue(layers, 'provider') ?? own?.provider ?? null;
  const model = topValue(layers, 'model') ?? (exec.model_label.trim().length > 0 ? exec.model_label : null);
  const effort = topValue(layers, 'effort') ?? own?.effort ?? null;
  return {
    provider,
    cli: provider === null ? null : (harnessNames.get(provider) ?? provider),
    model,
    effort,
    durationMs: ran ? exec.duration_ms : 0,
    tokens: exec.tokens.input_tokens + exec.tokens.output_tokens,
    tries,
    // As the daemon's rule: workers only, sub-agents off wins, and then no line is sent.
    multiAgent: worker && topValue(layers, 'multi_agent') === true && topValue(layers, 'sub_agents') !== false,
  };
}

/** What the read-only Multi-agent line says after "Multi-agent · on" for the CLI the agent runs on. */
export type MultiAgentSentence =
  | { readonly kind: 'asked'; readonly cli: string; readonly quotaHeavy: boolean }
  | { readonly kind: 'none'; readonly cli: string }
  | { readonly kind: 'unknown' };

/** The sentence for `provider`'s descriptor: it adds its own way, it has none, or the CLI is not known here. */
export function multiAgentSentenceOf(descriptor: HarnessDescriptor | undefined): MultiAgentSentence {
  if (descriptor === undefined) return { kind: 'unknown' };
  const way = descriptor.multi_agent;
  if (way == null || way.prompt_line.trim().length === 0) return { kind: 'none', cli: descriptor.display_name };
  return { kind: 'asked', cli: descriptor.display_name, quotaHeavy: way.quota_heavy === true };
}

/** The peer `line` gives `asker` in `step`, as the engine reads it (`flow_engine::resolve_talk_line`); `null`: none. */
function talkPeerOf(line: NonNullable<FlowConfigFile['talk_lines']>[number], step: FlowTurnDef | undefined, asker: NodeId): NodeId | null {
  if (step?.conversations_allowed === false) return null;
  if ((line.turn_id ?? null) !== null && step?.id !== line.turn_id) return null;
  const stepOverride = step === undefined ? undefined : line.step_overrides?.find((o) => o.turn_id === step.id);
  if (!(stepOverride?.enabled ?? line.enabled ?? true)) return null;
  const direction = line.direction ?? 'two_way';
  const forward = asker === line.from_node, backward = asker === line.to_node;
  const peer = (direction === 'one_way' || direction === 'two_way') && forward
    ? line.to_node
    : (direction === 'reverse' || direction === 'two_way') && backward ? line.from_node : null;
  return peer === asker ? null : peer;
}

/**
 * Who `exec` may ask in `turn`, by the names their rows show: the session's own talk lines (the
 * daemon sends `consult_targets` empty), then any target the turn names, each once.
 */
export function canTalkNamesOf(session: Session, turn: SessionTurn, exec: TurnAgentExecution, agents: readonly AgentProfile[]): readonly string[] {
  const flow = session.launch_snapshot?.flow;
  const names: string[] = [];
  const add = (raw: string): void => {
    const name = raw.trim();
    if (name.length > 0 && name !== exec.agent_name && !names.includes(name)) names.push(name);
  };
  if (flow !== undefined) {
    const step = turn.step_id == null ? undefined : flow.turns.find((s) => s.id === turn.step_id);
    const bindingById = new Map<NodeId, FlowAgentBindingDef>(flow.agents.map((b) => [b.node_id, b]));
    for (const binding of bindingsOfExec(session, turn, exec)) {
      for (const line of flow.talk_lines ?? []) {
        const peerId = talkPeerOf(line, step, binding.node_id);
        const peer = peerId === null ? undefined : bindingById.get(peerId);
        if (peer === undefined) continue;
        add(agents.find((agent) => agent.id === peer.agent_id)?.name ?? peer.label);
      }
    }
  }
  for (const target of exec.consult_targets) add(target);
  return names;
}

/** The step's declared output as the spine and the step line write it (`spec · Text`); `null` when it declares none. */
export function stepOutputLabelOf(session: Session, turn: SessionTurn): string | null {
  const step = turn.step_id == null ? undefined : session.launch_snapshot?.flow.turns.find((s) => s.id === turn.step_id);
  const name = step?.output_name?.trim() ?? '';
  const kind = step?.output_kind ?? (turn.output_spec.requirement === 'None' ? null : (turn.output_spec.expected_kind ?? null));
  if (name.length > 0) return kind === null ? name : `${name} · ${kind}`;
  return kind;
}

/**
 * How many times an agent did one piece of this step's work: its work runs in the turn, counted
 * per card and loop round (a round's next run is not a second try), the most of any one.
 */
export function triesOf(invocations: readonly InvocationRecord[], turnId: string, refs: ReadonlySet<string>): number {
  const counts = new Map<string, number>();
  for (const inv of invocations) {
    if (inv.kind === 'consult' || inv.turn_id !== turnId || !(refs.has(inv.node_id) || refs.has(inv.agent_id))) continue;
    const key = `${inv.card_id ?? ''}|${String(inv.iteration)}`;
    counts.set(key, (counts.get(key) ?? 0) + 1);
  }
  return Math.max(0, ...counts.values());
}
