import { MAX_CHILD_DEPTH } from '@prometheon/contracts';
import type { FlowEdge, FlowGraph, FlowId, FlowTalkLineDef, NodeId, NodePosition, PortId } from '@prometheon/contracts';
import type { LoopExecutionGroup } from './loopGroups';
import { PIPELINE_LAYOUT_MARGIN, projectPipelineLayout } from './pipelineLayout';
import type { PipelineLayoutProjection, ProjectedNodeInstance, TurnBoxLayout, UnassignedStripLayout } from './pipelineLayout';

// A flow drawn with the flows its flow steps run open inside it (v5 s9.11), as one projection of
// every level. Each level is laid out as its own editor lays it out (`projectPipelineLayout`) and
// moved into its frame whole; an open frame pushes what lies right of it and below it away. Only
// the top level is edited, so its ids stay the flow's own: a node inside a frame has the frame's
// path before its own `flow/node` (`a/b>>c/d`), and each level is drawn ten higher.

/** Past this many nodes the deepest open frames fold by themselves (`EXPANDED_PIPELINE_AUTO_FOLD_NODES`). */
export const EXPANDED_PIPELINE_AUTO_FOLD_NODES: number = 200;
/** The height of an open frame's header, above the pipeline it holds. */
export const EXPANDED_FRAME_HEADER_HEIGHT: number = 56;
/** How much higher each level is drawn than the level around it. */
export const EXPANDED_Z_PER_LEVEL: number = 10;

/** Finds a flow a flow step runs, by id and pinned version (`null`: the flow as it is). */
export type LoadExpandedFlow = (flowId: FlowId, pinnedVersion: number | null) => FlowGraph | undefined;

export interface ComposeExpandedPipelineOptions {
  readonly loadFlow: LoadExpandedFlow;
  /**
   * The person's choices by frame id: open (`true`) or folded (`false`). A frame not named is open
   * at its flow step's first appearance and folded at the others.
   */
  readonly openFrames?: Readonly<Record<string, boolean>> | undefined;
}

/** A card, a flow step drawn open around its flow (`frame`), or one drawn closed (`folded_frame`). */
export type ExpandedPipelineNodeKind = 'node' | 'frame' | 'folded_frame';

export interface ExpandedPipelineNode {
  readonly id: string;
  readonly kind: ExpandedPipelineNodeKind;
  /** As its own flow's projection has it; `position` is where the whole canvas draws it. */
  readonly instance: ProjectedNodeInstance;
  readonly flowId: FlowId;
  /** The open frame it is drawn in; `null` on the top level. */
  readonly frameId: string | null;
  readonly depth: number;
  readonly zIndex: number;
  readonly position: NodePosition;
  readonly width: number;
  readonly height: number;
  /** "also in <Step>" on the other appearances of a flow step that is in several steps. */
  readonly alsoIn: string | null;
  /** The flow a flow step runs; `null` for other nodes and for a flow not found or not opened (too deep, or running itself). */
  readonly childFlow: FlowGraph | null;
}

export interface ExpandedPipelineEdgeBase {
  readonly id: string;
  readonly source: string;
  readonly target: string;
  /** `null` where the edge was moved to a frame's Start or End. */
  readonly sourcePort: PortId | null;
  readonly targetPort: PortId | null;
  readonly frameId: string | null;
  readonly zIndex: number;
}

/**
 * An arrow (`flow`), which says what is handed over when it leaves a flow step, or a talk line
 * (`talk`), which leaves an open frame it starts from and is drawn over what is inside.
 */
export type ExpandedPipelineEdge =
  | (ExpandedPipelineEdgeBase & { readonly kind: 'flow'; readonly edge: FlowEdge; readonly label: string | null })
  | (ExpandedPipelineEdgeBase & { readonly kind: 'talk'; readonly talkLine: FlowTalkLineDef; readonly leavesFrame: boolean });

/** The top flow or the flow of an open frame, with its boxes where the whole canvas draws them. */
export interface ExpandedPipelineLevel {
  readonly flow: FlowGraph;
  readonly frameId: string | null;
  /** What goes before the ids of its nodes (`expandedNodeId`); `null` on the top level. */
  readonly framePath: string | null;
  readonly depth: number;
  readonly zIndex: number;
  readonly turnBoxes: readonly TurnBoxLayout[];
  readonly unassignedStripBox: UnassignedStripLayout | null;
}

export interface ExpandedPipeline {
  /** Each frame before the nodes inside it. */
  readonly nodes: readonly ExpandedPipelineNode[];
  readonly edges: readonly ExpandedPipelineEdge[];
  /** The top level first, each open frame's after the level it is in. */
  readonly levels: readonly ExpandedPipelineLevel[];
  /** Every frame that can open, open or folded, at any depth: what Open all and Fold all change. */
  readonly frameIds: readonly string[];
  /** The frames folded since the canvas passed `EXPANDED_PIPELINE_AUTO_FOLD_NODES`, deepest first. */
  readonly autoFoldedFrameIds: readonly string[];
  /** What the canvas says when it folded frames by itself. */
  readonly notice: string | null;
  readonly totalWidth: number;
  readonly totalHeight: number;
}

interface Rect { x: number; y: number; width: number; height: number }

interface LevelDraft {
  readonly flow: FlowGraph;
  readonly frameId: string | null;
  readonly framePath: string | null;
  readonly depth: number;
  readonly projection: PipelineLayoutProjection;
  readonly frames: readonly FrameDraft[];
}

interface FrameDraft {
  readonly id: string;
  readonly instance: ProjectedNodeInstance;
  readonly alsoIn: string | null;
  readonly child: LevelDraft | null;
  open: boolean;
}

type OpenFrame = FrameDraft & { readonly child: LevelDraft };

interface LevelGeometry {
  readonly level: LevelDraft;
  readonly cards: ReadonlyMap<string, Rect>;
  readonly boxes: readonly { readonly box: TurnBoxLayout; readonly rect: Rect; readonly loops: readonly { readonly group: LoopExecutionGroup; readonly rect: Rect }[] }[];
  readonly strip: Rect | null;
  readonly children: ReadonlyMap<string, LevelGeometry>;
  readonly width: number;
  readonly height: number;
}

interface Composed { readonly nodes: ExpandedPipelineNode[]; readonly edges: ExpandedPipelineEdge[]; readonly levels: ExpandedPipelineLevel[] }

/** The id of a node of `flowId` on the whole canvas: its own on the top level, else `<frame path>>><flow>/<node>`. */
export function expandedNodeId(framePath: string | null, flowId: FlowId, localId: string): string {
  return framePath === null ? localId : `${framePath}>>${flowId}/${localId}`;
}

function isOpen(frame: FrameDraft): frame is OpenFrame {
  return frame.open && frame.child !== null;
}

function rectOf(r: { readonly x: number; readonly y: number; readonly width: number; readonly height: number }): Rect {
  return { x: r.x, y: r.y, width: r.width, height: r.height };
}

function draftLevel(
  flow: FlowGraph, frameId: string | null, framePath: string | null, depth: number, ancestors: ReadonlySet<FlowId>, options: ComposeExpandedPipelineOptions,
): LevelDraft {
  const projection = projectPipelineLayout(flow);
  const stepTitles = new Map((flow.ui_meta?.turns ?? []).map((t) => [t.id, t.title]));
  const frames: FrameDraft[] = [];
  for (const instance of projection.instances) {
    if (!('SubFlow' in instance.node.kind)) continue;
    const { flow_id: childId, pinned_version: pinned } = instance.node.kind.SubFlow;
    const id = expandedNodeId(framePath, flow.id, instance.instanceId);
    // A level below the deepest allowed, or a flow that runs itself, stays folded.
    const childFlow = depth < MAX_CHILD_DEPTH && !ancestors.has(childId) ? options.loadFlow(childId, pinned ?? null) : undefined;
    const child = childFlow === undefined
      ? null
      : draftLevel(childFlow, id, framePath === null ? `${flow.id}/${instance.instanceId}` : id, depth + 1, new Set([...ancestors, childId]), options);
    const firstStep = instance.isPrimary ? null : (projection.instancesByLogicalNodeId.get(instance.logicalNodeId)?.find((i) => i.isPrimary)?.turnId ?? null);
    frames.push({
      id, instance, child,
      alsoIn: firstStep === null ? null : `also in ${stepTitles.get(firstStep) ?? firstStep}`,
      open: child !== null && (options.openFrames?.[id] ?? instance.isPrimary),
    });
  }
  return { flow, frameId, framePath, depth, projection, frames };
}

function openFramesIn(level: LevelDraft): OpenFrame[] {
  return level.frames.filter(isOpen).flatMap((frame) => [frame, ...openFramesIn(frame.child)]);
}

/** Folds the deepest open frames, the last first, until the canvas holds at most the bound; returns what it folded. */
function autoFold(top: LevelDraft): string[] {
  const folded: string[] = [];
  let open = openFramesIn(top);
  let count = open.reduce((n, frame) => n + frame.child.projection.instances.length, top.projection.instances.length);
  while (count > EXPANDED_PIPELINE_AUTO_FOLD_NODES) {
    const deepest = Math.max(...open.map((f) => f.child.depth));
    const frame = open.findLast((f) => f.child.depth === deepest);
    if (frame === undefined) break;
    // The deepest open frame has no open frame inside, so folding it hides its own level only.
    frame.open = false;
    folded.push(frame.id);
    count -= frame.child.projection.instances.length;
    open = open.filter((f) => f !== frame);
  }
  return folded;
}

/**
 * Opens `frame` to `width` x `height` where it is: whatever starts right of its right edge moves
 * right by what it gained, whatever starts below its bottom edge moves down, and a box across an
 * edge stretches, so nothing it pushes overlaps and every box still holds what it held.
 */
function openFrameRect(frame: Rect, width: number, height: number, cards: readonly Rect[], boxes: readonly Rect[]): void {
  const [right, bottom, dx, dy] = [frame.x + frame.width, frame.y + frame.height, width - frame.width, height - frame.height];
  const moveX = (v: number): number => (v >= right ? v + dx : v);
  const moveY = (v: number): number => (v >= bottom ? v + dy : v);
  for (const card of cards) {
    if (card === frame) continue;
    card.x = moveX(card.x);
    card.y = moveY(card.y);
  }
  for (const box of boxes) {
    const [boxRight, boxBottom] = [moveX(box.x + box.width), moveY(box.y + box.height)];
    box.x = moveX(box.x);
    box.y = moveY(box.y);
    box.width = boxRight - box.x;
    box.height = boxBottom - box.y;
  }
  frame.width = width;
  frame.height = height;
}

/** Lays a level out in its own space, each open frame sized to the level inside it. */
function measureLevel(level: LevelDraft): LevelGeometry {
  const { instances, turnBoxes, unassignedStripBox } = level.projection;
  const cards = new Map(instances.map((i) => [i.instanceId, { x: i.position.x, y: i.position.y, width: i.width, height: i.height }]));
  const boxes = turnBoxes.map((box) => ({ box, rect: rectOf(box), loops: box.loopGroups.map((group) => ({ group, rect: rectOf(group.bounds) })) }));
  const strip = unassignedStripBox === null ? null : rectOf(unassignedStripBox);
  const containers = [...boxes.flatMap((b) => [b.rect, ...b.loops.map((l) => l.rect)]), ...(strip === null ? [] : [strip])];
  const children = new Map<string, LevelGeometry>();
  for (const frame of level.frames.filter(isOpen)) {
    const rect = cards.get(frame.instance.instanceId);
    if (rect === undefined) continue;
    const child = measureLevel(frame.child);
    children.set(frame.instance.instanceId, child);
    openFrameRect(rect, Math.max(rect.width, child.width), Math.max(rect.height, EXPANDED_FRAME_HEADER_HEIGHT + child.height), [...cards.values()], containers);
  }
  const all = [...cards.values(), ...containers];
  return {
    level, cards, boxes, strip, children,
    width: Math.max(0, ...all.map((r) => r.x + r.width)) + PIPELINE_LAYOUT_MARGIN.x,
    height: Math.max(0, ...all.map((r) => r.y + r.height)) + PIPELINE_LAYOUT_MARGIN.y,
  };
}

/** A level's arrows and talk lines: an arrow into an open frame ends at its Start, one out of it leaves from its End. */
function levelEdges(level: LevelDraft, zIndex: number): ExpandedPipelineEdge[] {
  const id = (local: string): string => expandedNodeId(level.framePath, level.flow.id, local);
  const steps = new Map(level.frames.filter((f) => f.instance.isPrimary).map((f) => [f.instance.logicalNodeId, f]));
  const anchor = (nodeId: NodeId, end: 'Start' | 'End'): string | null => {
    const frame = steps.get(nodeId);
    if (frame === undefined || !isOpen(frame)) return null;
    const node = frame.child.flow.nodes.find((n) => end in n.kind);
    return node === undefined ? null : expandedNodeId(frame.child.framePath, frame.child.flow.id, node.id);
  };
  // What a flow step hands over: the names its flow returns, else the kind of its output, and the handover.
  const handedOver = (nodeId: NodeId): string | null => {
    const frame = steps.get(nodeId);
    if (frame === undefined || !('SubFlow' in frame.instance.node.kind)) return null;
    const returns = (frame.child?.flow.ui_meta?.interface?.returns ?? []).map((r) => r.name);
    return [...(returns.length > 0 ? returns : [frame.instance.node.kind.SubFlow.output_kind.toLowerCase()]), 'the handover'].join(', ');
  };
  const arrows = level.flow.edges.map((edge): ExpandedPipelineEdge => {
    const [from, to] = [anchor(edge.source_node, 'End'), anchor(edge.target_node, 'Start')];
    return {
      kind: 'flow', edge, id: id(edge.id), source: from ?? id(edge.source_node), target: to ?? id(edge.target_node),
      sourcePort: from === null ? edge.source_port : null, targetPort: to === null ? edge.target_port : null,
      label: handedOver(edge.source_node), frameId: level.frameId, zIndex: zIndex + (from === null && to === null ? 0 : EXPANDED_Z_PER_LEVEL),
    };
  });
  const talkLines = (level.flow.ui_meta?.talk_lines ?? []).map((talkLine): ExpandedPipelineEdge => {
    const frame = steps.get(talkLine.from_node);
    const leavesFrame = frame !== undefined && isOpen(frame);
    return {
      kind: 'talk', talkLine, leavesFrame, id: id(`talk:${talkLine.id}`), source: id(talkLine.from_node), target: id(talkLine.to_node),
      sourcePort: null, targetPort: null, frameId: level.frameId, zIndex: zIndex + (leavesFrame ? EXPANDED_Z_PER_LEVEL : 0),
    };
  });
  return [...arrows, ...talkLines];
}

/** Places a measured level at `(ox, oy)` of the whole canvas, each open frame's level inside it below its header. */
function emitLevel(geometry: LevelGeometry, ox: number, oy: number, out: Composed): void {
  const { level } = geometry;
  const zIndex = level.depth * EXPANDED_Z_PER_LEVEL;
  const at = (r: Rect): Rect => ({ x: r.x + ox, y: r.y + oy, width: r.width, height: r.height });
  const strip = level.projection.unassignedStripBox;
  out.levels.push({
    flow: level.flow, frameId: level.frameId, framePath: level.framePath, depth: level.depth, zIndex,
    turnBoxes: geometry.boxes.map(({ box, rect, loops }) => ({ ...box, ...at(rect), loopGroups: loops.map((l) => ({ ...l.group, bounds: at(l.rect) })) })),
    unassignedStripBox: strip === null || geometry.strip === null ? null : { ...strip, ...at(geometry.strip) },
  });
  out.edges.push(...levelEdges(level, zIndex));
  const frames = new Map(level.frames.map((f) => [f.instance.instanceId, f]));
  for (const instance of level.projection.instances) {
    const rect = geometry.cards.get(instance.instanceId);
    if (rect === undefined) continue;
    const frame = frames.get(instance.instanceId);
    out.nodes.push({
      id: expandedNodeId(level.framePath, level.flow.id, instance.instanceId),
      kind: frame === undefined ? 'node' : isOpen(frame) ? 'frame' : 'folded_frame',
      instance, flowId: level.flow.id, frameId: level.frameId, depth: level.depth, zIndex,
      position: { x: rect.x + ox, y: rect.y + oy }, width: rect.width, height: rect.height,
      alsoIn: frame?.alsoIn ?? null, childFlow: frame?.child?.flow ?? null,
    });
    const child = geometry.children.get(instance.instanceId);
    if (child !== undefined) emitLevel(child, rect.x + ox, rect.y + oy + EXPANDED_FRAME_HEADER_HEIGHT, out);
  }
}

/**
 * `flow` with every flow its flow steps run drawn open inside it, down to `MAX_CHILD_DEPTH`
 * levels: one set of nodes and edges for one canvas. Past `EXPANDED_PIPELINE_AUTO_FOLD_NODES`
 * nodes the deepest open frames fold, and `notice` says so.
 */
export function composeExpandedPipeline(flow: FlowGraph, options: ComposeExpandedPipelineOptions): ExpandedPipeline {
  const top = draftLevel(flow, null, null, 0, new Set([flow.id]), options);
  const autoFoldedFrameIds = autoFold(top);
  const geometry = measureLevel(top);
  const out: Composed = { nodes: [], edges: [], levels: [] };
  emitLevel(geometry, 0, 0, out);
  const framesIn = (level: LevelDraft): string[] => level.frames.flatMap((f) => (f.child === null ? [] : [f.id, ...framesIn(f.child)]));
  const folded = autoFoldedFrameIds.length;
  return {
    ...out, frameIds: framesIn(top), autoFoldedFrameIds, totalWidth: geometry.width, totalHeight: geometry.height,
    notice: folded === 0
      ? null
      : `This canvas passed ${String(EXPANDED_PIPELINE_AUTO_FOLD_NODES)} nodes, so it folded ${folded === 1 ? 'its deepest flow' : `its ${String(folded)} deepest flows`}.`,
  };
}
