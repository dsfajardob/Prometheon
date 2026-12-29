import { createPluginRegistry } from '@prometheon/contracts';
import type {
  FlowNode,
  HarnessScreenModule,
  HarnessScreenPlugin,
  NodeKindTag,
  NodePlugin,
  PluginRegistry,
  PortSchema,
} from '@prometheon/contracts';
import {
  STARTER_INSPECTOR_PLUGINS,
  STARTER_OUTPUT_RENDERER_PLUGINS,
  defaultOutputRendererPlugin,
} from '@prometheon/inspectors';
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
    import('./harness/DefaultHarnessScreen').then(
      (mod) => mod.defaultHarnessScreenModule,
    ),
};

export const STARTER_HARNESS_SCREEN_PLUGINS: readonly HarnessScreenPlugin[] = [
  claudeCodeHarnessScreenPlugin,
  codexHarnessScreenPlugin,
  openCodeHarnessScreenPlugin,
  antigravityHarnessScreenPlugin,
  hermesHarnessScreenPlugin,
  piHarnessScreenPlugin,
];

const EMPTY_PORTS: {
  readonly inputs: readonly PortSchema[];
  readonly outputs: readonly PortSchema[];
} = Object.freeze({ inputs: [], outputs: [] });

function ShellPlaceholderNodeCard(): null {
  return null;
}

function createShellPlaceholderNodePlugin(kind: NodeKindTag): NodePlugin {
  return {
    kind,
    displayName: kind,
    description: '',
    accentClass: '',
    createDefaultNode: (): FlowNode => {
      throw new Error(
        `Shell plugin registry cannot instantiate "${kind}" nodes; upgrade via ensureNodePluginRegistry first.`,
      );
    },
    getPorts: (): {
      readonly inputs: readonly PortSchema[];
      readonly outputs: readonly PortSchema[];
    } => EMPTY_PORTS,
    CardComponent: ShellPlaceholderNodeCard,
  };
}

const SHELL_PLACEHOLDER_NODE_PLUGINS: readonly NodePlugin[] = [
  createShellPlaceholderNodePlugin('Start'),
  createShellPlaceholderNodePlugin('End'),
  createShellPlaceholderNodePlugin('Input'),
  createShellPlaceholderNodePlugin('Agent'),
  createShellPlaceholderNodePlugin('LoopController'),
  createShellPlaceholderNodePlugin('Router'),
];

const shellRegistries = new WeakSet<PluginRegistry>();

/**
 * Lightweight shell registry for non-graph boot paths: registers all lazy inspector, harness,
 * session-view, output-renderer, and settings-section plugins without pulling `@prometheon/nodes`
 * or `@xyflow/react` into the initial entry chunk. Graph views upgrade it on demand via
 * `ensureNodePluginRegistry`.
 */
export function createShellPluginRegistry(): PluginRegistry {
  const registry = createPluginRegistry(
    SHELL_PLACEHOLDER_NODE_PLUGINS,
    STARTER_INSPECTOR_PLUGINS,
    {
      harnessScreens: STARTER_HARNESS_SCREEN_PLUGINS,
      defaultHarnessScreen: defaultHarnessScreenPlugin,
      sessionViews: STARTER_SESSION_VIEW_PLUGINS,
      outputRenderers: STARTER_OUTPUT_RENDERER_PLUGINS,
      defaultOutputRenderer: defaultOutputRendererPlugin,
      settingsSections: BUILTIN_SETTINGS_SECTION_PLUGINS,
    },
  );
  shellRegistries.add(registry);
  return registry;
}

export function isShellPluginRegistry(registry: PluginRegistry): boolean {
  return shellRegistries.has(registry);
}
