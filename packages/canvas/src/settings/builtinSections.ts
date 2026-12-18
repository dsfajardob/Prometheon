import type { SettingsSearchEntry, SettingsSectionPlugin } from '@prometheon/contracts';

/** The rows of Runtime and limits the search finds; each id names one panel of the section. */
export const RUNTIME_LIMITS_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'general', label: 'After a restart', keywords: ['restart', 'resume', 'paused', 'interrupted sessions'] },
  { id: 'runtime', label: 'Runtime defaults', keywords: ['orchestrator', 'harness', 'cli', 'workspace root', 'folder', 'parallel cards'] },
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

/** The built-in Settings sections; each section task adds its entry here. */
export const BUILTIN_SETTINGS_SECTION_PLUGINS: readonly SettingsSectionPlugin[] = [
  runtimeLimitsSectionPlugin,
];
