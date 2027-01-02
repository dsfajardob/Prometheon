import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { CapabilityAvailability, KeepAwakeStatus, OsKind, PlatformCapabilities, PlatformCapability } from '@prometheon/contracts';
import { capabilityAvailability, useAppSettingsStore } from '@prometheon/domain';
import type { PlatformApiClient } from '@prometheon/domain';
import { Alert, AlertDescription, AlertTitle, Badge, Button, SettingRow, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { BadgeTone, MessageKey } from '@prometheon/ui';

/** The anchor other screens link to (Diagnostics): the panel's element id and its Settings search entry. */
export const PLATFORM_SETTINGS_ANCHOR = 'settings-platform';

const OS_LABELS: Readonly<Record<OsKind, MessageKey>> = {
  macos: 'platform.os.macos', windows: 'platform.os.windows', linux: 'platform.os.linux', other: 'platform.os.other',
};

const CAPABILITY_LABELS: Readonly<Record<PlatformCapability, MessageKey>> = {
  process_tree: 'platform.capability.process_tree',
  data_dir: 'platform.capability.data_dir',
  keep_awake: 'platform.capability.keep_awake',
  notifications: 'platform.capability.notifications',
  open_path: 'platform.capability.open_path',
  open_url: 'platform.capability.open_url',
};

/** The badge of a service that is limited or missing; an available one shows no row. */
const STATUS: Readonly<Record<Exclude<CapabilityAvailability['status'], 'supported'>, { readonly label: MessageKey; readonly tone: BadgeTone }>> = {
  fallback: { label: 'platform.status.fallback', tone: 'warning' },
  unsupported: { label: 'platform.status.unsupported', tone: 'neutral' },
};

/** The plain reason a service is limited or missing; none when it is available. */
export function availabilityReason(availability: CapabilityAvailability): string | null {
  switch (availability.status) {
    case 'supported': return null;
    case 'fallback': return availability.note;
    case 'unsupported': return availability.manual_guidance;
    default: return availability satisfies never;
  }
}

function errorText(err: unknown, fallback: string): string {
  return err instanceof Error && err.message.trim().length > 0 ? err.message : fallback;
}

/** Reads what this computer provides once; null until read or when it could not be read. */
function useCapabilities(client: Pick<PlatformApiClient, 'getCapabilities'>): { readonly report: PlatformCapabilities | null; readonly failed: boolean } {
  const [state, setState] = useState<{ readonly report: PlatformCapabilities | null; readonly failed: boolean }>({ report: null, failed: false });
  useEffect((): (() => void) => {
    let live = true;
    client.getCapabilities().then(
      (report) => { if (live) setState({ report, failed: false }); },
      () => { if (live) setState({ report: null, failed: true }); },
    );
    return (): void => { live = false; };
  }, [client]);
  return state;
}

export interface PlatformServicesPanelProps {
  readonly client: PlatformApiClient;
  /** The app's data folder as the daemon reports it; without one no folder row shows. */
  readonly getDataFolder?: (() => Promise<string>) | undefined;
}

/** This computer: the keep-awake preference, the app's data folder, and only the services that are limited or missing. */
export function PlatformServicesPanel(props: PlatformServicesPanelProps): ReactElement {
  const { client, getDataFolder } = props;
  const { report, failed } = useCapabilities(client);
  const [awake, setAwake] = useState<KeepAwakeStatus | null>(null);
  const [saving, setSaving] = useState<boolean>(false);
  const [awakeError, setAwakeError] = useState<string | null>(null);
  const [folder, setFolder] = useState<string | null>(null);
  const [openNote, setOpenNote] = useState<string | null>(null);
  const { t } = useI18n();

  useEffect((): (() => void) => {
    let live = true;
    client.getKeepAwake().then((s) => { if (live) setAwake(s); }, (err: unknown) => { if (live) setAwakeError(errorText(err, translate(getLocale(), 'platform.readFailed'))); });
    getDataFolder?.().then((path) => { if (live) setFolder(path); }, () => { /* No folder row rather than a made-up path. */ });
    return (): void => { live = false; };
  }, [client, getDataFolder]);

  const toggle = async (on: boolean): Promise<void> => {
    setSaving(true);
    setAwakeError(null);
    try {
      setAwake(await client.setKeepAwake(on));
    } catch (err: unknown) {
      setAwakeError(errorText(err, t('platform.saveFailed')));
    } finally {
      setSaving(false);
    }
  };

  const openFolder = async (path: string): Promise<void> => {
    setOpenNote(null);
    try {
      const outcome = await client.open({ target: 'path', path });
      setOpenNote(outcome.outcome === 'opened' ? null : outcome.outcome === 'failed' ? outcome.reason : outcome.manual_guidance);
    } catch (err: unknown) {
      setOpenNote(errorText(err, t('platform.openFailed')));
    }
  };

  const awakeReason = awake === null ? null : availabilityReason(awake.availability);
  const limited = (report?.capabilities ?? []).flatMap(({ capability, availability }) => {
    const reason = availabilityReason(availability);
    return availability.status === 'supported' || reason === null ? [] : [{ capability, status: availability.status, reason }];
  });
  // Keep-awake already shows its reason under its switch.
  const listed = limited.filter((c) => c.capability !== 'keep_awake' || awakeReason === null);

  return (
    <div id={PLATFORM_SETTINGS_ANCHOR} className="flex max-w-2xl flex-col gap-1" data-testid="platform-services-panel">
      <h2 id="settings-section-platform-heading" className="text-sm font-semibold tracking-tight text-foreground">{t('settings.entry.platform')}</h2>
      <p className="text-xs text-muted-foreground" data-testid="platform-os">
        {report !== null ? t('platform.runsOn', { os: t(OS_LABELS[report.os]) }) : t(failed ? 'platform.capsFailed' : 'platform.capsReading')}
        {report !== null && limited.length === 0 ? <span data-testid="platform-all-available">{` ${t('platform.allAvailable')}`}</span> : null}
      </p>
      <SettingRow
        label={t('settingsGeneral.keepAwake')}
        description={t('platform.keepAwakeHint')}
        source="app_default" error={awakeError} testId="platform-keep-awake"
      >
        {(control) => (
          <input
            {...control} {...part('switch', { state: { checked: awake?.while_running ?? false } })} type="checkbox" role="switch" aria-checked={awake?.while_running ?? false} checked={awake?.while_running ?? false}
            disabled={awake === null || saving} data-testid="platform-keep-awake-switch" className="size-4 accent-primary disabled:opacity-50"
            onChange={(e): void => { void toggle(e.currentTarget.checked); }}
          />
        )}
      </SettingRow>
      {awakeReason !== null ? <p className="-mt-2 pb-2 text-xs text-muted-foreground" data-testid="platform-keep-awake-notice">{awakeReason}</p> : null}
      {getDataFolder !== undefined && folder !== null ? (
        <SettingRow label={t('diagnostics.group.data_dir')} description={t('platform.dataFolderHint')} source="app_default" error={openNote} testId="platform-data-folder">
          {(control) => (
            <>
              <output {...control} className="max-w-72 truncate font-mono text-xs text-muted-foreground" title={folder} data-testid="platform-data-folder-path">{folder}</output>
              <Button variant="ghost" size="xs" testId="platform-open-data-folder" onClick={(): void => { void openFolder(folder); }}>{t('platform.openDataFolder')}</Button>
            </>
          )}
        </SettingRow>
      ) : null}
      {listed.length > 0 ? (
        <ul className="flex flex-col gap-2 py-3" data-testid="platform-capabilities">
          {listed.map(({ capability, status, reason }) => (
            <li key={capability} className="flex flex-col gap-0.5" data-testid={`platform-capability-${capability}`} data-status={status}>
              <span className="flex items-center justify-between gap-4 text-sm text-foreground">
                {t(CAPABILITY_LABELS[capability])}
                <Badge tone={STATUS[status].tone}>{t(STATUS[status].label)}</Badge>
              </span>
              <span className="text-xs text-muted-foreground">{reason}</span>
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}

/** On Home: notifications the person turned on show in this browser only, because the computer has no desktop ones. */
export function BrowserOnlyNotificationsNotice(props: { readonly client: Pick<PlatformApiClient, 'getCapabilities'> }): ReactElement | null {
  const { report } = useCapabilities(props.client);
  const { t } = useI18n();
  const enabled = useAppSettingsStore((s) => s.settings.notifications?.enabled === true);
  const availability = report === null ? null : capabilityAvailability(report, 'notifications');
  const reason = availability === null ? null : availabilityReason(availability);
  if (!enabled || reason === null) return null;
  return (
    <Alert testId="home-browser-only-notifications">
      <AlertTitle>{t('platform.browserOnlyTitle')}</AlertTitle>
      <AlertDescription>{t('platform.browserOnlyHint', { reason })}</AlertDescription>
    </Alert>
  );
}
