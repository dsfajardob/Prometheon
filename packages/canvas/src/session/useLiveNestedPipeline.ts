import { useEffect, useRef, useState } from 'react';
import type { Edge } from '@xyflow/react';
import type {
  FlowConfigFile, FlowId, FlowNode, HandoverRecord, PortSpec, Session, SessionId, SessionPipelineNodeSummary, SessionPipelineResponse, SessionStatus,
} from '@prometheon/contracts';
import { composeExpandedPipeline, turnRoundFlowEngine, useSessionStore } from '@prometheon/domain';
import type { ExpandedPipeline, TurnBoxLayout } from '@prometheon/domain';
import type { SubFlowFrameBox, SubFlowFrameFlowNode, SubFlowFrameNodeProps } from '@prometheon/nodes';
import { BASE_GRAPH_SKIN, edgePaint, strokeProps } from '../flows/graphSkin';
import type { GraphSkin } from '../flows/graphSkin';

// The session graph with the flows its flow steps run drawn open below their turns:
// `/pipeline` is read once, then again on the tree's events and every 2 s while a session inside
// it runs, through the session's one event stream; the frozen flows are laid out by the same
// composer as the editor's, and each frame shows its session live.

type Live = NonNullable<SubFlowFrameNodeProps['live']>;
type Light = Live['light'];
type LiveNode = Live['nodes'][number];

/** How often the pipeline is read while a session inside the tree still runs. */
export const PIPELINE_POLL_MS = 2_000;
/** Two reads of one pipeline start at least this far apart. */
export const PIPELINE_READ_GAP_MS = 1_000;

const ENDED: ReadonlySet<SessionStatus> = new Set<SessionStatus>(['Completed', 'Failed', 'Stopped', 'StoppedAtLimit', 'Cancelled']);
const port = (id: string, label: string): PortSpec => ({ id, label, data_type: 'Any', required: false, is_loop_feedback: false });
const FRAME_INPUTS: readonly PortSpec[] = [port('in', 'Starts')];
const FRAME_OUTPUTS: readonly PortSpec[] = [port('out', 'Hands back')];
const FRAME_GAP_X = 80;
/** Frames are drawn over the turn cards, each level higher than the one around it. */
const FRAME_Z = 20;
const refKey = (flowId: FlowId, pinned: number | null | undefined): string => `${flowId}@${pinned == null ? 'latest' : String(pinned)}`;

export interface Reads { readonly request: () => void; readonly stop: () => void }

/** Reads with one in flight, at most one more waiting, and starts at least `gapMs` apart. */
export function throttledReads(read: () => Promise<void>, gapMs: number): Reads {
  let inFlight = false, waiting = false, stopped = false, last = Number.NEGATIVE_INFINITY;
  let timer: ReturnType<typeof setTimeout> | null = null;
  const schedule = (): void => { if (!stopped && timer === null) timer = setTimeout(run, Math.max(0, last + gapMs - Date.now())); };
  function run(): void {
    timer = null;
    if (stopped) return;
    inFlight = true;
    waiting = false;
    last = Date.now();
    // A failed read keeps the pipeline last read; the next event or poll tries again.
    void read().catch(() => undefined).finally(() => { inFlight = false; if (waiting) schedule(); });
  }
  return {
    request: (): void => { if (inFlight) waiting = true; else schedule(); },
    stop: (): void => { stopped = true; if (timer !== null) clearTimeout(timer); },
  };
}

/** The pipeline of the tree `session` is in; read only for a session whose flow runs flows. */
export function useLiveNestedPipeline(session: Session): SessionPipelineResponse | null {
  const read = useSessionStore((state) => state.client?.getSessionPipeline);
  const events = useSessionStore((state) => state.treeEvents[session.id] ?? 0);
  const runsFlows = (session.launch_snapshot?.flow.subflow_nodes?.length ?? 0) > 0;
  const [answer, setAnswer] = useState<{ readonly sessionId: SessionId; readonly pipeline: SessionPipelineResponse } | null>(null);
  const reader = useRef<Reads | null>(null);
  const sessionId = session.id;
  useEffect(() => {
    if (read === undefined || !runsFlows) return undefined;
    const reads = throttledReads(async () => {
      const pipeline = await read(sessionId);
      if (reader.current === reads) setAnswer({ sessionId, pipeline });
    }, PIPELINE_READ_GAP_MS);
    reader.current = reads;
    // The tree's events come on the session's own stream, shared with every other watch of it.
    const unwatch = useSessionStore.getState().watchSession(sessionId);
    reads.request();
    return (): void => { reads.stop(); unwatch(); if (reader.current === reads) reader.current = null; };
  }, [read, runsFlows, sessionId]);
  useEffect(() => { if (events > 0) reader.current?.request(); }, [events]);
  const pipeline = answer?.sessionId === sessionId ? answer.pipeline : null;
  // A grandchild's start is logged in its parent, not here: while one runs the pipeline is polled.
  const childRuns = pipeline?.nodes.some((n) => n.session.session_id !== sessionId && !ENDED.has(n.session.status)) === true;
  useEffect(() => {
    if (!childRuns) return undefined;
    const timer = setInterval(() => { reader.current?.request(); }, PIPELINE_POLL_MS);
    return (): void => { clearInterval(timer); };
  }, [childRuns]);
  return pipeline;
}

/** `flow` with every flow its steps run, as the top session froze them; null without one to open. */
export function composeSessionTree(flow: FlowConfigFile | undefined, pipeline: SessionPipelineResponse | null, openFrames: Readonly<Record<string, boolean>>): ExpandedPipeline | null {
  if (flow === undefined || pipeline === null) return null;
  const flows = new Map(pipeline.tree_flows.map((f) => [refKey(f.flow_id, f.pinned_version), turnRoundFlowEngine.compileConfigToGraph(f.flow)]));
  const composed = composeExpandedPipeline(turnRoundFlowEngine.compileConfigToGraph(flow), { loadFlow: (id, pinned) => flows.get(refKey(id, pinned)), openFrames });
  return composed.frameIds.length === 0 ? null : composed;
}

function sessionLight(p: SessionPipelineNodeSummary | undefined): Light {
  if (p === undefined) return 'idle';
  const status = p.session.status;
  if (p.waiting_node_ids.length > 0 || status === 'NeedsYou' || status === 'BlockedNeedsYou') return 'waiting';
  if (status === 'Completed') return 'done';
  if (status === 'Failed') return 'failed';
  return ENDED.has(status) || status === 'Paused' ? 'idle' : 'running';
}

function boxLight(p: SessionPipelineNodeSummary | undefined, box: TurnBoxLayout, currentOrder: number | undefined): Light {
  if (p === undefined) return 'idle';
  const members = box.memberLogicalNodeIds;
  if (members.some((id) => p.waiting_node_ids.includes(id))) return 'waiting';
  if (p.current_turn_id === box.turn.id || members.some((id) => p.active_node_ids.includes(id))) return 'running';
  return p.session.status === 'Completed' || (currentOrder !== undefined && box.turn.order_index < currentOrder) ? 'done' : 'idle';
}

/** A node inside a frame, opened in the node drawer. */
export interface NestedOpenNode {
  readonly sessionId: SessionId;
  /** As its own flow has it, with its own id. */
  readonly node: FlowNode;
  /** The top session's title, each frame's down to the node's, then the node's label. */
  readonly treePath: readonly string[];
  readonly light: Light;
}

export interface NestedLayerInput {
  readonly composed: ExpandedPipeline;
  readonly session: Session;
  readonly pipeline: SessionPipelineResponse;
  /** The graph's own nodes: a top frame goes below them all, under its turn's card where there is room. */
  readonly turnNodes: readonly { readonly id: string; readonly position: { readonly x: number; readonly y: number } }[];
  readonly bandGap: number;
  readonly originX: number;
  readonly cardFocus: Readonly<Record<SessionId, string | null>>;
  readonly onToggleFrame: (frameId: string, open: boolean) => void;
  readonly onOpenSession: (sessionId: SessionId) => void;
  readonly onOpenNode: (open: NestedOpenNode) => void;
  readonly onSelectCard: (sessionId: SessionId, code: string) => void;
  /** The paint; `BASE_GRAPH_SKIN` when not given. */
  readonly skin?: GraphSkin | undefined;
}

export interface NestedLayer {
  readonly nodes: readonly SubFlowFrameFlowNode[];
  readonly edges: readonly Edge[];
  /** What the session of each frame handed back, by the id of the arrow leaving the frame. */
  readonly exits: ReadonlyMap<string, HandoverRecord>;
}

/** The frames of `composed` placed on the session graph, each drawing the session its step started. */
export function buildNestedLayer(input: NestedLayerInput): NestedLayer {
  const { composed, session, pipeline, skin = BASE_GRAPH_SKIN } = input;
  const byId = new Map(composed.nodes.map((n) => [n.id, n]));
  const turnAt = new Map(input.turnNodes.map((t) => [t.id, t.position]));
  const bandY = Math.max(0, ...input.turnNodes.map((t) => t.position.y)) + input.bandGap;
  const chosen = new Map<string, SessionPipelineNodeSummary>();
  const rootOf = new Map<string, string>();
  const offsets = new Map<string, { readonly dx: number; readonly dy: number }>();
  const paths = new Map<string, readonly string[]>();
  const chips = new Map<string, LiveNode[]>();
  const opens = new Map<string, NestedOpenNode>();
  const frames: SubFlowFrameFlowNode[] = [];
  const edges: Edge[] = [];
  const exits = new Map<string, HandoverRecord>();
  let cursor = input.originX;

  for (const n of composed.nodes) {
    // The top flow's own nodes are the turn cards; everything else hangs from a top frame.
    const root = n.frameId === null ? (n.kind === 'node' ? undefined : n.id) : rootOf.get(n.frameId);
    if (root === undefined) continue;
    rootOf.set(n.id, root);
    const localId = n.instance.logicalNodeId;
    const label = n.instance.node.label.trim();
    if (n.kind === 'node') {
      const frame = n.frameId === null ? undefined : byId.get(n.frameId);
      const p = n.frameId === null ? undefined : chosen.get(n.frameId);
      if (frame === undefined || 'Start' in n.instance.node.kind || 'End' in n.instance.node.kind) continue;
      const light: Light = p === undefined ? 'idle' : p.waiting_node_ids.includes(localId) ? 'waiting' : p.active_node_ids.includes(localId) ? 'running' : 'idle';
      chips.get(frame.id)?.push({ id: n.id, label: label.length > 0 ? label : localId, x: n.position.x - frame.position.x, y: n.position.y - frame.position.y, width: n.width, light });
      if (p !== undefined) opens.set(n.id, { sessionId: p.session.session_id, node: n.instance.node, treePath: [...(paths.get(frame.id) ?? []), label.length > 0 ? label : localId], light });
      continue;
    }
    const turnNodeId = n.frameId === null ? turnNodeOf(composed, session, localId) : undefined;
    if (n.frameId === null) {
      const turnX = turnNodeId === undefined ? undefined : turnAt.get(turnNodeId)?.x;
      const x = Math.max(cursor, turnX ?? cursor);
      cursor = x + n.width + FRAME_GAP_X;
      offsets.set(n.id, { dx: x - n.position.x, dy: bandY - n.position.y });
    }
    const at = offsets.get(root) ?? { dx: 0, dy: 0 };
    const owner = n.frameId === null ? session.id : chosen.get(n.frameId)?.session.session_id;
    const candidates = owner === undefined ? [] : pipeline.nodes.filter((p) => p.session.parent_session_id === owner && p.session.parent_node_id === localId);
    const byCard = new Map(candidates.flatMap((p) => (p.card_code == null ? [] : [[p.card_code, p] as const])));
    const focus = owner === undefined ? null : (input.cardFocus[owner] ?? null);
    const mine = (focus === null ? undefined : byCard.get(focus)) ?? candidates.at(-1);
    if (mine !== undefined) chosen.set(n.id, mine);
    const flowName = n.childFlow?.name ?? label;
    const title = label.length > 0 ? label : flowName;
    paths.set(n.id, [...(n.frameId === null ? [session.title] : (paths.get(n.frameId) ?? [])), title]);
    const level = composed.levels.find((l) => l.frameId === n.id);
    const currentOrder = level?.turnBoxes.find((b) => b.turn.id === mine?.current_turn_id)?.turn.order_index;
    const box = (r: { readonly x: number; readonly y: number; readonly width: number; readonly height: number }, id: string, boxTitle: string, loop: boolean, light?: Light): SubFlowFrameBox =>
      ({ id, title: boxTitle, loop, x: r.x - n.position.x, y: r.y - n.position.y, width: r.width, height: r.height, ...(light === undefined ? {} : { light }) });
    const nodes: LiveNode[] = [];
    chips.set(n.id, nodes);
    const step = 'SubFlow' in n.instance.node.kind ? n.instance.node.kind.SubFlow : null;
    const cards = [...byCard].map(([code, p]) => ({ code, light: sessionLight(p), selected: p === mine }));
    const data: SubFlowFrameNodeProps = {
      frameId: n.id, nodeId: null, title, flowName, pinnedVersion: step?.pinned_version ?? null, outputKind: step?.output_kind ?? 'Any', takes: [], returns: [], needs: [],
      open: n.kind === 'frame', zoomTier: 'near', alsoIn: n.alsoIn, focused: false, width: n.width, height: n.height, inputs: FRAME_INPUTS, outputs: FRAME_OUTPUTS, preview: null,
      boxes: (level?.turnBoxes ?? []).flatMap((b) => [box(b, b.turn.id, b.turn.title, false, boxLight(mine, b, currentOrder)), ...b.loopGroups.map((g) => box(g.bounds, g.loopNodeId, 'Loop', true))]),
      onToggleOpen: (): void => { input.onToggleFrame(n.id, n.kind !== 'frame'); },
      onFocus: (): void => { if (mine !== undefined) input.onOpenSession(mine.session.session_id); },
      onOpenFlow: (): void => undefined,
      live: {
        light: sessionLight(mine), summary: mine?.summary ?? 'Not started yet', nodes, cards,
        atWork: cards.length === 0 ? null : [...byCard.values()].filter((p) => !ENDED.has(p.session.status)).length,
        onSelectCard: (code): void => { if (owner !== undefined) input.onSelectCard(owner, code); },
        onOpenNode: (id): void => { const open = opens.get(id); if (open !== undefined) input.onOpenNode(open); },
      },
    };
    frames.push({ id: n.id, type: 'prometheon-subflow-frame', position: { x: n.position.x + at.dx, y: n.position.y + at.dy }, data, zIndex: FRAME_Z + n.zIndex, draggable: false, selectable: false });
    if (turnNodeId !== undefined) edges.push({ id: `nested-in-${n.id}`, type: 'smoothstep', source: turnNodeId, sourceHandle: 'loop-out', target: n.id, targetHandle: 'in', style: strokeProps(skin.session.nestedIn) });
    const back = n.frameId ?? turnNodeId;
    if (mine?.handover != null && back !== undefined) {
      const id = `nested-out-${n.id}`;
      exits.set(id, mine.handover);
      edges.push({
        id, type: 'smoothstep', source: n.id, sourceHandle: 'out', target: back, targetHandle: n.frameId === null ? 'loop-in' : 'handover-in', label: 'Handover',
        className: 'cursor-pointer', interactionWidth: 18, ariaLabel: 'Open the handover', zIndex: FRAME_Z + n.zIndex + 1,
        ...edgePaint(skin.session.nestedOut),
      });
    }
  }
  return { nodes: frames, edges, exits };
}

/** The graph node of the newest turn of the top step that holds `nodeId`. */
function turnNodeOf(composed: ExpandedPipeline, session: Session, nodeId: string): string | undefined {
  const step = composed.levels[0]?.turnBoxes.find((b) => b.memberLogicalNodeIds.includes(nodeId))?.turn.id;
  const turn = step === undefined ? undefined : session.turns.findLast((t) => t.step_id === step);
  return turn === undefined ? undefined : `graph-turn-${turn.id}`;
}
