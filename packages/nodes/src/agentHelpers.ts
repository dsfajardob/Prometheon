import type {
  AgentCategory,
  AgentProfile,
  AgentUiMetadata,
  CatalogModel,
  DetectedProvider,
  EffortId,
  ExecuteHarnessCommandResponse,
  HarnessClassDescriptor,
  HarnessCommandSpec,
  HarnessId,
  OutputKind,
} from '@prometheon/contracts';

const WINDOWS_DRIVE_PREFIX_RE: RegExp = /^[A-Za-z]:/;

export interface OutputKindBadgeStyle {
  readonly label: string;
  readonly className: string;
}

export function getDefaultProviderDisplayName(
  id: HarnessId,
  descriptors?: readonly HarnessClassDescriptor[],
): string {
  const matched = descriptors?.find((desc) => desc.provider === id);
  if (matched !== undefined && matched.display_name.trim().length > 0) {
    return matched.display_name;
  }
  return id;
}

export function getDefaultProviderBinaryName(
  id: HarnessId,
  providers?: readonly DetectedProvider[],
  descriptors?: readonly HarnessClassDescriptor[],
): string {
  const detected = providers?.find((provider) => provider.id === id);
  if (detected !== undefined && detected.binary_name.trim().length > 0) {
    return detected.binary_name;
  }
  const matched = descriptors?.find((desc) => desc.provider === id);
  if (matched !== undefined && matched.binary_name.trim().length > 0) {
    return matched.binary_name;
  }
  return id;
}

export function findDetectedProvider(
  providers: readonly DetectedProvider[],
  id: HarnessId,
): DetectedProvider | undefined {
  return providers.find((provider) => provider.id === id);
}

export function resolveProviderDisplayName(
  providers: readonly DetectedProvider[],
  id: HarnessId,
  descriptors?: readonly HarnessClassDescriptor[],
): string {
  const matched = findDetectedProvider(providers, id);
  if (matched !== undefined && matched.display_name.trim().length > 0) {
    return matched.display_name;
  }
  return getDefaultProviderDisplayName(id, descriptors);
}

export function isAgentCliMissing(
  agent: AgentProfile,
  providers: readonly DetectedProvider[],
): boolean {
  const runtime = agent.runtime;
  switch (runtime.runtime_kind) {
    case 'cli_harness': {
      if (providers.length === 0) {
        return false;
      }
      const matched = findDetectedProvider(providers, runtime.provider);
      return matched === undefined || !matched.installed;
    }
    case 'custom_program':
      return false;
    default:
      return runtime satisfies never;
  }
}

export function getAllProviderEntries(
  providers: readonly DetectedProvider[],
  descriptors?: readonly HarnessClassDescriptor[],
): readonly DetectedProvider[] {
  if (descriptors === undefined || descriptors.length === 0) {
    return providers;
  }
  const seen = new Set<string>(providers.map((item) => item.id));
  const merged: DetectedProvider[] = [...providers];
  for (const desc of descriptors) {
    if (!seen.has(desc.provider)) {
      seen.add(desc.provider);
      merged.push({
        id: desc.provider,
        display_name:
          desc.display_name.trim().length > 0 ? desc.display_name : desc.provider,
        binary_name:
          desc.binary_name.trim().length > 0 ? desc.binary_name : desc.provider,
        installed: false,
        version: null,
        resolved_path: null,
        catalog_models: [],
      });
    }
  }
  return merged;
}

export function getCatalogModelsForProvider(
  providers: readonly DetectedProvider[],
  providerId: HarnessId,
): readonly CatalogModel[] {
  const matched = findDetectedProvider(providers, providerId);
  return matched !== undefined ? matched.catalog_models : [];
}

export function getSupportedEffortsForModel(
  providers: readonly DetectedProvider[],
  providerId: HarnessId,
  modelId: string,
): readonly EffortId[] | null {
  const trimmed = modelId.trim();
  if (trimmed.length === 0) {
    return null;
  }
  const models = getCatalogModelsForProvider(providers, providerId);
  const catalogModel = models.find((model) => model.id === trimmed);
  if (catalogModel === undefined) {
    return null;
  }
  return catalogModel.supported_efforts;
}

export function getAvailableEffortsForProvider(
  providers: readonly DetectedProvider[],
  providerId: HarnessId,
  currentEffort?: EffortId | null,
): readonly EffortId[] {
  const seen = new Set<string>();
  const collected: EffortId[] = [];
  const pushUnique = (effort: EffortId): void => {
    const key = effort.toLowerCase();
    if (effort.trim().length > 0 && !seen.has(key)) {
      seen.add(key);
      collected.push(effort);
    }
  };

  for (const model of getCatalogModelsForProvider(providers, providerId)) {
    for (const effort of model.supported_efforts) {
      pushUnique(effort);
    }
  }
  for (const provider of providers) {
    for (const model of provider.catalog_models) {
      for (const effort of model.supported_efforts) {
        pushUnique(effort);
      }
    }
  }
  if (currentEffort !== undefined && currentEffort !== null) {
    pushUnique(currentEffort);
  }
  return collected;
}

export function matchSupportedEffort(
  supported: readonly EffortId[],
  effort: EffortId | null | undefined,
): EffortId | null {
  if (effort === undefined || effort === null || effort.trim().length === 0) {
    return null;
  }
  const exact = supported.find((item) => item === effort);
  if (exact !== undefined) {
    return exact;
  }
  const lower = effort.trim().toLowerCase();
  return supported.find((item) => item.toLowerCase() === lower) ?? null;
}

export function getOutputKindBadgeStyle(
  kind: OutputKind,
): OutputKindBadgeStyle {
  switch (kind) {
    case 'Any':
      return {
        label: 'Any',
        className: 'border-border bg-secondary text-secondary-foreground',
      };
    case 'Text':
      return {
        label: 'Text',
        className:
          'border-status-running/35 bg-status-running/10 text-status-running',
      };
    case 'Code':
      return {
        label: 'Code',
        className:
          'border-status-running/40 bg-status-running/12 text-status-running',
      };
    case 'Data':
      return {
        label: 'Data',
        className:
          'border-status-accent/40 bg-status-accent/12 text-status-accent',
      };
    case 'Verdict':
      return {
        label: 'Verdict',
        className:
          'border-status-success/40 bg-status-success/12 text-status-success',
      };
    case 'Asset':
      return {
        label: 'Asset',
        className:
          'border-status-warning/40 bg-status-warning/12 text-status-warning',
      };
    case 'Cards':
      return {
        label: 'Cards',
        className: 'border-primary/40 bg-primary/12 text-primary',
      };
    default:
      return kind satisfies never;
  }
}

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

export interface AgentCategoryMeta {
  readonly id: AgentCategory;
  readonly label: string;
  readonly shortIcon: string;
  readonly displayBadge: string;
  readonly description: string;
  readonly badgeClassName: string;
}

const CATEGORY_META_MAP: Readonly<Record<AgentCategory, AgentCategoryMeta>> = {
  None: {
    id: 'None',
    label: 'None',
    shortIcon: '',
    displayBadge: 'None',
    description: 'Uncategorized agent without a specific library group.',
    badgeClassName: 'border-border bg-secondary text-secondary-foreground',
  },
  Cli: {
    id: 'Cli',
    label: 'CLI',
    shortIcon: '>_',
    displayBadge: '>_ CLI',
    description:
      'Raw coding CLI with its own built-in behavior and no custom prompt.',
    badgeClassName:
      'border-status-running/35 bg-status-running/10 text-status-running',
  },
  Dev: {
    id: 'Dev',
    label: 'Dev',
    shortIcon: '</>',
    displayBadge: '</> Dev',
    description:
      'Software engineering, architecture, and implementation agents.',
    badgeClassName: 'border-primary/35 bg-primary/10 text-primary',
  },
  Artist: {
    id: 'Artist',
    label: 'Artist',
    shortIcon: '🎨',
    displayBadge: '🎨 Artist',
    description:
      'Visual assets, 3D models, shaders, UI illustration, and media creation.',
    badgeClassName:
      'border-status-error/35 bg-status-error/10 text-status-error',
  },
  Product: {
    id: 'Product',
    label: 'Product',
    shortIcon: '📋',
    displayBadge: '📋 Product',
    description:
      'Product specs, requirements, roadmaps, and acceptance criteria.',
    badgeClassName:
      'border-status-accent/35 bg-status-accent/10 text-status-accent',
  },
  Qa: {
    id: 'Qa',
    label: 'QA',
    shortIcon: '🛡',
    displayBadge: '🛡 QA',
    description: 'Testing, verification, code review, and quality verdicts.',
    badgeClassName:
      'border-status-success/35 bg-status-success/10 text-status-success',
  },
  Research: {
    id: 'Research',
    label: 'Research',
    shortIcon: '🔍',
    displayBadge: '🔍 Research',
    description: 'Codebase exploration, technical spikes, and synthesis.',
    badgeClassName:
      'border-status-warning/35 bg-status-warning/10 text-status-warning',
  },
  Writer: {
    id: 'Writer',
    label: 'Writer',
    shortIcon: '✍',
    displayBadge: '✍ Writer',
    description: 'Documentation, changelogs, and technical writing.',
    badgeClassName:
      'border-status-running/35 bg-status-running/10 text-status-running',
  },
};

export const AGENT_CATEGORIES_META: readonly AgentCategoryMeta[] = [
  CATEGORY_META_MAP.None,
  CATEGORY_META_MAP.Cli,
  CATEGORY_META_MAP.Dev,
  CATEGORY_META_MAP.Artist,
  CATEGORY_META_MAP.Product,
  CATEGORY_META_MAP.Qa,
  CATEGORY_META_MAP.Research,
  CATEGORY_META_MAP.Writer,
];

export function getAgentCategoryMeta(
  category: AgentCategory,
): AgentCategoryMeta {
  switch (category) {
    case 'None':
      return CATEGORY_META_MAP.None;
    case 'Cli':
      return CATEGORY_META_MAP.Cli;
    case 'Dev':
      return CATEGORY_META_MAP.Dev;
    case 'Artist':
      return CATEGORY_META_MAP.Artist;
    case 'Product':
      return CATEGORY_META_MAP.Product;
    case 'Qa':
      return CATEGORY_META_MAP.Qa;
    case 'Research':
      return CATEGORY_META_MAP.Research;
    case 'Writer':
      return CATEGORY_META_MAP.Writer;
    default:
      return category satisfies never;
  }
}

export const AGENT_ICON_GLYPHS: readonly string[] = [
  '*',
  '⬡',
  '>_',
  'π',
  '❖',
  '◈',
  '✦',
  '⚙',
];

export interface AgentIconColorMeta {
  readonly id: string;
  readonly label: string;
  readonly boxClassName: string;
  readonly swatchClassName: string;
}

export const AGENT_ICON_COLORS: readonly AgentIconColorMeta[] = [
  {
    id: 'rose',
    label: 'Rose',
    boxClassName:
      'border-status-error/35 bg-status-error/14 text-status-error',
    swatchClassName: 'bg-status-error',
  },
  {
    id: 'emerald',
    label: 'Emerald',
    boxClassName:
      'border-status-success/35 bg-status-success/14 text-status-success',
    swatchClassName: 'bg-status-success',
  },
  {
    id: 'sky',
    label: 'Sky',
    boxClassName:
      'border-status-running/35 bg-status-running/14 text-status-running',
    swatchClassName: 'bg-status-running',
  },
  {
    id: 'indigo',
    label: 'Indigo',
    boxClassName: 'border-primary/35 bg-primary/14 text-primary',
    swatchClassName: 'bg-primary',
  },
  {
    id: 'violet',
    label: 'Violet',
    boxClassName:
      'border-status-accent/35 bg-status-accent/14 text-status-accent',
    swatchClassName: 'bg-status-accent',
  },
  {
    id: 'amber',
    label: 'Amber',
    boxClassName:
      'border-status-warning/35 bg-status-warning/14 text-status-warning',
    swatchClassName: 'bg-status-warning',
  },
  {
    id: 'zinc',
    label: 'Carbon',
    boxClassName: 'border-border bg-secondary text-secondary-foreground',
    swatchClassName: 'bg-status-idle',
  },
];

export function getAgentIconColorMeta(
  colorId: string | null | undefined,
): AgentIconColorMeta {
  const matched = AGENT_ICON_COLORS.find((item) => item.id === colorId);
  if (matched !== undefined) {
    return matched;
  }
  return {
    id: 'rose',
    label: 'Rose',
    boxClassName:
      'border-status-error/35 bg-status-error/14 text-status-error',
    swatchClassName: 'bg-status-error',
  };
}

export function createDefaultAgentUiMetadata(): AgentUiMetadata {
  return {
    category: 'None',
    archived: false,
    icon_glyph: null,
    icon_color: null,
    brain_write: false,
    stop_on_repeat: true,
    fallback_models: [],
    fallback_when_judging: false,
    quota_windows: [],
  };
}

export function parseCliProviderId(raw: string): HarnessId {
  return raw.trim();
}

export function parseEffortLevel(raw: string): EffortId | null {
  const trimmed = raw.trim();
  return trimmed.length > 0 ? trimmed : null;
}

export interface AgentBuilderPreset {
  readonly id: string;
  readonly label: string;
  readonly name: string;
  readonly role: string;
  readonly category: AgentCategory;
  readonly iconGlyph: string;
  readonly iconColor: string;
  readonly systemPrompt: string;
  readonly mainPrompt: string;
  readonly outputKind: OutputKind;
  readonly tools: {
    readonly read: boolean;
    readonly edit: boolean;
    readonly shell: boolean;
    readonly web: boolean;
  };
}

export const AGENT_BUILDER_PRESETS: readonly AgentBuilderPreset[] = [
  {
    id: 'raw-cli',
    label: 'Raw CLI',
    name: 'Raw CLI',
    role: 'Raw coding CLI with its default behavior and no custom prompt',
    category: 'Cli',
    iconGlyph: '>_',
    iconColor: 'sky',
    systemPrompt: '',
    mainPrompt: '',
    outputKind: 'Code',
    tools: { read: true, edit: true, shell: true, web: true },
  },
  {
    id: 'architect',
    label: 'Architect',
    name: 'Architect',
    role: 'Designs system architecture, module boundaries, data model, and API contracts',
    category: 'Dev',
    iconGlyph: '❖',
    iconColor: 'violet',
    systemPrompt:
      'You are a Principal Systems Architect. Define strict types, module boundaries, and clear contracts before implementation.',
    mainPrompt:
      'Review {{requirement}} and produce an architectural specification in {{workspace_path}}.',
    outputKind: 'Text',
    tools: { read: true, edit: true, shell: false, web: false },
  },
  {
    id: 'backend-dev',
    label: 'Backend Dev',
    name: 'Backend Dev',
    role: 'Implements server endpoints, business logic, persistence, and backend tests',
    category: 'Dev',
    iconGlyph: '⚙',
    iconColor: 'rose',
    systemPrompt:
      'You are a Senior Backend Engineer. Write strictly typed, deterministic, thoroughly tested server code.',
    mainPrompt:
      'Implement {{card.title}}: {{card.brief}}\n\nAcceptance criteria:\n{{card.acceptance_criteria}}',
    outputKind: 'Code',
    tools: { read: true, edit: true, shell: true, web: false },
  },
  {
    id: 'frontend-dev',
    label: 'Frontend Dev',
    name: 'Frontend Dev',
    role: 'Builds accessible React 19 + TypeScript UI components and interaction tests',
    category: 'Dev',
    iconGlyph: '◈',
    iconColor: 'indigo',
    systemPrompt:
      'You are a Senior Frontend Engineer. Build sober, accessible, strictly typed React components.',
    mainPrompt:
      'Implement the UI changes for {{card.title}} inside {{workspace_path}}:\n{{card.brief}}',
    outputKind: 'Code',
    tools: { read: true, edit: true, shell: true, web: false },
  },
  {
    id: 'pm',
    label: 'PM',
    name: 'Product Manager',
    role: 'Translates user goals into crisp specs, tasks, and acceptance criteria',
    category: 'Product',
    iconGlyph: '✦',
    iconColor: 'violet',
    systemPrompt:
      'You are a Product Manager. Write clear, actionable specifications with unambiguous acceptance criteria.',
    mainPrompt:
      'Draft the product specification for {{brief}} and save artifacts as needed.',
    outputKind: 'Text',
    tools: { read: true, edit: true, shell: false, web: true },
  },
  {
    id: 'qa-reviewer',
    label: 'QA Reviewer',
    name: 'QA Reviewer',
    role: 'Verifies implementations against specs, runs test suites, and emits verdicts',
    category: 'Qa',
    iconGlyph: '⬡',
    iconColor: 'emerald',
    systemPrompt:
      'You are a strict QA Reviewer. Verify all acceptance criteria, edge cases, and tests before approving.',
    mainPrompt:
      'Audit {{card.title}} in {{workspace_path}} (iteration {{iteration}}/{{max_iterations}}) against:\n{{card.acceptance_criteria}}',
    outputKind: 'Verdict',
    tools: { read: true, edit: false, shell: true, web: false },
  },
  {
    id: 'artist',
    label: 'Artist',
    name: 'Artist',
    role: 'Generates visual assets, icons, illustrations, and 3D models',
    category: 'Artist',
    iconGlyph: '*',
    iconColor: 'rose',
    systemPrompt:
      'You are a Creative Technical Artist. Produce clean, cohesive visual assets matching project style.',
    mainPrompt:
      'Create the requested visual deliverables for {{brief}} in {{workspace_path}}.',
    outputKind: 'Asset',
    tools: { read: true, edit: true, shell: false, web: true },
  },
];

export function getHarnessClassNameForProvider(
  provider: HarnessId,
  descriptors?: readonly HarnessClassDescriptor[],
): string {
  const matched = descriptors?.find((desc) => desc.provider === provider);
  if (matched !== undefined && matched.class_name.trim().length > 0) {
    return matched.class_name;
  }
  return provider;
}

export function buildPreviewAgentConfigJson(
  agent: AgentProfile,
  providers?: readonly DetectedProvider[],
  descriptors?: readonly HarnessClassDescriptor[],
): string {
  const uiMeta = agent.ui_meta ?? null;
  const backingKind = uiMeta?.backing_kind ?? 'ConfigFile';
  const runtime = agent.runtime;

  if (runtime.runtime_kind === 'cli_harness') {
    const harnessClass =
      uiMeta?.harness_class?.trim() ||
      getHarnessClassNameForProvider(runtime.provider, descriptors);
    const binaryName = getDefaultProviderBinaryName(
      runtime.provider,
      providers,
      descriptors,
    );
    const capabilities = uiMeta?.capabilities ?? [];

    if (backingKind === 'CliHarnessClass') {
      return JSON.stringify(
        {
          backing_kind: 'CliHarnessClass',
          harness_class: harnessClass,
          provider: runtime.provider,
          binary_name: binaryName,
          model: runtime.model,
          effort: runtime.effort ?? null,
          output_contract: agent.output_contract,
          capabilities,
        },
        null,
        2,
      );
    }

    return JSON.stringify(
      {
        schema_version: 1,
        agent_id: agent.id,
        name: agent.name,
        role: agent.role,
        backing_kind: 'ConfigFile',
        config_file_path:
          uiMeta?.config_file_path ?? `agents/${agent.id}.json`,
        harness_class: harnessClass,
        provider: runtime.provider,
        model: runtime.model,
        effort: runtime.effort ?? null,
        output_contract: agent.output_contract,
        prompts: {
          system_prompt: runtime.system_prompt,
          main_prompt: runtime.main_prompt,
        },
        tools: runtime.tools,
        fallback_models: uiMeta?.fallback_models ?? [],
        fallback_when_judging: uiMeta?.fallback_when_judging ?? false,
        capabilities,
        budgets: agent.budgets,
      },
      null,
      2,
    );
  }

  return JSON.stringify(
    {
      schema_version: 1,
      agent_id: agent.id,
      name: agent.name,
      role: agent.role,
      backing_kind: backingKind,
      harness_class: uiMeta?.harness_class ?? 'CodedWorkerHarness',
      runtime,
      output_contract: agent.output_contract,
      fallback_models: uiMeta?.fallback_models ?? [],
      capabilities: uiMeta?.capabilities ?? [],
      budgets: agent.budgets,
    },
    null,
    2,
  );
}

export function runFallbackHarnessCommand(
  agent: AgentProfile,
  command: string,
  commands: readonly HarnessCommandSpec[] = [],
  providers?: readonly DetectedProvider[],
  descriptors?: readonly HarnessClassDescriptor[],
): ExecuteHarnessCommandResponse {
  const provider: HarnessId =
    agent.runtime.runtime_kind === 'cli_harness'
      ? agent.runtime.provider
      : (descriptors?.[0]?.provider ?? providers?.[0]?.id ?? 'custom');
  const harnessClass =
    agent.ui_meta?.harness_class?.trim() ||
    getHarnessClassNameForProvider(provider, descriptors);
  const binaryName = getDefaultProviderBinaryName(
    provider,
    providers,
    descriptors,
  );
  const matched = commands.find((item) => item.command === command);
  const invokedCli =
    matched !== undefined
      ? matched.cli_args_preview === binaryName ||
        matched.cli_args_preview.startsWith(`${binaryName} `)
        ? matched.cli_args_preview
        : `${binaryName} ${matched.cli_args_preview}`
      : `${binaryName} ${command}`;

  const detailLine =
    matched !== undefined
      ? `${matched.label}: ${matched.description}`
      : `Executed ${command} against ${harnessClass} (${binaryName}).`;

  return {
    agent_id: agent.id,
    provider,
    harness_class: harnessClass,
    command,
    invoked_cli: invokedCli,
    live_host_output: false,
    exit_code: 0,
    stdout: `[local preview] ${invokedCli}\n${detailLine}`,
    executed_at_utc_ms: agent.updated_at_utc_ms,
  };
}
