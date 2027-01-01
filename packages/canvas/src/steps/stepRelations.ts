import type {
  EdgeInteraction,
  EdgeKind,
  FlowConfigFile,
  FlowEdge,
  FlowNode,
  FlowTalkLineDef,
  FlowTurnDef,
  HandoffMode,
  OutputKind,
  Session,
  SessionTurn,
  StepInputDef,
  TalkDirection,
} from '@prometheon/contracts';
import { isFlowNodeDisabled } from '@prometheon/domain';

/**
 * A step's neighbourhood in one shape for both places that change it: the flow as a session
 * launched it (`FlowConfigFile`) and the flow editor's graph (`FlowNode` / `FlowEdge`). The rules
 * that say which handoff or talk line may be added are the daemon's (`step_edit.rs`), so the
 * editor offers only what the daemon would take.
 */
export interface StepWorldStep {
  readonly id: string;
  readonly title: string;
  readonly order: number;
  readonly outputName: string | null;
  readonly outputKind: OutputKind | null;
  /** Once per card rather than once: such a step holds no conversation. */
  readonly perCard: boolean;
}

export interface StepWorldNode {
  readonly id: string;
  readonly label: string;
  /** The steps it works in: its own first, then those of its other tasks. */
  readonly stepIds: readonly string[];
  readonly isAgent: boolean;
  /** Switched off in the flow: it takes no part in a conversation. */
  readonly enabled: boolean;
  /** A loop: a step with one holds no conversation. */
  readonly isLoop: boolean;
  /** The start or an input: what the session was given. */
  readonly isEntry: boolean;
  /** The start: it hands over what the session was asked (`FLOW_INPUT_SOURCE`). */
  readonly isStart: boolean;
  /** The end, or a node that takes no handoff. */
  readonly takesHandoff: boolean;
  readonly agentId: string | null;
  /** The peers it may ask by name (the editor's "Can talk"), as written on the node. */
  readonly askNames: readonly string[];
}

export interface StepWorldLink {
  readonly id: string;
  readonly from: string;
  readonly to: string;
  readonly mode: HandoffMode | null;
  /** A talk line drawn as an edge, or a loop's way back: not a handoff. */
  readonly handoff: boolean;
  readonly kind: 'handoff' | 'conversation' | 'back';
}

export interface StepWorldTalk {
  readonly id: string;
  readonly a: string;
  readonly b: string;
  readonly direction: TalkDirection;
  readonly stepId: string | null;
  /** Off for every step, or for the steps listed; on in `onInSteps` either way. */
  readonly enabled: boolean;
  readonly offInSteps: readonly string[];
  readonly onInSteps: readonly string[];
}

export interface StepWorld {
  readonly steps: readonly StepWorldStep[];
  readonly nodes: readonly StepWorldNode[];
  readonly links: readonly StepWorldLink[];
  readonly talks: readonly StepWorldTalk[];
}

const stepOf = (s: FlowTurnDef): StepWorldStep => ({
  id: s.id,
  title: s.title,
  order: s.order_index,
  outputName: s.output_name ?? null,
  outputKind: s.output_kind ?? null,
  perCard: s.step_mode === 'per_card_loop',
});

const stepsOfNode = (own: string | null | undefined, tasks: readonly { readonly turn_id: string }[] | null | undefined): string[] => {
  const ids = own === null || own === undefined ? [] : [own];
  for (const task of tasks ?? []) if (!ids.includes(task.turn_id)) ids.push(task.turn_id);
  return ids;
};

const talkOf = (line: FlowTalkLineDef): StepWorldTalk => ({
  id: line.id,
  a: line.from_node,
  b: line.to_node,
  direction: line.direction ?? 'two_way',
  stepId: line.turn_id ?? null,
  enabled: line.enabled !== false,
  offInSteps: (line.step_overrides ?? []).filter((o) => o.enabled === false).map((o) => o.turn_id),
  onInSteps: (line.step_overrides ?? []).filter((o) => o.enabled === true).map((o) => o.turn_id),
});

/** Whether `talk` lets its agents talk in `stepId` (`talks_in` in the daemon). */
const talksIn = (talk: StepWorldTalk, stepId: string): boolean =>
  (talk.stepId === null || talk.stepId === stepId) &&
  (talk.onInSteps.includes(stepId) || (talk.enabled && !talk.offInSteps.includes(stepId)));

function linkOf(
  id: string,
  from: string,
  to: string,
  kind: EdgeKind,
  interaction: EdgeInteraction | null | undefined,
  mode: HandoffMode | null | undefined,
): StepWorldLink {
  // A next-round edge hands over to the round after, not to a later step: it is no handoff here.
  const shape = interaction === 'Conversation' ? 'conversation' : kind === 'LoopBack' || interaction === 'NextRound' ? 'back' : 'handoff';
  return { id, from, to, mode: mode ?? null, handoff: shape === 'handoff', kind: shape };
}

const namesOf = (names: readonly string[] | null | undefined): string[] =>
  (names ?? []).map((n) => n.trim()).filter((n) => n.length > 0);

/** The neighbourhood model of a flow as a session launched it. */
export function worldFromConfig(flow: FlowConfigFile): StepWorld {
  const nodes: StepWorldNode[] = [
    { id: flow.start_node.node_id, label: flow.start_node.label, stepIds: [], isAgent: false, enabled: true, isLoop: false, isEntry: true, isStart: true, takesHandoff: false, agentId: null, askNames: [] },
    { id: flow.end_node.node_id, label: flow.end_node.label, stepIds: [], isAgent: false, enabled: true, isLoop: false, isEntry: false, isStart: false, takesHandoff: false, agentId: null, askNames: [] },
  ];
  for (const input of flow.inputs) {
    nodes.push({ id: input.node_id, label: input.label, stepIds: stepsOfNode(input.turn_id, null), isAgent: false, enabled: true, isLoop: false, isEntry: true, isStart: false, takesHandoff: false, agentId: null, askNames: [] });
  }
  for (const agent of flow.agents) {
    nodes.push({
      id: agent.node_id, label: agent.label, stepIds: stepsOfNode(agent.turn_id, agent.turn_tasks), isAgent: true, isLoop: false, isEntry: false, isStart: false,
      // As the engine reads it (`is_disabled`): off on the node, in its changes, or in its agent's.
      enabled: agent.enabled !== false && agent.override_patch?.enabled !== false && agent.overrides?.enabled !== false,
      takesHandoff: true, agentId: agent.agent_id ?? null, askNames: namesOf(agent.consult_agent_names),
    });
  }
  const loops = new Set(flow.loops.map((l) => l.node_id));
  const others = [...flow.loops, ...(flow.routers ?? []), ...(flow.code_nodes ?? []), ...(flow.subflow_nodes ?? [])];
  for (const node of others) {
    nodes.push({ id: node.node_id, label: node.label, stepIds: stepsOfNode(node.turn_id, null), isAgent: false, enabled: true, isLoop: loops.has(node.node_id), isEntry: false, isStart: false, takesHandoff: true, agentId: null, askNames: [] });
  }
  return {
    steps: flow.turns.map(stepOf),
    nodes,
    links: flow.connections.map((c) => linkOf(c.id, c.from_node, c.to_node, c.kind, c.interaction, c.handoff_mode)),
    talks: (flow.talk_lines ?? []).map(talkOf),
  };
}

/** The neighbourhood model of the flow editor's graph. */
export function worldFromGraph(input: {
  readonly steps: readonly FlowTurnDef[];
  readonly nodes: readonly FlowNode[];
  readonly edges: readonly FlowEdge[];
  readonly talkLines: readonly FlowTalkLineDef[];
}): StepWorld {
  return {
    steps: input.steps.map(stepOf),
    nodes: input.nodes.map((n) => {
      const entry = 'Start' in n.kind || 'Input' in n.kind;
      return {
        id: n.id,
        label: n.label,
        stepIds: stepsOfNode(n.ui_meta?.turn_id, n.ui_meta?.turn_tasks),
        isAgent: 'Agent' in n.kind,
        enabled: !isFlowNodeDisabled(n),
        isLoop: 'LoopController' in n.kind,
        isEntry: entry,
        isStart: 'Start' in n.kind,
        takesHandoff: !entry && !('End' in n.kind),
        agentId: n.kind.Agent?.agent_id ?? null,
        askNames: namesOf(n.ui_meta?.consult_agent_names),
      };
    }),
    links: input.edges.map((e) => linkOf(e.id, e.source_node, e.target_node, e.kind, e.interaction, e.handoff_mode)),
    talks: input.talkLines.map(talkOf),
  };
}

export interface StepLinkRow {
  readonly id: string;
  readonly from: StepWorldNode;
  readonly to: StepWorldNode;
  /** The other end's step; null for what the session was given. */
  readonly otherStep: StepWorldStep | null;
  /** How the handoff hands over, as the prompt composer reads it. */
  readonly mode: ShownHandoffMode;
}

/** The ways a handoff hands over that a person tells apart: older `full` and `data_only` pass the output through. */
export type ShownHandoffMode = 'brief' | 'pass_through' | 'summary' | 'workspace_only';

export function shownHandoffMode(mode: HandoffMode | null): ShownHandoffMode {
  switch (mode) {
    case null:
    case 'brief':
      return 'brief';
    case 'pass_through':
    case 'full':
    case 'data_only':
      return 'pass_through';
    case 'summary':
      return 'summary';
    case 'workspace_only':
      return 'workspace_only';
    default:
      return mode satisfies never;
  }
}

export interface StepTalkRow {
  readonly id: string;
  readonly a: StepWorldNode;
  readonly b: StepWorldNode;
  readonly direction: TalkDirection;
  /** `a` may ask `b` by name (written on `a`), not along a talk line of the flow. */
  readonly named: boolean;
}

export interface StepRelations {
  readonly step: StepWorldStep;
  readonly members: readonly StepWorldNode[];
  readonly incoming: readonly StepLinkRow[];
  readonly outgoing: readonly StepLinkRow[];
  readonly talks: readonly StepTalkRow[];
  /** The steps that feed it and those it feeds, in order, once each. */
  readonly feedsFrom: readonly StepWorldStep[];
  readonly feedsTo: readonly StepWorldStep[];
  /** What a new handoff into the step may come from: what the session was given, or an earlier step's node. */
  readonly candidatesIn: readonly StepWorldNode[];
  /** What a new handoff out of the step may go to: a later step's node. */
  readonly candidatesOut: readonly StepWorldNode[];
}

const firstStep = (world: StepWorld, node: StepWorldNode): StepWorldStep | null => {
  let best: StepWorldStep | null = null;
  for (const id of node.stepIds) {
    const step = world.steps.find((s) => s.id === id);
    if (step !== undefined && (best === null || step.order < best.order)) best = step;
  }
  return best;
};

const uniqueSteps = (steps: readonly (StepWorldStep | null)[]): StepWorldStep[] => {
  const out: StepWorldStep[] = [];
  for (const step of steps) if (step !== null && !out.some((s) => s.id === step.id)) out.push(step);
  return out.sort((a, b) => a.order - b.order);
};

/** The step `stepId`'s handoffs, talk lines and the nodes new ones may join; null when no such step. */
export function stepRelations(world: StepWorld, stepId: string): StepRelations | null {
  const step = world.steps.find((s) => s.id === stepId);
  if (step === undefined) return null;
  const byId = new Map(world.nodes.map((n) => [n.id, n]));
  const inStep = (id: string): boolean => byId.get(id)?.stepIds.includes(stepId) === true;
  const members = world.nodes.filter((n) => n.stepIds.includes(stepId));
  const incoming: StepLinkRow[] = [];
  const outgoing: StepLinkRow[] = [];
  for (const link of world.links) {
    const from = byId.get(link.from);
    const to = byId.get(link.to);
    if (!link.handoff || from === undefined || to === undefined || inStep(link.from) === inStep(link.to)) continue;
    const mode = shownHandoffMode(link.mode);
    if (inStep(link.to)) incoming.push({ id: link.id, from, to, otherStep: firstStep(world, from), mode });
    else outgoing.push({ id: link.id, from, to, otherStep: firstStep(world, to), mode });
  }
  const talks: StepTalkRow[] = [];
  const joined = (a: string, b: string): boolean => talks.some((t) => (t.a.id === a && t.b.id === b) || (t.a.id === b && t.b.id === a));
  for (const talk of world.talks) {
    const a = byId.get(talk.a);
    const b = byId.get(talk.b);
    if (a === undefined || b === undefined || !inStep(talk.a) || !inStep(talk.b) || talk.a === talk.b) continue;
    if (!talksIn(talk, stepId)) continue;
    talks.push({ id: talk.id, a, b, direction: talk.direction, named: false });
  }
  for (const link of world.links) {
    const a = byId.get(link.from);
    const b = byId.get(link.to);
    if (link.handoff || a === undefined || b === undefined || link.from === link.to || !inStep(link.from) || !inStep(link.to)) continue;
    if (link.kind === 'conversation' && !joined(a.id, b.id)) talks.push({ id: link.id, a, b, direction: 'two_way', named: false });
  }
  const agentsHere = members.filter((m) => m.isAgent);
  for (const asker of agentsHere) {
    for (const name of asker.askNames) {
      const lower = name.toLowerCase();
      const peer = agentsHere.find((m) => m.id !== asker.id && (m.label.trim().toLowerCase() === lower || m.agentId?.toLowerCase() === lower));
      if (peer !== undefined && !joined(asker.id, peer.id)) {
        talks.push({ id: `named:${asker.id}:${peer.id}`, a: asker, b: peer, direction: 'one_way', named: true });
      }
    }
  }
  const order = (n: StepWorldNode): number | null => firstStep(world, n)?.order ?? null;
  const candidatesIn = world.nodes.filter((n) => {
    if (inStep(n.id)) return false;
    if (n.isEntry) return true;
    const o = order(n);
    return o !== null && o < step.order;
  });
  const candidatesOut = world.nodes.filter((n) => {
    if (inStep(n.id) || !n.takesHandoff) return false;
    const o = order(n);
    return o !== null && o > step.order;
  });
  return {
    step,
    members,
    incoming,
    outgoing,
    talks,
    feedsFrom: uniqueSteps(incoming.map((r) => r.otherStep)),
    feedsTo: uniqueSteps(outgoing.map((r) => r.otherStep)),
    candidatesIn,
    candidatesOut,
  };
}

/**
 * Whether the step holds a conversation when it asks for talking turns (`can_converse` in the
 * daemon): it runs once, no loop is among its nodes, and a talk line or a talk edge joins two of
 * its agents. A name an agent may ask is no talk line.
 */
export function canConverse(relations: StepRelations): boolean {
  if (relations.step.perCard || relations.members.some((m) => m.isLoop)) return false;
  const speakers = new Set<string>();
  // The step's own agents that are on, as the engine counts its speakers.
  for (const talk of relations.talks) {
    if (talk.named || !talk.a.isAgent || !talk.b.isAgent || !talk.a.enabled || !talk.b.enabled) continue;
    speakers.add(talk.a.id);
    speakers.add(talk.b.id);
  }
  return speakers.size >= 2;
}

/** Why a new handoff may not be; the words are `stepRelations.refused.<reason>`. */
export type LinkRefusal = 'not_across' | 'not_earlier' | 'not_later' | 'duplicate' | 'target_started';
export type TalkRefusal = 'not_two_agents' | 'duplicate';

/**
 * Whether a handoff from `from` to `to` may be added to the step, by the daemon's rules: it joins
 * the step with another, into the step only from what the session was given or an earlier step,
 * out of it only to a later step, once, and (in a session) never into a step that has started.
 */
export function checkLinkAdd(
  relations: StepRelations,
  world: StepWorld,
  from: string,
  to: string,
  startedStepIds: ReadonlySet<string> = new Set(),
): LinkRefusal | null {
  const memberIds = new Set(relations.members.map((m) => m.id));
  if (memberIds.has(from) === memberIds.has(to)) return 'not_across';
  if (memberIds.has(to) && !relations.candidatesIn.some((n) => n.id === from)) return 'not_earlier';
  if (memberIds.has(from)) {
    const target = relations.candidatesOut.find((n) => n.id === to);
    if (target === undefined) return 'not_later';
    if (target.stepIds.some((id) => id !== relations.step.id && startedStepIds.has(id))) return 'target_started';
  }
  if (world.links.some((l) => l.handoff && l.from === from && l.to === to)) return 'duplicate';
  return null;
}

/** Whether a talk line between `a` and `b` may be added: two different agents of the step, not joined yet. */
export function checkTalkAdd(relations: StepRelations, a: string, b: string): TalkRefusal | null {
  const agent = (id: string): boolean => relations.members.some((m) => m.id === id && m.isAgent);
  if (a === b || !agent(a) || !agent(b)) return 'not_two_agents';
  if (relations.talks.some((t) => (t.a.id === a && t.b.id === b) || (t.a.id === b && t.b.id === a))) return 'duplicate';
  return null;
}

/** Why a step of a session may not change now; the words are `stepPanel.locked.<reason>`. */
export type SessionStepLock = 'session_ended' | 'skipped' | 'running' | 'waits_for_you' | 'finished' | 'started' | 'ran_earlier';

/** What of a session turn says whether it may change. */
export interface StepLockTurn {
  readonly status: SessionTurn['status'];
  readonly started_at_utc_ms?: number | null | undefined;
  readonly outputs: readonly unknown[];
  readonly agents: readonly Pick<SessionTurn['agents'][number], 'duration_ms' | 'tokens'>[];
}

/** Whether no run of the turn got going: its attempt failed first (a CLI missing, a check at start). */
const neverRan = (turn: StepLockTurn): boolean =>
  turn.outputs.length === 0 && turn.agents.every((a) => a.duration_ms === 0 && a.tokens.input_tokens === 0 && a.tokens.output_tokens === 0);

/** The daemon's `step_lock`: only a step that has not started, in a session that has not ended, changes. */
/** What of a session says whether its steps may change. */
export interface StepLockSession {
  readonly status: Session['status'];
  readonly current_round: number;
  /** The flow as launched, and the repeat the start chose in place of the flow's: a session repeats with either. */
  readonly launch_snapshot?: { readonly flow: Pick<FlowConfigFile, 'repeat'>; readonly repeat?: FlowConfigFile['repeat'] } | null | undefined;
}

export function sessionStepLock(session: StepLockSession, turn: StepLockTurn): SessionStepLock | null {
  switch (session.status) {
    case 'Completed':
    case 'Stopped':
    case 'StoppedAtLimit':
    case 'Cancelled':
      return 'session_ended';
    case 'Running':
    case 'NeedsYou':
    case 'Pausing':
    case 'Paused':
    case 'BetweenRounds':
    case 'Failed':
    case 'BlockedNeedsYou':
      break;
    default:
      session.status satisfies never;
  }
  // A new round of a repeating session sets its steps back to pending: one that ran in an
  // earlier round stays as it ran. Elsewhere the turn's own status and start say it.
  const repeats = (session.launch_snapshot?.repeat ?? session.launch_snapshot?.flow.repeat ?? null) !== null;
  const earlier: SessionStepLock | null = repeats && session.current_round > 1 ? 'ran_earlier' : null;
  switch (turn.status) {
    case 'Skipped':
      return 'skipped';
    case 'Running':
      return 'running';
    case 'WaitingForYou':
      return 'waits_for_you';
    case 'Done':
      return 'finished';
    case 'Failed':
      // An attempt that failed before any of its runs got going may still change.
      return neverRan(turn) ? earlier : 'finished';
    case 'Pending':
      return earlier ?? (turn.started_at_utc_ms === null || turn.started_at_utc_ms === undefined ? null : 'started');
    default:
      return turn.status satisfies never;
  }
}

/** How the step takes what comes from `source`: whole unless its `inputs` narrow it. */
export type InputTake = 'whole' | 'selected_fields' | 'none';

export function inputTakeOf(inputs: readonly StepInputDef[] | null | undefined, source: string): { readonly take: InputTake; readonly fields: readonly string[] } {
  const entry = inputs?.find((i) => i.source === source);
  if (entry === undefined) return { take: 'whole', fields: [] };
  return { take: entry.mode, fields: entry.mode === 'selected_fields' ? entry.fields : [] };
}

/** `inputs` with `source` taken as `take`, in its place when it had one; a whole take drops the entry. */
export function withInputTake(
  inputs: readonly StepInputDef[] | null | undefined,
  source: string,
  take: InputTake,
  fields: readonly string[] = [],
): StepInputDef[] {
  const all = inputs ?? [];
  const at = all.findIndex((i) => i.source === source);
  const put = (entry: StepInputDef | null): StepInputDef[] => {
    const rest = all.filter((i) => i.source !== source);
    if (entry === null) return rest;
    if (at < 0) return [...rest, entry];
    return [...all.slice(0, at), entry, ...all.slice(at + 1)];
  };
  switch (take) {
    case 'whole':
      return put(null);
    case 'none':
      return put({ mode: 'none', source });
    case 'selected_fields':
      return put({ mode: 'selected_fields', source, fields: fields.map((f) => f.trim()).filter((f) => f.length > 0) });
    default:
      return take satisfies never;
  }
}
