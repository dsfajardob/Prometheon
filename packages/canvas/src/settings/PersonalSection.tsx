import { useContext, useState } from 'react';
import type { ReactElement } from 'react';
import type { AppSettings, ConfirmableAction, DateStyle, HourCycle, SettingsSectionProps, StartPage } from '@prometheon/contracts';
import { shouldConfirm, startPageToAppPage, useAppSettingsStore, withConfirmation } from '@prometheon/domain';
import { FIELD_CLASS, SectionHeading, SettingRow, formatDate, part, setLocale, useI18n } from '@prometheon/ui';
import type { Locale, MessageKey, SettingRowControlProps } from '@prometheon/ui';
import { LanguageControl, LanguagePacksPanel } from './LanguagePacksPanel';
import { SettingsClientsContext } from './settingsClientsContext';

const DISPLAY_NAME_MAX = 80;

interface Choice<T extends string> { readonly value: T; readonly label: string }

const HOUR_CYCLES: readonly HourCycle[] = ['h24', 'h12'];
/** Under the labels the navigation gives these screens (the file's `watch` is Sessions). */
const START_PAGES: readonly StartPage[] = ['home', 'dashboard', 'watch', 'agents', 'library', 'flows', 'builder'];

/** The actions that may go ahead without asking, each with the way to undo it (D-069): `settings.personal.ask.<action>` and its `.hint`. */
const ASK_BEFORE_ACTIONS: readonly ConfirmableAction[] = ['duplicate_flow', 'delete_flow', 'delete_nodes'];

/** Each date style written as today's date, in the app's language. */
function dateStyleOptions(today: Date, locale: Locale): readonly Choice<DateStyle>[] {
  const styles: readonly DateStyle[] = ['day_month_year', 'month_day_year', 'iso'];
  return styles.map((value) => ({ value, label: formatDate(today.getTime(), locale, { dateStyle: value }) }));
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
      {...control} {...part('field', { size: 'sm' })} data-testid={testId} disabled={disabled} value={value} className={`${FIELD_CLASS} max-w-48 tabular-nums`}
      onChange={(e): void => { const next = options.find((o) => o.value === e.currentTarget.value); if (next !== undefined) onChange(next.value); }}
    >
      {options.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
    </select>
  );
}

/** Personal: how the app names you, writes times and dates, the language it speaks, and which screen it opens on. */
export default function PersonalSection(props: SettingsSectionProps): ReactElement {
  const { focusedEntryId } = props;
  const { workerClient, onBrowseDirectory } = useContext(SettingsClientsContext);
  const settings = useAppSettingsStore((s) => s.settings);
  const fieldErrors = useAppSettingsStore((s) => s.fieldErrors);
  const { locale, t } = useI18n();
  const options = <T extends string>(values: readonly T[], key: (value: T) => MessageKey): readonly Choice<T>[] =>
    values.map((value) => ({ value, label: t(key(value)) }));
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
  const language = settings.locale?.language ?? null;
  const shown = <T extends string>(value: T | null, fallback: T): T => (value !== null && value !== 'system' ? value : fallback);

  return (
    <div className="flex max-w-2xl flex-col" data-testid="settings-section-personal">
      <SettingRow
        label={t('settings.personal.displayName')} description={t('settings.personal.displayNameHint')}
        source={savedName.length > 0 ? 'user' : 'app_default'} onReset={(): void => { save({ profile: null }); }}
        error={fieldErrors['profile']} testId="settings-display-name" focused={focusedEntryId === 'display-name'}
      >
        {(control) => (
          <input
            {...control} {...part('field', { size: 'sm' })} type="text" maxLength={DISPLAY_NAME_MAX} placeholder={t('settings.personal.you')} data-testid="settings-display-name-input"
            disabled={disabled} value={nameDraft} onChange={(e): void => { setNameDraft(e.currentTarget.value); }}
            onBlur={commitName} onKeyDown={(e): void => { if (e.key === 'Enter') commitName(); }}
            className={`${FIELD_CLASS} w-48`}
          />
        )}
      </SettingRow>
      <SettingRow
        label={t('settings.personal.timeFormat')} source={hourCycle !== null ? 'user' : 'app_default'}
        onReset={(): void => { save({ locale: { hour_cycle: null } }); }} testId="settings-time-format" focused={focusedEntryId === 'time-format'}
      >
        {(control) => (
          <ChoiceSelect
            control={control} testId="settings-time-format-select" disabled={disabled} value={shown(hourCycle, localeHourCycle())}
            options={options(HOUR_CYCLES, (cycle) => (cycle === 'h12' ? 'settings.personal.h12' : 'settings.personal.h24'))} onChange={(value): void => { save({ locale: { hour_cycle: value } }); }}
          />
        )}
      </SettingRow>
      <SettingRow
        label={t('settings.personal.dateFormat')} source={dateStyle !== null ? 'user' : 'app_default'}
        onReset={(): void => { save({ locale: { date_style: null } }); }} testId="settings-date-format" focused={focusedEntryId === 'date-format'}
      >
        {(control) => (
          <ChoiceSelect
            control={control} testId="settings-date-format-select" disabled={disabled} value={shown(dateStyle, localeDateStyle())}
            options={dateStyleOptions(new Date(), locale)} onChange={(value): void => { save({ locale: { date_style: value } }); }}
          />
        )}
      </SettingRow>
      <SettingRow
        label={t('language.label')} description={t('settings.personal.languageHint')}
        source={language !== null ? 'user' : 'app_default'} testId="settings-language" focused={focusedEntryId === 'language'}
        onReset={(): void => { save({ locale: { language: null } }); setLocale(null); }}
      >
        {(control) => <LanguageControl control={control} saved={language} disabled={disabled} onSave={(next): void => { save({ locale: { language: next } }); }} />}
      </SettingRow>
      <SettingRow
        label={t('settings.personal.startScreen')} description={t('settings.personal.startScreenHint')}
        source={startPage !== null ? 'user' : 'app_default'} onReset={(): void => { save({ start_page: null }); }}
        testId="settings-start-screen" focused={focusedEntryId === 'start-screen'}
      >
        {(control) => (
          <ChoiceSelect
            control={control} testId="settings-start-screen-select" disabled={disabled} value={startPage ?? 'home'}
            options={options(START_PAGES, (page) => `shell.page.${startPageToAppPage(page)}`)} onChange={(value): void => { save({ start_page: value }); }}
          />
        )}
      </SettingRow>
      <p className="py-3 text-xs text-muted-foreground" data-testid="settings-git-identity-note">
        {t('settings.personal.gitNote')}
      </p>
      <LanguagePacksPanel onBrowseDirectory={onBrowseDirectory} />
      <SectionHeading title={t('settings.personal.askBefore')} hint={t('settings.personal.askBeforeHint')} className="mt-4" />
      {ASK_BEFORE_ACTIONS.map((action) => {
        const row = { action, label: t(`settings.personal.ask.${action}`), hint: t(`settings.personal.ask.${action}.hint`) };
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
                {...control} {...part('switch', { state: { checked: ask } })} type="checkbox" role="switch" data-testid={`settings-ask-${row.action}-switch`} disabled={disabled}
                checked={ask} onChange={(e): void => { setAsk(e.currentTarget.checked); }} className="size-4 shrink-0 cursor-pointer accent-primary"
              />
            )}
          </SettingRow>
        );
      })}
    </div>
  );
}
