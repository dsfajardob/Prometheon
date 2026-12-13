import { describe, expect, it } from 'vitest';
import type { FlowGraph, FlowNode, NodeId } from '@prometheon/contracts';
import {
  autoLayoutFlowGraph,
  getNodeCardDimensions,
  turnRoundFlowEngine,
} from './flowEngineClass';
import type { TurnContainerLayout } from './flowEngineClass';
import {
  createBlankTurnAwareFlow,
  createSoftwareFactoryTemplateFlow,
  listBuiltInFlowGraphTemplates,
} from './flowTemplatesLibrary';
import { detectLoopExecutionGroups } from './loopGroups';

interface Rect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

const MIN_VISUAL_GAP_PX = 36;

function rectGap(a: Rect, b: Rect): number {
  const gapX = Math.max(a.x - (b.x + b.width), b.x - (a.x + a.width));
  const gapY = Math.max(a.y - (b.y + b.height), b.y - (a.y + a.height));
  return Math.max(gapX, gapY);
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

  // 4. Strict Loop Interior Anti-Clipping Invariant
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
    // Note: loopGroups.ts computes bounds.height using ESTIMATED_NODE_CARD_HEIGHT (210)
    // + LOOP_PACKAGE_PADDING_BOTTOM (44) = 254, yielding 30px bottom clearance for 224px agent cards.
    const loopInterior = {
      left: group.bounds.x + 44,
      top: group.bounds.y + 104,
      right: group.bounds.x + group.bounds.width - 44,
      bottom: group.bounds.y + group.bounds.height - 30,
    };
    for (const memberId of group.memberNodeIds) {
      const member = nodeById.get(memberId);
      expect(member).toBeDefined();
      if (member === undefined) {
        continue;
      }
      assertRectInside(
        `${label} loop ${group.loopNodeId} member ${memberId}`,
        nodeRect(member),
        loopInterior,
      );
    }
  }

  // 5. Strict Turn Interior Anti-Clipping Invariant
  for (const container of containers) {
    const consultFooter = container.consultAgentNames.length > 0 ? 36 : 0;
    const turnInterior = {
      left: container.x + 36,
      top: container.y + 64,
      right: container.x + container.width - 36,
      bottom: container.y + container.height - 32 - consultFooter,
    };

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
      } else {
        assertRectInside(
          `${label} turn ${container.turn.id} member ${memberId}`,
          nodeRect(member),
          turnInterior,
        );
      }
    }
  }
}

describe('Visual layout invariants & anti-clipping guarantees', () => {
  it('enforces turn container, card gap, loop interior, and turn interior invariants across all built-in templates, blank flow, and autoLayoutFlowGraph', () => {
    const templates = listBuiltInFlowGraphTemplates('/tmp/repo');
    expect(templates).toHaveLength(4);

    const sf = createSoftwareFactoryTemplateFlow('/tmp/repo');
    const scrambledSoftwareFactory: FlowGraph = {
      ...sf,
      nodes: sf.nodes.map((node) => ({
        ...node,
        position: { x: 0, y: 0 },
      })),
    };

    const cases: readonly { readonly label: string; readonly graph: FlowGraph }[] = [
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

    // Also verify Software Factory and Blank Flow specific container counts
    expect(
      turnRoundFlowEngine.computeTurnGroupContainers(sf),
    ).toHaveLength(5);
    expect(
      turnRoundFlowEngine.computeTurnGroupContainers(
        createBlankTurnAwareFlow('Visual Test'),
      ),
    ).toHaveLength(1);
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
    const end = laidOutBlank.nodes.find((n) => 'End' in n.kind)!;
    expect(start.position.x + 128).toBeLessThan(turn1.x);
    expect(turn1.x - (start.position.x + 128)).toBeLessThanOrEqual(80);
    expect(end.position.x).toBeGreaterThan(turn1.x + turn1.width);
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
});
