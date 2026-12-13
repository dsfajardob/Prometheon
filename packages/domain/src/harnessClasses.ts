import type {
  AgentBackingKind,
  AgentConfigFile,
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  CliProviderId,
  EffortLevel,
  ExecuteHarnessCommandRequest,
  ExecuteHarnessCommandResponse,
  HarnessClassDescriptor,
  HarnessCommandSpec,
} from '@prometheon/contracts';

export interface CliHarnessInvocationOptions {
  readonly model: string;
  readonly effort: EffortLevel | null;
  readonly systemPrompt: string;
  readonly mainPrompt: string;
  readonly capabilities?: readonly string[] | undefined;
}

export interface CliHarnessBackendInterface {
  readonly provider: CliProviderId;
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

function cmdSpec(
  command: string,
  label: string,
  description: string,
  cliArgsPreview: string,
  supportsInlineRun: boolean = true,
): HarnessCommandSpec {
  return {
    command,
    label,
    description,
    cli_args_preview: cliArgsPreview,
    supports_inline_run: supportsInlineRun,
  };
}

function formatEffortFlag(effort: EffortLevel | null): string | null {
  if (effort === null) {
    return null;
  }
  switch (effort) {
    case 'Low':
      return 'low';
    case 'Medium':
      return 'medium';
    case 'High':
      return 'high';
    case 'Max':
      return 'max';
    default: {
      const unreachable: never = effort;
      return unreachable;
    }
  }
}

export abstract class BaseCliHarness implements CliHarnessBackendInterface {
  abstract readonly provider: CliProviderId;
  abstract readonly className: string;
  abstract readonly displayName: string;
  abstract readonly binaryName: string;
  abstract readonly defaultModel: string;
  abstract readonly capabilities: readonly string[];

  abstract getPersonalizedCommands(): readonly HarnessCommandSpec[];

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

    const invokedCli =
      `${this.binaryName} ${matched.cli_args_preview}${extraSuffix}`.trim();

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
    if (spec.command === '/status') {
      return `${this.displayName} (${this.binaryName}) status: offline preview — default model ${this.defaultModel}, capabilities [${this.capabilities.join(', ')}].${argsSuffix}`;
    }
    if (spec.command === '/usage') {
      return `${this.displayName} usage: offline preview — live subscription quota windows require host daemon execution.${argsSuffix}`;
    }
    if (spec.command === '/nano-banana') {
      return `Nano Banana asset pipeline ready on ${this.displayName} (${this.binaryName})${argsSuffix}.`;
    }
    return `[${this.displayName}] ${spec.command} (${spec.label}): ${spec.description}${argsSuffix}`;
  }
}

export class AntigravityHarnessClass extends BaseCliHarness {
  readonly provider: CliProviderId = 'Antigravity';
  readonly className: string = 'AntigravityHarness';
  readonly displayName: string = 'Antigravity';
  readonly binaryName: string = 'agy';
  readonly defaultModel: string = 'gemini-4-carbon';
  readonly capabilities: readonly string[] = [
    'raw-cli',
    'slash-commands',
    'nano-banana',
    'worktree-aware',
    'subagents',
  ];

  private readonly commands: readonly HarnessCommandSpec[] = [
    cmdSpec(
      '/status',
      'Status',
      'Show Antigravity workspace, model, and session status.',
      '--status',
      true,
    ),
    cmdSpec(
      '/usage',
      'Usage',
      'Inspect active Antigravity quota and rate-limit windows.',
      '--usage',
      true,
    ),
    cmdSpec(
      '/nano-banana',
      'Nano Banana',
      'Generate visual assets, sprites, textures, and concepts via Nano Banana.',
      '--nano-banana',
      true,
    ),
    cmdSpec(
      '/compact',
      'Compact',
      'Compact conversation context window for long-running sessions.',
      '--compact',
      true,
    ),
    cmdSpec(
      '/plan',
      'Plan',
      'Enter structured step-by-step planning mode before editing.',
      '--plan',
      true,
    ),
    cmdSpec(
      '/boost',
      'Boost',
      'Enable multi-perspective deep verification mode.',
      '--boost',
      true,
    ),
  ];

  getPersonalizedCommands(): readonly HarnessCommandSpec[] {
    return this.commands;
  }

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
  readonly provider: CliProviderId = 'ClaudeCode';
  readonly className: string = 'ClaudeCodeHarness';
  readonly displayName: string = 'Claude Code';
  readonly binaryName: string = 'claude';
  readonly defaultModel: string = 'claude-opus-4-6';
  readonly capabilities: readonly string[] = [
    'raw-cli',
    'slash-commands',
    'mcp',
    'worktree-aware',
  ];

  private readonly commands: readonly HarnessCommandSpec[] = [
    cmdSpec(
      '/status',
      'Status',
      'Show Claude Code account, model, and workspace status.',
      '--status',
      true,
    ),
    cmdSpec(
      '/usage',
      'Usage',
      'Inspect active Claude Code subscription usage windows.',
      '--usage',
      true,
    ),
    cmdSpec(
      '/cost',
      'Cost',
      'Report token and API-equivalent cost breakdown for the session.',
      '--cost',
      true,
    ),
    cmdSpec(
      '/doctor',
      'Doctor',
      'Run Claude Code installation and MCP health diagnostics.',
      '--doctor',
      true,
    ),
    cmdSpec(
      '/compact',
      'Compact',
      'Summarize and compact active conversation history.',
      '--compact',
      true,
    ),
    cmdSpec(
      '/mcp',
      'MCP',
      'List connected Model Context Protocol servers and tools.',
      '--mcp',
      true,
    ),
  ];

  getPersonalizedCommands(): readonly HarnessCommandSpec[] {
    return this.commands;
  }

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
  readonly provider: CliProviderId = 'Codex';
  readonly className: string = 'CodexHarness';
  readonly displayName: string = 'Codex';
  readonly binaryName: string = 'codex';
  readonly defaultModel: string = 'gpt-5.4';
  readonly capabilities: readonly string[] = [
    'raw-cli',
    'slash-commands',
    'sandbox-exec',
    'worktree-aware',
  ];

  private readonly commands: readonly HarnessCommandSpec[] = [
    cmdSpec(
      '/status',
      'Status',
      'Show Codex model, sandbox mode, and workspace status.',
      'status',
      true,
    ),
    cmdSpec(
      '/usage',
      'Usage',
      'Inspect Codex subscription quota and rolling limits.',
      'usage',
      true,
    ),
    cmdSpec(
      '/diff',
      'Diff',
      'Inspect uncommitted git diff in the current worktree.',
      'diff',
      true,
    ),
    cmdSpec(
      '/approvals',
      'Approvals',
      'Review or change Codex command approval policy.',
      'approvals',
      true,
    ),
    cmdSpec(
      '/compact',
      'Compact',
      'Compact Codex conversation context.',
      'compact',
      true,
    ),
  ];

  getPersonalizedCommands(): readonly HarnessCommandSpec[] {
    return this.commands;
  }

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
  readonly provider: CliProviderId = 'Pi';
  readonly className: string = 'PiHarness';
  readonly displayName: string = 'Pi';
  readonly binaryName: string = 'pi';
  readonly defaultModel: string = 'pi-default';
  readonly capabilities: readonly string[] = [
    'raw-cli',
    'slash-commands',
    'minimal-agent',
  ];

  private readonly commands: readonly HarnessCommandSpec[] = [
    cmdSpec(
      '/status',
      'Status',
      'Show Pi agent session status and active model.',
      '--status',
      true,
    ),
    cmdSpec(
      '/usage',
      'Usage',
      'Inspect Pi token and provider usage.',
      '--usage',
      true,
    ),
    cmdSpec(
      '/model',
      'Model',
      'Inspect or switch active Pi model target.',
      '--model',
      true,
    ),
    cmdSpec(
      '/session',
      'Session',
      'Inspect Pi session metadata and persisted history.',
      '--session',
      true,
    ),
    cmdSpec(
      '/tree',
      'Tree',
      'Show Pi conversation branch tree.',
      '--tree',
      true,
    ),
  ];

  getPersonalizedCommands(): readonly HarnessCommandSpec[] {
    return this.commands;
  }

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
  readonly provider: CliProviderId = 'OpenCode';
  readonly className: string = 'OpenCodeHarness';
  readonly displayName: string = 'OpenCode';
  readonly binaryName: string = 'opencode';
  readonly defaultModel: string = 'qwen3.5-4b-agentic-coder-v4-mlx';
  readonly capabilities: readonly string[] = [
    'raw-cli',
    'slash-commands',
    'local-models',
    'sessions',
  ];

  private readonly commands: readonly HarnessCommandSpec[] = [
    cmdSpec(
      '/status',
      'Status',
      'Show OpenCode server, local model, and workspace status.',
      'status',
      true,
    ),
    cmdSpec(
      '/usage',
      'Usage',
      'Inspect OpenCode token and provider usage.',
      'usage',
      true,
    ),
    cmdSpec(
      '/models',
      'Models',
      'List configured OpenCode and local MLX/Ollama models.',
      'models',
      true,
    ),
    cmdSpec(
      '/sessions',
      'Sessions',
      'List OpenCode persisted sessions.',
      'sessions',
      true,
    ),
    cmdSpec(
      '/share',
      'Share',
      'Export OpenCode session transcript summary.',
      'share',
      false,
    ),
  ];

  getPersonalizedCommands(): readonly HarnessCommandSpec[] {
    return this.commands;
  }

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
  readonly provider: CliProviderId = 'Hermes';
  readonly className: string = 'HermesHarness';
  readonly displayName: string = 'Hermes';
  readonly binaryName: string = 'hermes';
  readonly defaultModel: string = 'hermes-default';
  readonly capabilities: readonly string[] = ['raw-cli', 'slash-commands'];

  private readonly commands: readonly HarnessCommandSpec[] = [
    cmdSpec(
      '/status',
      'Status',
      'Show Hermes CLI harness status.',
      '--status',
      true,
    ),
    cmdSpec(
      '/usage',
      'Usage',
      'Inspect Hermes token usage.',
      '--usage',
      true,
    ),
    cmdSpec(
      '/doctor',
      'Doctor',
      'Verify Hermes binary and environment health.',
      '--doctor',
      true,
    ),
  ];

  getPersonalizedCommands(): readonly HarnessCommandSpec[] {
    return this.commands;
  }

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

export function getHarnessClass(
  provider: CliProviderId,
): CliHarnessBackendInterface {
  switch (provider) {
    case 'Antigravity':
      return antigravityHarness;
    case 'ClaudeCode':
      return claudeCodeHarness;
    case 'Codex':
      return codexHarness;
    case 'Pi':
      return piHarness;
    case 'OpenCode':
      return openCodeHarness;
    case 'Hermes':
      return hermesHarness;
    default: {
      const unreachable: never = provider;
      throw new Error(`Unsupported CLI provider: ${String(unreachable)}`);
    }
  }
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
