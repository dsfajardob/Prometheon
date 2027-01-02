import { useState } from 'react';
import type { ReactElement } from 'react';
import type { SettingsSectionProps } from '@prometheon/contracts';
import { KEYBOARD_SHORTCUTS, getLocalStorage, readSingleKeyShortcuts, writeSingleKeyShortcuts } from '@prometheon/domain';
import { SettingRow, part, useI18n } from '@prometheon/ui';
import { ShortcutKeys, modifierKeyLabel, shortcutLabel } from '../search/KeyboardShortcutsModal';

/**
 * Keyboard: the app's shortcuts as the registry lists them (not rebindable) and one switch for
 * the single-key ones. The switch is kept in this browser (`prometheon.keyboard.v1`).
 */
export default function KeyboardSection(props: SettingsSectionProps): ReactElement {
  const { focusedEntryId } = props;
  const [singleKeys, setSingleKeys] = useState(() => readSingleKeyShortcuts(getLocalStorage()));
  const mod = modifierKeyLabel();
  const { t } = useI18n();
  return (
    <div className="flex max-w-2xl flex-col" data-testid="settings-section-keyboard">
      <SettingRow
        label={t('settings.entry.single-keys')} description={t('settings.keyboard.singleHint')}
        source={singleKeys ? 'app_default' : 'user'} testId="settings-single-keys" focused={focusedEntryId === 'single-keys'}
        onReset={singleKeys ? undefined : (): void => { writeSingleKeyShortcuts(getLocalStorage(), true); setSingleKeys(true); }}
      >
        {(control) => (
          <input
            {...control} {...part('switch', { state: { checked: singleKeys } })} type="checkbox" role="switch" aria-checked={singleKeys} checked={singleKeys} data-testid="settings-single-keys-switch"
            className="size-4 accent-primary"
            onChange={(e): void => { const on = e.currentTarget.checked; writeSingleKeyShortcuts(getLocalStorage(), on); setSingleKeys(on); }}
          />
        )}
      </SettingRow>
      <SettingRow label={t('settings.entry.shortcut-list')} description={t('settings.keyboard.listHint')} source="app_default" testId="settings-shortcut-list" focused={focusedEntryId === 'shortcut-list'}>
        <dl className="flex min-w-64 flex-col gap-1">
          {KEYBOARD_SHORTCUTS.map((s) => (
            <div key={s.id} {...part('kv-row')} className="flex items-baseline justify-between gap-3 text-xs">
              <dt className="text-foreground">{shortcutLabel(s, t)}</dt>
              <dd><ShortcutKeys keys={s.keys} mod={mod} /></dd>
            </div>
          ))}
        </dl>
      </SettingRow>
    </div>
  );
}
