import { describe, expect, it, vi } from 'vitest';
import type { AgentProfile, NotificationKind, NotificationPreferences } from '@prometheon/contracts';
import { browserNotificationPort, createDesktopNotifier, planNotifications, startDesktopNotifications } from './desktopNotifications';
import type { NotificationPermissionState, NotificationPort, NotificationSnapshot } from './desktopNotifications';
import { createStarterAgents } from './sessionRules';
import { makeCard, makeSession } from './testing/sessionFixtures';
import { useAppSettingsStore } from './settingsStore';
import { useSessionStore } from './sessionStore';

const ON: NotificationPreferences = { enabled: true };
const running = makeSession({ id: 'ses_a', title: 'Build the API', status: 'Running' });
const waiting = { ...running, cards: [makeCard({ session_id: 'ses_a', column: 'HumanReview' })] };
const twoWaiting = { ...waiting, cards: [...waiting.cards, makeCard({ code: 'C-2', session_id: 'ses_a', column: 'Blocked' })] };
const [starter] = createStarterAgents(0);
const hot: AgentProfile[] = starter === undefined || starter.ui_meta == null ? [] : [
  { ...starter, id: 'agt_hot', name: 'Hot', ui_meta: { ...starter.ui_meta, quota_windows: [{ label: '5h', used_percent: 97, reset_note: 'soon' }] } },
];
const snap = (sessions: NotificationSnapshot['sessions'], agents: readonly AgentProfile[] = createStarterAgents(0)): NotificationSnapshot => ({ sessions, agents });

interface PlanCase {
  readonly name: string;
  readonly prev: NotificationSnapshot | null;
  readonly next: NotificationSnapshot;
  readonly prefs: NotificationPreferences | null;
  readonly kinds: readonly NotificationKind[];
}

describe('planNotifications', () => {
  it.each<PlanCase>([
    { name: 'nothing on the first load', prev: null, next: snap([waiting]), prefs: ON, kinds: [] },
    { name: 'nothing while turned off', prev: snap([running]), next: snap([waiting]), prefs: { enabled: false }, kinds: [] },
    { name: 'nothing by default', prev: snap([running]), next: snap([waiting]), prefs: null, kinds: [] },
    { name: 'one per newly waiting item', prev: snap([running]), next: snap([twoWaiting]), prefs: ON, kinds: ['needs_you', 'needs_you'] },
    { name: 'an item already waiting is not new', prev: snap([waiting]), next: snap([twoWaiting]), prefs: ON, kinds: ['needs_you'] },
    { name: 'a session seen for the first time is not new', prev: snap([]), next: snap([waiting]), prefs: ON, kinds: [] },
    { name: 'a session that left Running for an end', prev: snap([running]), next: snap([{ ...running, status: 'StoppedAtLimit' }]), prefs: ON, kinds: ['session_ended'] },
    { name: 'a pause is no end', prev: snap([running]), next: snap([{ ...running, status: 'Paused' }]), prefs: ON, kinds: [] },
    { name: 'a new quota warning', prev: snap([]), next: snap([], hot), prefs: ON, kinds: ['quota_exhausted'] },
    { name: 'a kind that is off', prev: snap([running]), next: snap([{ ...waiting, status: 'Failed' }]), prefs: { enabled: true, kinds: ['session_ended'] }, kinds: ['session_ended'] },
  ])('$name', ({ prev, next, prefs, kinds }) => {
    const plans = planNotifications(prev, next, prefs);
    expect(plans.map((p) => p.kind)).toEqual(kinds);
    // Only the session's name: never a card, prompt or file text.
    for (const plan of plans) expect([running.title, 'Hot']).toContain(plan.body);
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
  const plans = planNotifications(snap([running]), snap([waiting]), ON);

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

  it('a browser that throws on showing or chiming never breaks the session store update', () => {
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
    const stop = startDesktopNotifications(createDesktopNotifier(browserNotificationPort()));
    try {
      expect(() => { useSessionStore.setState({ sessions: [waiting] }); }).not.toThrow();
      expect(useSessionStore.getState().sessions).toEqual([waiting]);
    } finally {
      stop();
      vi.unstubAllGlobals();
      useAppSettingsStore.setState({ settings: {} });
      useSessionStore.setState({ sessions: [] });
    }
  });
});
