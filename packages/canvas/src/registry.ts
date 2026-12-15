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
import { STARTER_SESSION_VIEW_PLUGINS } from './session/sessionViews';

export const antigravityHarnessScreenPlugin: HarnessScreenPlugin = {
  harnessClass: 'AntigravityHarness',
  load: (): Promise<HarnessScreenModule> =>
    import('./harness/AntigravityScreen').then(
      (mod) => mod.antigravityHarnessScreenModule,
    ),
};

export const defaultHarnessScreenPlugin: HarnessScreenPlugin = {
  harnessClass: 'default',
  load: (): Promise<HarnessScreenModule> =>
    Promise.resolve(defaultHarnessScreenModule),
};

export const STARTER_HARNESS_SCREEN_PLUGINS: readonly HarnessScreenPlugin[] = [
  antigravityHarnessScreenPlugin,
];

export function createDefaultPluginRegistry(): PluginRegistry {
  return createPluginRegistry(STARTER_NODE_PLUGINS, STARTER_INSPECTOR_PLUGINS, {
    harnessScreens: STARTER_HARNESS_SCREEN_PLUGINS,
    defaultHarnessScreen: defaultHarnessScreenPlugin,
    sessionViews: STARTER_SESSION_VIEW_PLUGINS,
    outputRenderers: STARTER_OUTPUT_RENDERER_PLUGINS,
    defaultOutputRenderer: defaultOutputRendererPlugin,
  });
}
