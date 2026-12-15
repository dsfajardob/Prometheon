import type {
  AgentCategory,
  AgentProfile,
  AgentUiMetadata,
  DetectedProvider,
  EffortId,
  HarnessCommandSpec,
  HarnessDescriptor,
  HarnessId,
  HarnessModelDef,
  HarnessOverview,
  OutputKind,
} from '@prometheon/contracts';

const WINDOWS_DRIVE_PREFIX_RE: RegExp = /^[A-Za-z]:/;

export interface OutputKindBadgeStyle {
  readonly label: string;
  readonly className: string;
}

export type HarnessSource = HarnessOverview | DetectedProvider;

export interface HarnessModelOption {
  readonly id: string;
  readonly label: string;
  readonly efforts: readonly EffortId[];
}

function isHarnessOverview(entry: HarnessSource): entry is HarnessOverview {
  return 'descriptor' in entry;
}

function findHarnessEntry(
  entries: readonly HarnessSource[],
  id: HarnessId,
): HarnessSource | undefined {
  return entries.find((entry) =>
    isHarnessOverview(entry)
      ? entry.descriptor.harness_id === id
      : entry.id === id,
  );
}

export function findHarnessOverview(
  harnesses: readonly HarnessOverview[],
  id: HarnessId,
): HarnessOverview | undefined {
  return harnesses.find((entry) => entry.descriptor.harness_id === id);
}

export function getDefaultProviderDisplayName(
  id: HarnessId,
  harnesses?: readonly HarnessOverview[],
): string {
  const matched =
    harnesses !== undefined ? findHarnessOverview(harnesses, id) : undefined;
  return matched !== undefined && matched.descriptor.display_name.trim().length > 0
    ? matched.descriptor.display_name
    : id;
}

export function getDefaultProviderBinaryName(
  id: HarnessId,
  harnesses?: readonly HarnessOverview[],
): string {
  const matched =
    harnesses !== undefined ? findHarnessOverview(harnesses, id) : undefined;
  return matched !== undefined && matched.descriptor.binary_name.trim().length > 0
    ? matched.descriptor.binary_name
    : id;
}

export function pickDefaultHarnessModel(
  descriptor: HarnessDescriptor,
): HarnessModelDef | undefined {
  const defaultId = descriptor.default_model?.trim();
  if (defaultId !== undefined && defaultId.length > 0) {
    const matched = descriptor.models.find((model) => model.id === defaultId);
    if (matched !== undefined) {
      return matched;
    }
  }
  return descriptor.models[0];
}

export function resolveProviderDisplayName(
  entries: readonly HarnessSource[],
  id: HarnessId,
): string {
  const matched = findHarnessEntry(entries, id);
  if (matched === undefined) {
    return id;
  }
  const name = isHarnessOverview(matched)
    ? matched.descriptor.display_name
    : matched.display_name;
  return name.trim().length > 0 ? name : id;
}

export function isAgentCliMissing(
  agent: AgentProfile,
  entries: readonly HarnessSource[],
): boolean {
  const runtime = agent.runtime;
  switch (runtime.runtime_kind) {
    case 'cli_harness': {
      if (entries.length === 0) {
        return false;
      }
      const matched = findHarnessEntry(entries, runtime.provider);
      if (matched === undefined) {
        return true;
      }
      return isHarnessOverview(matched)
        ? !matched.detection.installed
        : !matched.installed;
    }
    case 'custom_program':
      return false;
    default:
      return runtime satisfies never;
  }
}

export function getCatalogModelsForProvider(
  entries: readonly HarnessSource[],
  providerId: HarnessId,
): readonly HarnessModelOption[] {
  const matched = findHarnessEntry(entries, providerId);
  if (matched === undefined) {
    return [];
  }
  if (isHarnessOverview(matched)) {
    return matched.descriptor.models;
  }
  return matched.catalog_models.map((model) => ({
    id: model.id,
    label: model.label,
    efforts: model.supported_efforts,
  }));
}

export function getSupportedEffortsForModel(
  entries: readonly HarnessSource[],
  providerId: HarnessId,
  modelId: string,
): readonly EffortId[] | null {
  const trimmed = modelId.trim();
  if (trimmed.length === 0) {
    return null;
  }
  const catalogModel = getCatalogModelsForProvider(entries, providerId).find(
    (model) => model.id === trimmed,
  );
  return catalogModel !== undefined ? catalogModel.efforts : null;
}

export function formatEffortLabel(effort: EffortId): string {
  return effort.length > 0
    ? `${effort.charAt(0).toUpperCase()}${effort.slice(1)}`
    : effort;
}

export function getAvailableEffortsForProvider(
  entries: readonly HarnessSource[],
  providerId: HarnessId,
  currentEffort?: EffortId | null,
): readonly EffortId[] {
  const seen = new Set<EffortId>();
  const collected: EffortId[] = [];
  const pushUnique = (effort: EffortId): void => {
    if (effort.trim().length > 0 && !seen.has(effort)) {
      seen.add(effort);
      collected.push(effort);
    }
  };

  for (const model of getCatalogModelsForProvider(entries, providerId)) {
    for (const effort of model.efforts) {
      pushUnique(effort);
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
  const lower = effort.trim().toLowerCase();
  return (
    supported.find((item) => item === effort) ??
    supported.find((item) => item.toLowerCase() === lower) ??
    null
  );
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

export function parseHarnessId(raw: string): HarnessId {
  return raw.trim();
}

export function parseEffortId(raw: string): EffortId | null {
  const trimmed = raw.trim();
  return trimmed.length > 0 ? trimmed : null;
}

export function getHarnessClassNameForProvider(
  provider: HarnessId,
  harnesses?: readonly HarnessOverview[],
): string {
  const matched =
    harnesses !== undefined ? findHarnessOverview(harnesses, provider) : undefined;
  if (matched !== undefined && matched.descriptor.harness_class.trim().length > 0) {
    return matched.descriptor.harness_class;
  }
  return provider;
}

export function buildPreviewAgentConfigJson(
  agent: AgentProfile,
  harnesses?: readonly HarnessOverview[],
): string {
  const uiMeta = agent.ui_meta ?? null;
  const backingKind = uiMeta?.backing_kind ?? 'ConfigFile';
  const runtime = agent.runtime;

  if (runtime.runtime_kind === 'cli_harness') {
    const harnessClass =
      uiMeta?.harness_class?.trim() ||
      getHarnessClassNameForProvider(runtime.provider, harnesses);
    const binaryName = getDefaultProviderBinaryName(runtime.provider, harnesses);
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

export function isRunnableHarnessCommand(spec: HarnessCommandSpec): boolean {
  return spec.args !== undefined && spec.args !== null;
}
