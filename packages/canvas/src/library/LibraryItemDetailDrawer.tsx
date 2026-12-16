import { useState } from 'react';
import type { ReactElement } from 'react';
import type {
  LibraryScannedItem, LibrarySourceRecord, LibrarySupportLevel,
  PluginSettingField, ProjectId, Value,
} from '@prometheon/contracts';
import type { UpdatePluginSettingsPayload } from '@prometheon/domain';
import { Badge, Button, DrawerShell, Input } from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';

export interface LibraryItemDetailDrawerProps {
  readonly item: LibraryScannedItem | null;
  readonly sources: readonly LibrarySourceRecord[];
  readonly activeProjectId?: ProjectId | undefined;
  readonly saving: boolean;
  readonly onClose: () => void;
  readonly onSavePluginSettings: (pluginId: string, payload: UpdatePluginSettingsPayload) => Promise<boolean>;
}

const SUPPORT_TONE: Record<LibrarySupportLevel, BadgeTone> = { Native: 'success', PromptFallback: 'warning', None: 'neutral' };

function buildInitialSettings(schema: readonly PluginSettingField[]): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const f of schema) {
    out[f.key] = f.default_value !== undefined && f.default_value !== null
      ? f.default_value : f.field_type === 'boolean' ? false : f.field_type === 'integer' ? (f.min ?? 0) : '';
  }
  return out;
}

const readStr = (val: unknown, fb: Value | null | undefined): string =>
  typeof val === 'string' ? val : typeof fb === 'string' ? fb : '';
const readNum = (val: unknown, fb: Value | null | undefined): number =>
  typeof val === 'number' && Number.isFinite(val) ? val : typeof fb === 'number' && Number.isFinite(fb) ? fb : 0;
const readBool = (val: unknown, fb: Value | null | undefined): boolean =>
  typeof val === 'boolean' ? val : typeof fb === 'boolean' ? fb : false;

function LibraryItemDetailBody(props: Omit<LibraryItemDetailDrawerProps, 'item'> & { readonly item: LibraryScannedItem }): ReactElement {
  const { item, sources, activeProjectId, saving, onClose, onSavePluginSettings } = props;
  const manifest = item.plugin_manifest ?? null;
  const [pluginEnabled, setPluginEnabled] = useState<boolean>(item.enabled);
  const [settings, setSettings] = useState<Record<string, unknown>>(
    () => (manifest !== null ? buildInitialSettings(manifest.settings_schema) : {}),
  );
  const [savedNotice, setSavedNotice] = useState<boolean>(false);
  const pinnedCommit = sources.find((s) => s.id === item.source_id)?.pinned_commit ?? null;

  async function handleSavePlugin(): Promise<void> {
    if (manifest === null) return;
    setSavedNotice(false);
    const payload: UpdatePluginSettingsPayload = {
      enabled: pluginEnabled,
      settings,
      ...(activeProjectId !== undefined ? { project_id: activeProjectId } : {}),
    };
    if (await onSavePluginSettings(manifest.plugin_id, payload)) setSavedNotice(true);
  }

  return (
    <DrawerShell title={item.name} subtitle={item.rel_path} testId="library-item-detail-drawer" onClose={onClose}>
      <div className="space-y-4">
        <div className="flex flex-wrap items-center gap-2 text-xs">
          <Badge tone={item.kind === 'Plugin' ? 'accent' : 'neutral'}>{item.kind}</Badge>
          <span className="text-muted-foreground tabular-nums">{`${String(item.usage_count)} uses`}</span>
          {pinnedCommit !== null ? <span className="font-mono text-muted-foreground tabular-nums">{`commit ${pinnedCommit.slice(0, 7)}`}</span> : null}
        </div>
        {item.description.length > 0 ? <p className="text-xs leading-relaxed text-muted-foreground">{item.description}</p> : null}
        {item.warnings.length > 0 ? <div className="flex flex-wrap gap-1.5">{item.warnings.map((w) => <Badge key={w} tone="warning">{w}</Badge>)}</div> : null}
        {item.env_names.length > 0 ? (
          <section className="space-y-1.5">
            <h3 className="text-xs font-medium text-foreground">Required environment variables</h3>
            <div className="flex flex-wrap gap-1.5">{item.env_names.map((n) => <Badge key={n} variant="outline" className="font-mono">{n}</Badge>)}</div>
          </section>
        ) : null}
        {item.cli_support.length > 0 ? (
          <section className="space-y-1.5">
            <h3 className="text-xs font-medium text-foreground">CLI support</h3>
            <div className="flex flex-wrap gap-1.5">
              {item.cli_support.map((c) => <Badge key={c.harness_id} tone={SUPPORT_TONE[c.level]}>{`${c.harness_id}: ${c.level}`}</Badge>)}
            </div>
          </section>
        ) : null}
        {manifest !== null ? (
          <section data-testid="plugin-settings-section" className="space-y-3 rounded-lg border border-border bg-card p-3">
            <div className="flex items-center justify-between gap-2">
              <div className="min-w-0">
                <h3 className="truncate text-xs font-semibold text-card-foreground">{manifest.name}</h3>
                <p className="font-mono text-[11px] text-muted-foreground tabular-nums">{`v${manifest.version}`}</p>
              </div>
              <label className="flex cursor-pointer items-center gap-1.5 text-xs text-foreground select-none">
                <input
                  type="checkbox" data-testid="plugin-enabled-toggle" checked={pluginEnabled}
                  onChange={(e): void => { setPluginEnabled(e.currentTarget.checked); setSavedNotice(false); }}
                  className="size-3.5 rounded-xs border-input bg-card accent-primary"
                />
                <span>Enabled</span>
              </label>
            </div>
            {manifest.capabilities.length > 0 ? (
              <div className="flex flex-wrap gap-1.5">{manifest.capabilities.map((c) => <Badge key={c} tone="info">{c}</Badge>)}</div>
            ) : null}
            {manifest.settings_schema.length > 0 ? (
              <div className="space-y-2.5">
                {manifest.settings_schema.map((field) => (
                  <div key={field.key} className="space-y-1">
                    {field.field_type === 'boolean' ? (
                      <label className="flex cursor-pointer items-center gap-2 text-xs text-foreground select-none">
                        <input
                          type="checkbox" data-testid={`plugin-setting-${field.key}`}
                          checked={readBool(settings[field.key], field.default_value)}
                          onChange={(e): void => { const v = e.currentTarget.checked; setSettings((p) => ({ ...p, [field.key]: v })); setSavedNotice(false); }}
                          className="size-3.5 rounded-xs border-input bg-card accent-primary"
                        />
                        <span>{field.label}</span>
                      </label>
                    ) : field.field_type === 'integer' ? (
                      <label className="block space-y-1">
                        <span className="text-xs font-medium text-foreground">{field.label}</span>
                        <Input
                          type="number" step={1} min={field.min ?? undefined} max={field.max ?? undefined}
                          testId={`plugin-setting-${field.key}`} ariaLabel={field.label}
                          value={readNum(settings[field.key], field.default_value)}
                          onChange={(e): void => {
                            const parsed = Number.parseInt(e.currentTarget.value, 10);
                            let next = Number.isNaN(parsed) ? 0 : parsed;
                            if (field.min !== undefined && field.min !== null) next = Math.max(field.min, next);
                            if (field.max !== undefined && field.max !== null) next = Math.min(field.max, next);
                            setSettings((p) => ({ ...p, [field.key]: next })); setSavedNotice(false);
                          }}
                        />
                      </label>
                    ) : (
                      <label className="block space-y-1">
                        <span className="text-xs font-medium text-foreground">{field.label}</span>
                        <Input
                          type="text" testId={`plugin-setting-${field.key}`} ariaLabel={field.label}
                          value={readStr(settings[field.key], field.default_value)}
                          onChange={(e): void => { const v = e.currentTarget.value; setSettings((p) => ({ ...p, [field.key]: v })); setSavedNotice(false); }}
                        />
                      </label>
                    )}
                    {field.description ? <p className="text-[11px] text-muted-foreground">{field.description}</p> : null}
                  </div>
                ))}
              </div>
            ) : null}
            <div className="flex items-center justify-between gap-2 pt-1">
              {savedNotice ? <span className="text-xs text-status-success">Saved</span> : <span />}
              <Button variant="primary" size="sm" testId="plugin-settings-save" disabled={saving} onClick={(): void => { void handleSavePlugin(); }}>
                Save plugin settings
              </Button>
            </div>
          </section>
        ) : null}
        {item.content_preview ? (
          <section className="space-y-1.5">
            <h3 className="text-xs font-medium text-foreground">Preview</h3>
            <pre className="max-h-64 overflow-auto rounded-md border border-border bg-muted p-2.5 font-mono text-xs text-foreground">{item.content_preview}</pre>
          </section>
        ) : null}
      </div>
    </DrawerShell>
  );
}

export function LibraryItemDetailDrawer(props: LibraryItemDetailDrawerProps): ReactElement | null {
  const { item, ...rest } = props;
  if (item === null) return null;
  return <LibraryItemDetailBody key={item.id} item={item} {...rest} />;
}
