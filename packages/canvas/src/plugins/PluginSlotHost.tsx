import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import { PluginViewUnreadable, parsePluginViewData, selectPluginSurfaces } from '@prometheon/contracts';
import type {
  AgentProfile,
  PluginChoice,
  PluginChoiceRequest,
  PluginHostApi,
  PluginListEntry,
  PluginSlot,
  PluginSurfaceScope,
  PluginSurfaceSource,
  PluginUiModule,
  PluginUiPlugin,
  ProjectId,
  SelectedPluginSurface,
  Value,
} from '@prometheon/contracts';
import { PluginsApiError, createPluginSurfaceApiClient, createSpec002ApiClient, parseJsonValue } from '@prometheon/domain';
import { getLocale, translate } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { PluginViewRenderer } from '@prometheon/inspectors';
import { findPluginUi, loadPluginUi } from './pluginUiRegistry';

/** The settings of one agent a `definition_setting` field may pick: its prompts, then its model and effort. */
function settingChoices(agent: AgentProfile, promptsOnly: boolean): PluginChoice[] {
  const locale = getLocale();
  const choice = (kind: 'agent_system_prompt' | 'agent_main_prompt' | 'agent_model' | 'agent_effort', key: MessageKey): PluginChoice => ({
    value: { kind, agent_id: agent.id },
    label: translate(locale, 'pluginView.choice.setting', { definition: agent.name, setting: translate(locale, key) }),
  });
  const prompts = [choice('agent_system_prompt', 'pluginView.setting.systemPrompt'), choice('agent_main_prompt', 'pluginView.setting.mainPrompt')];
  return promptsOnly ? prompts : [...prompts, choice('agent_model', 'pluginView.setting.model'), choice('agent_effort', 'pluginView.setting.effort')];
}

/** What a surface of one plugin may ask, through the plugin routes, in one project. */
export function createPluginHostApi(
  baseUrl: string, pluginId: string, projectId: ProjectId | null, openSurface: (surfaceId: string) => void, refreshTick?: number,
): PluginHostApi {
  const client = createPluginSurfaceApiClient(baseUrl);
  const needProject = (): Promise<never> => Promise.reject(new Error(translate(getLocale(), 'pluginSlot.openProject')));
  return {
    // One parser for every view (D-094): over a cap or of an unreadable shape, it throws and nothing is drawn.
    loadData: async (surface) => {
      if (projectId === null) return needProject();
      const data = parsePluginViewData(await client.readData(pluginId, surface.data_file, projectId));
      if (data.kind !== surface.view) throw new PluginViewUnreadable('shape', 'view.kind');
      return data;
    },
    loadJson: async (relPath) => {
      if (projectId === null) return needProject();
      try {
        const body = await client.readData(pluginId, relPath, projectId);
        return body === null ? null : parseJsonValue(body, relPath);
      } catch (err: unknown) {
        if (err instanceof PluginsApiError && err.status === 404) return null;
        throw err;
      }
    },
    ...(refreshTick !== undefined ? { refreshTick } : {}),
    runAction: (actionId, args) => (projectId === null ? needProject() : client.runAction(pluginId, actionId, { project_id: projectId, arguments: isArgs(args) ? args : {} })),
    loadTraces: () => Promise.reject(new Error(translate(getLocale(), 'pluginSlot.tracesElsewhere'))),
    openSurface,
    listChoices: async (request: PluginChoiceRequest): Promise<readonly PluginChoice[]> => {
      // No route lists a project's recorded runs yet: the invocation picker offers none.
      if (projectId === null || request.kind === 'invocation') return [];
      const agents = (await createSpec002ApiClient(baseUrl).listAgents(projectId)).filter((a) => a.archived_at_utc_ms == null && a.deleted_at_utc_ms == null);
      if (request.kind === 'definition_setting') return agents.flatMap((a) => settingChoices(a, request.promptsOnly));
      return agents
        .filter((a) => !request.cliOnly || a.runtime.runtime_kind === 'cli_harness')
        .map((a) => ({ value: a.id, label: a.name, ...(a.runtime.runtime_kind === 'cli_harness' ? { detail: a.runtime.provider } : {}) }));
    },
  };
}

function isArgs(v: Value): v is { [key: string]: Value } {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

export interface PluginSurfaceViewProps {
  readonly selected: SelectedPluginSurface;
  readonly scope: PluginSurfaceScope;
  readonly host: PluginHostApi;
  readonly getPluginUi?: ((uiModule: string) => PluginUiPlugin | undefined) | undefined;
  /** Why the surface cannot be read here, such as no project open. */
  readonly unavailable?: string | null | undefined;
}

/** One surface: through its compiled module when the app has one, else drawn from its data. */
export function PluginSurfaceView(props: PluginSurfaceViewProps): ReactElement | null {
  const { selected, scope, host, getPluginUi = findPluginUi, unavailable = null } = props;
  const { entry, surface } = selected;
  const uiModule = entry.manifest.ui_module;
  const ui = uiModule == null ? undefined : getPluginUi(uiModule);
  const [loaded, setLoaded] = useState<{ readonly ui: PluginUiPlugin; readonly mod: PluginUiModule } | null>(null);
  useEffect(() => {
    if (ui === undefined) return undefined;
    let live = true;
    // A module that fails to load falls back to the declared surface.
    loadPluginUi(ui).then(
      (mod) => { if (live) setLoaded({ ui, mod }); },
      () => { if (live) setLoaded({ ui, mod: { components: {} } }); },
    );
    return (): void => { live = false; };
  }, [ui]);
  if (ui !== undefined && loaded?.ui !== ui) return null;
  const Compiled = loaded?.mod.components[surface.id];
  if (Compiled !== undefined) {
    return <Compiled pluginId={entry.manifest.plugin_id} surface={surface} scope={scope} host={host} />;
  }
  const declared = entry.manifest.contributes?.actions ?? [];
  const actions = (surface.actions ?? []).flatMap((id) => declared.filter((a) => a.id === id));
  return (
    <PluginViewRenderer
      surface={surface}
      actions={actions}
      declaredActions={declared}
      confirmActions={entry.trust_review.spends_quota}
      host={host}
      unavailable={unavailable}
    />
  );
}

export interface PluginSlotHostProps {
  readonly slot: PluginSlot;
  readonly scope: PluginSurfaceScope;
  readonly plugins: readonly PluginSurfaceSource[];
  /** Binds the host calls to one plugin in this scope; keep it stable across renders. */
  readonly createHost: (entry: PluginListEntry) => PluginHostApi;
  readonly getPluginUi?: ((uiModule: string) => PluginUiPlugin | undefined) | undefined;
}

/** Every surface plugins that are on put in one slot; nothing at all when there is none. */
export function PluginSlotHost(props: PluginSlotHostProps): ReactElement | null {
  const { slot, scope, plugins, createHost, getPluginUi } = props;
  const selected = useMemo(() => selectPluginSurfaces(plugins, slot, scope), [plugins, slot, scope]);
  const hosts = useMemo(() => new Map(selected.map((s) => [s.entry.manifest.plugin_id, createHost(s.entry)])), [selected, createHost]);
  if (selected.length === 0) return null;
  return (
    <div className="space-y-6">
      {selected.map((s) => {
        const host = hosts.get(s.entry.manifest.plugin_id);
        return host === undefined ? null : (
          <PluginSurfaceView key={`${s.entry.manifest.plugin_id}/${s.surface.id}`} selected={s} scope={scope} host={host} getPluginUi={getPluginUi} />
        );
      })}
    </div>
  );
}
