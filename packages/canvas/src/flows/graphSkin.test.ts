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

/** The six files whose edge, background and toolbar paint lives in graphSkin.ts. */
const SKINNED_SOURCES = import.meta.glob<string>(
  [
    '../FlowCanvas.tsx',
    '../session/SessionGraphView.tsx',
    '../session/useLiveNestedPipeline.ts',
    '../workspace/BaseFlowCanvas.tsx',
    './MiniFlowGraphPreview.tsx',
    './FlowEdgeRenderers.tsx',
  ],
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

// One per shipped flow, over every edge object the flow editor builds for it. GRAPH-01 took them on
// the code before it moved the paint into graphSkin.ts. Take them again only when a shipped flow is
// changed or added; the failure message prints the new table.
const EDGE_FINGERPRINTS: Readonly<Record<string, string>> = {
  flw_single_agent: '1db5dc9da3334d',
  tpl_blender_scene: '1aa84b73f10796',
  tpl_bounded_loop: '0392e9b55befdf',
  tpl_build_then_release_notes: '1503ea69d58259',
  tpl_calculator_tdd: '1ec29c52e9106d',
  tpl_code_qa_loop: '197b8c794cc656',
  tpl_converter_board: '0210b46e9633b1',
  tpl_direct_cli_harness: '05c4b0521fbe84',
  tpl_game_dev: '0c7c9b9bd2d6b7',
  tpl_game_studio: '0332d65599d4bc',
  tpl_game_studio_loop: '17c4b2f6268629',
  tpl_image_assets: '0db48e6703b156',
  tpl_marketing: '09321fae4c2b68',
  tpl_nano_banana_studio: '1b851368540307',
  tpl_parallel_fanout: '104d16ea964aac',
  tpl_picture_page: '182f4e14e2d7c3',
  tpl_plain_words: '07ffded40fdad5',
  tpl_pokemon_team: '17bdc0e0bce808',
  tpl_release_notes_git: '01c4a7ce38bffb',
  tpl_research_report: '06d3ea36777da9',
  tpl_research_then_build: '1c620feadb7399',
  tpl_review_my_code: '15c12290bd0c1b',
  tpl_small_fix: '1363cedd4ca1dd',
  tpl_software_factory: '0e8ef907732133',
  tpl_tool_assets: '0455e345de5cdf',
};

const COLOR = String.raw`(var\(--|transparent|currentColor)`;
/** One line that writes an edge, arrow, label chip or corner value instead of taking it from the skin. */
const LITERAL_LINE: readonly RegExp[] = [
  /MarkerType|BackgroundVariant|ArrowClosed|['"`]arrow(closed)?['"`]/,
  /marker(End|Start)\s*[:=]\s*\{?\s*[{'"`]/,
  /dash(array)?\s*[:=]\s*\{?([^,;]*\?)?\s*['"`]/i,
  new RegExp(String.raw`stroke(Color|Width|Opacity)?\s*[:=]\s*\{?([^,;]*\?)?\s*['"\`]?(\d|${COLOR})`, 'i'),
  /\b(radius|borderRadius|offset)\s*[:=]\s*\d/,
  /\blabel(Style|BgStyle|BgPadding|BgBorderRadius)\s*[:=]\s*\{?\s*[[{\d'"`]/,
  /\bopacity=\{?\s*['"`]?\d/,
];
/** The same over several lines: a stroke or dash ternary, and the props of the background, toolbar and mini map. */
const LITERAL_SPAN: readonly RegExp[] = [
  new RegExp(String.raw`(stroke|dash)\w*\s*[:=]\s*\{?[^;,{}]*?\n\s*[?:]\s*['"\`]?(\d|${COLOR})`, 'gi'),
  /<Background\b[^>]*?\b(variant|gap|size|color)=/g,
  /<Controls\b[^>]*?\bposition=\{?\s*['"`]/g,
  /<MiniMap\b[^>]*?\b(nodeStrokeWidth|maskColor)=\{?\s*['"`\d]/g,
];

/** The lines of `source` that hold a graph paint literal, as `line: text`. */
function graphLiterals(source: string): readonly string[] {
  const lines = source.split('\n');
  const found = new Set<number>();
  lines.forEach((line, index) => {
    if (LITERAL_LINE.some((pattern) => pattern.test(line))) found.add(index);
  });
  for (const pattern of LITERAL_SPAN) {
    for (const match of source.matchAll(pattern)) {
      found.add(source.slice(0, match.index + match[0].length).split('\n').length - 1);
    }
  }
  return [...found].sort((a, b) => a - b).map((index) => `${String(index + 1)}: ${(lines[index] ?? '').trim()}`);
}

/** Each form a literal had in the five files before GRAPH-01. */
const PLANTED_LITERALS: readonly string[] = [
  'const arrow = { type: MarkerType.ArrowClosed, color: stroke, width: 15, height: 15 };',
  "const arrow = { type: 'arrowclosed', color: stroke, width: 13, height: 13 };",
  "markerEnd: { type: 'arrowclosed', color, width: 14, height: 14 },",
  "markerEnd: 'url(#arrow)',",
  '<Background variant={BackgroundVariant.Dots} />',
  "strokeDasharray: '5 4',",
  'strokeDasharray="3 2"',
  "const strokeDasharray = isTalkLine ? '3 4' : isConditional ? '6 4' : undefined;",
  "style: { stroke: 'var(--edge-default)', strokeWidth: 1.75 },",
  'strokeWidth: isSelected ? 2.25 : 1.75,',
  'stroke="var(--border-strong)"',
  'strokeWidth={1.25}',
  "strokeColor: 'var(--status-accent)',",
  "stroke={hasLoop ? 'var(--status-warning)' : 'var(--border-strong)'}",
  'strokeOpacity={hasLoop ? 0.55 : 1}',
  "const strokeColor = isTalkLine\n    ? 'var(--status-accent)'\n    : 'var(--edge-default)';",
  "const stroke = isSelected\n  ? 'var(--edge-active)'\n  : 'var(--edge-internal)';",
  'const radius = 8;',
  'pathOptions: isRowWrap\n  ? { borderRadius: 12, offset: 28 }\n  : { borderRadius: 8, offset: 20 },',
  '<Background\n  gap={20}\n  size={1.2}\n  color="var(--canvas-dots)"\n/>',
  '<Controls position="bottom-left" showInteractive={false} />',
  '<MiniMap\n  pannable\n  nodeStrokeWidth={2}\n  maskColor="var(--xy-minimap-mask-background-color)"\n/>',
  "labelStyle: { fill: 'var(--muted-foreground)', fontSize: 10 },",
  "labelBgStyle: {\n  fill: 'var(--popover)',\n  fillOpacity: 0.92,\n},",
  'labelBgPadding: [6, 3] as [number, number],',
  'labelBgBorderRadius: 4,',
  'opacity="0.6"',
];

describe('graph skin (GRAPH-01)', () => {
  it('builds the same edge objects for every shipped flow as before the paint moved', () => {
    const flowIds = Object.values(COMPILED_FLOWS).map((compiled) => compiled.flow_id).sort();
    expect(flowIds.length).toBeGreaterThanOrEqual(18);
    const fingerprints = Object.fromEntries(
      flowIds.map((flowId) => [flowId, fingerprint(canonical(edgeObjectsOf(findBuiltInFlowGraphTemplate(flowId))))] as const),
    );
    const changed = [...new Set([...flowIds, ...Object.keys(EDGE_FINGERPRINTS)])].filter(
      (flowId) => fingerprints[flowId] !== EDGE_FINGERPRINTS[flowId],
    );
    const table = flowIds.map((flowId) => `  ${flowId}: '${fingerprints[flowId] ?? ''}',`).join('\n');
    expect(
      changed,
      [
        `The edge objects the flow editor builds changed for: ${changed.join(', ')}.`,
        'If you changed or added a shipped flow (definitions/flows, then scripts/sync-definitions.mjs and',
        'scripts/export-compiled-flows.mjs), take the fingerprints again in the same commit, with no paint change:',
        `replace EDGE_FINGERPRINTS in graphSkin.test.ts with\n${table}`,
        'If you changed no shipped flow, the edges themselves changed (paint, labels, ids or ends): that is a',
        'visual change, which the base skin must not make.',
      ].join('\n'),
    ).toEqual([]);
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
    expect(skin.session).toEqual({
      talk: {
        idle: { color: 'var(--status-accent)', opacity: 0.55, width: 1.4, dash: '4 4' },
        active: { color: 'var(--status-accent)', opacity: 0.95, width: 2.2, dash: '5 4' },
      },
      nextRound: { stroke: { color: 'var(--edge-internal)', width: 1.5, dash: '5 5' }, arrow: { size: 14 } },
      nextRoundLabel: { color: 'var(--muted-foreground)', size: 10, fill: 'var(--popover)', fillOpacity: 0.92 },
      slice: { color: 'var(--edge-active)', width: 2.25 },
      stageLink: { color: 'currentColor', width: 1.25, dash: '2.5 2.5' },
      nestedIn: { color: 'var(--edge-internal)', width: 1.5, dash: '5 5' },
      nestedOut: { stroke: { color: 'var(--edge-default)', width: 1.75 }, arrow: { size: 14 } },
    });
    expect(edgeLabelProps(skin.session.nextRoundLabel)).toEqual({
      labelStyle: { fill: 'var(--muted-foreground)', fontSize: 10 },
      labelBgStyle: { fill: 'var(--popover)', fillOpacity: 0.92 },
    });
    expect(edgeLabelProps(skin.project.loopLabel)).toEqual({
      labelStyle: { fill: 'var(--foreground)', fontSize: 10, fontWeight: 600, fontFamily: 'var(--font-mono)' },
      labelBgStyle: { fill: 'var(--card)', fillOpacity: 0.94, stroke: 'var(--status-warning)', strokeWidth: 1 },
      labelBgPadding: [6, 3],
      labelBgBorderRadius: 4,
    });
    expect(skin.preview).toEqual({
      anchor: { color: 'var(--border-strong)', width: 1 },
      step: { color: 'var(--border-strong)', opacity: 1, width: 1 },
      loopStep: { color: 'var(--status-warning)', opacity: 0.55, width: 1 },
      loop: { color: 'var(--status-warning)', width: 1, dash: '3 2' },
      link: { color: 'var(--edge-default)', width: 1.2 },
      talk: { color: 'var(--status-accent)', width: 1, dash: '2 3' },
      talkOpacity: 0.6,
    });
    expect(skin.minimap).toEqual({ nodeStrokeWidth: 2, maskColor: 'var(--xy-minimap-mask-background-color)' });
    expect(edgeLabelProps(skin.labels.loop)).toEqual({
      labelStyle: { fill: 'var(--status-warning)', fontSize: 10, fontWeight: 600, fontFamily: 'var(--font-mono)' },
      labelBgStyle: { fill: 'var(--popover)', fillOpacity: 0.94, stroke: 'var(--status-warning)', strokeWidth: 1 },
      labelBgPadding: [6, 3],
      labelBgBorderRadius: 4,
    });
    expect(skin.corners).toEqual({ loopRail: 8, spine: { borderRadius: 8, offset: 20 }, spineWrap: { borderRadius: 12, offset: 28 } });
    expect(skin.background).toEqual({ variant: 'dots', gap: 20, size: 1.2, color: 'var(--canvas-dots)' });
    expect(toolbarPanelPosition(skin.toolbar)).toBe('bottom-left');
    expect(toolbarPanelPosition({ position: 'top', align: 'center' })).toBe('top-center');
  });

  it('catches every form a graph paint literal took before GRAPH-01', () => {
    for (const form of PLANTED_LITERALS) {
      expect({ form, caught: graphLiterals(form).length > 0 }).toEqual({ form, caught: true });
    }
  });

  it('leaves no edge, arrow, label, corner, background or toolbar literal in the six graph files', () => {
    expect(Object.keys(SKINNED_SOURCES)).toHaveLength(6);
    const found = Object.entries(SKINNED_SOURCES).flatMap(([file, source]) => graphLiterals(source).map((line) => `${file}:${line}`));
    expect(found).toEqual([]);
  });
});
