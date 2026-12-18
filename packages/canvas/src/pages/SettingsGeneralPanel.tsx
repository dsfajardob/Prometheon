import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { AfterRestartPolicy } from '@prometheon/contracts';
import { Spec002ApiError } from '@prometheon/domain';
import type { Spec003ApiClient, WorkerApiClient } from '@prometheon/domain';
import { ToggleGroup, ToggleGroupItem } from '@prometheon/ui';

export interface SettingsGeneralPanelProps {
  readonly client: Pick<Spec003ApiClient, 'getGeneralSettings' | 'updateGeneralSettings'>;
  /** The app settings, where Keep this machine awake is kept; the switch stays off and locked without it. */
  readonly settingsClient?: Pick<WorkerApiClient, 'getSettings' | 'patchSettings'> | undefined;
}

const CHOICES: readonly { readonly value: AfterRestartPolicy; readonly label: string }[] = [
  { value: 'wait_paused', label: 'Wait paused' },
  { value: 'auto_resume', label: 'Resume on its own' },
];

/** Settings > General: what sessions a restart interrupted do once the app is back. Saved on choice. */
export function SettingsGeneralPanel(props: SettingsGeneralPanelProps): ReactElement {
  const { client, settingsClient } = props;
  const [policy, setPolicy] = useState<AfterRestartPolicy>('wait_paused');
  const [error, setError] = useState<string | null>(null);
  // The choice is locked until the stored one is read and while a save is on its way, so a late
  // answer never overwrites what the person chose.
  const [loaded, setLoaded] = useState<boolean>(false);
  const [saving, setSaving] = useState<boolean>(false);

  useEffect((): (() => void) => {
    let cancelled = false;
    client.getGeneralSettings?.()
      .then((s): void => { if (!cancelled) setPolicy(s.after_restart_policy); })
      .catch((): void => { if (!cancelled) setError('The settings could not be read.'); })
      .finally((): void => { if (!cancelled) setLoaded(true); });
    return (): void => { cancelled = true; };
  }, [client]);

  // Keep this machine awake while a session runs: off until the stored choice says otherwise.
  const [awake, setAwake] = useState<boolean>(false);
  const [awakeReady, setAwakeReady] = useState<boolean>(false);
  useEffect((): (() => void) => {
    let cancelled = false;
    settingsClient?.getSettings()
      .then((s): void => { if (!cancelled) { setAwake(s.keep_awake_while_running === true); setAwakeReady(true); } })
      .catch((): void => { if (!cancelled) setError('The settings could not be read.'); });
    return (): void => { cancelled = true; };
  }, [settingsClient]);

  const toggleAwake = (on: boolean): void => {
    if (settingsClient === undefined || !awakeReady) return;
    setAwake(on);
    setAwakeReady(false);
    setError(null);
    settingsClient.patchSettings({ keep_awake_while_running: on })
      .then((s): void => { setAwake(s.keep_awake_while_running === true); })
      .catch((): void => { setAwake(!on); setError('The choice could not be saved.'); })
      .finally((): void => { setAwakeReady(true); });
  };

  const choose = (next: string): void => {
    const picked = CHOICES.find((c) => c.value === next)?.value;
    if (!loaded || saving || picked === undefined || picked === policy || client.updateGeneralSettings === undefined) return;
    const before = policy;
    setPolicy(picked);
    setSaving(true);
    setError(null);
    client.updateGeneralSettings({ after_restart_policy: picked })
      .then((s): void => { setPolicy(s.after_restart_policy); })
      .catch((err: unknown): void => {
        setPolicy(before);
        setError(`The choice could not be saved${err instanceof Spec002ApiError ? `: ${err.detail}` : '.'}`);
      })
      .finally((): void => { setSaving(false); });
  };

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-col gap-1">
        <h2 id="settings-section-general-heading" className="text-sm font-semibold tracking-tight text-foreground">General</h2>
        <p className="text-xs leading-relaxed text-muted-foreground">What sessions a restart interrupted do once Prometheon is back.</p>
      </div>
      <div className="flex items-center gap-2 text-xs text-foreground">
        <span className="w-32">After a restart</span>
        <ToggleGroup value={policy} onValueChange={choose} ariaLabel="After a restart" testId="settings-after-restart">
          {CHOICES.map((c) => (
            <ToggleGroupItem key={c.value} value={c.value} disabled={!loaded || saving} testId={`settings-after-restart-${c.value}`}>{c.label}</ToggleGroupItem>
          ))}
        </ToggleGroup>
      </div>
      <label className="flex items-center gap-2 text-xs text-foreground">
        <input
          type="checkbox"
          role="switch"
          data-testid="settings-keep-awake"
          className="accent-primary"
          checked={awake}
          disabled={!awakeReady}
          onChange={(e): void => { toggleAwake(e.currentTarget.checked); }}
        />
        <span>Keep this machine awake while a session runs</span>
        <span className="text-muted-foreground">Triggers start sessions while you are away.</span>
      </label>
      {error !== null ? <p role="alert" className="text-xs text-status-error">{error}</p> : null}
    </div>
  );
}
