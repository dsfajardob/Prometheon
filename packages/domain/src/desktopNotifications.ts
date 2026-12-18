import type { AgentProfile, NotificationKind, NotificationPreferences, Session, SessionStatus } from '@prometheon/contracts';
import { computeAttentionItems } from './sessionRules';
import { useSessionStore } from './sessionStore';
import { useAgentRosterStore } from './agentRosterStore';
import { useAppSettingsStore } from './settingsStore';
import { useNavigationStore } from './navigationStore';

/** What the app knows at one moment; null before the sessions were first read. */
export interface NotificationSnapshot {
  readonly sessions: readonly Session[];
  readonly agents: readonly AgentProfile[];
}

/** One notification to show: a title and the session's name, never prompt text or file contents. */
export interface PlannedNotification {
  readonly kind: NotificationKind;
  readonly title: string;
  readonly body: string;
  /** The session a click opens; null for a quota warning. */
  readonly sessionId: string | null;
}

export interface ResolvedNotificationPreferences {
  readonly enabled: boolean;
  readonly kinds: readonly NotificationKind[];
  readonly sound: boolean;
}

export const NOTIFICATION_KINDS: readonly NotificationKind[] = ['needs_you', 'session_ended', 'quota_exhausted'];

const KIND_TITLES: Readonly<Record<NotificationKind, string>> = {
  needs_you: 'Needs you',
  session_ended: 'Session ended',
  quota_exhausted: 'Quota almost used up',
};

const ENDED_STATUSES: ReadonlySet<SessionStatus> = new Set<SessionStatus>(['Completed', 'Failed', 'Stopped', 'StoppedAtLimit', 'Cancelled']);

/** Off until the user turns them on; every kind and the sound on by default (D-090). */
export function resolveNotificationPreferences(prefs: NotificationPreferences | null | undefined): ResolvedNotificationPreferences {
  return { enabled: prefs?.enabled ?? false, kinds: prefs?.kinds ?? NOTIFICATION_KINDS, sound: prefs?.sound ?? true };
}

/**
 * The notifications that the change from `previous` to `next` calls for: one per newly waiting
 * item of a session already known, one per session that left Running for an end, one per new
 * quota warning. Nothing on the first load, for a kind that is off, or while turned off.
 */
export function planNotifications(
  previous: NotificationSnapshot | null,
  next: NotificationSnapshot,
  preferences: NotificationPreferences | null | undefined,
): readonly PlannedNotification[] {
  const prefs = resolveNotificationPreferences(preferences);
  if (previous === null || !prefs.enabled) return [];
  const plans: PlannedNotification[] = [];
  const known = new Map(previous.sessions.map((s) => [s.id, s.status]));
  const seen = new Set(computeAttentionItems(previous.sessions, previous.agents).map((item) => item.id));
  for (const item of computeAttentionItems(next.sessions, next.agents)) {
    if (seen.has(item.id)) continue;
    if (item.kind === 'QuotaWarning') {
      // A quota item of agents read for the first time is not new.
      if (previous.agents.length > 0) plans.push({ kind: 'quota_exhausted', title: KIND_TITLES.quota_exhausted, body: item.session_title, sessionId: null });
    } else if (known.has(item.session_id)) {
      plans.push({ kind: 'needs_you', title: KIND_TITLES.needs_you, body: item.session_title, sessionId: item.session_id });
    }
  }
  for (const session of next.sessions) {
    if (known.get(session.id) === 'Running' && ENDED_STATUSES.has(session.status)) {
      plans.push({ kind: 'session_ended', title: KIND_TITLES.session_ended, body: session.title, sessionId: session.id });
    }
  }
  return plans.filter((plan) => prefs.kinds.includes(plan.kind));
}

export type NotificationPermissionState = 'granted' | 'denied' | 'default' | 'unsupported';

/** The browser's side: the Notification API, the window and a short sound. */
export interface NotificationPort {
  readonly permission: () => NotificationPermissionState;
  readonly requestPermission: () => Promise<NotificationPermissionState>;
  readonly show: (title: string, body: string, onClick: () => void) => void;
  readonly hasFocus: () => boolean;
  readonly focusWindow: () => void;
  readonly playSound: () => void;
}

export interface DeliveryContext {
  readonly activeSessionId: string | null;
  readonly sound: boolean;
  readonly openSession: (sessionId: string) => void;
}

export interface DesktopNotifier {
  readonly permission: () => NotificationPermissionState;
  /** Asks the browser only while the permission is undecided; a blocked one is never asked again. */
  readonly requestPermission: () => Promise<NotificationPermissionState>;
  /** Shows the plans the user is not already looking at; returns how many were shown. */
  readonly deliver: (plans: readonly PlannedNotification[], context: DeliveryContext) => number;
  readonly sendTest: (sound: boolean) => void;
}

export function createDesktopNotifier(port: NotificationPort): DesktopNotifier {
  const permission = (): NotificationPermissionState => port.permission();
  return {
    permission,
    requestPermission: async () => (permission() === 'default' ? port.requestPermission() : permission()),
    deliver: (plans, context) => {
      if (permission() !== 'granted') return 0;
      const shown = plans.filter((plan) => !(plan.sessionId !== null && plan.sessionId === context.activeSessionId && port.hasFocus()));
      for (const plan of shown) {
        const { sessionId } = plan;
        port.show(plan.title, plan.body, () => {
          port.focusWindow();
          if (sessionId !== null) context.openSession(sessionId);
        });
      }
      if (shown.length > 0 && context.sound) port.playSound();
      return shown.length;
    },
    sendTest: (sound) => {
      if (permission() !== 'granted') return;
      port.show('Prometheon', 'Notifications are on.', () => { port.focusWindow(); });
      if (sound) port.playSound();
    },
  };
}

function permissionOf(value: string): NotificationPermissionState {
  return value === 'granted' || value === 'denied' ? value : 'default';
}

/**
 * A short two-note chime made with WebAudio; no audio file. Silent where WebAudio is missing or
 * refuses (a blocked autoplay throws), so a failure never reaches the store that triggered it.
 */
function playChime(): void {
  if (typeof AudioContext === 'undefined') return;
  try {
    const ctx = new AudioContext();
    const gain = ctx.createGain();
    gain.connect(ctx.destination);
    gain.gain.setValueAtTime(0.0001, ctx.currentTime);
    gain.gain.exponentialRampToValueAtTime(0.15, ctx.currentTime + 0.02);
    gain.gain.exponentialRampToValueAtTime(0.0001, ctx.currentTime + 0.35);
    [880, 1320].forEach((frequency, i) => {
      const osc = ctx.createOscillator();
      osc.frequency.value = frequency;
      osc.connect(gain);
      osc.start(ctx.currentTime + i * 0.09);
      osc.stop(ctx.currentTime + 0.35);
    });
    window.setTimeout(() => { ctx.close().catch(() => undefined); }, 500);
  } catch {
    // No chime this time.
  }
}

/** The browser Notification API; where it is missing every call does nothing. */
export function browserNotificationPort(): NotificationPort {
  const supported = (): boolean => typeof window !== 'undefined' && 'Notification' in window;
  return {
    permission: () => (supported() ? permissionOf(Notification.permission) : 'unsupported'),
    requestPermission: async () => (supported() ? permissionOf(await Notification.requestPermission()) : 'unsupported'),
    show: (title, body, onClick) => {
      if (!supported()) return;
      // Some browsers throw here (no service worker, a revoked permission): the notification is skipped.
      try {
        const notification = new Notification(title, { body });
        notification.onclick = (): void => { onClick(); notification.close(); };
      } catch {
        // Nothing shown; the session store that triggered it never sees the error.
      }
    },
    hasFocus: () => document.hasFocus(),
    focusWindow: () => { window.focus(); },
    playSound: playChime,
  };
}

/** Connects the notifier to the session, agent and settings stores; returns the stop function. */
export function startDesktopNotifications(notifier: DesktopNotifier = createDesktopNotifier(browserNotificationPort())): () => void {
  let previous: NotificationSnapshot | null = null;
  let sawLoad = false;
  const update = (): void => {
    const { sessions, loading } = useSessionStore.getState();
    if (loading) { sawLoad = true; return; }
    // The empty list before the first read is no baseline: the first read would notify everything.
    if (!sawLoad && sessions.length === 0) return;
    const next: NotificationSnapshot = { sessions, agents: useAgentRosterStore.getState().agents };
    const prefs = useAppSettingsStore.getState().settings.notifications;
    const plans = planNotifications(previous, next, prefs);
    previous = next;
    if (plans.length === 0) return;
    const navigation = useNavigationStore.getState();
    notifier.deliver(plans, {
      activeSessionId: navigation.activePage === 'home' ? navigation.activeSessionId : null,
      sound: resolveNotificationPreferences(prefs).sound,
      openSession: (id) => { useNavigationStore.getState().openSession(id); },
    });
  };
  const stops = [useSessionStore.subscribe(update), useAgentRosterStore.subscribe(update)];
  update();
  return () => { stops.forEach((stop) => { stop(); }); };
}
