import { ALL_CLI_PROVIDER_IDS } from '@prometheon/contracts';
import type {
  AgentProfile,
  CatalogModel,
  CliProviderId,
  DetectedProvider,
  EffortLevel,
  OutputKind,
} from '@prometheon/contracts';

const WINDOWS_DRIVE_PREFIX_RE: RegExp = /^[A-Za-z]:/;

export interface OutputKindBadgeStyle {
  readonly label: string;
  readonly className: string;
}

export function getDefaultProviderDisplayName(id: CliProviderId): string {
  switch (id) {
    case 'ClaudeCode':
      return 'Claude Code';
    case 'Codex':
      return 'Codex';
    case 'Antigravity':
      return 'Antigravity';
    case 'Pi':
      return 'Pi';
    case 'Hermes':
      return 'Hermes';
    case 'OpenCode':
      return 'OpenCode';
    default:
      return id satisfies never;
  }
}

export function getDefaultProviderBinaryName(id: CliProviderId): string {
  switch (id) {
    case 'ClaudeCode':
      return 'claude';
    case 'Codex':
      return 'codex';
    case 'Antigravity':
      return 'agy';
    case 'Pi':
      return 'pi';
    case 'Hermes':
      return 'hermes';
    case 'OpenCode':
      return 'opencode';
    default:
      return id satisfies never;
  }
}

export function findDetectedProvider(
  providers: readonly DetectedProvider[],
  id: CliProviderId,
): DetectedProvider | undefined {
  return providers.find((provider) => provider.id === id);
}

export function resolveProviderDisplayName(
  providers: readonly DetectedProvider[],
  id: CliProviderId,
): string {
  const matched = findDetectedProvider(providers, id);
  if (matched !== undefined && matched.display_name.trim().length > 0) {
    return matched.display_name;
  }
  return getDefaultProviderDisplayName(id);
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
): readonly DetectedProvider[] {
  return ALL_CLI_PROVIDER_IDS.map((id) => {
    const existing = findDetectedProvider(providers, id);
    if (existing !== undefined) {
      return existing;
    }
    return {
      id,
      display_name: getDefaultProviderDisplayName(id),
      binary_name: getDefaultProviderBinaryName(id),
      installed: false,
      version: null,
      resolved_path: null,
      catalog_models: [],
    };
  });
}

export function getCatalogModelsForProvider(
  providers: readonly DetectedProvider[],
  providerId: CliProviderId,
): readonly CatalogModel[] {
  const matched = findDetectedProvider(providers, providerId);
  return matched !== undefined ? matched.catalog_models : [];
}

export function getSupportedEffortsForModel(
  providers: readonly DetectedProvider[],
  providerId: CliProviderId,
  modelId: string,
): readonly EffortLevel[] | null {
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

export function getOutputKindBadgeStyle(
  kind: OutputKind,
): OutputKindBadgeStyle {
  switch (kind) {
    case 'Text':
      return {
        label: 'Text',
        className: 'border-sky-500/40 bg-sky-500/10 text-sky-300',
      };
    case 'Code':
      return {
        label: 'Code',
        className: 'border-cyan-500/40 bg-cyan-500/10 text-cyan-300',
      };
    case 'Data':
      return {
        label: 'Data',
        className: 'border-violet-500/40 bg-violet-500/10 text-violet-300',
      };
    case 'Verdict':
      return {
        label: 'Verdict',
        className: 'border-emerald-500/40 bg-emerald-500/10 text-emerald-300',
      };
    case 'Asset':
      return {
        label: 'Asset',
        className: 'border-amber-500/40 bg-amber-500/10 text-amber-300',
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
