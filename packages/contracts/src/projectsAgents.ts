import type {
  AgentCategory,
  BoardColumn,
  CliProviderId,
  EffortLevel,
  FlowTemplateId,
  OutputContract,
  OutputKind,
  TurnOutputRequirement,
} from './bindings';

export const FLOW_TEMPLATE_SINGLE_AGENT: FlowTemplateId = 'flw_single_agent';
export const FLOW_TEMPLATE_SOFTWARE_TEAM: FlowTemplateId = 'flw_software_team';

export const DEFAULT_CORE_INSTRUCTION: string =
  '## Global rules\n\n## Architecture guidelines\n\n## Working with the folders\n';

export const ALL_CLI_PROVIDER_IDS: readonly CliProviderId[] = [
  'ClaudeCode',
  'Codex',
  'Antigravity',
  'Pi',
  'Hermes',
  'OpenCode',
] as const;

export const ALL_EFFORT_LEVELS: readonly EffortLevel[] = [
  'Low',
  'Medium',
  'High',
  'Max',
] as const;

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
