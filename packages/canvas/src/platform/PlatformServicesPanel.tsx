import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { CapabilityAvailability, KeepAwakeStatus, OsKind, PlatformCapabilities, PlatformCapability } from '@prometheon/contracts';
import { capabilityAvailability, useAppSettingsStore } from '@prometheon/domain';
import type { PlatformApiClient } from '@prometheon/domain';
import { Alert, AlertDescription, AlertTitle, Badge, Button, SettingRow } from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';

/** The anchor other screens link to (Diagnostics): the panel's element id and its Settings search entry. */
export const PLATFORM_SETTINGS_ANCHOR = 'settings-platform';

const OS_LABELS: Readonly<Record<OsKind, string>> = {
  macos: 'macOS', windows: 'Windows', linux: 'Linux', other: 'this operating system',
};

const CAPABILITY_LABELS: Readonly<Record<PlatformCapability, string>> = {
  process_tree: 'Stopping a CLI with everything it started',
  data_dir: 'A folder for the app’s data',
  keep_awake: 'Keeping the computer awake',
  notifications: 'Desktop notifications',
  open_path: 'Opening folders',
  open_url: 'Opening links in your browser',
};

const STATUS: Readonly<Record<CapabilityAvailability['status'], { readonly label: string; readonly tone: BadgeTone }>> = {
  supported: { label: 'Available', tone: 'success' },
  fallback: { label: 'Limited', tone: 'warning' },
  unsupported: { label: 'Not available', tone: 'neutral' },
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

/** This computer: what the OS provides, the keep-awake preference and the app's data folder. One quiet list. */
export function PlatformServicesPanel(props: PlatformServicesPanelProps): ReactElement {
  const { client, getDataFolder } = props;
  const { report, failed } = useCapabilities(client);
  const [awake, setAwake] = useState<KeepAwakeStatus | null>(null);
  const [saving, setSaving] = useState<boolean>(false);
  const [awakeError, setAwakeError] = useState<string | null>(null);
  const [folder, setFolder] = useState<string | null>(null);
  const [openNote, setOpenNote] = useState<string | null>(null);

  useEffect((): (() => void) => {
    let live = true;
    client.getKeepAwake().then((s) => { if (live) setAwake(s); }, (err: unknown) => { if (live) setAwakeError(errorText(err, 'The setting could not be read.')); });
    getDataFolder?.().then((path) => { if (live) setFolder(path); }, () => { /* No folder row rather than a made-up path. */ });
    return (): void => { live = false; };
  }, [client, getDataFolder]);

  const toggle = async (on: boolean): Promise<void> => {
    setSaving(true);
    setAwakeError(null);
    try {
      setAwake(await client.setKeepAwake(on));
    } catch (err: unknown) {
      setAwakeError(errorText(err, 'The setting could not be saved.'));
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
      setOpenNote(errorText(err, 'The folder could not be opened.'));
    }
  };

  const awakeReason = awake === null ? null : availabilityReason(awake.availability);
  const missingTools = (report?.host_tools ?? []).filter((t) => !t.found);

  return (
    <div id={PLATFORM_SETTINGS_ANCHOR} className="flex max-w-2xl flex-col gap-1" data-testid="platform-services-panel">
      <h2 id="settings-section-platform-heading" className="text-sm font-semibold tracking-tight text-foreground">This computer</h2>
      <p className="text-xs text-muted-foreground" data-testid="platform-os">
        {report !== null ? `Prometheon runs on ${OS_LABELS[report.os]}.` : failed ? 'What this computer provides could not be read.' : 'Reading what this computer provides…'}
      </p>
      <SettingRow
        label="Keep the computer awake while sessions run"
        description="Off by default. The computer may sleep again as soon as no session runs."
        source="app_default" error={awakeError} testId="platform-keep-awake"
      >
        {(control) => (
          <input
            {...control} type="checkbox" role="switch" aria-checked={awake?.while_running ?? false} checked={awake?.while_running ?? false}
            disabled={awake === null || saving} data-testid="platform-keep-awake-switch" className="size-4 accent-primary disabled:opacity-50"
            onChange={(e): void => { void toggle(e.currentTarget.checked); }}
          />
        )}
      </SettingRow>
      {awakeReason !== null ? <p className="-mt-2 pb-2 text-xs text-muted-foreground" data-testid="platform-keep-awake-notice">{awakeReason}</p> : null}
      {getDataFolder !== undefined && folder !== null ? (
        <SettingRow label="Data folder" description="Settings and the definitions of your agents and flows." source="app_default" error={openNote} testId="platform-data-folder">
          <span className="max-w-72 truncate font-mono text-xs text-foreground" title={folder}>{folder}</span>
          <Button variant="ghost" size="xs" testId="platform-open-data-folder" onClick={(): void => { void openFolder(folder); }}>Open data folder</Button>
        </SettingRow>
      ) : null}
      {report !== null ? (
        <ul className="flex flex-col gap-2 py-3" data-testid="platform-capabilities">
          {report.capabilities.map(({ capability, availability }) => {
            const reason = availabilityReason(availability);
            return (
              <li key={capability} className="flex flex-col gap-0.5" data-testid={`platform-capability-${capability}`} data-status={availability.status}>
                <span className="flex items-center justify-between gap-4 text-sm text-foreground">
                  {CAPABILITY_LABELS[capability]}
                  <Badge tone={STATUS[availability.status].tone}>{STATUS[availability.status].label}</Badge>
                </span>
                {reason !== null ? <span className="text-xs text-muted-foreground">{reason}</span> : null}
              </li>
            );
          })}
          {missingTools.map((tool) => (
            <li key={tool.name} className="text-xs text-muted-foreground" data-testid={`platform-missing-tool-${tool.name}`}>
              <span className="font-mono text-foreground">{tool.name}</span> is not installed. To get {CAPABILITY_LABELS[tool.capability].toLowerCase()}, install it yourself with your system’s package manager; Prometheon installs nothing.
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
  const enabled = useAppSettingsStore((s) => s.settings.notifications?.enabled === true);
  const availability = report === null ? null : capabilityAvailability(report, 'notifications');
  const reason = availability === null ? null : availabilityReason(availability);
  if (!enabled || reason === null) return null;
  return (
    <Alert testId="home-browser-only-notifications">
      <AlertTitle>Notifications show in this browser only</AlertTitle>
      <AlertDescription>Keep a Prometheon tab open to see them. {reason}</AlertDescription>
    </Alert>
  );
}
