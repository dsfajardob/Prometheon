import { useContext, useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { AppSettings, DefaultCli, SettingSource, SettingsSectionProps } from '@prometheon/contracts';
import {
  defaultCliEffortOptions,
  defaultCliModelOptions,
  defaultCliOptions,
  defaultCliStatusLine,
  isYoloOn,
  useAgentRosterStore,
  useAppSettingsStore,
  withYoloSwitch,
} from '@prometheon/domain';
import type { DefaultCliOption } from '@prometheon/domain';
import { Button, FIELD_CLASS, SectionHeading, SettingRow } from '@prometheon/ui';
import { YoloSwitchesPopover } from '../session/YoloSwitchesPopover';
import { BuilderKeysSettings } from './BuilderKeysSettings';
import { SettingsClientsContext } from './SettingsPage';

const POSITIVE_INT_RE = /^[1-9]\d*$/;
const TONE_CLASS = { muted: 'text-muted-foreground', warning: 'text-status-warning', error: 'text-status-error' } as const;

function Select(props: {
  readonly value: string; readonly options: readonly DefaultCliOption[]; readonly onChange: (value: string) => void;
  readonly disabled: boolean; readonly testId: string; readonly ariaLabel?: string | undefined;
  readonly control?: { readonly id: string; readonly 'aria-labelledby': string; readonly 'aria-describedby': string | undefined } | undefined;
}): ReactElement {
  const { value, options, onChange, disabled, testId, ariaLabel, control } = props;
  return (
    <select
      {...control} aria-label={ariaLabel} data-testid={testId} disabled={disabled} value={value}
      onChange={(e): void => { onChange(e.currentTarget.value); }} className={`${FIELD_CLASS} max-w-48`}
    >
      {options.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
    </select>
  );
}

/** Defaults: the CLI Builder chat, new agents and templates start from, and what a new session starts with. */
export default function DefaultsSection(props: SettingsSectionProps): ReactElement {
  const { focusedEntryId } = props;
  const { harnesses: ctxHarnesses, workerClient, harnessClient } = useContext(SettingsClientsContext);
  const storeHarnesses = useAgentRosterStore((s) => s.harnesses);
  const harnesses = ctxHarnesses ?? storeHarnesses;
  const settings = useAppSettingsStore((s) => s.settings);
  const resolution = useAppSettingsStore((s) => s.effective?.default_cli ?? null);
  const fieldErrors = useAppSettingsStore((s) => s.fieldErrors);
  const [checking, setChecking] = useState<boolean>(false);
  const savedCards = settings.default_max_parallel_cards ?? null;
  const [cardsDraft, setCardsDraft] = useState<string>(savedCards !== null ? String(savedCards) : '');
  const [cardsError, setCardsError] = useState<string | null>(null);

  useEffect((): void => {
    if (workerClient != null) void useAppSettingsStore.getState().load(workerClient).catch((): void => undefined);
  }, [workerClient]);
  // A saved or reset value from elsewhere replaces the draft.
  const [cardsSeen, setCardsSeen] = useState<number | null>(savedCards);
  if (cardsSeen !== savedCards) { setCardsSeen(savedCards); setCardsDraft(savedCards !== null ? String(savedCards) : ''); setCardsError(null); }

  const disabled = workerClient == null;
  const save = (changes: AppSettings): void => {
    if (workerClient != null) void useAppSettingsStore.getState().patch(workerClient, changes);
  };
  const sourceOf = (value: unknown): SettingSource => (value != null ? 'user' : 'app_default');

  const cli = settings.default_cli ?? null;
  const writeCli = (next: DefaultCli): void => {
    save({ default_cli: { harness_id: next.harness_id, ...(next.model != null ? { model: next.model } : {}), ...(next.effort != null ? { effort: next.effort } : {}) } });
  };
  const effortOptions = cli !== null ? defaultCliEffortOptions(harnesses, cli) : [];
  const line = resolution !== null ? defaultCliStatusLine(resolution, harnesses) : null;
  const yolo = settings.default_yolo ?? {};

  const commitCards = (): void => {
    const trimmed = cardsDraft.trim();
    if (trimmed === (savedCards !== null ? String(savedCards) : '')) return;
    if (trimmed.length === 0) { save({ default_max_parallel_cards: null }); return; }
    if (!POSITIVE_INT_RE.test(trimmed)) { setCardsError('A whole number of at least 1.'); return; }
    setCardsError(null);
    save({ default_max_parallel_cards: Number.parseInt(trimmed, 10) });
  };

  const checkAgain = async (): Promise<void> => {
    if (workerClient == null || harnessClient === undefined) return;
    setChecking(true);
    try {
      await useAgentRosterStore.getState().loadHarnesses(harnessClient, true);
      await useAppSettingsStore.getState().load(workerClient);
    } catch {
      // The line keeps the last answer; the next check tries again.
    } finally {
      setChecking(false);
    }
  };

  return (
    <div className="flex max-w-2xl flex-col gap-8" data-testid="settings-section-defaults">
      <div className="flex flex-col">
        <SectionHeading title="Default CLI" hint="What Builder chat, new agents and templates start from." />
        <SettingRow
          label="Default CLI" description="Only the CLIs installed on this computer are offered."
          source={sourceOf(cli)} onReset={(): void => { save({ default_cli: null }); }}
          error={fieldErrors['default_cli']} testId="settings-default-cli"
          focused={focusedEntryId === 'default-cli' || focusedEntryId === 'default-model' || focusedEntryId === 'default-effort'}
        >
          {(control) => (
            <div className="flex flex-wrap items-center justify-end gap-2">
              <Select
                control={control} testId="settings-default-cli-select" disabled={disabled}
                value={cli?.harness_id ?? ''} options={defaultCliOptions(harnesses, cli?.harness_id ?? null)}
                onChange={(id): void => { if (id.length === 0) save({ default_cli: null }); else writeCli({ harness_id: id }); }}
              />
              {cli !== null ? (
                <Select
                  ariaLabel="Model" testId="settings-default-cli-model" disabled={disabled}
                  value={cli.model ?? ''} options={defaultCliModelOptions(harnesses, cli)}
                  onChange={(model): void => { writeCli({ harness_id: cli.harness_id, model: model.length > 0 ? model : null }); }}
                />
              ) : null}
              {cli !== null && effortOptions.length > 0 ? (
                <Select
                  ariaLabel="Effort" testId="settings-default-cli-effort" disabled={disabled}
                  value={cli.effort ?? ''} options={effortOptions}
                  onChange={(effort): void => { writeCli({ ...cli, effort: effort.length > 0 ? effort : null }); }}
                />
              ) : null}
            </div>
          )}
        </SettingRow>
        {line !== null ? (
          <div className="flex flex-col gap-1 text-xs" data-testid="settings-default-cli-status" data-status={resolution?.status}>
            <div className="flex items-center gap-3">
              <p role={line.tone === 'muted' ? undefined : 'status'} className={TONE_CLASS[line.tone]}>{line.text}</p>
              {line.checkAgain && harnessClient !== undefined ? (
                <Button variant="secondary" size="xs" disabled={checking || disabled} testId="settings-default-cli-check" onClick={(): void => { void checkAgain(); }}>
                  {checking ? 'Checking...' : 'Check again'}
                </Button>
              ) : null}
            </div>
            {line.installHints.map((h) => (
              <p key={h.name} className="text-muted-foreground" data-testid="settings-default-cli-install-hint">
                <span className="text-foreground">{h.name}</span>: <span className="font-mono">{h.hint}</span>
              </p>
            ))}
            {line.needsTools ? <p className="text-status-warning" data-testid="settings-default-cli-needs-tools">Builder chat needs a CLI that can use tools.</p> : null}
          </div>
        ) : null}
      </div>
      <BuilderKeysSettings harnesses={harnesses} />
      <div className="flex flex-col">
        <SectionHeading title="New sessions" hint="A session takes these once, when it starts; changing them later never alters a running or past session." />
        <SettingRow
          label="Auto-decide" description="What a new session may decide without you, unless its project or flow says otherwise."
          source={sourceOf(settings.default_yolo)} onReset={(): void => { save({ default_yolo: null }); }}
          error={fieldErrors['default_yolo']} testId="settings-default-yolo" focused={focusedEntryId === 'auto-decide'}
        >
          <YoloSwitchesPopover
            testId="settings-default-yolo-switches" value={yolo}
            onToggle={(kind, on): void => { const next = withYoloSwitch(yolo, kind, on); save({ default_yolo: isYoloOn(next) ? next : null }); }}
          />
        </SettingRow>
        <SettingRow
          label="Cards at once" description="How many cards a new session builds at the same time, unless its project says otherwise."
          source={sourceOf(savedCards)} onReset={(): void => { save({ default_max_parallel_cards: null }); }}
          error={cardsError ?? fieldErrors['default_max_parallel_cards']} testId="settings-cards-at-once" focused={focusedEntryId === 'cards-at-once'}
        >
          {(control) => (
            <input
              {...control} type="number" min={1} step={1} placeholder="Auto" data-testid="settings-max-parallel-input" disabled={disabled}
              value={cardsDraft} aria-invalid={cardsError !== null || fieldErrors['default_max_parallel_cards'] !== undefined}
              onChange={(e): void => { setCardsDraft(e.currentTarget.value); setCardsError(null); }}
              onBlur={commitCards} onKeyDown={(e): void => { if (e.key === 'Enter') commitCards(); }}
              className={`${FIELD_CLASS} w-20 tabular-nums`}
            />
          )}
        </SettingRow>
      </div>
    </div>
  );
}
