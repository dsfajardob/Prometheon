import { createElement } from 'react';
import type { ComponentProps, ReactElement } from 'react';
import { cleanup, render } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { Position, ReactFlowProvider, getBezierPath, getSmoothStepPath } from '@xyflow/react';
import type { Edge } from '@xyflow/react';
import type { CompiledThemePack, ThemePackRuntime } from '@prometheon/contracts';
import { ThemePreviewProvider, clearActiveThemePack, setEffectsLevel } from '@prometheon/ui';
import type { ThemePreviewProviderProps } from '@prometheon/ui';
import {
  SKETCH_MAX_SEGMENTS,
  cableDrop,
  cablePath,
  hashEdgeSeed,
  resolveDrawnArrowPath,
  sampleSvgPathPoints,
  sketchPath,
  sketchPressurePath,
} from './edgePaths';
import type { EdgePathInput } from './edgePaths';
import { edgeArrowMarkerId } from './EdgeDefs';
import {
  ConditionalFlowEdge,
  SkinnedSmoothStepEdge,
  buildSkinnedEdgePath,
  buildVisualEdgePaths,
} from './FlowEdgeRenderers';

type Point = readonly [number, number];

function renderWithThemeAndFlow(
  pack: CompiledThemePack,
  effectsLevel: 'full' | 'reduced',
  initialEdges: Edge[],
  svgContent: ReactElement,
): ReactElement {
  const rfProps: ComponentProps<typeof ReactFlowProvider> = { initialEdges, children: svgContent };
  const themeProps: ThemePreviewProviderProps = {
    pack,
    effectsLevel,
    children: createElement(ReactFlowProvider, rfProps),
  };
  return createElement(ThemePreviewProvider, themeProps);
}

function makePack(runtime: ThemePackRuntime): CompiledThemePack {
  return {
    id: 'test-edge-paths',
    version: '1.0.0',
    compiled_hash: '0123456789abcdef',
    modes: ['light', 'dark'],
    stylesheet: '',
    runtime,
    assets: [],
  };
}

function pointToSegmentDist(p: Point, a: Point, b: Point): number {
  const vx = b[0] - a[0];
  const vy = b[1] - a[1];
  const lenSq = vx * vx + vy * vy;
  if (lenSq === 0) return Math.hypot(p[0] - a[0], p[1] - a[1]);
  const t = Math.min(1, Math.max(0, ((p[0] - a[0]) * vx + (p[1] - a[1]) * vy) / lenSq));
  return Math.hypot(p[0] - (a[0] + t * vx), p[1] - (a[1] + t * vy));
}

function maxDistToPolyline(point: Point, polyline: readonly Point[]): number {
  let best = Infinity;
  for (let i = 0; i < polyline.length - 1; i += 1) {
    const a = polyline[i];
    const b = polyline[i + 1];
    if (a !== undefined && b !== undefined) {
      best = Math.min(best, pointToSegmentDist(point, a, b));
    }
  }
  return best;
}

afterEach(() => {
  cleanup();
  clearActiveThemePack();
  setEffectsLevel('full');
  vi.restoreAllMocks();
});

describe('cablePath (GRAPH-08)', () => {
  it('sags by sag + perDx * |dx| at the curve midpoint for every handle pair', () => {
    const pairs: readonly (readonly [Position, Position])[] = [
      [Position.Bottom, Position.Bottom],
      [Position.Right, Position.Left],
      [Position.Left, Position.Right],
      [Position.Top, Position.Top],
      [Position.Right, Position.Bottom],
      [Position.Bottom, Position.Left],
    ];
    for (const [sourcePosition, targetPosition] of pairs) {
      const input: EdgePathInput = {
        sourceX: 40,
        sourceY: 100,
        sourcePosition,
        targetX: 280,
        targetY: 140,
        targetPosition,
      };
      const expectedDrop = cableDrop(input.targetX - input.sourceX, 70, 0.2);
      expect(expectedDrop).toBeCloseTo(70 + 240 * 0.2, 5);
      const [path, labelX, labelY] = cablePath(input, { sag: 70, perDx: 0.2 });
      expect(path.startsWith('M 40,100 C ')).toBe(true);
      expect(path.endsWith(' 280,140')).toBe(true);
      // Cubic midpoint identity: B(0.5).y = (y1 + y2) / 2 + drop exactly
      expect(labelY).toBeCloseTo((input.sourceY + input.targetY) / 2 + expectedDrop, 1);
      expect(Number.isFinite(labelX)).toBe(true);
    }
  });

  it('clamps sag and perDx to contract bounds and produces zero sag when both are 0', () => {
    expect(cableDrop(200, -10, -1)).toBe(0);
    expect(cableDrop(200, 999, 5)).toBe(120 + 0.4 * 200);
    expect(cableDrop(-200, 50, 0.25)).toBe(100);

    const flat = cablePath(
      { sourceX: 0, sourceY: 50, sourcePosition: Position.Bottom, targetX: 200, targetY: 50, targetPosition: Position.Bottom },
      { sag: 0, perDx: 0 },
    );
    expect(flat[2]).toBe(50);

    const high = cablePath(
      { sourceX: 0, sourceY: 50, sourcePosition: Position.Bottom, targetX: 200, targetY: 50, targetPosition: Position.Bottom },
      { sag: 500, perDx: 2 },
    );
    expect(high[2]).toBe(50 + 120 + 0.4 * 200);
  });

  it('scales sag monotonically with horizontal span dx', () => {
    const short = cablePath(
      { sourceX: 0, sourceY: 0, sourcePosition: Position.Bottom, targetX: 100, targetY: 0, targetPosition: Position.Bottom },
      { sag: 40, perDx: 0.3 },
    );
    const wide = cablePath(
      { sourceX: 0, sourceY: 0, sourcePosition: Position.Bottom, targetX: 500, targetY: 0, targetPosition: Position.Bottom },
      { sag: 40, perDx: 0.3 },
    );
    expect(wide[2]).toBeGreaterThan(short[2]);
    expect(wide[2] - short[2]).toBeCloseTo((500 - 100) * 0.3, 1);
  });

  it('leaves and arrives strictly vertically downwards for Position.Bottom foot sockets (GRAPH-05)', () => {
    const [path, labelX, labelY] = cablePath(
      {
        sourceX: 120,
        sourceY: 200,
        sourcePosition: Position.Bottom,
        targetX: 520,
        targetY: 220,
        targetPosition: Position.Bottom,
      },
      { sag: 60, perDx: 0.2 },
    );
    const match = /^M ([\d.-]+),([\d.-]+) C ([\d.-]+),([\d.-]+) ([\d.-]+),([\d.-]+) ([\d.-]+),([\d.-]+)$/u.exec(path);
    expect(match).not.toBeNull();
    const sx = Number(match?.[1]), sy = Number(match?.[2]);
    const c1x = Number(match?.[3]), c1y = Number(match?.[4]);
    const c2x = Number(match?.[5]), c2y = Number(match?.[6]);
    const tx = Number(match?.[7]), ty = Number(match?.[8]);
    // Control points sit directly below their sockets so exit/entry tangents are strictly vertical.
    expect(c1x).toBe(sx);
    expect(c1y).toBeGreaterThan(sy);
    expect(c2x).toBe(tx);
    expect(c2y).toBeGreaterThan(ty);
    expect(labelX).toBeCloseTo((sx + tx) / 2, 1);
    expect(labelY).toBeCloseTo((sy + ty) / 2 + 60 + 0.2 * 400, 1);
  });
});

describe('sketchPath (GRAPH-08)', () => {
  it('returns the exact base path when wobble is 0', () => {
    const [baseBezier] = getBezierPath({
      sourceX: 0, sourceY: 0, sourcePosition: Position.Right,
      targetX: 240, targetY: 120, targetPosition: Position.Left,
    });
    expect(sketchPath(baseBezier, 'edge-1', { base: 'bezier', wobble: 0, pressure: 0.5 })).toBe(baseBezier);
  });

  it('is deterministic per edge id, varies across ids, and keeps endpoints pinned', () => {
    const [baseStep] = getSmoothStepPath({
      sourceX: 10, sourceY: 20, sourcePosition: Position.Right,
      targetX: 310, targetY: 140, targetPosition: Position.Left,
      borderRadius: 8,
    });
    const opts = { base: 'step' as const, wobble: 2.5, pressure: 0.6 };
    const run1 = sketchPath(baseStep, 'edge-alpha', opts);
    const run2 = sketchPath(baseStep, 'edge-alpha', opts);
    const other = sketchPath(baseStep, 'edge-beta', opts);

    expect(run1).toBe(run2);
    expect(run1).not.toBe(other);
    expect(run1).not.toBe(baseStep);
    expect(run1.startsWith('M 10,20 ')).toBe(true);
    expect(run1.endsWith(' 310,140')).toBe(true);
  });

  it('stays strictly within the stated wobble bound for both step and bezier bases (even when over-bound)', () => {
    const inputs: readonly [string, number][] = [
      [
        getSmoothStepPath({ sourceX: 0, sourceY: 0, sourcePosition: Position.Right, targetX: 260, targetY: 160, targetPosition: Position.Left })[0],
        1.5,
      ],
      [
        getBezierPath({ sourceX: 0, sourceY: 0, sourcePosition: Position.Right, targetX: 260, targetY: 160, targetPosition: Position.Left })[0],
        3,
      ],
      [
        getBezierPath({ sourceX: 260, sourceY: 120, sourcePosition: Position.Right, targetX: 0, targetY: 40, targetPosition: Position.Left })[0],
        10, // clamped to 3
      ],
    ];
    for (const [basePath, requestedWobble] of inputs) {
      const bound = Math.min(3, requestedWobble);
      const denseBase = sampleSvgPathPoints(basePath, 200);
      const wobbled = sketchPath(basePath, `seed-${String(requestedWobble)}`, { base: 'bezier', wobble: requestedWobble, pressure: 0.5 });
      const sampledWobbled = sampleSvgPathPoints(wobbled, 200);
      expect(sampledWobbled.length).toBeGreaterThan(2);
      for (const pt of sampledWobbled) {
        expect(maxDistToPolyline(pt, denseBase)).toBeLessThanOrEqual(bound + 0.05);
      }
      const segments = wobbled.match(/[QL]/gu)?.length ?? 0;
      expect(segments).toBeLessThanOrEqual(SKETCH_MAX_SEGMENTS);
    }
  });

  it('emits companion pressure path only when pressure > 0 and wobble > 0', () => {
    const [baseBezier] = getBezierPath({
      sourceX: 0, sourceY: 0, sourcePosition: Position.Right,
      targetX: 220, targetY: 80, targetPosition: Position.Left,
    });
    expect(sketchPressurePath(baseBezier, 'e1', { base: 'bezier', wobble: 2, pressure: 0 })).toBeUndefined();
    expect(sketchPressurePath(baseBezier, 'e1', { base: 'bezier', wobble: 0, pressure: 1 })).toBeUndefined();
    const p1 = sketchPressurePath(baseBezier, 'e1', { base: 'bezier', wobble: 2, pressure: 0.8 });
    expect(p1).toBeDefined();
    expect(p1).not.toBe(sketchPath(baseBezier, 'e1', { base: 'bezier', wobble: 2, pressure: 0.8 }));
    expect(p1?.startsWith('M 0,0 ')).toBe(true);
    expect(p1?.endsWith(' 220,80')).toBe(true);
  });

  it('generates collision-resistant marker ids and deterministic drawn arrow paths', () => {
    expect(edgeArrowMarkerId('a/b', 'block')).not.toBe(edgeArrowMarkerId('a:b', 'block'));
    expect(edgeArrowMarkerId('e-1', 'drawn')).toMatch(/^pm-arrow-drawn-[A-Za-z0-9_-]+-[0-9a-f]{8}$/u);
    expect(hashEdgeSeed('same')).toBe(hashEdgeSeed('same'));
    expect(resolveDrawnArrowPath('e-1')).toBe(resolveDrawnArrowPath('e-1'));
    expect(resolveDrawnArrowPath('e-1')).not.toBe(resolveDrawnArrowPath('e-2'));
  });
});

describe('FlowEdgeRenderers GRAPH-08 layers, arrowheads, hit path and perf', () => {
  it('renders glow (off under reduced effects), casing, block/drawn arrowheads, crisp, and plain hit-test path', () => {
    const coords = {
      sourceX: 20, sourceY: 40, sourcePosition: Position.Right,
      targetX: 260, targetY: 120, targetPosition: Position.Left,
    };
    const [plainBezier] = buildSkinnedEdgePath({ kind: 'bezier' }, coords);
    const visualCable = buildVisualEdgePaths({ kind: 'cable', sag: 80, perDx: 0.25 }, coords, 'e-cable');
    expect(visualCable.hitPath).toBe(plainBezier);
    expect(visualCable.visualPath).not.toBe(plainBezier);

    const edges: Edge[] = [
      { id: 'e-cable', type: 'smoothstep', source: 'a', target: 'b', data: { edgeKind: 'Forward' } },
      { id: 'e-sketch', type: 'smoothstep', source: 'a', target: 'b', data: { edgeKind: 'LoopBack' } },
      { id: '__visual_end_edge__', type: 'smoothstep', source: 'a', target: 'end', data: { themeEdgeKind: 'step-order' } },
    ];
    const pack = makePack({
      graph: {
        edges: {
          handoff: {
            path: { kind: 'cable', sag: 80, per_dx: 0.25 },
            color: 'var(--status-success)',
            width: 6,
            cap: 'round',
            casing: { width: 10, color: 'var(--border)' },
            glow: { radius: 10, color: 'var(--status-success)' },
            arrow: { shape: 'block', color: 'var(--primary)' },
            crisp: true,
          },
          loop: {
            path: { kind: 'sketch', base: 'bezier', wobble: 2.5, pressure: 0.8 },
            color: 'var(--status-warning)',
            width: 2,
            dash: [],
            arrow: { shape: 'drawn' },
          },
          'step-order': {
            path: { kind: 'step', radius: 0 },
            arrow: { shape: 'block', color: 'var(--edge-internal)', end_color: 'var(--status-success)' },
          },
        },
      },
    });

    const renderScene = (effectsLevel: 'full' | 'reduced'): HTMLElement =>
      render(
        renderWithThemeAndFlow(
          pack,
          effectsLevel,
          edges,
          createElement(
            'svg',
            null,
            createElement(SkinnedSmoothStepEdge, {
              id: 'e-cable', source: 'a', target: 'b', ...coords, markerEnd: 'url(#xy-default)',
              data: { edgeKind: 'Forward' },
            }),
            createElement(SkinnedSmoothStepEdge, {
              id: 'e-sketch', source: 'a', target: 'b', ...coords, markerEnd: 'url(#xy-default)',
              data: { edgeKind: 'LoopBack' },
            }),
            createElement(SkinnedSmoothStepEdge, {
              id: '__visual_end_edge__', source: 'a', target: 'end', targetHandleId: 'visual-end-in',
              ...coords, markerEnd: 'url(#xy-default)', data: { themeEdgeKind: 'step-order' },
            }),
          ),
        ),
      ).container;

    const full = renderScene('full');

    // Cable: glow ON, casing present, block marker, crisp, plain hit path
    expect(full.querySelector('[data-edge-layer="glow"]')).not.toBeNull();
    expect(full.querySelector('[data-edge-layer="casing"]')?.getAttribute('stroke-width')).toBe('10');
    const cableMain = full.querySelector<SVGPathElement>('path[id="e-cable"]');
    expect(cableMain?.getAttribute('d')).toBe(visualCable.visualPath);
    expect(cableMain?.style.shapeRendering).toBe('crispEdges');
    expect(cableMain?.getAttribute('marker-end')).toBe(`url(#${edgeArrowMarkerId('e-cable', 'block')})`);
    expect(full.querySelector('path[data-arrow-shape="block"]')?.getAttribute('fill')).toBe('var(--primary)');

    // Plain hit-testing interaction path matches un-wobbled/un-sagged base curve
    const interactionPaths = full.querySelectorAll<SVGPathElement>('path[data-edge-layer="interaction"]');
    expect(interactionPaths.length).toBe(2);
    expect(interactionPaths[0]?.getAttribute('d')).toBe(plainBezier);
    expect(interactionPaths[1]?.getAttribute('d')).toBe(plainBezier);

    // Sketch: drawn chevron arrowhead + companion pressure stroke
    const sketchMain = full.querySelector<SVGPathElement>('path[id="e-sketch"]');
    expect(sketchMain?.getAttribute('marker-end')).toBe(`url(#${edgeArrowMarkerId('e-sketch', 'drawn')})`);
    expect(full.querySelector('path[data-arrow-shape="drawn"]')).not.toBeNull();
    expect(full.querySelector('[data-edge-layer="sketch-pressure"]')).not.toBeNull();

    // step-order into End picks end_color
    const endMarkerPath = full.querySelector(`marker[id="${edgeArrowMarkerId('__visual_end_edge__', 'block')}"] path`);
    expect(endMarkerPath?.getAttribute('fill')).toBe('var(--status-success)');

    // Reduced effects: glow OFF, casing & arrowheads remain
    cleanup();
    const reduced = renderScene('reduced');
    expect(reduced.querySelector('[data-edge-layer="glow"]')).toBeNull();
    expect(reduced.querySelector('[data-edge-layer="casing"]')).not.toBeNull();
    expect(reduced.querySelector('path[data-arrow-shape="block"]')).not.toBeNull();
  });

  it('skips recomputing sketch path on re-render when endpoints do not move and builds 200 edges quickly', () => {
    const coords = {
      sourceX: 0, sourceY: 0, sourcePosition: Position.Right,
      targetX: 240, targetY: 90, targetPosition: Position.Left,
    };
    const pack = makePack({
      graph: {
        edges: {
          conditional: { path: { kind: 'sketch', base: 'bezier', wobble: 2, pressure: 0.5 } },
        },
      },
    });
    const edges: Edge[] = [{ id: 'e-memo', type: 'prometheon-conditional', source: 'a', target: 'b' }];
    const wrap = (selected: boolean, targetX: number): ReactElement =>
      renderWithThemeAndFlow(
        pack,
        'full',
        edges,
        createElement(
          'svg',
          null,
          createElement(ConditionalFlowEdge, {
            id: 'e-memo', source: 'a', target: 'b', ...coords, targetX, selected,
            data: { edgeKind: 'Forward', when: 'ok' },
          }),
        ),
      );
    const { container, rerender } = render(wrap(false, 240));
    const initialD = container.querySelector<SVGPathElement>('path[id="e-memo"]')?.getAttribute('d');
    rerender(wrap(true, 240));
    expect(container.querySelector<SVGPathElement>('path[id="e-memo"]')?.getAttribute('d')).toBe(initialD);
    rerender(wrap(true, 320));
    expect(container.querySelector<SVGPathElement>('path[id="e-memo"]')?.getAttribute('d')).not.toBe(initialD);

    // 200-edge geometry build sanity check (pure path generation must finish well under a single frame budget)
    const start = performance.now();
    for (let i = 0; i < 200; i += 1) {
      buildVisualEdgePaths(
        { kind: 'sketch', base: 'bezier', wobble: 2, pressure: 0.5 },
        { sourceX: 0, sourceY: i * 4, sourcePosition: Position.Right, targetX: 280, targetY: i * 4 + 40, targetPosition: Position.Left },
        `edge-${String(i)}`,
      );
    }
    const elapsed = performance.now() - start;
    expect(elapsed).toBeLessThan(150);
  });
});
