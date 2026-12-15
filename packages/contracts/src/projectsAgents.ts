import type {
  AgentCategory,
  AgentId,
  AgentProfile,
  BoardColumn,
  FlowNode,
  OutputContract,
  OutputKind,
  TurnOutputRequirement,
} from './bindings';
import { getFlowNodeAgentId } from './plugins';

export const DEFAULT_CORE_INSTRUCTION: string =
  '## Global rules\n\n## Architecture guidelines\n\n## Working with the folders\n';

export const ALL_OUTPUT_KINDS: readonly OutputKind[] = [
  'Any',
  'Text',
  'Code',
  'Data',
  'Verdict',
  'Asset',
  'Cards',
] as const;

export const ALL_AGENT_CATEGORIES: readonly AgentCategory[] = [
  'None',
  'Cli',
  'Dev',
  'Artist',
  'Product',
  'Qa',
  'Research',
  'Writer',
] as const;

export const ALL_BOARD_COLUMNS: readonly BoardColumn[] = [
  'Backlog',
  'InProgress',
  'ToTest',
  'HumanReview',
  'Done',
  'Blocked',
] as const;

export const ALL_TURN_OUTPUT_REQUIREMENTS: readonly TurnOutputRequirement[] = [
  'None',
  'Optional',
  'Required',
] as const;

export type SessionViewTab =
  | 'summary'
  | 'turn'
  | 'board'
  | 'plan'
  | 'graph'
  | 'usage'
  | 'assets'
  | 'timeline'
  | 'replay';

export const SESSION_VIEW_TABS: readonly SessionViewTab[] = [
  'summary',
  'turn',
  'board',
  'plan',
  'graph',
  'usage',
  'assets',
  'timeline',
  'replay',
] as const;

export function getOutputContractKind(contract: OutputContract): OutputKind {
  switch (contract.kind) {
    case 'any':
      return 'Any';
    case 'text':
      return 'Text';
    case 'code':
      return 'Code';
    case 'data':
      return 'Data';
    case 'verdict':
      return 'Verdict';
    case 'asset':
      return 'Asset';
    case 'cards':
      return 'Cards';
    default: {
      const unreachable: never = contract;
      return unreachable;
    }
  }
}

export type NodeAgentState = 'resolved' | 'unassigned' | 'unknown';

export interface NodeAgentDescription {
  readonly state: NodeAgentState;
  readonly agentId: AgentId | null;
  readonly title: string;
  readonly agentName: string;
  readonly role: string | null;
  readonly outputKind: OutputKind;
}

export function describeNodeAgent(
  node: FlowNode,
  roster: readonly AgentProfile[] | undefined,
): NodeAgentDescription {
  const agentId = getFlowNodeAgentId(node);
  const trimmedLabel = node.label.trim();
  const matched =
    agentId !== null ? roster?.find((entry) => entry.id === agentId) : undefined;
  const state: NodeAgentState =
    agentId === null ? 'unassigned' : matched !== undefined ? 'resolved' : 'unknown';
  const agentName =
    matched?.name ?? (state === 'unassigned' ? 'No agent chosen' : 'Unknown agent');
  return {
    state,
    agentId: matched?.id ?? agentId,
    title: trimmedLabel.length > 0 ? trimmedLabel : agentName,
    agentName,
    role: matched?.role ?? null,
    outputKind:
      matched !== undefined
        ? getOutputContractKind(matched.output_contract)
        : (node.ui_meta?.gate_role ?? null) !== null
          ? 'Verdict'
          : 'Any',
  };
}
