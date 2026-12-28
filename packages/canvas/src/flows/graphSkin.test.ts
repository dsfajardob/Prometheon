import { renderHook } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import type { FlowGraph } from '@prometheon/contracts';
import {
  deriveEndTerminationTurnId,
  detectLoopExecutionGroups,
  findBuiltInFlowGraphTemplate,
  getLoopParentMap,
  turnRoundFlowEngine,
} from '@prometheon/domain';
import { buildFlowCanvasTopology, toReactFlowEdge } from '../FlowCanvas';
import type { FlowCanvasTopologyInput } from '../FlowCanvas';
import { createDefaultPluginRegistry } from '../registry';
import { BASE_GRAPH_SKIN, edgeLabelProps, edgePaint, strokeProps, toolbarPanelPosition, useGraphSkin } from './graphSkin';

const COMPILED_FLOWS = import.meta.glob<{ readonly flow_id: string }>('../../../../tests/fixtures/compiled-flows/*.json', {
  import: 'default',
  eager: true,
});

/** The five files whose edge, background and toolbar paint lives in graphSkin.ts. */
const SKINNED_SOURCES = import.meta.glob<string>(
  ['../FlowCanvas.tsx', '../session/SessionGraphView.tsx', '../workspace/BaseFlowCanvas.tsx', './MiniFlowGraphPreview.tsx', './FlowEdgeRenderers.tsx'],
  { query: '?raw', import: 'default', eager: true },
);

/** JSON with sorted keys, so a fingerprint does not depend on the order keys were written in. */
function canonical(value: unknown): string {
  return JSON.stringify(value, (_key, inner: unknown) =>
    inner !== null && typeof inner === 'object' && !Array.isArray(inner)
      ? Object.fromEntries(Object.entries(inner).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)))
      : inner,
  );
}

/** cyrb53: a 53-bit string hash, as 14 hex digits. */
function fingerprint(text: string): string {
  let h1 = 0xdeadbeef;
  let h2 = 0x41c6ce57;
  for (let i = 0; i < text.length; i += 1) {
    const ch = text.charCodeAt(i);
    h1 = Math.imul(h1 ^ ch, 2654435761);
    h2 = Math.imul(h2 ^ ch, 1597334677);
  }
  h1 = Math.imul(h1 ^ (h1 >>> 16), 2246822507) ^ Math.imul(h2 ^ (h2 >>> 13), 3266489909);
  h2 = Math.imul(h2 ^ (h2 >>> 16), 2246822507) ^ Math.imul(h1 ^ (h1 >>> 13), 3266489909);
  return (4294967296 * (2097151 & h2) + (h1 >>> 0)).toString(16).padStart(14, '0');
}

function topologyInput(graph: FlowGraph): FlowCanvasTopologyInput {
  const loopGroups = detectLoopExecutionGroups(graph.nodes, graph.edges);
  return {
    graph,
    turnContainers: turnRoundFlowEngine.computeTurnGroupContainers(graph),
    endTerminationTurnId: deriveEndTerminationTurnId(graph),
    loopGroups,
    loopGroupByControllerId: new Map(loopGroups.map((group) => [group.loopNodeId, group] as const)),
    loopParentMap: getLoopParentMap(loopGroups),
    internalLoopEdgeIds: new Set(loopGroups.flatMap((group) => group.internalEdgeIds)),
    availableAgents: [],
    liveTurnPositions: new Map(),
    selectedNodeId: null,
    selectedEdgeId: null,
    highlightedAgentId: null,
    activeRound: null,
    roundTurnSet: new Set(),
    hideTalkLines: false,
    heatMode: 'none',
    registry: createDefaultPluginRegistry(),
  };
}

/** Every edge object the flow editor builds for one flow: both views, at rest, running, each edge picked, and each option of toReactFlowEdge. */
function edgeObjectsOf(graph: FlowGraph): unknown {
  const input = topologyInput(graph);
  const views = [input, { ...input, showAllDataWires: true }];
  return {
    views: views.map((view) => buildFlowCanvasTopology(view).rfEdges),
    running: buildFlowCanvasTopology({ ...input, runningNodeIds: new Set(graph.nodes.map((node) => node.id)) }).rfEdges,
    picked: graph.edges.map((edge) =>
      views.map((view) => buildFlowCanvasTopology({ ...view, selectedEdgeId: edge.id }).rfEdges.find((built) => built.id === edge.id) ?? null),
    ),
    options: graph.edges.map((edge) =>
      [false, true].flatMap((selected) =>
        [false, true].flatMap((isInternalLoopEdge) =>
          [false, true].map((executing) => toReactFlowEdge(edge, { selected, isInternalLoopEdge, executing })),
        ),
      ),
    ),
  };
}

// Taken from the code before GRAPH-01 moved its paint into graphSkin.ts.
const EDGE_FINGERPRINTS: Readonly<Record<string, string>> = {
  flw_single_agent: '1db5dc9da3334d',
  tpl_bounded_loop: '1d56de6f50afa3',
  tpl_build_then_release_notes: '0db60ed6b6bcca',
  tpl_code_qa_loop: '08e6bc952aa4ff',
  tpl_direct_cli_harness: '05c4b0521fbe84',
  tpl_game_dev: '18859e1085b5eb',
  tpl_game_studio: '0332d65599d4bc',
  tpl_game_studio_loop: '0b9f91100bfba5',
  tpl_image_assets: '0db48e6703b156',
  tpl_marketing: '09321fae4c2b68',
  tpl_nano_banana_studio: '14eae1ce4fdc91',
  tpl_parallel_fanout: '104d16ea964aac',
  tpl_research_report: '06d3ea36777da9',
  tpl_research_then_build: '10356e70cfb711',
  tpl_review_my_code: '15c12290bd0c1b',
  tpl_small_fix: '09eb27906759e6',
  tpl_software_factory: '05e17b6018da29',
  tpl_tool_assets: '0455e345de5cdf',
};

describe('graph skin (GRAPH-01)', () => {
  it('builds the same edge objects for every shipped flow as before the paint moved', () => {
    const flowIds = Object.values(COMPILED_FLOWS).map((compiled) => compiled.flow_id).sort();
    expect(flowIds.length).toBeGreaterThanOrEqual(18);
    const fingerprints = Object.fromEntries(
      flowIds.map((flowId) => [flowId, fingerprint(canonical(edgeObjectsOf(findBuiltInFlowGraphTemplate(flowId))))] as const),
    );
    expect(fingerprints).toEqual(EDGE_FINGERPRINTS);
  });

  it('answers today\'s paint for every edge kind and state, the background and the toolbar', () => {
    const { result } = renderHook(() => useGraphSkin());
    const skin = result.current;
    expect(skin).toBe(BASE_GRAPH_SKIN);
    const { edges } = skin;
    // [paint, color, width, opacity, dash, arrow size, arrow color]
    const table = [
      [edges.handoff.idle, 'var(--edge-default)', 1.75, undefined, undefined, 15, 'var(--edge-default)'],
      [edges.handoff.selected, 'var(--edge-active)', 2.25, undefined, undefined, 15, 'var(--edge-active)'],
      [edges.handoff.inLoop, 'var(--edge-internal)', 1.75, undefined, undefined, 15, 'var(--edge-internal)'],
      [edges.talk.idle, 'var(--status-accent)', 1.5, 0.72, '3 4', 13, 'var(--status-accent)'],
      [edges.talk.selected, 'var(--status-accent)', 2, 1, '3 4', 13, 'var(--status-accent)'],
      [edges.nextRound.idle, 'var(--edge-internal)', 1.6, undefined, '6 4', 14, 'var(--edge-internal)'],
      [edges.nextRound.selected, 'var(--edge-active)', 2, undefined, '6 4', 14, 'var(--edge-active)'],
      [edges.loop.idle, 'var(--status-warning)', 1.75, 0.72, '5 4', 15, 'var(--status-warning)'],
      [edges.loop.selected, 'var(--status-warning)', 2.25, 1, '5 4', 15, 'var(--status-warning)'],
      [edges.routerOn.idle, 'var(--edge-internal)', 1.5, undefined, '4 3', 13, 'var(--edge-internal)'],
      [edges.routerOn.selected, 'var(--edge-active)', 2.2, undefined, '4 3', 13, 'var(--edge-active)'],
      [edges.routerBack.idle, 'var(--status-warning)', 1.5, 0.5, '4 4', 13, 'var(--status-warning)'],
      [edges.routerBack.selected, 'var(--status-warning)', 2.2, 1, '4 4', 13, 'var(--status-warning)'],
      [edges.spine, 'var(--edge-default)', 1.75, undefined, undefined, 14, 'var(--edge-internal)'],
      [edges.spineEnd, 'var(--edge-default)', 1.75, undefined, undefined, 14, 'var(--status-success)'],
      [edges.anchor, 'var(--edge-default)', 1.75, undefined, '5 4', 14, 'var(--edge-internal)'],
      [edges.anchorEnd, 'var(--edge-default)', 1.75, undefined, '5 4', 14, 'var(--status-success)'],
      [skin.session.nextRound, 'var(--edge-internal)', 1.5, undefined, '5 5', 14, 'var(--edge-internal)'],
      [skin.project.handoff, 'var(--edge-default)', 2, undefined, undefined, 16, 'var(--edge-default)'],
      [skin.project.loop, 'var(--status-warning)', 2, undefined, '6 4', 16, 'var(--status-warning)'],
    ] as const;
    for (const [paint, color, width, opacity, dash, size, arrowColor] of table) {
      const { style, markerEnd } = edgePaint(paint);
      expect(style).toEqual({
        stroke: color,
        strokeWidth: width,
        ...(opacity !== undefined ? { strokeOpacity: opacity } : {}),
        ...(dash !== undefined ? { strokeDasharray: dash } : {}),
      });
      expect(markerEnd).toEqual({ type: 'arrowclosed', color: arrowColor, width: size, height: size });
    }
    expect(edges.drawn).toEqual({
      width: { idle: 1.75, selected: 2.25 },
      color: { idle: 'var(--edge-default)', selected: 'var(--edge-active)', talk: 'var(--status-accent)', warn: 'var(--status-warning)' },
      dash: { talk: '3 4', conditional: '6 4' },
      echo: { width: 1.25, opacity: 0.45 },
    });
    expect(strokeProps(skin.session.talk.idle)).toEqual({ stroke: 'var(--status-accent)', strokeOpacity: 0.55, strokeWidth: 1.4, strokeDasharray: '4 4' });
    expect(strokeProps(skin.session.talk.active)).toEqual({ stroke: 'var(--status-accent)', strokeOpacity: 0.95, strokeWidth: 2.2, strokeDasharray: '5 4' });
    expect(edgeLabelProps(skin.labels.loop)).toEqual({
      labelStyle: { fill: 'var(--status-warning)', fontSize: 10, fontWeight: 600, fontFamily: 'var(--font-mono)' },
      labelBgStyle: { fill: 'var(--popover)', fillOpacity: 0.94, stroke: 'var(--status-warning)', strokeWidth: 1 },
      labelBgPadding: [6, 3],
      labelBgBorderRadius: 4,
    });
    expect(skin.corners).toEqual({ step: 5, loopRail: 8, spine: { borderRadius: 8, offset: 20 }, spineWrap: { borderRadius: 12, offset: 28 } });
    expect(skin.background).toEqual({ variant: 'dots', gap: 20, size: 1.2, color: 'var(--canvas-dots)' });
    expect(toolbarPanelPosition(skin.toolbar)).toBe('bottom-left');
    expect(toolbarPanelPosition({ position: 'top', align: 'center' })).toBe('top-center');
  });

  it('leaves no stroke, dash, marker or background literal in the five graph files', () => {
    const literal = [
      /MarkerType|BackgroundVariant/,
      /markerEnd:\s*\{/,
      /dash(array)?\s*[:=]\s*\{?\s*['"`]/i,
      /stroke(width|opacity)?\s*[:=]\s*\{?\s*['"`]?\d/i,
      /stroke\s*[:=]\s*\{?\s*['"`](var\(|transparent|currentColor)/i,
      /stroke(width|opacity)?\s*:\s*[^,]*\?\s*['"`]?(\d|var\()/i,
      /stroke\s*=\s*isSelected/,
    ];
    expect(Object.keys(SKINNED_SOURCES)).toHaveLength(5);
    for (const [file, source] of Object.entries(SKINNED_SOURCES)) {
      const found = source.split('\n').filter((line) => literal.some((pattern) => pattern.test(line)));
      expect({ file, found }).toEqual({ file, found: [] });
    }
  });
});
