import { createElement, useEffect, useMemo, useState } from 'react';
import { MAX_CHILD_DEPTH } from '@prometheon/contracts';
import type { DataFieldDef, FlowGraph, FlowId, NodeId, PluginRegistry } from '@prometheon/contracts';
import { composeExpandedPipeline, parseAndValidateFlowConfigJson, useFlowGraphStore } from '@prometheon/domain';
import type { ExpandedPipeline, ExpandedPipelineNode, FlowApiClient, VersionsApiClient } from '@prometheon/domain';
import type { SubFlowFrameBox, SubFlowFrameNodeProps, ZoomDetailTier } from '@prometheon/nodes';
import { cn } from '@prometheon/ui';
import type { Edge } from '@xyflow/react';
import type { PrometheonFlowNode } from './flowCanvasTypes';
import { MiniFlowGraphPreview } from './MiniFlowGraphPreview';

// The flow editor's canvas with the flows its flow steps run drawn open inside it (v5 s9.11): the
// flows are read here, laid out by `composeExpandedPipeline`, and handed to `FlowCanvas` as frames.

/** Opens a flow in the editor, at one of its nodes when one is named. */
export type OpenSubflow = (flowId: FlowId, nodeId: NodeId | null) => void;

export interface ExpandedPipelineState {
  /** Null while no flow step has a flow to open. */
  readonly pipeline: ExpandedPipeline | null;
  /** What each flow a step runs takes, by flow id, as that flow is now. */
  readonly takes: ReadonlyMap<FlowId, readonly DataFieldDef[]>;
}

export interface ExpandedCanvasLayer {
  readonly nodes: (rfNodes: readonly PrometheonFlowNode[]) => PrometheonFlowNode[];
  readonly edges: (rfEdges: readonly Edge[]) => Edge[];
}

type Rect = { readonly x: number; readonly y: number; readonly width: number; readonly height: number };

const NO_FLOWS: ReadonlyMap<string, FlowGraph> = new Map();
const IDENTITY_LAYER: ExpandedCanvasLayer = { nodes: (rf) => [...rf], edges: (rf) => [...rf] };
const DIM_CLASS = 'opacity-25 transition-opacity';
/** The levels inside frames are drawn over the editor's own cards (z 5). */
const INNER_Z = 5;

const refKey = (flowId: FlowId, pinned: number | null): string => `${flowId}@${pinned === null ? 'latest' : String(pinned)}`;

function subflowRefs(graph: FlowGraph): string[] {
  return graph.nodes.flatMap((n) => ('SubFlow' in n.kind && n.kind.SubFlow.flow_id !== '' ? [refKey(n.kind.SubFlow.flow_id, n.kind.SubFlow.pinned_version ?? null)] : []));
}

/** A flow as it is now, or the version a step is pinned to. */
async function readFlow(ref: string, flowApi: Pick<FlowApiClient, 'getFlow'>, versionsApi: Pick<VersionsApiClient, 'getVersion'>): Promise<FlowGraph> {
  const [flowId = '', pinned = 'latest'] = ref.split('@');
  if (pinned === 'latest') return flowApi.getFlow(flowId);
  const parsed = parseAndValidateFlowConfigJson(JSON.stringify((await versionsApi.getVersion('flow', flowId, Number(pinned))).definition));
  if (!parsed.ok) throw new Error(parsed.errors.join(' '));
  return parsed.graph;
}

/** Reads the flows the flow steps run, and theirs, down to `MAX_CHILD_DEPTH` levels; each once, and again when `reads` changes. */
function useSubflowGraphs(graph: FlowGraph, flowApi: Pick<FlowApiClient, 'getFlow'>, versionsApi: Pick<VersionsApiClient, 'getVersion'>, reads: number): ReadonlyMap<string, FlowGraph> {
  const [flows, setFlows] = useState<ReadonlyMap<string, FlowGraph>>(NO_FLOWS);
  const key = [...new Set(subflowRefs(graph))].sort().join('\n');
  useEffect(() => {
    if (key === '' || reads < 0) return undefined;
    let live = true;
    const found = new Map<string, FlowGraph>();
    const visit = async (refs: readonly string[], depth: number): Promise<void> => {
      const fresh = [...new Set(refs)].filter((ref) => !found.has(ref));
      if (depth > MAX_CHILD_DEPTH || fresh.length === 0) return;
      const read = await Promise.all(fresh.map(async (ref) => {
        try { const flow = await readFlow(ref, flowApi, versionsApi); found.set(ref, flow); return flow; } catch { return null; }
      }));
      await visit(read.flatMap((flow) => (flow === null ? [] : subflowRefs(flow))), depth + 1);
    };
    void visit(key.split('\n'), 1).then(() => { if (live) setFlows(found); });
    return (): void => { live = false; };
  }, [flowApi, key, reads, versionsApi]);
  return flows;
}

/** `graph` with every flow its steps run, open or folded as the person left them; read again when `reads` changes. */
export function useExpandedPipeline(graph: FlowGraph, flowApi: Pick<FlowApiClient, 'getFlow'>, versionsApi: Pick<VersionsApiClient, 'getVersion'>, reads = 0): ExpandedPipelineState {
  const flows = useSubflowGraphs(graph, flowApi, versionsApi, reads);
  const openFrames = useFlowGraphStore((state) => state.frameFoldsByFlowId[graph.id]);
  return useMemo(() => {
    // A flow with nothing in it has no inside to draw: its step stays a card.
    const loadFlow = (id: FlowId, pinned: number | null): FlowGraph | undefined => {
      const flow = flows.get(refKey(id, pinned));
      return flow?.nodes.some((n) => !('Start' in n.kind) && !('End' in n.kind)) === true ? flow : undefined;
    };
    const pipeline = flows.size === 0 ? null : composeExpandedPipeline(graph, { loadFlow, openFrames });
    const takes = new Map([...flows].filter(([ref]) => ref.endsWith('@latest')).map(([, flow]) => [flow.id, flow.ui_meta?.interface?.takes ?? []] as const));
    return { pipeline: pipeline === null || pipeline.frameIds.length === 0 ? null : pipeline, takes };
  }, [flows, graph, openFrames]);
}

/** The frames from the top flow down to `frameId`, for the path above the canvas. */
export function frameTrail(pipeline: ExpandedPipeline | null, frameId: string | null): { readonly id: string; readonly label: string }[] {
  const trail: { readonly id: string; readonly label: string }[] = [];
  const byId = new Map((pipeline?.nodes ?? []).map((n) => [n.id, n]));
  for (let n = frameId === null ? undefined : byId.get(frameId); n !== undefined; n = n.frameId === null ? undefined : byId.get(n.frameId)) {
    const label = n.instance.node.label.trim();
    trail.unshift({ id: n.id, label: label.length > 0 ? label : (n.childFlow?.name ?? n.id) });
  }
  return trail;
}

interface LayerInput {
  readonly pipeline: ExpandedPipeline;
  readonly registry: PluginRegistry;
  readonly zoomTier: ZoomDetailTier;
  readonly onOpenFlow: OpenSubflow | undefined;
  readonly focusedFrameId: string | null;
}

function boundsOf(rects: readonly Rect[]): Rect | null {
  if (rects.length === 0) return null;
  const [x, y] = [Math.min(...rects.map((r) => r.x)), Math.min(...rects.map((r) => r.y))];
  return { x, y, width: Math.max(...rects.map((r) => r.x + r.width)) - x, height: Math.max(...rects.map((r) => r.y + r.height)) - y };
}

/**
 * The editor's nodes with every flow step whose flow was read drawn as a frame. While any frame is
 * open the top flow is placed as the pipeline lays it out, so open frames push the rest away, and
 * nothing is dragged; all folded, the flow keeps the places it saved.
 */
function buildLayer(input: LayerInput): ExpandedCanvasLayer {
  const { pipeline, registry, zoomTier, onOpenFlow } = input;
  const store = useFlowGraphStore.getState;
  const byId = new Map(pipeline.nodes.map((n) => [n.id, n]));
  const focus = input.focusedFrameId !== null && byId.has(input.focusedFrameId) ? input.focusedFrameId : null;
  const composed = pipeline.nodes.some((n) => n.kind === 'frame');
  const topBoxes = pipeline.levels[0]?.turnBoxes ?? [];
  const steps = new Map(topBoxes.map((b) => [b.turn.id, b]));
  const loops = new Map<string, Rect>(topBoxes.flatMap((b) => b.loopGroups).map((g) => [g.loopNodeId, g.bounds]));
  const entry = boundsOf(pipeline.nodes.filter((n) => n.frameId === null && n.instance.role === 'entry_input').map((n) => ({ ...n.position, width: n.width, height: n.height })));
  const inFocus = (id: string, frameId: string | null): boolean => {
    if (id === focus) return true;
    for (let f = frameId; f !== null; f = byId.get(f)?.frameId ?? null) if (f === focus) return true;
    return false;
  };
  const dimmed = (id: string, frameId: string | null, className: string | undefined): string | undefined => (focus === null || inFocus(id, frameId) ? className : cn(className, DIM_CLASS));

  const frameData = (n: ExpandedPipelineNode): SubFlowFrameNodeProps | null => {
    const flow = n.childFlow;
    if (flow === null || !('SubFlow' in n.instance.node.kind)) return null;
    const step = n.instance.node.kind.SubFlow;
    const takes = flow.ui_meta?.interface?.takes ?? [];
    const given = new Set((step.given_bindings ?? []).map((g) => g.name));
    const at = (r: Rect, id: string, title: string, loop: boolean): SubFlowFrameBox => ({ id, title, loop, x: r.x - n.position.x, y: r.y - n.position.y, width: r.width, height: r.height });
    const label = n.instance.node.label.trim();
    return {
      frameId: n.id, nodeId: n.depth === 0 ? n.instance.logicalNodeId : null, title: label.length > 0 ? label : flow.name, flowName: flow.name,
      pinnedVersion: step.pinned_version ?? null, outputKind: step.output_kind, takes: takes.map((t) => t.name),
      returns: (flow.ui_meta?.interface?.returns ?? []).map((r) => r.name), needs: takes.filter((t) => t.required === true && !given.has(t.name)).map((t) => t.name),
      open: n.kind === 'frame', zoomTier, alsoIn: n.alsoIn, focused: focus === n.id, width: n.width, height: n.height,
      boxes: (pipeline.levels.find((l) => l.frameId === n.id)?.turnBoxes ?? []).flatMap((b) => [at(b, b.turn.id, b.turn.title, false), ...b.loopGroups.map((g) => at(g.bounds, g.loopNodeId, 'Loop', true))]),
      inputs: n.instance.node.inputs, outputs: n.instance.node.outputs,
      preview: n.kind === 'folded_frame' ? createElement(MiniFlowGraphPreview, { flowId: flow.id, graph: flow }) : null,
      onToggleOpen: (): void => { store().setFramesOpen([n.id], n.kind !== 'frame'); },
      onFocus: (): void => { store().focusFrame(focus === n.id ? null : n.id); },
      onOpenFlow: (): void => { onOpenFlow?.(flow.id, null); },
      onSelect: n.depth === 0 ? (): void => { store().selectNode(n.instance.logicalNodeId); } : undefined,
    };
  };

  // Where the expanded pipeline puts an editor node; a node in a loop box stays placed from that box.
  const placed = (rf: PrometheonFlowNode): PrometheonFlowNode => {
    if (rf.type === 'prometheon-turn-group') {
      const box = steps.get(rf.data.layout.turn.id);
      return box === undefined ? rf : { ...rf, position: { x: box.x, y: box.y }, data: { ...rf.data, layout: { ...rf.data.layout, x: box.x, y: box.y, width: box.width, height: box.height } } };
    }
    if (rf.type === 'prometheon-loop-package') {
      const box = loops.get(rf.id);
      return box === undefined ? rf : { ...rf, position: { x: box.x, y: box.y }, style: { ...rf.style, width: box.width, height: box.height } };
    }
    if (rf.type === 'prometheon-inputs-group') {
      return entry === null ? rf : { ...rf, position: { x: entry.x - 18, y: entry.y - 38 }, data: { ...rf.data, width: entry.width + 36, height: entry.height + 56 } };
    }
    const n = byId.get(rf.id);
    const parent = rf.parentId === undefined ? { x: 0, y: 0 } : loops.get(rf.parentId);
    return n === undefined || parent === undefined ? rf : { ...rf, position: { x: n.position.x - parent.x, y: n.position.y - parent.y } };
  };

  const topNode = (rf: PrometheonFlowNode): PrometheonFlowNode => {
    const node = composed ? { ...placed(rf), draggable: false } : rf;
    const className = dimmed(rf.id, null, rf.className);
    const n = byId.get(rf.id);
    const data = n === undefined ? null : frameData(n);
    if (data === null) return { ...node, ...(className === undefined ? {} : { className }) };
    return {
      id: rf.id, type: 'prometheon-subflow-frame', position: node.position, data, zIndex: rf.zIndex ?? 5, selected: rf.selected === true,
      draggable: node.draggable !== false, ...(rf.parentId === undefined ? {} : { parentId: rf.parentId }), ...(className === undefined ? {} : { className }),
    };
  };

  const inner: PrometheonFlowNode[] = !composed || zoomTier === 'far' ? [] : pipeline.nodes.filter((n) => n.frameId !== null).map((n): PrometheonFlowNode => {
    const className = dimmed(n.id, n.frameId, undefined);
    const common = { id: n.id, position: n.position, zIndex: n.zIndex + INNER_Z, draggable: false, selectable: false, connectable: false, focusable: false, ...(className === undefined ? {} : { className }) };
    const data = frameData(n);
    if (data !== null) return { ...common, type: 'prometheon-subflow-frame', data };
    const [flowId, localId] = [n.flowId, n.instance.logicalNodeId];
    return {
      ...common, type: 'prometheon-subflow-inner',
      data: { node: { ...n.instance.node, id: n.id }, Card: registry.getNodePlugin(n.instance.node.kind).CardComponent, onOpenFlow: (): void => { onOpenFlow?.(flowId, localId); } },
    };
  });

  return {
    nodes: (rfNodes) => [...rfNodes.map(topNode), ...inner],
    edges: (rfEdges) => (focus === null ? [...rfEdges] : rfEdges.map((e) => ({ ...e, className: cn(e.className, DIM_CLASS), style: { ...e.style, opacity: 0.25 } }))),
  };
}

/** What `FlowCanvas` adds to its own nodes and edges to draw `pipeline`; nothing while it is null. */
export function useExpandedCanvasLayer(pipeline: ExpandedPipeline | null, registry: PluginRegistry, zoomTier: ZoomDetailTier, onOpenFlow: OpenSubflow | undefined): ExpandedCanvasLayer {
  const focusedFrameId = useFlowGraphStore((state) => state.focusedFrameId);
  return useMemo(
    () => (pipeline === null ? IDENTITY_LAYER : buildLayer({ pipeline, registry, zoomTier, onOpenFlow, focusedFrameId })),
    [focusedFrameId, onOpenFlow, pipeline, registry, zoomTier],
  );
}
