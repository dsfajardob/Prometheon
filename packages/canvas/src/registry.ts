import { createPluginRegistry } from '@prometheon/contracts';
import type { PluginRegistry } from '@prometheon/contracts';
import {
  STARTER_INSPECTOR_PLUGINS,
  STARTER_OUTPUT_RENDERER_PLUGINS,
  defaultOutputRendererPlugin,
} from '@prometheon/inspectors';
import { STARTER_NODE_PLUGINS } from '@prometheon/nodes';

export function createDefaultPluginRegistry(): PluginRegistry {
  return createPluginRegistry(STARTER_NODE_PLUGINS, STARTER_INSPECTOR_PLUGINS, {
    outputRenderers: STARTER_OUTPUT_RENDERER_PLUGINS,
    defaultOutputRenderer: defaultOutputRendererPlugin,
  });
}
