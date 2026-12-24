import { useContext, useState } from 'react';
import type { ReactElement } from 'react';
import type { NotificationKind, NotificationPreferences, SettingsSectionProps } from '@prometheon/contracts';
import {
  NOTIFICATION_KINDS,
  browserNotificationPort,
  createDesktopNotifier,
  resolveNotificationPreferences,
  useAppSettingsStore,
} from '@prometheon/domain';
import type { NotificationPermissionState } from '@prometheon/domain';
import { Button, SettingRow } from '@prometheon/ui';
import type { SettingRowControlProps } from '@prometheon/ui';
import { SettingsClientsContext } from './SettingsPage';

const notifier = createDesktopNotifier(browserNotificationPort());

const PERMISSION_TEXT: Readonly<Record<NotificationPermissionState, string>> = {
  granted: 'Allowed',
  denied: 'Blocked in the browser',
  default: 'Not asked yet',
  unsupported: 'Not available here',
};

const KIND_LABELS: Readonly<Record<NotificationKind, string>> = {
  needs_you: 'Something needs you',
  session_ended: 'A session ended',
  quota_exhausted: 'A CLI is out of quota or everybody waits for a plan',
};

const SWITCH_CLASS = 'size-4 accent-primary disabled:opacity-50';

function Switch(props: { readonly control?: SettingRowControlProps; readonly checked: boolean; readonly disabled: boolean; readonly testId: string; readonly onChange: (on: boolean) => void }): ReactElement {
  const { control, checked, disabled, testId, onChange } = props;
  return (
    <input
      {...control} type="checkbox" role="switch" aria-checked={checked} checked={checked} disabled={disabled}
      data-testid={testId} className={SWITCH_CLASS} onChange={(e): void => { onChange(e.currentTarget.checked); }}
    />
  );
}

/** Notifications: desktop notifications through the browser, each kind and the sound; saved on change. */
export default function NotificationsSection(props: SettingsSectionProps): ReactElement {
  const { focusedEntryId } = props;
  const { workerClient } = useContext(SettingsClientsContext);
  const saved = useAppSettingsStore((s) => s.settings.notifications ?? null);
  const prefs = resolveNotificationPreferences(saved);
  const [permission, setPermission] = useState<NotificationPermissionState>(notifier.permission);
  const disabled = workerClient == null;
  // The daemon merges the group key by key, so only the changed key is sent.
  const save = (changes: NotificationPreferences): void => {
    if (workerClient != null) void useAppSettingsStore.getState().patch(workerClient, { notifications: changes });
  };
  // Asks the browser from this click only; a blocked or missing permission is never asked.
  const ask = async (): Promise<void> => { setPermission(await notifier.requestPermission()); };
  const toggleKind = (kind: NotificationKind, on: boolean): void => {
    save({ kinds: NOTIFICATION_KINDS.filter((k) => (k === kind ? on : prefs.kinds.includes(k))) });
  };

  return (
    <div className="flex max-w-2xl flex-col" data-testid="settings-section-notifications">
      <SettingRow
        label="Desktop notifications" description="Shown by your browser while Prometheon is open. Off until you turn them on."
        source={saved?.enabled != null ? 'user' : 'app_default'} testId="settings-notifications-enabled" focused={focusedEntryId === 'notifications-enabled'}
      >
        {(control) => (
          <div className="flex items-center gap-3">
            <span className="text-sm text-muted-foreground" data-testid="settings-notifications-permission">{PERMISSION_TEXT[permission]}</span>
            {permission === 'default' && (
              <Button variant="ghost" size="sm" testId="settings-notifications-ask" onClick={(): void => { void ask(); }}>Ask the browser</Button>
            )}
            <Switch
              control={control} checked={prefs.enabled} disabled={disabled} testId="settings-notifications-enabled-switch"
              onChange={(on): void => { save({ enabled: on }); if (on) void ask(); }}
            />
          </div>
        )}
      </SettingRow>
      <SettingRow
        label="Notify me when" description="Nothing is shown while you are looking at that session."
        source={saved?.kinds != null ? 'user' : 'app_default'} testId="settings-notifications-kinds" focused={focusedEntryId === 'notifications-kinds'}
      >
        <div className="flex flex-col gap-2">
          {NOTIFICATION_KINDS.map((kind) => (
            <label key={kind} className="flex items-center gap-2 text-sm text-foreground">
              <Switch
                checked={prefs.kinds.includes(kind)} disabled={disabled || !prefs.enabled} testId={`settings-notifications-kind-${kind}`}
                onChange={(on): void => { toggleKind(kind, on); }}
              />
              {KIND_LABELS[kind]}
            </label>
          ))}
        </div>
      </SettingRow>
      <SettingRow
        label="Sound" description="A short chime with each notification."
        source={saved?.sound != null ? 'user' : 'app_default'} testId="settings-notifications-sound" focused={focusedEntryId === 'notifications-sound'}
      >
        {(control) => (
          <Switch
            control={control} checked={prefs.sound} disabled={disabled || !prefs.enabled} testId="settings-notifications-sound-switch"
            onChange={(on): void => { save({ sound: on }); }}
          />
        )}
      </SettingRow>
      <div className="flex justify-end py-3">
        <Button
          variant="outline" size="sm" testId="settings-notifications-test" disabled={permission !== 'granted'}
          onClick={(): void => { notifier.sendTest(prefs.sound); }}
        >
          Send a test
        </Button>
      </div>
    </div>
  );
}
