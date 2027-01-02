import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import { Spec002ApiError } from '@prometheon/domain';
import type { WorkerApiClient } from '@prometheon/domain';
import { Button, Input, getLocale, translate, useI18n } from '@prometheon/ui';

/** The daemon's defaults when the settings do not say (`DEFAULT_STALL_WARN_MINUTES` / `DEFAULT_STALL_STOP_MINUTES`). */
export const DEFAULT_STALL_WARN_MINUTES = 5;
export const DEFAULT_STALL_STOP_MINUTES = 15;

export interface GeneralGuardSettingsProps {
  readonly workerClient: Pick<WorkerApiClient, 'getSettings' | 'patchSettings'>;
  readonly onDirtyChange?: ((dirty: boolean) => void) | undefined;
}

interface StallMinutes {
  readonly warn: string;
  readonly stop: string;
}

function wholeMinutes(text: string): number | null {
  const value = Number(text.trim());
  return Number.isInteger(value) && value >= 1 ? value : null;
}

/** Settings > Stall guard: how long a silent agent runs before its node warns, and before it is stopped. */
export function GeneralGuardSettings(props: GeneralGuardSettingsProps): ReactElement {
  const { workerClient, onDirtyChange } = props;
  const { t } = useI18n();
  const initial: StallMinutes = { warn: String(DEFAULT_STALL_WARN_MINUTES), stop: String(DEFAULT_STALL_STOP_MINUTES) };
  const [saved, setSaved] = useState<StallMinutes>(initial);
  const [draft, setDraft] = useState<StallMinutes>(initial);
  const [saving, setSaving] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);
  const dirty = draft.warn.trim() !== saved.warn || draft.stop.trim() !== saved.stop;

  useEffect((): (() => void) => {
    let cancelled = false;
    workerClient.getSettings().then((settings) => {
      if (cancelled) return;
      const read: StallMinutes = {
        warn: String(settings.stall_warn_minutes ?? DEFAULT_STALL_WARN_MINUTES),
        stop: String(settings.stall_stop_minutes ?? DEFAULT_STALL_STOP_MINUTES),
      };
      setSaved(read);
      setDraft(read);
    }).catch((): void => { if (!cancelled) setError(translate(getLocale(), 'settingsGeneral.readFailed')); });
    return (): void => { cancelled = true; };
  }, [workerClient]);
  useEffect((): void => { onDirtyChange?.(dirty); }, [dirty, onDirtyChange]);

  const save = async (): Promise<void> => {
    const warn = wholeMinutes(draft.warn);
    const stop = wholeMinutes(draft.stop);
    if (warn === null || stop === null) { setError(translate(getLocale(), 'stallGuard.minutesInvalid')); return; }
    if (stop <= warn) { setError(translate(getLocale(), 'stallGuard.stopAfterWarn')); return; }
    setSaving(true);
    setError(null);
    try {
      const next = await workerClient.patchSettings({ stall_warn_minutes: warn, stall_stop_minutes: stop });
      const stored: StallMinutes = {
        warn: String(next.stall_warn_minutes ?? DEFAULT_STALL_WARN_MINUTES),
        stop: String(next.stall_stop_minutes ?? DEFAULT_STALL_STOP_MINUTES),
      };
      setSaved(stored);
      setDraft(stored);
    } catch (err: unknown) {
      setError(err instanceof Spec002ApiError ? (err.fields[0]?.message ?? err.detail) : translate(getLocale(), 'stallGuard.saveFailed'));
    } finally {
      setSaving(false);
    }
  };

  const field = (key: keyof StallMinutes, label: string): ReactElement => (
    <label className="flex items-center gap-2 text-xs text-foreground">
      <span className="w-32">{label}</span>
      <Input
        type="number" min={1} step={1} value={draft[key]} ariaLabel={label} ariaInvalid={error !== null}
        testId={`stall-${key}-minutes`} className="h-8 w-20 text-xs tabular-nums"
        onChange={(event): void => { const text = event.target.value; setDraft((prev) => ({ ...prev, [key]: text })); setError(null); }}
      />
      <span className="text-muted-foreground">{t('stallGuard.minutes')}</span>
    </label>
  );

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-col gap-1">
        <h2 id="settings-section-stall-guard-heading" className="text-sm font-semibold tracking-tight text-foreground">{t('stallGuard.title')}</h2>
        <p className="text-xs leading-relaxed text-muted-foreground">{t('stallGuard.lead')}</p>
      </div>
      <div className="flex flex-col gap-2">
        {field('warn', t('stallGuard.warn'))}
        {field('stop', t('stallGuard.stop'))}
      </div>
      {dirty ? (
        <div>
          <Button type="button" size="sm" variant="primary" testId="stall-guard-save" disabled={saving} onClick={(): void => { void save(); }}>{t('builder.save')}</Button>
        </div>
      ) : null}
      {error !== null ? <p role="alert" className="text-xs text-status-error">{error}</p> : null}
    </div>
  );
}
