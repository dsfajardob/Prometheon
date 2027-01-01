/// <reference types="node" />
import { readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import {
  CANONICAL_PORTS,
  createDefaultPortsForKind,
} from '@prometheon/contracts';
import type {
  FlowEdge,
  FlowGraph,
  FlowNode,
  FlowTurnDef,
  NodeId,
  NodeKind,
} from '@prometheon/contracts';
import {
  autoLayoutFlowGraph,
  getNodeCardDimensions,
  INTER_ROW_CORRIDOR_Y,
  TURN_GROUP_CONSULT_FOOTER_HEIGHT,
  TURN_GROUP_MIN_HEIGHT,
  TURN_GROUP_MIN_WIDTH,
  TURN_GROUP_PAD_BOTTOM,
  TURN_GROUP_PAD_TOP,
  TURN_GROUP_PAD_X,
  turnRoundFlowEngine,
} from './flowEngineClass';
import type { TurnContainerLayout } from './flowEngineClass';
import { parseFlowConfigFile } from './harnessApiClient';
import {
  createBlankTurnAwareFlow,
  findBuiltInFlowGraphTemplate,
  listBuiltInFlowGraphTemplates,
} from './flowTemplatesLibrary';
import {
  detectLoopExecutionGroups,
  LOOP_PACKAGE_HEADER_HEIGHT,
  LOOP_PACKAGE_PADDING_BOTTOM,
  LOOP_PACKAGE_PADDING_X,
  LOOP_PACKAGE_ROUTER_LANE_WIDTH,
} from './loopGroups';

interface Rect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

interface ViewportSpec {
  readonly label: string;
  readonly width: number;
  readonly height: number;
  readonly chromeWidth: number;
  readonly chromeHeight: number;
  readonly padding: number;
}

const MIN_VISUAL_GAP_PX = 36;
const ROUTER_VISUAL_RIGHT_OFFSET_X = 124;
const MIN_ROUTER_CLEARANCE_PX = 12;
const LOOP_HEADER_GAP_PX = 20;

const DESKTOP_VIEWPORTS: readonly ViewportSpec[] = [
  {
    label: '1280x800',
    width: 1280,
    height: 800,
    chromeWidth: 276,
    chromeHeight: 172,
    padding: 0.12,
  },
  {
    label: '1440x900',
    width: 1440,
    height: 900,
    chromeWidth: 276,
    chromeHeight: 172,
    padding: 0.12,
  },
  {
    label: '1920x1080',
    width: 1920,
    height: 1080,
    chromeWidth: 276,
    chromeHeight: 172,
    padding: 0.12,
  },
  {
    label: '2560x1440',
    width: 2560,
    height: 1440,
    chromeWidth: 276,
    chromeHeight: 172,
    padding: 0.12,
  },
];

function rectGap(a: Rect, b: Rect): number {
  const gapX = Math.max(a.x - (b.x + b.width), b.x - (a.x + a.width));
  const gapY = Math.max(a.y - (b.y + b.height), b.y - (a.y + a.height));
  return Math.max(gapX, gapY);
}

function rectsIntersect(a: Rect, b: Rect): boolean {
  return (
    a.x < b.x + b.width &&
    a.x + a.width > b.x &&
    a.y < b.y + b.height &&
    a.y + a.height > b.y
  );
}

function nodeRect(node: FlowNode): Rect {
  const dims = getNodeCardDimensions(node);
  return {
    x: node.position.x,
    y: node.position.y,
    width: dims.width,
    height: dims.height,
  };
}

function assertRectInside(
  label: string,
  inner: Rect,
  bounds: {
    readonly left: number;
    readonly top: number;
    readonly right: number;
    readonly bottom: number;
  },
): void {
  expect(
    inner.x,
    `${label}: left edge ${String(inner.x)} must be >= ${String(bounds.left)}`,
  ).toBeGreaterThanOrEqual(bounds.left);
  expect(
    inner.y,
    `${label}: top edge ${String(inner.y)} must be >= ${String(bounds.top)}`,
  ).toBeGreaterThanOrEqual(bounds.top);
  expect(
    inner.x + inner.width,
    `${label}: right edge ${String(inner.x + inner.width)} must be <= ${String(bounds.right)}`,
  ).toBeLessThanOrEqual(bounds.right);
  expect(
    inner.y + inner.height,
    `${label}: bottom edge ${String(inner.y + inner.height)} must be <= ${String(bounds.bottom)}`,
  ).toBeLessThanOrEqual(bounds.bottom);
}

function isExternalToTurns(node: FlowNode): boolean {
  if ('Start' in node.kind || 'End' in node.kind) {
    return true;
  }
  const turnId = node.ui_meta?.turn_id ?? null;
  if (turnId !== null && turnId.trim().length > 0) {
    return false;
  }
  if ('Input' in node.kind) {
    return true;
  }
  return (
    'Harness' in node.kind &&
    node.ui_meta?.gate_role !== undefined &&
    node.ui_meta.gate_role !== null
  );
}

function computeGraphBoundingBox(graph: FlowGraph): Rect {
  const containers = turnRoundFlowEngine.computeTurnGroupContainers(graph);
  let minX = Number.POSITIVE_INFINITY;
  let minY = Number.POSITIVE_INFINITY;
  let maxRight = Number.NEGATIVE_INFINITY;
  let maxBottom = Number.NEGATIVE_INFINITY;

  for (const container of containers) {
    minX = Math.min(minX, container.x);
    minY = Math.min(minY, container.y);
    maxRight = Math.max(maxRight, container.x + container.width);
    maxBottom = Math.max(maxBottom, container.y + container.height);
  }

  for (const node of graph.nodes) {
    const dims = getNodeCardDimensions(node);
    minX = Math.min(minX, node.position.x);
    minY = Math.min(minY, node.position.y);
    maxRight = Math.max(maxRight, node.position.x + dims.width);
    maxBottom = Math.max(maxBottom, node.position.y + dims.height);
  }

  if (!Number.isFinite(minX)) {
    return { x: 0, y: 0, width: 1, height: 1 };
  }

  return {
    x: minX,
    y: minY,
    width: Math.max(1, maxRight - minX),
    height: Math.max(1, maxBottom - minY),
  };
}

function computeFitViewZoom(bounds: Rect, viewport: ViewportSpec): number {
  const canvasWidth = viewport.width - viewport.chromeWidth;
  const canvasHeight = viewport.height - viewport.chromeHeight;
  const usableWidth = canvasWidth * (1 - 2 * viewport.padding);
  const usableHeight = canvasHeight * (1 - 2 * viewport.padding);
  return Math.min(usableWidth / bounds.width, usableHeight / bounds.height);
}

function countContainerRows(
  containers: readonly TurnContainerLayout[],
): number {
  if (containers.length === 0) {
    return 0;
  }
  const sortedByY = [...containers].sort((a, b) => a.y - b.y);
  let rows = 1;
  let currentRowMaxBottom =
    (sortedByY[0]?.y ?? 0) + (sortedByY[0]?.height ?? 0);

  for (let i = 1; i < sortedByY.length; i += 1) {
    const container = sortedByY[i];
    if (container === undefined) {
      continue;
    }
    if (container.y >= currentRowMaxBottom + INTER_ROW_CORRIDOR_Y - 20) {
      rows += 1;
      currentRowMaxBottom = container.y + container.height;
    } else if (container.y + container.height > currentRowMaxBottom) {
      currentRowMaxBottom = container.y + container.height;
    }
  }
  return rows;
}

function buildSyntheticMultiTurnGraph(turnCount: number): FlowGraph {
  const turns: FlowTurnDef[] = [];
  const nodes: FlowNode[] = [];
  const edges: FlowEdge[] = [];

  const makeNode = (
    id: NodeId,
    label: string,
    kind: NodeKind,
    turnId: string | null,
    extras?: {
      readonly agentName?: string;
      readonly consultAgentNames?: readonly string[];
    },
  ): FlowNode => {
    const ports = createDefaultPortsForKind(kind);
    return {
      id,
      label,
      position: { x: 0, y: 0 },
      kind,
      inputs: ports.inputs,
      outputs: ports.outputs,
      ui_meta: {
        turn_id: turnId,
        round_id: 'round_1',
        parent_loop_id: null,
        gate_role: null,
        consult_agent_names:
          extras?.consultAgentNames !== undefined
            ? [...extras.consultAgentNames]
            : null,
        input_media_kind: null,
        loop_member_ids: null,
      },
    };
  };

  nodes.push(makeNode('node-start', 'Start', { Start: {} }, null));

  let previousNodeId: NodeId | null = null;
  for (let i = 1; i <= turnCount; i += 1) {
    const turnId = `turn_${String(i)}`;
    turns.push({
      id: turnId,
      order_index: i,
      title: `${String(i)} Stage ${String(i)}`,
      description: `Synthetic stage ${String(i)}`,
    });

    const primaryId = `agent-stage-${String(i)}-a`;
    nodes.push(
      makeNode(
        primaryId,
        `Agent ${String(i)}A`,
        {
          Harness: {
            cli_bin: 'claude',
            args_template: ['--prompt', '{{prompt}}'],
            prompt_template: '{{prompt}}',
            output_globs: [],
          },
        },
        turnId,
        i % 2 === 1 ? { consultAgentNames: ['Architect', 'QA'] } : undefined,
      ),
    );

    if (previousNodeId !== null) {
      edges.push({
        id: `edge-stage-${String(i - 1)}-to-${String(i)}`,
        source_node: previousNodeId,
        source_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        target_node: primaryId,
        target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      });
    }

    if (i % 3 === 1) {
      const secondaryId = `agent-stage-${String(i)}-b`;
      nodes.push(
        makeNode(
          secondaryId,
          `Agent ${String(i)}B`,
          {
            Harness: {
              cli_bin: 'codex',
              args_template: ['--prompt', '{{prompt}}'],
              prompt_template: '{{prompt}}',
              output_globs: [],
            },
          },
          turnId,
        ),
      );
      edges.push({
        id: `edge-stage-${String(i)}-a-to-b`,
        source_node: primaryId,
        source_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
        target_node: secondaryId,
        target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      });
      previousNodeId = secondaryId;
    } else {
      previousNodeId = primaryId;
    }
  }

  nodes.push(makeNode('node-end', 'End', { End: {} }, null));

  const rawGraph: FlowGraph = {
    id: `flow-synthetic-${String(turnCount)}`,
    name: `Synthetic ${String(turnCount)}-Turn Pipeline`,
    description: `Generated ${String(turnCount)}-turn graph for row-wrapping tests`,
    nodes,
    edges,
    ui_meta: {
      turns,
      is_template: false,
      template_badge: null,
      rounds: [
        {
          id: 'round_1',
          order_index: 1,
          short_label: 'R1',
          title: 'Round 1',
          turn_ids: turns.map((t) => t.id),
          auto_advance: true,
        },
      ],
      active_round_id: 'round_1',
      engine_class: turnRoundFlowEngine.className,
      config_file_path: null,
    },
  };

  return autoLayoutFlowGraph(rawGraph);
}

function assertGraphVisualInvariants(label: string, graph: FlowGraph): void {
  const declaredTurns = graph.ui_meta?.turns ?? [];
  const containers: readonly TurnContainerLayout[] =
    turnRoundFlowEngine.computeTurnGroupContainers(graph);

  // 1. Every declared turn renders a TurnContainerLayout
  expect(
    containers.length,
    `${label}: expected container for every declared turn`,
  ).toBe(declaredTurns.length);
  expect(containers.map((c) => c.turn.id)).toEqual(
    [...declaredTurns]
      .sort((a, b) => a.order_index - b.order_index)
      .map((t) => t.id),
  );

  // 2a. Minimum >= 36px gap between every pair of TurnContainerLayouts
  for (let i = 0; i < containers.length; i += 1) {
    const a = containers[i];
    if (a === undefined) {
      continue;
    }
    expect(a.width).toBeGreaterThanOrEqual(TURN_GROUP_MIN_WIDTH);
    expect(a.height).toBeGreaterThanOrEqual(TURN_GROUP_MIN_HEIGHT);
    for (let j = i + 1; j < containers.length; j += 1) {
      const b = containers[j];
      if (b === undefined) {
        continue;
      }
      expect(
        rectGap(a, b),
        `${label}: gap between turns ${a.turn.id} and ${b.turn.id}`,
      ).toBeGreaterThanOrEqual(MIN_VISUAL_GAP_PX);
    }
  }

  // 2b. Minimum >= 36px gap between any TurnContainerLayout and any external node
  const externalNodes = graph.nodes.filter(isExternalToTurns);
  for (const container of containers) {
    for (const extNode of externalNodes) {
      expect(
        rectGap(container, nodeRect(extNode)),
        `${label}: gap between turn ${container.turn.id} and external node ${extNode.id}`,
      ).toBeGreaterThanOrEqual(MIN_VISUAL_GAP_PX);
    }
  }

  // 3. Minimum >= 36px gap between every pair of visible non-loop-controller node cards
  const visibleCards = graph.nodes.filter(
    (node) => !('LoopController' in node.kind),
  );
  for (let i = 0; i < visibleCards.length; i += 1) {
    const a = visibleCards[i];
    if (a === undefined) {
      continue;
    }
    for (let j = i + 1; j < visibleCards.length; j += 1) {
      const b = visibleCards[j];
      if (b === undefined) {
        continue;
      }
      expect(
        rectGap(nodeRect(a), nodeRect(b)),
        `${label}: gap between cards ${a.id} and ${b.id}`,
      ).toBeGreaterThanOrEqual(MIN_VISUAL_GAP_PX);
    }
  }

  // 4. Strict Loop Interior & Router-Lane Anti-Clipping Invariant
  const nodeById = new Map<NodeId, FlowNode>(
    graph.nodes.map((node) => [node.id, node] as const),
  );
  const loopGroups = detectLoopExecutionGroups(graph.nodes, graph.edges);
  const loopGroupById = new Map(
    loopGroups.map((group) => [group.loopNodeId, group] as const),
  );

  for (const group of loopGroups) {
    if (group.memberNodeIds.length === 0) {
      continue;
    }
    const loopInterior = {
      left: group.bounds.x + LOOP_PACKAGE_ROUTER_LANE_WIDTH,
      top: group.bounds.y + LOOP_PACKAGE_HEADER_HEIGHT + LOOP_HEADER_GAP_PX,
      right: group.bounds.x + group.bounds.width - LOOP_PACKAGE_PADDING_X,
      bottom: group.bounds.y + group.bounds.height - LOOP_PACKAGE_PADDING_BOTTOM,
    };
    const routerRight = group.bounds.x + ROUTER_VISUAL_RIGHT_OFFSET_X;

    for (const memberId of group.memberNodeIds) {
      const member = nodeById.get(memberId);
      expect(member).toBeDefined();
      if (member === undefined) {
        continue;
      }
      expect(
        member.position.x - routerRight,
        `${label} loop ${group.loopNodeId} member ${memberId} router clearance`,
      ).toBeGreaterThanOrEqual(MIN_ROUTER_CLEARANCE_PX);

      assertRectInside(
        `${label} loop ${group.loopNodeId} member ${memberId}`,
        nodeRect(member),
        loopInterior,
      );
    }
  }

  // 5. Strict Turn Interior & Consult-Chip Footer Anti-Clipping Invariant
  for (const container of containers) {
    const consultFooter =
      container.consultAgentNames.length > 0
        ? TURN_GROUP_CONSULT_FOOTER_HEIGHT
        : 0;
    const turnInterior = {
      left: container.x + TURN_GROUP_PAD_X,
      top: container.y + TURN_GROUP_PAD_TOP,
      right: container.x + container.width - TURN_GROUP_PAD_X,
      bottom: container.y + container.height - TURN_GROUP_PAD_BOTTOM - consultFooter,
    };
    const footerRect: Rect | null =
      consultFooter > 0
        ? {
            x: container.x,
            y: container.y + container.height - TURN_GROUP_CONSULT_FOOTER_HEIGHT,
            width: container.width,
            height: TURN_GROUP_CONSULT_FOOTER_HEIGHT,
          }
        : null;

    for (const memberId of container.memberNodeIds) {
      const member = nodeById.get(memberId);
      expect(member).toBeDefined();
      if (member === undefined) {
        continue;
      }
      const loopGroup = 'LoopController' in member.kind
        ? loopGroupById.get(member.id)
        : undefined;
      if (loopGroup !== undefined && loopGroup.memberNodeIds.length > 0) {
        assertRectInside(
          `${label} turn ${container.turn.id} loop bounds ${memberId}`,
          loopGroup.bounds,
          turnInterior,
        );
        if (footerRect !== null) {
          expect(
            rectsIntersect(loopGroup.bounds, footerRect),
            `${label} turn ${container.turn.id} loop bounds must not intersect consult footer`,
          ).toBe(false);
        }
      } else {
        const rect = nodeRect(member);
        assertRectInside(
          `${label} turn ${container.turn.id} member ${memberId}`,
          rect,
          turnInterior,
        );
        if (footerRect !== null) {
          expect(
            rectsIntersect(rect, footerRect),
            `${label} turn ${container.turn.id} member ${memberId} must not intersect consult footer`,
          ).toBe(false);
        }
      }
    }
  }
}

describe('Visual layout invariants & multi-resolution anti-clipping guarantees', () => {
  it('enforces turn container, card gap, loop router-lane, and consult-footer invariants across all built-in templates, blank flow, and autoLayoutFlowGraph', () => {
    const templates = listBuiltInFlowGraphTemplates('/tmp/repo');
    expect(templates).toHaveLength(20);

    const sf = findBuiltInFlowGraphTemplate('tpl_software_factory', '/tmp/repo');
    const scrambledSoftwareFactory: FlowGraph = {
      ...sf,
      nodes: sf.nodes.map((node) => ({
        ...node,
        position: { x: 0, y: 0 },
      })),
    };

    const cases: readonly { readonly label: string; readonly graph: FlowGraph }[] =
      [
        ...templates.map((graph) => ({ label: graph.name, graph })),
        { label: 'Blank Flow', graph: createBlankTurnAwareFlow('Visual Test') },
        {
          label: 'AutoLayout Software Factory',
          graph: autoLayoutFlowGraph(scrambledSoftwareFactory),
        },
      ];

    for (const testCase of cases) {
      assertGraphVisualInvariants(testCase.label, testCase.graph);
    }

    // Software Factory canonical agent labels & consult-chip footer alignment
    const pmPlanning = sf.nodes.find((n) => n.id === 'agent-pm');
    expect(pmPlanning?.label).toBe('PM');
    expect(
      pmPlanning !== undefined &&
        'Agent' in pmPlanning.kind &&
        pmPlanning.kind.Agent.agent_id,
    ).toBe('agt_starter_pm');
    expect(
      ['agent-backend-dev', 'agent-qa'].map((id) => sf.nodes.find((n) => n.id === id)?.label),
    ).toEqual(['Backend Dev', 'QA']);

    const sfContainers = turnRoundFlowEngine.computeTurnGroupContainers(sf);
    expect(sfContainers).toHaveLength(3);
    // Talk lines draw no consult footer; the footer is checked on a copy whose Implementation
    // Backend Dev consults the Architect and the PM by name.
    expect(sfContainers[2]?.consultAgentNames).toEqual([]);
    const consultingSf: FlowGraph = {
      ...sf,
      nodes: sf.nodes.map((n) =>
        n.id === 'agent-backend-dev' &&
        n.ui_meta !== undefined &&
        n.ui_meta !== null
          ? { ...n, ui_meta: { ...n.ui_meta, consult_agent_names: ['Architect', 'PM'] } }
          : n,
      ),
    };
    assertGraphVisualInvariants('Consulting Standard product team', consultingSf);
    expect(
      turnRoundFlowEngine.computeTurnGroupContainers(consultingSf)[2]
        ?.consultAgentNames,
    ).toEqual(['Architect', 'PM']);
    expect(countContainerRows(sfContainers)).toBe(1);
    // A flow wraps to a second row: the frozen old team, whose Integration step sits below.
    const root = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..', '..');
    const teamV8 = turnRoundFlowEngine.compileConfigToGraph(
      parseFlowConfigFile(
        JSON.parse(readFileSync(join(root, 'tests', 'fixtures', 'flows', 'standard-team-v8.json'), 'utf8')) as unknown,
      ),
    );
    assertGraphVisualInvariants('Standard product team v8', teamV8);
    expect(countContainerRows(turnRoundFlowEngine.computeTurnGroupContainers(teamV8))).toBe(2);

    expect(
      turnRoundFlowEngine.computeTurnGroupContainers(
        createBlankTurnAwareFlow('Visual Test'),
      ),
    ).toHaveLength(1);
  });

  it('keeps the off-by-default Breaker inside Card Rounds, between the developers and QA, clear of every card', () => {
    const sf = findBuiltInFlowGraphTemplate('tpl_software_factory', '/tmp/repo');
    const breaker = sf.nodes.find((n) => n.id === 'agent-breaker');
    expect(breaker?.ui_meta?.enabled).toBe(false);
    expect(breaker?.ui_meta?.parent_loop_id).toBe('dev-loop');
    const devLoop = detectLoopExecutionGroups(sf.nodes, sf.edges).find(
      (g) => g.loopNodeId === 'dev-loop',
    );
    expect(devLoop?.memberNodeIds).toContain('agent-breaker');
    const between = (pick: (e: FlowEdge) => string, keep: (e: FlowEdge) => boolean) =>
      sf.edges.filter(keep).map(pick);
    expect(between((e) => e.source_node, (e) => e.target_node === 'agent-breaker')).toEqual([
      'agent-backend-dev',
      'agent-frontend-dev',
    ]);
    // Its workspace and its report reach QA.
    expect(between((e) => `${e.target_node}:${e.target_port}`, (e) => e.source_node === 'agent-breaker')).toEqual([
      'agent-qa:workspace',
      'agent-qa:feedback',
    ]);
    if (breaker === undefined) return;
    for (const other of sf.nodes) {
      if (other.id === breaker.id || 'LoopController' in other.kind) continue;
      expect(
        rectGap(nodeRect(breaker), nodeRect(other)),
        `Breaker clearance to ${other.id}`,
      ).toBeGreaterThanOrEqual(MIN_VISUAL_GAP_PX);
    }
  });

  it('collects cross-turn Conversation edge partner names into consultAgentNames without overlap', () => {
    const baseSf = findBuiltInFlowGraphTemplate(
      'tpl_software_factory',
      '/tmp/repo',
    );
    const crossTurnEdge: FlowEdge = {
      id: 'edge-cross-turn-talk',
      source_node: 'agent-pm-spec',
      source_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
      target_node: 'agent-qa',
      target_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
      kind: 'Forward',
      interaction: 'Conversation',
    };
    const withCrossTurnTalk = autoLayoutFlowGraph({
      ...baseSf,
      edges: [...baseSf.edges, crossTurnEdge],
    });
    assertGraphVisualInvariants('Cross-Turn Conversation Talk', withCrossTurnTalk);

    const containers =
      turnRoundFlowEngine.computeTurnGroupContainers(withCrossTurnTalk);
    const spec = containers.find((c) => c.turn.id === 'turn_1_spec');
    const implementation = containers.find((c) => c.turn.id === 'turn_3_impl');
    expect(spec?.consultAgentNames).toContain('QA');
    expect(implementation?.consultAgentNames).toContain('PM');
  });

  it('anchors Start and End snugly around turns in autoLayoutFlowGraph including empty turns', () => {
    const baseBlank = createBlankTurnAwareFlow('Snug Anchor Test');
    const laidOutBlank = autoLayoutFlowGraph({
      ...baseBlank,
      nodes: baseBlank.nodes.map((n) => ({ ...n, position: { x: 0, y: 0 } })),
    });
    assertGraphVisualInvariants('AutoLayout Blank', laidOutBlank);

    const blankContainers =
      turnRoundFlowEngine.computeTurnGroupContainers(laidOutBlank);
    expect(blankContainers).toHaveLength(1);
    const turn1 = blankContainers[0]!;
    const start = laidOutBlank.nodes.find((n) => 'Start' in n.kind)!;
    const workspaceInput = laidOutBlank.nodes.find((n) => 'Input' in n.kind)!;
    const end = laidOutBlank.nodes.find((n) => 'End' in n.kind)!;
    const startDims = getNodeCardDimensions(start);
    const inputDims = getNodeCardDimensions(workspaceInput);
    expect(start.position.x + startDims.width).toBeLessThan(
      workspaceInput.position.x,
    );
    expect(
      workspaceInput.position.x - (start.position.x + startDims.width),
    ).toBeGreaterThanOrEqual(48);
    expect(
      workspaceInput.position.x - (start.position.x + startDims.width),
    ).toBeLessThanOrEqual(80);
    expect(workspaceInput.position.x + inputDims.width).toBeLessThan(turn1.x);
    expect(
      turn1.x - (workspaceInput.position.x + inputDims.width),
    ).toBeGreaterThanOrEqual(48);
    expect(
      turn1.x - (workspaceInput.position.x + inputDims.width),
    ).toBeLessThanOrEqual(80);
    expect(end.position.x).toBeGreaterThan(turn1.x + turn1.width);
    expect(end.position.x - (turn1.x + turn1.width)).toBeGreaterThanOrEqual(48);
    expect(end.position.x - (turn1.x + turn1.width)).toBeLessThanOrEqual(80);

    // Add an empty second turn and verify autoLayoutFlowGraph preserves >= 36px gaps
    const withEmptyTurn: FlowGraph = {
      ...laidOutBlank,
      ui_meta: {
        ...laidOutBlank.ui_meta!,
        turns: [
          ...laidOutBlank.ui_meta!.turns,
          {
            id: 'turn_2_empty',
            order_index: 2,
            title: '2 Empty',
            description: 'Empty placeholder turn',
          },
        ],
      },
    };
    const laidOutWithEmpty = autoLayoutFlowGraph(withEmptyTurn);
    assertGraphVisualInvariants(
      'AutoLayout With Empty Turn',
      laidOutWithEmpty,
    );
  });

  it('maintains readable fitView zoom across 1280x800, 1440x900, 1920x1080, and 2560x1440 for all 4 templates, blank flow, 6-turn, and 9-turn graphs', () => {
    const templates = listBuiltInFlowGraphTemplates('/tmp/repo');
    const blank = createBlankTurnAwareFlow('Zoom Baseline');
    const sixTurn = buildSyntheticMultiTurnGraph(6);
    const nineTurn = buildSyntheticMultiTurnGraph(9);

    assertGraphVisualInvariants('Synthetic 6-Turn Pipeline', sixTurn);
    assertGraphVisualInvariants('Synthetic 9-Turn Pipeline', nineTurn);

    expect(
      countContainerRows(
        turnRoundFlowEngine.computeTurnGroupContainers(sixTurn),
      ),
    ).toBe(2);
    expect(
      countContainerRows(
        turnRoundFlowEngine.computeTurnGroupContainers(nineTurn),
      ),
    ).toBeGreaterThanOrEqual(2);

    // 1-3 turn templates stay on a single compact horizontal row
    for (const tpl of templates) {
      if ((tpl.ui_meta?.turns.length ?? 0) <= 3) {
        expect(
          countContainerRows(
            turnRoundFlowEngine.computeTurnGroupContainers(tpl),
          ),
          `${tpl.name} should stay on 1 row`,
        ).toBe(1);
      }
    }

    const graphsToCheck: readonly { readonly label: string; readonly graph: FlowGraph }[] =
      [
        ...templates.map((g) => ({ label: g.name, graph: g })),
        { label: 'Blank Flow', graph: blank },
        { label: '6-Turn Pipeline', graph: sixTurn },
        { label: '9-Turn Pipeline', graph: nineTurn },
      ];

    for (const entry of graphsToCheck) {
      const bounds = computeGraphBoundingBox(entry.graph);
      for (const viewport of DESKTOP_VIEWPORTS) {
        const zoom = computeFitViewZoom(bounds, viewport);
        expect(
          zoom,
          `${entry.label} at ${viewport.label} zoom (${zoom.toFixed(3)}) must remain legible`,
        ).toBeGreaterThan(0.3);
      }

      if (entry.graph.id === 'tpl_software_factory') {
        const vp1440 = DESKTOP_VIEWPORTS.find((v) => v.label === '1440x900')!;
        const vp1920 = DESKTOP_VIEWPORTS.find((v) => v.label === '1920x1080')!;
        expect(
          computeFitViewZoom(bounds, vp1440),
          'Software Factory zoom at 1440x900',
        ).toBeGreaterThanOrEqual(0.48);
        expect(
          computeFitViewZoom(bounds, vp1920),
          'Software Factory zoom at 1920x1080',
        ).toBeGreaterThanOrEqual(0.65);
      }
    }
  });
});
