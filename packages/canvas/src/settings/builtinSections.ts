import type { SettingsSearchEntry, SettingsSectionPlugin } from '@prometheon/contracts';
import { usePluginsStore } from '@prometheon/domain';
import type { PluginsApiClient } from '@prometheon/domain';
import { getLocale, translate } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';

/** Labels are read when shown, so they follow the language picked in Personal. */
const L = (key: MessageKey): string => translate(getLocale(), key);

/** The rows of Runtime and limits the search finds; each id names one panel of the section. */
const RUNTIME_LIMITS_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'general', get label() { return L('settings.entry.general'); }, keywords: ['restart', 'resume', 'paused', 'interrupted sessions'] },
  { id: 'kept-rounds', get label() { return L('settings.entry.kept-rounds'); }, keywords: ['rounds', 'kept', 'repeat', 'history', 'old rounds'] },
  { id: 'models', get label() { return L('settings.entry.models'); }, keywords: ['model list', 'catalog', 'labels', 'refresh'] },
  { id: 'local-models', get label() { return L('settings.entry.local-models'); }, keywords: ['local', 'server', 'address', 'url', 'openai-compatible'] },
  { id: 'stall-guard', get label() { return L('settings.entry.stall-guard'); }, keywords: ['stall', 'warn', 'stop', 'minutes', 'quiet', 'limits'] },
  { id: 'platform', get label() { return L('settings.entry.platform'); }, keywords: ['keep awake', 'sleep', 'operating system', 'notifications', 'data folder', 'open', 'platform'] },
];

export const runtimeLimitsSectionPlugin: SettingsSectionPlugin = {
  id: 'runtime',
  get label() { return L('settings.section.runtime'); },
  order: 60,
  loadComponent: () => import('./RuntimeLimitsSection'),
  isAvailable: (context) => context.hasDaemon,
  searchEntries: () => RUNTIME_LIMITS_SEARCH_ENTRIES,
};

/** The rows of Plans and prices the search finds. */
const PLANS_PRICES_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'plan-prices', get label() { return L('settings.entry.plan-prices'); }, keywords: ['plan', 'subscription', 'monthly', 'price', 'cost'] },
  { id: 'plan-worth', get label() { return L('settings.entry.plan-worth'); }, keywords: ['plan', 'worth', 'api-equivalent', 'month', 'value'] },
  { id: 'model-prices', get label() { return L('settings.entry.model-prices'); }, keywords: ['model', 'price', 'tokens', 'per million', 'rates', 'cost'] },
  { id: 'cost-limits', get label() { return L('settings.entry.cost-limits'); }, keywords: ['cost', 'limit', 'ceiling', 'billed', 'artifact', 'size', 'mb'] },
];

const plansPricesSectionPlugin: SettingsSectionPlugin = {
  id: 'plans',
  get label() { return L('settings.section.plans'); },
  order: 65,
  // The prices moved to the Plans page; Settings keeps a link (METER-04).
  loadComponent: () => import('./PlansLinkSection'),
  isAvailable: (context) => context.hasDaemon,
  searchEntries: () => PLANS_PRICES_SEARCH_ENTRIES,
};

/** The rows of Defaults the search finds; model and effort focus the Default CLI row they sit in. */
const DEFAULTS_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'default-cli', get label() { return L('settings.entry.default-cli'); }, keywords: ['cli', 'harness', 'orchestrator', 'builder', 'new agents', 'templates', 'installed'] },
  { id: 'default-model', get label() { return L('settings.entry.default-model'); }, keywords: ['model', 'cli'] },
  { id: 'default-effort', get label() { return L('settings.entry.default-effort'); }, keywords: ['effort', 'reasoning', 'thinking'] },
  { id: 'auto-decide', get label() { return L('settings.entry.auto-decide'); }, keywords: ['yolo', 'auto', 'approve', 'new sessions'] },
  { id: 'cards-at-once', get label() { return L('settings.entry.cards-at-once'); }, keywords: ['parallel', 'cards', 'concurrency', 'new sessions'] },
];

export const defaultsSectionPlugin: SettingsSectionPlugin = {
  id: 'defaults',
  get label() { return L('settings.section.defaults'); },
  order: 20,
  loadComponent: () => import('./DefaultsSection'),
  isAvailable: (context) => context.hasDaemon,
  searchEntries: () => DEFAULTS_SEARCH_ENTRIES,
};

/** The rows of Orchestrator the search finds: who answers a session's plain chat messages. */
const ORCHESTRATOR_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'orchestrator-agent', get label() { return L('settings.entry.orchestrator-agent'); }, keywords: ['orchestrator', 'coordinator', 'chat', 'answers', 'messages', 'commands'] },
  { id: 'orchestrator-cli', get label() { return L('settings.entry.orchestrator-cli'); }, keywords: ['orchestrator', 'coordinator', 'chat', 'harness'] },
  { id: 'orchestrator-model', get label() { return L('settings.entry.orchestrator-model'); }, keywords: ['orchestrator', 'coordinator', 'chat', 'model'] },
  { id: 'orchestrator-effort', get label() { return L('settings.entry.orchestrator-effort'); }, keywords: ['orchestrator', 'coordinator', 'chat', 'effort', 'reasoning'] },
  { id: 'orchestrator-fallbacks', get label() { return L('settings.entry.orchestrator-fallbacks'); }, keywords: ['orchestrator', 'coordinator', 'chat', 'fallback', 'quota', 'limit'] },
];

export const orchestratorSectionPlugin: SettingsSectionPlugin = {
  id: 'orchestrator',
  get label() { return L('settings.section.orchestrator'); },
  order: 25,
  loadComponent: () => import('./OrchestratorSection'),
  isAvailable: (context) => context.hasDaemon,
  searchEntries: () => ORCHESTRATOR_SEARCH_ENTRIES,
};

/** The rows of Personal the search finds. */
const PERSONAL_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'display-name', get label() { return L('settings.personal.displayName'); }, keywords: ['name', 'profile', 'author', 'you'] },
  { id: 'time-format', get label() { return L('settings.personal.timeFormat'); }, keywords: ['time', 'clock', '12-hour', '24-hour'] },
  { id: 'date-format', get label() { return L('settings.personal.dateFormat'); }, keywords: ['date', 'day', 'month', 'iso'] },
  { id: 'language', get label() { return L('language.label'); }, keywords: ['language', 'locale', 'translation', 'language pack'] },
  { id: 'start-screen', get label() { return L('settings.personal.startScreen'); }, keywords: ['start', 'open', 'home', 'first screen'] },
  { id: 'ask-duplicate_flow', get label() { return L('settings.entry.ask-duplicate_flow'); }, keywords: ['confirm', 'ask', 'duplicate', 'copy'] },
  { id: 'ask-delete_flow', get label() { return L('settings.entry.ask-delete_flow'); }, keywords: ['confirm', 'ask', 'delete', 'remove', 'undo'] },
  { id: 'ask-delete_nodes', get label() { return L('settings.entry.ask-delete_nodes'); }, keywords: ['confirm', 'ask', 'delete', 'nodes', 'canvas', 'undo'] },
];

export const personalSectionPlugin: SettingsSectionPlugin = {
  id: 'personal',
  get label() { return L('settings.section.personal'); },
  order: 10,
  loadComponent: () => import('./PersonalSection'),
  isAvailable: (context) => context.hasDaemon,
  searchEntries: () => PERSONAL_SEARCH_ENTRIES,
};

/** The rows of Appearance the search finds. */
const APPEARANCE_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'theme', get label() { return L('settings.entry.theme'); }, keywords: ['pack', 'look', 'skin', 'install'] },
  { id: 'mode', get label() { return L('settings.entry.mode'); }, keywords: ['dark', 'light', 'color', 'system'] },
  { id: 'effects', get label() { return L('settings.entry.effects'); }, keywords: ['blur', 'glow', 'backdrop', 'reduced', 'auto', 'full'] },
  { id: 'density', get label() { return L('settings.entry.density'); }, keywords: ['compact', 'comfortable', 'spacing'] },
  { id: 'motion', get label() { return L('settings.entry.motion'); }, keywords: ['animation', 'reduced motion', 'reduce'] },
  { id: 'raw-theme-css', get label() { return L('settings.entry.raw-theme-css'); }, keywords: ['raw', 'css', 'stylesheet', 'developer', 'custom'] },
];

export const appearanceSectionPlugin: SettingsSectionPlugin = {
  id: 'appearance',
  get label() { return L('settings.section.appearance'); },
  order: 30,
  loadComponent: () => import('./AppearanceSection'),
  isAvailable: (context) => context.hasDaemon,
  searchEntries: () => APPEARANCE_SEARCH_ENTRIES,
};

/** The rows of Notifications the search finds. */
const NOTIFICATIONS_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'notifications-enabled', get label() { return L('settings.entry.notifications-enabled'); }, keywords: ['notify', 'alert', 'desktop', 'permission', 'browser'] },
  { id: 'notifications-kinds', get label() { return L('settings.entry.notifications-kinds'); }, keywords: ['needs you', 'session ended', 'quota', 'waiting'] },
  { id: 'notifications-sound', get label() { return L('settings.entry.notifications-sound'); }, keywords: ['sound', 'chime', 'audio', 'mute'] },
];

export const notificationsSectionPlugin: SettingsSectionPlugin = {
  id: 'notifications',
  get label() { return L('settings.section.notifications'); },
  order: 40,
  loadComponent: () => import('./NotificationsSection'),
  isAvailable: (context) => context.hasDaemon,
  searchEntries: () => NOTIFICATIONS_SEARCH_ENTRIES,
};

/** The rows of Projects the search finds. */
const PROJECTS_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'workspace-root', get label() { return L('settings.entry.workspace-root'); }, keywords: ['workspace root', 'folder', 'new projects', 'picker'] },
  { id: 'known-projects', get label() { return L('settings.entry.known-projects'); }, keywords: ['projects', 'workspaces', 'overrides', 'folder not found'] },
];

const projectsSectionPlugin: SettingsSectionPlugin = {
  id: 'projects',
  get label() { return L('settings.section.projects'); },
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
  return [{ id: 'plugins-install', get label() { return L('settings.entry.plugins-install'); }, keywords: ['plugin', 'add', 'folder', 'git'] }, ...plugins];
}

export const pluginsSectionPlugin: SettingsSectionPlugin = {
  id: 'plugins',
  get label() { return L('settings.section.plugins'); },
  order: 65,
  loadComponent: () => import('./PluginsSection'),
  isAvailable: (context) => context.hasDaemon,
  searchEntries: pluginsSearchEntries,
};

/** The rows of Data and storage the search finds. */
const DATA_STORAGE_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'data-usage', get label() { return L('settings.entry.data-usage'); }, keywords: ['storage', 'disk', 'bytes', 'usage', 'blobs', 'worktrees', 'backups'] },
  { id: 'data-backup', get label() { return L('settings.entry.data-backup'); }, keywords: ['backup', 'restore', 'archive', 'snapshot', 'fallback'] },
  { id: 'data-daily-backup', get label() { return L('settings.entry.data-daily-backup'); }, keywords: ['daily', 'automatic', 'schedule', 'backup'] },
  { id: 'data-projects', get label() { return L('settings.entry.data-projects'); }, keywords: ['storage', 'folder', '.prometheon', 'projects', 'where'] },
  { id: 'data-export', get label() { return L('settings.entry.data-export'); }, keywords: ['export', 'backup', 'save', 'file', 'move'] },
  { id: 'data-import', get label() { return L('settings.entry.data-import'); }, keywords: ['import', 'restore', 'load', 'file', 'reset', 'defaults'] },
];

export const dataStorageSectionPlugin: SettingsSectionPlugin = {
  id: 'data',
  get label() { return L('settings.section.data'); },
  order: 70,
  loadComponent: () => import('./DataStorageSection'),
  isAvailable: (context) => context.hasDaemon,
  searchEntries: () => DATA_STORAGE_SEARCH_ENTRIES,
};

/** The rows of Keyboard the search finds. */
const KEYBOARD_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'single-keys', get label() { return L('settings.entry.single-keys'); }, keywords: ['keyboard', 'shortcut', 'keys', 'hotkey', 'single key'] },
  { id: 'shortcut-list', get label() { return L('settings.entry.shortcut-list'); }, keywords: ['keyboard', 'shortcut', 'keys', 'hotkey', 'list'] },
];

const keyboardSectionPlugin: SettingsSectionPlugin = {
  id: 'keyboard',
  get label() { return L('settings.section.keyboard'); },
  order: 80,
  loadComponent: () => import('./KeyboardSection'),
  searchEntries: () => KEYBOARD_SEARCH_ENTRIES,
};

/** The rows of About the search finds. */
const ABOUT_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  { id: 'about-version', get label() { return L('settings.entry.about-version'); }, keywords: ['version', 'about', 'release'] },
  { id: 'about-address', get label() { return L('settings.entry.about-address'); }, keywords: ['address', 'url', 'port', 'daemon', 'server'] },
  { id: 'about-diagnostics', get label() { return L('settings.entry.about-diagnostics'); }, keywords: ['diagnostics', 'doctor', 'git', 'prerequisites', 'check'] },
  { id: 'about-setup-wizard', get label() { return L('settings.entry.about-setup-wizard'); }, keywords: ['setup', 'wizard', 'onboarding', 'welcome', 'first run'] },
];

export const aboutSectionPlugin: SettingsSectionPlugin = {
  id: 'about',
  get label() { return L('settings.section.about'); },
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
