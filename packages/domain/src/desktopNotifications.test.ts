import { describe, expect, it, vi } from 'vitest';
import type { NotificationKind, NotificationPreferences } from '@prometheon/contracts';
import type { AttentionRow } from './attentionApiClient';
import { useAttentionStore } from './attentionStore';
import { browserNotificationPort, createDesktopNotifier, planNotifications, startDesktopNotifications } from './desktopNotifications';
import type { NotificationPermissionState, NotificationPort, NotificationSnapshot } from './desktopNotifications';
import { makeSession } from './testing/sessionFixtures';
import { useAppSettingsStore } from './settingsStore';
import { useSessionStore } from './sessionStore';

const ON: NotificationPreferences = { enabled: true };
const running = makeSession({ id: 'ses_a', title: 'Build the API', status: 'Running' });
// Rows as the daemon lists them: the notifier compares their ids and nothing else.
const row = (id: string): AttentionRow => ({
  id, kind: 'HumanReviewGate', session_id: 'ses_a', session_title: running.title, project_name: 'Calc',
  sentence: 'Card C-1 is ready for review', action_label: 'Review', waiting_since_utc_ms: 1,
});
const snap = (sessions: NotificationSnapshot['sessions'], attention: readonly AttentionRow[] | null = []): NotificationSnapshot => ({ sessions, attention });

interface PlanCase {
  readonly name: string;
  readonly prev: NotificationSnapshot | null;
  readonly next: NotificationSnapshot;
  readonly prefs: NotificationPreferences | null;
  readonly kinds: readonly NotificationKind[];
}

describe('planNotifications', () => {
  it.each<PlanCase>([
    { name: 'nothing on the first load', prev: null, next: snap([running], [row('a')]), prefs: ON, kinds: [] },
    { name: 'nothing while turned off', prev: snap([running]), next: snap([running], [row('a')]), prefs: { enabled: false }, kinds: [] },
    { name: 'nothing by default', prev: snap([running]), next: snap([running], [row('a')]), prefs: null, kinds: [] },
    { name: 'one per newly waiting item', prev: snap([running]), next: snap([running], [row('a'), row('b')]), prefs: ON, kinds: ['needs_you', 'needs_you'] },
    { name: 'an item already waiting is not new', prev: snap([running], [row('a')]), next: snap([running], [row('a'), row('b')]), prefs: ON, kinds: ['needs_you'] },
    { name: 'the first list read is no change', prev: snap([running], null), next: snap([running], [row('a')]), prefs: ON, kinds: [] },
    { name: 'a session seen for the first time is not new', prev: snap([]), next: snap([running], [row('a')]), prefs: ON, kinds: [] },
    { name: 'a session that left Running for an end', prev: snap([running]), next: snap([{ ...running, status: 'StoppedAtLimit' }]), prefs: ON, kinds: ['session_ended'] },
    { name: 'a pause is no end', prev: snap([running]), next: snap([{ ...running, status: 'Paused' }]), prefs: ON, kinds: [] },
    { name: 'a kind that is off', prev: snap([running]), next: snap([{ ...running, status: 'Failed' }], [row('a')]), prefs: { enabled: true, kinds: ['session_ended'] }, kinds: ['session_ended'] },
  ])('$name', ({ prev, next, prefs, kinds }) => {
    const plans = planNotifications(prev, next, prefs);
    expect(plans.map((p) => p.kind)).toEqual(kinds);
    // Only the session's name: never a card, prompt or file text.
    for (const plan of plans) expect(plan.body).toBe(running.title);
  });
});

function fakePort(permission: NotificationPermissionState, focused: boolean): NotificationPort & { readonly clicks: (() => void)[] } {
  const clicks: (() => void)[] = [];
  return {
    clicks,
    permission: vi.fn(() => permission),
    requestPermission: vi.fn(() => Promise.resolve<NotificationPermissionState>('granted')),
    show: vi.fn((_title: string, _body: string, onClick: () => void) => { clicks.push(onClick); }),
    hasFocus: () => focused,
    focusWindow: vi.fn(),
    playSound: vi.fn(),
  };
}

describe('createDesktopNotifier', () => {
  const plans = planNotifications(snap([running]), snap([running], [row('a')]), ON);

  it.each([
    { name: 'shows and plays the sound', permission: 'granted', focused: false, active: 'ses_a', shown: 1 },
    { name: 'the window looks at that session', permission: 'granted', focused: true, active: 'ses_a', shown: 0 },
    { name: 'the window looks elsewhere', permission: 'granted', focused: true, active: 'ses_b', shown: 1 },
    { name: 'blocked in the browser', permission: 'denied', focused: false, active: null, shown: 0 },
    { name: 'not available here', permission: 'unsupported', focused: false, active: null, shown: 0 },
  ] as const)('$name', ({ permission, focused, active, shown }) => {
    const port = fakePort(permission, focused);
    const openSession = vi.fn();
    expect(createDesktopNotifier(port).deliver(plans, { activeSessionId: active, sound: true, openSession })).toBe(shown);
    expect(port.playSound).toHaveBeenCalledTimes(shown);
    port.clicks[0]?.();
    expect(openSession).toHaveBeenCalledTimes(shown);
    expect(port.focusWindow).toHaveBeenCalledTimes(shown);
  });

  it('asks the browser only while the permission is undecided', async () => {
    for (const [state, asks] of [['default', 1], ['denied', 0], ['granted', 0], ['unsupported', 0]] as const) {
      const port = fakePort(state, false);
      await createDesktopNotifier(port).requestPermission();
      expect(port.requestPermission).toHaveBeenCalledTimes(asks);
    }
  });

  it('a browser that throws on showing or chiming never breaks the attention store update', () => {
    class ThrowingNotification {
      static readonly permission = 'granted';
      constructor() { throw new TypeError('Illegal constructor'); }
    }
    class ThrowingAudioContext {
      static readonly state = 'suspended';
      constructor() { throw new Error('Autoplay blocked'); }
    }
    vi.stubGlobal('Notification', ThrowingNotification);
    vi.stubGlobal('AudioContext', ThrowingAudioContext);
    useAppSettingsStore.setState({ settings: { notifications: { enabled: true, sound: true } } });
    useSessionStore.setState({ sessions: [running], loading: false });
    useAttentionStore.setState({ items: [], loaded: true });
    const stop = startDesktopNotifications(createDesktopNotifier(browserNotificationPort()));
    try {
      expect(() => { useAttentionStore.setState({ items: [row('a')] }); }).not.toThrow();
      expect(useAttentionStore.getState().items.map((item) => item.id)).toEqual(['a']);
    } finally {
      stop();
      vi.unstubAllGlobals();
      useAppSettingsStore.setState({ settings: {} });
      useSessionStore.setState({ sessions: [] });
      useAttentionStore.getState().reset();
    }
  });
});
