import type {
  AgentBackingKind,
  AgentConfigFile,
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  EffortId,
  ExecuteHarnessCommandRequest,
  ExecuteHarnessCommandResponse,
  HarnessClassDescriptor,
  HarnessCommandSpec,
  HarnessId,
} from '@prometheon/contracts';
import { defaultDefinitionRegistry } from './definitionRegistry';

export interface CliHarnessInvocationOptions {
  readonly model: string;
  readonly effort: EffortId | null;
  readonly systemPrompt: string;
  readonly mainPrompt: string;
  readonly capabilities?: readonly string[] | undefined;
}

export interface CliHarnessBackendInterface {
  readonly provider: HarnessId;
  readonly className: string;
  readonly displayName: string;
  readonly binaryName: string;
  readonly defaultModel: string;
  readonly capabilities: readonly string[];
  getPersonalizedCommands(): readonly HarnessCommandSpec[];
  toDescriptor(): HarnessClassDescriptor;
  buildInvocationArgs(options: CliHarnessInvocationOptions): string[];
  executeOfflineCommand(
    agentId: AgentId,
    req: ExecuteHarnessCommandRequest,
  ): ExecuteHarnessCommandResponse;
}

function formatEffortFlag(effort: EffortId | null): string | null {
  if (effort === null) {
    return null;
  }
  const trimmed = effort.trim().toLowerCase();
  return trimmed.length > 0 ? trimmed : null;
}

export abstract class BaseCliHarness implements CliHarnessBackendInterface {
  abstract readonly provider: HarnessId;
  abstract readonly className: string;
  abstract readonly displayName: string;
  abstract readonly binaryName: string;
  abstract readonly capabilities: readonly string[];

  get defaultModel(): string {
    const def = defaultDefinitionRegistry.getHarness(this.provider);
    return def?.default_model ?? def?.models[0]?.id ?? '';
  }

  getPersonalizedCommands(): readonly HarnessCommandSpec[] {
    return defaultDefinitionRegistry.listHarnessCommands(this.provider);
  }

  abstract buildInvocationArgs(options: CliHarnessInvocationOptions): string[];

  toDescriptor(): HarnessClassDescriptor {
    return {
      provider: this.provider,
      class_name: this.className,
      display_name: this.displayName,
      binary_name: this.binaryName,
      capabilities: [...this.capabilities],
      commands: this.getPersonalizedCommands().map((spec) => ({ ...spec })),
    };
  }

  executeOfflineCommand(
    agentId: AgentId,
    req: ExecuteHarnessCommandRequest,
  ): ExecuteHarnessCommandResponse {
    const trimmedCommand = req.command.trim();
    const trimmedExtra = req.extra_args?.trim() ?? '';
    const extraSuffix = trimmedExtra.length > 0 ? ` ${trimmedExtra}` : '';
    const commands = this.getPersonalizedCommands();
    const matched = commands.find((spec) => spec.command === trimmedCommand);
    const executedAt = Date.now();

    if (matched === undefined) {
      const available = commands.map((spec) => spec.command).join(', ');
      return {
        agent_id: agentId,
        provider: this.provider,
        harness_class: this.className,
        command: trimmedCommand,
        invoked_cli: `${this.binaryName} ${trimmedCommand}${extraSuffix}`.trim(),
        live_host_output: false,
        exit_code: 1,
        stdout: `Unknown command "${trimmedCommand}" for ${this.displayName} (${this.className}). Available commands: ${available}`,
        executed_at_utc_ms: executedAt,
      };
    }

    const baseCli =
      matched.cli_args_preview === this.binaryName ||
      matched.cli_args_preview.startsWith(`${this.binaryName} `)
        ? matched.cli_args_preview
        : `${this.binaryName} ${matched.cli_args_preview}`;
    const invokedCli = `${baseCli}${extraSuffix}`.trim();

    return {
      agent_id: agentId,
      provider: this.provider,
      harness_class: this.className,
      command: matched.command,
      invoked_cli: invokedCli,
      live_host_output: false,
      exit_code: 0,
      stdout: this.renderOfflineCommandOutput(matched, trimmedExtra),
      executed_at_utc_ms: executedAt,
    };
  }

  protected renderOfflineCommandOutput(
    spec: HarnessCommandSpec,
    extraArgs: string,
  ): string {
    const argsSuffix = extraArgs.length > 0 ? ` (args: ${extraArgs})` : '';
    return `[${this.displayName} (${this.binaryName})] ${spec.command} (${spec.label}): ${spec.description}${argsSuffix}`;
  }
}

export class AntigravityHarnessClass extends BaseCliHarness {
  readonly provider: HarnessId = 'Antigravity';
  readonly className: string = 'AntigravityHarness';
  readonly displayName: string = 'Antigravity';
  readonly binaryName: string = 'agy';
  readonly capabilities: readonly string[] = [
    'raw-cli',
    'slash-commands',
    'nano-banana',
    'worktree-aware',
    'subagents',
  ];

  buildInvocationArgs(options: CliHarnessInvocationOptions): string[] {
    const model =
      options.model.trim().length > 0 ? options.model.trim() : this.defaultModel;
    const args: string[] = ['--model', model];
    const effort = formatEffortFlag(options.effort);
    if (effort !== null) {
      args.push('--effort', effort);
    }
    if (options.capabilities?.includes('nano-banana') === true) {
      args.push('--nano-banana');
    }
    if (options.systemPrompt.trim().length > 0) {
      args.push('--system-prompt', options.systemPrompt);
    }
    if (options.mainPrompt.trim().length > 0) {
      args.push('--prompt', options.mainPrompt);
    }
    return args;
  }
}

export class ClaudeCodeHarnessClass extends BaseCliHarness {
  readonly provider: HarnessId = 'ClaudeCode';
  readonly className: string = 'ClaudeCodeHarness';
  readonly displayName: string = 'Claude Code';
  readonly binaryName: string = 'claude';
  readonly capabilities: readonly string[] = [
    'raw-cli',
    'slash-commands',
    'mcp',
    'worktree-aware',
  ];

  buildInvocationArgs(options: CliHarnessInvocationOptions): string[] {
    const model =
      options.model.trim().length > 0 ? options.model.trim() : this.defaultModel;
    const args: string[] = ['--print', '--model', model];
    const effort = formatEffortFlag(options.effort);
    if (effort !== null) {
      args.push('--effort', effort);
    }
    if (options.systemPrompt.trim().length > 0) {
      args.push('--append-system-prompt', options.systemPrompt);
    }
    if (options.mainPrompt.trim().length > 0) {
      args.push(options.mainPrompt);
    }
    return args;
  }
}

export class CodexHarnessClass extends BaseCliHarness {
  readonly provider: HarnessId = 'Codex';
  readonly className: string = 'CodexHarness';
  readonly displayName: string = 'Codex';
  readonly binaryName: string = 'codex';
  readonly capabilities: readonly string[] = [
    'raw-cli',
    'slash-commands',
    'sandbox-exec',
    'worktree-aware',
  ];

  buildInvocationArgs(options: CliHarnessInvocationOptions): string[] {
    const model =
      options.model.trim().length > 0 ? options.model.trim() : this.defaultModel;
    const args: string[] = ['exec', '--model', model];
    const effort = formatEffortFlag(options.effort);
    if (effort !== null) {
      args.push('-c', `model_reasoning_effort=${effort}`);
    }
    const combinedPrompt = [
      options.systemPrompt.trim(),
      options.mainPrompt.trim(),
    ]
      .filter((part) => part.length > 0)
      .join('\n\n');
    if (combinedPrompt.length > 0) {
      args.push(combinedPrompt);
    }
    return args;
  }
}

export class PiHarnessClass extends BaseCliHarness {
  readonly provider: HarnessId = 'Pi';
  readonly className: string = 'PiHarness';
  readonly displayName: string = 'Pi';
  readonly binaryName: string = 'pi';
  readonly capabilities: readonly string[] = [
    'raw-cli',
    'slash-commands',
    'minimal-agent',
  ];

  buildInvocationArgs(options: CliHarnessInvocationOptions): string[] {
    const model =
      options.model.trim().length > 0 ? options.model.trim() : this.defaultModel;
    const args: string[] = ['--model', model];
    if (options.systemPrompt.trim().length > 0) {
      args.push('--system', options.systemPrompt);
    }
    if (options.mainPrompt.trim().length > 0) {
      args.push('--prompt', options.mainPrompt);
    }
    return args;
  }
}

export class OpenCodeHarnessClass extends BaseCliHarness {
  readonly provider: HarnessId = 'OpenCode';
  readonly className: string = 'OpenCodeHarness';
  readonly displayName: string = 'OpenCode';
  readonly binaryName: string = 'opencode';
  readonly capabilities: readonly string[] = [
    'raw-cli',
    'slash-commands',
    'local-models',
    'sessions',
  ];

  buildInvocationArgs(options: CliHarnessInvocationOptions): string[] {
    const model =
      options.model.trim().length > 0 ? options.model.trim() : this.defaultModel;
    const args: string[] = ['run', '--model', model];
    if (options.systemPrompt.trim().length > 0) {
      args.push('--system', options.systemPrompt);
    }
    if (options.mainPrompt.trim().length > 0) {
      args.push(options.mainPrompt);
    }
    return args;
  }
}

export class HermesHarnessClass extends BaseCliHarness {
  readonly provider: HarnessId = 'Hermes';
  readonly className: string = 'HermesHarness';
  readonly displayName: string = 'Hermes';
  readonly binaryName: string = 'hermes';
  readonly capabilities: readonly string[] = ['raw-cli', 'slash-commands'];

  buildInvocationArgs(options: CliHarnessInvocationOptions): string[] {
    const model =
      options.model.trim().length > 0 ? options.model.trim() : this.defaultModel;
    const args: string[] = ['--model', model];
    if (options.systemPrompt.trim().length > 0) {
      args.push('--system-prompt', options.systemPrompt);
    }
    if (options.mainPrompt.trim().length > 0) {
      args.push('--prompt', options.mainPrompt);
    }
    return args;
  }
}

const antigravityHarness = new AntigravityHarnessClass();
const claudeCodeHarness = new ClaudeCodeHarnessClass();
const codexHarness = new CodexHarnessClass();
const piHarness = new PiHarnessClass();
const openCodeHarness = new OpenCodeHarnessClass();
const hermesHarness = new HermesHarnessClass();

const ALL_CLI_HARNESS_CLASSES: readonly CliHarnessBackendInterface[] = [
  antigravityHarness,
  claudeCodeHarness,
  codexHarness,
  piHarness,
  openCodeHarness,
  hermesHarness,
];

class GenericCliHarness extends BaseCliHarness {
  readonly provider: HarnessId;
  readonly className: string;
  readonly displayName: string;
  readonly binaryName: string;
  readonly capabilities: readonly string[] = [];

  constructor(provider: HarnessId) {
    super();
    const def = defaultDefinitionRegistry.getHarness(provider);
    this.provider = provider;
    this.className = def?.harness_class ?? provider;
    this.displayName = def?.display_name ?? provider;
    this.binaryName = def?.binary_name ?? provider;
  }

  buildInvocationArgs(options: CliHarnessInvocationOptions): string[] {
    const model =
      options.model.trim().length > 0 ? options.model.trim() : this.defaultModel;
    const args: string[] = [];
    if (model.length > 0) {
      args.push('--model', model);
    }
    const effort = formatEffortFlag(options.effort);
    if (effort !== null) {
      args.push('--effort', effort);
    }
    if (options.mainPrompt.trim().length > 0) {
      args.push(options.mainPrompt);
    }
    return args;
  }
}

export function getHarnessClass(
  provider: HarnessId,
): CliHarnessBackendInterface {
  const matched = ALL_CLI_HARNESS_CLASSES.find(
    (harness) => harness.provider === provider,
  );
  return matched ?? new GenericCliHarness(provider);
}

export function listCliHarnessClasses(): readonly CliHarnessBackendInterface[] {
  return ALL_CLI_HARNESS_CLASSES;
}

export function buildAgentConfigFile(
  agent: AgentProfile,
): AgentConfigFile | null {
  if (agent.runtime.runtime_kind !== 'cli_harness') {
    return null;
  }
  if (agent.ui_meta?.backing_kind === 'CliHarnessClass') {
    return null;
  }

  const harness = getHarnessClass(agent.runtime.provider);
  const harnessClass = agent.ui_meta?.harness_class ?? harness.className;
  const capabilities = agent.ui_meta?.capabilities
    ? [...agent.ui_meta.capabilities]
    : [...harness.capabilities];

  return {
    schema_version: 1,
    agent_id: agent.id,
    name: agent.name,
    role: agent.role,
    category: agent.ui_meta?.category ?? 'None',
    harness_class: harnessClass,
    provider: agent.runtime.provider,
    model: agent.runtime.model,
    effort: agent.runtime.effort ?? null,
    system_prompt: agent.runtime.system_prompt,
    main_prompt: agent.runtime.main_prompt,
    output_contract: agent.output_contract,
    tools: {
      read: agent.runtime.tools.read,
      edit: agent.runtime.tools.edit,
      shell: agent.runtime.tools.shell,
      web: agent.runtime.tools.web,
      library_item_ids: [...agent.runtime.tools.library_item_ids],
    },
    fallback_models: agent.ui_meta?.fallback_models
      ? [...agent.ui_meta.fallback_models]
      : [],
    fallback_when_judging: agent.ui_meta?.fallback_when_judging ?? false,
    capabilities,
    budgets: {
      timeout_secs: agent.budgets.timeout_secs,
      max_turns: agent.budgets.max_turns ?? null,
      max_consults: agent.budgets.max_consults ?? null,
    },
  };
}

export function buildAgentConfigFileDocument(
  agent: AgentProfile,
): AgentConfigFileDocument {
  if (agent.runtime.runtime_kind !== 'cli_harness') {
    const backingKind: AgentBackingKind =
      agent.ui_meta?.backing_kind ?? 'ConfigFile';
    const harnessClass = agent.ui_meta?.harness_class ?? 'CustomProgram';
    const filePath = agent.ui_meta?.config_file_path ?? null;
    return {
      agent_id: agent.id,
      backing_kind: backingKind,
      harness_class: harnessClass,
      file_path: filePath,
      config: null,
      raw_json: JSON.stringify(
        {
          agent_id: agent.id,
          backing_kind: backingKind,
          runtime: agent.runtime,
        },
        null,
        2,
      ),
    };
  }

  const harness = getHarnessClass(agent.runtime.provider);
  const backingKind: AgentBackingKind =
    agent.ui_meta?.backing_kind ?? 'ConfigFile';
  const harnessClass = agent.ui_meta?.harness_class ?? harness.className;
  const config = buildAgentConfigFile(agent);

  if (backingKind === 'CliHarnessClass' || config === null) {
    const rawPreview = {
      agent_id: agent.id,
      backing_kind: 'CliHarnessClass',
      harness_class: harnessClass,
      provider: agent.runtime.provider,
      binary_name: harness.binaryName,
      model: agent.runtime.model,
      capabilities: agent.ui_meta?.capabilities ?? [...harness.capabilities],
    };
    return {
      agent_id: agent.id,
      backing_kind: 'CliHarnessClass',
      harness_class: harnessClass,
      file_path: null,
      config: null,
      raw_json: JSON.stringify(rawPreview, null, 2),
    };
  }

  const filePath =
    agent.ui_meta?.config_file_path ?? `agents/${agent.id}.json`;
  return {
    agent_id: agent.id,
    backing_kind: 'ConfigFile',
    harness_class: harnessClass,
    file_path: filePath,
    config,
    raw_json: JSON.stringify(config, null, 2),
  };
}
