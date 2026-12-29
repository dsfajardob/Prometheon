import { useContext, useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import { useShallow } from 'zustand/react/shallow';
import type {
  BrowseDirectoryResponse, PluginCopyFailure, PluginDataUsage, PluginGrantsView, PluginListEntry,
  PluginSettingField, PluginState, PluginUpdatePreview, ProjectId, SettingsSectionProps, Value,
} from '@prometheon/contracts';
import { PluginsApiError, createPluginsApiClient, selectActiveProjectRecord, usePluginsStore, useProjectStore } from '@prometheon/domain';
import { pluginErrorSentence } from './pluginErrorWords';
import type { PluginsApiClient } from '@prometheon/domain';
import {
  ActionMenu, AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
  Button, Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle, DropdownMenuItem, PluginSettingsForm, Protected, getLocale, part, translate, useI18n,
} from '@prometheon/ui';
import type { Locale } from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';
import { PluginGrantsPanel } from './PluginGrantsPanel';
import { PluginInstallBody } from './PluginInstallDialog';
import { PluginUpdateBody, updateIsCurrent, updateIsSameVersionAndPin } from './PluginUpdateDialog';
import { SettingsClientsContext } from './settingsClientsContext';

const STATE_WORD = { on: 'settings.plugins.state.on', off: 'settings.plugins.state.off', needs_approval: 'settings.plugins.state.review', incompatible: 'settings.plugins.state.incompatible' } as const satisfies Record<PluginState, string>;

/** The one state word of a row. */
export function pluginStateWord(entry: PluginListEntry, locale: Locale = getLocale()): string {
  const ready = entry.update_available != null && (entry.state === 'on' || entry.state === 'off');
  return translate(locale, ready ? 'settings.plugins.state.update' : STATE_WORD[entry.state]);
}

const originOf = (e: PluginListEntry, locale: Locale): string => (e.record == null ? translate(locale, 'settings.plugins.bundled') : e.record.pin.kind === 'commit' ? 'Git' : translate(locale, 'settings.plugins.localFolder'));
const projectName = (ws: string): string => ws.split(/[\\/]/).filter((p) => p.length > 0).pop() ?? ws;
const appFields = (schema: readonly PluginSettingField[]): PluginSettingField[] => schema.filter((f) => f.scopes == null || f.scopes.includes('app'));
const sizeText = (bytes: number): string => (bytes < 1024 ? `${String(bytes)} B` : bytes < 1048576 ? `${(bytes / 1024).toFixed(1)} KB` : `${(bytes / 1048576).toFixed(1)} MB`);

type Change = () => Promise<readonly PluginCopyFailure[]>;
type Open =
  | { readonly kind: 'install' }
  | { readonly kind: 'grants'; readonly entry: PluginListEntry; readonly grants: PluginGrantsView }
  | { readonly kind: 'settings'; readonly entry: PluginListEntry }
  | { readonly kind: 'uninstall'; readonly entry: PluginListEntry; readonly usage: readonly PluginDataUsage[] | null }
  | { readonly kind: 'update'; readonly entry: PluginListEntry; readonly preview: PluginUpdatePreview }
  | { readonly kind: 'usage'; readonly entry: PluginListEntry; readonly usage: readonly PluginDataUsage[] };

function SettingsBody(props: { readonly entry: PluginListEntry; readonly client: PluginsApiClient; readonly onDone: () => void; readonly onError: (m: string | null) => void }): ReactElement {
  const { entry, client, onDone, onError } = props;
  const fields = appFields(entry.manifest.settings_schema);
  const keys = new Set(fields.map((f) => f.key));
  // A save replaces the whole map: it sends the values saved for the app plus only the keys
  // edited here, so an untouched field keeps following its default.
  const saved = Object.fromEntries(Object.entries(entry.app_settings ?? {}).filter(([k]) => keys.has(k)));
  const [draft, setDraft] = useState<Record<string, Value>>({});
  const values = { ...saved, ...draft };
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [saving, setSaving] = useState<boolean>(false);
  const { t } = useI18n();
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
      <div className="px-5 py-4">
        <PluginSettingsForm schema={fields} values={values} errors={errors} onChange={(key, value): void => { setDraft((p) => ({ ...p, [key]: value })); }} />
      </div>
      <DialogFooter><Button variant="primary" size="sm" testId="plugin-settings-save" disabled={saving} onClick={(): void => { void save(); }}>{t('plans.save')}</Button></DialogFooter>
    </>
  );
}

function UninstallBody(props: { readonly usage: readonly PluginDataUsage[] | null; readonly busy: boolean; readonly onCancel: () => void; readonly onConfirm: (deleteData: boolean) => void }): ReactElement {
  // Only projects that hold data are listed; null when the sizes could not be read.
  const usage = props.usage?.filter((u) => u.bytes > 0) ?? null;
  const { busy } = props;
  const [deleteData, setDeleteData] = useState<boolean>(false);
  const { t } = useI18n();
  // No size when it could not be read: '0 B' would look like a measurement.
  const bytes = usage?.reduce((sum, u) => sum + u.bytes, 0) ?? null;
  return (
    <>
      <div className="space-y-3 px-5 py-4">
        <AlertDialogDescription>{t('settings.plugins.uninstallBody')}</AlertDialogDescription>
        {usage === null ? <p className="text-xs text-muted-foreground">{t('settings.plugins.sizeUnknown')}</p>
          : usage.length === 0 ? <p className="text-xs text-muted-foreground">{t('settings.plugins.noData')}</p> : (
            <ul className="space-y-1 text-xs" data-testid="plugin-uninstall-projects">
              {usage.map((u) => <li key={u.workspace} className="flex justify-between gap-4"><span className="text-foreground">{projectName(u.workspace)}</span><span className="text-muted-foreground tabular-nums">{sizeText(u.bytes)}</span></li>)}
            </ul>
          )}
        {usage === null || usage.length > 0 ? (
          <label className="flex items-center gap-2 text-xs text-foreground">
            <input {...part('checkbox', { state: { checked: deleteData } })} type="checkbox" checked={deleteData} data-testid="plugin-uninstall-delete-data" className="size-4 accent-primary" onChange={(e): void => { setDeleteData(e.currentTarget.checked); }} />
            {t(usage !== null && usage.length > 1 ? 'settings.plugins.deleteDataMany' : 'settings.plugins.deleteData')}
            {bytes !== null && <span className="text-muted-foreground tabular-nums" data-testid="plugin-uninstall-size">{sizeText(bytes)}</span>}
          </label>
        ) : null}
      </div>
      <AlertDialogFooter>
        <Button variant="ghost" size="sm" testId="plugin-uninstall-cancel" onClick={props.onCancel}>{t('ui.common.cancel')}</Button>
        <Button variant="destructive" size="sm" testId="plugin-uninstall-confirm" disabled={busy} onClick={(): void => { props.onConfirm(deleteData); }}>{t('settings.plugins.uninstall')}</Button>
      </AlertDialogFooter>
    </>
  );
}

export interface PluginsSectionViewProps extends SettingsSectionProps {
  readonly client: PluginsApiClient;
  /** The host folder browser the install dialog opens; from `SettingsClientsContext` in the app. */
  readonly onBrowseDirectory?: ((path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>) | undefined;
  /** The open project for per-project grant answers; defaults to `useProjectStore`. */
  readonly activeProject?: { readonly id: ProjectId; readonly name: string } | null | undefined;
}

/** Settings → Plugins: installed plugins with one switch each, the bundled ones under Available, and install. */
export function PluginsSectionView(props: PluginsSectionViewProps): ReactElement {
  const { client, focusedEntryId, onBrowseDirectory } = props;
  const storeProject = useProjectStore((s) =>
    props.activeProject !== undefined ? null : selectActiveProjectRecord(s),
  );
  const activeProject = props.activeProject !== undefined ? props.activeProject : storeProject;
  const { installed, available, loaded, error, copyFailures } = usePluginsStore(
    useShallow((s) => ({
      installed: s.installed,
      available: s.available,
      loaded: s.loaded,
      error: s.error,
      copyFailures: s.copyFailures,
    })),
  );
  const [open, setOpen] = useState<Open | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const { t, locale } = useI18n();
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
  const uninstall = async (entry: PluginListEntry, deleteData: boolean): Promise<void> => {
    const { plugin_id: id, name } = entry.manifest;
    if (await act(id, name, async () => { await client.uninstall(id, deleteData); return []; })) close();
  };
  const errorLine = notice !== null ? <p role="alert" data-testid="plugins-error" className="text-xs text-destructive">{notice}</p> : null;

  const row = (entry: PluginListEntry, controls: ReactNode): ReactElement => {
    const { plugin_id: id, name, version } = entry.manifest;
    return (
      <li key={id} data-plugin-id={id} data-testid={`plugin-row-${id}`} className="flex items-start justify-between gap-6 py-3">
        <div className="min-w-0 flex-1">
          <p className="text-sm font-medium text-foreground">{name} <span className="text-xs font-normal text-muted-foreground tabular-nums">{version}</span></p>
          <p className="text-xs text-muted-foreground">{originOf(entry, locale)} · <span data-testid={`plugin-state-${id}`}>{pluginStateWord(entry, locale)}</span></p>
          {(entry.state === 'needs_approval' || entry.state === 'incompatible') && entry.state_reason != null
            ? <p className="text-xs text-muted-foreground" data-testid={`plugin-reason-${id}`}>{entry.state_reason}</p> : null}
          {entry.env.length > 0 ? (
            <p className="mt-1 flex flex-wrap gap-x-3 text-xs text-muted-foreground" data-testid={`plugin-env-${id}`}>
              {entry.env.map((v) => <span key={v.name}><span className="font-mono">{v.name}</span> {t(v.is_set ? 'settings.plugins.envSet' : 'settings.plugins.envNotSet')}</span>)}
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
    const hasGrants = (entry.grants?.requested.length ?? 0) > 0;
    const openGrants = (): void => {
      void load(id, async () => ({ kind: 'grants', entry, grants: await client.getGrants(id, activeProject?.id) }));
    };
    const openUpdate = (): void => {
      void load(id, async () => ({ kind: 'update', entry, preview: await client.previewUpdate(id) }));
    };
    return (
      <>
        {entry.state === 'needs_approval' ? (
          <Button variant="secondary" size="sm" testId={`plugin-review-${id}`} disabled={waiting} onClick={openUpdate}>
            {t('settings.plugins.review')}
          </Button>
        ) : null}
        {hasGrants ? (
          <Button variant="secondary" size="sm" testId={`plugin-grants-${id}`} disabled={waiting} onClick={openGrants}>
            {t('settings.plugins.grants')}
          </Button>
        ) : null}
        <ActionMenu ariaLabel={t('project.moreActions', { name })} testId={`plugin-menu-${id}`}>
          {hasGrants ? <DropdownMenuItem disabled={waiting} testId={`plugin-open-grants-${id}`} onSelect={openGrants}>{t('settings.plugins.grants')}</DropdownMenuItem> : null}
          {appFields(entry.manifest.settings_schema).length > 0 ? <DropdownMenuItem disabled={waiting} testId={`plugin-open-settings-${id}`} onSelect={(): void => { setOpen({ kind: 'settings', entry }); }}>{t('settings.plugins.settings')}</DropdownMenuItem> : null}
          <DropdownMenuItem disabled={waiting} testId={`plugin-update-${id}`} onSelect={openUpdate}>{t('settings.plugins.checkUpdates')}</DropdownMenuItem>
          {entry.record?.previous_pin != null ? <DropdownMenuItem disabled={waiting} testId={`plugin-rollback-${id}`} onSelect={(): void => { void act(id, name, async () => (await client.rollback(id)).copy_failures ?? []); }}>{t('settings.plugins.rollBack')}</DropdownMenuItem> : null}
          <DropdownMenuItem disabled={waiting} testId={`plugin-usage-${id}`} onSelect={(): void => { void load(id, async () => ({ kind: 'usage', entry, usage: await client.dataUsage(id) })); }}>{t('settings.plugins.dataUsage')}</DropdownMenuItem>
          <DropdownMenuItem disabled={waiting} destructive testId={`plugin-uninstall-${id}`} onSelect={(): void => { void load(id, async () => ({ kind: 'uninstall', entry, usage: await client.dataUsage(id).catch(() => null) })); }}>{t('settings.plugins.uninstall')}</DropdownMenuItem>
        </ActionMenu>
        <input
          {...part('switch', { state: { checked: on } })}
          type="checkbox" role="switch" aria-checked={on} checked={on} aria-busy={waiting} aria-label={t('settings.plugins.switch', { name })} data-testid={`plugin-switch-${id}`}
          disabled={waiting || (entry.state !== 'on' && entry.state !== 'off')} className="size-4 accent-primary disabled:opacity-50"
          onChange={(e): void => {
            const enabled = e.currentTarget.checked;
            void act(id, name, async () => (await client.setEnablement(id, { scope: { kind: 'app' }, enabled })).copy_failures ?? [], enabled);
          }}
        />
      </>
    );
  };

  // `notice`: what a plugin may do, asked before install or update; that dialog is locked (D-099).
  const dialog = ((): { readonly title: string; readonly body: ReactNode; readonly notice: boolean } | null => {
    if (open === null) return null;
    switch (open.kind) {
      case 'install':
        return {
          title: t('settings.entry.plugins-install'),
          body: <PluginInstallBody client={client} busy={pending.has('install')} act={(name, change): Promise<boolean> => act('install', name, change)} onDone={close} onCancel={close} onError={setNotice} onBrowseDirectory={onBrowseDirectory} />,
          notice: true,
        };
      case 'grants':
        return {
          title: t('settings.plugins.grantsTitle', { name: open.entry.manifest.name }),
          body: (
            <PluginGrantsPanel
              key={open.entry.manifest.plugin_id}
              pluginId={open.entry.manifest.plugin_id}
              initial={open.grants}
              activeProject={activeProject}
              client={client}
              onChanged={async (): Promise<void> => { await usePluginsStore.getState().refresh(client); }}
              onError={setNotice}
            />
          ),
          notice: true,
        };
      case 'settings':
        return { title: t('settings.plugins.settingsTitle', { name: open.entry.manifest.name }), body: <SettingsBody entry={open.entry} client={client} onDone={close} onError={setNotice} />, notice: false };
      case 'uninstall':
        return null;
      case 'update': {
        const { entry, preview } = open;
        const { plugin_id: id, name } = entry.manifest;
        const title = updateIsCurrent(preview)
          ? t('settings.plugins.upToDate', { name })
          : updateIsSameVersionAndPin(preview)
            ? t('settings.plugins.reviewTitle', { name })
            : t('settings.plugins.updateTo', { name, version: preview.to_version });
        return {
          title,
          body: <PluginUpdateBody entry={entry} preview={preview} client={client} busy={pending.has(id)} act={(change): Promise<boolean> => act(id, name, change)} onDone={close} onCancel={close} />,
          notice: true,
        };
      }
      case 'usage':
        return {
          title: t('settings.plugins.dataTitle', { name: open.entry.manifest.name }),
          body: (
            <div className="px-5 py-4">
              {open.usage.length === 0 ? <p className="text-xs text-muted-foreground">{t('settings.plugins.noDataAny')}</p> : (
                <ul className="space-y-1 text-xs" data-testid="plugin-usage-list">
                  {open.usage.map((u) => <li key={u.workspace} className="flex justify-between gap-4"><span className="text-foreground">{projectName(u.workspace)}</span><span className="text-muted-foreground tabular-nums">{sizeText(u.bytes)}</span></li>)}
                </ul>
              )}
            </div>
          ),
          notice: false,
        };
      default:
        return open satisfies never;
    }
  })();

  // A notice puts it in a box-less locked element inside the dialog's open gate: the dialog is a
  // fixed overlay, so nothing moves.
  const dialogShell = (
    <DialogContent testId="plugins-dialog">
      <DialogHeader><DialogTitle>{dialog?.title ?? ''}</DialogTitle></DialogHeader>
      <div className="flex flex-col">
        {dialog?.body}
        {errorLine !== null ? <div className="px-5 pb-3">{errorLine}</div> : null}
      </div>
    </DialogContent>
  );

  return (
    <div className="flex max-w-2xl flex-col" data-testid="settings-section-plugins">
      <div className="flex items-center justify-between gap-6 py-3">
        <p className="text-xs text-muted-foreground">{t('settings.plugins.intro')}</p>
        <Button variant="primary" size="sm" testId="plugins-install" onClick={(): void => { setNotice(null); setOpen({ kind: 'install' }); }}>{t('settings.entry.plugins-install')}</Button>
      </div>
      {open === null ? errorLine : null}
      {error !== null ? <p className="text-xs text-destructive">{error}</p> : null}
      {copyFailures !== null ? (
        <p className="text-xs text-muted-foreground" data-testid="plugins-copy-failures">
          {t('settings.plugins.copyFailed', { name: copyFailures.name, projects: copyFailures.failures.map((f) => projectName(f.workspace)).join(', ') })}
        </p>
      ) : null}
      {loaded && installed.length === 0 && available.length === 0 && error === null
        ? <p className="py-3 text-sm text-muted-foreground" data-testid="plugins-empty">{t('settings.plugins.empty')}</p> : null}
      <ul className="flex flex-col">{installed.map((e) => row(e, controlsOf(e)))}</ul>
      {available.length > 0 ? (
        <section className="mt-4" data-testid="plugins-available">
          <h3 className="text-xs font-medium text-muted-foreground">{t('settings.plugins.available')}</h3>
          <ul className="flex flex-col">{available.map((e) => row(e, null))}</ul>
        </section>
      ) : null}
      <Dialog open={dialog !== null} onOpenChange={(isOpen): void => { if (!isOpen) close(); }}>
        {dialog?.notice === true ? <Protected level="locked" as="div">{dialogShell}</Protected> : dialogShell}
      </Dialog>
      <AlertDialog open={open?.kind === 'uninstall'} onOpenChange={(isOpen): void => { if (!isOpen) close(); }}>
        <AlertDialogContent testId="plugin-uninstall-dialog">
          {open?.kind === 'uninstall' ? (
            <>
              <AlertDialogHeader><AlertDialogTitle>{t('settings.plugins.uninstallTitle', { name: open.entry.manifest.name })}</AlertDialogTitle></AlertDialogHeader>
              <div className="flex flex-col">
                <UninstallBody usage={open.usage} busy={pending.has(open.entry.manifest.plugin_id)} onCancel={close} onConfirm={(d): void => { void uninstall(open.entry, d); }} />
                {errorLine !== null ? <div className="px-5 pb-3">{errorLine}</div> : null}
              </div>
            </>
          ) : null}
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}

export default function PluginsSection(props: SettingsSectionProps): ReactElement {
  const client = useMemo<PluginsApiClient>(() => createPluginsApiClient(resolveApiBaseUrl()), []);
  const { onBrowseDirectory } = useContext(SettingsClientsContext);
  return <PluginsSectionView {...props} client={client} onBrowseDirectory={onBrowseDirectory} />;
}
