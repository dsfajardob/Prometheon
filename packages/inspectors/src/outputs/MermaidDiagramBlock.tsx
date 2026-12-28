import { useId, useMemo } from 'react';
import type { ReactElement } from 'react';
import { getLocale, part, translate } from '@prometheon/ui';

export interface MermaidNode {
  readonly id: string;
  readonly label: string;
  /** A decision `A{label}`, drawn as a diamond. */
  readonly decision?: true;
}

export interface MermaidEdge {
  readonly from: string;
  readonly to: string;
  readonly label: string | null;
}

export interface MermaidFlowchart {
  readonly direction: 'TD' | 'LR';
  readonly nodes: readonly MermaidNode[];
  readonly edges: readonly MermaidEdge[];
}

export type MermaidParseResult =
  | { readonly ok: true; readonly chart: MermaidFlowchart }
  | { readonly ok: false; readonly reason: string };

const HEADER = /^(graph|flowchart)\s+(\w+)$/;
const NODE = /^([A-Za-z0-9_]+)(?:\[([^\]]*)\]|\(([^)]*)\)|\{([^}]*)\})?/;
const ARROW = /^-->(?:\|([^|]*)\|)?/;

function unquote(text: string): string {
  const trimmed = text.trim();
  return /^".*"$/.test(trimmed) ? trimmed.slice(1, -1) : trimmed;
}

const CLOSES = new Map([['[', ']'], ['(', ')'], ['{', '}'], ['|', '|'], ['"', '"']]);

/** The statements of a chart: its lines, split again at each `;` that is not inside a label. */
function statements(source: string): string[] {
  const out: string[] = [];
  let current = '';
  let close: string | null = null;
  for (const ch of source) {
    if (close === null && (ch === '\n' || ch === ';')) {
      out.push(current);
      current = '';
      continue;
    }
    if (close !== null) close = ch === close ? null : close;
    else close = CLOSES.get(ch) ?? null;
    current += ch;
  }
  return [...out, current];
}

/**
 * Reads the flowchart subset of Mermaid: `graph|flowchart TD|TB|LR`, nodes `A`, `A[label]`,
 * `A(label)` or the decision `A{label}`, and `-->` edges with an optional `|label|`. Pure;
 * anything else is refused with a reason.
 */
export function parseMermaidFlowchart(source: string): MermaidParseResult {
  const lines = statements(source)
    .map((line) => line.trim())
    .filter((line) => line.length > 0 && !line.startsWith('%%'));
  const header = HEADER.exec(lines[0] ?? '');
  if (header === null) {
    const kind = (lines[0] ?? '').split(/\s+/)[0] ?? '';
    return { ok: false, reason: kind.length > 0 ? translate(getLocale(), 'mermaid.kind', { kind }) : translate(getLocale(), 'mermaid.empty') };
  }
  const dir = header[2] ?? '';
  if (dir !== 'TD' && dir !== 'TB' && dir !== 'LR') {
    return { ok: false, reason: translate(getLocale(), 'mermaid.direction', { dir }) };
  }
  const labels = new Map<string, string>();
  const decisions = new Set<string>();
  const edges: MermaidEdge[] = [];
  for (const line of lines.slice(1)) {
    let rest = line;
    let previous: string | null = null;
    let pendingLabel: string | null = null;
    for (;;) {
      const node = NODE.exec(rest);
      if (node === null) return { ok: false, reason: translate(getLocale(), 'mermaid.line', { line }) };
      const id = node[1] ?? '';
      const label = node[2] ?? node[3] ?? node[4];
      if (node[4] !== undefined) decisions.add(id);
      if (label !== undefined) labels.set(id, unquote(label));
      else if (!labels.has(id)) labels.set(id, id);
      if (previous !== null) edges.push({ from: previous, to: id, label: pendingLabel });
      rest = rest.slice(node[0].length).trim();
      if (rest.length === 0) break;
      const arrow = ARROW.exec(rest);
      if (arrow === null) return { ok: false, reason: translate(getLocale(), 'mermaid.line', { line }) };
      pendingLabel = arrow[1] === undefined ? null : unquote(arrow[1]);
      previous = id;
      rest = rest.slice(arrow[0].length).trim();
    }
  }
  if (labels.size === 0) return { ok: false, reason: translate(getLocale(), 'mermaid.noNodes') };
  return {
    ok: true,
    chart: {
      direction: dir === 'LR' ? 'LR' : 'TD',
      nodes: [...labels].map(([id, label]) => (decisions.has(id) ? { id, label, decision: true } : { id, label })),
      edges,
    },
  };
}

interface PlacedNode extends MermaidNode {
  readonly x: number;
  readonly y: number;
  readonly width: number;
}

const NODE_HEIGHT = 32;
const GAP = 48;

/** Longest-path layers, capped by the node count so a cycle cannot loop forever. */
function layerOf(chart: MermaidFlowchart): Map<string, number> {
  const layer = new Map(chart.nodes.map((node) => [node.id, 0]));
  for (let pass = 0; pass < chart.nodes.length; pass += 1) {
    let changed = false;
    for (const edge of chart.edges) {
      const next = Math.min((layer.get(edge.from) ?? 0) + 1, chart.nodes.length - 1);
      if (next > (layer.get(edge.to) ?? 0)) {
        layer.set(edge.to, next);
        changed = true;
      }
    }
    if (!changed) break;
  }
  return layer;
}

function placeNodes(chart: MermaidFlowchart): { readonly nodes: Map<string, PlacedNode>; readonly width: number; readonly height: number } {
  const layer = layerOf(chart);
  const byLayer = new Map<number, MermaidNode[]>();
  for (const node of chart.nodes) {
    const at = layer.get(node.id) ?? 0;
    byLayer.set(at, [...(byLayer.get(at) ?? []), node]);
  }
  const widthOf = (node: MermaidNode): number => Math.max(48, node.label.length * 7 + (node.decision === true ? 48 : 24));
  const placed = new Map<string, PlacedNode>();
  let width = 0;
  let height = 0;
  let along = 0;
  for (const [, members] of [...byLayer].sort(([a], [b]) => a - b)) {
    const depth = chart.direction === 'TD' ? NODE_HEIGHT : Math.max(...members.map(widthOf));
    let across = 0;
    for (const node of members) {
      const w = widthOf(node);
      const p: PlacedNode = chart.direction === 'TD'
        ? { ...node, width: w, x: across, y: along }
        : { ...node, width: w, x: along, y: across };
      placed.set(node.id, p);
      across += (chart.direction === 'TD' ? w : NODE_HEIGHT) + GAP / 2;
      width = Math.max(width, p.x + w);
      height = Math.max(height, p.y + NODE_HEIGHT);
    }
    along += depth + GAP;
  }
  return { nodes: placed, width, height };
}

function anchor(node: PlacedNode, toward: PlacedNode, direction: MermaidFlowchart['direction']): { readonly x: number; readonly y: number } {
  const forward = direction === 'TD' ? toward.y >= node.y : toward.x >= node.x;
  return direction === 'TD'
    ? { x: node.x + node.width / 2, y: forward ? node.y + NODE_HEIGHT : node.y }
    : { x: forward ? node.x + node.width : node.x, y: node.y + NODE_HEIGHT / 2 };
}

/** A diagram drawn offline; unreadable source is shown as is, with the reason. */
export function MermaidDiagramBlock({ source }: { readonly source: string }): ReactElement {
  const parsed = useMemo(() => parseMermaidFlowchart(source), [source]);
  // One arrow marker per diagram: two diagrams on a page never share an id.
  const markerId = `mermaid-arrow-${useId().replace(/[^A-Za-z0-9_-]/g, '')}`;
  if (!parsed.ok) {
    return (
      <figure data-testid="mermaid-raw" className="space-y-1">
        <figcaption className="text-xs text-muted-foreground">{parsed.reason}</figcaption>
        <pre {...part('code')} className="overflow-auto rounded-md bg-muted p-3 font-mono text-xs leading-5">{source}</pre>
      </figure>
    );
  }
  const { chart } = parsed;
  const layout = placeNodes(chart);
  const pad = 8;
  return (
    <svg
      data-testid="mermaid-diagram"
      role="img"
      aria-label={translate(getLocale(), 'mermaid.aria')}
      viewBox={`${String(-pad)} ${String(-pad)} ${String(layout.width + pad * 2)} ${String(layout.height + pad * 2)}`}
      className="max-w-full text-xs"
      width={layout.width + pad * 2}
    >
      <defs>
        <marker id={markerId} viewBox="0 0 8 8" refX="7" refY="4" markerWidth="6" markerHeight="6" orient="auto">
          <path d="M0 0 L8 4 L0 8 z" className="fill-muted-foreground" />
        </marker>
      </defs>
      {chart.edges.map((edge, index) => {
        const from = layout.nodes.get(edge.from);
        const to = layout.nodes.get(edge.to);
        if (from === undefined || to === undefined) return null;
        const a = anchor(from, to, chart.direction);
        const b = anchor(to, from, chart.direction);
        return (
          <g key={`${edge.from}-${edge.to}-${String(index)}`} data-testid="mermaid-edge">
            <line x1={a.x} y1={a.y} x2={b.x} y2={b.y} strokeWidth="1.5" className="stroke-muted-foreground" markerEnd={`url(#${markerId})`} />
            {edge.label !== null ? (
              <text x={(a.x + b.x) / 2 + 4} y={(a.y + b.y) / 2} className="fill-muted-foreground">{edge.label}</text>
            ) : null}
          </g>
        );
      })}
      {[...layout.nodes.values()].map((node) => (
        <g key={node.id} data-testid={`mermaid-node-${node.id}`}>
          {node.decision === true ? (
            <polygon points={`${String(node.x)},${String(node.y + NODE_HEIGHT / 2)} ${String(node.x + node.width / 2)},${String(node.y)} ${String(node.x + node.width)},${String(node.y + NODE_HEIGHT / 2)} ${String(node.x + node.width / 2)},${String(node.y + NODE_HEIGHT)}`} strokeWidth="1" className="fill-card stroke-border" />
          ) : (
            <rect x={node.x} y={node.y} width={node.width} height={NODE_HEIGHT} rx="6" strokeWidth="1" className="fill-card stroke-border" />
          )}
          <text x={node.x + node.width / 2} y={node.y + NODE_HEIGHT / 2} textAnchor="middle" dominantBaseline="central" className="fill-foreground">
            {node.label}
          </text>
        </g>
      ))}
    </svg>
  );
}
