import { useEffect, useRef } from 'react';
import type { ReactElement } from 'react';
import type { AppPage, KeyboardShortcut } from '@prometheon/domain';
import { resolveShortcut, shortcutsByScope, singleKeyShortcutsEnabled } from '@prometheon/domain';
import { CATALOGS, Dialog, DialogContent, DialogHeader, DialogTitle, isDialogOpen, isEditableElementFocused, part, useI18n } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';

/** The modifier key's name where the app runs: ⌘ on a Mac, Ctrl elsewhere. */
export function modifierKeyLabel(): string {
  const platform = typeof navigator === 'undefined' ? '' : navigator.userAgent;
  return /Mac|iPhone|iPad/.test(platform) ? '⌘' : 'Ctrl';
}

/** How long the second key of a `g` sequence is waited for. */
export const GO_SEQUENCE_TIMEOUT_MS = 1_000;

export interface AppShortcutHandlers {
  readonly onPalette: () => void;
  readonly onShortcuts: () => void;
  readonly onSidebar: () => void;
  readonly onGo: (page: AppPage) => void;
  readonly onSafeTheme?: (() => void) | undefined;
}

/**
 * The app's one listener for the shell's shortcuts (the registry in `@prometheon/domain`). It
 * listens first (capture), so a `g` sequence's second key never reaches a screen's own key.
 */
export function useAppShortcuts(handlers: AppShortcutHandlers): void {
  const current = useRef(handlers);
  useEffect(() => { current.current = handlers; });
  useEffect(() => {
    let pendingGo = false;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const clearTimer = (): void => {
      if (timer !== null) clearTimeout(timer);
      timer = null;
    };
    const onKey = (event: KeyboardEvent): void => {
      const result = resolveShortcut({
        key: event.key, code: event.code, metaKey: event.metaKey, ctrlKey: event.ctrlKey, altKey: event.altKey, shiftKey: event.shiftKey,
        editable: isEditableElementFocused(event.target),
        dialogOpen: isDialogOpen(),
      }, pendingGo, singleKeyShortcutsEnabled());
      clearTimer();
      pendingGo = result.pendingGo;
      if (pendingGo) timer = setTimeout(() => { pendingGo = false; timer = null; }, GO_SEQUENCE_TIMEOUT_MS);
      const action = result.action;
      if (action === null) return;
      event.preventDefault();
      const h = current.current;
      switch (action.kind) {
        case 'palette': h.onPalette(); return;
        case 'shortcuts': h.onShortcuts(); return;
        case 'sidebar': h.onSidebar(); return;
        case 'safe-theme':
          event.stopPropagation();
          h.onSafeTheme?.();
          return;
        case 'go':
          event.stopPropagation();
          h.onGo(action.page);
          return;
        default:
          action satisfies never;
      }
    };
    window.addEventListener('keydown', onKey, true);
    return (): void => {
      clearTimer();
      window.removeEventListener('keydown', onKey, true);
    };
  }, []);
}

const openRequests = new Set<() => void>();

/** Opens the shell's one shortcuts list (the sidebar's Help menu asks for it this way). */
export function openKeyboardShortcuts(): void {
  for (const listener of openRequests) listener();
}

/** The shell, which draws the one `KeyboardShortcutsModal`, answers `openKeyboardShortcuts` with `onOpen`. */
export function useOpenKeyboardShortcutsRequest(onOpen: () => void): void {
  useEffect(() => {
    openRequests.add(onOpen);
    return (): void => { openRequests.delete(onOpen); };
  }, [onOpen]);
}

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

function isMessageKey(key: string): key is MessageKey {
  return Object.hasOwn(CATALOGS.en, key);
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
      <DialogContent ariaLabel={t('shortcuts.title')} testId="keyboard-shortcuts-modal" className="max-w-lg">
        <DialogHeader>
          <DialogTitle>{t('shortcuts.title')}</DialogTitle>
        </DialogHeader>
        <div className="grid grid-cols-2 gap-x-6 gap-y-4">
          {shortcutsByScope().map(({ scope, shortcuts }) => (
            <section key={scope} aria-label={t(`shortcuts.scope.${scope}`)} data-testid={`shortcuts-scope-${scope}`} className="flex flex-col gap-1">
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
