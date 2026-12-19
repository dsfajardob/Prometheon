import { createPluginRegistry } from '@prometheon/contracts';
import type {
  HarnessScreenModule,
  HarnessScreenPlugin,
  PluginRegistry,
} from '@prometheon/contracts';
import {
  STARTER_INSPECTOR_PLUGINS,
  STARTER_OUTPUT_RENDERER_PLUGINS,
  defaultOutputRendererPlugin,
} from '@prometheon/inspectors';
import { STARTER_NODE_PLUGINS } from '@prometheon/nodes';
import { defaultHarnessScreenModule } from './harness/DefaultHarnessScreen';
import { PLUGIN_UI_MODULES } from './plugins/pluginUiRegistry';
import { STARTER_SESSION_VIEW_PLUGINS } from './session/sessionViews';
import { BUILTIN_SETTINGS_SECTION_PLUGINS } from './settings/builtinSections';

export const claudeCodeHarnessScreenPlugin: HarnessScreenPlugin = {
  harnessClass: 'ClaudeCodeHarness',
  load: (): Promise<HarnessScreenModule> =>
    import('./harness/ClaudeCodeScreen').then(
      (mod) => mod.claudeCodeHarnessScreenModule,
    ),
};

export const codexHarnessScreenPlugin: HarnessScreenPlugin = {
  harnessClass: 'CodexHarness',
  load: (): Promise<HarnessScreenModule> =>
    import('./harness/CodexScreen').then(
      (mod) => mod.codexHarnessScreenModule,
    ),
};

export const openCodeHarnessScreenPlugin: HarnessScreenPlugin = {
  harnessClass: 'OpenCodeHarness',
  load: (): Promise<HarnessScreenModule> =>
    import('./harness/OpenCodeScreen').then(
      (mod) => mod.openCodeHarnessScreenModule,
    ),
};

export const antigravityHarnessScreenPlugin: HarnessScreenPlugin = {
  harnessClass: 'AntigravityHarness',
  load: (): Promise<HarnessScreenModule> =>
    import('./harness/AntigravityScreen').then(
      (mod) => mod.antigravityHarnessScreenModule,
    ),
};

export const hermesHarnessScreenPlugin: HarnessScreenPlugin = {
  harnessClass: 'HermesHarness',
  load: (): Promise<HarnessScreenModule> =>
    import('./harness/HermesScreen').then(
      (mod) => mod.hermesHarnessScreenModule,
    ),
};

export const piHarnessScreenPlugin: HarnessScreenPlugin = {
  harnessClass: 'PiHarness',
  load: (): Promise<HarnessScreenModule> =>
    import('./harness/PiScreen').then(
      (mod) => mod.piHarnessScreenModule,
    ),
};

export const defaultHarnessScreenPlugin: HarnessScreenPlugin = {
  harnessClass: 'default',
  load: (): Promise<HarnessScreenModule> =>
    Promise.resolve(defaultHarnessScreenModule),
};

export const STARTER_HARNESS_SCREEN_PLUGINS: readonly HarnessScreenPlugin[] = [
  claudeCodeHarnessScreenPlugin,
  codexHarnessScreenPlugin,
  openCodeHarnessScreenPlugin,
  antigravityHarnessScreenPlugin,
  hermesHarnessScreenPlugin,
  piHarnessScreenPlugin,
];

export function createDefaultPluginRegistry(): PluginRegistry {
  return createPluginRegistry(STARTER_NODE_PLUGINS, STARTER_INSPECTOR_PLUGINS, {
    harnessScreens: STARTER_HARNESS_SCREEN_PLUGINS,
    defaultHarnessScreen: defaultHarnessScreenPlugin,
    sessionViews: STARTER_SESSION_VIEW_PLUGINS,
    outputRenderers: STARTER_OUTPUT_RENDERER_PLUGINS,
    defaultOutputRenderer: defaultOutputRendererPlugin,
    settingsSections: BUILTIN_SETTINGS_SECTION_PLUGINS,
    pluginUis: PLUGIN_UI_MODULES,
  });
}
