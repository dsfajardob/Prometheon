import { useEffect, useMemo, useRef, useState } from 'react';
import type { KeyboardEvent, ReactElement } from 'react';
import {
  NOTIFICATION_ASKED_KEY,
  browserNotificationPort,
  createDesktopNotifier,
  getLocalStorage,
  resolveNotificationPreferences,
  useAppSettingsStore,
  useSessionStore,
} from '@prometheon/domain';
import type { AppSettingsState, NotificationPort } from '@prometheon/domain';
import { Button, Protected, part, useBottomClearance, useI18n } from '@prometheon/ui';

/** How long a session must have run, seen from this page, before the question is asked. */
export const NOTIFICATION_PROMPT_DELAY_MS = 60_000;
/** While a dialog is open the question waits and looks again this much later. */
const DIALOG_RECHECK_MS = 5_000;

export interface NotificationPromptProps {
  /** Where `enabled: true` is saved; null when there is no daemon (nothing is saved). */
  readonly settingsClient: Parameters<AppSettingsState['patch']>[0] | null;
  /** The browser's Notification API; a stand-in in tests. */
  readonly port?: NotificationPort | undefined;
}

const askedBefore = (): boolean => getLocalStorage()?.getItem(NOTIFICATION_ASKED_KEY) != null;
const dialogOpen = (): boolean => document.querySelector('[aria-modal="true"]') !== null;

function rememberAnswer(): void {
  try {
    getLocalStorage()?.setItem(NOTIFICATION_ASKED_KEY, '1');
  } catch {
    // A full or blocked storage: this page still never asks again.
  }
}

/**
 * Asks once whether to turn desktop notifications on: only after a session has been running for
 * over a minute while this page is open, while they are off, the browser has not been asked
 * and no earlier answer is remembered. A small bar over the bottom-right corner: the page never
 * moves under it, it takes no focus and it sits below dialogs (they cover it).
 */
export function NotificationPrompt(props: NotificationPromptProps): ReactElement {
  const { settingsClient, port } = props;
  const notifier = useMemo(() => createDesktopNotifier(port ?? browserNotificationPort()), [port]);
  const running = useSessionStore((s) => s.runningSessionsKey);
  const enabled = useAppSettingsStore((s) => resolveNotificationPreferences(s.settings.notifications).enabled);
  // When each running session was first seen running here; a session that stops is forgotten.
  const runningSince = useRef<ReadonlyMap<string, number>>(new Map());
  const [due, setDue] = useState(false);
  const [answered, setAnswered] = useState(false);

  useEffect(() => {
    const now = Date.now();
    const ids = running === '' ? [] : running.split('\n');
    runningSince.current = new Map(ids.map((id) => [id, runningSince.current.get(id) ?? now]));
    if (due || runningSince.current.size === 0) return undefined;
    const first = Math.min(...runningSince.current.values());
    let timer = window.setTimeout(function check(): void {
      if (dialogOpen()) timer = window.setTimeout(check, DIALOG_RECHECK_MS);
      else setDue(true);
    }, Math.max(0, first + NOTIFICATION_PROMPT_DELAY_MS - now));
    return (): void => { window.clearTimeout(timer); };
  }, [running, due]);

  const { t } = useI18n();
  // Above the dock: at the window's corner it would sit on the dock's Quick create button.
  const bottom = useBottomClearance();
  const shown = due && !answered && !enabled && notifier.permission() === 'default' && !askedBefore();
  const answer = (): void => { rememberAnswer(); setAnswered(true); };
  const notNow = answer;
  const turnOn = async (): Promise<void> => {
    answer();
    // Asked from this click; a "no" from the browser says nothing more.
    if ((await notifier.requestPermission()) !== 'granted' || settingsClient === null) return;
    await useAppSettingsStore.getState().patch(settingsClient, { notifications: { enabled: true } });
  };
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>): void => {
    if (event.key !== 'Escape') return;
    event.stopPropagation();
    notNow();
  };

  return (
    // Always mounted, so a screen reader announces the question politely when it appears.
    <Protected level="guarded">
    <div role="status" className="pointer-events-none fixed right-4 bottom-4 z-40" style={{ bottom }} data-testid="notification-prompt-region">
      {shown ? (
        <div
          {...part('popover', { state: 'open' })}
          className="pointer-events-auto flex items-center gap-3 rounded-lg border border-border bg-popover py-2 pr-2 pl-3.5 text-sm text-popover-foreground shadow-pop"
          data-testid="notification-prompt" onKeyDown={onKeyDown}
        >
          <span>{t('notificationPrompt.ask')}</span>
          <div className="flex items-center gap-1">
            <Button variant="secondary" size="sm" testId="notification-prompt-turn-on" onClick={(): void => { void turnOn(); }}>{t('notificationPrompt.turnOn')}</Button>
            <Button variant="ghost" size="sm" testId="notification-prompt-not-now" onClick={notNow}>{t('notificationPrompt.notNow')}</Button>
          </div>
        </div>
      ) : null}
    </div>
    </Protected>
  );
}
