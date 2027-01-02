import { createPluginRegistry } from '@prometheon/contracts';
import type { PluginRegistry } from '@prometheon/contracts';
import {
  STARTER_INSPECTOR_PLUGINS,
  STARTER_OUTPUT_RENDERER_PLUGINS,
  defaultOutputRendererPlugin,
} from '@prometheon/inspectors';
import { STARTER_NODE_PLUGINS } from '@prometheon/nodes';
import { STARTER_SESSION_VIEW_PLUGINS } from './session/sessionViews';
import { BUILTIN_SETTINGS_SECTION_PLUGINS } from './settings/builtinSections';
import {
  STARTER_HARNESS_SCREEN_PLUGINS,
  defaultHarnessScreenPlugin,
  isShellPluginRegistry,
} from './shellRegistry';

export {
  STARTER_HARNESS_SCREEN_PLUGINS,
  antigravityHarnessScreenPlugin,
  claudeCodeHarnessScreenPlugin,
  codexHarnessScreenPlugin,
  defaultHarnessScreenPlugin,
  hermesHarnessScreenPlugin,
  openCodeHarnessScreenPlugin,
  piHarnessScreenPlugin,
} from './shellRegistry';

export function createDefaultPluginRegistry(): PluginRegistry {
  return createPluginRegistry(STARTER_NODE_PLUGINS, STARTER_INSPECTOR_PLUGINS, {
    harnessScreens: STARTER_HARNESS_SCREEN_PLUGINS,
    defaultHarnessScreen: defaultHarnessScreenPlugin,
    sessionViews: STARTER_SESSION_VIEW_PLUGINS,
    outputRenderers: STARTER_OUTPUT_RENDERER_PLUGINS,
    defaultOutputRenderer: defaultOutputRendererPlugin,
    settingsSections: BUILTIN_SETTINGS_SECTION_PLUGINS,
  });
}

const upgradedRegistries = new WeakMap<PluginRegistry, PluginRegistry>();

/**
 * Upgrades a lightweight shell registry (created by `createShellPluginRegistry`) to a full
 * default registry containing `STARTER_NODE_PLUGINS`, caching the result per shell registry
 * instance. Caller-supplied custom registries are returned unchanged.
 */
export function ensureNodePluginRegistry(registry: PluginRegistry): PluginRegistry {
  if (!isShellPluginRegistry(registry)) {
    return registry;
  }
  const cached = upgradedRegistries.get(registry);
  if (cached !== undefined) {
    return cached;
  }
  const full = createDefaultPluginRegistry();
  upgradedRegistries.set(registry, full);
  return full;
}
