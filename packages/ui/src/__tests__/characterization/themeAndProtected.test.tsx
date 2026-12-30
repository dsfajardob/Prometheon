import { createRef } from 'react';
import type { KeyboardEvent, ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  THEME_ANNOTATION_ANCHORS,
  THEME_GUARDED_ANCHORS,
  THEME_GUARDED_SLOTS,
  THEME_SLOT_DEFAULTS,
  THEME_SLOT_NAMES,
} from '@prometheon/contracts';
import type { CompiledThemePack, ThemeSlotValues } from '@prometheon/contracts';
import {
  ARMED_CONFIRM_DELAY_MS,
  Protected,
  THEME_STORAGE_KEY,
  ThemePreviewProvider,
  ThemeProvider,
  ThemeToggle,
  anchorFollowsTheme,
  applyThemeToDocument,
  clearActiveThemePack,
  detectSystemTheme,
  getStoredThemePreference,
  resolveThemePreference,
  setActiveThemePack,
  setThemePreference,
  slotFollowsTheme,
  subscribeTheme,
  syncThemeFromStorage,
  useArmedConfirm,
  useProtectedLevel,
  useTheme,
  useThemeRuntime,
  useThemeSlot,
} from '../../index';

interface FakeMediaQueryController {
  readonly setDark: (matches: boolean) => void;
  readonly listenerCount: () => number;
}

function installMatchMediaStub(initialDark: boolean): FakeMediaQueryController {
  let dark = initialDark;
  const changeListeners = new Set<EventListener>();

  vi.spyOn(window, 'matchMedia').mockImplementation((query: string): MediaQueryList => {
    const isDarkQuery = query === '(prefers-color-scheme: dark)';
    const mql: MediaQueryList = {
      get matches(): boolean {
        return isDarkQuery ? dark : false;
      },
      media: query,
      onchange: null,
      addEventListener: (_type: string, listener: EventListenerOrEventListenerObject): void => {
        if (isDarkQuery && typeof listener === 'function') {
          changeListeners.add(listener);
        }
      },
      removeEventListener: (_type: string, listener: EventListenerOrEventListenerObject): void => {
        if (isDarkQuery && typeof listener === 'function') {
          changeListeners.delete(listener);
        }
      },
      addListener: (): void => undefined,
      removeListener: (): void => undefined,
      dispatchEvent: (): boolean => true,
    };
    return mql;
  });

  return {
    setDark(matches: boolean): void {
      dark = matches;
      const event = new Event('change');
      for (const listener of [...changeListeners]) {
        listener(event);
      }
    },
    listenerCount(): number {
      return changeListeners.size;
    },
  };
}

function makePack(
  overrides: Partial<CompiledThemePack> = {},
  slots: Partial<ThemeSlotValues> = {},
): CompiledThemePack {
  return {
    id: 'char-pack',
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'h_char_theme',
    stylesheet: '',
    runtime: { slots },
    ...overrides,
  };
}

function resetThemeState(): void {
  clearActiveThemePack();
  localStorage.clear();
  setThemePreference('light');
  localStorage.removeItem(THEME_STORAGE_KEY);
  syncThemeFromStorage();
}

beforeEach(() => {
  resetThemeState();
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  resetThemeState();
});

describe('theme preference persistence and resolution (prometheon.theme.v1)', () => {
  it('defaults to light when storage is empty or holds invalid values and persists light/dark/system', () => {
    expect(THEME_STORAGE_KEY).toBe('prometheon.theme.v1');
    expect(getStoredThemePreference()).toBe('light');

    for (const invalid of ['', 'DARK', 'sepia', 'auto', '{}']) {
      localStorage.setItem(THEME_STORAGE_KEY, invalid);
      expect(getStoredThemePreference()).toBe('light');
    }

    expect(setThemePreference('dark')).toBe('dark');
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe('dark');
    expect(document.documentElement.classList.contains('dark')).toBe(true);
    expect(document.documentElement.dataset['theme']).toBe('dark');
    expect(document.documentElement.dataset['themePreference']).toBe('dark');
    expect(document.documentElement.style.colorScheme).toBe('dark');

    expect(setThemePreference('light')).toBe('light');
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe('light');
    expect(document.documentElement.classList.contains('dark')).toBe(false);
    expect(document.documentElement.dataset['theme']).toBe('light');
    expect(document.documentElement.dataset['themePreference']).toBe('light');
    expect(document.documentElement.style.colorScheme).toBe('light');

    const media = installMatchMediaStub(true);
    expect(detectSystemTheme()).toBe('dark');
    expect(resolveThemePreference('system')).toBe('dark');
    expect(setThemePreference('system')).toBe('dark');
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe('system');
    expect(document.documentElement.classList.contains('dark')).toBe(true);
    expect(document.documentElement.dataset['theme']).toBe('dark');
    expect(document.documentElement.dataset['themePreference']).toBe('system');

    media.setDark(false);
    expect(applyThemeToDocument('system')).toBe('light');
  });

  it('reacts to OS color-scheme changes inside ThemeProvider only while preference is system, and cleans up on unmount', () => {
    const media = installMatchMediaStub(false);

    function ThemeProbe(): ReactElement {
      const { preference, resolvedTheme } = useTheme();
      return (
        <div
          data-testid="theme-probe"
          data-pref={preference}
          data-resolved={resolvedTheme}
        />
      );
    }

    localStorage.setItem(THEME_STORAGE_KEY, 'system');
    const { unmount } = render(
      <ThemeProvider>
        <ThemeProbe />
      </ThemeProvider>,
    );

    expect(media.listenerCount()).toBe(1);
    const probe = screen.getByTestId('theme-probe');
    expect(probe.getAttribute('data-pref')).toBe('system');
    expect(probe.getAttribute('data-resolved')).toBe('light');

    act(() => {
      media.setDark(true);
    });
    expect(probe.getAttribute('data-resolved')).toBe('dark');
    expect(document.documentElement.classList.contains('dark')).toBe(true);

    // Explicit light mode ignores subsequent OS scheme flips.
    act(() => {
      setThemePreference('light');
    });
    expect(probe.getAttribute('data-resolved')).toBe('light');
    act(() => {
      media.setDark(false);
      media.setDark(true);
    });
    expect(probe.getAttribute('data-resolved')).toBe('light');
    expect(document.documentElement.classList.contains('dark')).toBe(false);

    unmount();
    expect(media.listenerCount()).toBe(0);
  });

  it('syncThemeFromStorage reconciles storage changes without firing spurious notifications', () => {
    const listener = vi.fn<() => void>();
    const unsubscribe = subscribeTheme(listener);

    expect(syncThemeFromStorage()).toEqual({ preference: 'light', resolvedTheme: 'light' });
    expect(listener).not.toHaveBeenCalled();

    localStorage.setItem(THEME_STORAGE_KEY, 'dark');
    expect(syncThemeFromStorage()).toEqual({ preference: 'dark', resolvedTheme: 'dark' });
    expect(listener).toHaveBeenCalledTimes(1);

    // Re-syncing identical state does not emit again.
    expect(syncThemeFromStorage()).toEqual({ preference: 'dark', resolvedTheme: 'dark' });
    expect(listener).toHaveBeenCalledTimes(1);

    unsubscribe();
  });

  it('honors one-mode theme pack overrides without mutating persisted preference in localStorage', () => {
    setThemePreference('light');
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe('light');

    const { rerender } = render(<ThemeToggle />);
    expect(screen.getByTestId('theme-option-light').getAttribute('aria-pressed')).toBe('true');

    // Activating a dark-only pack forces resolvedTheme='dark' and disables non-dark options.
    act(() => {
      setActiveThemePack(makePack({ id: 'dark-only', modes: ['dark'] }));
    });
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe('light');
    expect(document.documentElement.classList.contains('dark')).toBe(true);
    expect(screen.getByTestId('theme-toggle').getAttribute('data-theme-preference')).toBe('light');
    expect(screen.getByTestId('theme-toggle').getAttribute('data-resolved-theme')).toBe('dark');
    expect(screen.getByTestId('theme-option-dark').getAttribute('aria-pressed')).toBe('true');
    expect(screen.getByTestId('theme-option-light').hasAttribute('disabled')).toBe(true);
    expect(screen.getByTestId('theme-option-system').hasAttribute('disabled')).toBe(true);

    // Compact toggle disables while forced and toggles directly light <-> dark when unlocked.
    rerender(<ThemeToggle compact />);
    expect(screen.getByTestId('theme-toggle').hasAttribute('disabled')).toBe(true);

    act(() => {
      clearActiveThemePack();
    });
    expect(document.documentElement.classList.contains('dark')).toBe(false);
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe('light');

    const compactBtn = screen.getByTestId('theme-toggle');
    expect(compactBtn.hasAttribute('disabled')).toBe(false);
    fireEvent.click(compactBtn);
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe('dark');
    expect(document.documentElement.classList.contains('dark')).toBe(true);
    fireEvent.click(compactBtn);
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe('light');
    expect(document.documentElement.classList.contains('dark')).toBe(false);
  });

  it('degrades gracefully when localStorage throws', () => {
    vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => {
      throw new Error('storage blocked');
    });
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('quota exceeded');
    });

    expect(getStoredThemePreference()).toBe('light');
    expect(() => setThemePreference('dark')).not.toThrow();
    expect(document.documentElement.dataset['theme']).toBe('dark');
  });
});

describe('<Protected level="locked" | "guarded"> surface contract', () => {
  it('marks direct DOM children without wrappers, supports opt-in wrapper elements, and escalates nested levels monotonically', () => {
    const innerRef = createRef<HTMLDivElement>();

    function LevelBadge(props: { readonly id: string }): ReactElement {
      return <span data-testid={props.id}>{useProtectedLevel() ?? 'none'}</span>;
    }

    render(
      <div data-testid="root-container">
        <LevelBadge id="outside" />
        <Protected level="guarded">
          <div ref={innerRef} data-testid="guarded-surface" className="custom-box">
            <LevelBadge id="in-guarded" />
            <Protected level="locked">
              <section data-testid="escalated-locked">
                <LevelBadge id="in-escalated" />
              </section>
            </Protected>
          </div>
        </Protected>
        <Protected level="locked" as="section" className="locked-wrapper">
          <Protected level="guarded">
            <div data-testid="downgrade-attempt">
              <LevelBadge id="in-locked-outer" />
            </div>
          </Protected>
        </Protected>
        <Protected level="guarded" as="span">
          <LevelBadge id="contents-wrapper-child" />
        </Protected>
      </div>,
    );

    expect(innerRef.current).toBe(screen.getByTestId('guarded-surface'));
    expect(screen.getByTestId('guarded-surface').parentElement).toBe(
      screen.getByTestId('root-container'),
    );
    expect(screen.getByTestId('guarded-surface').getAttribute('data-protected')).toBe('guarded');
    expect(screen.getByTestId('guarded-surface').className).toBe('custom-box');
    expect(screen.getByTestId('escalated-locked').getAttribute('data-protected')).toBe('locked');
    expect(screen.getByTestId('downgrade-attempt').getAttribute('data-protected')).toBe('locked');

    const contentsWrapper = screen.getByTestId('contents-wrapper-child').parentElement;
    expect(contentsWrapper?.tagName).toBe('SPAN');
    expect(contentsWrapper?.getAttribute('data-protected')).toBe('guarded');
    expect(contentsWrapper?.className).toBe('contents');

    expect(screen.getByTestId('outside').textContent).toBe('none');
    expect(screen.getByTestId('in-guarded').textContent).toBe('guarded');
    expect(screen.getByTestId('in-escalated').textContent).toBe('locked');
    expect(screen.getByTestId('in-locked-outer').textContent).toBe('locked');
  });

  it('throws when wrapping a non-DOM component without opting into an `as` wrapper element', () => {
    const quiet = vi.spyOn(console, 'error').mockImplementation(() => undefined);
    function CustomSurface(): ReactElement {
      return <div>Surface</div>;
    }
    try {
      expect(() =>
        render(
          <Protected level="locked">
            <CustomSurface />
          </Protected>,
        ),
      ).toThrow(/DOM element/u);
    } finally {
      quiet.mockRestore();
    }
  });

  it('isolates theme runtime and contract slots per protection level and lets ThemePreviewProvider preview inside locked surfaces', () => {
    const previewPack = makePack(
      { id: 'preview-slot-pack' },
      { 'nav.model': 'topbar' },
    );
    act(() => {
      setActiveThemePack(
        makePack(
          { id: 'slot-override-pack' },
          {
            'nav.model': 'rail',
            'node.card': 'banner',
            'dialog.placement': 'top',
            'stop.model': 'round',
          },
        ),
      );
    });

    function RuntimeProbe(props: { readonly id: string }): ReactElement {
      const runtime = useThemeRuntime();
      const navModel = useThemeSlot('nav.model');
      const dialogPlacement = useThemeSlot('dialog.placement');
      const stopModel = useThemeSlot('stop.model');
      return (
        <div
          data-testid={props.id}
          data-pack={runtime.packId ?? 'base'}
          data-builtin={String(runtime.isBuiltin)}
          data-nav={navModel}
          data-dialog-placement={dialogPlacement}
          data-stop-model={stopModel}
        />
      );
    }

    render(
      <>
        <RuntimeProbe id="unprotected" />
        <Protected level="guarded">
          <div>
            <RuntimeProbe id="guarded" />
          </div>
        </Protected>
        <Protected level="locked">
          <div>
            <RuntimeProbe id="locked" />
            <ThemePreviewProvider pack={previewPack}>
              <RuntimeProbe id="preview-inside-locked" />
            </ThemePreviewProvider>
          </div>
        </Protected>
      </>,
    );

    // Unprotected sees active pack overrides.
    const unprotected = screen.getByTestId('unprotected');
    expect(unprotected.getAttribute('data-pack')).toBe('slot-override-pack');
    expect(unprotected.getAttribute('data-builtin')).toBe('false');
    expect(unprotected.getAttribute('data-nav')).toBe('rail');
    expect(unprotected.getAttribute('data-dialog-placement')).toBe('top');
    expect(unprotected.getAttribute('data-stop-model')).toBe('round');

    // Locked always resolves to built-in base runtime and defaults.
    const locked = screen.getByTestId('locked');
    expect(locked.getAttribute('data-pack')).toBe('base');
    expect(locked.getAttribute('data-builtin')).toBe('true');
    expect(locked.getAttribute('data-nav')).toBe(THEME_SLOT_DEFAULTS['nav.model']);
    expect(locked.getAttribute('data-dialog-placement')).toBe(THEME_SLOT_DEFAULTS['dialog.placement']);
    expect(locked.getAttribute('data-stop-model')).toBe(THEME_SLOT_DEFAULTS['stop.model']);

    // Guarded keeps pack metadata but pins every non-guarded slot to built-in defaults.
    const guarded = screen.getByTestId('guarded');
    expect(guarded.getAttribute('data-nav')).toBe(
      slotFollowsTheme('guarded', 'nav.model') ? 'rail' : THEME_SLOT_DEFAULTS['nav.model'],
    );
    expect(guarded.getAttribute('data-dialog-placement')).toBe(
      slotFollowsTheme('guarded', 'dialog.placement')
        ? 'top'
        : THEME_SLOT_DEFAULTS['dialog.placement'],
    );
    expect(guarded.getAttribute('data-stop-model')).toBe(
      slotFollowsTheme('guarded', 'stop.model') ? 'round' : THEME_SLOT_DEFAULTS['stop.model'],
    );

    // ThemePreviewProvider scoped inside a locked surface receives the previewed pack's runtime.
    const previewProbe = screen.getByTestId('preview-inside-locked');
    expect(previewProbe.getAttribute('data-pack')).toBe('preview-slot-pack');
    expect(previewProbe.getAttribute('data-nav')).toBe('topbar');

    // Exhaustive contract invariant across all slot names and annotation anchors.
    for (const slot of THEME_SLOT_NAMES) {
      expect(slotFollowsTheme(null, slot)).toBe(true);
      expect(slotFollowsTheme('locked', slot)).toBe(false);
      expect(slotFollowsTheme('guarded', slot)).toBe(THEME_GUARDED_SLOTS.includes(slot));
    }
    for (const anchor of THEME_ANNOTATION_ANCHORS) {
      expect(anchorFollowsTheme(null, anchor)).toBe(true);
      expect(anchorFollowsTheme('locked', anchor)).toBe(false);
      expect(anchorFollowsTheme('guarded', anchor)).toBe(THEME_GUARDED_ANCHORS.includes(anchor));
    }
  });

  it('useArmedConfirm blocks activation for ARMED_CONFIRM_DELAY_MS and resets whenever subject changes', () => {
    vi.useFakeTimers();
    const onConfirm = vi.fn<() => void>();
    const keysPassed: string[] = [];

    function ArmedProbe(props: { readonly subject: string | null }): ReactElement {
      const { armed, guard } = useArmedConfirm(props.subject);
      return (
        <button
          type="button"
          data-testid="armed-btn"
          data-armed={String(armed)}
          onClick={guard(onConfirm)}
          onKeyDown={guard((event: KeyboardEvent<HTMLButtonElement>): void => {
            keysPassed.push(event.key);
          })}
        >
          Confirm
        </button>
      );
    }

    const { rerender } = render(<ArmedProbe subject="rev-1" />);
    const btn = screen.getByTestId('armed-btn');
    expect(btn.getAttribute('data-armed')).toBe('false');

    // Click, Enter, and Space are blocked and default-prevented while unarmed; Tab passes through.
    expect(fireEvent.click(btn)).toBe(false);
    expect(fireEvent.keyDown(btn, { key: 'Enter' })).toBe(false);
    expect(fireEvent.keyDown(btn, { key: ' ' })).toBe(false);
    expect(fireEvent.keyDown(btn, { key: 'Tab' })).toBe(true);
    expect(onConfirm).not.toHaveBeenCalled();
    expect(keysPassed).toEqual(['Tab']);

    act(() => {
      vi.advanceTimersByTime(ARMED_CONFIRM_DELAY_MS - 1);
    });
    expect(btn.getAttribute('data-armed')).toBe('false');
    expect(fireEvent.click(btn)).toBe(false);

    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(btn.getAttribute('data-armed')).toBe('true');
    expect(fireEvent.click(btn)).toBe(true);
    expect(onConfirm).toHaveBeenCalledTimes(1);

    // Changing subject disarms immediately and requires a fresh delay.
    rerender(<ArmedProbe subject="rev-2" />);
    expect(btn.getAttribute('data-armed')).toBe('false');
    expect(fireEvent.click(btn)).toBe(false);
    expect(onConfirm).toHaveBeenCalledTimes(1);

    act(() => {
      vi.advanceTimersByTime(ARMED_CONFIRM_DELAY_MS);
    });
    expect(btn.getAttribute('data-armed')).toBe('true');
    expect(fireEvent.click(btn)).toBe(true);
    expect(onConfirm).toHaveBeenCalledTimes(2);
  });
});
