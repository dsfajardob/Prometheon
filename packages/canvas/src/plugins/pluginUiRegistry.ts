import type { PluginUiModule, PluginUiPlugin } from '@prometheon/contracts';
import { createLabApiClient, useProjectStore } from '@prometheon/domain';
import { resolveApiBaseUrl } from '../origin';

/**
 * First-party plugin screens compiled into the app (D-071), one per manifest `ui_module`. Each
 * entry's `load` is a lazy `import('./<ui_module>/index')` of its own folder under
 * `packages/canvas/src/plugins/`, which imports only `@prometheon/contracts`, `@prometheon/ui`
 * and libraries canvas already depends on; its API client is injected here.
 */
export const PLUGIN_UI_MODULES: readonly PluginUiPlugin[] = [
  {
    uiModule: 'prompt_lab',
    load: async () => (await import('./prompt_lab/index')).createPromptLabUi(
      createLabApiClient(resolveApiBaseUrl(), () => useProjectStore.getState().activeProjectId),
    ),
  },
  {
    uiModule: 'knowledge',
    load: async () => (await import('./knowledge/index')).createKnowledgeUi(),
  },
];

export function findPluginUi(uiModule: string): PluginUiPlugin | undefined {
  return PLUGIN_UI_MODULES.find((ui) => ui.uiModule === uiModule);
}

const loads = new WeakMap<PluginUiPlugin, Promise<PluginUiModule>>();

/** The module's one load: started the first time one of its surfaces is shown, then kept. */
export function loadPluginUi(ui: PluginUiPlugin): Promise<PluginUiModule> {
  const known = loads.get(ui);
  if (known !== undefined) {
    return known;
  }
  const started = ui.load();
  loads.set(ui, started);
  return started;
}
