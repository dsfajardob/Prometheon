import { useMemo } from 'react';
import type { ReactElement } from 'react';
import {
  Background, BackgroundVariant, Controls, Handle, MarkerType, Position, ReactFlow, ReactFlowProvider,
} from '@xyflow/react';
import type { Edge, Node, NodeProps, NodeTypes } from '@xyflow/react';
import { Badge, DrawerShell, formatNumber, getLocale, translate, useTheme } from '@prometheon/ui';

export interface KnowledgeNoteLink {
  readonly target_id: string;
  readonly target_title: string;
  readonly target_path: string;
  readonly kind?: string | undefined;
  readonly label?: string | undefined;
}
export interface KnowledgeNoteBacklink {
  readonly source_id: string;
  readonly source_title: string;
  readonly source_path: string;
  readonly label?: string | undefined;
}
export interface KnowledgeNoteItem {
  readonly id: string;
  readonly title: string;
  readonly path: string;
  readonly tags: readonly string[];
  readonly outgoing_links: readonly KnowledgeNoteLink[];
  readonly backlinks: readonly KnowledgeNoteBacklink[];
}
export interface KnowledgeGraphNodeData extends Record<string, unknown> {
  readonly title: string;
  readonly path: string;
  readonly hop: 0 | 1 | 2;
}
export type KnowledgeGraphNode = Node<KnowledgeGraphNodeData, 'knowledgeNote'>;
export interface TwoHopGraph {
  readonly nodes: readonly KnowledgeGraphNode[];
  readonly edges: readonly Edge[];
  readonly hop1Count: number;
  readonly hop2Count: number;
}
export interface KnowledgeGraphViewProps {
  readonly noteId: string;
  readonly notes: readonly KnowledgeNoteItem[];
  readonly onClose: () => void;
}

const PRO_OPTIONS = { hideAttribution: true } as const;

function KnowledgeNoteNode(props: NodeProps<KnowledgeGraphNode>): ReactElement {
  const { data } = props;
  const ring = data.hop === 0
    ? 'border-primary bg-card text-card-foreground shadow-raised'
    : data.hop === 1
      ? 'border-border-strong bg-card text-card-foreground shadow-card'
      : 'border-border bg-card text-muted-foreground shadow-card';
  return (
    <div data-testid={`knowledge-graph-node-${props.id}`} data-hop={String(data.hop)} className={`w-44 rounded-lg border px-3 py-2 text-left ${ring}`}>
      <Handle type="target" position={Position.Left} className="size-2 border border-port-border bg-port-bg" />
      <div className="flex items-center justify-between gap-1.5">
        <span className="truncate text-xs font-medium text-card-foreground">{data.title}</span>
        {data.hop === 0 ? <Badge tone="info" className="shrink-0">{translate(getLocale(), 'knowledge.center')}</Badge> : <span className="shrink-0 text-[10px] tabular-nums text-muted-foreground">{data.hop}h</span>}
      </div>
      <p className="mt-0.5 truncate font-mono text-[10px] text-muted-foreground">{data.path}</p>
      <Handle type="source" position={Position.Right} className="size-2 border border-port-border bg-port-bg" />
    </div>
  );
}

const NODE_TYPES: NodeTypes = { knowledgeNote: KnowledgeNoteNode };

function placeRing(items: readonly KnowledgeNoteItem[], hop: 1 | 2, r: number, offset: number): KnowledgeGraphNode[] {
  const sorted = [...items].sort((a, b) => a.path.localeCompare(b.path));
  const step = sorted.length > 0 ? (Math.PI * 2) / sorted.length : 0;
  return sorted.map((n, i) => ({
    id: n.id, type: 'knowledgeNote',
    position: { x: Math.round(Math.cos(offset + i * step) * r), y: Math.round(Math.sin(offset + i * step) * r) },
    data: { title: n.title, path: n.path, hop },
  }));
}

function graphSummary(notes: number, direct: number, twoHops: number, links: number): string {
  const locale = getLocale();
  const n = (v: number): string => formatNumber(v, locale);
  return translate(locale, 'knowledge.graphSummary', {
    notes: translate(locale, notes === 1 ? 'knowledge.notesCount.one' : 'knowledge.notesCount.other', { n: n(notes) }),
    direct: n(direct), twoHops: n(twoHops),
    links: translate(locale, links === 1 ? 'knowledge.linksCount.one' : 'knowledge.linksCount.other', { n: n(links) }),
  });
}

/** Pure 2-hop undirected neighborhood around `centerId`, with directed edges between included notes. */
export function buildTwoHopNeighborhood(notes: readonly KnowledgeNoteItem[], centerId: string): TwoHopGraph {
  const byId = new Map(notes.map((n) => [n.id, n]));
  const center = byId.get(centerId);
  if (center === undefined) return { nodes: [], edges: [], hop1Count: 0, hop2Count: 0 };
  const neighborsOf = (n: KnowledgeNoteItem): string[] => {
    const ids = new Set<string>();
    for (const l of n.outgoing_links) if (byId.has(l.target_id)) ids.add(l.target_id);
    for (const b of n.backlinks) if (byId.has(b.source_id)) ids.add(b.source_id);
    return [...ids];
  };
  const depth = new Map<string, 0 | 1 | 2>([[center.id, 0]]);
  const [hop1, hop2]: [KnowledgeNoteItem[], KnowledgeNoteItem[]] = [[], []];
  for (const id of neighborsOf(center)) {
    const item = depth.has(id) ? undefined : byId.get(id);
    if (item !== undefined) { depth.set(id, 1); hop1.push(item); }
  }
  for (const first of hop1) {
    for (const id of neighborsOf(first)) {
      const item = depth.has(id) ? undefined : byId.get(id);
      if (item !== undefined) { depth.set(id, 2); hop2.push(item); }
    }
  }
  const graphNodes: KnowledgeGraphNode[] = [
    { id: center.id, type: 'knowledgeNote', position: { x: 0, y: 0 }, data: { title: center.title, path: center.path, hop: 0 } },
    ...placeRing(hop1, 1, 240, -Math.PI / 2),
    ...placeRing(hop2, 2, 460, -Math.PI / 3),
  ];
  const seen = new Set<string>();
  const graphEdges: Edge[] = [];
  for (const [srcId] of depth) {
    const src = byId.get(srcId);
    if (src === undefined) continue;
    for (const l of src.outgoing_links) {
      const id = `${src.id}->${l.target_id}`;
      if (!depth.has(l.target_id) || seen.has(id)) continue;
      seen.add(id);
      const active = src.id === center.id || l.target_id === center.id;
      const stroke = active ? 'var(--edge-active)' : 'var(--edge-default)';
      graphEdges.push({ id, source: src.id, target: l.target_id, style: { stroke, strokeWidth: active ? 1.75 : 1.25 }, markerEnd: { type: MarkerType.ArrowClosed, color: stroke } });
    }
  }
  return { nodes: graphNodes, edges: graphEdges, hop1Count: hop1.length, hop2Count: hop2.length };
}

function KnowledgeGraphCanvas({ noteId, notes, onClose }: KnowledgeGraphViewProps): ReactElement {
  const { resolvedTheme } = useTheme();
  const selected = useMemo(() => notes.find((n) => n.id === noteId) ?? null, [noteId, notes]);
  const graph = useMemo(() => buildTwoHopNeighborhood(notes, noteId), [noteId, notes]);
  const rfNodes = useMemo<KnowledgeGraphNode[]>(() => [...graph.nodes], [graph.nodes]);
  const rfEdges = useMemo<Edge[]>(() => [...graph.edges], [graph.edges]);

  return (
    <div className="fixed inset-y-0 right-0 z-40 flex max-w-full" data-testid="knowledge-graph-drawer-overlay">
      <DrawerShell title={selected !== null ? selected.title : translate(getLocale(), 'knowledge.noteGraph')} subtitle={selected !== null ? selected.path : noteId} onClose={onClose} testId="knowledge-graph-view" defaultWidth={560}>
        <div className="flex flex-col gap-3">
          <span data-testid="knowledge-graph-summary" className="text-xs text-muted-foreground tabular-nums">
            {graphSummary(graph.nodes.length, graph.hop1Count, graph.hop2Count, graph.edges.length)}
          </span>
          {graph.nodes.length === 0 ? (
            <p className="text-xs text-muted-foreground">{translate(getLocale(), 'knowledge.notIndexed')}</p>
          ) : (
            <div data-testid="knowledge-graph-canvas" className="relative h-[460px] w-full overflow-hidden rounded-lg border border-border bg-canvas">
              <ReactFlow<KnowledgeGraphNode> key={noteId} nodes={rfNodes} edges={rfEdges} nodeTypes={NODE_TYPES} nodesDraggable={false} nodesConnectable={false} elementsSelectable={false} minZoom={0.25} fitView colorMode={resolvedTheme} proOptions={PRO_OPTIONS}>
                <Background variant={BackgroundVariant.Dots} gap={20} size={1.2} color="var(--canvas-dots)" />
                <Controls showInteractive={false} />
              </ReactFlow>
            </div>
          )}
        </div>
      </DrawerShell>
    </div>
  );
}

export function KnowledgeGraphView(props: KnowledgeGraphViewProps): ReactElement {
  return <ReactFlowProvider><KnowledgeGraphCanvas {...props} /></ReactFlowProvider>;
}

export default KnowledgeGraphView;
