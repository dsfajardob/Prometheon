import { useState } from 'react';
import type { ReactElement } from 'react';
import type { SettingsSectionProps } from '@prometheon/contracts';
import { KEYBOARD_SHORTCUTS, getLocalStorage, readSingleKeyShortcuts, writeSingleKeyShortcuts } from '@prometheon/domain';
import { SettingRow } from '@prometheon/ui';
import { ShortcutKeys, modifierKeyLabel } from '../search/KeyboardShortcutsModal';

/**
 * Keyboard: the app's shortcuts as the registry lists them (not rebindable) and one switch for
 * the single-key ones. The switch is kept in this browser (`prometheon.keyboard.v1`).
 */
export default function KeyboardSection(props: SettingsSectionProps): ReactElement {
  const { focusedEntryId } = props;
  const [singleKeys, setSingleKeys] = useState(() => readSingleKeyShortcuts(getLocalStorage()));
  const mod = modifierKeyLabel();
  return (
    <div className="flex max-w-2xl flex-col" data-testid="settings-section-keyboard">
      <SettingRow
        label="Single-key shortcuts" description="Keys pressed alone, such as ?, [, G H, F, / and J. Off, only shortcuts with ⌘ or Ctrl answer."
        source={singleKeys ? 'app_default' : 'user'} testId="settings-single-keys" focused={focusedEntryId === 'single-keys'}
        onReset={singleKeys ? undefined : (): void => { writeSingleKeyShortcuts(getLocalStorage(), true); setSingleKeys(true); }}
      >
        {(control) => (
          <input
            {...control} type="checkbox" role="switch" aria-checked={singleKeys} checked={singleKeys} data-testid="settings-single-keys-switch"
            className="size-4 accent-primary"
            onChange={(e): void => { const on = e.currentTarget.checked; writeSingleKeyShortcuts(getLocalStorage(), on); setSingleKeys(on); }}
          />
        )}
      </SettingRow>
      <SettingRow label="Shortcuts" description="Every shortcut of the app; they cannot be changed." source="app_default" testId="settings-shortcut-list" focused={focusedEntryId === 'shortcut-list'}>
        <dl className="flex min-w-64 flex-col gap-1">
          {KEYBOARD_SHORTCUTS.map((s) => (
            <div key={s.id} className="flex items-baseline justify-between gap-3 text-xs">
              <dt className="text-foreground">{s.description}</dt>
              <dd><ShortcutKeys keys={s.keys} mod={mod} /></dd>
            </div>
          ))}
        </dl>
      </SettingRow>
    </div>
  );
}
