import { useContext, useState } from 'react';
import type { ReactElement } from 'react';
import type { AppSettings, ConfirmableAction, DateStyle, HourCycle, SettingsSectionProps, StartPage } from '@prometheon/contracts';
import { shouldConfirm, useAppSettingsStore, withConfirmation } from '@prometheon/domain';
import { FIELD_CLASS, SectionHeading, SettingRow } from '@prometheon/ui';
import type { SettingRowControlProps } from '@prometheon/ui';
import { SettingsClientsContext } from './SettingsPage';

const DISPLAY_NAME_MAX = 80;

interface Choice<T extends string> { readonly value: T; readonly label: string }

const HOUR_CYCLE_OPTIONS: readonly Choice<HourCycle>[] = [
  { value: 'h24', label: '24-hour' },
  { value: 'h12', label: '12-hour' },
];
/** Under the labels the sidebar gives these screens. */
const START_PAGE_OPTIONS: readonly Choice<StartPage>[] = [
  { value: 'home', label: 'Home' },
  { value: 'dashboard', label: 'Dashboard' },
  { value: 'watch', label: 'Watch' },
  { value: 'agents', label: 'Agents' },
  { value: 'library', label: 'Library' },
  { value: 'flows', label: 'Flows' },
  { value: 'builder', label: 'Builder' },
];

/** The actions that may go ahead without asking, each with the way to undo it (D-069). */
const ASK_BEFORE_ROWS: readonly { readonly action: ConfirmableAction; readonly label: string; readonly hint: string }[] = [
  { action: 'duplicate_flow', label: 'Duplicating a flow', hint: 'To undo, delete the copy.' },
  { action: 'delete_flow', label: 'Deleting a flow', hint: 'To undo, press Undo on the notice or restore it from Recently deleted.' },
  { action: 'delete_nodes', label: 'Deleting several nodes', hint: 'To undo, press Undo on the notice or use Undo on the canvas.' },
];

/** Each date style written as today's date. */
function dateStyleOptions(today: Date): readonly Choice<DateStyle>[] {
  const month = new Intl.DateTimeFormat('en', { month: 'short' }).format(today);
  const [y, m, d] = [today.getFullYear(), today.getMonth() + 1, today.getDate()];
  const pad = (n: number): string => String(n).padStart(2, '0');
  return [
    { value: 'day_month_year', label: `${String(d)} ${month} ${String(y)}` },
    { value: 'month_day_year', label: `${month} ${String(d)}, ${String(y)}` },
    { value: 'iso', label: `${String(y)}-${pad(m)}-${pad(d)}` },
  ];
}

/** What an unset format shows: the one the browser's locale gives, as the app applies it. */
function localeHourCycle(): HourCycle {
  const cycle = new Intl.DateTimeFormat(undefined, { hour: 'numeric' }).resolvedOptions().hourCycle;
  return cycle === 'h11' || cycle === 'h12' ? 'h12' : 'h24';
}
function localeDateStyle(): DateStyle {
  const order = new Intl.DateTimeFormat(undefined).formatToParts(new Date(2000, 11, 31)).map((p) => p.type);
  if (order.indexOf('year') < order.indexOf('month')) return 'iso';
  return order.indexOf('month') < order.indexOf('day') ? 'month_day_year' : 'day_month_year';
}

function ChoiceSelect<T extends string>(props: {
  readonly control: SettingRowControlProps; readonly value: T; readonly options: readonly Choice<T>[];
  readonly onChange: (value: T) => void; readonly disabled: boolean; readonly testId: string;
}): ReactElement {
  const { control, value, options, onChange, disabled, testId } = props;
  return (
    <select
      {...control} data-testid={testId} disabled={disabled} value={value} className={`${FIELD_CLASS} max-w-48 tabular-nums`}
      onChange={(e): void => { const next = options.find((o) => o.value === e.currentTarget.value); if (next !== undefined) onChange(next.value); }}
    >
      {options.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
    </select>
  );
}

/** Personal: how the app names you, writes times and dates, and which screen it opens on. */
export default function PersonalSection(props: SettingsSectionProps): ReactElement {
  const { focusedEntryId } = props;
  const { workerClient } = useContext(SettingsClientsContext);
  const settings = useAppSettingsStore((s) => s.settings);
  const fieldErrors = useAppSettingsStore((s) => s.fieldErrors);
  const disabled = workerClient == null;
  const save = (changes: AppSettings): void => {
    if (workerClient != null) void useAppSettingsStore.getState().patch(workerClient, changes);
  };

  const savedName = settings.profile?.display_name ?? '';
  const [nameDraft, setNameDraft] = useState<string>(savedName);
  // A saved or reset name from elsewhere replaces the draft.
  const [nameSeen, setNameSeen] = useState<string>(savedName);
  if (nameSeen !== savedName) { setNameSeen(savedName); setNameDraft(savedName); }
  const commitName = (): void => {
    const trimmed = nameDraft.trim();
    if (trimmed === savedName) return;
    save({ profile: trimmed.length > 0 ? { display_name: trimmed } : null });
  };

  const hourCycle = settings.locale?.hour_cycle ?? null;
  const dateStyle = settings.locale?.date_style ?? null;
  const startPage = settings.start_page ?? null;
  const shown = <T extends string>(value: T | null, fallback: T): T => (value !== null && value !== 'system' ? value : fallback);

  return (
    <div className="flex max-w-2xl flex-col" data-testid="settings-section-personal">
      <SettingRow
        label="Display name" description="Shown on the cards and notes you write. Leave it empty to be named You."
        source={savedName.length > 0 ? 'user' : 'app_default'} onReset={(): void => { save({ profile: null }); }}
        error={fieldErrors['profile']} testId="settings-display-name" focused={focusedEntryId === 'display-name'}
      >
        {(control) => (
          <input
            {...control} type="text" maxLength={DISPLAY_NAME_MAX} placeholder="You" data-testid="settings-display-name-input"
            disabled={disabled} value={nameDraft} onChange={(e): void => { setNameDraft(e.currentTarget.value); }}
            onBlur={commitName} onKeyDown={(e): void => { if (e.key === 'Enter') commitName(); }}
            className={`${FIELD_CLASS} w-48`}
          />
        )}
      </SettingRow>
      <SettingRow
        label="Time format" source={hourCycle !== null ? 'user' : 'app_default'}
        onReset={(): void => { save({ locale: { hour_cycle: null } }); }} testId="settings-time-format" focused={focusedEntryId === 'time-format'}
      >
        {(control) => (
          <ChoiceSelect
            control={control} testId="settings-time-format-select" disabled={disabled} value={shown(hourCycle, localeHourCycle())}
            options={HOUR_CYCLE_OPTIONS} onChange={(value): void => { save({ locale: { hour_cycle: value } }); }}
          />
        )}
      </SettingRow>
      <SettingRow
        label="Date format" source={dateStyle !== null ? 'user' : 'app_default'}
        onReset={(): void => { save({ locale: { date_style: null } }); }} testId="settings-date-format" focused={focusedEntryId === 'date-format'}
      >
        {(control) => (
          <ChoiceSelect
            control={control} testId="settings-date-format-select" disabled={disabled} value={shown(dateStyle, localeDateStyle())}
            options={dateStyleOptions(new Date())} onChange={(value): void => { save({ locale: { date_style: value } }); }}
          />
        )}
      </SettingRow>
      <SettingRow
        label="Start screen" description="The screen the app opens on."
        source={startPage !== null ? 'user' : 'app_default'} onReset={(): void => { save({ start_page: null }); }}
        testId="settings-start-screen" focused={focusedEntryId === 'start-screen'}
      >
        {(control) => (
          <ChoiceSelect
            control={control} testId="settings-start-screen-select" disabled={disabled} value={startPage ?? 'home'}
            options={START_PAGE_OPTIONS} onChange={(value): void => { save({ start_page: value }); }}
          />
        )}
      </SettingRow>
      <p className="py-3 text-xs text-muted-foreground" data-testid="settings-git-identity-note">
        Commits use each repository&apos;s own Git identity; your display name never reaches Git.
      </p>
      <SectionHeading title="Ask before" hint="Only actions you can undo are listed; every other action always asks." className="mt-4" />
      {ASK_BEFORE_ROWS.map((row) => {
        const ask = shouldConfirm(row.action, settings);
        const setAsk = (next: boolean): void => {
          const skip = withConfirmation(settings, row.action, next);
          save({ confirmations: skip.length > 0 ? { skip } : null });
        };
        return (
          <SettingRow
            key={row.action} label={row.label} description={row.hint} source={ask ? 'app_default' : 'user'}
            onReset={(): void => { setAsk(true); }} error={fieldErrors['confirmations']}
            testId={`settings-ask-${row.action}`} focused={focusedEntryId === `ask-${row.action}`}
          >
            {(control) => (
              <input
                {...control} type="checkbox" role="switch" data-testid={`settings-ask-${row.action}-switch`} disabled={disabled}
                checked={ask} onChange={(e): void => { setAsk(e.currentTarget.checked); }} className="size-4 shrink-0 cursor-pointer accent-primary"
              />
            )}
          </SettingRow>
        );
      })}
    </div>
  );
}
