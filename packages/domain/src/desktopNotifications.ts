import type { NotificationKind, NotificationPreferences } from '@prometheon/contracts';
import type { AttentionLists } from './attentionApiClient';
import { useAttentionStore } from './attentionStore';
import type { AttentionStoreState } from './attentionStore';
import { useAppSettingsStore } from './settingsStore';
import { useNavigationStore } from './navigationStore';

/** The two lists of the daemon's snapshot a notification can come from (never the notices). */
export type NotificationSnapshot = Pick<AttentionLists, 'items' | 'activity'>;

/** One notification to show: the item's own sentence, never prompt text or file contents. */
export interface PlannedNotification {
  /** `more` is the one notification that stands for the rest of a burst. */
  readonly kind: NotificationKind | 'more';
  /** The item's id, so two open tabs show one notification for it. */
  readonly tag: string;
  readonly title: string;
  readonly body: string;
  /** The session a click opens; null opens Home. */
  readonly sessionId: string | null;
}

export interface ResolvedNotificationPreferences {
  readonly enabled: boolean;
  readonly kinds: readonly NotificationKind[];
  readonly sound: boolean;
}

export const NOTIFICATION_KINDS: readonly NotificationKind[] = ['needs_you', 'session_ended', 'quota_exhausted'];

/** A snapshot that brings more news than this shows this many and one that counts the rest. */
export const NOTIFICATION_BURST_CAP = 3;
/** The tag of the notification that counts the rest of a burst: a later one replaces it. */
export const NOTIFICATION_MORE_TAG = 'prometheon-more';
/** Set once the person answered the question whether to turn notifications on. */
export const NOTIFICATION_ASKED_KEY = 'prometheon.notifications.asked.v1';
/** Maximum duration a custom notification sound is allowed to play (spec SKIN-06). */
export const NOTIFICATION_SOUND_MAX_MS: number = 5_000;

let customNotificationSoundUrl: string | null = null;

/**
 * Sets or clears the custom notification sound URL played when notification sound is enabled.
 * Supplied by the host shell so `@prometheon/domain` stays independent of themes.
 */
export function setNotificationSoundUrl(url: string | null): void {
  customNotificationSoundUrl = url !== null && url.length > 0 ? url : null;
}

/** Returns the currently configured custom notification sound URL, or `null` for the built-in chime. */
export function getNotificationSoundUrl(): string | null {
  return customNotificationSoundUrl;
}

const KIND_TITLES: Readonly<Record<NotificationKind, string>> = {
  needs_you: 'Needs you',
  session_ended: 'A session ended',
  quota_exhausted: 'Needs you',
};

/** Off until the user turns them on; every kind and the sound on by default (D-090). */
export function resolveNotificationPreferences(prefs: NotificationPreferences | null | undefined): ResolvedNotificationPreferences {
  return { enabled: prefs?.enabled ?? false, kinds: prefs?.kinds ?? NOTIFICATION_KINDS, sound: prefs?.sound ?? true };
}

/**
 * The notifications that the change from `previous` to `next` calls for, by id alone: one per
 * new id of `items` (`quota_exhausted` for a held CLI, else `needs_you`, an unknown kind too) and
 * one per new `session_ended` row of `activity`. Nothing for the first snapshot (`previous` is
 * null), for a kind that is off or while turned off; past the cap, one notification counts the rest.
 */
export function planNotifications(
  previous: NotificationSnapshot | null,
  next: NotificationSnapshot,
  preferences: NotificationPreferences | null | undefined,
): readonly PlannedNotification[] {
  const prefs = resolveNotificationPreferences(preferences);
  if (previous === null || !prefs.enabled) return [];
  const waited = new Set(previous.items.map((item) => item.id));
  const happened = new Set(previous.activity.map((row) => row.id));
  const plans: PlannedNotification[] = [];
  const add = (kind: NotificationKind, tag: string, body: string, sessionId: string | null | undefined): void => {
    if (prefs.kinds.includes(kind)) {
      plans.push({ kind, tag, title: KIND_TITLES[kind], body, sessionId: sessionId == null || sessionId === '' ? null : sessionId });
    }
  };
  for (const item of next.items) {
    if (!waited.has(item.id)) add(item.kind === 'QuotaExhausted' ? 'quota_exhausted' : 'needs_you', item.id, item.sentence, item.session_id);
  }
  for (const row of next.activity) {
    if (row.kind === 'session_ended' && !happened.has(row.id)) add('session_ended', row.id, row.sentence, row.session_id);
  }
  if (plans.length <= NOTIFICATION_BURST_CAP) return plans;
  const rest = plans.length - NOTIFICATION_BURST_CAP;
  return [
    ...plans.slice(0, NOTIFICATION_BURST_CAP),
    { kind: 'more', tag: NOTIFICATION_MORE_TAG, title: 'Prometheon', body: `${String(rest)} more on Home.`, sessionId: null },
  ];
}

export type NotificationPermissionState = 'granted' | 'denied' | 'default' | 'unsupported';

/** What the browser shows: a title, the item's sentence and the tag that keeps it one across tabs. */
export type ShownNotification = Pick<PlannedNotification, 'title' | 'body' | 'tag'>;

/** The browser's side: the Notification API, the window and a short sound. */
export interface NotificationPort {
  readonly permission: () => NotificationPermissionState;
  readonly requestPermission: () => Promise<NotificationPermissionState>;
  readonly show: (notification: ShownNotification, onClick: () => void) => void;
  readonly hasFocus: () => boolean;
  readonly focusWindow: () => void;
  readonly playSound: () => void;
}

export interface DeliveryContext {
  readonly activeSessionId: string | null;
  readonly sound: boolean;
  /** Goes to the item's place: its session, or Home for null. */
  readonly open: (sessionId: string | null) => void;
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
        port.show(plan, () => {
          port.focusWindow();
          context.open(plan.sessionId);
        });
      }
      if (shown.length > 0 && context.sound) port.playSound();
      return shown.length;
    },
    sendTest: (sound) => {
      if (permission() !== 'granted') return;
      port.show({ title: 'Prometheon', body: 'Notifications are on.', tag: 'prometheon-test' }, () => { port.focusWindow(); });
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

const SAFE_AUDIO_DATA_URL = /^data:audio\/[A-Za-z0-9.+-]+(?:;[A-Za-z0-9=.+-]+)*,/u;

/** Decodes a `data:audio/*` URL in JS so playback never violates `media-src 'self' blob:` or `connect-src 'self'`. */
function decodeAudioDataUrl(url: string): ArrayBuffer | null {
  if (!SAFE_AUDIO_DATA_URL.test(url)) return null;
  const comma = url.indexOf(',');
  if (comma < 0) return null;
  const meta = url.slice(0, comma);
  const body = url.slice(comma + 1);
  try {
    const binary = meta.toLowerCase().endsWith(';base64') ? atob(body) : decodeURIComponent(body);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i += 1) {
      bytes[i] = binary.charCodeAt(i) & 0xff;
    }
    return bytes.buffer;
  } catch {
    return null;
  }
}

const LOOPBACK_SOUND_HOSTS: ReadonlySet<string> = new Set(['127.0.0.1', 'localhost', '[::1]', '::1']);

function isAllowedSoundFetchUrl(url: string): boolean {
  if (url.startsWith('/')) return !url.startsWith('//');
  if (url.startsWith('blob:')) return true;
  if (!url.startsWith('http://') && !url.startsWith('https://')) return false;
  try {
    const parsed = new URL(url);
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return false;
    if (parsed.username !== '' || parsed.password !== '') return false;
    if (typeof window !== 'undefined' && parsed.origin === window.location.origin) return true;
    return LOOPBACK_SOUND_HOSTS.has(parsed.hostname.toLowerCase());
  } catch {
    return false;
  }
}

async function loadSoundBytes(url: string): Promise<ArrayBuffer | null> {
  if (url.startsWith('data:')) {
    return decodeAudioDataUrl(url);
  }
  if (!isAllowedSoundFetchUrl(url) || typeof fetch !== 'function') {
    return null;
  }
  const response = await fetch(url);
  if (!response.ok) return null;
  return response.arrayBuffer();
}

async function playCustomSoundOnContext(ctx: AudioContext, url: string): Promise<void> {
  let timer: number | undefined;
  try {
    const bytes = await loadSoundBytes(url);
    if (bytes === null || bytes.byteLength === 0) {
      ctx.close().catch(() => undefined);
      playChime();
      return;
    }
    if (ctx.state === 'suspended' && typeof ctx.resume === 'function') {
      await ctx.resume().catch(() => undefined);
    }
    const decoded = await ctx.decodeAudioData(bytes);
    const source = ctx.createBufferSource();
    source.buffer = decoded;
    source.connect(ctx.destination);
    const maxSeconds = NOTIFICATION_SOUND_MAX_MS / 1000;
    const stopAfterMs =
      decoded.duration > 0 && Number.isFinite(decoded.duration)
        ? Math.min(NOTIFICATION_SOUND_MAX_MS, Math.ceil(decoded.duration * 1000) + 100)
        : NOTIFICATION_SOUND_MAX_MS;
    let closed = false;
    const closeOnce = (): void => {
      if (closed) return;
      closed = true;
      if (timer !== undefined) window.clearTimeout(timer);
      try { source.stop(); } catch { /* already stopped */ }
      ctx.close().catch(() => undefined);
    };
    source.onended = closeOnce;
    source.start(ctx.currentTime, 0, maxSeconds);
    timer = window.setTimeout(closeOnce, stopAfterMs);
  } catch {
    if (timer !== undefined) window.clearTimeout(timer);
    ctx.close().catch(() => undefined);
    playChime();
  }
}

function playNotificationSound(getSoundUrl: () => string | null): void {
  const url = getSoundUrl();
  if (url === null || url.length === 0) {
    playChime();
    return;
  }
  if (typeof AudioContext === 'undefined') return;
  let ctx: AudioContext;
  try {
    ctx = new AudioContext();
  } catch {
    return;
  }
  void playCustomSoundOnContext(ctx, url);
}

export interface BrowserNotificationPortOptions {
  /** Optional custom sound URL provider; defaults to `getNotificationSoundUrl`. */
  readonly getSoundUrl?: (() => string | null) | undefined;
}

/**
 * The browser Notification API; where it is missing (an older browser, the desktop shell's web
 * view) the permission is `unsupported` and every call does nothing.
 */
export function browserNotificationPort(options?: BrowserNotificationPortOptions): NotificationPort {
  const supported = (): boolean => typeof window !== 'undefined' && 'Notification' in window;
  const getSoundUrl = options?.getSoundUrl ?? getNotificationSoundUrl;
  return {
    permission: () => (supported() ? permissionOf(Notification.permission) : 'unsupported'),
    requestPermission: async () => (supported() ? permissionOf(await Notification.requestPermission()) : 'unsupported'),
    show: ({ title, body, tag }, onClick) => {
      if (!supported()) return;
      // Some browsers throw here (no service worker, a revoked permission): the notification is skipped.
      try {
        const notification = new Notification(title, { body, tag });
        notification.onclick = (): void => { onClick(); notification.close(); };
      } catch {
        // Nothing shown; the attention store that triggered it never sees the error.
      }
    },
    hasFocus: () => document.hasFocus(),
    focusWindow: () => { window.focus(); },
    playSound: (): void => { playNotificationSound(getSoundUrl); },
  };
}

/**
 * Connects the notifier to the attention store; returns the stop function. It remembers the
 * last snapshot only: a list that is not loaded (before the first read, after a drop) is no
 * baseline, so the first snapshot after it announces nothing.
 */
export function startDesktopNotifications(notifier: DesktopNotifier = createDesktopNotifier(browserNotificationPort())): () => void {
  let previous: NotificationSnapshot | null = null;
  const update = (state: AttentionStoreState): void => {
    if (!state.loaded) { previous = null; return; }
    if (previous !== null && previous.items === state.items && previous.activity === state.activity) return;
    const prefs = useAppSettingsStore.getState().settings.notifications;
    const plans = planNotifications(previous, state, prefs);
    previous = { items: state.items, activity: state.activity };
    if (plans.length === 0) return;
    const navigation = useNavigationStore.getState();
    notifier.deliver(plans, {
      activeSessionId: navigation.activePage === 'home' ? navigation.activeSessionId : null,
      sound: resolveNotificationPreferences(prefs).sound,
      open: (sessionId) => {
        const nav = useNavigationStore.getState();
        if (sessionId === null) nav.setActivePage('home');
        else nav.openSession(sessionId);
      },
    });
  };
  const stop = useAttentionStore.subscribe(update);
  update(useAttentionStore.getState());
  return stop;
}
