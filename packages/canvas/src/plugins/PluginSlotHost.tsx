import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import {
  PluginViewUnreadable,
  parsePluginViewData,
  pluginActionScope,
  resolvePluginDataFile,
  selectPluginSurfaces,
} from '@prometheon/contracts';
import type {
  AgentProfile,
  FlowGraph,
  PluginChoice,
  PluginChoiceRequest,
  PluginDefinitionTarget,
  PluginHostApi,
  PluginHostProposalsApi,
  PluginHostRunsApi,
  PluginListEntry,
  PluginSlot,
  PluginSurfaceScope,
  PluginSurfaceSource,
  PluginUiModule,
  PluginUiPlugin,
  PluginViewData,
  ProjectId,
  SelectedPluginSurface,
  Value,
} from '@prometheon/contracts';
import {
  PluginsApiError,
  createFlowApiClient,
  createInvocationsApiClient,
  createPluginHostApiClient,
  createPluginSurfaceApiClient,
  createSpec002ApiClient,
  parseJsonValue,
} from '@prometheon/domain';
import { formatDateTime, getLocale, translate } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { PluginViewRenderer } from '@prometheon/inspectors';
import { findPluginUi, loadPluginUi } from './pluginUiRegistry';

/** The settings of one CLI agent a `definition_setting` field may pick, matching `settings_of`. */
function agentSettingChoices(agent: AgentProfile, promptsOnly: boolean): PluginChoice[] {
  if (agent.runtime.runtime_kind !== 'cli_harness') return [];
  const locale = getLocale();
  const item = (target: PluginDefinitionTarget, key: MessageKey): PluginChoice => ({
    value: target,
    label: translate(locale, 'pluginView.choice.setting', { definition: agent.name, setting: translate(locale, key) }),
  });
  const prompts = [
    item({ kind: 'agent_system_prompt', agent_id: agent.id }, 'pluginView.setting.systemPrompt'),
    item({ kind: 'agent_main_prompt', agent_id: agent.id }, 'pluginView.setting.mainPrompt'),
  ];
  if (promptsOnly) return prompts;
  return [
    ...prompts,
    item({ kind: 'agent_model', agent_id: agent.id }, 'pluginView.setting.model'),
    item({ kind: 'agent_effort', agent_id: agent.id }, 'pluginView.setting.effort'),
    item({ kind: 'limit', limit: { kind: 'agent_timeout_secs', agent_id: agent.id } }, 'pluginView.setting.timeoutSecs'),
    item({ kind: 'limit', limit: { kind: 'agent_max_turns', agent_id: agent.id } }, 'pluginView.setting.maxTurns'),
    item({ kind: 'limit', limit: { kind: 'agent_max_consults', agent_id: agent.id } }, 'pluginView.setting.maxConsults'),
  ];
}

/** The settings of one flow a `definition_setting` field may pick, matching `settings_of`. */
function flowSettingChoices(flow: FlowGraph, promptsOnly: boolean): PluginChoice[] {
  const locale = getLocale();
  const out: PluginChoice[] = [];
  const push = (target: PluginDefinitionTarget, setting: string): void => {
    out.push({
      value: target,
      label: translate(locale, 'pluginView.choice.setting', { definition: flow.name, setting }),
    });
  };
  for (const node of flow.nodes) {
    const nodeLabel = node.label.trim().length > 0 ? node.label : node.id;
    if ('Agent' in node.kind) {
      push(
        { kind: 'flow_node_task', flow_id: flow.id, node_id: node.id },
        translate(locale, 'pluginView.setting.flowNodeTask', { node: nodeLabel }),
      );
    } else if ('LoopController' in node.kind && !promptsOnly) {
      push(
        { kind: 'limit', limit: { kind: 'loop_max_iterations', flow_id: flow.id, node_id: node.id } },
        translate(locale, 'pluginView.setting.loopMaxIterations', { node: nodeLabel }),
      );
    }
  }
  for (const line of flow.ui_meta?.talk_lines ?? []) {
    const purpose = line.purpose?.trim() ?? '';
    const lineLabel = purpose.length > 0 ? purpose : line.id;
    push(
      { kind: 'talk_line', flow_id: flow.id, talk_line_id: line.id },
      translate(locale, 'pluginView.setting.talkLine', { line: lineLabel }),
    );
    if (!promptsOnly) {
      push(
        { kind: 'limit', limit: { kind: 'talk_line_max_messages', flow_id: flow.id, talk_line_id: line.id } },
        translate(locale, 'pluginView.setting.talkLineMaxMessages', { line: lineLabel }),
      );
    }
  }
  return out;
}

/** What a surface of one plugin may ask, through the plugin routes, in one project. */
export function createPluginHostApi(
  baseUrl: string,
  pluginId: string,
  projectId: ProjectId | null,
  openSurface: (surfaceId: string) => void,
  refreshTick?: number,
  defaultScope?: PluginSurfaceScope,
): PluginHostApi {
  const client = createPluginSurfaceApiClient(baseUrl);
  const hostClient = createPluginHostApiClient(baseUrl);
  const needProject = (): Promise<never> => Promise.reject(new Error(translate(getLocale(), 'pluginSlot.openProject')));
  const runsApi: PluginHostRunsApi | undefined = projectId === null ? undefined : {
    listBatches: async (query) => (await hostClient.listRunBatches(pluginId, {
      project_id: projectId,
      group: query?.group ?? null,
      open_only: query?.openOnly === true,
    })).batches,
    getBatch: (batchId) => hostClient.getRunBatch(pluginId, batchId, projectId),
    confirmBatch: (batchId, confirmedPreflightHash) =>
      hostClient.confirmRunBatch(pluginId, batchId, { project_id: projectId, confirmed_preflight_hash: confirmedPreflightHash }),
    declineBatch: (batchId) => hostClient.declineRunBatch(pluginId, batchId, { project_id: projectId }),
    cancelBatch: (batchId) => hostClient.cancelRunBatch(pluginId, batchId, { project_id: projectId }),
    getRunOutput: (batchId, key) => hostClient.getRunOutput(pluginId, batchId, projectId, key),
    subscribeBatch: (batchId, onEvent) => hostClient.subscribeRunBatch(pluginId, batchId, projectId, onEvent),
  };
  const proposalsApi: PluginHostProposalsApi | undefined = projectId === null ? undefined : {
    listProposals: async (query) => (await hostClient.listProposals(pluginId, {
      project_id: projectId,
      group: query?.group ?? null,
      status: query?.status ?? null,
    })).proposals,
    acceptProposal: (proposalId, editedValue) => hostClient.acceptProposal(pluginId, proposalId, {
      project_id: projectId,
      ...(editedValue != null ? { edited_value: editedValue } : {}),
    }),
    refuseProposal: (proposalId) => hostClient.refuseProposal(pluginId, proposalId, { project_id: projectId }),
    undoProposal: (proposalId) => hostClient.undoProposal(pluginId, proposalId, { project_id: projectId }),
  };
  const hostViewFallback = (viewKind: string): PluginViewData | null => (
    viewKind === 'runs'
      ? { kind: 'runs', group: null, empty_text: null }
      : viewKind === 'proposals'
        ? { kind: 'proposals', group: null, statuses: null, empty_text: null }
        : null
  );
  return {
    // One parser for every view (D-094): over a cap or of an unreadable shape, it throws and nothing is drawn.
    // A missing file (404) or missing scope placeholder answers `null` (empty/hidden state), or
    // falls back to the host's own records for `runs` and `proposals` surfaces.
    loadData: async (surface, callScope) => {
      if (projectId === null) return needProject();
      const scope = callScope ?? defaultScope ?? { kind: 'app' };
      const relPath = resolvePluginDataFile(surface.data_file, scope);
      if (relPath === null) return hostViewFallback(surface.view);
      let raw: unknown;
      try {
        raw = await client.readData(pluginId, relPath, projectId);
      } catch (err: unknown) {
        if (err instanceof PluginsApiError && err.status === 404) return hostViewFallback(surface.view);
        if (err instanceof PluginsApiError && err.status === 422) throw new PluginViewUnreadable('shape', relPath);
        throw err;
      }
      const data = parsePluginViewData(raw);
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
    runAction: (actionId, args, callScope) => {
      if (projectId === null) return needProject();
      const scope = callScope ?? defaultScope;
      const actionScope = scope !== undefined ? pluginActionScope(scope) : null;
      const hasScope = actionScope !== null && Object.keys(actionScope).length > 0;
      return client.runAction(pluginId, actionId, {
        project_id: projectId,
        arguments: isArgs(args) ? args : {},
        ...(hasScope ? { scope: actionScope } : {}),
      });
    },
    loadTraces: () => Promise.reject(new Error(translate(getLocale(), 'pluginSlot.tracesElsewhere'))),
    openSurface,
    ...(runsApi !== undefined ? { runs: runsApi } : {}),
    ...(proposalsApi !== undefined ? { proposals: proposalsApi } : {}),
    listChoices: async (request: PluginChoiceRequest): Promise<readonly PluginChoice[]> => {
      if (projectId === null) return [];
      const locale = getLocale();
      if (request.kind === 'invocation') {
        const listInv = createInvocationsApiClient(baseUrl).listProjectInvocations;
        const invocations = listInv === undefined ? [] : await listInv(projectId, { agentId: request.agentId });
        const agentNames = await createSpec002ApiClient(baseUrl).listAgents(projectId)
          .then((list) => new Map(list.map((a) => [a.id, a.name])))
          .catch(() => new Map<string, string>());
        return invocations.map((inv) => ({
          value: inv.id,
          label: `${agentNames.get(inv.agent_id) ?? inv.agent_id} · ${formatDateTime(inv.started_at_utc_ms, locale)}`,
          detail: inv.id,
        }));
      }
      const agents = (await createSpec002ApiClient(baseUrl).listAgents(projectId))
        .filter((a) => a.archived_at_utc_ms == null && a.deleted_at_utc_ms == null);
      if (request.kind === 'definition_setting') {
        const agentChoices = agents.flatMap((a) => agentSettingChoices(a, request.promptsOnly));
        const flowChoices = await (async (): Promise<PluginChoice[]> => {
          try {
            const flowApi = createFlowApiClient(baseUrl);
            const summaries = (await flowApi.listFlows())
              .filter((f) => f.archived_at_utc_ms == null && f.deleted_at_utc_ms == null);
            const graphs = await Promise.all(summaries.map((s) => flowApi.getFlow(s.id).catch(() => null)));
            return graphs.flatMap((g) => (g === null ? [] : flowSettingChoices(g, request.promptsOnly)));
          } catch {
            return [];
          }
        })();
        return [...agentChoices, ...flowChoices];
      }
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
      scope={scope}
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
