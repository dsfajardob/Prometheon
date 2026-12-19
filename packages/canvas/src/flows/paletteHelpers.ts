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
    case 'Code':
      return 'code';
    case 'LoopController':
      return 'loop';
    case 'Router':
      return 'router';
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

/** The name of plugin `pluginId` from the plugin list, else the id itself. */
export function pluginDisplayName(
  pluginId: string,
  installed: readonly PluginListEntry[],
): string {
  return installed.find((e) => e.manifest.plugin_id === pluginId)?.manifest.name ?? pluginId;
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
    if (pluginId === undefined || pluginId === null) continue;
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

/** The flow template ids the plugins that are on contribute (a file's name is its id), with the plugin's name. */
export function contributedFlowTemplateNames(
  installed: readonly PluginListEntry[],
): ReadonlyMap<string, string> {
  const names = new Map<string, string>();
  for (const entry of installed) {
    if (entry.state !== 'on') continue;
    for (const file of entry.manifest.contributes?.flows ?? []) {
      const stem = file.split('/').pop()?.replace(/\.json$/u, '') ?? '';
      if (stem.length > 0) names.set(stem, entry.manifest.name);
    }
  }
  return names;
}

const PLUGIN_SOURCE_PREFIX = 'plugin:';

/** The name of the plugin a session template comes from (its source reads `plugin:<id>/<file>`), else null. */
export function sessionTemplatePluginName(
  doc: SessionTemplateDocument,
  installed: readonly PluginListEntry[],
): string | null {
  if (!doc.file_path.startsWith(PLUGIN_SOURCE_PREFIX)) return null;
  const pluginId = doc.file_path.slice(PLUGIN_SOURCE_PREFIX.length).split('/')[0] ?? '';
  return pluginId.length > 0 ? pluginDisplayName(pluginId, installed) : null;
}
