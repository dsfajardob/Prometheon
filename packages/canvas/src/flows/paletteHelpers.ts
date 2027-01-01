import type {
  AgentProfile,
  FlowNode,
  FlowNodeUiMeta,
  NodeId,
  NodeKindTag,
  NodePosition,
  PluginListEntry,
  PluginRegistry,
  SessionTemplateDocument,
} from '@prometheon/contracts';

export const FLOW_PALETTE_MIME_TYPE: string =
  'application/prometheon-flow-palette';

export type FlowPaletteNodeKind = NodeKindTag | 'AutoGate';

export type FlowPaletteDropPayload =
  | {
      readonly type: 'agent';
      readonly agentId: string;
    }
  | {
      readonly type: 'node';
      readonly kind: FlowPaletteNodeKind;
    };

/** Maps a named agent icon color onto its semantic CSS token, falling back when unset. */
export function resolveAgentIconColorToken(
  iconColor: string | null | undefined,
  emptyFallback = 'var(--muted-foreground)',
): string {
  if (
    iconColor === undefined ||
    iconColor === null ||
    iconColor.trim().length === 0
  ) {
    return emptyFallback;
  }
  switch (iconColor.trim().toLowerCase()) {
    case 'rose':
    case 'pink':
      return 'var(--status-error)';
    case 'emerald':
    case 'green':
    case 'teal':
      return 'var(--status-success)';
    case 'sky':
    case 'cyan':
    case 'blue':
      return 'var(--status-running)';
    case 'indigo':
      return 'var(--primary)';
    case 'violet':
    case 'purple':
      return 'var(--status-accent)';
    case 'amber':
    case 'orange':
    case 'yellow':
      return 'var(--status-warning)';
    default:
      return 'var(--muted-foreground)';
  }
}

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
    case 'Code':
      return 'code';
    case 'LoopController':
      return 'loop';
    case 'Router':
      return 'router';
    case 'SubFlow':
      return 'flow';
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
    case 'Code':
    case 'LoopController':
    case 'Router':
    case 'SubFlow':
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
    value === 'Code' ||
    value === 'LoopController' ||
    value === 'Router' ||
    value === 'SubFlow' ||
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

/** The name of plugin `pluginId` from the plugin list, else the id itself. */
export function pluginDisplayName(
  pluginId: string,
  installed: readonly PluginListEntry[],
): string {
  return installed.find((e) => e.manifest.plugin_id === pluginId)?.manifest.name ?? pluginId;
}

/** True when the plugin list holds plugin `pluginId` and it is not on (turned off, needs approval,
 *  incompatible): its contributions stop showing at once, without waiting for a reload. A plugin the
 *  list does not hold falls back to its id, so it is not hidden. */
export function pluginIsListedOff(
  pluginId: string,
  installed: readonly PluginListEntry[],
): boolean {
  const entry = installed.find((e) => e.manifest.plugin_id === pluginId);
  return entry !== undefined && entry.state !== 'on';
}

export interface PluginAgentGroup {
  readonly pluginId: string;
  readonly title: string;
  readonly agents: readonly AgentProfile[];
}

/** One group per plugin the agents come from (`source_plugin_id`), in order of first appearance. */
export function groupPluginAgents(
  agents: readonly AgentProfile[],
  installed: readonly PluginListEntry[],
): readonly PluginAgentGroup[] {
  const byPlugin = new Map<string, AgentProfile[]>();
  for (const agent of agents) {
    const pluginId = agent.ui_meta?.source_plugin_id;
    if (pluginId === undefined || pluginId === null || pluginIsListedOff(pluginId, installed)) continue;
    const list = byPlugin.get(pluginId) ?? [];
    list.push(agent);
    byPlugin.set(pluginId, list);
  }
  return [...byPlugin].map(([pluginId, list]) => ({
    pluginId,
    title: pluginDisplayName(pluginId, installed),
    agents: list,
  }));
}

/** The name of the plugin a session template comes from (`source_plugin_id`), else null. */
export function sessionTemplatePluginName(
  doc: SessionTemplateDocument,
  installed: readonly PluginListEntry[],
): string | null {
  const pluginId = doc.source_plugin_id;
  return pluginId !== undefined && pluginId !== null ? pluginDisplayName(pluginId, installed) : null;
}
