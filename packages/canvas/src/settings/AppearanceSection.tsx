import { useContext } from 'react';
import type { ReactElement } from 'react';
import type { AppearancePreferences, DensityPreference, MotionPreference, SettingsSectionProps } from '@prometheon/contracts';
import { useAppSettingsStore } from '@prometheon/domain';
import { FIELD_CLASS, SettingRow, ThemeToggle } from '@prometheon/ui';
import { SettingsClientsContext } from './SettingsPage';

const DENSITY_OPTIONS: readonly { readonly value: DensityPreference; readonly label: string }[] = [
  { value: 'comfortable', label: 'Comfortable' },
  { value: 'compact', label: 'Compact' },
];
const MOTION_OPTIONS: readonly { readonly value: MotionPreference; readonly label: string }[] = [
  { value: 'system', label: 'Follow the system' },
  { value: 'reduced', label: 'Reduced' },
];

/** Appearance: theme, density and motion, each saved as soon as it changes. */
export default function AppearanceSection(props: SettingsSectionProps): ReactElement {
  const { focusedEntryId } = props;
  const { workerClient } = useContext(SettingsClientsContext);
  const appearance = useAppSettingsStore((s) => s.settings.appearance ?? null);
  const disabled = workerClient == null;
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
        label="Theme" description="Light, dark, or the one your system uses."
        source={appearance?.theme != null ? 'user' : 'app_default'} testId="settings-theme" focused={focusedEntryId === 'theme'}
      >
        <ThemeToggle testId="settings-theme-toggle" />
      </SettingRow>
      <SettingRow
        label="Density" description="Compact tightens the spacing of pages; text sizes and the flow canvas stay the same."
        source={density !== null ? 'user' : 'app_default'} onReset={(): void => { save({ density: null }); }}
        testId="settings-density" focused={focusedEntryId === 'density'}
      >
        {(control) => (
          <select
            {...control} data-testid="settings-density-select" disabled={disabled} value={density ?? 'comfortable'}
            onChange={(e): void => { const next = DENSITY_OPTIONS.find((o) => o.value === e.currentTarget.value); if (next !== undefined) save({ density: next.value }); }}
            className={`${FIELD_CLASS} max-w-48`}
          >
            {DENSITY_OPTIONS.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
          </select>
        )}
      </SettingRow>
      <SettingRow
        label="Motion" description="Reduced turns off animations. Your system's reduce-motion setting is always honoured."
        source={motion !== null ? 'user' : 'app_default'} onReset={(): void => { save({ motion: null }); }}
        testId="settings-motion" focused={focusedEntryId === 'motion'}
      >
        {(control) => (
          <select
            {...control} data-testid="settings-motion-select" disabled={disabled} value={motion ?? 'system'}
            onChange={(e): void => { const next = MOTION_OPTIONS.find((o) => o.value === e.currentTarget.value); if (next !== undefined) save({ motion: next.value }); }}
            className={`${FIELD_CLASS} max-w-48`}
          >
            {MOTION_OPTIONS.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
          </select>
        )}
      </SettingRow>
    </div>
  );
}
