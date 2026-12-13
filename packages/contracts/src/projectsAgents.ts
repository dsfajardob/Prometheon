import type {
  CliProviderId,
  EffortLevel,
  FlowTemplateId,
  OutputContract,
  OutputKind,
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
  'Text',
  'Code',
  'Data',
  'Verdict',
  'Asset',
] as const;

export function getOutputContractKind(contract: OutputContract): OutputKind {
  switch (contract.kind) {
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
    default: {
      const unreachable: never = contract;
      return unreachable;
    }
  }
}
