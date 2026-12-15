import type {
  FlowNode,
  FlowNodeUiMeta,
  NodeId,
  NodeKindTag,
  NodePosition,
  PluginRegistry,
} from '@prometheon/contracts';
import type {
  FlowPaletteDropPayload,
  FlowPaletteNodeKind,
} from './FlowGraphPaletteSidebar';

function getPaletteNodePrefix(kind: FlowPaletteNodeKind): string {
  switch (kind) {
    case 'Start':
      return 'start';
    case 'End':
      return 'end';
    case 'Input':
      return 'input';
    case 'Agent':
      return 'agent';
    case 'Harness':
      return 'harness';
    case 'LoopController':
      return 'loop';
    case 'AutoGate':
      return 'gate';
    default:
      return kind satisfies never;
  }
}

function toBaseNodeKindTag(kind: FlowPaletteNodeKind): NodeKindTag {
  switch (kind) {
    case 'Start':
    case 'End':
    case 'Input':
    case 'Agent':
    case 'Harness':
    case 'LoopController':
      return kind;
    case 'AutoGate':
      return 'Agent';
    default:
      return kind satisfies never;
  }
}

export function allocatePaletteNodeId(
  existingNodes: readonly FlowNode[],
  kind: FlowPaletteNodeKind,
): NodeId {
  const existingIds = new Set<string>(existingNodes.map((node) => node.id));
  const prefix = getPaletteNodePrefix(kind);
  let index = existingNodes.length + 1;
  while (existingIds.has(`${prefix}-${String(index)}`)) {
    index += 1;
  }
  return `${prefix}-${String(index)}`;
}

export function allocateNextPalettePosition(
  existingCount: number,
): NodePosition {
  const col = existingCount % 4;
  const row = Math.floor(existingCount / 4) % 4;
  return {
    x: 120 + col * 252,
    y: 120 + row * 136,
  };
}

export function createPaletteFlowNode(params: {
  readonly registry: PluginRegistry;
  readonly existingNodes: readonly FlowNode[];
  readonly kind: FlowPaletteNodeKind;
  readonly position: NodePosition;
  readonly turnId: string | null;
  readonly roundId?: string | null | undefined;
}): FlowNode {
  const { registry, existingNodes, kind, position, turnId, roundId } = params;
  const baseKind = toBaseNodeKindTag(kind);
  const plugin = registry.nodes[baseKind];
  const nextId = allocatePaletteNodeId(existingNodes, kind);
  const created = plugin.createDefaultNode(nextId, position);

  if (kind === 'Start' || kind === 'End') {
    return created;
  }

  if (kind === 'AutoGate') {
    const nextUiMeta: FlowNodeUiMeta = {
      ...(created.ui_meta ?? {}),
      turn_id: turnId,
      round_id: roundId ?? null,
      gate_role: 'AutoDecision',
      agent_name: 'select · auto',
      agent_role: 'Auto Decision Gate',
      agent_output_kind: 'Verdict',
    };
    return {
      ...created,
      label: 'select · auto',
      ui_meta: nextUiMeta,
    };
  }

  if (turnId !== null || (roundId !== undefined && roundId !== null)) {
    const nextUiMeta: FlowNodeUiMeta = {
      ...(created.ui_meta ?? {}),
      ...(turnId !== null ? { turn_id: turnId } : {}),
      ...(roundId !== undefined && roundId !== null ? { round_id: roundId } : {}),
    };
    return {
      ...created,
      ui_meta: nextUiMeta,
    };
  }

  return created;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function isFlowPaletteNodeKind(value: unknown): value is FlowPaletteNodeKind {
  return (
    value === 'Start' ||
    value === 'End' ||
    value === 'Input' ||
    value === 'Agent' ||
    value === 'Harness' ||
    value === 'LoopController' ||
    value === 'AutoGate'
  );
}

export function parseFlowPaletteDropPayload(
  raw: string,
): FlowPaletteDropPayload | null {
  if (raw.trim().length === 0) {
    return null;
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!isRecord(parsed)) {
    return null;
  }
  const typeVal = parsed['type'];
  if (typeVal === 'agent') {
    const agentId = parsed['agentId'];
    if (typeof agentId === 'string' && agentId.trim().length > 0) {
      return { type: 'agent', agentId };
    }
    return null;
  }
  if (typeVal === 'node') {
    const kindVal = parsed['kind'];
    if (isFlowPaletteNodeKind(kindVal)) {
      return { type: 'node', kind: kindVal };
    }
    return null;
  }
  return null;
}
