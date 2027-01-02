import type {
  AgentCategory,
  AgentId,
  AgentProfile,
  BoardColumn,
  EffortId,
  FlowNode,
  HarnessId,
  OutputContract,
  OutputKind,
  ProjectId,
  TurnOutputRequirement,
  Value,
} from './bindings';
import { getFlowNodeAgentId } from './flowNodeUtils';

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
  readonly subtitle: string;
  readonly agentName: string;
  readonly role: string | null;
  readonly outputKind: OutputKind;
  readonly outputKindKnown: boolean;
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
  const title = trimmedLabel.length > 0 ? trimmedLabel : agentName;
  const role = matched?.role ?? null;
  const trimmedRole = role?.trim() ?? '';
  const subtitle =
    state === 'resolved'
      ? trimmedRole.length > 0
        ? title.toLowerCase() !== agentName.toLowerCase()
          ? `${agentName} · ${trimmedRole}`
          : trimmedRole
        : agentName
      : state === 'unknown' && agentId !== null
        ? `Unknown agent ${agentId}`
        : agentName;
  const outputKindKnown =
    matched !== undefined || (node.ui_meta?.gate_role ?? null) !== null;
  return {
    state,
    agentId: matched?.id ?? agentId,
    title,
    subtitle,
    agentName,
    role,
    outputKind:
      matched !== undefined
        ? getOutputContractKind(matched.output_contract)
        : (node.ui_meta?.gate_role ?? null) !== null
          ? 'Verdict'
          : 'Any',
    outputKindKnown,
  };
}

const WINDOWS_DRIVE_PREFIX_RE = /^[A-Za-z]:/;

export function parseDelimitedList(raw: string): string[] {
  return raw
    .split(/[\r\n,]+/)
    .map((entry) => entry.trim())
    .filter((entry) => entry.length > 0);
}

export function isSafeRelativePath(raw: string): boolean {
  if (raw.includes('\0')) {
    return false;
  }
  const trimmed = raw.trim();
  if (trimmed.length === 0) {
    return false;
  }
  if (trimmed.startsWith('/') || trimmed.startsWith('\\')) {
    return false;
  }
  if (WINDOWS_DRIVE_PREFIX_RE.test(trimmed)) {
    return false;
  }

  const segments = trimmed.split(/[/\\]/);
  let hasContentSegment = false;
  for (const segment of segments) {
    if (segment === '..') {
      return false;
    }
    if (segment.length > 0 && segment !== '.') {
      hasContentSegment = true;
    }
  }
  return hasContentSegment;
}

export interface AgentOutputContractInput {
  readonly outputKind: OutputKind;
  readonly expectedFilesText: string;
  readonly checkCommand: string;
  readonly acceptedMimesText: string;
  readonly jsonSchema?: Value | null | undefined;
}

export function buildAgentOutputContract(
  input: AgentOutputContractInput,
): OutputContract {
  switch (input.outputKind) {
    case 'Any':
      return { kind: 'any' };
    case 'Text':
      return {
        kind: 'text',
        expected_files: parseDelimitedList(input.expectedFilesText),
      };
    case 'Code': {
      const trimmedCommand = input.checkCommand.trim();
      return {
        kind: 'code',
        check_command: trimmedCommand.length > 0 ? trimmedCommand : null,
      };
    }
    case 'Data':
      return {
        kind: 'data',
        json_schema: input.jsonSchema ?? null,
      };
    case 'Verdict':
      return { kind: 'verdict' };
    case 'Asset':
      return {
        kind: 'asset',
        accepted_mimes: parseDelimitedList(input.acceptedMimesText),
      };
    case 'Cards':
      return {
        kind: 'cards',
        placeholder_note: 'Structured Kanban board cards output',
      };
    default: {
      const unreachable: never = input.outputKind;
      return unreachable;
    }
  }
}

export interface AgentFieldValidationInput {
  readonly projectId: ProjectId | null;
  readonly name: string;
  readonly role: string;
  readonly agentKind: 'cli_harness' | 'custom_program';
  readonly provider: HarnessId;
  readonly providerInstalled: boolean;
  readonly model: string;
  readonly effort: EffortId | null;
  readonly supportedEfforts: readonly EffortId[] | null;
  readonly customSourcePath?: string | undefined;
  readonly outputKind: OutputKind;
  readonly expectedFilesText: string;
  readonly timeoutSecs: number | null;
  readonly maxTurns: number | null;
  readonly maxConsults: number | null;
  readonly existingAgents: readonly AgentProfile[];
  readonly editingAgentId?: AgentId | undefined;
}

export function validateAgentFields(
  input: AgentFieldValidationInput,
): Record<string, string> {
  const errors: Record<string, string> = {};

  const trimmedName = input.name.trim();
  if (trimmedName.length === 0) {
    errors['name'] = 'Agent name is required.';
  } else {
    const targetLower = trimmedName.toLowerCase();
    const duplicate = input.existingAgents.find((existing) => {
      if (
        input.editingAgentId !== undefined &&
        existing.id === input.editingAgentId
      ) {
        return false;
      }
      const existingScope = existing.project_id ?? null;
      if (existingScope !== input.projectId) {
        return false;
      }
      return existing.name.trim().toLowerCase() === targetLower;
    });
    if (duplicate !== undefined) {
      errors['name'] =
        `An agent named "${trimmedName}" already exists in this scope.`;
    }
  }

  if (input.role.trim().length === 0) {
    errors['role'] = 'Agent role is required.';
  }

  if (input.agentKind === 'cli_harness') {
    if (input.provider === '') {
      errors['runtime.provider'] = 'Select an installed CLI provider.';
    } else if (!input.providerInstalled) {
      errors['runtime.provider'] =
        'Selected CLI provider is not installed on this machine.';
    }

    const trimmedModel = input.model.trim();
    // An empty model means "use the CLI's own default model", matching daemon validation.
    if (
      trimmedModel.length > 0 &&
      input.provider !== '' &&
      input.supportedEfforts !== null
    ) {
      if (input.supportedEfforts.length === 0) {
        if (input.effort !== null) {
          errors['runtime.effort'] =
            `Model "${trimmedModel}" does not support effort levels.`;
        }
      } else if (
        input.effort !== null &&
        !input.supportedEfforts.includes(input.effort)
      ) {
        errors['runtime.effort'] =
          `Model "${trimmedModel}" does not support effort "${input.effort}". Supported: ${input.supportedEfforts.join(', ')}.`;
      }
    }
  } else if ((input.customSourcePath ?? '').trim().length === 0) {
    errors['runtime.source_path'] = 'Source file path is required.';
  }

  if (input.outputKind === 'Text') {
    const files = parseDelimitedList(input.expectedFilesText);
    const invalidPath = files.find((entry) => !isSafeRelativePath(entry));
    if (invalidPath !== undefined) {
      errors['output_contract.expected_files'] =
        `Invalid relative file path "${invalidPath}". Paths must be relative and cannot traverse parent directories.`;
    }
  }

  if (
    input.timeoutSecs === null ||
    !Number.isFinite(input.timeoutSecs) ||
    !Number.isInteger(input.timeoutSecs) ||
    input.timeoutSecs <= 0
  ) {
    errors['budgets.timeout_secs'] =
      'Timeout must be a positive whole number of seconds.';
  }

  if (
    input.maxTurns !== null &&
    (!Number.isFinite(input.maxTurns) ||
      !Number.isInteger(input.maxTurns) ||
      input.maxTurns <= 0)
  ) {
    errors['budgets.max_turns'] = 'Max turns must be a positive whole number.';
  }

  if (
    input.maxConsults !== null &&
    (!Number.isFinite(input.maxConsults) ||
      !Number.isInteger(input.maxConsults) ||
      input.maxConsults < 0)
  ) {
    errors['budgets.max_consults'] =
      'Max consults must be zero or a positive whole number.';
  }

  return errors;
}
