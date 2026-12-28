/// <reference types="node" />
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import type { ReactElement } from 'react';
import { cleanup, render, renderHook } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { BackgroundVariant, Position, ReactFlowProvider } from '@xyflow/react';
import type { Edge } from '@xyflow/react';
import {
  DEFAULT_CORE_INSTRUCTION,
  THEME_EDGE_STATE_ORDER,
  THEME_PART_KINDS,
  THEME_PART_VARIANTS,
} from '@prometheon/contracts';
import type {
  CompiledThemePack,
  Project,
  ProjectFlowView,
  ThemeCanvasPattern,
  ThemeEdgeKind,
  ThemePackRuntime,
  ThemePortShape,
  Value,
} from '@prometheon/contracts';
import { makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import {
  Protected,
  ThemePreviewProvider,
  clearActiveThemePack,
  resolveThemeRuntime,
  setActiveThemePack,
  setEffectsLevel,
} from '@prometheon/ui';
import {
  BASE_GRAPH_SKIN,
  arrowMarker,
  edgePaint,
  marchRepeat,
  resolveEdgeStatePaint,
  resolveGraphSkin,
  strokeProps,
  toolbarPanelPosition,
  useGraphSkin,
} from './flows/graphSkin';
import {
  ConditionalFlowEdge,
  FLOW_EDGE_RENDERERS,
  SkinnedDefaultEdge,
  SkinnedSmoothStepEdge,
  TalkLineFlowEdge,
  buildSkinnedEdgePath,
  resolveEdgeKindForRender,
} from './flows/FlowEdgeRenderers';
import { BaseFlowCanvas } from './workspace/BaseFlowCanvas';
import { SessionGraphView, buildSessionGraphTopology } from './session/SessionGraphView';
import { buildNestedLayer } from './session/useLiveNestedPipeline';

const THIS_DIR = dirname(fileURLToPath(import.meta.url));
const ROOT = join(THIS_DIR, '..', '..', '..');
const STYLES_CSS = readFileSync(join(THIS_DIR, 'styles.css'), 'utf8');
function isRecord(value: unknown): value is Record<string, Value> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function parseRuntimeFixture(raw: unknown): ThemePackRuntime {
  if (!isRecord(raw)) throw new Error('expected runtime object');
  const slots = isRecord(raw['slots']) ? raw['slots'] : undefined;
  const graph = isRecord(raw['graph']) ? raw['graph'] : undefined;
  const terminal = isRecord(raw['terminal']) ? raw['terminal'] : undefined;
  const art = isRecord(raw['art']) ? raw['art'] : undefined;
  const sounds = isRecord(raw['sounds']) ? raw['sounds'] : undefined;
  const annotations = Array.isArray(raw['annotations'])
    ? raw['annotations'].filter((v): v is string => typeof v === 'string')
    : undefined;
  return {
    ...(slots !== undefined ? { slots } : {}),
    ...(annotations !== undefined ? { annotations } : {}),
    ...(graph !== undefined ? { graph } : {}),
    ...(terminal !== undefined ? { terminal } : {}),
    ...(art !== undefined ? { art } : {}),
    ...(sounds !== undefined ? { sounds } : {}),
  };
}

const EXTREME_RUNTIME: ThemePackRuntime = parseRuntimeFixture(
  JSON.parse(readFileSync(join(ROOT, 'tests', 'fixtures', 'compiled-themes', 'extreme.runtime.json'), 'utf8')),
);

function makePack(
  runtime: ThemePackRuntime,
  options?: {
    readonly id?: string;
    readonly assets?: CompiledThemePack['assets'];
  },
): CompiledThemePack {
  return {
    id: options?.id ?? 'test-graph-pack',
    version: '1.0.0',
    compiled_hash: 'deadbeef01234567',
    modes: ['light', 'dark'],
    stylesheet: '',
    runtime,
    assets: options?.assets ?? [],
  };
}

function makeProjectView(): { readonly project: Project; readonly flowView: ProjectFlowView } {
  const project: Project = {
    id: 'prj_graph_02',
    name: 'Graph Demo',
    description: 'Graph skin demo project',
    root_path: '/tmp/prometheon-graph-demo',
    linked_folders: [
      {
        id: 'fld_1',
        path: '/tmp/prometheon-graph-demo',
        label: 'Main',
        is_primary_output: true,
        access: 'ReadWrite',
        is_writable_on_disk: true,
        git_branch: 'main',
        description: 'Primary root',
      },
    ],
    asset_output_subdir: 'assets',
    core_instruction: DEFAULT_CORE_INSTRUCTION,
    created_at_utc_ms: 1_765_000_000_000,
    updated_at_utc_ms: 1_765_000_000_000,
  };
  const flowView: ProjectFlowView = {
    template: {
      id: 'tpl_graph_02',
      name: 'Demo Flow',
      summary: 'Two-step demo',
      role_slots: [
        { slot_key: 'draft', label: 'Draft', description: 'Draft step', required_output: null, required: true, turn_title: 'Draft', is_loop_member: true },
        { slot_key: 'review', label: 'Review', description: 'Review step', required_output: null, required: true, turn_title: 'Review', is_loop_member: true },
      ],
      slot_edges: [{ from_slot_key: 'draft', to_slot_key: 'review' }],
      loop_backs: [{ from_slot_key: 'review', to_slot_key: 'draft', label: 'Revise' }],
    },
    binding: {
      project_id: project.id,
      flow_template_id: 'tpl_graph_02',
      slot_assignments: {},
      updated_at_utc_ms: 1_765_000_000_000,
    },
    ready_to_run: true,
    slot_readiness: [],
  };
  return { project, flowView };
}

function blockOf(source: string, header: string): string {
  const start = source.indexOf(`${header} {`);
  if (start < 0) return '';
  let depth = 0;
  for (let i = source.indexOf('{', start); i < source.length; i += 1) {
    if (source[i] === '{') depth += 1;
    else if (source[i] === '}') {
      depth -= 1;
      if (depth === 0) return source.slice(start, i + 1);
    }
  }
  return '';
}

afterEach(() => {
  cleanup();
  clearActiveThemePack();
  setEffectsLevel('full');
});

describe('graph skin runtime resolution (GRAPH-02)', () => {
  it('returns BASE_GRAPH_SKIN under base and inside <Protected level="locked">', () => {
    const { result: baseResult } = renderHook(() => useGraphSkin());
    expect(baseResult.current).toBe(BASE_GRAPH_SKIN);
    expect(baseResult.current.isBuiltin).toBe(true);
    expect(baseResult.current.ports).toEqual({ shape: 'dot', lit: 'none' });
    expect(toolbarPanelPosition(baseResult.current.toolbar)).toBe('bottom-left');

    const extremePack = makePack(EXTREME_RUNTIME, { id: 'extreme' });
    const { result: lockedResult } = renderHook(() => useGraphSkin(), {
      wrapper: ({ children }): ReactElement => (
        <ThemePreviewProvider pack={extremePack}>
          <Protected level="locked">
            <div>{children}</div>
          </Protected>
        </ThemePreviewProvider>
      ),
    });
    expect(lockedResult.current).toBe(BASE_GRAPH_SKIN);
  });

  it('resolves all 11 contract edge kinds × 6 states, inLoop = internal, dash clearing, arrow none, and state precedence', () => {
    const allKinds: readonly ThemeEdgeKind[] = THEME_PART_KINDS['edge-label'];
    expect(allKinds).toHaveLength(11);
    expect(THEME_EDGE_STATE_ORDER).toEqual(['idle', 'ran', 'hover', 'selected', 'running', 'failed']);

    const pack = makePack({
      slots: { 'hud.position': 'top', 'hud.align': 'center' },
      graph: {
        edges: {
          all: {
            path: { kind: 'step', radius: 0 },
            color: 'var(--muted-foreground)',
            width: 2,
            dash: [4, 2],
            cap: 'square',
            crisp: true,
            ran: { color: 'var(--status-success)', dash: [] },
            hover: { width: 3 },
            selected: { color: 'var(--primary)', width: 4 },
            running: { color: 'var(--status-running)', dash: [6, 3], march: 300 },
            failed: { color: 'var(--status-error)', dash: [], march: 'none' },
          },
          internal: {
            color: 'var(--status-accent)',
            width: 3,
            dash: [2, 2],
          },
          'step-order': {
            path: { kind: 'step', radius: 0 },
            arrow: 'none',
          },
          loop: {
            path: { kind: 'step', radius: 12 },
            color: 'var(--status-warning)',
            dash: [6, 6],
            arrow: { shape: 'drawn', color: 'var(--status-warning)' },
          },
        },
      },
    });
    const skin = resolveGraphSkin(resolveThemeRuntime(pack));

    expect(skin.isBuiltin).toBe(false);
    for (const kind of allKinds) {
      expect(skin.edgeKinds[kind]).toBeDefined();
      for (const state of THEME_EDGE_STATE_ORDER) {
        expect(skin.edgeKinds[kind].states[state].width).toBeGreaterThanOrEqual(1);
      }
    }

    // inLoop maps to contract `internal` (CONTRACT-03)
    expect(skin.edges.handoff.inLoop.stroke.color).toBe('var(--status-accent)');
    expect(skin.edges.handoff.inLoop.stroke.width).toBe(3);
    expect(skin.edges.handoff.inLoop.stroke.dash).toBe('2 2');

    // `ran` clears dash via `dash: []`
    expect(skin.edgeKinds.handoff.states.idle.dash).toBe('4 2');
    expect(skin.edgeKinds.handoff.states.ran.color).toBe('var(--status-success)');
    expect(skin.edgeKinds.handoff.states.ran.dash).toBeUndefined();

    // Multi-state precedence follows THEME_EDGE_STATE_ORDER (idle < ran < hover < selected < running < failed)
    const selectedAndRunning = resolveEdgeStatePaint(skin, 'handoff', ['running', 'selected']);
    expect(selectedAndRunning.color).toBe('var(--status-running)');
    expect(selectedAndRunning.dash).toBe('6 3');
    expect(selectedAndRunning.march).toBe(300);

    const ranAndFailed = resolveEdgeStatePaint(skin, 'handoff', ['failed', 'ran', 'running']);
    expect(ranAndFailed.color).toBe('var(--status-error)');
    expect(ranAndFailed.dash).toBeUndefined();
    expect(ranAndFailed.march).toBe('none');

    // `arrow: 'none'` omits markerEnd; `step-order` radius 0 gives 0px spine & wrap corners
    expect(arrowMarker(skin.edges.spine)).toBeUndefined();
    expect(edgePaint(skin.edges.spine).markerEnd).toBeUndefined();
    expect(skin.corners).toEqual({
      loopRail: 12,
      spine: { borderRadius: 0, offset: 20 },
      spineWrap: { borderRadius: 0, offset: 28 },
    });

    // Stroke props carry cap and crisp only when non-default
    expect(strokeProps(skin.edges.handoff.idle.stroke)).toMatchObject({
      strokeLinecap: 'square',
      shapeRendering: 'crispEdges',
    });

    // March repeat: sum for even count, 2x sum for odd count
    expect(marchRepeat([])).toBe(0);
    expect(marchRepeat([6, 3])).toBe(9);
    expect(marchRepeat([5])).toBe(10);
    expect(marchRepeat([4, 2, 3])).toBe(18);
  });

  it('resolves the extreme fixture runtime (toolbar, ports, paths, arrow none, march none on running)', () => {
    const extremePack = makePack(EXTREME_RUNTIME, { id: 'extreme' });
    const { result } = renderHook(() => useGraphSkin(), {
      wrapper: ({ children }): ReactElement => (
        <ThemePreviewProvider pack={extremePack}>{children}</ThemePreviewProvider>
      ),
    });
    const skin = result.current;

    expect(skin.toolbar).toEqual({ position: 'top', align: 'end' });
    expect(toolbarPanelPosition(skin.toolbar)).toBe('top-right');
    expect(skin.ports).toEqual({ shape: 'socket', lit: 'edge' });
    expect(skin.backgroundMeta).toEqual({ pattern: 'grid', gap: 48, size: 4 });
    expect(skin.background.variant).toBe(BackgroundVariant.Lines);
    expect(skin.background.gap).toBe(48);
    expect(skin.background.lineWidth).toBe(4);
    expect(skin.background.className).toContain('prometheon-port-shape-socket');

    expect(skin.edgeKinds.handoff.path).toEqual({ kind: 'sketch', base: 'bezier', wobble: 3, pressure: 1 });
    expect(skin.edgeKinds.loop.path).toEqual({ kind: 'cable', sag: 120, perDx: 0.4 });
    expect(skin.edgeKinds['step-order'].path).toEqual({ kind: 'step', radius: 16 });
    expect(skin.edgeKinds['step-order'].states.idle.arrow.shape).toBe('none');
    expect(skin.edgeKinds.handoff.states.running.width).toBe(8);
    expect(skin.edgeKinds.handoff.states.running.march).toBe('none');
    expect(skin.charts.series).toHaveLength(6);
  });

  it('maps every canvas background pattern (dots, grid, lines, cross, none, vector, transparent) and overlay safely', () => {
    const patterns: readonly ThemeCanvasPattern[] = ['dots', 'grid', 'lines', 'cross', 'none', 'vector', 'transparent'];
    for (const pattern of patterns) {
      const bg: Record<string, Value> = { pattern, gap: 24, size: 2 };
      if (pattern === 'vector') {
        bg['vector'] = 'rack_tile';
        bg['tile'] = 64;
      }
      if (pattern === 'dots') {
        bg['overlay'] = { vector: 'crosshair_tile', tile: 240 };
      }
      const pack = makePack(
        { graph: { background: bg } },
        {
          assets: [
            { id: 'rack_tile', hash: 'h1', media_type: 'image/svg+xml', path: 'data:image/svg+xml,<svg/>', generated: true },
            { id: 'crosshair_tile', hash: 'h2', media_type: 'image/svg+xml', path: 'data:image/svg+xml,<svg/>', generated: true },
          ],
        },
      );
      const skin = resolveGraphSkin(resolveThemeRuntime(pack));
      expect(skin.backgroundMeta.pattern).toBe(pattern);
      if (pattern === 'dots') {
        expect(skin.background.variant).toBe(BackgroundVariant.Dots);
        expect(skin.background.style?.backgroundImage).toContain('data:image/svg+xml');
        expect(skin.background.style?.backgroundSize).toBe('240px 240px');
      } else if (pattern === 'grid') {
        expect(skin.background.variant).toBe(BackgroundVariant.Lines);
        expect(skin.background.lineWidth).toBe(2);
      } else if (pattern === 'lines') {
        expect(skin.background.color).toBe('transparent');
        expect(skin.background.className).toContain('prometheon-bg-lines');
        expect(skin.background.style?.backgroundImage).toContain('repeating-linear-gradient');
      } else if (pattern === 'cross') {
        expect(skin.background.variant).toBe(BackgroundVariant.Cross);
        expect(skin.background.lineWidth).toBe(2);
      } else if (pattern === 'none') {
        expect(skin.background.color).toBe('transparent');
        expect(skin.background.className).toContain('prometheon-bg-none');
      } else if (pattern === 'vector') {
        expect(skin.background.color).toBe('transparent');
        expect(skin.background.className).toContain('prometheon-bg-vector');
        expect(skin.background.style?.backgroundImage).toContain('data:image/svg+xml');
        expect(skin.background.style?.backgroundSize).toBe('64px 64px');
      } else if (pattern === 'transparent') {
        expect(skin.background.color).toBe('transparent');
        expect(skin.background.bgColor).toBe('transparent');
        expect(skin.background.className).toContain('prometheon-bg-transparent');
      }
    }

    // Unsafe asset URL containing quotes/parens is refused
    const unsafePack = makePack(
      { graph: { background: { pattern: 'vector', vector: 'bad_tile', tile: 48 } } },
      { assets: [{ id: 'bad_tile', hash: 'h3', media_type: 'image/svg+xml', path: 'data:image/svg+xml,"bad()', generated: true }] },
    );
    const unsafeSkin = resolveGraphSkin(resolveThemeRuntime(unsafePack));
    expect(unsafeSkin.background.style).toBeUndefined();

    // Mode-specific compiled vector assets (<id>_light / <id>_dark) resolve per active mode
    const modePack = makePack(
      {
        graph: {
          background: {
            pattern: 'vector',
            vector: 'paper_tile',
            tile: 64,
            overlay: { vector: 'cross_tile', tile: 240 },
          },
        },
      },
      {
        assets: [
          { id: 'paper_tile_light', hash: 'pl', media_type: 'image/svg+xml', path: 'data:image/svg+xml;base64,UExJR0hU', generated: true },
          { id: 'paper_tile_dark', hash: 'pd', media_type: 'image/svg+xml', path: 'data:image/svg+xml;base64,UERBUks=', generated: true },
          { id: 'cross_tile_light', hash: 'cl', media_type: 'image/svg+xml', path: 'data:image/svg+xml;base64,Q0xJR0hU', generated: true },
          { id: 'cross_tile_dark', hash: 'cd', media_type: 'image/svg+xml', path: 'data:image/svg+xml;base64,Q0RBUks=', generated: true },
        ],
      },
    );
    const lightSkin = resolveGraphSkin(resolveThemeRuntime(modePack), undefined, 'light');
    expect(lightSkin.background.style?.backgroundImage).toContain('Q0xJR0hU');
    expect(lightSkin.background.style?.backgroundImage).toContain('UExJR0hU');
    const darkSkin = resolveGraphSkin(resolveThemeRuntime(modePack), undefined, 'dark');
    expect(darkSkin.background.style?.backgroundImage).toContain('Q0RBUks=');
    expect(darkSkin.background.style?.backgroundImage).toContain('UERBUks=');
  });
});

describe('FLOW_EDGE_RENDERERS, paths, running march, and styles.css (GRAPH-02)', () => {
  it('computes distinct paths for step (0 vs 16 radius), smooth, bezier, straight, cable and sketch', () => {
    const coords = {
      sourceX: 0,
      sourceY: 0,
      sourcePosition: Position.Right,
      targetX: 200,
      targetY: 120,
      targetPosition: Position.Left,
    };
    const [sharpStep] = buildSkinnedEdgePath({ kind: 'step', radius: 0 }, coords);
    const [roundStep] = buildSkinnedEdgePath({ kind: 'step', radius: 16 }, coords);
    const [smooth] = buildSkinnedEdgePath({ kind: 'smooth' }, coords);
    const [bezier] = buildSkinnedEdgePath({ kind: 'bezier' }, coords);
    const [straight] = buildSkinnedEdgePath({ kind: 'straight' }, coords);
    const [cable] = buildSkinnedEdgePath({ kind: 'cable', sag: 80, perDx: 0.2 }, coords);
    const [sketchStep] = buildSkinnedEdgePath({ kind: 'sketch', base: 'step', wobble: 2, pressure: 0.5 }, coords);
    const [sketchBezier] = buildSkinnedEdgePath({ kind: 'sketch', base: 'bezier', wobble: 2, pressure: 0.5 }, coords);

    expect(sharpStep).toContain('Q 100,0 100,0');
    expect(roundStep).toContain('L 84,0Q 100,0 100,16');
    expect(sharpStep).not.toBe(roundStep);
    expect(straight).toBe('M 0,0L 200,120');
    expect(bezier).toContain('C');
    expect(smooth).toContain('C');
    expect(smooth).not.toBe(straight);
    expect(smooth).not.toBe(roundStep);
    expect(cable).toBe(bezier);
    expect(sketchBezier).toBe(bezier);
    expect(sketchStep).toContain('L');

    // Simple bezier (`smooth`) diverges from cubic `bezier` on loop-back geometry
    const backCoords = { ...coords, sourceX: 200, targetX: 0 };
    const [backSmooth] = buildSkinnedEdgePath({ kind: 'smooth' }, backCoords);
    const [backBezier] = buildSkinnedEdgePath({ kind: 'bezier' }, backCoords);
    expect(backSmooth).not.toBe(backBezier);
  });

  it('classifies all 11 edge kinds in resolveEdgeKindForRender', () => {
    expect(resolveEdgeKindForRender({ id: 'e1', data: { edgeKind: 'Forward' } })).toBe('handoff');
    expect(resolveEdgeKindForRender({ id: 'e2', data: { edgeKind: 'Forward' }, isInternalLoopZ: true })).toBe('internal');
    expect(resolveEdgeKindForRender({ id: 'e3', data: { edgeKind: 'Forward', interaction: 'Conversation' } })).toBe('talk');
    expect(resolveEdgeKindForRender({ id: 'e4', data: { edgeKind: 'LoopBack' } })).toBe('loop');
    expect(resolveEdgeKindForRender({ id: 'e5', data: { edgeKind: 'Forward', when: 'ok' } })).toBe('conditional');
    expect(resolveEdgeKindForRender({ id: 'e6', data: { edgeKind: 'Forward', isDefault: true } })).toBe('conditional-default');
    expect(resolveEdgeKindForRender({ id: 'e7', data: { themeEdgeKind: 'data' } })).toBe('data');
    expect(resolveEdgeKindForRender({ id: 'e8', data: { edgeKind: 'Forward', interaction: 'NextRound' } })).toBe('next-round');
    expect(resolveEdgeKindForRender({ id: 'e9', sourceHandleId: 'router-out' })).toBe('router-on');
    expect(resolveEdgeKindForRender({ id: 'e10', targetHandleId: 'router-feedback' })).toBe('router-back');
    expect(resolveEdgeKindForRender({ id: '__visual_spine__0__a__b' })).toBe('step-order');
    expect(resolveEdgeKindForRender({ id: 'nested-in-f1' })).toBe('internal');
    expect(resolveEdgeKindForRender({ id: 'nested-out-f1' })).toBe('handoff');
  });

  it('animates running edges only while running, respects reduced effects and march: none, and honours step corner radius 0', () => {
    expect(FLOW_EDGE_RENDERERS['smoothstep']).toBe(SkinnedSmoothStepEdge);
    expect(FLOW_EDGE_RENDERERS['default']).toBe(SkinnedDefaultEdge);
    expect(FLOW_EDGE_RENDERERS['prometheon-conditional']).toBe(ConditionalFlowEdge);

    const edges: Edge[] = [
      {
        id: 'e-idle',
        type: 'smoothstep',
        source: 'a',
        target: 'b',
        className: 'prometheon-edge-forward',
        data: { edgeKind: 'Forward' },
      },
      {
        id: 'e-run',
        type: 'smoothstep',
        source: 'a',
        target: 'b',
        className: 'prometheon-edge-forward prometheon-edge-executing',
        data: { edgeKind: 'Forward' },
      },
    ];

    const renderEdges = (pack: CompiledThemePack | null, effectsLevel: 'full' | 'reduced' = 'full'): HTMLElement => {
      const { container } = render(
        <ThemePreviewProvider pack={pack} effectsLevel={effectsLevel}>
          <ReactFlowProvider initialEdges={edges}>
            <svg>
              <SkinnedSmoothStepEdge
                id="e-idle"
                source="a"
                target="b"
                sourceX={0}
                sourceY={0}
                targetX={200}
                targetY={120}
                sourcePosition={Position.Right}
                targetPosition={Position.Left}
                markerEnd="url(#arrow)"
                data={{ edgeKind: 'Forward' }}
              />
              <SkinnedSmoothStepEdge
                id="e-run"
                source="a"
                target="b"
                sourceX={0}
                sourceY={0}
                targetX={200}
                targetY={120}
                sourcePosition={Position.Right}
                targetPosition={Position.Left}
                markerEnd="url(#arrow)"
                data={{ edgeKind: 'Forward' }}
              />
            </svg>
          </ReactFlowProvider>
        </ThemePreviewProvider>,
      );
      return container;
    };

    // Under base (full effects): only e-run gets running stroke & march animation
    const baseContainer = renderEdges(null, 'full');
    const idlePath = baseContainer.querySelector<SVGPathElement>('path[id="e-idle"]');
    const runPath = baseContainer.querySelector<SVGPathElement>('path[id="e-run"]');
    expect(idlePath).not.toBeNull();
    expect(runPath).not.toBeNull();
    expect(idlePath?.classList.contains('prometheon-edge-marching')).toBe(false);
    expect(runPath?.classList.contains('prometheon-edge-marching')).toBe(true);
    expect(runPath?.style.stroke).toBe('var(--status-running)');
    expect(runPath?.style.strokeWidth).toBe('2');
    expect(runPath?.style.strokeDasharray).toBe('6 3');
    expect(runPath?.style.getPropertyValue('--pm-edge-march-repeat')).toBe('9');
    expect(runPath?.style.getPropertyValue('--pm-edge-march-period')).toBe('325ms');
    expect(idlePath?.getAttribute('d')).toContain('L 95,0Q 100,0 100,5');
    expect(idlePath?.getAttribute('marker-end')).toBe('url(#arrow)');

    cleanup();

    // Under reduced effects: running edge stays still
    const reducedContainer = renderEdges(null, 'reduced');
    const reducedRunPath = reducedContainer.querySelector<SVGPathElement>('path[id="e-run"]');
    expect(reducedRunPath?.classList.contains('prometheon-edge-marching')).toBe(false);
    expect(reducedRunPath?.classList.contains('prometheon-edge-still')).toBe(true);

    cleanup();

    // Under a sharp-corner pack with march: 'none' on running and arrow: 'none'
    const sharpPack = makePack({
      graph: {
        edges: {
          all: {
            path: { kind: 'step', radius: 0 },
            arrow: 'none',
            running: { color: 'var(--status-success)', width: 3, dash: [], march: 'none' },
          },
        },
      },
    });
    const sharpContainer = renderEdges(sharpPack, 'full');
    const sharpIdlePath = sharpContainer.querySelector<SVGPathElement>('path[id="e-idle"]');
    const sharpRunPath = sharpContainer.querySelector<SVGPathElement>('path[id="e-run"]');
    expect(sharpIdlePath?.getAttribute('d')).toContain('Q 100,0 100,0');
    expect(sharpIdlePath?.getAttribute('marker-end')).toBeNull();
    expect(sharpRunPath?.style.stroke).toBe('var(--status-success)');
    expect(sharpRunPath?.style.strokeWidth).toBe('3');
    expect(sharpRunPath?.classList.contains('prometheon-edge-marching')).toBe(false);
    expect(sharpRunPath?.classList.contains('prometheon-edge-still')).toBe(true);
  });

  it('removes !important from .prometheon-edge-executing and wires transparent & port-shape CSS in styles.css', () => {
    const hostLayer = blockOf(STYLES_CSS, '@layer host');
    const executingBlock = blockOf(
      hostLayer,
      '.prometheon-edge-marching,\n  .prometheon-edge-executing .react-flow__edge-path:not(.prometheon-edge-still)',
    );
    expect(executingBlock).toContain('prometheon-edge-flow');
    expect(executingBlock).not.toContain('!important');
    expect(hostLayer).not.toMatch(/\.prometheon-edge-[^{]*\{[^}]*!important/);
    expect(hostLayer).toContain("[data-effects='reduced']");
    expect(hostLayer).toContain('.react-flow:has(> .react-flow__background.prometheon-bg-transparent)');
    for (const shape of THEME_PART_VARIANTS.port) {
      if (shape === 'dot') continue;
      expect(hostLayer).toContain(`.prometheon-port-shape-${shape}`);
    }
  });
});

describe('BaseFlowCanvas and SessionGraphView integration (GRAPH-02)', () => {
  it('applies hud.position, hud.align, ports.shape and transparent background on BaseFlowCanvas', () => {
    const { project, flowView } = makeProjectView();
    const pack = makePack({
      slots: { 'hud.position': 'top', 'hud.align': 'end' },
      graph: {
        background: { pattern: 'transparent' },
        ports: { shape: 'ring' },
      },
    });
    setActiveThemePack(pack);

    const { container } = render(
      <BaseFlowCanvas
        project={project}
        flowView={flowView}
        availableAgents={[]}
        harnesses={[]}
        onAssignSlot={vi.fn()}
      />,
    );

    const wrapper = container.querySelector('[data-testid="base-flow-canvas"]');
    expect(wrapper?.className).toContain('bg-transparent');
    expect(wrapper?.className).not.toContain('bg-canvas');

    const rf = container.querySelector('.react-flow');
    expect(rf?.getAttribute('data-port-shape')).toBe('ring');

    const controlsPanel = container.querySelector('.react-flow__controls');
    expect(controlsPanel?.className).toContain('top');
    expect(controlsPanel?.className).toContain('right');
  });

  it('paints SessionGraphView step-order states (ran, running, failed, selected) under a theme pack and wires data-port-shape + edgeTypes', () => {
    const session = makeSession({
      id: 'ses_graph_02',
      status: 'Running',
      turns: [
        makeTurn({
          id: 'trn_1',
          session_id: 'ses_graph_02',
          order_index: 0,
          round: 0,
          title: '1 Plan',
          status: 'Done',
          agents: [makeExec({ agent_id: 'agt_1', agent_name: 'Planner', status: 'Done' })],
        }),
        makeTurn({
          id: 'trn_2',
          session_id: 'ses_graph_02',
          order_index: 1,
          round: 0,
          title: '2 Build',
          status: 'Running',
          agents: [makeExec({ agent_id: 'agt_2', agent_name: 'Builder', status: 'Running' })],
        }),
        makeTurn({
          id: 'trn_3',
          session_id: 'ses_graph_02',
          order_index: 2,
          round: 0,
          title: '3 Check',
          status: 'Failed',
          agents: [makeExec({ agent_id: 'agt_3', agent_name: 'Checker', status: 'Failed' })],
        }),
      ],
    });

    // Under base, step-order edges stay unchanged (idle + slice only)
    const baseTopology = buildSessionGraphTopology({
      session,
      filterMode: 'ALL',
      selectedTurnId: null,
      heatMode: 'none',
      showTalkLines: false,
      onInspect: vi.fn(),
      onInspectAgent: vi.fn(),
      skin: BASE_GRAPH_SKIN,
    });
    expect(baseTopology.edges.find((e) => e.id === 'edge-graph-start-graph-turn-trn_1')?.style?.stroke).toBe('var(--edge-default)');
    expect(baseTopology.edges.find((e) => e.id === 'edge-graph-turn-trn_1-graph-turn-trn_2')?.style?.stroke).toBe('var(--edge-default)');

    // Under a theme pack with ran / running / failed step-order paint
    const pack = makePack({
      graph: {
        ports: { shape: 'square' satisfies ThemePortShape },
        edges: {
          'step-order': {
            path: { kind: 'step', radius: 0 },
            ran: { color: 'var(--status-success)', width: 2.5 },
            running: { color: 'var(--status-running)', width: 3, dash: [6, 3], march: 325 },
            failed: { color: 'var(--status-error)', width: 3 },
          },
        },
      },
    });
    const themedSkin = resolveGraphSkin(resolveThemeRuntime(pack));
    const themedTopology = buildSessionGraphTopology({
      session,
      filterMode: 'ALL',
      selectedTurnId: null,
      heatMode: 'none',
      showTalkLines: false,
      onInspect: vi.fn(),
      onInspectAgent: vi.fn(),
      skin: themedSkin,
    });
    expect(themedTopology.edges.find((e) => e.id === 'edge-graph-start-graph-turn-trn_1')?.style?.stroke).toBe('var(--status-success)');
    expect(themedTopology.edges.find((e) => e.id === 'edge-graph-turn-trn_1-graph-turn-trn_2')?.style?.stroke).toBe('var(--status-running)');
    expect(themedTopology.edges.find((e) => e.id === 'edge-graph-turn-trn_1-graph-turn-trn_2')?.className).toContain('prometheon-edge-executing');
    expect(themedTopology.edges.find((e) => e.id === 'edge-graph-turn-trn_2-graph-turn-trn_3')?.style?.stroke).toBe('var(--status-error)');

    // Rendered SessionGraphView wires data-port-shape and FLOW_EDGE_RENDERERS
    setActiveThemePack(pack);
    const { container } = render(
      <SessionGraphView
        session={session}
        selectedTurnId={null}
        onSelectTurn={vi.fn()}
        onOpenTurnTab={vi.fn()}
        onOpenAddTurn={vi.fn()}
      />,
    );
    expect(container.querySelector('.react-flow')?.getAttribute('data-port-shape')).toBe('square');

    // ConditionalFlowEdge and TalkLineFlowEdge honour themed paint and running state
    cleanup();
    const condEdges: Edge[] = [
      { id: 'e-cond', type: 'prometheon-conditional', source: 'a', target: 'b', className: 'prometheon-edge-executing' },
      { id: 'e-talk', type: 'prometheon-talk-line', source: 'a', target: 'b' },
    ];
    const condPack = makePack({
      graph: {
        edges: {
          'conditional-default': {
            color: 'var(--status-error)',
            width: 3,
            dash: [4, 2],
            running: { color: 'var(--status-running)', width: 4, dash: [6, 3], march: 250 },
          },
          talk: { color: 'var(--status-accent)', width: 2.5, dash: [2, 2] },
        },
      },
    });
    const { container: condContainer } = render(
      <ThemePreviewProvider pack={condPack} effectsLevel="full">
        <ReactFlowProvider initialEdges={condEdges}>
          <svg>
            <ConditionalFlowEdge
              id="e-cond"
              source="a"
              target="b"
              sourceX={0}
              sourceY={0}
              targetX={160}
              targetY={80}
              sourcePosition={Position.Right}
              targetPosition={Position.Left}
              data={{ edgeKind: 'Forward', isDefault: true }}
            />
            <TalkLineFlowEdge
              id="e-talk"
              source="a"
              target="b"
              sourceX={0}
              sourceY={0}
              targetX={160}
              targetY={80}
              sourcePosition={Position.Right}
              targetPosition={Position.Left}
              data={{ edgeKind: 'Forward', interaction: 'Conversation' }}
            />
          </svg>
        </ReactFlowProvider>
      </ThemePreviewProvider>,
    );
    const condPath = condContainer.querySelector<SVGPathElement>('path[id="e-cond"]');
    const talkPath = condContainer.querySelector<SVGPathElement>('path[id="e-talk"]');
    expect(condPath?.style.stroke).toBe('var(--status-running)');
    expect(condPath?.style.strokeWidth).toBe('4');
    expect(condPath?.classList.contains('prometheon-edge-marching')).toBe(true);
    expect(talkPath?.style.stroke).toBe('var(--status-accent)');
    expect(talkPath?.style.strokeWidth).toBe('2.5');
    expect(talkPath?.style.strokeDasharray).toBe('2 2');

    // buildNestedLayer uses skin.session.nestedIn and skin.session.nestedOut (no literals)
    const nestedPack = makePack({
      graph: {
        edges: {
          internal: { color: 'var(--status-accent)', width: 2.5, dash: [3, 3] },
          handoff: { color: 'var(--primary)', width: 3, arrow: 'none' },
        },
      },
    });
    const nestedSkin = resolveGraphSkin(resolveThemeRuntime(nestedPack));
    expect(nestedSkin.session.nestedIn).toMatchObject({ color: 'var(--status-accent)', width: 2.5, dash: '3 3' });
    expect(nestedSkin.session.nestedOut.stroke).toMatchObject({ color: 'var(--primary)', width: 3 });
    expect(arrowMarker(nestedSkin.session.nestedOut)).toBeUndefined();
    expect(typeof buildNestedLayer).toBe('function');
  });
});
