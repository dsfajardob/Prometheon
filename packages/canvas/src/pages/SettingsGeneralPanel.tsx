import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { AfterRestartPolicy } from '@prometheon/contracts';
import { Spec002ApiError } from '@prometheon/domain';
import type { Spec003ApiClient } from '@prometheon/domain';
import { ToggleGroup, ToggleGroupItem } from '@prometheon/ui';

export interface SettingsGeneralPanelProps {
  readonly client: Pick<Spec003ApiClient, 'getGeneralSettings' | 'updateGeneralSettings'>;
}

const CHOICES: readonly { readonly value: AfterRestartPolicy; readonly label: string }[] = [
  { value: 'wait_paused', label: 'Wait paused' },
  { value: 'auto_resume', label: 'Resume on its own' },
];

/** Settings > General: what sessions a restart interrupted do once the app is back. Saved on choice. */
export function SettingsGeneralPanel(props: SettingsGeneralPanelProps): ReactElement {
  const { client } = props;
  const [policy, setPolicy] = useState<AfterRestartPolicy>('wait_paused');
  const [error, setError] = useState<string | null>(null);
  // The choice is locked until the stored one is read and while a save is on its way, so a late
  // answer never overwrites what the person chose.
  const [loaded, setLoaded] = useState<boolean>(false);
  const [saving, setSaving] = useState<boolean>(false);

  useEffect((): (() => void) => {
    let cancelled = false;
    setLoaded(false);
    client.getGeneralSettings?.()
      .then((s): void => { if (!cancelled) setPolicy(s.after_restart_policy); })
      .catch((): void => { if (!cancelled) setError('The settings could not be read.'); })
      .finally((): void => { if (!cancelled) setLoaded(true); });
    return (): void => { cancelled = true; };
  }, [client]);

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
      {error !== null ? <p role="alert" className="text-xs text-status-error">{error}</p> : null}
    </div>
  );
}
