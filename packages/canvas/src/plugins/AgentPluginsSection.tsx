import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import { selectPluginSurfaces } from '@prometheon/contracts';
import type {
  PluginHostApi, PluginListEntry, PluginOverride, PluginScopeEntry, PluginSettingField, PluginSettingScope, PluginSlot,
  PluginSurfaceScope, PluginSurfaceSource, ProjectId, Value,
} from '@prometheon/contracts';
import { PluginsApiError, createPluginsApiClient, usePluginsStore, useProjectStore, useRunTelemetryStore } from '@prometheon/domain';
import { pluginErrorSentence } from '../settings/pluginErrorWords';
import type { PluginsApiClient } from '@prometheon/domain';
import { Button, NativeSelect, Panel, PluginSettingsForm, formatNumber, getLocale, translate, useI18n } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';
import { findProjectById } from '../projectLookup';
import { PluginSlotHost, createPluginHostApi } from './PluginSlotHost';

export const defaultPluginsClient = (): PluginsApiClient => createPluginsApiClient(resolveApiBaseUrl());

/**
 * Every installed plugin's layers in one project (and agent). Reads nothing while no plugin is
 * installed or no project is given (an off plugin costs nothing); `null` until the answer comes.
 */
export function usePluginScopes(
  client: PluginsApiClient, projectId: ProjectId | null, agentId?: string,
): { readonly entries: readonly PluginScopeEntry[] | null; readonly reload: () => void } {
  const anyInstalled = usePluginsStore((s) => s.installed.length > 0);
  const key = projectId === null || !anyInstalled ? null : `${projectId}\u0000${agentId ?? ''}`;
  const [state, setState] = useState<{ readonly key: string; readonly entries: readonly PluginScopeEntry[] } | null>(null);
  // Only the latest read may answer: an older reload, or a read for the project or agent shown
  // before, is dropped when it comes back late.
  const latest = useRef(0);
  const load = useCallback((): void => {
    const request = ++latest.current;
    if (key === null || projectId === null) return;
    // A refused read (project folder gone) shows no plugin block rather than a broken one.
    client.scopes(projectId, agentId).then(
      (r) => { if (request === latest.current) setState({ key, entries: r.plugins }); },
      () => { if (request === latest.current) setState({ key, entries: [] }); },
    );
  }, [client, key, projectId, agentId]);
  useEffect(() => {
    load();
    return (): void => { latest.current += 1; };
  }, [load]);
  const reload = load;
  return { entries: state !== null && state.key === key ? state.entries : null, reload };
}

/** Installed plugins that can be turned on (approved and compatible), each with its layers here. */
export function pluginRows(
  installed: readonly PluginListEntry[], entries: readonly PluginScopeEntry[] | null,
): readonly { readonly entry: PluginListEntry; readonly scope: PluginScopeEntry }[] {
  return installed.flatMap((entry) => {
    const scope = entries?.find((s) => s.plugin_id === entry.manifest.plugin_id);
    return scope !== undefined && (entry.state === 'on' || entry.state === 'off') ? [{ entry, scope }] : [];
  });
}

export const pluginFields = (entry: PluginListEntry, where: PluginSettingScope): readonly PluginSettingField[] =>
  entry.manifest.settings_schema.filter((f) => f.scopes == null || f.scopes.includes(where));

/** The layer that decided whether the plugin is on, in plain words; `null` when no layer turns it on. */
export function decidingLayerWord(s: PluginScopeEntry): string | null {
  const layer = s.effective.deciding_layer;
  if (layer == null) return null;
  return translate(getLocale(), decidingLayerKey(s, layer));
}

function decidingLayerKey(s: PluginScopeEntry, layer: NonNullable<PluginScopeEntry['effective']['deciding_layer']>): MessageKey {
  switch (layer) {
    case 'app': return 'pluginScope.layer.app';
    case 'project': return 'pluginScope.layer.project';
    // The resolver merges the project's change to every agent and to this agent into one layer.
    case 'agent': return s.agent?.enabled != null ? 'pluginScope.layer.thisAgent'
      : s.project_all_agents?.enabled == null && s.agent_file?.enabled != null ? 'pluginScope.layer.agentFile' : 'pluginScope.layer.everyAgent';
    case 'flow_node': return 'pluginScope.layer.flowStep';
    case 'session': return 'pluginScope.layer.session';
    default: return layer satisfies never;
  }
}

/** The narrowest layer that sets one setting, in plain words. */
export function settingLayerWord(s: PluginScopeEntry, key: string): string {
  const sets = (o: PluginOverride | null | undefined): boolean => o?.settings?.[key] !== undefined;
  const layerKey: MessageKey = sets(s.agent) ? 'pluginScope.layer.thisAgent' : sets(s.project_all_agents) ? 'pluginScope.layer.everyAgent'
    : sets(s.agent_file) ? 'pluginScope.layer.agentFile' : sets(s.project) ? 'pluginScope.layer.project' : sets(s.app) ? 'pluginScope.layer.app' : 'pluginScope.layer.default';
  return translate(getLocale(), layerKey);
}

/** The surfaces of one slot from plugins on in this scope; nothing at all when there is none. */
export function ScopedPluginSlot(props: {
  readonly slot: PluginSlot;
  readonly scope: PluginSurfaceScope;
  readonly projectId: ProjectId | null;
  readonly entries: readonly PluginScopeEntry[] | null;
  readonly className?: string | undefined;
}): ReactElement | null {
  const { slot, scope, projectId, entries, className } = props;
  const installed = usePluginsStore((s) => s.installed);
  const activeRunId = useRunTelemetryStore((s) => s.activeRunId);
  const runStatus = useRunTelemetryStore((s) => s.runStatus);
  const isTerminal = runStatus === 'Succeeded' || runStatus === 'Failed' || runStatus === 'Cancelled';
  const [refreshTick, setRefreshTick] = useState(0);
  const lastTerminalKey = useRef<string | null>(null);
  useEffect(() => {
    if (!isTerminal || activeRunId === null) return;
    const nextKey = `${activeRunId}\u0000${runStatus}`;
    if (lastTerminalKey.current !== nextKey) {
      lastTerminalKey.current = nextKey;
      setRefreshTick((n) => n + 1);
    }
  }, [activeRunId, isTerminal, runStatus]);
  const sources = useMemo<readonly PluginSurfaceSource[]>(
    () => pluginRows(installed, entries).map(({ entry, scope: s }) => ({ entry, effective: s.effective })), [installed, entries],
  );
  const createHost = useCallback(
    (entry: PluginListEntry): PluginHostApi => createPluginHostApi(resolveApiBaseUrl(), entry.manifest.plugin_id, projectId, () => undefined, refreshTick, scope),
    [projectId, refreshTick, scope],
  );
  if (selectPluginSurfaces(sources, slot, scope).length === 0) return null;
  return <div className={className}><PluginSlotHost slot={slot} scope={scope} plugins={sources} createHost={createHost} /></div>;
}

export interface PluginScopeRowProps {
  readonly entry: PluginListEntry;
  readonly scope: PluginScopeEntry;
  readonly options: readonly { readonly value: string; readonly label: string }[];
  readonly choice: string;
  readonly onChoose: (value: string) => Promise<unknown>;
  readonly fields: readonly PluginSettingField[];
  /** The settings this layer saves itself; a save sends them with the edits. */
  readonly ownSettings: Readonly<Record<string, Value>>;
  readonly onSaveSettings: (settings: Record<string, Value>) => Promise<unknown>;
  /** Reads the layers again after a write. */
  readonly onDone: () => void;
  readonly note?: ReactNode;
  readonly testId: string;
}

/** One plugin at one scope: its choice and its settings, each with the layer its value comes from. */
export function PluginScopeRow(props: PluginScopeRowProps): ReactElement {
  const { entry, scope, options, choice, onChoose, fields, ownSettings, onSaveSettings, onDone, note, testId } = props;
  const busy = useRef(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [draft, setDraft] = useState<Readonly<Record<string, Value>>>({});
  const { t } = useI18n();
  const run = async (write: () => Promise<unknown>, after?: () => void): Promise<void> => {
    if (busy.current) return;
    busy.current = true;
    setPending(true);
    setError(null);
    try {
      await write();
      after?.();
      onDone();
    } catch (err: unknown) {
      setError(pluginErrorSentence(err));
    } finally {
      busy.current = false;
      setPending(false);
    }
  };
  const word = decidingLayerWord(scope);
  const state = word === null ? t('pluginScope.offNothing') : t(scope.effective.enabled ? 'pluginScope.onFrom' : 'pluginScope.offFrom', { layer: word });
  return (
    <div data-testid={testId} className="space-y-3 border-t border-border pt-3 first:border-t-0 first:pt-0">
      <NativeSelect
        id={`${testId}-choice`} label={entry.manifest.name} value={choice} options={options} disabled={pending}
        hint={state} error={error} testId={`${testId}-choice`} onChange={(v): void => { void run(() => onChoose(v)); }}
      />
      {note}
      {fields.map((f) => (
        <div key={f.key} className="space-y-1">
          <PluginSettingsForm schema={[f]} values={{ ...scope.effective.settings, ...draft }} onChange={(k, v): void => { setDraft((d) => ({ ...d, [k]: v })); }} />
          <p className="text-2xs text-muted-foreground" data-testid={`${testId}-from-${f.key}`}>
            {draft[f.key] !== undefined ? t('pluginScope.notSaved') : t('pluginScope.from', { layer: settingLayerWord(scope, f.key) })}
          </p>
        </div>
      ))}
      {Object.keys(draft).length > 0 ? (
        <Button size="sm" variant="secondary" disabled={pending} testId={`${testId}-save`} onClick={(): void => { void run(() => onSaveSettings({ ...ownSettings, ...draft }), () => { setDraft({}); }); }}>
          {t(pending ? 'pluginScope.saving' : 'pluginScope.saveSettings')}
        </Button>
      ) : null}
    </div>
  );
}

const AGENT_CHOICES: readonly (readonly [string, MessageKey])[] = [['inherit', 'pluginScope.asProject'], ['on', 'pluginScope.on'], ['off', 'pluginScope.off']];
const PROVIDER_CHOICES: readonly (readonly [string, MessageKey])[] = [
  ['inherit', 'pluginScope.asProject'], ['off', 'pluginScope.off'], ['tools', 'pluginScope.tools'], ['pinned', 'pluginScope.pinned'],
];

type RawEntry = Readonly<Record<string, unknown>>;

/** A per-agent choice on the raw entry: sets or clears only `enabled` and `context_providers`. */
export function choiceUpdate(choice: string, providerIds: readonly string[]): (raw: RawEntry) => Record<string, unknown> {
  return (raw) => {
    const out: Record<string, unknown> = { ...raw };
    delete out['enabled'];
    delete out['context_providers'];
    if (choice === 'inherit') return out;
    out['enabled'] = choice !== 'off';
    if (choice === 'tools') out['context_providers'] = [];
    if (choice === 'pinned') out['context_providers'] = [...providerIds];
    return out;
  };
}

/** A settings save merged into the raw entry's own settings. */
export function settingsUpdate(settings: Readonly<Record<string, Value>>): (raw: RawEntry) => Record<string, unknown> {
  return (raw) => {
    const own = raw['settings'];
    return { ...raw, settings: { ...(typeof own === 'object' && own !== null && !Array.isArray(own) ? own : {}), ...settings } };
  };
}


export interface AgentPluginsSectionProps {
  readonly projectId: ProjectId;
  readonly agentId: string;
  readonly client?: PluginsApiClient | undefined;
}

/**
 * Per agent, in one project: each plugin on, off or as the project says (a plugin with a context
 * provider: Off, Tools or Pinned context), and its agent settings. Writes the project's change
 * to this agent, never the agent file (a run ignores an agent file that turns a plugin on).
 */
export function AgentPluginsSection(props: AgentPluginsSectionProps): ReactElement | null {
  const { projectId, agentId } = props;
  const client = useMemo(() => props.client ?? defaultPluginsClient(), [props.client]);
  const installed = usePluginsStore((s) => s.installed);
  const workspace = useProjectStore(
    (s) => findProjectById(s.projects, projectId)?.root_path ?? null,
  );
  const { entries, reload } = usePluginScopes(client, projectId, agentId);
  const slotScope = useMemo<PluginSurfaceScope>(() => ({ kind: 'agent', workspace, agentId }), [workspace, agentId]);
  const rows = pluginRows(installed, entries);
  const { locale, t } = useI18n();
  if (rows.length === 0) return null;
  return (
    <Panel title={t('pluginScope.title')} className="mt-6" testId="agent-plugins-section">
      <div className="space-y-3">
        {rows.map(({ entry, scope }) => {
          const id = entry.manifest.plugin_id;
          const providers = entry.manifest.contributes?.context_providers ?? [];
          const own = scope.agent ?? null;
          const choice = own?.enabled == null ? 'inherit' : !own.enabled ? 'off'
            : providers.length === 0 ? 'on' : (own.context_providers?.length ?? 0) > 0 ? 'pinned' : 'tools';
          // A change made elsewhere meanwhile (409): say so and show the latest; never retried.
          const write = async (update: (raw: RawEntry) => Record<string, unknown>): Promise<void> => {
            try {
              await client.setAgentPlugin(projectId, agentId, id, update);
            } catch (err: unknown) {
              if (!(err instanceof PluginsApiError && err.status === 409)) throw err;
              reload();
              throw new Error(translate(getLocale(), 'pluginScope.conflict'), { cause: err });
            }
          };
          return (
            <PluginScopeRow
              key={id} entry={entry} scope={scope} options={(providers.length === 0 ? AGENT_CHOICES : PROVIDER_CHOICES).map(([value, key]) => ({ value, label: t(key) }))} choice={choice}
              onChoose={(v) => write(choiceUpdate(v, providers.map((p) => p.id)))}
              fields={pluginFields(entry, 'agent')} ownSettings={{}}
              onSaveSettings={(settings) => write(settingsUpdate(settings))}
              onDone={reload} testId={`agent-plugin-${id}`}
              note={providers.length === 0 ? null : (
                <p className="text-xs text-muted-foreground tabular-nums" data-testid={`agent-plugin-${id}-budget`}>
                  {providers.map((p) => (p.max_tokens != null ? t('pluginScope.upTo', { label: p.label, n: formatNumber(p.max_tokens, locale) }) : t('pluginScope.upToDefault', { label: p.label }))).join(' · ')}
                </p>
              )}
            />
          );
        })}
      </div>
      <ScopedPluginSlot slot="agent_section" scope={slotScope} projectId={projectId} entries={entries} className="mt-4" />
    </Panel>
  );
}
