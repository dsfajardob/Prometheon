import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import { selectPluginSurfaces } from '@prometheon/contracts';
import type {
  PluginCallReason,
  PluginHostApi,
  PluginListEntry,
  PluginSlot,
  PluginSurfaceScope,
  PluginSurfaceSource,
  PluginToolResult,
  PluginUiModule,
  PluginUiPlugin,
  PluginViewData,
  ProjectId,
  SelectedPluginSurface,
  Value,
} from '@prometheon/contracts';
import { parseJsonValue } from '@prometheon/domain';
import { getLocale, part, translate } from '@prometheon/ui';
import { PluginViewRenderer } from '@prometheon/inspectors';
import { findPluginUi, loadPluginUi } from './pluginUiRegistry';

type Obj = { readonly [key: string]: Value };
function bad(): never {
  throw new Error(translate(getLocale(), 'pluginSlot.badData'));
}
const obj = (v: Value | undefined): Obj => (typeof v === 'object' && v !== null && !Array.isArray(v) ? v : bad());
const arr = (v: Value | undefined): readonly Value[] => (Array.isArray(v) ? v : bad());
const str = (v: Value | undefined): string => (typeof v === 'string' ? v : bad());
const optStr = (v: Value | undefined): string | null => (v == null ? null : str(v));
const num = (v: Value | undefined): number => (typeof v === 'number' ? v : bad());
const REASONS: readonly PluginCallReason[] = ['action', 'context_provider', 'tool_relay'];

/** A surface's data file, checked against the view kinds the host draws. */
export function parsePluginViewData(raw: unknown): PluginViewData {
  const r = obj(parseJsonValue(raw, 'PluginViewData'));
  switch (str(r['kind'])) {
    case 'table': return { kind: 'table', columns: arr(r['columns']).map(str), rows: arr(r['rows']).map((row) => [...arr(row)]) };
    case 'key_value': return { kind: 'key_value', entries: arr(r['entries']).map((e) => ({ label: str(obj(e)['label']), value: str(obj(e)['value']) })) };
    case 'cards': return {
      kind: 'cards',
      cards: arr(r['cards']).map(obj).map((c) => ({ title: str(c['title']), body: optStr(c['body']), badges: arr(c['badges'] ?? []).map(str) })),
    };
    case 'text': return { kind: 'text', text: str(r['text']) };
    case 'diff': return { kind: 'diff', before: str(r['before']), after: str(r['after']), path: optStr(r['path']) };
    case 'trace': return {
      kind: 'trace',
      steps: arr(r['steps']).map(obj).map((s) => ({ label: str(s['label']), detail: optStr(s['detail']), at_utc_ms: s['at_utc_ms'] == null ? null : num(s['at_utc_ms']) })),
    };
    case 'graph': return {
      kind: 'graph',
      nodes: arr(r['nodes']).map(obj).map((n) => ({ id: str(n['id']), label: str(n['label']) })),
      edges: arr(r['edges']).map(obj).map((e) => ({ from: str(e['from']), to: str(e['to']), label: optStr(e['label']) })),
    };
    default: return bad();
  }
}

function parseToolResult(raw: unknown): PluginToolResult {
  const r = obj(parseJsonValue(raw, 'PluginToolResult'));
  const base = {
    plugin_id: str(r['plugin_id']), tool: str(r['tool']), duration_ms: num(r['duration_ms']),
    reason: REASONS.find((x) => x === r['reason']) ?? bad(),
  };
  switch (str(r['outcome'])) {
    case 'ok': return { ...base, outcome: 'ok', content: r['content'] ?? null, is_error: r['is_error'] === true };
    case 'failed': return { ...base, outcome: 'failed', message: str(r['message']) };
    case 'timed_out': return { ...base, outcome: 'timed_out' };
    case 'cancelled': return { ...base, outcome: 'cancelled' };
    case 'output_too_large': return { ...base, outcome: 'output_too_large' };
    default: return bad();
  }
}

/** The daemon's answer, or its refusal sentence (`ApiErrorEnvelope.detail`) as the error. */
async function send(url: string, init: RequestInit): Promise<unknown> {
  const res = await fetch(url, init);
  const text = await res.text();
  let body: unknown = null;
  try { body = text.trim().length > 0 ? JSON.parse(text) : null; } catch { body = null; }
  if (res.ok) return body;
  throw refusal(body, res.status);
}

/** The daemon's refusal sentence as it gave it, else a coded one in the chosen language. */
function refusal(body: unknown, status: number): Error {
  const detail = typeof body === 'object' && body !== null && 'detail' in body && typeof body.detail === 'string' ? body.detail : '';
  return new Error(detail.length > 0 ? detail : translate(getLocale(), 'pluginSlot.refused', { status: String(status) }));
}

/** What a surface of one plugin may ask, through the plugin routes, in one project. */
export function createPluginHostApi(
  baseUrl: string, pluginId: string, projectId: ProjectId | null, openSurface: (surfaceId: string) => void, refreshTick?: number,
): PluginHostApi {
  const at = `${baseUrl.replace(/\/+$/, '')}/api/plugins/${encodeURIComponent(pluginId)}`;
  const needProject = (): Promise<never> => Promise.reject(new Error(translate(getLocale(), 'pluginSlot.openProject')));
  return {
    loadData: async (surface) => {
      if (projectId === null) return needProject();
      const path = surface.data_file.split('/').map(encodeURIComponent).join('/');
      const data = parsePluginViewData(await send(`${at}/data/${path}?project_id=${encodeURIComponent(projectId)}`, { method: 'GET' }));
      return data.kind === surface.view ? data : bad();
    },
    loadJson: async (relPath) => {
      if (projectId === null) return needProject();
      const path = relPath.split('/').map(encodeURIComponent).join('/');
      const res = await fetch(`${at}/data/${path}?project_id=${encodeURIComponent(projectId)}`, { method: 'GET' });
      if (res.status === 404) return null;
      const text = await res.text();
      let body: unknown = null;
      try { body = text.trim().length > 0 ? JSON.parse(text) : null; } catch { body = null; }
      if (!res.ok) throw refusal(body, res.status);
      return body === null ? null : parseJsonValue(body, relPath);
    },
    ...(refreshTick !== undefined ? { refreshTick } : {}),
    runAction: async (actionId, args) => {
      if (projectId === null) return needProject();
      const body = JSON.stringify({ project_id: projectId, arguments: args });
      return parseToolResult(await send(`${at}/actions/${encodeURIComponent(actionId)}`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body }));
    },
    loadTraces: () => Promise.reject(new Error(translate(getLocale(), 'pluginSlot.tracesElsewhere'))),
    openSurface,
  };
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
    <div {...part('plugin-surface')} data-slot={slot} className="space-y-6">
      {selected.map((s) => {
        const host = hosts.get(s.entry.manifest.plugin_id);
        return host === undefined ? null : (
          <PluginSurfaceView key={`${s.entry.manifest.plugin_id}/${s.surface.id}`} selected={s} scope={scope} host={host} getPluginUi={getPluginUi} />
        );
      })}
    </div>
  );
}
