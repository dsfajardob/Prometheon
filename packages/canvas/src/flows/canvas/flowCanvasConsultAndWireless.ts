import {
  describeNodeAgent,
  getFlowNodeAgentId,
  isPortCompatible,
} from '@prometheon/contracts';
import type {
  AgentId,
  AgentProfile,
  FlowEdge,
  FlowNode,
  NodeId,
} from '@prometheon/contracts';
import type {
  FlowStepOutputSpec,
  LoopExecutionGroup,
  TurnContainerLayout,
} from '@prometheon/domain';
import type {
  NodeConsultCandidateOption,
  NodeConsultPartnerEntry,
  NodeWirelessDataCandidate,
  NodeWirelessDataEntry,
} from '../flowCanvasTypes';
import {
  num,
  resolveAgentDotColor,
  say,
  slugifyConsultPartner,
} from './flowCanvasConstants';

export interface ResolvedConsultPartner {
  readonly key: string;
  readonly agentId: AgentId | null;
  readonly agentName: string;
  readonly dotColor: string;
}

export function isWorkspaceInputNode(node: FlowNode): boolean {
  if (!('Input' in node.kind)) {
    return false;
  }
  const value = node.kind.Input.value;
  if (value !== 'Skip' && 'Workspace' in value) {
    return true;
  }
  return node.ui_meta?.input_media_kind === 'Workspace';
}

export function isExternalAutoDecisionGate(
  node: FlowNode,
  effectiveTurnId: string | null,
  isInsideLoop: boolean,
): boolean {
  return (
    ('Agent' in node.kind || 'Harness' in node.kind) &&
    node.ui_meta?.gate_role === 'AutoDecision' &&
    effectiveTurnId === null &&
    !isInsideLoop
  );
}

export function buildEffectiveTurnByNodeId(
  nodes: readonly FlowNode[],
  loopParentMap: ReadonlyMap<NodeId, LoopExecutionGroup>,
): ReadonlyMap<NodeId, string | null> {
  const nodeById = new Map<NodeId, FlowNode>();
  for (const node of nodes) {
    nodeById.set(node.id, node);
  }
  const result = new Map<NodeId, string | null>();
  for (const node of nodes) {
    if ('Start' in node.kind || 'End' in node.kind) {
      result.set(node.id, null);
      continue;
    }
    const directTurn = node.ui_meta?.turn_id?.trim() ?? '';
    if (directTurn.length > 0) {
      result.set(node.id, directTurn);
      continue;
    }
    const parentLoop = loopParentMap.get(node.id);
    if (parentLoop !== undefined) {
      const loopTurn =
        nodeById.get(parentLoop.loopNodeId)?.ui_meta?.turn_id?.trim() ?? '';
      result.set(node.id, loopTurn.length > 0 ? loopTurn : null);
      continue;
    }
    result.set(node.id, null);
  }
  return result;
}

export function resolveConsultPartnerProfile(
  rawRef: string,
  agentById: ReadonlyMap<AgentId, AgentProfile>,
  agentByNameLower: ReadonlyMap<string, AgentProfile>,
  fallbackIndex: number,
  explicitAgentId?: AgentId | null,
): ResolvedConsultPartner | null {
  const trimmed = rawRef.trim();
  if (trimmed.length === 0) {
    return null;
  }
  const explicitTrimmed = explicitAgentId?.trim() ?? '';
  const matched =
    (explicitTrimmed.length > 0 ? agentById.get(explicitTrimmed) : undefined) ??
    agentById.get(trimmed) ??
    agentByNameLower.get(trimmed.toLowerCase());

  if (matched !== undefined) {
    return {
      key: `id:${matched.id}`,
      agentId: matched.id,
      agentName: matched.name,
      dotColor: resolveAgentDotColor(matched.ui_meta?.icon_color, fallbackIndex),
    };
  }

  const fallbackId = explicitTrimmed.length > 0 ? explicitTrimmed : null;
  return {
    key:
      fallbackId !== null ? `id:${fallbackId}` : `name:${trimmed.toLowerCase()}`,
    agentId: fallbackId,
    agentName: trimmed,
    dotColor: resolveAgentDotColor(null, fallbackIndex),
  };
}

export interface NodeConsultDataResult {
  readonly partnersByNodeId: ReadonlyMap<
    NodeId,
    readonly NodeConsultPartnerEntry[]
  >;
  readonly candidatesByNodeId: ReadonlyMap<
    NodeId,
    readonly NodeConsultCandidateOption[]
  >;
  readonly consultNamesByTurnId: ReadonlyMap<string, readonly string[]>;
  readonly appearancesByAgentId: ReadonlyMap<AgentId, ReadonlySet<string>>;
}

export function applyConsultPartnerHighlight(
  partners: readonly NodeConsultPartnerEntry[] | undefined,
  highlightedAgentId: AgentId | null,
  highlightedConsultNameLower?: string | null,
): readonly NodeConsultPartnerEntry[] | undefined {
  if (partners === undefined || partners.length === 0) {
    return partners;
  }
  const hasAgentHighlight =
    highlightedAgentId !== null && highlightedAgentId.length > 0;
  const hasNameHighlight =
    highlightedConsultNameLower !== undefined &&
    highlightedConsultNameLower !== null &&
    highlightedConsultNameLower.length > 0;
  if (!hasAgentHighlight && !hasNameHighlight) {
    return partners;
  }
  let changed = false;
  const next = partners.map((entry) => {
    const highlighted =
      (hasAgentHighlight && entry.agentId === highlightedAgentId) ||
      (hasNameHighlight &&
        entry.agentName.trim().toLowerCase() === highlightedConsultNameLower);
    if (highlighted !== entry.highlighted) {
      changed = true;
      return { ...entry, highlighted };
    }
    return entry;
  });
  return changed ? next : partners;
}

export function buildNodeConsultData(params: {
  readonly nodes: readonly FlowNode[];
  readonly edges: readonly FlowEdge[];
  readonly turnContainers: readonly TurnContainerLayout[];
  readonly effectiveTurnByNodeId: ReadonlyMap<NodeId, string | null>;
  readonly availableAgents: readonly AgentProfile[];
  readonly highlightedAgentId?: AgentId | null | undefined;
  readonly highlightedConsultNameLower?: string | null | undefined;
}): NodeConsultDataResult {
  const {
    nodes,
    edges,
    turnContainers,
    effectiveTurnByNodeId,
    availableAgents,
    highlightedAgentId = null,
    highlightedConsultNameLower,
  } = params;

  const nodeById = new Map<NodeId, FlowNode>();
  for (const node of nodes) {
    nodeById.set(node.id, node);
  }

  const turnTitleById = new Map<string, string>();
  for (const layout of turnContainers) {
    turnTitleById.set(layout.turn.id, layout.turn.title);
  }

  const agentById = new Map<AgentId, AgentProfile>();
  const agentByNameLower = new Map<string, AgentProfile>();
  for (const agent of availableAgents) {
    agentById.set(agent.id, agent);
    agentByNameLower.set(agent.name.trim().toLowerCase(), agent);
  }

  const appearancesByAgentId = new Map<AgentId, Set<string>>();
  const recordAppearance = (agentId: AgentId | null, turnKey: string): void => {
    if (agentId === null || agentId.trim().length === 0) {
      return;
    }
    let set = appearancesByAgentId.get(agentId);
    if (set === undefined) {
      set = new Set<string>();
      appearancesByAgentId.set(agentId, set);
    }
    set.add(turnKey);
  };

  const workingAgentNodes: FlowNode[] = [];
  for (const node of nodes) {
    if ('Start' in node.kind || 'End' in node.kind) {
      continue;
    }
    const agentId = getFlowNodeAgentId(node) ?? '';
    const turnId = effectiveTurnByNodeId.get(node.id) ?? null;
    if (agentId.length > 0) {
      recordAppearance(
        agentId,
        turnId !== null ? turnId : `__unassigned__:${node.id}`,
      );
    }
    if (
      ('Agent' in node.kind || 'Harness' in node.kind) &&
      (node.ui_meta?.gate_role ?? null) === null
    ) {
      workingAgentNodes.push(node);
    }
  }

  const findMatchingNodeIdsForPartner = (
    selfNodeId: NodeId,
    partner: ResolvedConsultPartner,
  ): readonly NodeId[] => {
    const partnerNameLower = partner.agentName.trim().toLowerCase();
    const matchedIds: NodeId[] = [];
    for (const candidate of workingAgentNodes) {
      if (candidate.id === selfNodeId) {
        continue;
      }
      const candAgentId = getFlowNodeAgentId(candidate) ?? '';
      if (
        partner.agentId !== null &&
        partner.agentId.length > 0 &&
        candAgentId === partner.agentId
      ) {
        matchedIds.push(candidate.id);
        continue;
      }
      const candInfo = describeNodeAgent(candidate, availableAgents);
      const candName = (
        candInfo.state === 'resolved' ? candInfo.agentName : candInfo.title
      ).toLowerCase();
      if (candName.length > 0 && candName === partnerNameLower) {
        matchedIds.push(candidate.id);
      }
    }
    return matchedIds;
  };

  const partnersByNodeId = new Map<
    NodeId,
    readonly NodeConsultPartnerEntry[]
  >();
  const turnNamesAccumulator = new Map<string, string[]>();
  const turnNamesSeen = new Map<string, Set<string>>();

  const recordTurnConsultName = (
    turnId: string | null,
    partner: ResolvedConsultPartner,
  ): void => {
    if (turnId === null) {
      return;
    }
    let seen = turnNamesSeen.get(turnId);
    let list = turnNamesAccumulator.get(turnId);
    if (seen === undefined || list === undefined) {
      seen = new Set<string>();
      list = [];
      turnNamesSeen.set(turnId, seen);
      turnNamesAccumulator.set(turnId, list);
    }
    if (!seen.has(partner.key)) {
      seen.add(partner.key);
      list.push(partner.agentName);
    }
    recordAppearance(partner.agentId, turnId);
  };

  for (const node of nodes) {
    if (
      'Start' in node.kind ||
      'End' in node.kind ||
      'LoopController' in node.kind
    ) {
      continue;
    }
    const turnId = effectiveTurnByNodeId.get(node.id) ?? null;
    const partnerOrder: ResolvedConsultPartner[] = [];
    const partnerByKey = new Map<string, ResolvedConsultPartner>();
    const targetNodeSetByKey = new Map<string, Set<NodeId>>();
    let fallbackIndex = 0;

    const registerNodePartner = (
      partner: ResolvedConsultPartner | null,
      explicitTargetId?: NodeId,
    ): void => {
      if (partner === null) {
        return;
      }
      if (!partnerByKey.has(partner.key)) {
        partnerByKey.set(partner.key, partner);
        partnerOrder.push(partner);
        fallbackIndex += 1;
      }
      let targets = targetNodeSetByKey.get(partner.key);
      if (targets === undefined) {
        targets = new Set<NodeId>(
          findMatchingNodeIdsForPartner(node.id, partner),
        );
        targetNodeSetByKey.set(partner.key, targets);
      }
      if (explicitTargetId !== undefined && explicitTargetId !== node.id) {
        targets.add(explicitTargetId);
      }
      recordTurnConsultName(turnId, partner);
    };

    const consultNames = node.ui_meta?.consult_agent_names ?? [];
    for (const rawName of consultNames) {
      const partner = resolveConsultPartnerProfile(
        rawName,
        agentById,
        agentByNameLower,
        fallbackIndex,
      );
      registerNodePartner(partner);
    }

    for (const edge of edges) {
      if (edge.kind !== 'Forward' || edge.interaction !== 'Conversation') {
        continue;
      }
      let peerNode: FlowNode | undefined;
      if (edge.source_node === node.id) {
        peerNode = nodeById.get(edge.target_node);
      } else if (edge.target_node === node.id) {
        peerNode = nodeById.get(edge.source_node);
      }
      if (
        peerNode === undefined ||
        'Start' in peerNode.kind ||
        'End' in peerNode.kind ||
        'LoopController' in peerNode.kind
      ) {
        continue;
      }
      const peerInfo = describeNodeAgent(peerNode, availableAgents);
      const partner = resolveConsultPartnerProfile(
        peerInfo.state === 'resolved' ? peerInfo.agentName : peerInfo.title,
        agentById,
        agentByNameLower,
        fallbackIndex,
        peerInfo.agentId,
      );
      registerNodePartner(partner, peerNode.id);
    }

    if (partnerOrder.length === 0) {
      continue;
    }

    const usedSlugs = new Set<string>();
    const entries: NodeConsultPartnerEntry[] = [];
    for (const partner of partnerOrder) {
      const baseSlug = slugifyConsultPartner(partner.agentName);
      let slug = baseSlug;
      let suffix = 2;
      while (usedSlugs.has(slug)) {
        slug = `${baseSlug}-${String(suffix)}`;
        suffix += 1;
      }
      usedSlugs.add(slug);

      const targetNodeIds = [...(targetNodeSetByKey.get(partner.key) ?? [])];
      const highlightedByAgentId =
        highlightedAgentId !== null &&
        highlightedAgentId.length > 0 &&
        partner.agentId === highlightedAgentId;
      const highlightedByName =
        highlightedConsultNameLower !== undefined &&
        highlightedConsultNameLower !== null &&
        highlightedConsultNameLower.length > 0 &&
        partner.agentName.trim().toLowerCase() === highlightedConsultNameLower;

      entries.push({
        key: partner.key,
        slug,
        agentId: partner.agentId,
        agentName: partner.agentName,
        dotColor: partner.dotColor,
        targetNodeIds,
        turnAppearanceCount: 1,
        highlighted: highlightedByAgentId || highlightedByName,
      });
    }

    partnersByNodeId.set(node.id, entries);
  }

  // Build candidate checklist options for each working Agent node
  interface BaseCandidate {
    readonly key: string;
    readonly agentId: AgentId | null;
    readonly agentName: string;
    readonly roleLabel: string;
    readonly turnIds: ReadonlySet<string>;
    readonly dotColor: string;
    readonly inFlow: boolean;
  }

  const baseCandidatesByKey = new Map<string, BaseCandidate>();
  let candidateColorIdx = 0;

  for (const flowAgentNode of workingAgentNodes) {
    const flowAgentInfo = describeNodeAgent(flowAgentNode, availableAgents);
    const resolved = resolveConsultPartnerProfile(
      flowAgentInfo.state === 'resolved'
        ? flowAgentInfo.agentName
        : flowAgentInfo.title,
      agentById,
      agentByNameLower,
      candidateColorIdx,
      flowAgentInfo.agentId,
    );
    if (resolved === null) {
      continue;
    }
    const turnId = effectiveTurnByNodeId.get(flowAgentNode.id) ?? null;
    const roleLabel =
      flowAgentInfo.role ??
      (resolved.agentId !== null
        ? agentById.get(resolved.agentId)?.role
        : undefined) ??
      'Agent';

    const existing = baseCandidatesByKey.get(resolved.key);
    if (existing !== undefined) {
      const nextTurns = new Set<string>(existing.turnIds);
      if (turnId !== null) {
        nextTurns.add(turnId);
      }
      baseCandidatesByKey.set(resolved.key, {
        ...existing,
        turnIds: nextTurns,
      });
    } else {
      const turnSet = new Set<string>();
      if (turnId !== null) {
        turnSet.add(turnId);
      }
      baseCandidatesByKey.set(resolved.key, {
        key: resolved.key,
        agentId: resolved.agentId,
        agentName: resolved.agentName,
        roleLabel,
        turnIds: turnSet,
        dotColor: resolved.dotColor,
        inFlow: true,
      });
      candidateColorIdx += 1;
    }
  }

  for (const rosterAgent of availableAgents) {
    const key = `id:${rosterAgent.id}`;
    if (baseCandidatesByKey.has(key)) {
      continue;
    }
    baseCandidatesByKey.set(key, {
      key,
      agentId: rosterAgent.id,
      agentName: rosterAgent.name,
      roleLabel: rosterAgent.role,
      turnIds: new Set<string>(),
      dotColor: resolveAgentDotColor(
        rosterAgent.ui_meta?.icon_color,
        candidateColorIdx,
      ),
      inFlow: false,
    });
    candidateColorIdx += 1;
  }

  const allBaseCandidates = [...baseCandidatesByKey.values()];
  const candidatesByNodeId = new Map<
    NodeId,
    readonly NodeConsultCandidateOption[]
  >();

  for (const selfNode of workingAgentNodes) {
    const selfInfo = describeNodeAgent(selfNode, availableAgents);
    const selfAgentId = selfInfo.agentId ?? '';
    const selfNameLower = (
      selfInfo.state === 'resolved' ? selfInfo.agentName : selfInfo.title
    ).toLowerCase();
    const currentPartners = partnersByNodeId.get(selfNode.id) ?? [];

    const options: NodeConsultCandidateOption[] = [];
    const usedOptionKeys = new Set<string>();
    const usedSlugs = new Set<string>();

    const pushOption = (entry: {
      readonly key: string;
      readonly agentId: AgentId | null;
      readonly agentName: string;
      readonly roleLabel: string;
      readonly turnBadge: string | null;
      readonly dotColor: string;
      readonly inFlow: boolean;
    }): void => {
      if (usedOptionKeys.has(entry.key)) {
        return;
      }
      usedOptionKeys.add(entry.key);
      const baseSlug = slugifyConsultPartner(entry.agentName);
      let slug = baseSlug;
      let suffix = 2;
      while (usedSlugs.has(slug)) {
        slug = `${baseSlug}-${String(suffix)}`;
        suffix += 1;
      }
      usedSlugs.add(slug);
      options.push({
        ...entry,
        slug,
      });
    };

    for (const candidate of allBaseCandidates) {
      const isSelfById =
        selfAgentId.length > 0 && candidate.agentId === selfAgentId;
      const isSelfByName =
        selfAgentId.length === 0 &&
        candidate.agentName.trim().toLowerCase() === selfNameLower;
      if (isSelfById || isSelfByName) {
        continue;
      }
      let turnBadge: string | null = null;
      if (candidate.turnIds.size === 1) {
        const onlyTurnId = [...candidate.turnIds][0];
        turnBadge =
          onlyTurnId !== undefined
            ? (turnTitleById.get(onlyTurnId) ?? onlyTurnId)
            : null;
      } else if (candidate.turnIds.size > 1) {
        turnBadge = say('flowCanvas.turns', { n: num(candidate.turnIds.size) });
      }
      pushOption({
        key: candidate.key,
        agentId: candidate.agentId,
        agentName: candidate.agentName,
        roleLabel: candidate.roleLabel,
        turnBadge,
        dotColor: candidate.dotColor,
        inFlow: candidate.inFlow,
      });
    }

    for (const partner of currentPartners) {
      pushOption({
        key: partner.key,
        agentId: partner.agentId,
        agentName: partner.agentName,
        roleLabel: say('flowCanvas.custom'),
        turnBadge: null,
        dotColor: partner.dotColor,
        inFlow: false,
      });
    }

    candidatesByNodeId.set(selfNode.id, options);
  }

  const finalizedPartnersByNodeId = new Map<
    NodeId,
    readonly NodeConsultPartnerEntry[]
  >();
  for (const [nodeId, entries] of partnersByNodeId) {
    finalizedPartnersByNodeId.set(
      nodeId,
      entries.map((entry) => ({
        ...entry,
        turnAppearanceCount:
          entry.agentId !== null
            ? (appearancesByAgentId.get(entry.agentId)?.size ?? 1)
            : 1,
      })),
    );
  }

  const consultNamesByTurnId = new Map<string, readonly string[]>();
  for (const [turnId, names] of turnNamesAccumulator) {
    consultNamesByTurnId.set(turnId, names);
  }

  return {
    partnersByNodeId: finalizedPartnersByNodeId,
    candidatesByNodeId,
    consultNamesByTurnId,
    appearancesByAgentId,
  };
}

export function resolveNodeDataPayloadKind(
  node: FlowNode,
  nodeById: ReadonlyMap<NodeId, FlowNode>,
  loopGroupByControllerId: ReadonlyMap<NodeId, LoopExecutionGroup>,
  availableAgents: readonly AgentProfile[],
): string {
  if ('Input' in node.kind) {
    if (isWorkspaceInputNode(node)) {
      return 'Workspace';
    }
    return node.ui_meta?.input_media_kind ?? 'Data';
  }
  if ('Agent' in node.kind || 'Harness' in node.kind) {
    const outKind = describeNodeAgent(node, availableAgents).outputKind;
    return outKind === 'Any' ? 'Output' : outKind;
  }
  if ('LoopController' in node.kind) {
    const group = loopGroupByControllerId.get(node.id);
    if (group !== undefined) {
      for (const memberId of group.memberNodeIds) {
        const member = nodeById.get(memberId);
        if (
          member !== undefined &&
          ('Agent' in member.kind || 'Harness' in member.kind) &&
          (member.ui_meta?.gate_role ?? null) === null
        ) {
          const memberOut = describeNodeAgent(
            member,
            availableAgents,
          ).outputKind;
          if (memberOut !== 'Any' && memberOut !== 'Verdict') {
            return memberOut;
          }
        }
      }
    }
    return 'Output';
  }
  return 'Data';
}

export function formatMacroSpinePayloadLabel(
  payloadKinds: readonly string[],
): string | undefined {
  if (payloadKinds.length === 0) {
    return undefined;
  }
  const counts = new Map<string, number>();
  const order: string[] = [];
  for (const raw of payloadKinds) {
    const trimmed = raw.trim();
    if (trimmed.length === 0) {
      continue;
    }
    const existing = counts.get(trimmed);
    if (existing === undefined) {
      counts.set(trimmed, 1);
      order.push(trimmed);
    } else {
      counts.set(trimmed, existing + 1);
    }
  }
  const primary = order[0];
  if (primary === undefined) {
    return undefined;
  }
  if (order.length === 1) {
    const count = counts.get(primary) ?? 1;
    return count > 1 ? `${primary} ×${String(count)}` : primary;
  }
  return `${primary} +${String(order.length - 1)}`;
}

export function isDataEdgeWirelessInReadableMode(params: {
  readonly edge: FlowEdge;
  readonly hasTurns: boolean;
  readonly nodeById: ReadonlyMap<NodeId, FlowNode>;
  readonly effectiveTurnByNodeId: ReadonlyMap<NodeId, string | null>;
  readonly internalLoopEdgeIds: ReadonlySet<string>;
  readonly workspaceFanOutTargets: ReadonlyMap<NodeId, ReadonlySet<NodeId>>;
  readonly externalAutoGateIds: ReadonlySet<NodeId>;
}): boolean {
  const {
    edge,
    hasTurns,
    nodeById,
    effectiveTurnByNodeId,
    internalLoopEdgeIds,
    workspaceFanOutTargets,
    externalAutoGateIds,
  } = params;

  if (
    edge.kind !== 'Forward' ||
    edge.interaction === 'Conversation' ||
    edge.interaction === 'NextRound'
  ) {
    return false;
  }
  if (internalLoopEdgeIds.has(edge.id)) {
    return false;
  }

  const sourceNode = nodeById.get(edge.source_node);
  if (sourceNode === undefined || 'Start' in sourceNode.kind) {
    return false;
  }

  const srcTurn = effectiveTurnByNodeId.get(edge.source_node) ?? null;
  const tgtTurn = effectiveTurnByNodeId.get(edge.target_node) ?? null;

  if ('Input' in sourceNode.kind) {
    if (
      hasTurns &&
      (srcTurn !== null || tgtTurn !== null) &&
      srcTurn !== tgtTurn
    ) {
      return true;
    }
    if (
      isWorkspaceInputNode(sourceNode) &&
      (workspaceFanOutTargets.get(sourceNode.id)?.size ?? 0) >= 2
    ) {
      return true;
    }
    return false;
  }

  if (srcTurn !== null && tgtTurn !== null && srcTurn !== tgtTurn) {
    return true;
  }
  if (
    (srcTurn !== null && externalAutoGateIds.has(edge.target_node)) ||
    (tgtTurn !== null && externalAutoGateIds.has(edge.source_node))
  ) {
    return true;
  }
  return false;
}

export function canNodesConnectWithDataPort(
  sourceNode: FlowNode,
  targetNode: FlowNode,
): boolean {
  if (
    sourceNode.id === targetNode.id ||
    'End' in sourceNode.kind ||
    'End' in targetNode.kind ||
    'Start' in sourceNode.kind ||
    'Start' in targetNode.kind
  ) {
    return false;
  }
  for (const outPort of sourceNode.outputs) {
    for (const inPort of targetNode.inputs) {
      if (
        !inPort.is_loop_feedback &&
        isPortCompatible(outPort.data_type, inPort.data_type)
      ) {
        return true;
      }
    }
  }
  return false;
}

export interface NodeWirelessIndex {
  readonly nodes: readonly FlowNode[];
  readonly nodeById: ReadonlyMap<NodeId, FlowNode>;
  readonly effectiveTurnByNodeId: ReadonlyMap<NodeId, string | null>;
  readonly loopGroupByControllerId: ReadonlyMap<NodeId, LoopExecutionGroup>;
  readonly availableAgents: readonly AgentProfile[];
  readonly connectedDataPairs: ReadonlySet<string>;
  readonly turnTitleById: ReadonlyMap<string, string>;
  readonly turnOrderById: ReadonlyMap<string, number>;
  readonly agentColorById: ReadonlyMap<AgentId, string>;
}

export interface NodeWirelessDataResult {
  readonly wirelessInputsByNodeId: ReadonlyMap<
    NodeId,
    readonly NodeWirelessDataEntry[]
  >;
  readonly dataInputCandidatesByNodeId: ReadonlyMap<
    NodeId,
    readonly NodeWirelessDataCandidate[]
  >;
  readonly dataFeedsByInputId: ReadonlyMap<
    NodeId,
    readonly NodeWirelessDataEntry[]
  >;
  readonly dataFeedCandidatesByInputId: ReadonlyMap<
    NodeId,
    readonly NodeWirelessDataCandidate[]
  >;
  readonly index: NodeWirelessIndex;
}

function resolveWirelessNodeDotColor(
  node: FlowNode,
  agentColorById: ReadonlyMap<AgentId, string>,
  fallbackIdx: number,
): string {
  if ('Input' in node.kind) {
    return isWorkspaceInputNode(node)
      ? 'var(--status-warning)'
      : 'var(--status-running)';
  }
  const agentId = getFlowNodeAgentId(node) ?? '';
  if (agentId.length > 0) {
    const matched = agentColorById.get(agentId);
    if (matched !== undefined) {
      return matched;
    }
  }
  return resolveAgentDotColor(null, fallbackIdx);
}

function resolveWirelessNodeTurnBadge(
  nodeId: NodeId,
  effectiveTurnByNodeId: ReadonlyMap<NodeId, string | null>,
  turnTitleById: ReadonlyMap<string, string>,
): string | null {
  const turnId = effectiveTurnByNodeId.get(nodeId) ?? null;
  if (turnId === null) {
    return null;
  }
  return turnTitleById.get(turnId) ?? turnId;
}

/**
 * Lazily computes 1-click downstream consumer candidates for a single Input node (`O(N)`),
 * avoiding quadratic `O(I * N)` work across every topology pass when popovers are closed.
 */
export function computeDataFeedCandidatesForInput(
  index: NodeWirelessIndex,
  inputNodeId: NodeId,
): readonly NodeWirelessDataCandidate[] {
  const inputNode = index.nodeById.get(inputNodeId);
  if (inputNode === undefined || !('Input' in inputNode.kind)) {
    return [];
  }
  const {
    nodes,
    nodeById,
    effectiveTurnByNodeId,
    loopGroupByControllerId,
    availableAgents,
    connectedDataPairs,
    turnTitleById,
    agentColorById,
  } = index;
  const candidates: NodeWirelessDataCandidate[] = [];
  for (let idx = 0; idx < nodes.length; idx += 1) {
    const targetNode = nodes[idx];
    if (
      targetNode === undefined ||
      'Input' in targetNode.kind ||
      'Start' in targetNode.kind ||
      'End' in targetNode.kind ||
      !canNodesConnectWithDataPort(inputNode, targetNode)
    ) {
      continue;
    }
    candidates.push({
      nodeId: targetNode.id,
      label: describeNodeAgent(targetNode, availableAgents).title,
      dataKindLabel: resolveNodeDataPayloadKind(
        targetNode,
        nodeById,
        loopGroupByControllerId,
        availableAgents,
      ),
      turnBadge: resolveWirelessNodeTurnBadge(
        targetNode.id,
        effectiveTurnByNodeId,
        turnTitleById,
      ),
      dotColor: resolveWirelessNodeDotColor(targetNode, agentColorById, idx),
      group: 'consumers',
      connected: connectedDataPairs.has(`${inputNode.id}->${targetNode.id}`),
    });
  }
  return candidates;
}

/**
 * Lazily computes 1-click upstream input/output candidates for a single working Agent node (`O(N)`),
 * avoiding quadratic `O(A * N)` work across every topology pass when popovers are closed.
 */
export function computeDataInputCandidatesForAgent(
  index: NodeWirelessIndex,
  agentNodeId: NodeId,
): readonly NodeWirelessDataCandidate[] {
  const agentNode = index.nodeById.get(agentNodeId);
  if (
    agentNode === undefined ||
    (!('Agent' in agentNode.kind) && !('Harness' in agentNode.kind) && !('Code' in agentNode.kind)) ||
    (agentNode.ui_meta?.gate_role ?? null) !== null
  ) {
    return [];
  }
  const {
    nodes,
    nodeById,
    effectiveTurnByNodeId,
    loopGroupByControllerId,
    availableAgents,
    connectedDataPairs,
    turnTitleById,
    turnOrderById,
    agentColorById,
  } = index;
  const selfTurnId = effectiveTurnByNodeId.get(agentNode.id) ?? null;
  const selfTurnOrder =
    selfTurnId !== null ? (turnOrderById.get(selfTurnId) ?? null) : null;

  const candidates: NodeWirelessDataCandidate[] = [];
  for (let idx = 0; idx < nodes.length; idx += 1) {
    const sourceNode = nodes[idx];
    if (
      sourceNode === undefined ||
      sourceNode.id === agentNode.id ||
      'Start' in sourceNode.kind ||
      'End' in sourceNode.kind ||
      'LoopController' in sourceNode.kind ||
      !canNodesConnectWithDataPort(sourceNode, agentNode)
    ) {
      continue;
    }
    const isConnected = connectedDataPairs.has(
      `${sourceNode.id}->${agentNode.id}`,
    );
    const isInputSource = 'Input' in sourceNode.kind;

    if (!isInputSource && !isConnected && selfTurnOrder !== null) {
      const srcTurnId = effectiveTurnByNodeId.get(sourceNode.id) ?? null;
      const srcTurnOrder =
        srcTurnId !== null ? (turnOrderById.get(srcTurnId) ?? null) : null;
      if (srcTurnOrder !== null && srcTurnOrder > selfTurnOrder) {
        continue;
      }
    }

    candidates.push({
      nodeId: sourceNode.id,
      label: describeNodeAgent(sourceNode, availableAgents).title,
      dataKindLabel: resolveNodeDataPayloadKind(
        sourceNode,
        nodeById,
        loopGroupByControllerId,
        availableAgents,
      ),
      turnBadge: resolveWirelessNodeTurnBadge(
        sourceNode.id,
        effectiveTurnByNodeId,
        turnTitleById,
      ),
      dotColor: resolveWirelessNodeDotColor(sourceNode, agentColorById, idx),
      group: isInputSource ? 'inputs' : 'outputs',
      connected: isConnected,
    });
  }
  return candidates;
}

export function buildNodeWirelessData(params: {
  readonly nodes: readonly FlowNode[];
  readonly edges: readonly FlowEdge[];
  readonly turnContainers: readonly TurnContainerLayout[];
  readonly stepOutputByTurnId: ReadonlyMap<string, FlowStepOutputSpec>;
  readonly effectiveTurnByNodeId: ReadonlyMap<NodeId, string | null>;
  readonly loopGroupByControllerId: ReadonlyMap<NodeId, LoopExecutionGroup>;
  readonly internalLoopEdgeIds: ReadonlySet<string>;
  readonly workspaceFanOutTargets: ReadonlyMap<NodeId, ReadonlySet<NodeId>>;
  readonly externalAutoGateIds: ReadonlySet<NodeId>;
  readonly availableAgents: readonly AgentProfile[];
  readonly openFeedPopoverNodeId?: NodeId | null | undefined;
  readonly openInputPopoverNodeId?: NodeId | null | undefined;
}): NodeWirelessDataResult {
  const {
    nodes,
    edges,
    turnContainers,
    stepOutputByTurnId,
    effectiveTurnByNodeId,
    loopGroupByControllerId,
    internalLoopEdgeIds,
    workspaceFanOutTargets,
    externalAutoGateIds,
    availableAgents,
    openFeedPopoverNodeId = null,
    openInputPopoverNodeId = null,
  } = params;

  const hasTurns = turnContainers.length > 0;
  const nodeById = new Map<NodeId, FlowNode>();
  for (const node of nodes) {
    nodeById.set(node.id, node);
  }

  const turnTitleById = new Map<string, string>();
  const turnOrderById = new Map<string, number>();
  turnContainers.forEach((layout, idx) => {
    turnTitleById.set(layout.turn.id, layout.turn.title);
    turnOrderById.set(layout.turn.id, idx);
  });

  const agentColorById = new Map<AgentId, string>();
  availableAgents.forEach((agent, idx) => {
    agentColorById.set(
      agent.id,
      resolveAgentDotColor(agent.ui_meta?.icon_color, idx),
    );
  });

  const resolveNodeDotColor = (node: FlowNode, fallbackIdx: number): string =>
    resolveWirelessNodeDotColor(node, agentColorById, fallbackIdx);

  const resolveNodeTurnBadge = (nodeId: NodeId): string | null =>
    resolveWirelessNodeTurnBadge(nodeId, effectiveTurnByNodeId, turnTitleById);

  const loopEntryMembersByLoopId = new Map<NodeId, NodeId[]>();
  for (const edge of edges) {
    if (
      edge.kind === 'Forward' &&
      edge.source_port === 'continue' &&
      loopGroupByControllerId.has(edge.source_node)
    ) {
      const list = loopEntryMembersByLoopId.get(edge.source_node);
      if (list === undefined) {
        loopEntryMembersByLoopId.set(edge.source_node, [edge.target_node]);
      } else if (!list.includes(edge.target_node)) {
        list.push(edge.target_node);
      }
    }
  }

  const wirelessInputsAcc = new Map<NodeId, NodeWirelessDataEntry[]>();
  const wirelessInputsSeen = new Map<NodeId, Set<string>>();
  const feedsAcc = new Map<NodeId, NodeWirelessDataEntry[]>();
  const feedsSeen = new Map<NodeId, Set<NodeId>>();
  const connectedDataPairs = new Set<string>();

  const recordWirelessInput = (
    recipientId: NodeId,
    dedupeKey: string,
    entry: NodeWirelessDataEntry,
  ): void => {
    let seenSources = wirelessInputsSeen.get(recipientId);
    let inList = wirelessInputsAcc.get(recipientId);
    if (seenSources === undefined || inList === undefined) {
      seenSources = new Set<string>();
      inList = [];
      wirelessInputsSeen.set(recipientId, seenSources);
      wirelessInputsAcc.set(recipientId, inList);
    }
    if (!seenSources.has(dedupeKey)) {
      seenSources.add(dedupeKey);
      inList.push(entry);
    }
  };

  edges.forEach((edge, idx) => {
    if (
      edge.kind !== 'Forward' ||
      edge.interaction === 'Conversation' ||
      edge.interaction === 'NextRound'
    ) {
      return;
    }
    const sourceNode = nodeById.get(edge.source_node);
    const targetNode = nodeById.get(edge.target_node);
    if (
      sourceNode === undefined ||
      targetNode === undefined ||
      'Start' in sourceNode.kind ||
      'End' in targetNode.kind
    ) {
      return;
    }

    connectedDataPairs.add(`${sourceNode.id}->${targetNode.id}`);
    const wireless = isDataEdgeWirelessInReadableMode({
      edge,
      hasTurns,
      nodeById,
      effectiveTurnByNodeId,
      internalLoopEdgeIds,
      workspaceFanOutTargets,
      externalAutoGateIds,
    });

    if ('Input' in sourceNode.kind) {
      let seenTargets = feedsSeen.get(sourceNode.id);
      let feedList = feedsAcc.get(sourceNode.id);
      if (seenTargets === undefined || feedList === undefined) {
        seenTargets = new Set<NodeId>();
        feedList = [];
        feedsSeen.set(sourceNode.id, seenTargets);
        feedsAcc.set(sourceNode.id, feedList);
      }
      if (!seenTargets.has(targetNode.id)) {
        seenTargets.add(targetNode.id);
        feedList.push({
          nodeId: targetNode.id,
          label: describeNodeAgent(targetNode, availableAgents).title,
          dataKindLabel: resolveNodeDataPayloadKind(
            targetNode,
            nodeById,
            loopGroupByControllerId,
            availableAgents,
          ),
          turnBadge: resolveNodeTurnBadge(targetNode.id),
          dotColor: resolveNodeDotColor(targetNode, idx),
          isWorkspace: false,
          wireless,
        });
      }
    }

    if (wireless) {
      const srcTurnId = effectiveTurnByNodeId.get(sourceNode.id) ?? null;
      const tgtTurnId = effectiveTurnByNodeId.get(targetNode.id) ?? null;
      const isCrossStepProducer =
        !('Input' in sourceNode.kind) &&
        srcTurnId !== null &&
        srcTurnId !== tgtTurnId;
      const upstreamStepOutput =
        isCrossStepProducer && srcTurnId !== null
          ? stepOutputByTurnId.get(srcTurnId)
          : undefined;

      const dedupeKey =
        upstreamStepOutput !== undefined && srcTurnId !== null
          ? `step:${srcTurnId}`
          : `node:${sourceNode.id}`;
      const entry: NodeWirelessDataEntry =
        upstreamStepOutput !== undefined
          ? {
              nodeId: sourceNode.id,
              label: upstreamStepOutput.name,
              dataKindLabel: upstreamStepOutput.kind,
              turnBadge: resolveNodeTurnBadge(sourceNode.id),
              dotColor: resolveNodeDotColor(sourceNode, idx),
              isWorkspace: false,
              wireless: true,
              isStepOutput: true,
            }
          : {
              nodeId: sourceNode.id,
              label: describeNodeAgent(sourceNode, availableAgents).title,
              dataKindLabel: resolveNodeDataPayloadKind(
                sourceNode,
                nodeById,
                loopGroupByControllerId,
                availableAgents,
              ),
              turnBadge: resolveNodeTurnBadge(sourceNode.id),
              dotColor: resolveNodeDotColor(sourceNode, idx),
              isWorkspace: isWorkspaceInputNode(sourceNode),
              wireless: true,
            };

      recordWirelessInput(targetNode.id, dedupeKey, entry);

      // When wireless data enters a LoopController, surface it on the loop's entry member agents
      if ('LoopController' in targetNode.kind) {
        const entryMembers = loopEntryMembersByLoopId.get(targetNode.id) ?? [];
        for (const memberId of entryMembers) {
          recordWirelessInput(memberId, dedupeKey, entry);
        }
      }
    }
  });

  // Sort wireless inputs so Workspace appears first, followed by upstream producers
  const wirelessInputsByNodeId = new Map<
    NodeId,
    readonly NodeWirelessDataEntry[]
  >();
  for (const [targetId, list] of wirelessInputsAcc) {
    const sorted = [...list].sort(
      (a, b) => Number(b.isWorkspace) - Number(a.isWorkspace),
    );
    wirelessInputsByNodeId.set(targetId, sorted);
  }

  const dataFeedsByInputId = new Map<NodeId, readonly NodeWirelessDataEntry[]>();
  for (const [inputId, list] of feedsAcc) {
    dataFeedsByInputId.set(inputId, list);
  }

  const index: NodeWirelessIndex = {
    nodes,
    nodeById,
    effectiveTurnByNodeId,
    loopGroupByControllerId,
    availableAgents,
    connectedDataPairs,
    turnTitleById,
    turnOrderById,
    agentColorById,
  };

  // Defer O(N^2) candidate lists: compute ONLY for an actively open popover node (O(0) when closed).
  const dataFeedCandidatesByInputId = new Map<
    NodeId,
    readonly NodeWirelessDataCandidate[]
  >();
  if (openFeedPopoverNodeId !== null) {
    const candidates = computeDataFeedCandidatesForInput(
      index,
      openFeedPopoverNodeId,
    );
    if (candidates.length > 0 || nodeById.has(openFeedPopoverNodeId)) {
      dataFeedCandidatesByInputId.set(openFeedPopoverNodeId, candidates);
    }
  }

  const dataInputCandidatesByNodeId = new Map<
    NodeId,
    readonly NodeWirelessDataCandidate[]
  >();
  if (openInputPopoverNodeId !== null) {
    const candidates = computeDataInputCandidatesForAgent(
      index,
      openInputPopoverNodeId,
    );
    if (candidates.length > 0 || nodeById.has(openInputPopoverNodeId)) {
      dataInputCandidatesByNodeId.set(openInputPopoverNodeId, candidates);
    }
  }

  return {
    wirelessInputsByNodeId,
    dataInputCandidatesByNodeId,
    dataFeedsByInputId,
    dataFeedCandidatesByInputId,
    index,
  };
}
