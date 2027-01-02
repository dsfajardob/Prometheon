import type { ReactElement } from 'react';
import type { KeyboardShortcut } from '@prometheon/domain';
import { shortcutsByScope } from '@prometheon/domain';
import { Dialog, DialogContent, DialogHeader, DialogTitle, isMessageKey, part, useI18n } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { modifierKeyLabel } from './appShortcuts';

export {
  GO_SEQUENCE_TIMEOUT_MS,
  modifierKeyLabel,
  openKeyboardShortcuts,
  useAppShortcuts,
  useOpenKeyboardShortcutsRequest,
} from './appShortcuts';
export type { AppShortcutHandlers } from './appShortcuts';

/** One shortcut's key caps; `Mod` reads as the platform's modifier. */
export function ShortcutKeys(props: { readonly keys: readonly string[]; readonly mod: string }): ReactElement {
  return (
    <span className="flex gap-1">
      {props.keys.map((key, i) => (
        <kbd {...part('kbd')} key={`${key}-${String(i)}`} className="rounded-sm border border-border bg-muted px-1.5 py-0.5 font-mono text-3xs text-muted-foreground">
          {key === 'Mod' ? props.mod : key}
        </kbd>
      ))}
    </span>
  );
}

/** A shortcut's description in the app's language; one the catalog lacks keeps the registry's English. */
export function shortcutLabel(shortcut: KeyboardShortcut, t: (key: MessageKey) => string): string {
  const key = `shortcuts.item.${shortcut.id}`;
  return isMessageKey(key) ? t(key) : shortcut.description;
}

export interface KeyboardShortcutsModalProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
}

/** `?`: every registered shortcut, grouped by where it works. Closing gives the focus back. */
export function KeyboardShortcutsModal(props: KeyboardShortcutsModalProps): ReactElement {
  const mod = modifierKeyLabel();
  const { t } = useI18n();
  return (
    <Dialog open={props.open} onOpenChange={props.onOpenChange}>
      <DialogContent ariaLabel={t('shortcuts.title')} testId="keyboard-shortcuts-modal" className="max-w-4xl">
        <DialogHeader>
          <DialogTitle>{t('shortcuts.title')}</DialogTitle>
        </DialogHeader>
        {/* The groups flow down three columns (each group kept whole), and the list scrolls in a short window. */}
        <div className="min-h-0 columns-3 gap-x-8 overflow-y-auto px-5 py-4">
          {shortcutsByScope().map(({ scope, shortcuts }) => (
            <section key={scope} aria-label={t(`shortcuts.scope.${scope}`)} data-testid={`shortcuts-scope-${scope}`} className="mb-4 flex break-inside-avoid flex-col gap-1">
              <h3 className="text-xs font-semibold text-muted-foreground">{t(`shortcuts.scope.${scope}`)}</h3>
              <dl className="flex flex-col gap-1">
                {shortcuts.map((shortcut) => (
                  <div key={shortcut.id} data-testid={`shortcut-${shortcut.id}`} className="flex items-baseline justify-between gap-3 text-xs">
                    <dt className="text-foreground">{shortcutLabel(shortcut, t)}</dt>
                    <dd><ShortcutKeys keys={shortcut.keys} mod={mod} /></dd>
                  </div>
                ))}
              </dl>
            </section>
          ))}
        </div>
      </DialogContent>
    </Dialog>
  );
}
