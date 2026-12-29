import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import type { KeyboardEvent, MouseEvent as ReactMouseEvent, PointerEvent as ReactPointerEvent, ReactElement } from 'react';
import type {
  PluginGraphEdge, PluginGraphEdgeConfidence, PluginGraphNode, PluginTone, PluginViewData,
} from '@prometheon/contracts';
import {
  Badge, Button, Icon, Input, ToggleGroup, ToggleGroupItem, cn, formatNumber, isEditableElementFocused, part, useI18n,
} from '@prometheon/ui';
import { computeEdgePath, computeGraphLayout } from './graphLayout';
import { downloadThemedSvg } from './svgExport';
import { InlineSlot, ToneDot, usePluginViewActions } from './viewParts';

type GraphData = Extract<PluginViewData, { kind: 'graph' }>;
type GraphDisplayMode = 'graph' | 'list';

const MAX_DRAWN_ITEMS = 500;
const MINIMAP_MIN_NODES = 18;
const VIEWPORT_WIDTH = 760;
const VIEWPORT_HEIGHT = 420;
const FIT_PADDING = 36;
const MIN_SCALE = 0.25;
const MAX_SCALE = 3.5;
const ZOOM_STEP = 1.25;

const GROUP_COLOR_TOKENS = [
  'var(--avatar-0)',
  'var(--avatar-1)',
  'var(--avatar-2)',
  'var(--avatar-3)',
  'var(--avatar-4)',
  'var(--avatar-5)',
  'var(--avatar-6)',
  'var(--avatar-7)',
  'var(--avatar-8)',
  'var(--avatar-9)',
] as const;

const TONE_COLOR_TOKEN: Readonly<Record<PluginTone, string>> = {
  neutral: 'var(--status-idle)',
  info: 'var(--status-running)',
  success: 'var(--status-success)',
  warning: 'var(--status-warning)',
  danger: 'var(--status-error)',
};

const CONFIDENCE_ORDER: readonly PluginGraphEdgeConfidence[] = ['extracted', 'inferred', 'ambiguous'];

type EdgeMarkerKey = 'default' | 'active' | 'danger' | 'accent' | 'info' | 'success';

const EDGE_MARKERS: readonly { readonly key: EdgeMarkerKey; readonly fill: string }[] = [
  { key: 'default', fill: 'var(--edge-default)' },
  { key: 'active', fill: 'var(--edge-active)' },
  { key: 'danger', fill: 'var(--status-error)' },
  { key: 'accent', fill: 'var(--status-accent)' },
  { key: 'info', fill: 'var(--status-running)' },
  { key: 'success', fill: 'var(--status-success)' },
];

interface ResolvedEdgeVisual {
  readonly stroke: string;
  readonly marker: EdgeMarkerKey;
  readonly dashArray: string | undefined;
  readonly strokeWidth: number;
  readonly baseOpacity: number;
}

function resolveEdgeVisual(edge: Pick<PluginGraphEdge, 'kind' | 'emphasis' | 'confidence' | 'weight'>): ResolvedEdgeVisual {
  const kind = edge.kind?.trim().toLowerCase() ?? '';
  const emphasized = edge.emphasis === true;

  let stroke = emphasized ? 'var(--edge-active)' : 'var(--edge-default)';
  let marker: EdgeMarkerKey = emphasized ? 'active' : 'default';
  let dashArray: string | undefined;
  let widthBoost = 0;

  if (kind === 'cycle') {
    stroke = 'var(--status-error)';
    marker = 'danger';
    dashArray = '6 3';
    widthBoost = 0.6;
  } else if (kind === 'bridge') {
    stroke = 'var(--status-accent)';
    marker = 'accent';
    dashArray = '8 3 2 3';
    widthBoost = 0.5;
  } else if (kind === 'documents' || kind === 'mentions') {
    stroke = 'var(--status-running)';
    marker = 'info';
    dashArray = '3 3';
  } else if (kind === 'tests') {
    stroke = 'var(--status-success)';
    marker = 'success';
    dashArray = '4 3';
  } else if (kind === 'calls') {
    stroke = 'var(--edge-active)';
    marker = 'active';
    widthBoost = 0.25;
  }

  let baseOpacity = emphasized ? 0.96 : 0.78;
  if (edge.confidence === 'inferred') {
    if (dashArray === undefined) dashArray = '5 3';
    baseOpacity = emphasized ? 0.85 : 0.68;
  } else if (edge.confidence === 'ambiguous') {
    dashArray = '2 3';
    baseOpacity = 0.52;
  }

  const rawWeight = edge.weight;
  const weightBoost = typeof rawWeight === 'number' && Number.isFinite(rawWeight) && rawWeight > 0
    ? Math.min(1.1, Math.log1p(rawWeight) * 0.45)
    : 0;
  const strokeWidth = Math.round((1.3 + widthBoost + weightBoost + (emphasized ? 0.65 : 0)) * 10) / 10;

  return { stroke, marker, dashArray, strokeWidth, baseOpacity };
}

function groupColor(groupIndex: number): string {
  const idx = ((groupIndex % GROUP_COLOR_TOKENS.length) + GROUP_COLOR_TOKENS.length) % GROUP_COLOR_TOKENS.length;
  return GROUP_COLOR_TOKENS[idx] ?? 'var(--primary)';
}

function truncateLabel(text: string, maxChars: number): string {
  if (text.length <= maxChars) return text;
  return `${text.slice(0, Math.max(1, maxChars - 1))}…`;
}

function round1(value: number): number {
  return Math.round(value * 10) / 10;
}

interface ViewportTransform {
  readonly tx: number;
  readonly ty: number;
  readonly scale: number;
}

function computeFitTransform(
  bounds: { readonly minX: number; readonly minY: number; readonly width: number; readonly height: number },
  viewportWidth: number,
  viewportHeight: number,
): ViewportTransform {
  if (bounds.width <= 0 || bounds.height <= 0) {
    return { tx: viewportWidth / 2, ty: viewportHeight / 2, scale: 1 };
  }
  const availW = Math.max(80, viewportWidth - FIT_PADDING * 2);
  const availH = Math.max(80, viewportHeight - FIT_PADDING * 2);
  const rawScale = Math.min(availW / bounds.width, availH / bounds.height, 1.35);
  const scale = Math.max(MIN_SCALE, Math.min(MAX_SCALE, round1(rawScale * 10) / 10));
  const cx = bounds.minX + bounds.width / 2;
  const cy = bounds.minY + bounds.height / 2;
  return {
    tx: round1(viewportWidth / 2 - cx * scale),
    ty: round1(viewportHeight / 2 - cy * scale),
    scale,
  };
}

function matchesQuery(node: PluginGraphNode, needle: string): boolean {
  if (needle === '') return true;
  if (node.label.toLowerCase().includes(needle)) return true;
  if (node.id.toLowerCase().includes(needle)) return true;
  if (node.subtitle != null && node.subtitle.toLowerCase().includes(needle)) return true;
  if (node.metrics != null && node.metrics.toLowerCase().includes(needle)) return true;
  if (node.group_label != null && node.group_label.toLowerCase().includes(needle)) return true;
  if (node.badge != null && node.badge.label.toLowerCase().includes(needle)) return true;
  return false;
}

interface GraphListPanelProps {
  readonly data: GraphData;
  readonly nodes: readonly PluginGraphNode[];
  readonly edges: readonly PluginGraphEdge[];
  readonly place: string;
}

/** Accessible keyboard/screen-reader tree/list representation of a declared graph view. */
function GraphListPanel(props: GraphListPanelProps): ReactElement {
  const { data, nodes, edges, place } = props;
  const prefix = useId();
  const domId = (id: string): string => `${prefix}-${id}`;
  const { t } = useI18n();
  const ctx = usePluginViewActions();

  const { labels, outgoing, ordered } = useMemo(() => {
    const out = new Map<string, PluginGraphEdge[]>();
    for (const edge of edges) {
      const list = out.get(edge.from);
      if (list === undefined) out.set(edge.from, [edge]);
      else list.push(edge);
    }
    const focus = data.focus ?? null;
    const sorted = focus === null
      ? nodes
      : [...nodes.filter((n) => n.id === focus), ...nodes.filter((n) => n.id !== focus)];
    return { labels: new Map(nodes.map((n) => [n.id, n.label])), outgoing: out, ordered: sorted };
  }, [data.focus, edges, nodes]);

  if (ordered.length === 0) {
    return <p className="text-xs text-muted-foreground">{t('pluginView.noMatch')}</p>;
  }

  return (
    <ol className="space-y-2 text-sm" data-testid="plugin-graph-list">
      {ordered.map((node) => {
        const out = outgoing.get(node.id) ?? [];
        const open = node.open ?? null;
        const nodePlace = `${place}/node:${node.id}`;
        const isFocus = data.focus != null && node.id === data.focus;
        const depth = Math.min(Math.max(node.group ?? 0, 0), 3);
        return (
          <li
            key={node.id}
            id={domId(node.id)}
            tabIndex={-1}
            {...part('row')}
            className={cn(
              'min-w-0 break-words rounded-md px-2 py-1 focus-visible:bg-muted/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45',
              isFocus && 'bg-muted/50',
              depth === 1 && 'ml-4',
              depth === 2 && 'ml-8',
              depth === 3 && 'ml-12',
            )}
          >
            <span className="inline-flex flex-wrap items-center gap-2">
              <ToneDot tone={node.tone} />
              {open !== null ? (
                <Button
                  variant="link"
                  size="xs"
                  disabled={ctx === null || ctx.busy}
                  testId={`plugin-node-open-${node.id}`}
                  onClick={(): void => { if (ctx !== null) void ctx.run(open, nodePlace); }}
                >
                  {node.label}
                </Button>
              ) : (
                <span className={cn('text-foreground', depth === 0 && 'font-medium')}>{node.label}</span>
              )}
              {node.badge != null ? <Badge tone={node.badge.tone ?? 'neutral'}>{node.badge.label}</Badge> : null}
              {node.metrics != null ? <span className="font-mono text-xs text-muted-foreground tabular-nums">{node.metrics}</span> : null}
            </span>
            {node.subtitle != null ? <span className="block font-mono text-xs text-muted-foreground">{node.subtitle}</span> : null}
            {out.length > 0 ? (
              <span className="ml-2 text-muted-foreground">
                {t('pluginView.leadsTo')}
                {out.map((edge, i) => (
                  <span key={`${edge.to}-${String(i)}`} className={cn(edge.emphasis === true && 'font-medium text-foreground')}>
                    {i > 0 ? ', ' : null}
                    <Button variant="link" size="xs" onClick={(): void => { document.getElementById(domId(edge.to))?.focus(); }}>
                      {labels.get(edge.to) ?? edge.to}
                    </Button>
                    {edge.label != null ? ` (${edge.label})` : null}
                  </span>
                ))}
              </span>
            ) : null}
            <InlineSlot places={[nodePlace]} />
          </li>
        );
      })}
    </ol>
  );
}

/**
 * Interactive, theme-tokenized SVG graph renderer for `kind: "graph"` plugin views (D-094).
 * Supports deterministic `'auto'`, `'radial'`, `'layered'`, and `'clustered'` layouts, curved
 * bidirectional edges with tangent-aligned arrowheads, zoom/pan, node search, group & edge
 * filter chips, focus centering + double-halo, interactive minimap (`>= 18` nodes), hover
 * neighborhood highlighting + tooltip, click-to-open actions, and an accessible `Graph | List` toggle.
 */
export function GraphView(props: { readonly data: GraphData; readonly place: string }): ReactElement {
  const { data, place } = props;
  const { locale, t } = useI18n();
  const ctx = usePluginViewActions();
  const markerPrefix = useId().replace(/[^A-Za-z0-9_-]/g, '');

  const [mode, setMode] = useState<GraphDisplayMode>('graph');
  const [search, setSearch] = useState('');
  const [activeGroups, setActiveGroups] = useState<readonly number[]>([]);
  const [hiddenEdgeKinds, setHiddenEdgeKinds] = useState<readonly string[]>([]);
  const [hiddenConfidences, setHiddenConfidences] = useState<readonly PluginGraphEdgeConfidence[]>([]);
  const [hoveredId, setHoveredId] = useState<string | null>(null);
  const [pinnedNodeId, setPinnedNodeId] = useState<string | null>(null);
  const [userTransform, setUserTransform] = useState<(ViewportTransform & { readonly key: string }) | null>(null);
  const [dragging, setDragging] = useState(false);

  const svgRef = useRef<SVGSVGElement | null>(null);
  const dragRef = useRef<{
    readonly pointerId: number;
    readonly startClientX: number;
    readonly startClientY: number;
    readonly startTx: number;
    readonly startTy: number;
  } | null>(null);

  const cappedNodes = useMemo(() => data.nodes.slice(0, MAX_DRAWN_ITEMS), [data.nodes]);

  const groups = useMemo(() => {
    const info = new Map<number, { readonly group: number; label: string | null; count: number }>();
    for (const node of cappedNodes) {
      if (node.group == null) continue;
      const existing = info.get(node.group);
      if (existing === undefined) {
        info.set(node.group, { group: node.group, label: node.group_label ?? null, count: 1 });
      } else {
        existing.count += 1;
        if (existing.label === null && node.group_label != null) existing.label = node.group_label;
      }
    }
    return [...info.values()].sort((a, b) => a.group - b.group);
  }, [cappedNodes]);

  const validActiveGroups = useMemo(() => {
    const known = new Set(groups.map((g) => g.group));
    return new Set(activeGroups.filter((g) => known.has(g)));
  }, [activeGroups, groups]);

  const visibleNodes = useMemo(() => {
    if (validActiveGroups.size === 0) return cappedNodes;
    return cappedNodes.filter((n) => n.group != null && validActiveGroups.has(n.group));
  }, [cappedNodes, validActiveGroups]);

  const nodeFilteredEdges = useMemo(() => {
    const ids = new Set(visibleNodes.map((n) => n.id));
    return data.edges.filter((e) => ids.has(e.from) && ids.has(e.to));
  }, [data.edges, visibleNodes]);

  const edgeKinds = useMemo(() => {
    const counts = new Map<string, number>();
    for (const edge of nodeFilteredEdges) {
      const k = edge.kind?.trim();
      if (k !== undefined && k !== '') {
        counts.set(k, (counts.get(k) ?? 0) + 1);
      }
    }
    return [...counts.entries()]
      .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
      .map(([kind, count]) => ({ kind, count }));
  }, [nodeFilteredEdges]);

  const edgeConfidences = useMemo(() => {
    const counts = new Map<PluginGraphEdgeConfidence, number>();
    for (const edge of nodeFilteredEdges) {
      if (edge.confidence != null) {
        counts.set(edge.confidence, (counts.get(edge.confidence) ?? 0) + 1);
      }
    }
    return CONFIDENCE_ORDER.flatMap((confidence) => {
      const count = counts.get(confidence);
      return count !== undefined ? [{ confidence, count }] : [];
    });
  }, [nodeFilteredEdges]);

  const validHiddenKinds = useMemo(() => {
    const known = new Set(edgeKinds.map((e) => e.kind));
    return new Set(hiddenEdgeKinds.filter((k) => known.has(k)));
  }, [edgeKinds, hiddenEdgeKinds]);

  const validHiddenConfidences = useMemo(() => {
    const known = new Set(edgeConfidences.map((e) => e.confidence));
    return new Set(hiddenConfidences.filter((c) => known.has(c)));
  }, [edgeConfidences, hiddenConfidences]);

  const visibleEdgeIndices = useMemo(() => {
    const allowed = new Set<number>();
    for (let i = 0; i < nodeFilteredEdges.length; i += 1) {
      const edge = nodeFilteredEdges[i];
      if (edge === undefined) continue;
      const k = edge.kind?.trim();
      if (k !== undefined && k !== '' && validHiddenKinds.has(k)) continue;
      if (edge.confidence != null && validHiddenConfidences.has(edge.confidence)) continue;
      allowed.add(i);
    }
    return allowed;
  }, [nodeFilteredEdges, validHiddenConfidences, validHiddenKinds]);

  const visibleEdges = useMemo(
    () => nodeFilteredEdges.filter((_, i) => visibleEdgeIndices.has(i)),
    [nodeFilteredEdges, visibleEdgeIndices],
  );

  const needle = search.trim().toLowerCase();
  const matchedIds = useMemo(() => {
    if (needle === '') return null;
    const set = new Set<string>();
    for (const node of visibleNodes) {
      if (matchesQuery(node, needle)) set.add(node.id);
    }
    return set;
  }, [needle, visibleNodes]);

  // Compute node positions from node-filtered topology so toggling edge-kind or confidence
  // chips never causes nodes to jump or resets the user's pan/zoom viewport.
  const layout = useMemo(
    () =>
      computeGraphLayout(visibleNodes, nodeFilteredEdges, {
        focus: data.focus ?? null,
        layout: data.layout ?? 'auto',
      }),
    [data.focus, data.layout, nodeFilteredEdges, visibleNodes],
  );

  const renderedEdges = useMemo(
    () => layout.edges.filter((pe) => visibleEdgeIndices.has(pe.index)),
    [layout.edges, visibleEdgeIndices],
  );

  const nodeSignature = useMemo(
    () => visibleNodes.map((n) => n.id).join('\0'),
    [visibleNodes],
  );
  const layoutKey = `${layout.resolvedLayout}:${String(layout.nodes.length)}:${String(layout.edges.length)}:${data.focus ?? ''}:${String(layout.bounds.minX)},${String(layout.bounds.minY)},${String(layout.bounds.width)},${String(layout.bounds.height)}:${nodeSignature}`;
  const fitTransform = useMemo(
    () => computeFitTransform(layout.bounds, VIEWPORT_WIDTH, VIEWPORT_HEIGHT),
    [layout.bounds],
  );
  const transform: ViewportTransform =
    userTransform !== null && userTransform.key === layoutKey ? userTransform : fitTransform;

  const transformRef = useRef<ViewportTransform>(transform);
  useEffect(() => {
    transformRef.current = transform;
  }, [transform]);

  const adjacency = useMemo(() => {
    const neighbors = new Map<string, Set<string>>();
    for (const n of layout.nodes) neighbors.set(n.node.id, new Set([n.node.id]));
    for (const e of renderedEdges) {
      neighbors.get(e.fromId)?.add(e.toId);
      neighbors.get(e.toId)?.add(e.fromId);
    }
    return neighbors;
  }, [layout.nodes, renderedEdges]);

  const applyZoom = useCallback(
    (factor: number, pivotX = VIEWPORT_WIDTH / 2, pivotY = VIEWPORT_HEIGHT / 2): void => {
      setUserTransform((prev) => {
        const cur = prev !== null && prev.key === layoutKey ? prev : fitTransform;
        const nextScale = Math.max(MIN_SCALE, Math.min(MAX_SCALE, Math.round(cur.scale * factor * 100) / 100));
        const ratio = nextScale / cur.scale;
        return {
          key: layoutKey,
          scale: nextScale,
          tx: round1(pivotX - (pivotX - cur.tx) * ratio),
          ty: round1(pivotY - (pivotY - cur.ty) * ratio),
        };
      });
    },
    [fitTransform, layoutKey],
  );

  const fitView = useCallback((): void => {
    setUserTransform(null);
  }, []);

  const resetView = useCallback((): void => {
    setUserTransform(null);
    setSearch('');
    setActiveGroups([]);
    setHiddenEdgeKinds([]);
    setHiddenConfidences([]);
    setHoveredId(null);
    setPinnedNodeId(null);
  }, []);

  const focusNode = data.focus != null ? (layout.nodeById.get(data.focus) ?? null) : null;

  const centerOnPoint = useCallback(
    (wx: number, wy: number, minScale?: number): void => {
      setUserTransform((prev) => {
        const cur = prev !== null && prev.key === layoutKey ? prev : fitTransform;
        const nextScale = minScale !== undefined ? Math.max(cur.scale, minScale) : cur.scale;
        return {
          key: layoutKey,
          scale: nextScale,
          tx: round1(VIEWPORT_WIDTH / 2 - wx * nextScale),
          ty: round1(VIEWPORT_HEIGHT / 2 - wy * nextScale),
        };
      });
    },
    [fitTransform, layoutKey],
  );

  const centerOnFocus = useCallback((): void => {
    if (focusNode === null) return;
    centerOnPoint(focusNode.x, focusNode.y, 1);
  }, [centerOnPoint, focusNode]);

  // Non-passive wheel listener so wheel zooming does not scroll the page.
  useEffect(() => {
    const svg = svgRef.current;
    if (svg === null || mode !== 'graph') return undefined;
    const onWheel = (event: WheelEvent): void => {
      event.preventDefault();
      const rect = svg.getBoundingClientRect();
      const sx = rect.width > 0 ? ((event.clientX - rect.left) / rect.width) * VIEWPORT_WIDTH : VIEWPORT_WIDTH / 2;
      const sy = rect.height > 0 ? ((event.clientY - rect.top) / rect.height) * VIEWPORT_HEIGHT : VIEWPORT_HEIGHT / 2;
      applyZoom(event.deltaY < 0 ? 1.12 : 1 / 1.12, sx, sy);
    };
    svg.addEventListener('wheel', onWheel, { passive: false });
    return (): void => { svg.removeEventListener('wheel', onWheel); };
  }, [applyZoom, mode]);

  if (data.nodes.length === 0 && data.empty_text != null) {
    return <p className="text-sm text-muted-foreground" data-testid="plugin-view-graph">{data.empty_text}</p>;
  }
  if (data.nodes.length === 0) {
    return <p className="text-sm text-muted-foreground" data-testid="plugin-view-graph">{t('pluginView.empty')}</p>;
  }

  const handlePointerDown = (event: ReactPointerEvent<SVGSVGElement>): void => {
    if (event.button !== 0) return;
    if (event.target instanceof Element && event.target.closest('[data-graph-node="true"]') !== null) return;
    const cur = transformRef.current;
    dragRef.current = {
      pointerId: event.pointerId,
      startClientX: event.clientX,
      startClientY: event.clientY,
      startTx: cur.tx,
      startTy: cur.ty,
    };
    setDragging(true);
    if (typeof event.currentTarget.setPointerCapture === 'function') {
      try {
        event.currentTarget.setPointerCapture(event.pointerId);
      } catch {
        // Pointer capture unsupported in synthetic environments.
      }
    }
  };

  const handlePointerMove = (event: ReactPointerEvent<SVGSVGElement>): void => {
    const drag = dragRef.current;
    if (drag === null || drag.pointerId !== event.pointerId) return;
    const rect = event.currentTarget.getBoundingClientRect();
    const scaleX = rect.width > 0 ? VIEWPORT_WIDTH / rect.width : 1;
    const scaleY = rect.height > 0 ? VIEWPORT_HEIGHT / rect.height : 1;
    const nextTx = round1(drag.startTx + (event.clientX - drag.startClientX) * scaleX);
    const nextTy = round1(drag.startTy + (event.clientY - drag.startClientY) * scaleY);
    setUserTransform({
      key: layoutKey,
      scale: transformRef.current.scale,
      tx: nextTx,
      ty: nextTy,
    });
  };

  const endDrag = (): void => {
    if (dragRef.current !== null) {
      dragRef.current = null;
      setDragging(false);
    }
  };

  const handleCanvasKeyDown = (event: KeyboardEvent<HTMLDivElement>): void => {
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    if (isEditableElementFocused(event.target)) return;
    if (event.key === '+' || event.key === '=') {
      event.preventDefault();
      applyZoom(ZOOM_STEP);
    } else if (event.key === '-') {
      event.preventDefault();
      applyZoom(1 / ZOOM_STEP);
    } else if (event.key === '0') {
      event.preventDefault();
      fitView();
    }
  };

  const toggleGroup = (group: number): void => {
    setActiveGroups((prev) =>
      prev.includes(group) ? prev.filter((g) => g !== group) : [...prev, group],
    );
  };

  const toggleEdgeKind = (kind: string): void => {
    setHiddenEdgeKinds((prev) =>
      prev.includes(kind) ? prev.filter((k) => k !== kind) : [...prev, kind],
    );
  };

  const toggleEdgeConfidence = (confidence: PluginGraphEdgeConfidence): void => {
    setHiddenConfidences((prev) =>
      prev.includes(confidence) ? prev.filter((c) => c !== confidence) : [...prev, confidence],
    );
  };

  const activeHover = hoveredId !== null ? (layout.nodeById.get(hoveredId) ?? null) : null;
  const pinnedNode = pinnedNodeId !== null ? (layout.nodeById.get(pinnedNodeId) ?? null) : null;
  const highlightedNode = activeHover ?? pinnedNode;
  const hoverNeighbors = highlightedNode !== null ? (adjacency.get(highlightedNode.node.id) ?? null) : null;
  const showAllEdgeLabels = renderedEdges.length <= 24;
  const showInlineMetrics = layout.nodes.length <= 20;
  const showMinimap = layout.nodes.length >= MINIMAP_MIN_NODES;
  const showEdgeFilters = edgeKinds.length >= 2 || edgeConfidences.length >= 2;
  const nodePlaces = visibleNodes.map((n) => `${place}/node:${n.id}`);
  const summaryText = data.summary ?? t('pluginView.graph.edgesCount', {
    nodes: formatNumber(visibleNodes.length, locale),
    edges: formatNumber(visibleEdges.length, locale),
  });
  const zoomPercent = `${String(Math.round(transform.scale * 100))}%`;

  const handleNodeActivate = (node: PluginGraphNode): void => {
    if (node.open != null) {
      if (ctx === null || ctx.busy) return;
      void ctx.run(node.open, `${place}/node:${node.id}`);
      return;
    }
    setPinnedNodeId((cur) => (cur === node.id ? null : node.id));
  };

  const handleExportSvg = (): void => {
    downloadThemedSvg(svgRef.current, data.summary ?? data.focus ?? 'graph', 'graph', {
      backgroundToken: '--canvas',
      title: data.summary ?? t('pluginView.graph.canvasLabel'),
    });
  };

  const miniPad = 24;
  const miniMinX = round1(layout.bounds.minX - miniPad);
  const miniMinY = round1(layout.bounds.minY - miniPad);
  const miniW = round1(Math.max(1, layout.bounds.width + miniPad * 2));
  const miniH = round1(Math.max(1, layout.bounds.height + miniPad * 2));
  const viewWorldX = round1(-transform.tx / transform.scale);
  const viewWorldY = round1(-transform.ty / transform.scale);
  const viewWorldW = round1(VIEWPORT_WIDTH / transform.scale);
  const viewWorldH = round1(VIEWPORT_HEIGHT / transform.scale);

  const handleMinimapClick = (event: ReactMouseEvent<SVGSVGElement>): void => {
    const rect = event.currentTarget.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;
    const scale = Math.min(rect.width / miniW, rect.height / miniH);
    if (scale <= 0) return;
    const offsetX = (rect.width - miniW * scale) / 2;
    const offsetY = (rect.height - miniH * scale) / 2;
    const wx = miniMinX + (event.clientX - rect.left - offsetX) / scale;
    const wy = miniMinY + (event.clientY - rect.top - offsetY) / scale;
    centerOnPoint(wx, wy);
  };

  return (
    <div className="min-w-0 space-y-2.5" data-testid="plugin-view-graph">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <Input
            value={search}
            placeholder={t('pluginView.graph.search')}
            ariaLabel={t('pluginView.graph.search')}
            className="w-44"
            testId="plugin-graph-search"
            onChange={(e): void => { setSearch(e.currentTarget.value); }}
          />
          <span className="text-xs text-muted-foreground tabular-nums">{summaryText}</span>
          {matchedIds !== null ? (
            <span className="text-xs font-medium text-foreground tabular-nums" data-testid="plugin-graph-match-count">
              {t('pluginView.graph.matching', { n: formatNumber(matchedIds.size, locale) })}
            </span>
          ) : null}
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          {mode === 'graph' ? (
            <div {...part('graph-controls')} className="inline-flex items-center gap-0.5 rounded-md bg-muted/60 px-1 py-0.5">
              <Button
                variant="ghost"
                size="icon-sm"
                ariaLabel={t('pluginView.graph.zoomOut')}
                title={t('pluginView.graph.zoomOut')}
                testId="plugin-graph-zoom-out"
                onClick={(): void => { applyZoom(1 / ZOOM_STEP); }}
              >
                <Icon name="zoom-out" className="size-3.5" aria-hidden="true" />
              </Button>
              <span className="min-w-10 text-center text-xs text-muted-foreground tabular-nums" data-testid="plugin-graph-zoom-pct">
                {zoomPercent}
              </span>
              <Button
                variant="ghost"
                size="icon-sm"
                ariaLabel={t('pluginView.graph.zoomIn')}
                title={t('pluginView.graph.zoomIn')}
                testId="plugin-graph-zoom-in"
                onClick={(): void => { applyZoom(ZOOM_STEP); }}
              >
                <Icon name="zoom-in" className="size-3.5" aria-hidden="true" />
              </Button>
              {focusNode !== null ? (
                <Button
                  variant="ghost"
                  size="xs"
                  testId="plugin-graph-center-focus"
                  onClick={centerOnFocus}
                >
                  {t('pluginView.graph.centerFocus')}
                </Button>
              ) : null}
              <Button
                variant="ghost"
                size="xs"
                testId="plugin-graph-zoom-fit"
                onClick={fitView}
              >
                {t('pluginView.graph.fit')}
              </Button>
              <Button
                variant="ghost"
                size="xs"
                testId="plugin-graph-zoom-reset"
                onClick={resetView}
              >
                {t('pluginView.graph.reset')}
              </Button>
              <Button
                variant="ghost"
                size="xs"
                ariaLabel={t('pluginView.graph.exportSvg')}
                title={t('pluginView.graph.exportSvg')}
                testId="plugin-graph-export-svg"
                onClick={handleExportSvg}
              >
                <Icon name="download" className="size-3.5" aria-hidden="true" />
                {t('pluginView.graph.exportSvg')}
              </Button>
            </div>
          ) : null}
          <ToggleGroup
            value={mode}
            onValueChange={(next): void => {
              if (next === 'graph' || next === 'list') setMode(next);
            }}
            ariaLabel={t('pluginView.graph.mode')}
            size="xs"
            testId="plugin-graph-mode-toggle"
          >
            <ToggleGroupItem value="graph" testId="plugin-graph-mode-graph">
              <Icon name="network" className="size-3.5" aria-hidden="true" />
              {t('pluginView.graph.modeGraph')}
            </ToggleGroupItem>
            <ToggleGroupItem value="list" testId="plugin-graph-mode-list">
              <Icon name="list" className="size-3.5" aria-hidden="true" />
              {t('pluginView.graph.modeList')}
            </ToggleGroupItem>
          </ToggleGroup>
        </div>
      </div>

      {groups.length >= 2 || showEdgeFilters ? (
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
          {groups.length >= 2 ? (
            <div
              role="group"
              aria-label={t('pluginView.graph.groups')}
              className="flex flex-wrap items-center gap-1.5"
              data-testid="plugin-graph-group-filters"
            >
              <button
                type="button"
                {...part('chip', { state: { pressed: validActiveGroups.size === 0 } })}
                aria-pressed={validActiveGroups.size === 0}
                data-testid="plugin-graph-group-all"
                onClick={(): void => { setActiveGroups([]); }}
                className={cn(
                  'inline-flex min-h-6 items-center gap-1.5 rounded-pill px-2.5 py-1 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45',
                  validActiveGroups.size === 0
                    ? 'bg-secondary text-secondary-foreground'
                    : 'text-muted-foreground hover:bg-accent hover:text-accent-foreground',
                )}
              >
                {t('pluginView.graph.allGroups')}
                <span className="text-muted-foreground tabular-nums">{formatNumber(cappedNodes.length, locale)}</span>
              </button>
              {groups.map((g) => {
                const pressed = validActiveGroups.has(g.group);
                const dotColor = groupColor(g.group);
                const label = g.label ?? t('pluginView.graph.group', { n: formatNumber(g.group, locale) });
                return (
                  <button
                    key={g.group}
                    type="button"
                    {...part('chip', { state: { pressed } })}
                    aria-pressed={pressed}
                    data-testid={`plugin-graph-group-${String(g.group)}`}
                    onClick={(): void => { toggleGroup(g.group); }}
                    className={cn(
                      'inline-flex min-h-6 items-center gap-1.5 rounded-pill px-2.5 py-1 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45',
                      pressed
                        ? 'bg-secondary text-secondary-foreground'
                        : 'text-muted-foreground hover:bg-accent hover:text-accent-foreground',
                    )}
                  >
                    <span aria-hidden="true" className="inline-block size-2 shrink-0 rounded-full" style={{ backgroundColor: dotColor }} />
                    <span className="max-w-36 truncate">{label}</span>
                    <span className="text-muted-foreground tabular-nums">{formatNumber(g.count, locale)}</span>
                  </button>
                );
              })}
            </div>
          ) : null}

          {edgeKinds.length >= 2 ? (
            <div
              role="group"
              aria-label={t('pluginView.graph.edgeKinds')}
              className="flex flex-wrap items-center gap-1.5"
              data-testid="plugin-graph-edge-kind-filters"
            >
              {edgeKinds.map(({ kind, count }) => {
                const visible = !validHiddenKinds.has(kind);
                const visual = resolveEdgeVisual({ kind, emphasis: null, confidence: null, weight: null });
                return (
                  <button
                    key={kind}
                    type="button"
                    {...part('chip', { state: { pressed: visible } })}
                    aria-pressed={visible}
                    data-testid={`plugin-graph-edge-kind-${kind}`}
                    onClick={(): void => { toggleEdgeKind(kind); }}
                    className={cn(
                      'inline-flex min-h-6 items-center gap-1.5 rounded-pill px-2.5 py-1 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45',
                      visible
                        ? 'bg-secondary text-secondary-foreground'
                        : 'text-muted-foreground opacity-55 hover:opacity-100',
                    )}
                  >
                    <svg aria-hidden="true" width="14" height="6" viewBox="0 0 14 6" className="shrink-0">
                      <line
                        x1="0"
                        y1="3"
                        x2="14"
                        y2="3"
                        stroke={visual.stroke}
                        strokeWidth={1.75}
                        strokeDasharray={visual.dashArray}
                      />
                    </svg>
                    <span>{kind}</span>
                    <span className="text-muted-foreground tabular-nums">{formatNumber(count, locale)}</span>
                  </button>
                );
              })}
            </div>
          ) : null}

          {edgeConfidences.length >= 2 ? (
            <div
              role="group"
              aria-label={t('pluginView.graph.edgeConfidence')}
              className="flex flex-wrap items-center gap-1.5"
              data-testid="plugin-graph-edge-confidence-filters"
            >
              {edgeConfidences.map(({ confidence, count }) => {
                const visible = !validHiddenConfidences.has(confidence);
                const visual = resolveEdgeVisual({ kind: null, emphasis: null, confidence, weight: null });
                return (
                  <button
                    key={confidence}
                    type="button"
                    {...part('chip', { state: { pressed: visible } })}
                    aria-pressed={visible}
                    data-testid={`plugin-graph-edge-confidence-${confidence}`}
                    onClick={(): void => { toggleEdgeConfidence(confidence); }}
                    className={cn(
                      'inline-flex min-h-6 items-center gap-1.5 rounded-pill px-2.5 py-1 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45',
                      visible
                        ? 'bg-secondary text-secondary-foreground'
                        : 'text-muted-foreground opacity-55 hover:opacity-100',
                    )}
                  >
                    <svg aria-hidden="true" width="14" height="6" viewBox="0 0 14 6" className="shrink-0">
                      <line
                        x1="0"
                        y1="3"
                        x2="14"
                        y2="3"
                        stroke={visual.stroke}
                        strokeWidth={1.75}
                        strokeDasharray={visual.dashArray}
                        opacity={visual.baseOpacity}
                      />
                    </svg>
                    <span>{confidence}</span>
                    <span className="text-muted-foreground tabular-nums">{formatNumber(count, locale)}</span>
                  </button>
                );
              })}
            </div>
          ) : null}

          {validHiddenKinds.size > 0 || validHiddenConfidences.size > 0 ? (
            <button
              type="button"
              {...part('chip')}
              data-testid="plugin-graph-edges-all"
              onClick={(): void => {
                setHiddenEdgeKinds([]);
                setHiddenConfidences([]);
              }}
              className="inline-flex min-h-6 items-center gap-1 rounded-pill px-2.5 py-1 text-xs font-medium text-primary transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45"
            >
              {t('pluginView.graph.allEdges')}
            </button>
          ) : null}
        </div>
      ) : null}

      {mode === 'graph' ? (
        <div
          {...part('graph-canvas')}
          tabIndex={0}
          data-testid="plugin-graph-canvas"
          data-layout={layout.resolvedLayout}
          onKeyDown={handleCanvasKeyDown}
          className="relative h-96 min-h-72 w-full overflow-hidden rounded-lg border border-border bg-canvas select-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45"
        >
          <svg
            ref={svgRef}
            role="img"
            aria-label={t('pluginView.graph.canvasLabel')}
            data-testid="plugin-graph-svg"
            viewBox={`0 0 ${String(VIEWPORT_WIDTH)} ${String(VIEWPORT_HEIGHT)}`}
            onPointerDown={handlePointerDown}
            onPointerMove={handlePointerMove}
            onPointerUp={endDrag}
            onPointerCancel={endDrag}
            className={cn('h-full w-full touch-none', dragging ? 'cursor-grabbing' : 'cursor-grab')}
          >
            <defs>
              {EDGE_MARKERS.map(({ key, fill }) => (
                <marker
                  key={key}
                  id={`${markerPrefix}-arr-${key}`}
                  viewBox="0 0 10 10"
                  refX="8.5"
                  refY="5"
                  markerWidth="6"
                  markerHeight="6"
                  orient="auto-start-reverse"
                >
                  <path d="M 1 1.5 L 9 5 L 1 8.5 z" fill={fill} />
                </marker>
              ))}
              <pattern
                id={`${markerPrefix}-dots`}
                width="20"
                height="20"
                patternUnits="userSpaceOnUse"
              >
                <circle cx="1.5" cy="1.5" r="1" fill="var(--canvas-dots)" opacity="0.45" />
              </pattern>
            </defs>

            <rect width={VIEWPORT_WIDTH} height={VIEWPORT_HEIGHT} fill={`url(#${markerPrefix}-dots)`} />

            <g transform={`translate(${String(transform.tx)} ${String(transform.ty)}) scale(${String(transform.scale)})`}>
              {layout.clusters.map((cluster) => {
                const token = groupColor(cluster.group);
                const hullTitle = cluster.label ?? t('pluginView.graph.group', { n: formatNumber(cluster.group, locale) });
                return (
                  <g key={cluster.group} data-testid={`plugin-graph-cluster-${String(cluster.group)}`}>
                    <rect
                      x={cluster.x}
                      y={cluster.y}
                      width={cluster.width}
                      height={cluster.height}
                      rx={14}
                      ry={14}
                      fill={token}
                      fillOpacity={0.07}
                      stroke={token}
                      strokeOpacity={0.28}
                      strokeWidth={1.25}
                    />
                    <text
                      x={cluster.x + 12}
                      y={cluster.y + 18}
                      fontSize={11}
                      fontWeight={600}
                      fill="var(--canvas-muted-foreground)"
                    >
                      {truncateLabel(hullTitle, 28)}
                    </text>
                  </g>
                );
              })}

              {renderedEdges.map((pe) => {
                const source = layout.nodeById.get(pe.fromId);
                const target = layout.nodeById.get(pe.toId);
                if (source === undefined || target === undefined) return null;
                const visual = resolveEdgeVisual(pe.edge);
                const geom = computeEdgePath(pe, source, target);
                const touchesHover =
                  highlightedNode !== null &&
                  (pe.fromId === highlightedNode.node.id || pe.toId === highlightedNode.node.id);
                const matchesSearch =
                  matchedIds === null || (matchedIds.has(pe.fromId) && matchedIds.has(pe.toId));
                const opacity = highlightedNode !== null
                  ? touchesHover
                    ? 1
                    : 0.14
                  : matchesSearch
                    ? visual.baseOpacity
                    : 0.18;
                const showLabel = pe.edge.label != null && (touchesHover || pe.edge.emphasis === true || showAllEdgeLabels);

                return (
                  <g
                    key={pe.index}
                    data-testid={`plugin-graph-edge-${String(pe.index)}`}
                    data-edge-kind={pe.edge.kind ?? ''}
                    data-edge-confidence={pe.edge.confidence ?? ''}
                    className="transition-opacity duration-150"
                    opacity={opacity}
                  >
                    <path
                      d={geom.d}
                      fill="none"
                      stroke={touchesHover ? 'var(--edge-hover)' : visual.stroke}
                      strokeWidth={touchesHover ? visual.strokeWidth + 0.6 : visual.strokeWidth}
                      strokeDasharray={visual.dashArray}
                      strokeLinecap="round"
                      markerEnd={`url(#${markerPrefix}-arr-${visual.marker})`}
                    />
                    {showLabel ? (
                      <text
                        x={geom.labelX}
                        y={geom.labelY}
                        textAnchor="middle"
                        fontSize={10}
                        fill="var(--canvas-muted-foreground)"
                      >
                        {truncateLabel(pe.edge.label ?? '', 20)}
                      </text>
                    ) : null}
                  </g>
                );
              })}

              {layout.nodes.map((pn) => {
                const { node } = pn;
                const isFocus = data.focus != null && node.id === data.focus;
                const isHovered = activeHover?.node.id === node.id;
                const isPinned = pinnedNode?.node.id === node.id;
                const isNeighbor = hoverNeighbors === null || hoverNeighbors.has(node.id);
                const isSearchMatch = matchedIds === null || matchedIds.has(node.id);
                const dimmed = (highlightedNode !== null && !isNeighbor) || !isSearchMatch;
                const accentToken = node.tone != null
                  ? TONE_COLOR_TOKEN[node.tone]
                  : node.group != null
                    ? groupColor(node.group)
                    : isFocus
                      ? 'var(--primary)'
                      : 'var(--port-border)';
                const interactive = node.open == null || (ctx !== null && !ctx.busy);
                const isHub = isFocus || pn.normalizedWeight >= 0.65;

                return (
                  <g
                    key={node.id}
                    data-graph-node="true"
                    data-testid={`plugin-graph-node-${node.id}`}
                    transform={`translate(${String(pn.x)} ${String(pn.y)})`}
                    opacity={dimmed ? 0.22 : 1}
                    role="button"
                    tabIndex={0}
                    aria-pressed={node.open == null ? isPinned : undefined}
                    aria-label={node.subtitle != null ? `${node.label} — ${node.subtitle}` : node.label}
                    onMouseEnter={(): void => { setHoveredId(node.id); }}
                    onMouseLeave={(): void => { setHoveredId((cur) => (cur === node.id ? null : cur)); }}
                    onFocus={(): void => { setHoveredId(node.id); }}
                    onBlur={(): void => { setHoveredId((cur) => (cur === node.id ? null : cur)); }}
                    onClick={(e): void => {
                      e.stopPropagation();
                      handleNodeActivate(node);
                    }}
                    onKeyDown={(e): void => {
                      if (e.key === 'Enter' || e.key === ' ') {
                        e.preventDefault();
                        handleNodeActivate(node);
                      }
                    }}
                    className={cn(
                      'transition-opacity duration-150 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring',
                      interactive ? 'cursor-pointer' : 'cursor-default',
                    )}
                  >
                    {isFocus ? (
                      <g data-testid="plugin-graph-focus-halo">
                        <circle
                          r={pn.radius + 9}
                          fill="none"
                          stroke="var(--primary)"
                          strokeWidth={1.25}
                          strokeDasharray="3 3"
                          strokeOpacity={0.55}
                        />
                        <circle
                          r={pn.radius + 4}
                          fill="none"
                          stroke="var(--primary)"
                          strokeWidth={1.75}
                          strokeOpacity={0.85}
                        />
                      </g>
                    ) : isHub || isHovered || isPinned || (matchedIds !== null && isSearchMatch) ? (
                      <circle
                        r={pn.radius + 5}
                        fill="none"
                        stroke={isHovered || isPinned ? 'var(--primary)' : accentToken}
                        strokeWidth={isHovered || isPinned ? 2 : 1.25}
                        strokeOpacity={isHovered || isPinned ? 0.9 : 0.45}
                      />
                    ) : null}
                    <circle
                      r={pn.radius}
                      fill="var(--card)"
                      stroke={accentToken}
                      strokeWidth={isFocus || isHovered || isPinned ? 2.5 : 1.75}
                    />
                    <circle
                      r={Math.max(3.5, round1(pn.radius * 0.28))}
                      fill={accentToken}
                      fillOpacity={0.85}
                    />
                    <text
                      y={pn.radius + 14}
                      textAnchor="middle"
                      fontSize={isFocus || isHub ? 11.5 : 10.5}
                      fontWeight={isFocus || isHub ? 600 : 500}
                      fill="var(--canvas-foreground)"
                    >
                      {truncateLabel(node.label, 22)}
                    </text>
                    {showInlineMetrics && node.metrics != null ? (
                      <text
                        y={pn.radius + 26}
                        textAnchor="middle"
                        fontSize={9.5}
                        fill="var(--canvas-muted-foreground)"
                      >
                        {truncateLabel(node.metrics, 22)}
                      </text>
                    ) : null}
                  </g>
                );
              })}
            </g>
          </svg>

          {activeHover !== null ? (
            <div
              {...part('tooltip')}
              data-testid="plugin-graph-tooltip"
              className="pointer-events-none absolute top-3 right-3 z-10 max-w-64 space-y-1 rounded-md border border-border bg-popover px-3 py-2 text-xs text-popover-foreground shadow-pop"
            >
              <div className="flex flex-wrap items-center gap-1.5">
                <ToneDot tone={activeHover.node.tone} />
                <span className="font-medium break-words text-popover-foreground">{activeHover.node.label}</span>
                {activeHover.node.badge != null ? (
                  <Badge tone={activeHover.node.badge.tone ?? 'neutral'}>{activeHover.node.badge.label}</Badge>
                ) : null}
              </div>
              {activeHover.node.subtitle != null ? (
                <p className="break-all font-mono text-2xs text-muted-foreground">{activeHover.node.subtitle}</p>
              ) : null}
              {activeHover.node.metrics != null ? (
                <p className="font-mono text-2xs text-foreground tabular-nums">{activeHover.node.metrics}</p>
              ) : null}
              <p className="text-2xs text-muted-foreground tabular-nums">
                {t('pluginView.graph.neighbors', {
                  inCount: formatNumber(activeHover.inDegree, locale),
                  outCount: formatNumber(activeHover.outDegree, locale),
                })}
                {activeHover.node.group_label != null ? ` · ${activeHover.node.group_label}` : ''}
              </p>
              {activeHover.node.open != null ? (
                <p className="text-2xs text-primary">{t('pluginView.graph.openHint')}</p>
              ) : (
                <p className="text-2xs text-muted-foreground">{t('pluginView.graph.pinHint')}</p>
              )}
            </div>
          ) : null}

          {showMinimap ? (
            <div
              {...part('minimap')}
              data-testid="plugin-graph-minimap"
              className="absolute right-3 bottom-3 z-10 h-24 w-36 overflow-hidden rounded-md border border-border bg-popover/90 shadow-pop"
            >
              <svg
                role="button"
                tabIndex={0}
                aria-label={t('pluginView.graph.minimap')}
                data-testid="plugin-graph-minimap-svg"
                viewBox={`${String(miniMinX)} ${String(miniMinY)} ${String(miniW)} ${String(miniH)}`}
                onClick={handleMinimapClick}
                onKeyDown={(e): void => {
                  if (e.key === 'Enter' || e.key === ' ') {
                    e.preventDefault();
                    fitView();
                  }
                }}
                className="h-full w-full cursor-pointer focus-visible:outline-2 focus-visible:outline-ring"
              >
                {layout.clusters.map((cluster) => (
                  <rect
                    key={cluster.group}
                    x={cluster.x}
                    y={cluster.y}
                    width={cluster.width}
                    height={cluster.height}
                    rx={12}
                    fill={groupColor(cluster.group)}
                    fillOpacity={0.14}
                  />
                ))}
                {layout.nodes.map((pn) => {
                  const isFocus = data.focus != null && pn.node.id === data.focus;
                  const fill = isFocus
                    ? 'var(--primary)'
                    : pn.node.group != null
                      ? groupColor(pn.node.group)
                      : 'var(--minimap-node)';
                  return (
                    <circle
                      key={pn.node.id}
                      cx={pn.x}
                      cy={pn.y}
                      r={Math.max(6, round1(miniW * 0.014))}
                      fill={fill}
                    />
                  );
                })}
                <rect
                  data-testid="plugin-graph-minimap-viewport"
                  x={viewWorldX}
                  y={viewWorldY}
                  width={viewWorldW}
                  height={viewWorldH}
                  fill="var(--minimap-mask)"
                  fillOpacity={0.16}
                  stroke="var(--primary)"
                  strokeWidth={Math.max(2, round1(miniW * 0.012))}
                />
              </svg>
            </div>
          ) : null}
        </div>
      ) : (
        <GraphListPanel
          data={data}
          nodes={matchedIds === null ? visibleNodes : visibleNodes.filter((n) => matchedIds.has(n.id))}
          edges={visibleEdges}
          place={place}
        />
      )}

      {mode === 'graph' && pinnedNode !== null ? (
        <div
          {...part('card')}
          data-testid="plugin-graph-pinned-node"
          className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-card px-3 py-2 text-xs"
        >
          <div className="flex min-w-0 flex-wrap items-center gap-2">
            <ToneDot tone={pinnedNode.node.tone} />
            <span className="font-medium break-words text-foreground">{pinnedNode.node.label}</span>
            {pinnedNode.node.badge != null ? (
              <Badge tone={pinnedNode.node.badge.tone ?? 'neutral'}>{pinnedNode.node.badge.label}</Badge>
            ) : null}
            {pinnedNode.node.subtitle != null ? (
              <span className="break-all font-mono text-2xs text-muted-foreground">{pinnedNode.node.subtitle}</span>
            ) : null}
            {pinnedNode.node.metrics != null ? (
              <span className="font-mono text-2xs text-foreground tabular-nums">{pinnedNode.node.metrics}</span>
            ) : null}
            <span className="text-2xs text-muted-foreground tabular-nums">
              {t('pluginView.graph.neighbors', {
                inCount: formatNumber(pinnedNode.inDegree, locale),
                outCount: formatNumber(pinnedNode.outDegree, locale),
              })}
              {pinnedNode.node.group_label != null ? ` · ${pinnedNode.node.group_label}` : ''}
            </span>
          </div>
          <Button
            variant="ghost"
            size="icon-sm"
            ariaLabel={t('pluginView.graph.unpinNode')}
            title={t('pluginView.graph.unpinNode')}
            testId="plugin-graph-pinned-close"
            onClick={(): void => { setPinnedNodeId(null); }}
          >
            <Icon name="x" className="size-3.5" aria-hidden="true" />
          </Button>
        </div>
      ) : null}

      <InlineSlot places={nodePlaces} />

      {data.nodes.length > MAX_DRAWN_ITEMS ? (
        <p className="text-xs text-muted-foreground tabular-nums">
          {t('pluginView.showing', {
            shown: formatNumber(MAX_DRAWN_ITEMS, locale),
            total: formatNumber(data.nodes.length, locale),
          })}
        </p>
      ) : null}
    </div>
  );
}
