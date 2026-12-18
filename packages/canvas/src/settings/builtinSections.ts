import type { SettingsSearchEntry, SettingsSectionPlugin } from '@prometheon/contracts';

/** The rows of Runtime and limits the search finds; each id names one panel of the section. */
export const RUNTIME_LIMITS_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'general', label: 'After a restart', keywords: ['restart', 'resume', 'paused', 'interrupted sessions'] },
  { id: 'runtime', label: 'Default workspace root', keywords: ['workspace root', 'folder'] },
  { id: 'models', label: 'Models', keywords: ['model list', 'catalog', 'labels', 'refresh'] },
  { id: 'local-models', label: 'Local model server', keywords: ['local', 'server', 'address', 'url', 'openai-compatible'] },
  { id: 'stall-guard', label: 'Stall guard', keywords: ['stall', 'warn', 'stop', 'minutes', 'quiet', 'limits'] },
];

export const runtimeLimitsSectionPlugin: SettingsSectionPlugin = {
  id: 'runtime',
  label: 'Runtime and limits',
  order: 60,
  loadComponent: () => import('./RuntimeLimitsSection'),
  isAvailable: (context) => context.hasDaemon,
  searchEntries: () => RUNTIME_LIMITS_SEARCH_ENTRIES,
};

/** The rows of Defaults the search finds; model and effort focus the Default CLI row they sit in. */
export const DEFAULTS_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'default-cli', label: 'Default CLI', keywords: ['cli', 'harness', 'orchestrator', 'builder', 'new agents', 'templates', 'installed'] },
  { id: 'default-model', label: 'Default model', keywords: ['model', 'cli'] },
  { id: 'default-effort', label: 'Default effort', keywords: ['effort', 'reasoning', 'thinking'] },
  { id: 'auto-decide', label: 'Auto-decide', keywords: ['yolo', 'auto', 'approve', 'new sessions'] },
  { id: 'cards-at-once', label: 'Cards at once', keywords: ['parallel', 'cards', 'concurrency', 'new sessions'] },
];

export const defaultsSectionPlugin: SettingsSectionPlugin = {
  id: 'defaults',
  label: 'Defaults',
  order: 20,
  loadComponent: () => import('./DefaultsSection'),
  isAvailable: (context) => context.hasDaemon,
  searchEntries: () => DEFAULTS_SEARCH_ENTRIES,
};

/** The built-in Settings sections; each section task adds its entry here. */
export const BUILTIN_SETTINGS_SECTION_PLUGINS: readonly SettingsSectionPlugin[] = [
  defaultsSectionPlugin,
  runtimeLimitsSectionPlugin,
];
