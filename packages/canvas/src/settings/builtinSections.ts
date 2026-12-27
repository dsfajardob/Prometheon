import type { SettingsSearchEntry, SettingsSectionPlugin } from '@prometheon/contracts';
import { usePluginsStore } from '@prometheon/domain';
import type { PluginsApiClient } from '@prometheon/domain';

/** The rows of Runtime and limits the search finds; each id names one panel of the section. */
export const RUNTIME_LIMITS_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'general', label: 'After a restart', keywords: ['restart', 'resume', 'paused', 'interrupted sessions'] },
  { id: 'kept-rounds', label: 'Rounds kept in full', keywords: ['rounds', 'kept', 'repeat', 'history', 'old rounds'] },
  { id: 'models', label: 'Models', keywords: ['model list', 'catalog', 'labels', 'refresh'] },
  { id: 'local-models', label: 'Local model server', keywords: ['local', 'server', 'address', 'url', 'openai-compatible'] },
  { id: 'stall-guard', label: 'Stall guard', keywords: ['stall', 'warn', 'stop', 'minutes', 'quiet', 'limits'] },
  { id: 'platform', label: 'This computer', keywords: ['keep awake', 'sleep', 'operating system', 'notifications', 'data folder', 'open', 'platform'] },
];

export const runtimeLimitsSectionPlugin: SettingsSectionPlugin = {
  id: 'runtime',
  label: 'Runtime and limits',
  order: 60,
  loadComponent: () => import('./RuntimeLimitsSection'),
  isAvailable: (context) => context.hasDaemon,
  searchEntries: () => RUNTIME_LIMITS_SEARCH_ENTRIES,
};

/** The rows of Plans and prices the search finds. */
export const PLANS_PRICES_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'plan-prices', label: 'Plan prices', keywords: ['plan', 'subscription', 'monthly', 'price', 'cost'] },
  { id: 'plan-worth', label: 'What your plans were worth', keywords: ['plan', 'worth', 'api-equivalent', 'month', 'value'] },
  { id: 'model-prices', label: 'Model prices', keywords: ['model', 'price', 'tokens', 'per million', 'rates', 'cost'] },
  { id: 'cost-limits', label: 'Limits', keywords: ['cost', 'limit', 'ceiling', 'billed', 'artifact', 'size', 'mb'] },
];

export const plansPricesSectionPlugin: SettingsSectionPlugin = {
  id: 'plans',
  label: 'Plans and prices',
  order: 65,
  // The prices moved to the Plans page; Settings keeps a link (METER-04).
  loadComponent: () => import('./PlansLinkSection'),
  isAvailable: (context) => context.hasDaemon,
  searchEntries: () => PLANS_PRICES_SEARCH_ENTRIES,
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

/** The rows of Orchestrator the search finds: who answers a session's plain chat messages. */
export const ORCHESTRATOR_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'orchestrator-agent', label: 'Agent', keywords: ['orchestrator', 'coordinator', 'chat', 'answers', 'messages', 'commands'] },
  { id: 'orchestrator-cli', label: 'CLI', keywords: ['orchestrator', 'coordinator', 'chat', 'harness'] },
  { id: 'orchestrator-model', label: 'Model', keywords: ['orchestrator', 'coordinator', 'chat', 'model'] },
  { id: 'orchestrator-effort', label: 'Effort', keywords: ['orchestrator', 'coordinator', 'chat', 'effort', 'reasoning'] },
  { id: 'orchestrator-fallbacks', label: 'Fallbacks', keywords: ['orchestrator', 'coordinator', 'chat', 'fallback', 'quota', 'limit'] },
];

export const orchestratorSectionPlugin: SettingsSectionPlugin = {
  id: 'orchestrator',
  label: 'Orchestrator',
  order: 25,
  loadComponent: () => import('./OrchestratorSection'),
  isAvailable: (context) => context.hasDaemon,
  searchEntries: () => ORCHESTRATOR_SEARCH_ENTRIES,
};

/** The rows of Personal the search finds. */
export const PERSONAL_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'display-name', label: 'Display name', keywords: ['name', 'profile', 'author', 'you'] },
  { id: 'time-format', label: 'Time format', keywords: ['time', 'clock', '12-hour', '24-hour'] },
  { id: 'date-format', label: 'Date format', keywords: ['date', 'day', 'month', 'iso'] },
  { id: 'start-screen', label: 'Start screen', keywords: ['start', 'open', 'home', 'first screen'] },
  { id: 'ask-duplicate_flow', label: 'Ask before duplicating a flow', keywords: ['confirm', 'ask', 'duplicate', 'copy'] },
  { id: 'ask-delete_flow', label: 'Ask before deleting a flow', keywords: ['confirm', 'ask', 'delete', 'remove', 'undo'] },
  { id: 'ask-delete_nodes', label: 'Ask before deleting nodes', keywords: ['confirm', 'ask', 'delete', 'nodes', 'canvas', 'undo'] },
];

export const personalSectionPlugin: SettingsSectionPlugin = {
  id: 'personal',
  label: 'Personal',
  order: 10,
  loadComponent: () => import('./PersonalSection'),
  isAvailable: (context) => context.hasDaemon,
  searchEntries: () => PERSONAL_SEARCH_ENTRIES,
};

/** The rows of Appearance the search finds. */
export const APPEARANCE_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'theme', label: 'Theme', keywords: ['dark', 'light', 'color', 'mode'] },
  { id: 'density', label: 'Density', keywords: ['compact', 'comfortable', 'spacing'] },
  { id: 'motion', label: 'Motion', keywords: ['animation', 'reduced motion', 'reduce'] },
];

export const appearanceSectionPlugin: SettingsSectionPlugin = {
  id: 'appearance',
  label: 'Appearance',
  order: 30,
  loadComponent: () => import('./AppearanceSection'),
  isAvailable: (context) => context.hasDaemon,
  searchEntries: () => APPEARANCE_SEARCH_ENTRIES,
};

/** The rows of Notifications the search finds. */
export const NOTIFICATIONS_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'notifications-enabled', label: 'Desktop notifications', keywords: ['notify', 'alert', 'desktop', 'permission', 'browser'] },
  { id: 'notifications-kinds', label: 'Notify me when', keywords: ['needs you', 'session ended', 'quota', 'waiting'] },
  { id: 'notifications-sound', label: 'Sound', keywords: ['sound', 'chime', 'audio', 'mute'] },
];

export const notificationsSectionPlugin: SettingsSectionPlugin = {
  id: 'notifications',
  label: 'Notifications',
  order: 40,
  loadComponent: () => import('./NotificationsSection'),
  isAvailable: (context) => context.hasDaemon,
  searchEntries: () => NOTIFICATIONS_SEARCH_ENTRIES,
};

/** The rows of Projects the search finds. */
export const PROJECTS_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'workspace-root', label: 'Default folder for new projects', keywords: ['workspace root', 'folder', 'new projects', 'picker'] },
  { id: 'known-projects', label: 'Projects', keywords: ['projects', 'workspaces', 'overrides', 'folder not found'] },
];

export const projectsSectionPlugin: SettingsSectionPlugin = {
  id: 'projects',
  label: 'Projects',
  order: 50,
  loadComponent: () => import('./ProjectsSection'),
  isAvailable: (context) => context.hasDaemon,
  searchEntries: () => PROJECTS_SEARCH_ENTRIES,
};

/** Reads the plugin list once at app start (a GET only), so the Settings search finds plugins before the section opens. */
export function startPluginsSearch(client: PluginsApiClient): void {
  void usePluginsStore.getState().refresh(client);
}

/** Install, then each plugin the section listed and its app-level settings (`plugin:<id>[:<key>]`). */
export function pluginsSearchEntries(): readonly SettingsSearchEntry[] {
  const { installed, available } = usePluginsStore.getState();
  const plugins = [...installed, ...available].flatMap(({ manifest: m }): SettingsSearchEntry[] => [
    { id: `plugin:${m.plugin_id}`, label: m.name, keywords: ['plugin', m.plugin_id, m.description] },
    ...m.settings_schema.filter((f) => f.scopes == null || f.scopes.includes('app')).map((f) => ({ id: `plugin:${m.plugin_id}:${f.key}`, label: f.label, keywords: ['plugin', m.name, f.key] })),
  ]);
  return [{ id: 'plugins-install', label: 'Install a plugin', keywords: ['plugin', 'add', 'folder', 'git'] }, ...plugins];
}

export const pluginsSectionPlugin: SettingsSectionPlugin = {
  id: 'plugins',
  label: 'Plugins',
  order: 65,
  loadComponent: () => import('./PluginsSection'),
  isAvailable: (context) => context.hasDaemon,
  searchEntries: pluginsSearchEntries,
};

/** The rows of Data and storage the search finds. */
export const DATA_STORAGE_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'data-usage', label: 'Storage usage', keywords: ['storage', 'disk', 'bytes', 'usage', 'blobs', 'worktrees', 'backups'] },
  { id: 'data-backup', label: 'Back up and restore', keywords: ['backup', 'restore', 'archive', 'snapshot', 'fallback'] },
  { id: 'data-daily-backup', label: 'Daily automatic backup', keywords: ['daily', 'automatic', 'schedule', 'backup'] },
  { id: 'data-projects', label: 'Project work', keywords: ['storage', 'folder', '.prometheon', 'projects', 'where'] },
  { id: 'data-export', label: 'Export settings', keywords: ['export', 'backup', 'save', 'file', 'move'] },
  { id: 'data-import', label: 'Import settings', keywords: ['import', 'restore', 'load', 'file', 'reset', 'defaults'] },
];

export const dataStorageSectionPlugin: SettingsSectionPlugin = {
  id: 'data',
  label: 'Data and storage',
  order: 70,
  loadComponent: () => import('./DataStorageSection'),
  isAvailable: (context) => context.hasDaemon,
  searchEntries: () => DATA_STORAGE_SEARCH_ENTRIES,
};

/** The rows of Keyboard the search finds. */
export const KEYBOARD_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'single-keys', label: 'Single-key shortcuts', keywords: ['keyboard', 'shortcut', 'keys', 'hotkey', 'single key'] },
  { id: 'shortcut-list', label: 'Shortcuts', keywords: ['keyboard', 'shortcut', 'keys', 'hotkey', 'list'] },
];

export const keyboardSectionPlugin: SettingsSectionPlugin = {
  id: 'keyboard',
  label: 'Keyboard',
  order: 80,
  loadComponent: () => import('./KeyboardSection'),
  searchEntries: () => KEYBOARD_SEARCH_ENTRIES,
};

/** The rows of About the search finds. */
export const ABOUT_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'about-version', label: 'Daemon version', keywords: ['version', 'about', 'release'] },
  { id: 'about-address', label: 'Daemon address', keywords: ['address', 'url', 'port', 'daemon', 'server'] },
  { id: 'about-diagnostics', label: 'Diagnostics', keywords: ['diagnostics', 'doctor', 'git', 'prerequisites', 'check'] },
];

export const aboutSectionPlugin: SettingsSectionPlugin = {
  id: 'about',
  label: 'About',
  order: 90,
  loadComponent: () => import('./AboutSection'),
  searchEntries: () => ABOUT_SEARCH_ENTRIES,
};

/** The built-in Settings sections; each section task adds its entry here. */
export const BUILTIN_SETTINGS_SECTION_PLUGINS: readonly SettingsSectionPlugin[] = [
  personalSectionPlugin,
  defaultsSectionPlugin,
  appearanceSectionPlugin,
  notificationsSectionPlugin,
  projectsSectionPlugin,
  runtimeLimitsSectionPlugin,
  plansPricesSectionPlugin,
  pluginsSectionPlugin,
  dataStorageSectionPlugin,
  keyboardSectionPlugin,
  aboutSectionPlugin,
  orchestratorSectionPlugin,
];
