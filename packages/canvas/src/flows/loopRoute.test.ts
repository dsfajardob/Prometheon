import { createElement } from 'react';
import type { ComponentProps, ReactElement, ReactNode } from 'react';
import { cleanup, render } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { Position, ReactFlowProvider } from '@xyflow/react';
import type { Edge, Node } from '@xyflow/react';
import type { CompiledThemePack, FlowGraph, ThemePackRuntime } from '@prometheon/contracts';
import {
  ESTIMATED_NODE_CARD_HEIGHT,
  ESTIMATED_NODE_CARD_WIDTH,
  detectLoopExecutionGroups,
  findBuiltInFlowGraphTemplate,
} from '@prometheon/domain';
import { ThemePreviewProvider, clearActiveThemePack, setEffectsLevel } from '@prometheon/ui';
import type { ThemePreviewProviderProps } from '@prometheon/ui';
import { edgeArrowMarkerId } from './EdgeDefs';
import { FLOW_EDGE_RENDERERS, SkinnedSmoothStepEdge } from './FlowEdgeRenderers';
import { LoopBackEdge } from './LoopBackEdge';
import {
  LOOP_ROUTE_DEFAULT_CLEARANCE,
  collectLoopNodeBoxes,
  directLoopBackPath,
  parseLoopNodeBoxes,
  routeLoopUnderNodes,
  segmentCrossesBox,
  serializeLoopNodeBoxes,
} from './loopRoute';
import type { LoopNodeBox, StoreLoopNodeLike } from './loopRoute';

vi.mock('@xyflow/react', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@xyflow/react')>();
  return {
    ...actual,
    EdgeLabelRenderer: ({ children }: { readonly children: ReactNode }): ReactElement =>
      createElement('g', { 'data-mock-edge-label-renderer': 'true' }, children),
  };
});

const COMPILED_FLOWS = import.meta.glob<{ readonly flow_id: string }>('../../../../tests/fixtures/compiled-flows/*.json', {
  import: 'default',
  eager: true,
});

function makePack(runtime: ThemePackRuntime): CompiledThemePack {
  return {
    id: 'test-loop-route',
    version: '1.0.0',
    compiled_hash: 'abcdef0123456789',
    modes: ['light', 'dark'],
    stylesheet: '',
    runtime,
    assets: [],
  };
}

function renderWithThemeAndFlow(
  pack: CompiledThemePack | null,
  effectsLevel: 'full' | 'reduced',
  initialNodes: Node[],
  initialEdges: Edge[],
  svgContent: ReactElement,
): ReactElement {
  const rfProps: ComponentProps<typeof ReactFlowProvider> = {
    initialNodes,
    initialEdges,
    children: svgContent,
  };
  if (pack === null) {
    return createElement(ReactFlowProvider, rfProps);
  }
  const themeProps: ThemePreviewProviderProps = {
    pack,
    effectsLevel,
    children: createElement(ReactFlowProvider, rfProps),
  };
  return createElement(ThemePreviewProvider, themeProps);
}

function makeStoreNode(
  id: string,
  x: number,
  y: number,
  opts?: { readonly parentId?: string; readonly type?: string; readonly width?: number; readonly height?: number; readonly measured?: boolean },
): StoreLoopNodeLike {
  const hasDims = opts?.width !== undefined && opts?.height !== undefined;
  return {
    id,
    ...(opts?.type !== undefined ? { type: opts.type } : {}),
    ...(opts?.parentId !== undefined ? { parentId: opts.parentId } : {}),
    ...(hasDims && opts.measured !== true ? { width: opts.width, height: opts.height } : {}),
    ...(hasDims && opts.measured === true ? { measured: { width: opts.width, height: opts.height } } : {}),
    internals: { positionAbsolute: { x, y } },
  };
}

afterEach(() => {
  cleanup();
  clearActiveThemePack();
  setEffectsLevel('full');
  vi.restoreAllMocks();
});

describe('directLoopBackPath (GRAPH-06)', () => {
  it('reproduces today\'s PrometheonLoopBackEdge path verbatim', () => {
    const path = directLoopBackPath({
      sourceX: 520,
      sourceY: 160,
      targetX: 120,
      targetY: 200,
      returnRailY: 310,
      radius: 8,
    });
    expect(path).toBe('M 520 160 L 526 160 Q 534 160 534 168 L 534 302 Q 534 310 526 310 L 128 310 Q 120 310 120 302 L 120 200');
  });

  it('uses fallback drop when returnRailY is missing and respects min drop floor', () => {
    const fallback = directLoopBackPath({ sourceX: 300, sourceY: 100, targetX: 100, targetY: 150 });
    expect(fallback).toContain('L 314 214'); // 150 + 72 - 8 = 214

    const floored = directLoopBackPath({ sourceX: 300, sourceY: 100, targetX: 100, targetY: 200, returnRailY: 120, radius: 6 });
    expect(floored).toContain('L 106 218'); // 200 + 18 = 218
  });
});

describe('routeLoopUnderNodes pure geometry (GRAPH-06)', () => {
  it('routes strictly below the lowest node box and places the label on the long horizontal stretch', () => {
    const boxes: readonly LoopNodeBox[] = [
      { id: 'router', x: 40, y: 120, width: 104, height: 34 },
      { id: 'a', x: 180, y: 80, width: 212, height: 96 },
      { id: 'b', x: 440, y: 140, width: 212, height: 120 },
    ];
    const result = routeLoopUnderNodes({
      sourceX: 652,
      sourceY: 200,
      sourcePosition: Position.Right,
      targetX: 92,
      targetY: 154,
      targetPosition: Position.Bottom,
      nodeBoxes: boxes,
      radius: 8,
    });
    const lowestBottom = 140 + 120; // 260
    expect(result.railY).toBe(lowestBottom + LOOP_ROUTE_DEFAULT_CLEARANCE);
    expect(result.labelY).toBe(result.railY);
    expect(result.labelX).toBe((result.exitX + result.entryX) / 2);
    expect(result.exitX).toBeGreaterThan(652);
    expect(result.entryX).toBe(92);
    for (let i = 0; i < result.points.length - 1; i += 1) {
      const a = result.points[i];
      const b = result.points[i + 1];
      if (a === undefined || b === undefined) continue;
      for (const box of boxes) {
        expect(segmentCrossesBox(a, b, box)).toBe(false);
      }
    }
  });

  it('uses returnRailY when deeper than node boxes and pushes below returnRailY when a node is taller', () => {
    const shortBoxes: readonly LoopNodeBox[] = [{ id: 'a', x: 100, y: 100, width: 212, height: 96 }];
    const deeper = routeLoopUnderNodes({
      sourceX: 312,
      sourceY: 148,
      sourcePosition: Position.Right,
      targetX: 50,
      targetY: 160,
      targetPosition: Position.Bottom,
      nodeBoxes: shortBoxes,
      returnRailY: 260,
    });
    expect(deeper.railY).toBe(260);

    const tallBoxes: readonly LoopNodeBox[] = [{ id: 'a', x: 100, y: 100, width: 212, height: 220 }];
    const pushed = routeLoopUnderNodes({
      sourceX: 312,
      sourceY: 148,
      sourcePosition: Position.Right,
      targetX: 50,
      targetY: 160,
      targetPosition: Position.Bottom,
      nodeBoxes: tallBoxes,
      returnRailY: 260,
    });
    expect(pushed.railY).toBe(100 + 220 + LOOP_ROUTE_DEFAULT_CLEARANCE);
  });

  it('handles square corners (radius 0), foot ports (Bottom -> Bottom), and obstacle-blocked vertical drops', () => {
    const boxes: readonly LoopNodeBox[] = [
      { id: 'a', x: 100, y: 80, width: 212, height: 96 },
      { id: 'b', x: 340, y: 80, width: 212, height: 96 },
      { id: 'under-router', x: 20, y: 190, width: 80, height: 50 },
    ];
    const sharp = routeLoopUnderNodes({
      sourceX: 312,
      sourceY: 128,
      sourcePosition: Position.Right,
      targetX: 60,
      targetY: 160,
      targetPosition: Position.Bottom,
      nodeBoxes: boxes,
      radius: 0,
    });
    expect(sharp.path).not.toContain('Q ');
    expect(sharp.railY).toBeGreaterThanOrEqual(240 + LOOP_ROUTE_DEFAULT_CLEARANCE);
    for (let i = 0; i < sharp.points.length - 1; i += 1) {
      const a = sharp.points[i];
      const b = sharp.points[i + 1];
      if (a === undefined || b === undefined) continue;
      for (const box of boxes) {
        expect(segmentCrossesBox(a, b, box)).toBe(false);
      }
    }

    const foot = routeLoopUnderNodes({
      sourceX: 500,
      sourceY: 176,
      sourcePosition: Position.Bottom,
      targetX: 160,
      targetY: 176,
      targetPosition: Position.Bottom,
      nodeBoxes: [
        { id: 'a', x: 100, y: 80, width: 212, height: 96 },
        { id: 'b', x: 360, y: 80, width: 212, height: 96 },
      ],
      radius: 8,
    });
    expect(foot.exitX).toBe(500);
    expect(foot.entryX).toBe(160);
    expect(foot.labelX).toBe(330);
    expect(foot.railY).toBe(176 + LOOP_ROUTE_DEFAULT_CLEARANCE);
  });

  it('handles empty node boxes, right-to-left explicit ports, and non-finite inputs safely', () => {
    const empty = routeLoopUnderNodes({
      sourceX: 400,
      sourceY: 100,
      targetX: 100,
      targetY: 100,
      nodeBoxes: [],
      returnRailY: Number.NaN,
      radius: Number.NaN,
    });
    expect(empty.railY).toBe(172);
    expect(empty.path.startsWith('M 400 100')).toBe(true);
    expect(empty.path.endsWith('L 100 100')).toBe(true);

    const explicitLeft = routeLoopUnderNodes({
      sourceX: 600,
      sourceY: 120,
      sourcePosition: Position.Right,
      targetX: 100,
      targetY: 120,
      targetPosition: Position.Left,
      nodeBoxes: [{ id: 'm', x: 200, y: 72, width: 212, height: 96 }],
      radius: 99,
    });
    expect(explicitLeft.exitX).toBeGreaterThan(600);
    expect(explicitLeft.entryX).toBeLessThan(100);
    expect(explicitLeft.labelX).toBe((explicitLeft.exitX + explicitLeft.entryX) / 2);
  });

  it('avoids crossing any loop node in every shipped flow with LoopBack edges', () => {
    const flowIds = Object.values(COMPILED_FLOWS).map((c) => c.flow_id).sort();
    let checkedLoops = 0;
    let checkedFlows = 0;

    for (const flowId of flowIds) {
      const graph: FlowGraph = findBuiltInFlowGraphTemplate(flowId);
      const loopEdges = graph.edges.filter((edge) => edge.kind === 'LoopBack');
      if (loopEdges.length === 0) continue;
      checkedFlows += 1;

      const nodeMap = new Map(graph.nodes.map((node) => [node.id, node] as const));
      const loopGroups = detectLoopExecutionGroups(graph.nodes, graph.edges);
      const groupByController = new Map(loopGroups.map((g) => [g.loopNodeId, g] as const));

      for (const edge of loopEdges) {
        const group = groupByController.get(edge.target_node);
        const sourceNode = nodeMap.get(edge.source_node);
        const targetNode = nodeMap.get(edge.target_node);
        if (group === undefined || sourceNode === undefined || targetNode === undefined) continue;
        checkedLoops += 1;

        for (const measuredHeight of [ESTIMATED_NODE_CARD_HEIGHT, 160]) {
          const memberBoxes: LoopNodeBox[] = [];
          for (const memberId of group.memberNodeIds) {
            const member = nodeMap.get(memberId);
            if (member !== undefined) {
              memberBoxes.push({
                id: member.id,
                x: member.position.x,
                y: member.position.y,
                width: ESTIMATED_NODE_CARD_WIDTH,
                height: measuredHeight,
              });
            }
          }
          const routerBox: LoopNodeBox = {
            id: `__visual_loop_router__${group.loopNodeId}`,
            x: group.bounds.x + 16,
            y: group.bounds.y + Math.max(48, Math.round(group.bounds.height / 2) - 17),
            width: 104,
            height: 34,
          };
          const allBoxes = [...memberBoxes, routerBox];
          const lowestBottom = Math.max(...allBoxes.map((b) => b.y + b.height));
          const returnRailY = group.bounds.y + group.bounds.height - 10;

          // Case 1: visual loop router (Right -> Bottom)
          const visualRoute = routeLoopUnderNodes({
            sourceX: sourceNode.position.x + ESTIMATED_NODE_CARD_WIDTH,
            sourceY: sourceNode.position.y + measuredHeight / 2,
            sourcePosition: Position.Right,
            targetX: routerBox.x + routerBox.width / 2,
            targetY: routerBox.y + routerBox.height,
            targetPosition: Position.Bottom,
            nodeBoxes: allBoxes,
            returnRailY,
            radius: 8,
          });
          expect(visualRoute.railY, `${flowId}:${edge.id} visual railY`).toBeGreaterThan(lowestBottom);
          expect(visualRoute.labelY).toBe(visualRoute.railY);
          expect(visualRoute.labelX).toBeGreaterThanOrEqual(Math.min(visualRoute.exitX, visualRoute.entryX));
          expect(visualRoute.labelX).toBeLessThanOrEqual(Math.max(visualRoute.exitX, visualRoute.entryX));
          for (let i = 0; i < visualRoute.points.length - 1; i += 1) {
            const a = visualRoute.points[i];
            const b = visualRoute.points[i + 1];
            if (a === undefined || b === undefined) continue;
            for (const box of allBoxes) {
              expect(
                segmentCrossesBox(a, b, box),
                `${flowId}:${edge.id} visual segment ${String(i)} crosses ${box.id ?? 'node'}`,
              ).toBe(false);
            }
          }

          // Case 2: explicit controller node target (Right -> Left)
          const directTargetRoute = routeLoopUnderNodes({
            sourceX: sourceNode.position.x + ESTIMATED_NODE_CARD_WIDTH,
            sourceY: sourceNode.position.y + measuredHeight / 2,
            sourcePosition: Position.Right,
            targetX: targetNode.position.x,
            targetY: targetNode.position.y + measuredHeight / 2,
            targetPosition: Position.Left,
            nodeBoxes: memberBoxes,
            radius: 0,
          });
          expect(directTargetRoute.railY, `${flowId}:${edge.id} direct railY`).toBeGreaterThan(
            Math.max(...memberBoxes.map((b) => b.y + b.height)),
          );
          for (let i = 0; i < directTargetRoute.points.length - 1; i += 1) {
            const a = directTargetRoute.points[i];
            const b = directTargetRoute.points[i + 1];
            if (a === undefined || b === undefined) continue;
            for (const box of memberBoxes) {
              expect(
                segmentCrossesBox(a, b, box),
                `${flowId}:${edge.id} direct segment ${String(i)} crosses ${box.id ?? 'node'}`,
              ).toBe(false);
            }
          }
        }
      }
    }

    expect(checkedFlows).toBeGreaterThanOrEqual(9);
    expect(checkedLoops).toBeGreaterThanOrEqual(9);
  });
});

describe('loop node box collection & serialization (GRAPH-06)', () => {
  it('collects loop siblings deterministically across parent, package, and standalone topologies', () => {
    const mapA = new Map<string, StoreLoopNodeLike>([
      ['pkg', makeStoreNode('pkg', 0, 0, { type: 'prometheon-loop-package', width: 600, height: 300 })],
      ['b', makeStoreNode('b', 360, 80, { parentId: 'pkg', width: 200, height: 110, measured: true })],
      ['a', makeStoreNode('a', 140, 80, { parentId: 'pkg' })], // fallback dimensions
      ['router', makeStoreNode('router', 16, 120, { parentId: 'pkg', type: 'prometheon-visual-loop-router' })],
      ['outside', makeStoreNode('outside', 900, 80, { width: 200, height: 100 })],
    ]);
    const mapB = new Map([...mapA.entries()].reverse());

    const keyA = serializeLoopNodeBoxes(mapA, 'b', 'router');
    const keyB = serializeLoopNodeBoxes(mapB, 'b', 'router');
    expect(keyA).toBe(keyB);
    expect(keyA).not.toContain('outside');
    expect(keyA).not.toContain('pkg:');

    const parsed = parseLoopNodeBoxes(keyA);
    expect(parsed.map((b) => b.id)).toEqual(['a', 'b', 'router']);
    expect(parsed[0]).toMatchObject({ width: ESTIMATED_NODE_CARD_WIDTH, height: ESTIMATED_NODE_CARD_HEIGHT });
    expect(parsed[1]).toMatchObject({ width: 200, height: 110 });
    expect(parsed[2]).toMatchObject({ width: 104, height: 34 });

    // Targeting the loop package container directly (showAllDataWires mode)
    const viaPkg = collectLoopNodeBoxes(mapA, 'b', 'pkg');
    expect(viaPkg.map((b) => b.id)).toEqual(['a', 'b', 'router']);

    // Unparented standalone loop (BaseFlowCanvas review loop)
    const flatMap = new Map<string, StoreLoopNodeLike>([
      ['slot-qa', makeStoreNode('slot-qa', 500, 100, { width: 220, height: 100 })],
      ['slot-dev', makeStoreNode('slot-dev', 100, 100, { width: 220, height: 100 })],
      ['other', makeStoreNode('other', 900, 100, { width: 220, height: 100 })],
    ]);
    expect(collectLoopNodeBoxes(flatMap, 'slot-qa', 'slot-dev').map((b) => b.id)).toEqual(['slot-dev', 'slot-qa']);

    // Unparented multi-step repeating flow (Screen 04 `flw_trading_desk`): includes middle steps & turn-group frames
    const turnGroup2: StoreLoopNodeLike = {
      id: '__turn_bg__t2', type: 'prometheon-turn-group', data: { layout: { width: 260, height: 210 } }, internals: { positionAbsolute: { x: 356, y: 128 } },
    };
    const tradingDeskMap = new Map<string, StoreLoopNodeLike>([
      ['step-1', makeStoreNode('step-1', 100, 182, { width: 212, height: 96 })],
      ['step-2', makeStoreNode('step-2', 380, 182, { width: 212, height: 150 })],
      ['step-3', makeStoreNode('step-3', 660, 182, { width: 212, height: 96 })],
      ['__turn_bg__t2', turnGroup2],
      ['outside-end', makeStoreNode('outside-end', 1050, 200, { width: 120, height: 60 })],
    ]);
    const tdBoxes = collectLoopNodeBoxes(tradingDeskMap, 'step-3', 'step-1');
    expect(tdBoxes.map((b) => b.id)).toEqual(['__turn_bg__t2', 'step-1', 'step-2', 'step-3']);
    expect(tdBoxes[0]).toMatchObject({ width: 260, height: 210 });
    expect(parseLoopNodeBoxes('')).toEqual([]);
  });
});

describe('LoopBackEdge & FLOW_EDGE_RENDERERS integration (GRAPH-06)', () => {
  it('registers LoopBackEdge on FLOW_EDGE_RENDERERS["prometheon-loop-back"]', () => {
    expect(FLOW_EDGE_RENDERERS['prometheon-loop-back']).toBe(LoopBackEdge);
  });

  it('keeps today\'s direct route under base and routes under nodes with edge-label + GRAPH-08 layers when under', () => {
    const nodes: Node[] = [
      { id: 'pkg', type: 'prometheon-loop-package', position: { x: 0, y: 0 }, width: 640, height: 260, data: {} },
      { id: 'router', type: 'prometheon-visual-loop-router', parentId: 'pkg', position: { x: 16, y: 110 }, width: 104, height: 34, data: {} },
      { id: 'dev', type: 'prometheon-node', parentId: 'pkg', position: { x: 160, y: 80 }, measured: { width: 212, height: 180 }, data: {} },
      { id: 'qa', type: 'prometheon-node', parentId: 'pkg', position: { x: 410, y: 80 }, measured: { width: 212, height: 96 }, data: {} },
    ];
    const edges: Edge[] = [
      { id: 'e-loop', type: 'prometheon-loop-back', source: 'qa', target: 'router', targetHandle: 'router-feedback', data: { edgeKind: 'LoopBack', returnRailY: 250 } },
      { id: 'e-smooth-loop', type: 'smoothstep', source: 'qa', target: 'dev', data: { edgeKind: 'LoopBack' } },
    ];

    const coords = {
      sourceX: 622,
      sourceY: 128,
      sourcePosition: Position.Right,
      targetX: 68,
      targetY: 144,
      targetPosition: Position.Bottom,
      targetHandleId: 'router-feedback',
    };

    // Base / direct route
    const directRendered = render(
      renderWithThemeAndFlow(
        null,
        'full',
        nodes,
        edges,
        createElement('svg', null, createElement(LoopBackEdge, { id: 'e-loop', source: 'qa', target: 'router', ...coords, label: 'retry', data: { edgeKind: 'LoopBack', returnRailY: 250 } })),
      ),
    ).container;
    const expectedDirect = directLoopBackPath({ sourceX: 622, sourceY: 128, targetX: 68, targetY: 144, returnRailY: 250, radius: 8 });
    expect(directRendered.querySelector<SVGPathElement>('path[id="e-loop"]')?.getAttribute('d')).toBe(expectedDirect);
    expect(directRendered.querySelector('[data-part="edge-label"]')).toBeNull();
    expect(directRendered.querySelector('[data-edge-layer="glow"]')).toBeNull();

    // Under-node route with sketch, glow, drawn arrow, and selected edge-label
    const underPack = makePack({
      slots: { 'graph.loop.route': 'under' },
      graph: {
        edges: {
          'router-back': {
            path: { kind: 'sketch', base: 'step', wobble: 2, pressure: 0.7 },
            color: 'var(--status-warning)',
            width: 2,
            dash: [],
            glow: { radius: 8, color: 'var(--status-warning)' },
            casing: { width: 6, color: 'var(--border)' },
            arrow: { shape: 'drawn' },
          },
          loop: {
            path: { kind: 'step', radius: 0 },
            color: 'var(--status-warning)',
            width: 1.75,
            dash: [6, 6],
          },
        },
      },
    });

    cleanup();
    const expectedUnder = routeLoopUnderNodes({
      sourceX: 622,
      sourceY: 128,
      sourcePosition: Position.Right,
      targetX: 68,
      targetY: 144,
      targetPosition: Position.Bottom,
      nodeBoxes: [
        { id: 'dev', x: 160, y: 80, width: 212, height: 180 },
        { id: 'qa', x: 410, y: 80, width: 212, height: 96 },
        { id: 'router', x: 16, y: 110, width: 104, height: 34 },
      ],
      returnRailY: 250,
      radius: 0,
    });
    expect(expectedUnder.railY).toBe(288); // 80 + 180 + 28 clears tall `dev` node

    const underFull = render(
      renderWithThemeAndFlow(
        underPack,
        'full',
        nodes,
        edges,
        createElement(
          'svg',
          null,
          createElement(LoopBackEdge, {
            id: 'e-loop', source: 'qa', target: 'router', ...coords, selected: true, label: 'retry',
            markerEnd: 'url(#xy)', data: { edgeKind: 'LoopBack', returnRailY: 250 },
          }),
          createElement(SkinnedSmoothStepEdge, {
            id: 'e-smooth-loop', source: 'qa', target: 'dev',
            sourceX: 622, sourceY: 128, sourcePosition: Position.Right,
            targetX: 160, targetY: 170, targetPosition: Position.Left,
            label: 'feedback', data: { edgeKind: 'LoopBack' },
          }),
        ),
      ),
    ).container;

    // Glow, casing, drawn arrow, sketch pressure, and plain hit-test path all active
    expect(underFull.querySelector('[data-loop-route="under"]')).not.toBeNull();
    expect(underFull.querySelector('[data-edge-layer="glow"]')).not.toBeNull();
    expect(underFull.querySelector('[data-edge-layer="casing"]')).not.toBeNull();
    expect(underFull.querySelector('[data-edge-layer="sketch-pressure"]')).not.toBeNull();
    expect(underFull.querySelector<SVGPathElement>('path[id="e-loop"]')?.getAttribute('marker-end')).toBe(
      `url(#${edgeArrowMarkerId('e-loop', 'drawn')})`,
    );
    expect(underFull.querySelector<SVGPathElement>('path[data-edge-layer="interaction"]')?.getAttribute('d')).toBe(expectedUnder.path);

    // Label rendered as part('edge-label') on the long bottom stretch
    const routerLabel = underFull.querySelector<HTMLElement>('[data-testid="edge-loop-label-e-loop"]');
    expect(routerLabel?.getAttribute('data-part')).toBe('edge-label');
    expect(routerLabel?.getAttribute('data-kind')).toBe('router-back');
    expect(routerLabel?.getAttribute('data-state')).toBe('selected');
    expect(routerLabel?.textContent).toBe('retry');
    expect(routerLabel?.parentElement?.style.transform).toBe(
      `translate(-50%, -50%) translate(${String(expectedUnder.labelX)}px, ${String(expectedUnder.labelY)}px)`,
    );

    // SkinnedSmoothStepEdge also delegates LoopBack edges under `graph.loop.route: 'under'`
    const smoothLabel = underFull.querySelector<HTMLElement>('[data-testid="edge-loop-label-e-smooth-loop"]');
    expect(smoothLabel?.getAttribute('data-part')).toBe('edge-label');
    expect(smoothLabel?.getAttribute('data-kind')).toBe('loop');
    expect(smoothLabel?.textContent).toBe('feedback');
    const smoothPath = underFull.querySelector<SVGPathElement>('path[id="e-smooth-loop"]');
    expect(smoothPath?.getAttribute('d')).toContain(' 288 '); // routed below tall `dev` node

    // Reduced effects: glow OFF, label and routing still intact
    cleanup();
    const underReduced = render(
      renderWithThemeAndFlow(
        underPack,
        'reduced',
        nodes,
        edges,
        createElement(
          'svg',
          null,
          createElement(LoopBackEdge, {
            id: 'e-loop', source: 'qa', target: 'router', ...coords,
            data: { edgeKind: 'LoopBack', returnRailY: 250 },
          }),
        ),
      ),
    ).container;
    expect(underReduced.querySelector('[data-edge-layer="glow"]')).toBeNull();
    expect(underReduced.querySelector('[data-part="edge-label"]')).toBeNull(); // no label prop -> no clutter
  });

  it('routes Screen 04 next-round repeating edges under middle steps + Step frames and keeps <title> inside <g>', () => {
    const nodes: Node[] = [
      { id: '__turn_bg__1', type: 'prometheon-turn-group', position: { x: 80, y: 120 }, data: { layout: { width: 252, height: 180 } } },
      { id: '__turn_bg__2', type: 'prometheon-turn-group', position: { x: 360, y: 120 }, data: { layout: { width: 252, height: 240 } } },
      { id: '__turn_bg__3', type: 'prometheon-turn-group', position: { x: 640, y: 120 }, data: { layout: { width: 252, height: 180 } } },
      { id: 'n1', type: 'prometheon-node', position: { x: 100, y: 182 }, measured: { width: 212, height: 96 }, data: {} },
      { id: 'n2', type: 'prometheon-node', position: { x: 380, y: 182 }, measured: { width: 212, height: 150 }, data: {} },
      { id: 'n3', type: 'prometheon-node', position: { x: 660, y: 182 }, measured: { width: 212, height: 96 }, data: {} },
    ];
    const edges: Edge[] = [
      { id: 'edge-next-round', type: 'smoothstep', source: 'n3', target: 'n1', data: { edgeKind: 'Forward', interaction: 'NextRound' } },
    ];
    const props = {
      id: 'edge-next-round', source: 'n3', target: 'n1',
      sourceX: 872, sourceY: 230, sourcePosition: Position.Right,
      targetX: 100, targetY: 230, targetPosition: Position.Left,
      label: 'next round', data: { edgeKind: 'Forward' as const, interaction: 'NextRound' as const },
    };

    // direct: stays on standard skinned smoothstep path
    const direct = render(renderWithThemeAndFlow(null, 'full', nodes, edges, createElement('svg', null, createElement(SkinnedSmoothStepEdge, props)))).container;
    expect(direct.querySelector('[data-loop-route]')).toBeNull();

    // under: clears tallest middle Step frame (120 + 240 + 28 = 388), emits next-round edge-label, and keeps <title> inside <g>
    cleanup();
    const underPack = makePack({
      slots: { 'graph.loop.route': 'under' },
      graph: { edges: { 'next-round': { path: { kind: 'step', radius: 6 }, color: 'var(--status-warning)', width: 2, dash: [6, 4] } } },
    });
    const under = render(renderWithThemeAndFlow(underPack, 'full', nodes, edges, createElement('svg', null, createElement(SkinnedSmoothStepEdge, props)))).container;
    expect(under.querySelector('g[data-loop-route="under"] > title')?.textContent).toBe('next round');
    const pathD = under.querySelector<SVGPathElement>('path[id="edge-next-round"]')?.getAttribute('d') ?? '';
    expect(pathD).toContain('388'); // clears __turn_bg__2 bottom (360) + default clearance (28)
    const labelEl = under.querySelector<HTMLElement>('[data-testid="edge-loop-label-edge-next-round"]');
    expect(labelEl?.getAttribute('data-part')).toBe('edge-label');
    expect(labelEl?.getAttribute('data-kind')).toBe('next-round');
    expect(labelEl?.textContent).toBe('next round');
  });
});
