import { act, cleanup, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CompiledThemePack, ThemeCompiledAsset, ThemeSlotValues, Value } from '@prometheon/contracts';
import {
  NOTIFICATION_SOUND_MAX_MS,
  browserNotificationPort,
  createDesktopNotifier,
  getNotificationSoundUrl,
  setNotificationSoundUrl,
  useNavigationStore,
  useProjectStore,
  useSessionStore,
} from '@prometheon/domain';
import {
  Empty,
  EmptyTitle,
  ErrorState,
  Protected,
  clearActiveThemePack,
  getThemeRuntime,
  setActiveThemePack,
  setThemeAssetResolver,
  subscribeThemeRuntime,
} from '@prometheon/ui';
import { AppSidebar } from './AppSidebar';
import { ShellLayout } from './shell/ShellLayout';
import { AppContextBar } from './shell/nav/AppContextBar';
import { AppTopbar } from './shell/nav/AppTopbar';
import { NavBrand } from './shell/nav/NavBrand';

const PNG_DATA_URL = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';
const SVG_DATA_URL = 'data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCI+PHBhdGggZD0iTTIgMmgxMHYxMEgyeiIvPjwvc3ZnPg==';
const WAV_DATA_URL = 'data:audio/wav;base64,UklGRiQAAABXQVZFZm10IBAAAAABAAEARKwAAIhYAQACABAAZGF0YQAAAAA=';

const BASE_ASSETS: readonly ThemeCompiledAsset[] = [
  { id: 'smoke', hash: 'h_smoke', media_type: 'image/png', path: '/api/themes/fx/assets/h_smoke', generated: false },
  { id: 'canvas_bg', hash: 'h_canvas', media_type: 'image/png', path: '/api/themes/fx/assets/h_canvas', generated: false },
  { id: 'nav_bg', hash: 'h_nav', media_type: 'image/png', path: '/api/themes/fx/assets/h_nav', generated: false },
  { id: 'logo_pic', hash: 'h_logo', media_type: 'image/png', path: '/api/themes/fx/assets/h_logo', generated: false },
  { id: 'logo_vec', hash: 'h_logo_vec', media_type: 'image/svg+xml', path: '/api/themes/fx/assets/h_logo_vec', generated: true },
  { id: 'skyline', hash: 'h_skyline', media_type: 'image/svg+xml', path: '/api/themes/fx/assets/h_skyline', generated: true },
  { id: 'banner_pic', hash: 'h_banner', media_type: 'image/png', path: '/api/themes/fx/assets/h_banner', generated: false },
  { id: 'fire_sheet', hash: 'h_fire', media_type: 'image/png', path: '/api/themes/fx/assets/h_fire', generated: false },
  { id: 'robot_default', hash: 'h_robot', media_type: 'image/png', path: '/api/themes/fx/assets/h_robot', generated: false },
  { id: 'robot_sessions', hash: 'h_sessions', media_type: 'image/png', path: '/api/themes/fx/assets/h_sessions', generated: false },
  { id: 'chime_file', hash: 'h_chime', media_type: 'audio/wav', path: '/api/themes/fx/assets/h_chime', generated: false },
  { id: 'chime_preview', hash: 'h_chime_prev', media_type: 'audio/wav', path: WAV_DATA_URL, generated: false },
];

function makeThemePack(options: {
  readonly slots?: Partial<ThemeSlotValues> | undefined;
  readonly art?: Readonly<Record<string, Value>> | undefined;
  readonly sounds?: Readonly<Record<string, Value>> | undefined;
  readonly assets?: readonly ThemeCompiledAsset[] | undefined;
}): CompiledThemePack {
  return {
    id: 'fx-test',
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'h_fx_test',
    stylesheet: '',
    runtime: {
      ...(options.slots !== undefined ? { slots: options.slots } : {}),
      ...(options.art !== undefined ? { art: options.art } : {}),
      ...(options.sounds !== undefined ? { sounds: options.sounds } : {}),
    },
    assets: [...(options.assets ?? BASE_ASSETS)],
  };
}

function testAssetResolver(path: string): string | null {
  if (path.startsWith('data:')) return path;
  if (path.startsWith('/api/themes/')) return path;
  return null;
}

interface FakeAudioSetup {
  readonly contexts: readonly FakeAudioContextInstance[];
  readonly oscillators: readonly { readonly frequency: { value: number }; readonly start: ReturnType<typeof vi.fn>; readonly stop: ReturnType<typeof vi.fn> }[];
  readonly bufferSources: readonly FakeBufferSource[];
  readonly decodeCalls: readonly ArrayBuffer[];
}

interface FakeBufferSource {
  buffer: AudioBuffer | null;
  onended: (() => void) | null;
  readonly connect: ReturnType<typeof vi.fn>;
  readonly start: ReturnType<typeof vi.fn>;
  readonly stop: ReturnType<typeof vi.fn>;
}

interface FakeAudioContextInstance {
  state: AudioContextState;
  readonly currentTime: number;
  readonly destination: object;
  readonly close: ReturnType<typeof vi.fn>;
  readonly resume: ReturnType<typeof vi.fn>;
  readonly decodeAudioData: ReturnType<typeof vi.fn>;
  readonly createBufferSource: ReturnType<typeof vi.fn>;
  readonly createGain: ReturnType<typeof vi.fn>;
  readonly createOscillator: ReturnType<typeof vi.fn>;
}

function stubFakeAudioContext(options?: {
  readonly decodedDuration?: number | undefined;
  readonly decodeError?: Error | undefined;
}): FakeAudioSetup {
  const contexts: FakeAudioContextInstance[] = [];
  const oscillators: { readonly frequency: { value: number }; readonly start: ReturnType<typeof vi.fn>; readonly stop: ReturnType<typeof vi.fn> }[] = [];
  const bufferSources: FakeBufferSource[] = [];
  const decodeCalls: ArrayBuffer[] = [];

  class FakeAudioContext {
    state: AudioContextState = 'running';
    readonly currentTime = 0;
    readonly destination = {};
    readonly close = vi.fn(() => Promise.resolve());
    readonly resume = vi.fn(() => { this.state = 'running'; return Promise.resolve(); });
    readonly decodeAudioData = vi.fn((buf: ArrayBuffer) => {
      decodeCalls.push(buf);
      if (options?.decodeError !== undefined) return Promise.reject(options.decodeError);
      const duration = options?.decodedDuration ?? 1.2;
      const decoded: AudioBuffer = {
        duration,
        length: Math.max(1, Math.round(duration * 44_100)),
        numberOfChannels: 1,
        sampleRate: 44_100,
        getChannelData: () => new Float32Array(1),
        copyFromChannel: (): void => undefined,
        copyToChannel: (): void => undefined,
      };
      return Promise.resolve(decoded);
    });
    readonly createBufferSource = vi.fn(() => {
      const source: FakeBufferSource = {
        buffer: null,
        onended: null,
        connect: vi.fn(),
        start: vi.fn(),
        stop: vi.fn(),
      };
      bufferSources.push(source);
      return source;
    });
    readonly createGain = vi.fn(() => ({
      connect: vi.fn(),
      gain: {
        setValueAtTime: vi.fn(),
        exponentialRampToValueAtTime: vi.fn(),
      },
    }));
    readonly createOscillator = vi.fn(() => {
      const osc = {
        frequency: { value: 0 },
        connect: vi.fn(),
        start: vi.fn(),
        stop: vi.fn(),
      };
      oscillators.push(osc);
      return osc;
    });

    constructor() {
      contexts.push(this);
    }
  }

  vi.stubGlobal('AudioContext', FakeAudioContext);
  return { contexts, oscillators, bufferSources, decodeCalls };
}

async function flushMicrotasks(): Promise<void> {
  for (let i = 0; i < 6; i += 1) {
    await Promise.resolve();
  }
}

beforeEach(() => {
  window.localStorage.clear();
  clearActiveThemePack();
  setThemeAssetResolver(testAssetResolver);
  setNotificationSoundUrl(null);
  useNavigationStore.getState().resetNavigation();
  useProjectStore.getState().reset();
  useSessionStore.getState().reset();
});

afterEach(() => {
  cleanup();
  clearActiveThemePack();
  setThemeAssetResolver(null);
  setNotificationSoundUrl(null);
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe('ShellLayout backdrop and art slots (FX-02)', () => {
  it('renders no backdrop or art slot elements under the built-in base theme', () => {
    render(
      <ShellLayout
        nav={<div data-testid="r-nav">Nav</div>}
        main={<div data-testid="r-main">Main</div>}
      />,
    );

    const root = screen.getByTestId('flow-workbench');
    expect(root.querySelector('[data-fx-backdrop]')).toBeNull();
    expect(root.querySelector('[data-fx-art]')).toBeNull();
    expect(screen.getByTestId('r-nav').parentElement?.getAttribute('data-shell-region')).toBe('float-bottom');
  });

  it('mounts backdrop.app, backdrop.canvas, backdrop.nav, nav.footer and page.banner in their shell regions', () => {
    setActiveThemePack(
      makeThemePack({
        slots: { 'nav.model': 'sidebar' },
        art: {
          'backdrop.app': { image: 'smoke', opacity: 0.4, dim: 0.2 },
          'backdrop.canvas': { image: 'canvas_bg', opacity: 0.5 },
          'backdrop.nav': { image: 'nav_bg', opacity: 0.35 },
          'nav.footer': { vector: 'skyline' },
          'page.banner': { image: 'banner_pic', fit: 'cover' },
        },
      }),
    );

    render(
      <ShellLayout
        nav={<div data-testid="r-nav">Nav</div>}
        main={<div data-testid="r-main">Main</div>}
      />,
    );

    const root = screen.getByTestId('flow-workbench');
    const navRegion = screen.getByTestId('r-nav').parentElement;
    const mainRegion = screen.getByRole('main');

    expect(root.className).toContain('isolate');
    const appBackdrop = root.querySelector(':scope > [data-fx-backdrop="backdrop.app"]');
    expect(appBackdrop).not.toBeNull();
    expect(appBackdrop?.className).toContain('-z-10');
    expect(appBackdrop?.getAttribute('aria-hidden')).toBe('true');

    const navBackdrop = navRegion?.querySelector(':scope > [data-fx-backdrop="backdrop.nav"]');
    expect(navBackdrop).not.toBeNull();
    expect(navBackdrop?.className).toContain('-z-20');

    const navFooter = navRegion?.querySelector('[data-fx-art="nav.footer"]');
    expect(navFooter).not.toBeNull();
    expect(navFooter?.getAttribute('data-fx-art-kind')).toBe('vector');
    expect(navFooter?.getAttribute('aria-hidden')).toBe('true');
    expect(navFooter?.className).toContain('pointer-events-none');
    expect(navFooter?.className).toContain('-z-10');
    expect(navFooter?.className).toContain('[@media(max-height:560px)]:hidden');
    // nav.footer precedes {nav} and composites strictly behind AppSidebar controls; nav region moves bg-sidebar behind both.
    const navChildren = Array.from(navRegion?.children ?? []);
    if (navBackdrop === null || navBackdrop === undefined || navFooter === null || navFooter === undefined) {
      throw new Error('Expected navBackdrop and navFooter elements to render.');
    }
    expect(navChildren.indexOf(navBackdrop)).toBeLessThan(navChildren.indexOf(navFooter));
    expect(navChildren.indexOf(navFooter)).toBeLessThan(navChildren.indexOf(screen.getByTestId('r-nav')));
    expect(navRegion?.className).toContain('has-[>[data-fx-backdrop]]:bg-sidebar');
    expect(navRegion?.className).toContain('has-[>[data-fx-art]]:bg-sidebar');
    expect(navRegion?.className).toContain('has-[>[data-fx-backdrop]]:[&_[data-part=nav]]:bg-transparent');
    expect(navRegion?.className).toContain('has-[>[data-fx-backdrop]]:[&_[data-part=rail]]:bg-transparent');
    expect(navRegion?.className).toContain('[&:has([data-collapsed=true])>[data-fx-art]]:hidden');

    const canvasBackdrop = mainRegion.querySelector(':scope > [data-fx-backdrop="backdrop.canvas"]');
    expect(canvasBackdrop).not.toBeNull();
    expect(canvasBackdrop?.className).toContain('-z-10');
    expect(mainRegion.className).toContain('[&:not(:has(.prometheon-bg-transparent))>[data-fx-backdrop]]:hidden');
    expect(mainRegion.className).toContain('[&:has(.prometheon-bg-transparent):has(>[data-fx-backdrop])]:bg-canvas');
    expect(mainRegion.className).toContain('[&_div:has(>.react-flow>.prometheon-bg-transparent)]:bg-transparent');

    const pageBanner = mainRegion.querySelector(':scope > [data-fx-art="page.banner"]');
    expect(pageBanner).not.toBeNull();
    expect(pageBanner?.getAttribute('data-fx-art-kind')).toBe('picture');
    expect(pageBanner?.getAttribute('aria-hidden')).toBe('true');
    expect(pageBanner?.className).toContain('pointer-events-none');

    // Clearing the pack restores the exact built-in state.
    act(() => { clearActiveThemePack(); });
    expect(root.querySelector('[data-fx-backdrop]')).toBeNull();
    expect(root.querySelector('[data-fx-art]')).toBeNull();
  });

  it('mounts backdrop.nav inside the top region when nav.model is topbar and supports sprite page.banner', () => {
    setActiveThemePack(
      makeThemePack({
        slots: { 'nav.model': 'topbar' },
        art: {
          'backdrop.nav': { image: 'nav_bg', opacity: 0.4 },
          'page.banner': {
            sprite: { image: 'fire_sheet', frames: 8, axis: 'y', fps: 12, rendering: 'pixelated' },
          },
        },
      }),
    );

    render(
      <ShellLayout
        nav={<div data-testid="r-topbar">Topbar</div>}
        main={<div data-testid="r-main">Main</div>}
      />,
    );

    const topRegion = screen.getByTestId('r-topbar').parentElement;
    expect(topRegion?.getAttribute('data-shell-region')).toBe('top');
    expect(topRegion?.className).toContain('z-30');
    expect(topRegion?.className).toContain('has-[>[data-fx-backdrop]]:bg-sidebar');
    expect(topRegion?.className).toContain('has-[>[data-fx-backdrop]]:[&_[data-part=nav]]:bg-transparent');
    const topBackdrop = topRegion?.querySelector(':scope > [data-fx-backdrop="backdrop.nav"]');
    expect(topBackdrop).not.toBeNull();
    expect(topBackdrop?.className).toContain('-z-20');

    const banner = screen.getByRole('main').querySelector('[data-fx-art="page.banner"]');
    expect(banner?.getAttribute('data-fx-art-kind')).toBe('sprite');
    expect(banner?.querySelector('[data-fx-sprite]')).not.toBeNull();
  });
});

describe('NavBrand brand.mark slot across navigations (FX-02)', () => {
  it('shows the built-in flame icon mark under base and replaces it with brand.mark in sidebar, topbar, and context bar', () => {
    const { container, rerender } = render(<NavBrand orientation="vertical" compact={false} />);
    expect(container.querySelector('[data-fx-art="brand.mark"]')).toBeNull();
    const defaultSvg = container.querySelector('[data-testid="brand-mark-default"] svg');
    expect(defaultSvg).not.toBeNull();
    expect(defaultSvg?.getAttribute('data-brand-flame')).toBe('prometheon');
    expect(defaultSvg?.getAttribute('class') ?? '').not.toContain('lucide-workflow');
    expect(container.textContent).toContain('Prometheon');

    act(() => {
      setActiveThemePack(
        makeThemePack({
          art: { 'brand.mark': { image: 'logo_pic', fit: 'contain' } },
          assets: [
            { id: 'logo_pic', hash: 'h_logo', media_type: 'image/png', path: PNG_DATA_URL, generated: false },
          ],
        }),
      );
    });

    const picMark = container.querySelector<HTMLImageElement>('[data-fx-art="brand.mark"]');
    expect(picMark).not.toBeNull();
    expect(picMark?.getAttribute('src')).toBe(PNG_DATA_URL);
    expect(picMark?.getAttribute('aria-hidden')).toBe('true');

    // Compact mode renders only the themed mark (no wordmark text).
    rerender(<NavBrand orientation="vertical" compact />);
    expect(container.querySelector('[data-fx-art="brand.mark"]')).not.toBeNull();
    expect(container.textContent).toBe('');

    // Vector brand.mark renders inside AppSidebar, AppTopbar, and dock AppContextBar without breaking capture testids.
    act(() => {
      setActiveThemePack(
        makeThemePack({
          art: { 'brand.mark': { vector: 'logo_vec' } },
          assets: [
            { id: 'logo_vec', hash: 'h_logo_vec', media_type: 'image/svg+xml', path: SVG_DATA_URL, generated: true },
          ],
        }),
      );
    });

    cleanup();
    render(
      <>
        <AppSidebar savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} />
        <AppTopbar savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} />
        <AppContextBar savedFlows={[]} activeFlowId="flow_1" onSelectFlow={vi.fn()} />
      </>,
    );
    const sidebar = screen.getByTestId('app-sidebar');
    const topbar = screen.getByTestId('app-topbar');
    const contextBar = screen.getByTestId('app-context-bar');
    expect(sidebar.querySelector('[data-fx-art="brand.mark"]')?.getAttribute('data-fx-art-kind')).toBe('vector');
    expect(topbar.querySelector('[data-fx-art="brand.mark"]')?.getAttribute('data-fx-art-kind')).toBe('vector');
    expect(contextBar.querySelector('[data-fx-art="brand.mark"]')?.getAttribute('data-fx-art-kind')).toBe('vector');
    expect(sidebar.querySelector('[data-testid="nav-item-settings"]')).not.toBeNull();
  });

  it('falls back to the built-in mark inside a locked Protected surface', () => {
    setActiveThemePack(
      makeThemePack({
        art: { 'brand.mark': { image: 'logo_pic' } },
        assets: [{ id: 'logo_pic', hash: 'h_logo', media_type: 'image/png', path: PNG_DATA_URL, generated: false }],
      }),
    );

    const { container } = render(
      <Protected level="locked" as="div">
        <NavBrand orientation="vertical" compact={false} />
      </Protected>,
    );
    expect(container.querySelector('[data-fx-art="brand.mark"]')).toBeNull();
    expect(container.querySelector('svg')).not.toBeNull();
  });
});

describe('Empty slots (empty.default, empty.sessions) and Protected skip ruling (FX-01 #160)', () => {
  it('renders empty.default and empty.sessions above children and falls back cleanly', () => {
    render(
      <>
        <Empty testId="empty-def"><EmptyTitle>Nothing here</EmptyTitle></Empty>
        <Empty testId="empty-ses" artSlot="empty.sessions"><EmptyTitle>No sessions</EmptyTitle></Empty>
      </>,
    );
    expect(screen.getByTestId('empty-def').querySelector('[data-fx-art]')).toBeNull();
    expect(screen.getByTestId('empty-ses').querySelector('[data-fx-art]')).toBeNull();

    // Only empty.default defined: both empty states display empty.default.
    act(() => {
      setActiveThemePack(
        makeThemePack({
          art: { 'empty.default': { image: 'robot_default', fit: 'contain' } },
        }),
      );
    });
    expect(screen.getByTestId('empty-def').querySelector('[data-fx-art="empty.default"]')).not.toBeNull();
    expect(screen.getByTestId('empty-ses').querySelector('[data-fx-art="empty.default"]')).not.toBeNull();

    // Both defined: empty.sessions overrides empty.default on the sessions empty state.
    act(() => {
      setActiveThemePack(
        makeThemePack({
          art: {
            'empty.default': { image: 'robot_default', fit: 'contain' },
            'empty.sessions': { image: 'robot_sessions', fit: 'contain' },
          },
        }),
      );
    });
    expect(screen.getByTestId('empty-def').querySelector('[data-fx-art="empty.default"]')?.getAttribute('src')).toBe('/api/themes/fx/assets/h_robot');
    expect(screen.getByTestId('empty-ses').querySelector('[data-fx-art="empty.sessions"]')?.getAttribute('src')).toBe('/api/themes/fx/assets/h_sessions');
  });

  it('never renders theme SlotArt inside ErrorState or any guarded/locked Protected Empty (FX-01 #160)', () => {
    setActiveThemePack(
      makeThemePack({
        art: {
          'empty.default': { image: 'robot_default', fit: 'contain' },
          'empty.sessions': { image: 'robot_sessions', fit: 'contain' },
        },
      }),
    );

    render(
      <>
        <ErrorState title="Something broke" testId="err-empty" onRetry={vi.fn()} />
        <Protected level="guarded" as="div">
          <Empty testId="guarded-empty" artSlot="empty.sessions">
            <EmptyTitle>Guarded</EmptyTitle>
          </Empty>
        </Protected>
        <Protected level="locked" as="div">
          <Empty testId="locked-empty">
            <EmptyTitle>Locked</EmptyTitle>
          </Empty>
        </Protected>
      </>,
    );

    expect(screen.getByTestId('err-empty').querySelector('[data-fx-art]')).toBeNull();
    expect(screen.getByTestId('guarded-empty').querySelector('[data-fx-art]')).toBeNull();
    expect(screen.getByTestId('locked-empty').querySelector('[data-fx-art]')).toBeNull();
  });
});

describe('Notification sound slot (notify) and CSP / 5-second cap (PACK-03 #145)', () => {
  it('decodes data:audio/* preview URLs via AudioContext.decodeAudioData without fetch or <audio>', async () => {
    const audio = stubFakeAudioContext({ decodedDuration: 0.8 });
    const fetchSpy = vi.fn();
    vi.stubGlobal('fetch', fetchSpy);
    const createElementSpy = vi.spyOn(document, 'createElement');

    setNotificationSoundUrl(WAV_DATA_URL);
    expect(getNotificationSoundUrl()).toBe(WAV_DATA_URL);

    browserNotificationPort().playSound();
    await flushMicrotasks();

    expect(fetchSpy).not.toHaveBeenCalled();
    expect(createElementSpy.mock.calls.some(([tag]) => tag.toLowerCase() === 'audio')).toBe(false);
    expect(audio.decodeCalls).toHaveLength(1);
    expect(audio.decodeCalls[0]?.byteLength).toBeGreaterThan(0);
    expect(audio.bufferSources).toHaveLength(1);
    expect(audio.bufferSources[0]?.start).toHaveBeenCalledWith(0, 0, NOTIFICATION_SOUND_MAX_MS / 1000);
    expect(audio.oscillators).toHaveLength(0);
  });

  it('fetches same-origin theme sound URLs and enforces the 5-second playback cap', async () => {
    vi.useFakeTimers();
    const audio = stubFakeAudioContext({ decodedDuration: 12 });
    const sampleBytes = new Uint8Array([82, 73, 70, 70, 36, 0, 0, 0]).buffer;
    const fetchSpy = vi.fn(() => Promise.resolve({ ok: true, arrayBuffer: () => Promise.resolve(sampleBytes) }));
    vi.stubGlobal('fetch', fetchSpy);

    setNotificationSoundUrl('/api/themes/fx/assets/h_chime');
    browserNotificationPort().playSound();
    await flushMicrotasks();

    expect(fetchSpy).toHaveBeenCalledWith('/api/themes/fx/assets/h_chime');
    expect(audio.bufferSources).toHaveLength(1);
    const source = audio.bufferSources[0];
    expect(source?.start).toHaveBeenCalledWith(0, 0, 5);
    expect(source?.stop).not.toHaveBeenCalled();

    vi.advanceTimersByTime(NOTIFICATION_SOUND_MAX_MS);
    expect(source?.stop).toHaveBeenCalledTimes(1);
    expect(audio.contexts[0]?.close).toHaveBeenCalledTimes(1);
  });

  it('plays only when sound is enabled and falls back to the built-in chime when unset or failing', async () => {
    const audio = stubFakeAudioContext();
    const fetchSpy = vi.fn(() => Promise.resolve({ ok: false, arrayBuffer: () => Promise.resolve(new ArrayBuffer(0)) }));
    vi.stubGlobal('fetch', fetchSpy);

    class GrantedNotification {
      static readonly permission = 'granted';
      onclick: (() => void) | null = null;
      close(): void { /* noop */ }
    }
    vi.stubGlobal('Notification', GrantedNotification);

    setNotificationSoundUrl('/api/themes/fx/assets/h_chime');
    const notifier = createDesktopNotifier(browserNotificationPort());

    // Sound off: never fetches or opens AudioContext.
    notifier.sendTest(false);
    await flushMicrotasks();
    expect(fetchSpy).not.toHaveBeenCalled();
    expect(audio.contexts).toHaveLength(0);

    // Sound on with failing fetch (404): closes first context and falls back to built-in oscillator chime.
    notifier.sendTest(true);
    await flushMicrotasks();
    expect(fetchSpy).toHaveBeenCalledTimes(1);
    expect(audio.contexts[0]?.close).toHaveBeenCalled();
    expect(audio.oscillators).toHaveLength(2);

    // Clearing the sound URL (or setting empty string) plays the built-in chime directly without fetch.
    setNotificationSoundUrl('');
    expect(getNotificationSoundUrl()).toBeNull();
    browserNotificationPort().playSound();
    expect(fetchSpy).toHaveBeenCalledTimes(1);
    expect(audio.oscillators).toHaveLength(4);
  });

  it('falls back to the built-in chime when decodeAudioData rejects or a non-audio data URL is supplied', async () => {
    const audio = stubFakeAudioContext({ decodeError: new Error('corrupt audio') });
    setNotificationSoundUrl(WAV_DATA_URL);
    browserNotificationPort().playSound();
    await flushMicrotasks();
    expect(audio.contexts[0]?.close).toHaveBeenCalled();
    expect(audio.oscillators).toHaveLength(2);

    // Non-audio data URL is rejected before decodeAudioData.
    const nextAudio = stubFakeAudioContext();
    setNotificationSoundUrl('data:text/plain;base64,SGVsbG8=');
    browserNotificationPort().playSound();
    await flushMicrotasks();
    expect(nextAudio.decodeCalls).toHaveLength(0);
    expect(nextAudio.oscillators).toHaveLength(2);
  });

  it('allows loopback and blob sound URLs while refusing remote, protocol-relative and credentialed URLs', async () => {
    const sampleBytes = new Uint8Array([82, 73, 70, 70, 36, 0, 0, 0]).buffer;

    // Allowed: loopback daemon URLs (127.0.0.1, localhost, [::1]) and blob: URLs.
    for (const allowedUrl of [
      'http://127.0.0.1:8421/api/themes/fx/assets/h_chime',
      'http://localhost:8421/api/themes/fx/assets/h_chime',
      'http://[::1]:8421/api/themes/fx/assets/h_chime',
      'blob:http://localhost:5173/sound-id',
    ]) {
      const audio = stubFakeAudioContext({ decodedDuration: 0.5 });
      const fetchSpy = vi.fn(() => Promise.resolve({ ok: true, arrayBuffer: () => Promise.resolve(sampleBytes) }));
      vi.stubGlobal('fetch', fetchSpy);
      setNotificationSoundUrl(allowedUrl);
      browserNotificationPort().playSound();
      await flushMicrotasks();
      expect(fetchSpy).toHaveBeenCalledWith(allowedUrl);
      expect(audio.bufferSources).toHaveLength(1);
      expect(audio.oscillators).toHaveLength(0);
    }

    // Refused: remote hosts, protocol-relative, credentialed loopback, and non-HTTP schemes never call fetch.
    for (const refusedUrl of [
      'https://evil.example/chime.wav',
      'http://evil.example/chime.wav',
      '//evil.example/chime.wav',
      'http://user:pass@127.0.0.1:8421/api/themes/fx/assets/h_chime',
      'file:///tmp/chime.wav',
    ]) {
      const audio = stubFakeAudioContext();
      const fetchSpy = vi.fn();
      vi.stubGlobal('fetch', fetchSpy);
      setNotificationSoundUrl(refusedUrl);
      browserNotificationPort().playSound();
      await flushMicrotasks();
      expect(fetchSpy).not.toHaveBeenCalled();
      expect(audio.bufferSources).toHaveLength(0);
      expect(audio.oscillators).toHaveLength(2);
    }
  });

  it('syncs runtime.sounds.notify into domain via subscribeThemeRuntime and clears on base', () => {
    const sync = (): void => {
      const runtime = getThemeRuntime();
      const soundId = runtime.sounds['notify'];
      setNotificationSoundUrl(typeof soundId === 'string' && soundId.length > 0 ? runtime.assetUrl(soundId) : null);
    };
    const unsubscribe = subscribeThemeRuntime(sync);
    try {
      sync();
      expect(getNotificationSoundUrl()).toBeNull();

      setActiveThemePack(makeThemePack({ sounds: { notify: 'chime_file' } }));
      expect(getNotificationSoundUrl()).toBe('/api/themes/fx/assets/h_chime');

      setActiveThemePack(makeThemePack({ sounds: { notify: 'chime_preview' } }));
      expect(getNotificationSoundUrl()).toBe(WAV_DATA_URL);

      clearActiveThemePack();
      expect(getNotificationSoundUrl()).toBeNull();
    } finally {
      unsubscribe();
    }
  });
});
