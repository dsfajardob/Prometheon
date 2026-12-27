import { useContext } from 'react';
import type { ReactElement } from 'react';
import type { AppearancePreferences, DensityPreference, MotionPreference, SettingsSectionProps } from '@prometheon/contracts';
import { useAppSettingsStore } from '@prometheon/domain';
import { FIELD_CLASS, SettingRow, ThemeToggle, useI18n } from '@prometheon/ui';
import { SettingsClientsContext } from './SettingsPage';

const DENSITY_OPTIONS: readonly { readonly value: DensityPreference }[] = [{ value: 'comfortable' }, { value: 'compact' }];
const MOTION_OPTIONS: readonly { readonly value: MotionPreference }[] = [{ value: 'system' }, { value: 'reduced' }];

/** Appearance: theme, density and motion, each saved as soon as it changes. */
export default function AppearanceSection(props: SettingsSectionProps): ReactElement {
  const { focusedEntryId } = props;
  const { workerClient } = useContext(SettingsClientsContext);
  const appearance = useAppSettingsStore((s) => s.settings.appearance ?? null);
  const disabled = workerClient == null;
  const { t } = useI18n();
  // The daemon merges the group key by key, so one key is sent and `null` removes only it.
  const save = (changes: AppearancePreferences): void => {
    if (workerClient != null) void useAppSettingsStore.getState().patch(workerClient, { appearance: changes });
  };
  const density = appearance?.density ?? null;
  const motion = appearance?.motion ?? null;

  return (
    <div className="flex max-w-2xl flex-col" data-testid="settings-section-appearance">
      {/* A picked theme is saved by the app itself (applySettings), wherever it is picked. */}
      <SettingRow
        label={t('settings.entry.theme')} description={t('settings.appearance.themeHint')}
        source={appearance?.theme != null ? 'user' : 'app_default'} testId="settings-theme" focused={focusedEntryId === 'theme'}
      >
        <ThemeToggle testId="settings-theme-toggle" />
      </SettingRow>
      <SettingRow
        label={t('settings.entry.density')} description={t('settings.appearance.densityHint')}
        source={density !== null ? 'user' : 'app_default'} onReset={(): void => { save({ density: null }); }}
        testId="settings-density" focused={focusedEntryId === 'density'}
      >
        {(control) => (
          <select
            {...control} data-testid="settings-density-select" disabled={disabled} value={density ?? 'comfortable'}
            onChange={(e): void => { const next = DENSITY_OPTIONS.find((o) => o.value === e.currentTarget.value); if (next !== undefined) save({ density: next.value }); }}
            className={`${FIELD_CLASS} max-w-48`}
          >
            {DENSITY_OPTIONS.map((o) => <option key={o.value} value={o.value}>{t(`settings.appearance.density.${o.value}`)}</option>)}
          </select>
        )}
      </SettingRow>
      <SettingRow
        label={t('settings.entry.motion')} description={t('settings.appearance.motionHint')}
        source={motion !== null ? 'user' : 'app_default'} onReset={(): void => { save({ motion: null }); }}
        testId="settings-motion" focused={focusedEntryId === 'motion'}
      >
        {(control) => (
          <select
            {...control} data-testid="settings-motion-select" disabled={disabled} value={motion ?? 'system'}
            onChange={(e): void => { const next = MOTION_OPTIONS.find((o) => o.value === e.currentTarget.value); if (next !== undefined) save({ motion: next.value }); }}
            className={`${FIELD_CLASS} max-w-48`}
          >
            {MOTION_OPTIONS.map((o) => <option key={o.value} value={o.value}>{t(`settings.appearance.motion.${o.value}`)}</option>)}
          </select>
        )}
      </SettingRow>
    </div>
  );
}
