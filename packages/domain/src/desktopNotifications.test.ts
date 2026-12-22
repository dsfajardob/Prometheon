import { afterEach, describe, expect, it, vi } from 'vitest';
import type { NotificationPreferences } from '@prometheon/contracts';
import type { ActivityRow, AttentionLists, AttentionRow } from './attentionApiClient';
import { useAttentionStore } from './attentionStore';
import {
  NOTIFICATION_BURST_CAP, NOTIFICATION_MORE_TAG, browserNotificationPort, createDesktopNotifier, planNotifications, startDesktopNotifications,
} from './desktopNotifications';
import type { NotificationPermissionState, NotificationPort, ShownNotification } from './desktopNotifications';
import { useNavigationStore } from './navigationStore';
import { useAppSettingsStore } from './settingsStore';

const ON: NotificationPreferences = { enabled: true };
// Rows as the daemon lists them: the notifier compares their ids and shows their sentence.
const row = (id: string, kind: AttentionRow['kind'] = 'HumanReviewGate', sessionId = 'ses_a'): AttentionRow => ({
  id, kind, session_id: sessionId, session_title: 'Build the API', project_name: 'Calc',
  sentence: `Sentence of ${id}`, action_label: 'Review', waiting_since_utc_ms: 1,
});
const ended = (id: string, kind: ActivityRow['kind'] = 'session_ended'): ActivityRow => ({
  id, kind, sentence: `Sentence of ${id}`, session_id: 'ses_a', session_title: 'Build the API', project_name: 'Calc', at_utc_ms: 1,
});
const lists = (items: readonly AttentionRow[] = [], activity: readonly ActivityRow[] = [], notices: readonly AttentionRow[] = []): AttentionLists => ({ items, notices, activity });
const EMPTY = lists();

describe('planNotifications', () => {
  it.each([
    { name: 'nothing for the first snapshot', prev: null, next: lists([row('a')]), prefs: ON, tags: [] },
    { name: 'nothing while turned off', prev: EMPTY, next: lists([row('a')]), prefs: { enabled: false }, tags: [] },
    { name: 'nothing by default', prev: EMPTY, next: lists([row('a')]), prefs: null, tags: [] },
    { name: 'one per new item, tagged with its id', prev: EMPTY, next: lists([row('a'), row('b')]), prefs: ON, tags: ['a', 'b'] },
    { name: 'an id of the previous snapshot is not new', prev: lists([row('a')]), next: lists([row('a'), row('b')]), prefs: ON, tags: ['b'] },
    { name: 'a notice never', prev: EMPTY, next: lists([], [], [row('n', 'QuotaWarning')]), prefs: ON, tags: [] },
    { name: 'a session that ended', prev: EMPTY, next: lists([], [ended('e'), ended('d', 'delivered')]), prefs: ON, tags: ['e'] },
    { name: 'an ended session already listed', prev: lists([], [ended('e')]), next: lists([], [ended('e')]), prefs: ON, tags: [] },
    { name: 'a kind that is off', prev: EMPTY, next: lists([row('a')], [ended('e')]), prefs: { enabled: true, kinds: ['session_ended'] }, tags: ['e'] },
  ] satisfies readonly { name: string; prev: AttentionLists | null; next: AttentionLists; prefs: NotificationPreferences | null; tags: string[] }[])(
    '$name', ({ prev, next, prefs, tags }) => {
      const plans = planNotifications(prev, next, prefs);
      expect(plans.map((p) => p.tag)).toEqual(tags);
      // The item's own sentence and nothing else.
      for (const plan of plans) expect(plan.body).toBe(`Sentence of ${plan.tag}`);
    },
  );

  it('a held CLI is announced alone as out of quota; an unknown kind still needs you', () => {
    const next = lists([row('q', 'QuotaExhausted', ''), row('x', null)]);
    expect(planNotifications(EMPTY, next, ON).map((p) => [p.kind, p.tag, p.sessionId])).toEqual([['quota_exhausted', 'q', null], ['needs_you', 'x', 'ses_a']]);
    expect(planNotifications(EMPTY, next, { enabled: true, kinds: ['needs_you'] }).map((p) => p.tag)).toEqual(['x']);
  });

  it(`a burst shows ${String(NOTIFICATION_BURST_CAP)} and one that counts the rest`, () => {
    const plans = planNotifications(EMPTY, lists(['a', 'b', 'c', 'd', 'e'].map((id) => row(id))), ON);
    expect(plans.map((p) => p.tag)).toEqual(['a', 'b', 'c', NOTIFICATION_MORE_TAG]);
    expect(plans[3]).toMatchObject({ kind: 'more', body: '2 more on Home.', sessionId: null });
  });
});

function fakePort(permission: NotificationPermissionState, focused: boolean): NotificationPort & { readonly shown: ShownNotification[]; readonly clicks: (() => void)[] } {
  const shown: ShownNotification[] = [];
  const clicks: (() => void)[] = [];
  return {
    shown,
    clicks,
    permission: vi.fn(() => permission),
    requestPermission: vi.fn(() => Promise.resolve<NotificationPermissionState>('granted')),
    show: vi.fn((notification: ShownNotification, onClick: () => void) => { shown.push(notification); clicks.push(onClick); }),
    hasFocus: () => focused,
    focusWindow: vi.fn(),
    playSound: vi.fn(),
  };
}

describe('createDesktopNotifier', () => {
  const plans = planNotifications(EMPTY, lists([row('a')]), ON);

  it.each([
    { name: 'shows and plays the sound', permission: 'granted', focused: false, active: 'ses_a', shown: 1 },
    { name: 'the window looks at that session', permission: 'granted', focused: true, active: 'ses_a', shown: 0 },
    { name: 'the window looks elsewhere', permission: 'granted', focused: true, active: 'ses_b', shown: 1 },
    { name: 'blocked in the browser', permission: 'denied', focused: false, active: null, shown: 0 },
    { name: 'not available here', permission: 'unsupported', focused: false, active: null, shown: 0 },
  ] as const)('$name', ({ permission, focused, active, shown }) => {
    const port = fakePort(permission, focused);
    const open = vi.fn();
    expect(createDesktopNotifier(port).deliver(plans, { activeSessionId: active, sound: true, open })).toBe(shown);
    expect(port.playSound).toHaveBeenCalledTimes(shown);
    port.clicks[0]?.();
    expect(open).toHaveBeenCalledTimes(shown);
    expect(port.focusWindow).toHaveBeenCalledTimes(shown);
  });

  it('asks the browser only while the permission is undecided', async () => {
    for (const [state, asks] of [['default', 1], ['denied', 0], ['granted', 0], ['unsupported', 0]] as const) {
      const port = fakePort(state, false);
      await createDesktopNotifier(port).requestPermission();
      expect(port.requestPermission).toHaveBeenCalledTimes(asks);
    }
  });
});

describe('startDesktopNotifications', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    useAppSettingsStore.setState({ settings: {} });
    useAttentionStore.getState().reset();
    useNavigationStore.getState().resetNavigation();
  });
  const take = (next: AttentionLists): void => { useAttentionStore.setState({ ...next, loaded: true }); };

  it('announces a new id once, never the list found at start or after a drop, and a click opens its place', () => {
    useAppSettingsStore.setState({ settings: { notifications: { enabled: true, sound: false } } });
    take(lists([row('old')]));
    const port = fakePort('granted', false);
    const stop = startDesktopNotifications(createDesktopNotifier(port));
    try {
      take(lists([row('old'), row('a'), row('h', 'QuotaExhausted', '')]));
      take(lists([row('old'), row('a'), row('h', 'QuotaExhausted', '')]));
      expect(port.shown.map((n) => n.tag)).toEqual(['a', 'h']);
      port.clicks[0]?.();
      expect(useNavigationStore.getState()).toMatchObject({ activePage: 'home', activeSessionId: 'ses_a' });
      useNavigationStore.getState().setActivePage('flows');
      port.clicks[1]?.();
      expect(useNavigationStore.getState()).toMatchObject({ activePage: 'home', activeSessionId: null });
      useAttentionStore.getState().reset();
      take(lists([row('b'), row('c')]));
      expect(port.shown).toHaveLength(2);
    } finally {
      stop();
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
    take(EMPTY);
    const stop = startDesktopNotifications(createDesktopNotifier(browserNotificationPort()));
    try {
      expect(() => { take(lists([row('a')])); }).not.toThrow();
      expect(useAttentionStore.getState().items.map((item) => item.id)).toEqual(['a']);
    } finally {
      stop();
    }
  });
});
