import { useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import { DEFAULT_KEPT_ROUNDS } from '@prometheon/contracts';
import type { AfterRestartPolicy, ConcurrencySettings, HarnessOverview } from '@prometheon/contracts';
import { Spec002ApiError } from '@prometheon/domain';
import type { Spec003ApiClient, WorkerApiClient } from '@prometheon/domain';
import { Input, ToggleGroup, ToggleGroupItem, getLocale, translate, useI18n } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';

export interface SettingsGeneralPanelProps {
  readonly client: Pick<
    Spec003ApiClient,
    'getGeneralSettings' | 'updateGeneralSettings' | 'getConcurrencySettings' | 'updateConcurrencySettings'
  >;
  /** The CLI harnesses the daemon knows (`GET /api/harnesses`): one cap row each. */
  readonly harnesses: readonly HarnessOverview[];
  /** The app settings, where Keep this machine awake is kept; the switch stays off and locked without it. */
  readonly settingsClient?: Pick<WorkerApiClient, 'getSettings' | 'patchSettings'> | undefined;
}

/** The daemon's defaults for a cap the settings file leaves out. */
const DEFAULT_GLOBAL_CAP = 4;
const DEFAULT_LOCAL_MODEL_CAP = 1;

type CapsClient = Pick<Spec003ApiClient, 'getConcurrencySettings' | 'updateConcurrencySettings'>;

/** A whole number of 1 or more, or `null` for an empty field; `undefined` when it is neither. */
function readCap(text: string): number | null | undefined {
  const trimmed = text.trim();
  if (trimmed.length === 0) return null;
  const n = Number(trimmed);
  return Number.isInteger(n) && n >= 1 ? n : undefined;
}

function capText(n: number | undefined): string {
  return n === undefined ? '' : String(n);
}

/** How many agents run at once: over everything, per CLI harness and on a local model. Saved when a field is left. */
function ConcurrencyCaps(props: { readonly client: CapsClient; readonly harnesses: readonly HarnessOverview[] }): ReactElement | null {
  const { client, harnesses } = props;
  const { t } = useI18n();
  const [caps, setCapsState] = useState<ConcurrencySettings | null>(null);
  // The newest caps once edited, edits not yet answered included, so a quick second edit builds on the first.
  const latest = useRef<ConcurrencySettings | null>(null);
  const saves = useRef<number>(0);
  const setCaps = (next: ConcurrencySettings): void => {
    latest.current = next;
    setCapsState(next);
  };
  const [drafts, setDrafts] = useState<Readonly<Record<string, string>>>({});
  const [error, setError] = useState<string | null>(null);

  useEffect((): (() => void) => {
    let cancelled = false;
    client.getConcurrencySettings?.()
      .then((s): void => { if (!cancelled) setCapsState(s); })
      .catch((): void => { if (!cancelled) setError(translate(getLocale(), 'settingsGeneral.limitsReadFailed')); });
    return (): void => { cancelled = true; };
  }, [client]);

  if (client.getConcurrencySettings === undefined) return null;

  const stored = (key: string): string => {
    if (caps === null) return '';
    if (key === 'global') return capText(caps.global_max_workers ?? DEFAULT_GLOBAL_CAP);
    if (key === 'local') return capText(caps.local_model_max_workers ?? DEFAULT_LOCAL_MODEL_CAP);
    return capText(caps.per_harness_caps?.[key.slice('harness:'.length)]);
  };

  const save = (key: string): void => {
    const text = drafts[key];
    setDrafts(({ [key]: _left, ...rest }) => rest);
    const current = latest.current ?? caps;
    if (current === null || text === undefined || text === stored(key) || client.updateConcurrencySettings === undefined) return;
    const cap = readCap(text);
    // An empty overall or local field goes back to its default; an empty CLI row leaves only the overall limit.
    if (cap === undefined) {
      setError(translate(getLocale(), 'settingsGeneral.capInvalid'));
      return;
    }
    let patch: ConcurrencySettings;
    if (key === 'global') patch = { global_max_workers: cap ?? DEFAULT_GLOBAL_CAP };
    else if (key === 'local') patch = { local_model_max_workers: cap ?? DEFAULT_LOCAL_MODEL_CAP };
    else {
      const { [key.slice('harness:'.length)]: _old, ...others } = current.per_harness_caps ?? {};
      patch = { per_harness_caps: cap === null ? others : { ...others, [key.slice('harness:'.length)]: cap } };
    }
    setError(null);
    setCaps({ ...current, ...patch });
    saves.current += 1;
    const ticket = saves.current;
    client.updateConcurrencySettings(patch)
      // Only the answer to the newest save is taken: an older one lacks the later edits.
      .then((s): void => { if (ticket === saves.current) setCaps(s); })
      .catch((err: unknown): void => {
        setError(err instanceof Spec002ApiError ? translate(getLocale(), 'settingsGeneral.capSaveFailedDetail', { detail: err.detail }) : translate(getLocale(), 'pause.cost.saveFailed'));
        void client.getConcurrencySettings?.().then(setCaps).catch((): void => {});
      });
  };

  const row = (key: string, label: string, placeholder?: string): ReactElement => (
    <label key={key} className="flex items-center gap-2 text-xs text-foreground">
      <span className="w-32 truncate">{label}</span>
      <Input
        type="number"
        min={1}
        step={1}
        value={drafts[key] ?? stored(key)}
        disabled={caps === null}
        ariaLabel={label}
        testId={`settings-cap-${key}`}
        className="w-20 tabular-nums"
        onChange={(e): void => { const value = e.target.value; setDrafts((d) => ({ ...d, [key]: value })); }}
        onBlur={(): void => { save(key); }}
        onKeyDown={(e): void => { if (e.key === 'Enter') save(key); }}
        {...(placeholder !== undefined ? { placeholder } : {})}
      />
    </label>
  );

  return (
    <div className="flex flex-col gap-2" data-testid="settings-concurrency">
      <p className="text-xs leading-relaxed text-muted-foreground">{t('settingsGeneral.capsLead')}</p>
      {row('global', t('settingsGeneral.capAll'))}
      {harnesses.map((h) => row(`harness:${h.descriptor.harness_id}`, h.descriptor.display_name, t('settingsGeneral.capNone')))}
      {row('local', t('settingsGeneral.capLocal'))}
      {error !== null ? <p role="alert" className="text-xs text-status-error">{error}</p> : null}
    </div>
  );
}

const CHOICES: readonly { readonly value: AfterRestartPolicy; readonly label: MessageKey }[] = [
  { value: 'wait_paused', label: 'settingsGeneral.waitPaused' },
  { value: 'auto_resume', label: 'settingsGeneral.autoResume' },
];

/**
 * Settings > General: what sessions a restart interrupted do once the app is back (saved on
 * choice), how many rounds of a session keep their details, and how many agents run at once.
 */
export function SettingsGeneralPanel(props: SettingsGeneralPanelProps): ReactElement {
  const { client, harnesses, settingsClient } = props;
  const { t } = useI18n();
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
      .catch((): void => { if (!cancelled) setError(translate(getLocale(), 'settingsGeneral.readFailed')); })
      .finally((): void => { if (!cancelled) setLoaded(true); });
    return (): void => { cancelled = true; };
  }, [client]);

  // Keep this machine awake while a session runs: off until the stored choice says otherwise.
  const [awake, setAwake] = useState<boolean>(false);
  const [awakeReady, setAwakeReady] = useState<boolean>(false);
  // Rounds kept in full: the stored number, `null` when the settings leave it to the default; `undefined` until read.
  const [kept, setKept] = useState<number | null | undefined>(undefined);
  const [keptDraft, setKeptDraft] = useState<string | null>(null);
  useEffect((): (() => void) => {
    let cancelled = false;
    settingsClient?.getSettings()
      .then((s): void => { if (!cancelled) { setAwake(s.keep_awake_while_running === true); setAwakeReady(true); setKept(s.kept_rounds ?? null); } })
      .catch((): void => { if (!cancelled) setError(translate(getLocale(), 'settingsGeneral.readFailed')); });
    return (): void => { cancelled = true; };
  }, [settingsClient]);

  const toggleAwake = (on: boolean): void => {
    if (settingsClient === undefined || !awakeReady) return;
    setAwake(on);
    setAwakeReady(false);
    setError(null);
    settingsClient.patchSettings({ keep_awake_while_running: on })
      .then((s): void => { setAwake(s.keep_awake_while_running === true); })
      .catch((): void => { setAwake(!on); setError(translate(getLocale(), 'summary.saveFailed')); })
      .finally((): void => { setAwakeReady(true); });
  };

  const keptText = kept === undefined ? '' : String(kept ?? DEFAULT_KEPT_ROUNDS);
  const saveKept = (): void => {
    const text = keptDraft;
    setKeptDraft(null);
    if (settingsClient === undefined || kept === undefined || text === null || text === keptText) return;
    // An empty field goes back to the default; 0 or a fraction is refused here, as the daemon refuses it.
    const rounds = readCap(text);
    if (rounds === undefined || (rounds !== null && rounds < 2)) {
      setError(t('settingsGeneral.keptRoundsMin'));
      return;
    }
    setError(null);
    setKept(rounds);
    settingsClient.patchSettings({ kept_rounds: rounds })
      .then((s): void => { setKept(s.kept_rounds ?? null); })
      .catch((): void => { setKept(kept); setError(translate(getLocale(), 'settingsGeneral.numberSaveFailed')); });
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
        setError(err instanceof Spec002ApiError ? translate(getLocale(), 'settingsGeneral.choiceSaveFailedDetail', { detail: err.detail }) : translate(getLocale(), 'summary.saveFailed'));
      })
      .finally((): void => { setSaving(false); });
  };

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-col gap-1">
        <h2 id="settings-section-general-heading" className="text-sm font-semibold tracking-tight text-foreground">{t('settingsGeneral.title')}</h2>
        <p className="text-xs leading-relaxed text-muted-foreground">{t('settingsGeneral.lead')}</p>
      </div>
      <div className="flex items-center gap-2 text-xs text-foreground">
        <span className="w-32">{t('settingsGeneral.afterRestart')}</span>
        <ToggleGroup value={policy} onValueChange={choose} ariaLabel={t('settingsGeneral.afterRestart')} testId="settings-after-restart">
          {CHOICES.map((c) => (
            <ToggleGroupItem key={c.value} value={c.value} disabled={!loaded || saving} testId={`settings-after-restart-${c.value}`}>{t(c.label)}</ToggleGroupItem>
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
        <span>{t('settingsGeneral.keepAwake')}</span>
        <span className="text-muted-foreground">{t('settingsGeneral.keepAwakeHint')}</span>
      </label>
      {settingsClient !== undefined ? (
        <label className="flex items-center gap-2 text-xs text-foreground">
          <span className="w-32">{t('settingsGeneral.keptRounds')}</span>
          <Input
            type="number"
            min={2}
            step={1}
            value={keptDraft ?? keptText}
            placeholder={String(DEFAULT_KEPT_ROUNDS)}
            disabled={kept === undefined}
            ariaLabel={t('settingsGeneral.keptRounds')}
            testId="settings-kept-rounds"
            className="w-20 tabular-nums"
            onChange={(e): void => { setKeptDraft(e.target.value); }}
            onBlur={saveKept}
            onKeyDown={(e): void => { if (e.key === 'Enter') saveKept(); }}
          />
          <span className="text-muted-foreground">{t('settingsGeneral.keptRoundsHint')}</span>
        </label>
      ) : null}
      {error !== null ? <p role="alert" className="text-xs text-status-error">{error}</p> : null}
      <ConcurrencyCaps client={client} harnesses={harnesses} />
    </div>
  );
}
