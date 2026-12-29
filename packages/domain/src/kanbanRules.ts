import { getFlowNodeAgentId } from '@prometheon/contracts';
import type {
  AgentProfile,
  CardId,
  CardSize,
  FlowConfigFile,
  FlowGraph,
  NodeId,
  Session,
  SessionCard,
  SessionStatus,
  SessionTurn,
  StructuredCardDraft,
  SyncTurnCardsRequest,
  TurnId,
  TurnOutputRecord,
} from '@prometheon/contracts';
import { isRecord } from './wireHelpers';

export type ParseStructuredCardsResult =
  | { readonly ok: true; readonly cards: readonly StructuredCardDraft[] }
  | { readonly ok: false; readonly error: string };

export type SynchronizeSessionTurnCardsResult =
  | { readonly ok: true; readonly session: Session }
  | { readonly ok: false; readonly error: string };

export function recomputeSessionStatus(
  turns: readonly SessionTurn[],
  cards: readonly SessionCard[],
  currentStatus?: SessionStatus,
): SessionStatus {
  if (turns.some((turn) => turn.status === 'Failed')) {
    return 'Failed';
  }
  if (
    turns.some((turn) => turn.status === 'WaitingForYou') ||
    cards.some(
      (card) => card.column === 'HumanReview' || card.column === 'Blocked',
    )
  ) {
    return 'NeedsYou';
  }
  if (turns.some((turn) => turn.status === 'Running')) {
    return 'Running';
  }
  const allTurnsFinished =
    turns.length > 0 &&
    turns.every((turn) => turn.status === 'Done' || turn.status === 'Skipped');
  const allCardsDone =
    cards.length === 0 || cards.every((card) => card.column === 'Done');
  if (allTurnsFinished && allCardsDone) {
    return 'Completed';
  }
  if (currentStatus === 'Paused') {
    return 'Paused';
  }
  if (turns.some((turn) => turn.status === 'Pending')) {
    return 'Running';
  }
  return currentStatus ?? 'Paused';
}

export interface PartialGroupSelectionWarning {
  readonly groupId: string;
  readonly selectedCardIds: readonly CardId[];
  readonly selectedCardCodes: readonly string[];
  readonly missingCardIds: readonly CardId[];
  readonly missingCardCodes: readonly string[];
  readonly message: string;
}

export function findPartialGroupSelections(
  allCards: readonly SessionCard[],
  selectedCardIds: ReadonlySet<CardId> | readonly CardId[],
): readonly PartialGroupSelectionWarning[] {
  const selectedSet = selectedCardIds instanceof Set ? selectedCardIds : new Set<CardId>(selectedCardIds);
  const groups = new Map<string, SessionCard[]>();
  for (const card of allCards) {
    const gid = card.group_id?.trim() ?? '';
    if (gid.length === 0) continue;
    const list = groups.get(gid);
    if (list !== undefined) list.push(card);
    else groups.set(gid, [card]);
  }
  const warnings: PartialGroupSelectionWarning[] = [];
  for (const groupId of Array.from(groups.keys()).sort()) {
    const cards = [...(groups.get(groupId) ?? [])].sort((a, b) => a.code.localeCompare(b.code) || a.id.localeCompare(b.id));
    const selIds: CardId[] = [], selCodes: string[] = [], missIds: CardId[] = [], missCodes: string[] = [];
    for (const c of cards) {
      if (selectedSet.has(c.id)) { selIds.push(c.id); selCodes.push(c.code); }
      else if (c.column !== 'Done') { missIds.push(c.id); missCodes.push(c.code); }
    }
    if (selIds.length > 0 && missIds.length > 0) {
      warnings.push({
        groupId, selectedCardIds: selIds, selectedCardCodes: selCodes, missingCardIds: missIds, missingCardCodes: missCodes,
        message: `Group '${groupId}' is partially selected (selected: ${selCodes.join(', ')}; missing non-Done siblings: ${missCodes.join(', ')}).`,
      });
    }
  }
  return warnings;
}

export function flowOutputsCode(
  graph: FlowGraph,
  agents?: readonly AgentProfile[],
  disabledNodeIds?: readonly NodeId[] | null,
): boolean {
  if (graph.ui_meta?.turns.some((t) => t.output_kind === 'Code') === true) return true;
  const disabledSet = new Set<NodeId>(disabledNodeIds ?? []);
  const agentById = new Map<string, AgentProfile>(agents?.map((a) => [a.id, a]) ?? []);
  for (const node of graph.nodes) {
    if (node.ui_meta?.enabled === false || disabledSet.has(node.id)) continue;
    if ('Agent' in node.kind) {
      if (node.kind.Agent.required_output === 'Code') return true;
      if (node.ui_meta?.turn_tasks?.some((t) => t.output_kind === 'Code') === true) return true;
      const aid = getFlowNodeAgentId(node);
      if (aid !== null && agentById.get(aid)?.output_contract.kind === 'code') return true;
    } else if ('Code' in node.kind && (node.kind.Code.output_kind === 'Code' || node.kind.Code.writes_code === true)) {
      return true;
    }
  }
  return false;
}

export function isFlowCardProducing(
  graph: FlowGraph,
  agents?: readonly AgentProfile[],
): boolean {
  if (
    graph.ui_meta?.turns.some((turn) => turn.output_kind === 'Cards') === true
  ) {
    return true;
  }

  const agentById = new Map<string, AgentProfile>();
  if (agents !== undefined) {
    for (const agent of agents) {
      agentById.set(agent.id, agent);
    }
  }

  for (const node of graph.nodes) {
    const agentId = getFlowNodeAgentId(node);
    if (agentId !== null) {
      const profile = agentById.get(agentId);
      if (profile !== undefined && profile.output_contract.kind === 'cards') {
        return true;
      }
    }
  }

  return false;
}

/** Whether a flow file makes cards: one of its steps, agent nodes or their step tasks returns Cards, or its agent does. */
export function flowConfigMakesCards(flow: FlowConfigFile, agents?: readonly AgentProfile[]): boolean {
  const cardAgents = new Set((agents ?? []).filter((a) => a.output_contract.kind === 'cards').map((a) => a.id));
  return flow.turns.some((t) => t.output_kind === 'Cards') || flow.agents.some((a) =>
    a.output_kind === 'Cards' || a.turn_tasks?.some((t) => t.output_kind === 'Cards') === true || (a.agent_id != null && cardAgents.has(a.agent_id)));
}

export function isKanbanBoardAvailable(params: {
  readonly session: Session;
  readonly agents?: readonly AgentProfile[] | undefined;
  readonly flows?: readonly FlowGraph[] | undefined;
}): boolean {
  const { session, agents, flows } = params;
  if (session.cards.length > 0) {
    return true;
  }
  // A flow the session's tree runs makes cards: the Board shows their boards.
  if (session.launch_snapshot?.tree_flows?.some((f) => flowConfigMakesCards(f.flow, agents)) === true) return true;

  const agentById = new Map<string, AgentProfile>();
  const agentByNameLower = new Map<string, AgentProfile>();
  if (agents !== undefined) {
    for (const agent of agents) {
      agentById.set(agent.id, agent);
      const nameKey = agent.name.trim().toLowerCase();
      if (nameKey.length > 0 && !agentByNameLower.has(nameKey)) {
        agentByNameLower.set(nameKey, agent);
      }
    }
  }

  for (const turn of session.turns) {
    if (turn.output_spec.expected_kind === 'Cards') {
      return true;
    }
    if (turn.outputs.some((output) => output.kind === 'Cards')) {
      return true;
    }
    for (const exec of turn.agents) {
      let profile: AgentProfile | undefined;
      if (exec.agent_id !== undefined && exec.agent_id !== null) {
        profile = agentById.get(exec.agent_id);
      } else {
        const execNameKey = exec.agent_name.trim().toLowerCase();
        if (execNameKey.length > 0) {
          profile = agentByNameLower.get(execNameKey);
        }
      }
      if (profile !== undefined && profile.output_contract.kind === 'cards') {
        return true;
      }
    }
  }

  if (
    session.flow_id !== undefined &&
    session.flow_id !== null &&
    flows !== undefined
  ) {
    const linkedFlow = flows.find((flow) => flow.id === session.flow_id);
    if (linkedFlow !== undefined && isFlowCardProducing(linkedFlow, agents)) {
      return true;
    }
  }

  return false;
}

function parseOptionalCardSize(
  value: unknown,
  field: string,
): { readonly ok: true; readonly size: CardSize | undefined } | { readonly ok: false; readonly error: string } {
  if (value === undefined || value === null) {
    return { ok: true, size: undefined };
  }
  if (value === 'S' || value === 'M' || value === 'L') {
    return { ok: true, size: value };
  }
  return {
    ok: false,
    error: `${field} must be 'S', 'M', or 'L'.`,
  };
}

function parseOptionalStringList(
  value: unknown,
  field: string,
): { readonly ok: true; readonly items: string[] | undefined } | { readonly ok: false; readonly error: string } {
  if (value === undefined || value === null) {
    return { ok: true, items: undefined };
  }
  if (!Array.isArray(value)) {
    return { ok: false, error: `${field} must be an array of strings.` };
  }
  const result: string[] = [];
  for (let i = 0; i < value.length; i += 1) {
    const item = value[i];
    if (typeof item !== 'string') {
      return {
        ok: false,
        error: `${field}[${String(i)}] must be a string.`,
      };
    }
    const trimmed = item.trim();
    if (trimmed.length > 0) {
      result.push(trimmed);
    }
  }
  return { ok: true, items: result };
}

function detectCodeCycle(
  edgesByCode: ReadonlyMap<string, readonly string[]>,
): string | null {
  const state = new Map<string, 0 | 1 | 2>();
  for (const code of edgesByCode.keys()) {
    state.set(code, 0);
  }

  const visit = (code: string): string | null => {
    const currentState = state.get(code) ?? 0;
    if (currentState === 1) {
      return code;
    }
    if (currentState === 2) {
      return null;
    }
    state.set(code, 1);
    const deps = edgesByCode.get(code) ?? [];
    for (const dep of deps) {
      if (dep === code) {
        return code;
      }
      if (!edgesByCode.has(dep)) {
        continue;
      }
      const cycleNode = visit(dep);
      if (cycleNode !== null) {
        return cycleNode;
      }
    }
    state.set(code, 2);
    return null;
  };

  for (const code of edgesByCode.keys()) {
    if ((state.get(code) ?? 0) === 0) {
      const cycleNode = visit(code);
      if (cycleNode !== null) {
        return cycleNode;
      }
    }
  }
  return null;
}

function tryParseJsonFromText(rawText: string): unknown {
  const trimmed = rawText.trim();
  if (trimmed.length === 0) {
    throw new Error('Structured cards payload is empty.');
  }
  try {
    const parsed: unknown = JSON.parse(trimmed);
    return parsed;
  } catch {
    const fenceMatch = /```(?:json)?\s*([\s\S]*?)```/i.exec(trimmed);
    const fencedBody = fenceMatch?.[1]?.trim();
    if (fencedBody !== undefined && fencedBody.length > 0) {
      const parsed: unknown = JSON.parse(fencedBody);
      return parsed;
    }
    throw new Error('Structured cards payload is not valid JSON.');
  }
}

export function parseStructuredCardsPayload(
  raw: unknown,
): ParseStructuredCardsResult {
  let parsed: unknown;
  if (typeof raw === 'string') {
    try {
      parsed = tryParseJsonFromText(raw);
    } catch (err: unknown) {
      return {
        ok: false,
        error:
          err instanceof Error
            ? err.message
            : 'Structured cards payload is not valid JSON.',
      };
    }
  } else {
    parsed = raw;
  }

  let rawCards: unknown[];
  if (Array.isArray(parsed)) {
    rawCards = parsed;
  } else if (isRecord(parsed) && Array.isArray(parsed['cards'])) {
    rawCards = parsed['cards'];
  } else {
    return {
      ok: false,
      error:
        'Structured cards payload must be an array or an object with a "cards" array.',
    };
  }

  if (rawCards.length === 0) {
    return {
      ok: false,
      error: 'Structured cards payload must include at least one card.',
    };
  }

  const drafts: StructuredCardDraft[] = [];
  const seenCodes = new Set<string>();
  const edgesByCode = new Map<string, readonly string[]>();

  for (let idx = 0; idx < rawCards.length; idx += 1) {
    const item = rawCards[idx];
    const prefix = `cards[${String(idx)}]`;
    if (!isRecord(item)) {
      return { ok: false, error: `${prefix} must be an object.` };
    }

    const rawTitle = item['title'];
    if (typeof rawTitle !== 'string' || rawTitle.trim().length === 0) {
      return { ok: false, error: `${prefix}.title must be a non-empty string.` };
    }
    const title = rawTitle.trim();

    const rawBrief = item['brief'];
    if (typeof rawBrief !== 'string') {
      return { ok: false, error: `${prefix}.brief must be a string.` };
    }
    const brief = rawBrief.trim();

    const rawCode = item['code'];
    let code: string | null | undefined;
    if (rawCode !== undefined) {
      if (rawCode === null) {
        code = null;
      } else if (typeof rawCode === 'string') {
        const trimmedCode = rawCode.trim();
        if (trimmedCode.length > 0) {
          if (seenCodes.has(trimmedCode)) {
            return {
              ok: false,
              error: `Duplicate card code "${trimmedCode}" in structured cards payload.`,
            };
          }
          seenCodes.add(trimmedCode);
          code = trimmedCode;
        } else {
          code = null;
        }
      } else {
        return {
          ok: false,
          error: `${prefix}.code must be a string or null.`,
        };
      }
    }

    const rawAcceptance = item['acceptance_criteria'];
    let acceptanceCriteria: string | null | undefined;
    if (rawAcceptance !== undefined) {
      if (rawAcceptance === null) {
        acceptanceCriteria = null;
      } else if (typeof rawAcceptance === 'string') {
        acceptanceCriteria = rawAcceptance.trim();
      } else {
        return {
          ok: false,
          error: `${prefix}.acceptance_criteria must be a string or null.`,
        };
      }
    }

    const tagsResult = parseOptionalStringList(item['tags'], `${prefix}.tags`);
    if (!tagsResult.ok) {
      return tagsResult;
    }

    const depsResult = parseOptionalStringList(
      item['depends_on_codes'],
      `${prefix}.depends_on_codes`,
    );
    if (!depsResult.ok) {
      return depsResult;
    }

    const rawAgent = item['assigned_agent_name'];
    let assignedAgentName: string | null | undefined;
    if (rawAgent !== undefined) {
      if (rawAgent === null) {
        assignedAgentName = null;
      } else if (typeof rawAgent === 'string') {
        const trimmed = rawAgent.trim();
        assignedAgentName = trimmed.length > 0 ? trimmed : null;
      } else {
        return {
          ok: false,
          error: `${prefix}.assigned_agent_name must be a string or null.`,
        };
      }
    }

    const rawGroup = item['group_name'];
    let groupName: string | null | undefined;
    if (rawGroup !== undefined) {
      if (rawGroup === null) {
        groupName = null;
      } else if (typeof rawGroup === 'string') {
        const trimmed = rawGroup.trim();
        groupName = trimmed.length > 0 ? trimmed : null;
      } else {
        return {
          ok: false,
          error: `${prefix}.group_name must be a string or null.`,
        };
      }
    }

    const sizeResult = parseOptionalCardSize(item['size'], `${prefix}.size`);
    if (!sizeResult.ok) {
      return sizeResult;
    }

    const draft: StructuredCardDraft = {
      title,
      brief,
      ...(code !== undefined ? { code } : {}),
      ...(acceptanceCriteria !== undefined
        ? { acceptance_criteria: acceptanceCriteria }
        : {}),
      ...(tagsResult.items !== undefined ? { tags: tagsResult.items } : {}),
      ...(depsResult.items !== undefined
        ? { depends_on_codes: depsResult.items }
        : {}),
      ...(assignedAgentName !== undefined
        ? { assigned_agent_name: assignedAgentName }
        : {}),
      ...(groupName !== undefined ? { group_name: groupName } : {}),
      ...(sizeResult.size !== undefined ? { size: sizeResult.size } : {}),
    };

    if (code !== undefined && code !== null) {
      edgesByCode.set(code, depsResult.items ?? []);
    }
    drafts.push(draft);
  }

  const cycleCode = detectCodeCycle(edgesByCode);
  if (cycleCode !== null) {
    return {
      ok: false,
      error: `Card dependency cycle detected involving "${cycleCode}".`,
    };
  }

  return { ok: true, cards: drafts };
}

const EMPTY_UNMET_DEPS: readonly string[] = Object.freeze([]);

/**
 * Builds an index mapping each card id to its unmet prerequisite card codes in a single
 * `O(C + E_dep)` pass (exact parity with calling `getUnmetCardDependencies(card, cards)` per card).
 */
export function buildUnmetCardDependenciesIndex(
  cards: readonly SessionCard[],
): ReadonlyMap<CardId, readonly string[]> {
  const cardByCode = new Map<string, SessionCard>();
  for (const item of cards) {
    cardByCode.set(item.code, item);
  }
  const index = new Map<CardId, readonly string[]>();
  for (const card of cards) {
    if (card.depends_on_codes.length === 0) {
      index.set(card.id, EMPTY_UNMET_DEPS);
      continue;
    }
    const unmet: string[] = [];
    for (const depCode of card.depends_on_codes) {
      const dep = cardByCode.get(depCode);
      if (dep !== undefined && dep.column !== 'Done') {
        unmet.push(depCode);
      }
    }
    index.set(card.id, unmet.length === 0 ? EMPTY_UNMET_DEPS : unmet);
  }
  return index;
}

export function getUnmetCardDependencies(
  card: SessionCard,
  allCards: readonly SessionCard[],
): readonly string[] {
  if (card.depends_on_codes.length === 0) {
    return [];
  }
  const cardByCode = new Map<string, SessionCard>();
  for (const item of allCards) {
    cardByCode.set(item.code, item);
  }
  return card.depends_on_codes.filter((depCode) => {
    const dep = cardByCode.get(depCode);
    return dep !== undefined && dep.column !== 'Done';
  });
}

export function computeCardWaves(
  cards: readonly SessionCard[],
): ReadonlyMap<CardId, number> {
  const cardByCode = new Map<string, SessionCard>();
  for (const card of cards) {
    cardByCode.set(card.code, card);
  }

  const waveByCode = new Map<string, number>();
  const visiting = new Set<string>();

  const computeForCode = (code: string): number => {
    const cached = waveByCode.get(code);
    if (cached !== undefined) {
      return cached;
    }
    const card = cardByCode.get(code);
    if (card === undefined || card.column === 'Done') {
      waveByCode.set(code, 1);
      return 1;
    }
    if (visiting.has(code)) {
      return 1;
    }

    visiting.add(code);
    let maxDepWave = 0;
    for (const depCode of card.depends_on_codes) {
      const depCard = cardByCode.get(depCode);
      if (depCard === undefined || depCard.column === 'Done') {
        continue;
      }
      const depWave = computeForCode(depCode);
      if (depWave > maxDepWave) {
        maxDepWave = depWave;
      }
    }
    visiting.delete(code);

    const wave = maxDepWave + 1;
    waveByCode.set(code, wave);
    return wave;
  };

  const result = new Map<CardId, number>();
  for (const card of cards) {
    result.set(card.id, computeForCode(card.code));
  }
  return result;
}

function findMaxCardNumber(cards: readonly SessionCard[], drafts: readonly StructuredCardDraft[]): number {
  let maxNum = 0;
  const checkCode = (rawCode: string | null | undefined): void => {
    if (rawCode === undefined || rawCode === null) {
      return;
    }
    const match = /^C-(\d+)$/.exec(rawCode.trim());
    if (match !== null && match[1] !== undefined) {
      const num = Number.parseInt(match[1], 10);
      if (Number.isFinite(num) && num > maxNum) {
        maxNum = num;
      }
    }
  };
  for (const card of cards) {
    checkCode(card.code);
  }
  for (const draft of drafts) {
    checkCode(draft.code);
  }
  return maxNum;
}

export function synchronizeSessionTurnCards(
  session: Session,
  turnId: TurnId,
  req: SyncTurnCardsRequest,
  nowMs: number = Date.now(),
): SynchronizeSessionTurnCardsResult {
  const targetTurn = session.turns.find((turn) => turn.id === turnId);
  if (targetTurn === undefined) {
    return {
      ok: false,
      error: `Turn "${turnId}" does not belong to session "${session.id}".`,
    };
  }

  const authorName =
    req.author_name.trim().length > 0 ? req.author_name.trim() : 'Agent';
  const validation = parseStructuredCardsPayload({ cards: req.cards });
  if (!validation.ok) {
    return { ok: false, error: validation.error };
  }

  const nextCards: SessionCard[] = session.cards.map((card) => ({
    ...card,
    tags: [...card.tags],
    depends_on_codes: [...card.depends_on_codes],
  }));

  const existingIndexByCode = new Map<string, number>();
  for (let i = 0; i < nextCards.length; i += 1) {
    const existing = nextCards[i];
    if (existing !== undefined) {
      existingIndexByCode.set(existing.code, i);
    }
  }

  let maxCardNum = findMaxCardNumber(nextCards, validation.cards);
  let updatedCount = 0;
  let createdCount = 0;

  for (let idx = 0; idx < validation.cards.length; idx += 1) {
    const draft = validation.cards[idx];
    if (draft === undefined) {
      continue;
    }

    const explicitCode =
      draft.code !== undefined &&
      draft.code !== null &&
      draft.code.trim().length > 0
        ? draft.code.trim()
        : null;

    const existingIdx =
      explicitCode !== null ? existingIndexByCode.get(explicitCode) : undefined;

    if (existingIdx !== undefined) {
      const existing = nextCards[existingIdx];
      if (existing !== undefined) {
        nextCards[existingIdx] = {
          ...existing,
          session_id: session.id,
          title: draft.title,
          brief: draft.brief,
          acceptance_criteria:
            draft.acceptance_criteria !== undefined
              ? draft.acceptance_criteria
              : (existing.acceptance_criteria ?? null),
          tags:
            draft.tags !== undefined ? [...draft.tags] : [...existing.tags],
          depends_on_codes:
            draft.depends_on_codes !== undefined
              ? [...draft.depends_on_codes]
              : [...existing.depends_on_codes],
          assigned_agent_name:
            draft.assigned_agent_name !== undefined
              ? draft.assigned_agent_name
              : (existing.assigned_agent_name ?? null),
          group_name:
            draft.group_name !== undefined
              ? draft.group_name
              : (existing.group_name ?? null),
          size: draft.size ?? existing.size,
          author_name: authorName,
          updated_at_utc_ms: nowMs,
        };
        updatedCount += 1;
      }
      continue;
    }

    let assignedCode: string;
    if (explicitCode !== null) {
      assignedCode = explicitCode;
    } else {
      do {
        maxCardNum += 1;
        assignedCode = `C-${String(maxCardNum)}`;
      } while (existingIndexByCode.has(assignedCode));
    }

    const newCardId: CardId = `crd_${session.id}_${assignedCode}_${String(nowMs)}_${String(idx + 1)}`;
    const newCard: SessionCard = {
      id: newCardId,
      session_id: session.id,
      code: assignedCode,
      title: draft.title,
      brief: draft.brief,
      acceptance_criteria: draft.acceptance_criteria ?? null,
      column: 'Backlog',
      group_name: draft.group_name ?? null,
      tags: draft.tags !== undefined ? [...draft.tags] : [],
      depends_on_codes:
        draft.depends_on_codes !== undefined ? [...draft.depends_on_codes] : [],
      assigned_agent_name: draft.assigned_agent_name ?? null,
      author_name: authorName,
      round: targetTurn.round,
      iteration: 1,
      max_iterations: 3,
      size: draft.size ?? 'M',
      branch_name: null,
      commits_count: 0,
      passed_qa_first_try: true,
      sent_back_count: 0,
      total_tokens: 0,
      updated_at_utc_ms: nowMs,
    };

    existingIndexByCode.set(assignedCode, nextCards.length);
    nextCards.push(newCard);
    createdCount += 1;
  }

  const allCardEdges = new Map<string, readonly string[]>();
  for (const card of nextCards) {
    allCardEdges.set(card.code, card.depends_on_codes);
  }
  const cycleCode = detectCodeCycle(allCardEdges);
  if (cycleCode !== null) {
    return {
      ok: false,
      error: `Card dependency cycle detected involving "${cycleCode}".`,
    };
  }

  const outputRecordId = `out_cards_${turnId}`;
  const syncSummary = `Synced ${String(validation.cards.length)} Kanban card(s) (${String(createdCount)} created, ${String(updatedCount)} updated)`;

  const nextTurns = session.turns.map((turn) => {
    if (turn.id !== turnId) {
      return turn;
    }
    const existingOutputIdx = turn.outputs.findIndex(
      (output) => output.id === outputRecordId || output.kind === 'Cards',
    );
    let nextOutputs: TurnOutputRecord[];
    if (existingOutputIdx >= 0) {
      nextOutputs = turn.outputs.map((output, idx) =>
        idx === existingOutputIdx
          ? {
              ...output,
              label: 'Kanban Cards',
              kind: 'Cards',
              summary: syncSummary,
              status_badge: 'Synced',
              created_at_utc_ms: nowMs,
            }
          : output,
      );
    } else {
      nextOutputs = [
        ...turn.outputs,
        {
          id: outputRecordId,
          label: 'Kanban Cards',
          kind: 'Cards',
          summary: syncSummary,
          card_code: null,
          branch_or_path: null,
          status_badge: 'Synced',
          asset_hash: null,
          created_at_utc_ms: nowMs,
        },
      ];
    }

    return {
      ...turn,
      outputs: nextOutputs,
    };
  });

  const nextStatus = recomputeSessionStatus(
    nextTurns,
    nextCards,
    session.status,
  );

  return {
    ok: true,
    session: {
      ...session,
      turns: nextTurns,
      cards: nextCards,
      status: nextStatus,
      updated_at_utc_ms: nowMs,
    },
  };
}
