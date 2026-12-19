import { useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type {
  PluginCopyFailure, PluginDataUsage, PluginListEntry, PluginPreview, PluginSettingField,
  PluginSourceRequest, PluginState, PluginTrustReview, PluginUpdatePreview, SettingsSectionProps, Value,
} from '@prometheon/contracts';
import { PluginsApiError, createPluginsApiClient, pluginErrorSentence, usePluginsStore } from '@prometheon/domain';
import type { PluginsApiClient } from '@prometheon/domain';
import {
  ActionMenu, Button, Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle,
  DropdownMenuItem, Input, PluginSettingsForm, pluginSettingDefaults,
} from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';

const STATE_WORD: Readonly<Record<PluginState, string>> = { on: 'On', off: 'Off', needs_approval: 'Needs review', incompatible: 'Not compatible' };

/** The one state word of a row. */
export function pluginStateWord(entry: PluginListEntry): string {
  const ready = entry.update_available != null && (entry.state === 'on' || entry.state === 'off');
  return ready ? 'Update ready' : STATE_WORD[entry.state];
}

const originOf = (e: PluginListEntry): string => (e.record == null ? 'Bundled' : e.record.pin.kind === 'commit' ? 'Git' : 'Local folder');
const projectName = (ws: string): string => ws.split(/[\\/]/).filter((p) => p.length > 0).pop() ?? ws;
const appFields = (schema: readonly PluginSettingField[]): PluginSettingField[] => schema.filter((f) => f.scopes == null || f.scopes.includes('app'));
const sizeText = (bytes: number): string => (bytes < 1024 ? `${String(bytes)} B` : bytes < 1048576 ? `${(bytes / 1024).toFixed(1)} KB` : `${(bytes / 1048576).toFixed(1)} MB`);

/** What a plugin asks for, by kind; never a value. */
function asksOf(r: PluginTrustReview): [string, string][] {
  const rows: [string, string][] = [
    ['Runs', r.runs.join(', ')], ['Reads env var names', r.reads_env.join(', ')], ['Network', r.network_hosts.join(', ')],
    ['Host grants', r.uses_grants.join(', ')], ['Writes', r.writes.join(', ')], ['Spends CLI quota', r.spends_quota ? 'Yes' : ''],
  ];
  return rows.filter(([, v]) => v.length > 0);
}

function Asks(props: { readonly review: PluginTrustReview }): ReactElement {
  const rows = asksOf(props.review);
  if (rows.length === 0) return <p className="text-xs text-muted-foreground">It asks for nothing beyond its own data folder.</p>;
  return (
    <dl className="grid grid-cols-[9rem_1fr] gap-x-3 gap-y-1 text-xs" data-testid="plugin-asks">
      {rows.map(([k, v]) => [<dt key={`${k}-k`} className="text-muted-foreground">{k}</dt>, <dd key={`${k}-v`} className="font-mono text-foreground">{v}</dd>])}
    </dl>
  );
}

type Change = () => Promise<readonly PluginCopyFailure[]>;
type Open =
  | { readonly kind: 'install' }
  | { readonly kind: 'settings'; readonly entry: PluginListEntry }
  | { readonly kind: 'uninstall'; readonly entry: PluginListEntry; readonly usage: readonly PluginDataUsage[] | null }
  | { readonly kind: 'update'; readonly entry: PluginListEntry; readonly preview: PluginUpdatePreview }
  | { readonly kind: 'usage'; readonly entry: PluginListEntry; readonly usage: readonly PluginDataUsage[] };

function InstallBody(props: { readonly client: PluginsApiClient; readonly busy: boolean; readonly act: (name: string, c: Change) => Promise<boolean>; readonly onDone: () => void; readonly onError: (m: string | null) => void }): ReactElement {
  const { client, busy, act, onDone, onError } = props;
  const [looking, setLooking] = useState<boolean>(false);
  const [location, setLocation] = useState<string>('');
  const [preview, setPreview] = useState<{ readonly source: PluginSourceRequest; readonly result: PluginPreview } | null>(null);
  const look = async (): Promise<void> => {
    const loc = location.trim();
    const source: PluginSourceRequest = /^(https?:|ssh:|git@)/.test(loc) ? { kind: 'git', url: loc } : { kind: 'local_folder', path: loc };
    if (looking) return;
    onError(null); setLooking(true);
    try { setPreview({ source, result: await client.preview(source) }); } catch (err: unknown) { onError(pluginErrorSentence(err)); } finally { setLooking(false); }
  };
  const ok = preview !== null && preview.result.compatibility.status === 'compatible' && preview.result.pin != null;
  const install = async (): Promise<void> => {
    if (preview === null) return;
    const { source, result } = preview;
    if (await act(result.manifest.name, async () => { await client.install({ source, approved_review_hash: result.review_hash, expected_pin: result.pin ?? null }); return []; })) onDone();
  };
  return (
    <div className="space-y-3">
      <Input value={location} placeholder="Folder path or Git URL" ariaLabel="Folder path or Git URL" testId="plugin-install-location" onChange={(e): void => { setLocation(e.currentTarget.value); setPreview(null); }} />
      {preview !== null ? (
        <div className="space-y-2" data-testid="plugin-install-preview">
          <p className="text-sm text-foreground">{preview.result.manifest.name} <span className="text-xs text-muted-foreground tabular-nums">{preview.result.manifest.version}</span></p>
          {ok ? <Asks review={preview.result.trust_review} /> : <p className="text-xs text-muted-foreground">Not compatible with this app.</p>}
        </div>
      ) : null}
      <DialogFooter>
        {preview === null
          ? <Button variant="primary" size="sm" testId="plugin-install-preview-button" disabled={looking || location.trim().length === 0} onClick={(): void => { void look(); }}>Look at it</Button>
          : <Button variant="primary" size="sm" testId="plugin-install-confirm" disabled={busy || !ok} onClick={(): void => { void install(); }}>Install</Button>}
      </DialogFooter>
    </div>
  );
}

function SettingsBody(props: { readonly entry: PluginListEntry; readonly client: PluginsApiClient; readonly onDone: () => void; readonly onError: (m: string | null) => void }): ReactElement {
  const { entry, client, onDone, onError } = props;
  const fields = appFields(entry.manifest.settings_schema);
  const keys = new Set(fields.map((f) => f.key));
  // Opens from the values saved for the app over the defaults: a save replaces the whole map.
  const [values, setValues] = useState<Record<string, Value>>(() => ({
    ...pluginSettingDefaults(fields), ...Object.fromEntries(Object.entries(entry.app_settings ?? {}).filter(([k]) => keys.has(k))),
  }));
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [saving, setSaving] = useState<boolean>(false);
  const save = async (): Promise<void> => {
    if (saving) return;
    setErrors({}); onError(null); setSaving(true);
    try {
      await client.setSettings(entry.manifest.plugin_id, { scope: { kind: 'app' }, settings: values });
      // The list carries the saved values the form opens from next time: read it again first,
      // or a later save would put the old values back (a save replaces the whole map).
      await usePluginsStore.getState().refresh(client);
      onDone();
    } catch (err: unknown) {
      const refused = (err instanceof PluginsApiError ? err.fields : []).map((f): [string, string] => [f.field.replace(/^settings\./, ''), f.message]);
      const beside = refused.filter(([k]) => keys.has(k));
      if (beside.length > 0) setErrors(Object.fromEntries(beside)); else onError(pluginErrorSentence(err));
    } finally { setSaving(false); }
  };
  return (
    <>
      <PluginSettingsForm schema={fields} values={values} errors={errors} onChange={(key, value): void => { setValues((p) => ({ ...p, [key]: value })); }} />
      <DialogFooter><Button variant="primary" size="sm" testId="plugin-settings-save" disabled={saving} onClick={(): void => { void save(); }}>Save</Button></DialogFooter>
    </>
  );
}

function UninstallBody(props: { readonly usage: readonly PluginDataUsage[] | null; readonly busy: boolean; readonly onConfirm: (deleteData: boolean) => void }): ReactElement {
  const [deleteData, setDeleteData] = useState<boolean>(false);
  // No size when it could not be read: '0 B' would look like a measurement.
  const bytes = props.usage?.reduce((sum, u) => sum + u.bytes, 0) ?? null;
  return (
    <>
      <DialogDescription>It is removed from the app. Its data stays in your projects unless you delete it too.</DialogDescription>
      <label className="flex items-center gap-2 text-xs text-foreground">
        <input type="checkbox" checked={deleteData} data-testid="plugin-uninstall-delete-data" className="size-4 accent-primary" onChange={(e): void => { setDeleteData(e.currentTarget.checked); }} />
        Also delete its data{bytes !== null && <span className="text-muted-foreground tabular-nums" data-testid="plugin-uninstall-size">{sizeText(bytes)}</span>}
      </label>
      <DialogFooter><Button variant="destructive" size="sm" testId="plugin-uninstall-confirm" disabled={props.busy} onClick={(): void => { props.onConfirm(deleteData); }}>Uninstall</Button></DialogFooter>
    </>
  );
}

export interface PluginsSectionViewProps extends SettingsSectionProps {
  readonly client: PluginsApiClient;
}

/** Settings → Plugins: installed plugins with one switch each, the bundled ones under Available, and install. */
export function PluginsSectionView(props: PluginsSectionViewProps): ReactElement {
  const { client, focusedEntryId } = props;
  const { installed, available, loaded, error, copyFailures } = usePluginsStore();
  const [open, setOpen] = useState<Open | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  useEffect((): void => { void usePluginsStore.getState().refresh(client); }, [client]);
  useEffect((): void => {
    if (focusedEntryId === null || !loaded) return;
    const id = focusedEntryId.split(':')[1];
    const row = Array.from(document.querySelectorAll<HTMLElement>('[data-plugin-id]')).find((el) => el.dataset['pluginId'] === id);
    row?.scrollIntoView?.({ block: 'center' });
  }, [focusedEntryId, loaded]);

  const close = (): void => { setOpen(null); setNotice(null); };
  // One request at a time per plugin id (and 'install'); the value is a switch's target, else null.
  const pendingRef = useRef<Map<string, boolean | null>>(new Map());
  const [pending, setPending] = useState<ReadonlyMap<string, boolean | null>>(new Map());
  const busy = async (key: string, target: boolean | null, work: () => Promise<void>): Promise<boolean> => {
    if (pendingRef.current.has(key)) return false;
    const mark = (): void => { setPending(new Map(pendingRef.current)); };
    pendingRef.current.set(key, target); mark(); setNotice(null);
    try { await work(); return true; } catch (err: unknown) { setNotice(pluginErrorSentence(err)); return false; } finally { pendingRef.current.delete(key); mark(); }
  };
  const act = (key: string, name: string, change: Change, target: boolean | null = null): Promise<boolean> =>
    busy(key, target, () => usePluginsStore.getState().apply(client, name, change));
  const load = (key: string, make: () => Promise<Open>): Promise<boolean> => busy(key, null, async () => { setOpen(await make()); });
  const errorLine = notice !== null ? <p role="alert" data-testid="plugins-error" className="text-xs text-destructive">{notice}</p> : null;

  const row = (entry: PluginListEntry, controls: ReactNode): ReactElement => {
    const { plugin_id: id, name, version } = entry.manifest;
    return (
      <li key={id} data-plugin-id={id} data-testid={`plugin-row-${id}`} className="flex items-start justify-between gap-6 py-3">
        <div className="min-w-0 flex-1">
          <p className="text-sm font-medium text-foreground">{name} <span className="text-xs font-normal text-muted-foreground tabular-nums">{version}</span></p>
          <p className="text-xs text-muted-foreground">{originOf(entry)} · <span data-testid={`plugin-state-${id}`}>{pluginStateWord(entry)}</span></p>
          {(entry.state === 'needs_approval' || entry.state === 'incompatible') && entry.state_reason != null
            ? <p className="text-xs text-muted-foreground" data-testid={`plugin-reason-${id}`}>{entry.state_reason}</p> : null}
          {entry.env.length > 0 ? (
            <p className="mt-1 flex flex-wrap gap-x-3 text-xs text-muted-foreground" data-testid={`plugin-env-${id}`}>
              {entry.env.map((v) => <span key={v.name}><span className="font-mono">{v.name}</span> {v.is_set ? 'set' : 'not set'}</span>)}
            </p>
          ) : null}
        </div>
        <div className="flex shrink-0 items-center gap-2">{controls}</div>
      </li>
    );
  };

  const controlsOf = (entry: PluginListEntry): ReactNode => {
    const { plugin_id: id, name } = entry.manifest;
    const waiting = pending.has(id);
    const target = pending.get(id);
    const on = typeof target === 'boolean' ? target : entry.state === 'on';
    return (
      <>
        <ActionMenu ariaLabel={`More actions for ${name}`} testId={`plugin-menu-${id}`}>
          {appFields(entry.manifest.settings_schema).length > 0 ? <DropdownMenuItem disabled={waiting} testId={`plugin-open-settings-${id}`} onSelect={(): void => { setOpen({ kind: 'settings', entry }); }}>Settings</DropdownMenuItem> : null}
          <DropdownMenuItem disabled={waiting} testId={`plugin-update-${id}`} onSelect={(): void => { void load(id, async () => ({ kind: 'update', entry, preview: await client.previewUpdate(id) })); }}>Update</DropdownMenuItem>
          {entry.record?.previous_pin != null ? <DropdownMenuItem disabled={waiting} testId={`plugin-rollback-${id}`} onSelect={(): void => { void act(id, name, async () => (await client.rollback(id)).copy_failures ?? []); }}>Roll back</DropdownMenuItem> : null}
          <DropdownMenuItem disabled={waiting} testId={`plugin-usage-${id}`} onSelect={(): void => { void load(id, async () => ({ kind: 'usage', entry, usage: await client.dataUsage(id) })); }}>Data usage</DropdownMenuItem>
          <DropdownMenuItem disabled={waiting} destructive testId={`plugin-uninstall-${id}`} onSelect={(): void => { void load(id, async () => ({ kind: 'uninstall', entry, usage: await client.dataUsage(id).catch(() => null) })); }}>Uninstall</DropdownMenuItem>
        </ActionMenu>
        <input
          type="checkbox" role="switch" aria-checked={on} checked={on} aria-busy={waiting} aria-label={`${name} on for the app`} data-testid={`plugin-switch-${id}`}
          disabled={waiting || (entry.state !== 'on' && entry.state !== 'off')} className="size-4 accent-primary disabled:opacity-50"
          onChange={(e): void => {
            const enabled = e.currentTarget.checked;
            void act(id, name, async () => (await client.setEnablement(id, { scope: { kind: 'app' }, enabled })).copy_failures ?? [], enabled);
          }}
        />
      </>
    );
  };

  const dialog = ((): { readonly title: string; readonly body: ReactNode } | null => {
    if (open === null) return null;
    switch (open.kind) {
      case 'install':
        return { title: 'Install a plugin', body: <InstallBody client={client} busy={pending.has('install')} act={(name, change): Promise<boolean> => act('install', name, change)} onDone={close} onError={setNotice} /> };
      case 'settings':
        return { title: `${open.entry.manifest.name} settings`, body: <SettingsBody entry={open.entry} client={client} onDone={close} onError={setNotice} /> };
      case 'uninstall': {
        const { plugin_id: id, name } = open.entry.manifest;
        const confirm = async (deleteData: boolean): Promise<void> => { if (await act(id, name, async () => { await client.uninstall(id, deleteData); return []; })) close(); };
        return { title: `Uninstall ${name}?`, body: <UninstallBody usage={open.usage} busy={pending.has(id)} onConfirm={(d): void => { void confirm(d); }} /> };
      }
      case 'update': {
        const { entry, preview } = open;
        const same = preview.from_version === preview.to_version && JSON.stringify(preview.from_pin) === JSON.stringify(preview.to_pin);
        const apply = async (): Promise<void> => {
          const req = { apply: true, approved_review_hash: preview.review_hash ?? null, expected_pin: preview.to_pin };
          if (await act(entry.manifest.plugin_id, entry.manifest.name, async () => (await client.applyUpdate(entry.manifest.plugin_id, req)).copy_failures ?? [])) close();
        };
        return {
          title: same ? `${entry.manifest.name} is up to date` : `Update ${entry.manifest.name} to ${preview.to_version}?`,
          body: same ? null : (
            <>
              {preview.diff.widens ? <><DialogDescription>This version asks for more:</DialogDescription><Asks review={preview.diff.added} /></> : null}
              <DialogFooter><Button variant="primary" size="sm" testId="plugin-update-confirm" disabled={pending.has(entry.manifest.plugin_id) || preview.compatibility.status !== 'compatible'} onClick={(): void => { void apply(); }}>Update</Button></DialogFooter>
            </>
          ),
        };
      }
      case 'usage':
        return {
          title: `${open.entry.manifest.name} data`,
          body: open.usage.length === 0 ? <p className="text-xs text-muted-foreground">No data in any project.</p> : (
            <ul className="space-y-1 text-xs" data-testid="plugin-usage-list">
              {open.usage.map((u) => <li key={u.workspace} className="flex justify-between gap-4"><span className="text-foreground">{projectName(u.workspace)}</span><span className="text-muted-foreground tabular-nums">{sizeText(u.bytes)}</span></li>)}
            </ul>
          ),
        };
      default:
        return open satisfies never;
    }
  })();

  return (
    <div className="flex max-w-2xl flex-col" data-testid="settings-section-plugins">
      <div className="flex items-center justify-between gap-6 py-3">
        <p className="text-xs text-muted-foreground">Plugins are off until you turn them on. Nothing here runs plugin code.</p>
        <Button variant="primary" size="sm" testId="plugins-install" onClick={(): void => { setNotice(null); setOpen({ kind: 'install' }); }}>Install a plugin</Button>
      </div>
      {open === null ? errorLine : null}
      {error !== null ? <p className="text-xs text-destructive">{error}</p> : null}
      {copyFailures !== null ? (
        <p className="text-xs text-muted-foreground" data-testid="plugins-copy-failures">
          {`${copyFailures.name}: its files could not be prepared in ${copyFailures.failures.map((f) => projectName(f.workspace)).join(', ')}; it still works in your other projects.`}
        </p>
      ) : null}
      {loaded && installed.length === 0 && available.length === 0 && error === null
        ? <p className="py-3 text-sm text-muted-foreground" data-testid="plugins-empty">No plugins yet. Install one from a folder or a Git URL.</p> : null}
      <ul className="flex flex-col">{installed.map((e) => row(e, controlsOf(e)))}</ul>
      {available.length > 0 ? (
        <section className="mt-4" data-testid="plugins-available">
          <h3 className="text-xs font-medium text-muted-foreground">Available</h3>
          <ul className="flex flex-col">{available.map((e) => row(e, null))}</ul>
        </section>
      ) : null}
      <Dialog open={dialog !== null} onOpenChange={(isOpen): void => { if (!isOpen) close(); }}>
        <DialogContent testId="plugins-dialog">
          <DialogHeader><DialogTitle>{dialog?.title ?? ''}</DialogTitle></DialogHeader>
          <div className="space-y-3">{dialog?.body}{errorLine}</div>
        </DialogContent>
      </Dialog>
    </div>
  );
}

export default function PluginsSection(props: SettingsSectionProps): ReactElement {
  const client = useMemo<PluginsApiClient>(() => createPluginsApiClient(resolveApiBaseUrl()), []);
  return <PluginsSectionView {...props} client={client} />;
}
