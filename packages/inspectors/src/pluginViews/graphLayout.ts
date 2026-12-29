import type { PluginGraphEdge, PluginGraphLayout, PluginGraphNode } from '@prometheon/contracts';

/** Resolved concrete layout mode after evaluating `'auto'`. */
export type ResolvedGraphLayout = 'radial' | 'layered' | 'clustered';

export interface PositionedGraphNode {
  readonly node: PluginGraphNode;
  readonly x: number;
  readonly y: number;
  readonly radius: number;
  /** Ring index (`radial`), layer column (`layered`), or cluster id (`clustered`). */
  readonly tier: number;
  readonly group: number;
  readonly normalizedWeight: number;
  readonly inDegree: number;
  readonly outDegree: number;
}

export interface PositionedGraphEdge {
  readonly edge: PluginGraphEdge;
  readonly index: number;
  readonly fromId: string;
  readonly toId: string;
  readonly isSelfLoop: boolean;
  /** Perpendicular quadratic control offset in SVG units (0 for straight single edges). */
  readonly curveOffset: number;
}

export interface GraphClusterHull {
  readonly group: number;
  readonly label: string | null;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly nodeCount: number;
  readonly colorIndex: number;
}

export interface GraphBounds {
  readonly minX: number;
  readonly minY: number;
  readonly maxX: number;
  readonly maxY: number;
  readonly width: number;
  readonly height: number;
}

export interface GraphLayoutOptions {
  readonly focus: string | null;
  readonly layout: PluginGraphLayout;
}

export interface GraphLayoutResult {
  readonly resolvedLayout: ResolvedGraphLayout;
  readonly nodes: readonly PositionedGraphNode[];
  readonly nodeById: ReadonlyMap<string, PositionedGraphNode>;
  readonly edges: readonly PositionedGraphEdge[];
  readonly clusters: readonly GraphClusterHull[];
  readonly bounds: GraphBounds;
}

export interface GraphEdgePathGeometry {
  readonly d: string;
  readonly startX: number;
  readonly startY: number;
  readonly ctrlX: number;
  readonly ctrlY: number;
  readonly endX: number;
  readonly endY: number;
  readonly labelX: number;
  readonly labelY: number;
}

const MIN_RADIUS = 13;
const MAX_RADIUS = 25;
const FOCUS_MIN_RADIUS = 20;
const RADIAL_RING_STEP = 124;
const RADIAL_MIN_ARC_GAP = 86;
const LAYER_X_STEP = 200;
const LAYER_Y_STEP = 96;
const CLUSTER_RING_STEP = 88;
const CLUSTER_MIN_ARC_GAP = 82;
const CLUSTER_HULL_PAD_X = 48;
const CLUSTER_HULL_PAD_TOP = 54;
const CLUSTER_HULL_PAD_BOTTOM = 44;
const CLUSTER_GAP = 56;
const LABEL_CLEARANCE_X = 68;
const LABEL_CLEARANCE_Y = 44;
const PARALLEL_CURVE_STEP = 36;

function round1(value: number): number {
  return Math.round(value * 10) / 10;
}

function compareText(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

interface GraphTopology {
  readonly validEdges: readonly { readonly edge: PluginGraphEdge; readonly index: number }[];
  readonly inDegree: ReadonlyMap<string, number>;
  readonly outDegree: ReadonlyMap<string, number>;
  readonly outgoing: ReadonlyMap<string, readonly string[]>;
  readonly undirected: ReadonlyMap<string, readonly string[]>;
  readonly normalizedWeights: ReadonlyMap<string, number>;
}

function buildTopology(
  nodes: readonly PluginGraphNode[],
  edges: readonly PluginGraphEdge[],
): GraphTopology {
  const idSet = new Set(nodes.map((n) => n.id));
  const inDegree = new Map<string, number>();
  const outDegree = new Map<string, number>();
  const outgoing = new Map<string, string[]>();
  const undirected = new Map<string, string[]>();
  for (const node of nodes) {
    inDegree.set(node.id, 0);
    outDegree.set(node.id, 0);
    outgoing.set(node.id, []);
    undirected.set(node.id, []);
  }
  const validEdges: { readonly edge: PluginGraphEdge; readonly index: number }[] = [];
  for (let i = 0; i < edges.length; i += 1) {
    const edge = edges[i];
    if (edge === undefined || !idSet.has(edge.from) || !idSet.has(edge.to)) continue;
    validEdges.push({ edge, index: i });
    if (edge.from !== edge.to) {
      outDegree.set(edge.from, (outDegree.get(edge.from) ?? 0) + 1);
      inDegree.set(edge.to, (inDegree.get(edge.to) ?? 0) + 1);
      outgoing.get(edge.from)?.push(edge.to);
      undirected.get(edge.from)?.push(edge.to);
      undirected.get(edge.to)?.push(edge.from);
    }
  }

  let maxWeight = 0;
  let hasExplicitWeight = false;
  for (const node of nodes) {
    const w = node.weight;
    if (typeof w === 'number' && Number.isFinite(w) && w >= 0) {
      hasExplicitWeight = true;
      if (w > maxWeight) maxWeight = w;
    }
  }
  const normalizedWeights = new Map<string, number>();
  for (const node of nodes) {
    const raw = node.weight;
    if (hasExplicitWeight && typeof raw === 'number' && Number.isFinite(raw) && raw >= 0) {
      // Values already in [0, 1] are kept directly; larger raw scales normalize by maxWeight.
      const norm = maxWeight > 1 ? raw / maxWeight : raw;
      normalizedWeights.set(node.id, Math.max(0, Math.min(1, norm)));
    } else {
      normalizedWeights.set(node.id, 0);
    }
  }
  return { validEdges, inDegree, outDegree, outgoing, undirected, normalizedWeights };
}

function hasDirectedCycle(
  nodes: readonly PluginGraphNode[],
  outgoing: ReadonlyMap<string, readonly string[]>,
): boolean {
  // 0 = unvisited, 1 = visiting, 2 = done
  const state = new Map<string, number>();
  for (const node of nodes) {
    if ((state.get(node.id) ?? 0) !== 0) continue;
    const stack: { readonly id: string; nextIdx: number }[] = [{ id: node.id, nextIdx: 0 }];
    state.set(node.id, 1);
    while (stack.length > 0) {
      const top = stack[stack.length - 1];
      if (top === undefined) break;
      const neighbors = outgoing.get(top.id) ?? [];
      if (top.nextIdx >= neighbors.length) {
        state.set(top.id, 2);
        stack.pop();
        continue;
      }
      const next = neighbors[top.nextIdx];
      top.nextIdx += 1;
      if (next === undefined) continue;
      const st = state.get(next) ?? 0;
      if (st === 1) return true;
      if (st === 0) {
        state.set(next, 1);
        stack.push({ id: next, nextIdx: 0 });
      }
    }
  }
  return false;
}

function resolveLayoutMode(
  requested: PluginGraphLayout,
  nodes: readonly PluginGraphNode[],
  topo: GraphTopology,
  focus: string | null,
): ResolvedGraphLayout {
  if (requested === 'radial' || requested === 'layered' || requested === 'clustered') {
    return requested;
  }
  if (focus !== null && topo.inDegree.has(focus)) {
    return 'radial';
  }
  const distinctGroups = new Set<number>();
  for (const node of nodes) {
    if (node.group != null) distinctGroups.add(node.group);
  }
  const cyclic = hasDirectedCycle(nodes, topo.outgoing);
  if (distinctGroups.size >= 2) {
    return 'clustered';
  }
  if (topo.validEdges.length > 0 && !cyclic) {
    return 'layered';
  }
  return 'radial';
}

function nodeRadius(normalizedWeight: number, isFocus: boolean): number {
  const scaled = MIN_RADIUS + normalizedWeight * (MAX_RADIUS - MIN_RADIUS);
  const clamped = isFocus ? Math.max(FOCUS_MIN_RADIUS, scaled) : scaled;
  return round1(clamped);
}

function pickHubNode(nodes: readonly PluginGraphNode[], topo: GraphTopology): string | null {
  let best: PluginGraphNode | null = null;
  let bestScore = -1;
  for (const node of nodes) {
    const deg = (topo.inDegree.get(node.id) ?? 0) + (topo.outDegree.get(node.id) ?? 0);
    const weight = topo.normalizedWeights.get(node.id) ?? 0;
    const score = weight * 1000 + deg;
    if (
      best === null ||
      score > bestScore ||
      (score === bestScore && compareText(node.id, best.id) < 0)
    ) {
      best = node;
      bestScore = score;
    }
  }
  return best?.id ?? null;
}

function layoutRadial(
  nodes: readonly PluginGraphNode[],
  topo: GraphTopology,
  focus: string | null,
): { readonly coords: Map<string, { readonly x: number; readonly y: number; readonly tier: number }>; readonly clusters: readonly GraphClusterHull[] } {
  const centerId = (focus !== null && topo.inDegree.has(focus) ? focus : pickHubNode(nodes, topo));
  const rings = new Map<string, number>();

  if (centerId !== null) {
    rings.set(centerId, 0);
    const hasExplicitGroups = nodes.some((n) => n.group != null);
    if (hasExplicitGroups) {
      for (const node of nodes) {
        if (node.id === centerId) continue;
        const g = node.group;
        rings.set(node.id, g != null ? Math.max(1, g) : 1);
      }
    } else {
      // BFS hop distance from center
      const queue: string[] = [centerId];
      let head = 0;
      let maxHop = 0;
      while (head < queue.length) {
        const cur = queue[head];
        head += 1;
        if (cur === undefined) break;
        const dist = rings.get(cur) ?? 0;
        for (const nbr of topo.undirected.get(cur) ?? []) {
          if (!rings.has(nbr)) {
            const nextDist = dist + 1;
            rings.set(nbr, nextDist);
            if (nextDist > maxHop) maxHop = nextDist;
            queue.push(nbr);
          }
        }
      }
      const outer = Math.max(1, maxHop + 1);
      for (const node of nodes) {
        if (!rings.has(node.id)) rings.set(node.id, outer);
      }
    }
  }

  const byRing = new Map<number, PluginGraphNode[]>();
  for (const node of nodes) {
    const r = rings.get(node.id) ?? 0;
    const bucket = byRing.get(r);
    if (bucket === undefined) byRing.set(r, [node]);
    else bucket.push(node);
  }

  const coords = new Map<string, { readonly x: number; readonly y: number; readonly tier: number }>();
  const angleById = new Map<string, number>();
  const sortedRings = [...byRing.keys()].sort((a, b) => a - b);
  let prevRadius = 0;

  for (const ring of sortedRings) {
    const members = byRing.get(ring) ?? [];
    if (ring === 0 && members.length === 1) {
      const center = members[0];
      if (center !== undefined) {
        coords.set(center.id, { x: 0, y: 0, tier: 0 });
        angleById.set(center.id, 0);
      }
      continue;
    }

    // Order nodes in outer rings by mean angle of already-placed neighbors to reduce crossings.
    const scored = members.map((node) => {
      let sumSin = 0;
      let sumCos = 0;
      let count = 0;
      for (const nbr of topo.undirected.get(node.id) ?? []) {
        const a = angleById.get(nbr);
        if (a !== undefined) {
          sumSin += Math.sin(a);
          sumCos += Math.cos(a);
          count += 1;
        }
      }
      const targetAngle = count > 0 ? Math.atan2(sumSin / count, sumCos / count) : 0;
      return { node, hasAnchor: count > 0, targetAngle };
    });
    scored.sort((a, b) => {
      if (a.hasAnchor !== b.hasAnchor) return a.hasAnchor ? -1 : 1;
      if (a.hasAnchor && Math.abs(a.targetAngle - b.targetAngle) > 1e-4) {
        return a.targetAngle - b.targetAngle;
      }
      return compareText(a.node.id, b.node.id);
    });

    const minCircumferenceRadius = (scored.length * RADIAL_MIN_ARC_GAP) / (2 * Math.PI);
    const radius = Math.max(prevRadius + RADIAL_RING_STEP, minCircumferenceRadius);
    prevRadius = radius;
    const step = (2 * Math.PI) / Math.max(1, scored.length);
    const startAngle = -Math.PI / 2;

    for (let i = 0; i < scored.length; i += 1) {
      const item = scored[i];
      if (item === undefined) continue;
      const angle = startAngle + i * step;
      angleById.set(item.node.id, angle);
      coords.set(item.node.id, {
        x: round1(Math.cos(angle) * radius),
        y: round1(Math.sin(angle) * radius),
        tier: ring,
      });
    }
  }

  return { coords, clusters: [] };
}

function layoutLayered(
  nodes: readonly PluginGraphNode[],
  topo: GraphTopology,
): { readonly coords: Map<string, { readonly x: number; readonly y: number; readonly tier: number }>; readonly clusters: readonly GraphClusterHull[] } {
  const remainingIn = new Map<string, number>();
  const orderIndex = new Map<string, number>();
  for (let i = 0; i < nodes.length; i += 1) {
    const node = nodes[i];
    if (node === undefined) continue;
    remainingIn.set(node.id, topo.inDegree.get(node.id) ?? 0);
    orderIndex.set(node.id, i);
  }

  const layerOf = new Map<string, number>();
  const visited = new Set<string>();
  const ready: string[] = [];
  for (const node of nodes) {
    if ((remainingIn.get(node.id) ?? 0) === 0) ready.push(node.id);
  }
  ready.sort((a, b) => (orderIndex.get(a) ?? 0) - (orderIndex.get(b) ?? 0));
  let readyHead = 0;

  while (visited.size < nodes.length) {
    let nextId = readyHead < ready.length ? ready[readyHead++] : undefined;
    if (nextId === undefined) {
      // Deterministic cycle break: pick unvisited node with smallest remaining in-degree.
      let bestId: string | null = null;
      let bestIn = Number.POSITIVE_INFINITY;
      for (const node of nodes) {
        if (visited.has(node.id)) continue;
        const deg = remainingIn.get(node.id) ?? 0;
        if (deg < bestIn) {
          bestIn = deg;
          bestId = node.id;
        }
      }
      if (bestId === null) break;
      nextId = bestId;
    }
    if (visited.has(nextId)) continue;
    visited.add(nextId);
    const curLayer = layerOf.get(nextId) ?? 0;
    layerOf.set(nextId, curLayer);

    for (const target of topo.outgoing.get(nextId) ?? []) {
      if (visited.has(target)) continue;
      const prevLayer = layerOf.get(target) ?? 0;
      if (curLayer + 1 > prevLayer) layerOf.set(target, curLayer + 1);
      const nextIn = Math.max(0, (remainingIn.get(target) ?? 0) - 1);
      remainingIn.set(target, nextIn);
      if (nextIn === 0) {
        ready.push(target);
      }
    }
  }

  const byLayer = new Map<number, PluginGraphNode[]>();
  for (const node of nodes) {
    const l = layerOf.get(node.id) ?? 0;
    const list = byLayer.get(l);
    if (list === undefined) byLayer.set(l, [node]);
    else list.push(node);
  }

  // Incoming adjacency for barycenter vertical ordering across layers.
  const incoming = new Map<string, string[]>();
  for (const { edge } of topo.validEdges) {
    if (edge.from === edge.to) continue;
    const list = incoming.get(edge.to);
    if (list === undefined) incoming.set(edge.to, [edge.from]);
    else list.push(edge.from);
  }

  const coords = new Map<string, { readonly x: number; readonly y: number; readonly tier: number }>();
  const yById = new Map<string, number>();
  const sortedLayers = [...byLayer.keys()].sort((a, b) => a - b);

  for (const layer of sortedLayers) {
    const members = byLayer.get(layer) ?? [];
    const ordered = members.map((node) => {
      const preds = incoming.get(node.id) ?? [];
      let sumY = 0;
      let count = 0;
      for (const pred of preds) {
        const py = yById.get(pred);
        if (py !== undefined) {
          sumY += py;
          count += 1;
        }
      }
      return {
        node,
        hasAnchor: count > 0,
        baryY: count > 0 ? sumY / count : (orderIndex.get(node.id) ?? 0),
      };
    });
    ordered.sort((a, b) => {
      if (a.hasAnchor !== b.hasAnchor) return a.hasAnchor ? -1 : 1;
      if (Math.abs(a.baryY - b.baryY) > 1e-4) return a.baryY - b.baryY;
      return compareText(a.node.id, b.node.id);
    });

    const totalHeight = (ordered.length - 1) * LAYER_Y_STEP;
    const startY = -totalHeight / 2;
    const x = round1(layer * LAYER_X_STEP);
    for (let i = 0; i < ordered.length; i += 1) {
      const item = ordered[i];
      if (item === undefined) continue;
      const y = round1(startY + i * LAYER_Y_STEP);
      yById.set(item.node.id, y);
      coords.set(item.node.id, { x, y, tier: layer });
    }
  }

  return { coords, clusters: [] };
}

interface LocalCluster {
  readonly group: number;
  readonly label: string | null;
  readonly members: readonly { readonly node: PluginGraphNode; readonly lx: number; readonly ly: number }[];
  readonly minX: number;
  readonly minY: number;
  readonly width: number;
  readonly height: number;
}

function layoutClustered(
  nodes: readonly PluginGraphNode[],
  topo: GraphTopology,
): { readonly coords: Map<string, { readonly x: number; readonly y: number; readonly tier: number }>; readonly clusters: readonly GraphClusterHull[] } {
  const byGroup = new Map<number, PluginGraphNode[]>();
  const labelByGroup = new Map<number, string>();
  for (const node of nodes) {
    const g = node.group ?? 0;
    const bucket = byGroup.get(g);
    if (bucket === undefined) byGroup.set(g, [node]);
    else bucket.push(node);
    if (node.group_label != null && node.group_label.trim() !== '' && !labelByGroup.has(g)) {
      labelByGroup.set(g, node.group_label);
    }
  }

  const sortedGroups = [...byGroup.keys()].sort((a, b) => a - b);
  const localClusters: LocalCluster[] = [];

  for (const group of sortedGroups) {
    const members = [...(byGroup.get(group) ?? [])];
    // Highest-weight / highest-degree hub sits at cluster center.
    members.sort((a, b) => {
      const wa = topo.normalizedWeights.get(a.id) ?? 0;
      const wb = topo.normalizedWeights.get(b.id) ?? 0;
      if (Math.abs(wb - wa) > 1e-6) return wb - wa;
      const da = (topo.inDegree.get(a.id) ?? 0) + (topo.outDegree.get(a.id) ?? 0);
      const db = (topo.inDegree.get(b.id) ?? 0) + (topo.outDegree.get(b.id) ?? 0);
      if (db !== da) return db - da;
      return compareText(a.id, b.id);
    });

    const placed: { readonly node: PluginGraphNode; readonly lx: number; readonly ly: number }[] = [];
    if (members.length === 1 && members[0] !== undefined) {
      placed.push({ node: members[0], lx: 0, ly: 0 });
    } else if (members.length > 1) {
      const hub = members[0];
      if (hub !== undefined) placed.push({ node: hub, lx: 0, ly: 0 });
      const rest = members.slice(1);
      let cursor = 0;
      let ringIdx = 1;
      let prevR = 0;
      while (cursor < rest.length) {
        const capacity = Math.max(6, Math.floor((2 * Math.PI * (prevR + CLUSTER_RING_STEP)) / CLUSTER_MIN_ARC_GAP));
        const slice = rest.slice(cursor, cursor + capacity);
        const minR = (slice.length * CLUSTER_MIN_ARC_GAP) / (2 * Math.PI);
        const r = Math.max(prevR + CLUSTER_RING_STEP, minR);
        prevR = r;
        const step = (2 * Math.PI) / Math.max(1, slice.length);
        const offsetAngle = -Math.PI / 2 + (ringIdx % 2 === 0 ? step / 2 : 0);
        for (let i = 0; i < slice.length; i += 1) {
          const item = slice[i];
          if (item === undefined) continue;
          const a = offsetAngle + i * step;
          placed.push({ node: item, lx: round1(Math.cos(a) * r), ly: round1(Math.sin(a) * r) });
        }
        cursor += slice.length;
        ringIdx += 1;
      }
    }

    let minX = Number.POSITIVE_INFINITY;
    let maxX = Number.NEGATIVE_INFINITY;
    let minY = Number.POSITIVE_INFINITY;
    let maxY = Number.NEGATIVE_INFINITY;
    for (const p of placed) {
      if (p.lx < minX) minX = p.lx;
      if (p.lx > maxX) maxX = p.lx;
      if (p.ly < minY) minY = p.ly;
      if (p.ly > maxY) maxY = p.ly;
    }
    const hullMinX = minX - CLUSTER_HULL_PAD_X;
    const hullMaxX = maxX + CLUSTER_HULL_PAD_X;
    const hullMinY = minY - CLUSTER_HULL_PAD_TOP;
    const hullMaxY = maxY + CLUSTER_HULL_PAD_BOTTOM;
    localClusters.push({
      group,
      label: labelByGroup.get(group) ?? null,
      members: placed,
      minX: hullMinX,
      minY: hullMinY,
      width: Math.max(160, hullMaxX - hullMinX),
      height: Math.max(132, hullMaxY - hullMinY),
    });
  }

  // Deterministic grid-shelf packing so cluster hulls never overlap.
  const cols = Math.max(1, Math.ceil(Math.sqrt(localClusters.length)));
  const coords = new Map<string, { readonly x: number; readonly y: number; readonly tier: number }>();
  const clusters: GraphClusterHull[] = [];

  let cursorY = 0;
  for (let rowStart = 0; rowStart < localClusters.length; rowStart += cols) {
    const rowSlice = localClusters.slice(rowStart, rowStart + cols);
    let cursorX = 0;
    let rowHeight = 0;
    for (let c = 0; c < rowSlice.length; c += 1) {
      const cluster = rowSlice[c];
      if (cluster === undefined) continue;
      const offsetX = cursorX - cluster.minX;
      const offsetY = cursorY - cluster.minY;
      for (const m of cluster.members) {
        coords.set(m.node.id, {
          x: round1(m.lx + offsetX),
          y: round1(m.ly + offsetY),
          tier: cluster.group,
        });
      }
      clusters.push({
        group: cluster.group,
        label: cluster.label,
        x: round1(cursorX),
        y: round1(cursorY),
        width: round1(cluster.width),
        height: round1(cluster.height),
        nodeCount: cluster.members.length,
        colorIndex: ((cluster.group % 10) + 10) % 10,
      });
      cursorX += cluster.width + CLUSTER_GAP;
      if (cluster.height > rowHeight) rowHeight = cluster.height;
    }
    cursorY += rowHeight + CLUSTER_GAP;
  }

  return { coords, clusters };
}

function positionEdges(
  validEdges: readonly { readonly edge: PluginGraphEdge; readonly index: number }[],
): readonly PositionedGraphEdge[] {
  const pairGroups = new Map<string, { readonly edge: PluginGraphEdge; readonly index: number }[]>();
  const out: PositionedGraphEdge[] = [];

  for (const entry of validEdges) {
    if (entry.edge.from === entry.edge.to) {
      out.push({
        edge: entry.edge,
        index: entry.index,
        fromId: entry.edge.from,
        toId: entry.edge.to,
        isSelfLoop: true,
        curveOffset: 0,
      });
      continue;
    }
    const a = entry.edge.from;
    const b = entry.edge.to;
    const key = compareText(a, b) <= 0 ? `${a}\0${b}` : `${b}\0${a}`;
    const list = pairGroups.get(key);
    if (list === undefined) pairGroups.set(key, [entry]);
    else list.push(entry);
  }

  for (const group of pairGroups.values()) {
    const count = group.length;
    for (let i = 0; i < count; i += 1) {
      const entry = group[i];
      if (entry === undefined) continue;
      let offset = 0;
      if (count > 1) {
        const centered = i - (count - 1) / 2;
        const sign = compareText(entry.edge.from, entry.edge.to) <= 0 ? 1 : -1;
        offset = round1(centered * PARALLEL_CURVE_STEP * sign);
      }
      out.push({
        edge: entry.edge,
        index: entry.index,
        fromId: entry.edge.from,
        toId: entry.edge.to,
        isSelfLoop: false,
        curveOffset: offset,
      });
    }
  }

  out.sort((a, b) => a.index - b.index);
  return out;
}

/**
 * Pure deterministic graph layout engine supporting `'auto'`, `'radial'`, `'layered'`, and
 * `'clustered'`. Produces collision-free coordinates, cluster hull geometry, and exact bounds.
 */
export function computeGraphLayout(
  nodes: readonly PluginGraphNode[],
  edges: readonly PluginGraphEdge[],
  options: GraphLayoutOptions,
): GraphLayoutResult {
  if (nodes.length === 0) {
    return {
      resolvedLayout: options.layout === 'auto' ? 'radial' : options.layout,
      nodes: [],
      nodeById: new Map(),
      edges: [],
      clusters: [],
      bounds: { minX: 0, minY: 0, maxX: 0, maxY: 0, width: 0, height: 0 },
    };
  }

  const topo = buildTopology(nodes, edges);
  const resolvedLayout = resolveLayoutMode(options.layout, nodes, topo, options.focus);

  let layoutOut: {
    readonly coords: Map<string, { readonly x: number; readonly y: number; readonly tier: number }>;
    readonly clusters: readonly GraphClusterHull[];
  };
  switch (resolvedLayout) {
    case 'radial':
      layoutOut = layoutRadial(nodes, topo, options.focus);
      break;
    case 'layered':
      layoutOut = layoutLayered(nodes, topo);
      break;
    case 'clustered':
      layoutOut = layoutClustered(nodes, topo);
      break;
    default:
      layoutOut = resolvedLayout satisfies never;
  }

  const positionedNodes: PositionedGraphNode[] = [];
  const nodeById = new Map<string, PositionedGraphNode>();

  let minX = Number.POSITIVE_INFINITY;
  let minY = Number.POSITIVE_INFINITY;
  let maxX = Number.NEGATIVE_INFINITY;
  let maxY = Number.NEGATIVE_INFINITY;

  for (const node of nodes) {
    const pos = layoutOut.coords.get(node.id) ?? { x: 0, y: 0, tier: 0 };
    const normalizedWeight = topo.normalizedWeights.get(node.id) ?? 0;
    const isFocus = options.focus !== null && node.id === options.focus;
    const radius = nodeRadius(normalizedWeight, isFocus);
    const positioned: PositionedGraphNode = {
      node,
      x: pos.x,
      y: pos.y,
      radius,
      tier: pos.tier,
      group: node.group ?? 0,
      normalizedWeight,
      inDegree: topo.inDegree.get(node.id) ?? 0,
      outDegree: topo.outDegree.get(node.id) ?? 0,
    };
    positionedNodes.push(positioned);
    nodeById.set(node.id, positioned);

    minX = Math.min(minX, pos.x - Math.max(radius, LABEL_CLEARANCE_X));
    maxX = Math.max(maxX, pos.x + Math.max(radius, LABEL_CLEARANCE_X));
    minY = Math.min(minY, pos.y - radius - 20);
    maxY = Math.max(maxY, pos.y + radius + LABEL_CLEARANCE_Y);
  }

  for (const hull of layoutOut.clusters) {
    minX = Math.min(minX, hull.x - 16);
    minY = Math.min(minY, hull.y - 16);
    maxX = Math.max(maxX, hull.x + hull.width + 16);
    maxY = Math.max(maxY, hull.y + hull.height + 16);
  }

  const positionedEdges = positionEdges(topo.validEdges);
  const bounds: GraphBounds = {
    minX: round1(minX),
    minY: round1(minY),
    maxX: round1(maxX),
    maxY: round1(maxY),
    width: round1(Math.max(1, maxX - minX)),
    height: round1(Math.max(1, maxY - minY)),
  };

  return {
    resolvedLayout,
    nodes: positionedNodes,
    nodeById,
    edges: positionedEdges,
    clusters: layoutOut.clusters,
    bounds,
  };
}

/**
 * Computes exact SVG path geometry for a positioned graph edge. Reciprocal and parallel edges
 * bow along opposing quadratic Bézier arcs whose departure and arrival points align to the
 * curve tangent at each node's circle perimeter.
 */
export function computeEdgePath(
  edge: PositionedGraphEdge,
  source: PositionedGraphNode,
  target: PositionedGraphNode,
): GraphEdgePathGeometry {
  if (edge.isSelfLoop) {
    const r = source.radius;
    const startX = round1(source.x + r * 0.65);
    const startY = round1(source.y - r * 0.75);
    const endX = round1(source.x + r * 0.95);
    const endY = round1(source.y + r * 0.35);
    const loopSpan = r + 26;
    const cx1 = round1(source.x + loopSpan);
    const cy1 = round1(source.y - loopSpan);
    const cx2 = round1(source.x + loopSpan + 12);
    const cy2 = round1(source.y + loopSpan * 0.4);
    return {
      d: `M ${String(startX)} ${String(startY)} C ${String(cx1)} ${String(cy1)}, ${String(cx2)} ${String(cy2)}, ${String(endX)} ${String(endY)}`,
      startX,
      startY,
      ctrlX: cx1,
      ctrlY: cy1,
      endX,
      endY,
      labelX: round1(source.x + loopSpan + 4),
      labelY: round1(source.y - loopSpan * 0.35),
    };
  }

  const dx = target.x - source.x;
  const dy = target.y - source.y;
  const dist = Math.hypot(dx, dy) || 1;
  const ux = dx / dist;
  const uy = dy / dist;
  const nx = -uy;
  const ny = ux;

  if (Math.abs(edge.curveOffset) < 0.5) {
    const startX = round1(source.x + ux * (source.radius + 2));
    const startY = round1(source.y + uy * (source.radius + 2));
    const endX = round1(target.x - ux * (target.radius + 7));
    const endY = round1(target.y - uy * (target.radius + 7));
    const ctrlX = round1((startX + endX) / 2);
    const ctrlY = round1((startY + endY) / 2);
    return {
      d: `M ${String(startX)} ${String(startY)} L ${String(endX)} ${String(endY)}`,
      startX,
      startY,
      ctrlX,
      ctrlY,
      endX,
      endY,
      labelX: ctrlX,
      labelY: round1(ctrlY - 5),
    };
  }

  const ctrlX = round1((source.x + target.x) / 2 + nx * edge.curveOffset);
  const ctrlY = round1((source.y + target.y) / 2 + ny * edge.curveOffset);
  const sdx = ctrlX - source.x;
  const sdy = ctrlY - source.y;
  const sdist = Math.hypot(sdx, sdy) || 1;
  const startX = round1(source.x + (sdx / sdist) * (source.radius + 2));
  const startY = round1(source.y + (sdy / sdist) * (source.radius + 2));

  const tdx = target.x - ctrlX;
  const tdy = target.y - ctrlY;
  const tdist = Math.hypot(tdx, tdy) || 1;
  const endX = round1(target.x - (tdx / tdist) * (target.radius + 7));
  const endY = round1(target.y - (tdy / tdist) * (target.radius + 7));

  return {
    d: `M ${String(startX)} ${String(startY)} Q ${String(ctrlX)} ${String(ctrlY)}, ${String(endX)} ${String(endY)}`,
    startX,
    startY,
    ctrlX,
    ctrlY,
    endX,
    endY,
    labelX: round1(0.25 * startX + 0.5 * ctrlX + 0.25 * endX),
    labelY: round1(0.25 * startY + 0.5 * ctrlY + 0.25 * endY - 4),
  };
}
