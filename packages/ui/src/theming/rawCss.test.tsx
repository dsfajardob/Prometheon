import { StrictMode, useLayoutEffect, useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CompiledThemePack } from '@prometheon/contracts';
import { Button } from '../Button';
import { ErrorBanner } from '../ErrorBanner';
import { FieldErrorText } from '../FieldErrorText';
import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '../overlays/AlertDialog';
import {
  ACTIVE_THEME_RAW_STYLE_ID,
  ACTIVE_THEME_STYLE_ID,
  ARMED_CONFIRM_DELAY_MS,
  Icon,
  Protected,
  ThemePreviewProvider,
  acquireRawCssSuspension,
  clearActiveThemePack,
  isRawCssActive,
  isRawCssEnabled,
  isRawCssSuspended,
  setActiveThemePack,
  setThemeAssetResolver,
  useProtectedLevel,
  useRawCssActive,
  useRawCssSuspended,
  useThemeRuntime,
  useThemeSlot,
} from './index';
import type { ThemeAssetResolver } from './index';

const DAEMON_RESOLVER: ThemeAssetResolver = (path) =>
  path.startsWith('/api/themes/') ? `http://127.0.0.1:4199${path}` : null;

function makeRawPack(overrides?: Partial<CompiledThemePack>): CompiledThemePack {
  return {
    id: 'phosphor',
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'h_compiled_1',
    stylesheet: '@layer pm-pack { :root[data-theme-pack="phosphor"] { --primary: oklch(0.8 0.2 145); } }',
    raw_css_path: '/api/themes/phosphor/raw/r_hash_1.css',
    runtime: {
      slots: {
        'nav.model': 'topbar',
        'node.card': 'banner',
      },
      icons: {
        default: {
          grid: 16,
          style: 'stroke',
          stroke_width: 1.5,
          icons: {
            home: ['M2 8 L8 2 L14 8'],
          },
        },
      },
      graph: {
        ports: { shape: 'square' },
      },
    },
    ...overrides,
  };
}

/** True when any raw CSS `<style>` element in `<head>` is currently enabled. */
function hasEnabledRawStylesheet(): boolean {
  const el = document.getElementById(ACTIVE_THEME_RAW_STYLE_ID);
  if (!(el instanceof HTMLStyleElement)) return false;
  if (el.disabled) return false;
  if (el.sheet !== null && el.sheet.disabled) return false;
  if (el.media === 'not all') return false;
  return true;
}

function assertNoCoexistence(): void {
  const trustSurfaceInDom =
    document.querySelector('[data-protected="locked"], [role="alertdialog"]') !== null;
  if (trustSurfaceInDom) {
    expect(hasEnabledRawStylesheet()).toBe(false);
    expect(isRawCssEnabled()).toBe(false);
  }
}

function wait(ms: number): void {
  act(() => {
    vi.advanceTimersByTime(ms);
  });
}

beforeEach(() => {
  window.history.replaceState(null, '', '/');
  clearActiveThemePack();
  setThemeAssetResolver(null);
});

afterEach(() => {
  cleanup();
  clearActiveThemePack();
  setThemeAssetResolver(null);
  window.history.replaceState(null, '', '/');
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('raw CSS stylesheet loading and layer ordering (RAW-02, §4.6)', () => {
  it('loads raw CSS last as @import url("...") layer(pm-raw) only once resolved, updates on hash change, and removes on clear', () => {
    const bootPack = makeRawPack({ raw_css_path: null });
    act(() => {
      setActiveThemePack(bootPack, { resolveAsset: DAEMON_RESOLVER });
    });
    expect(document.getElementById(ACTIVE_THEME_STYLE_ID)).not.toBeNull();
    expect(document.getElementById(ACTIVE_THEME_RAW_STYLE_ID)).toBeNull();
    expect(isRawCssActive()).toBe(false);
    expect(isRawCssEnabled()).toBe(false);

    // Once settings and daemon return a compiled pack with raw_css_path, raw CSS loads last in layer(pm-raw).
    const withRaw = makeRawPack();
    act(() => {
      setActiveThemePack(withRaw, { resolveAsset: DAEMON_RESOLVER });
    });

    const compiled = document.getElementById(ACTIVE_THEME_STYLE_ID);
    const raw = document.getElementById(ACTIVE_THEME_RAW_STYLE_ID);
    expect(compiled).toBeInstanceOf(HTMLStyleElement);
    expect(raw).toBeInstanceOf(HTMLStyleElement);
    expect(raw?.getAttribute('data-theme-pack')).toBe('phosphor');
    expect(raw?.textContent).toBe('@import url("http://127.0.0.1:4199/api/themes/phosphor/raw/r_hash_1.css") layer(pm-raw);');
    // Raw stylesheet sits after the compiled pack stylesheet in <head>.
    if (compiled !== null && raw !== null) {
      expect((compiled.compareDocumentPosition(raw) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0).toBe(true);
    }
    expect(isRawCssActive()).toBe(true);
    expect(isRawCssSuspended()).toBe(false);
    expect(isRawCssEnabled()).toBe(true);
    expect(hasEnabledRawStylesheet()).toBe(true);

    // Reinstalled pack with a new raw CSS hash updates the @import in place.
    act(() => {
      setActiveThemePack(makeRawPack({ raw_css_path: '/api/themes/phosphor/raw/r_hash_2.css' }));
    });
    expect(document.querySelectorAll(`#${ACTIVE_THEME_RAW_STYLE_ID}`)).toHaveLength(1);
    expect(document.getElementById(ACTIVE_THEME_RAW_STYLE_ID)?.textContent).toBe(
      '@import url("http://127.0.0.1:4199/api/themes/phosphor/raw/r_hash_2.css") layer(pm-raw);',
    );

    // Turning raw CSS off (raw_css_path omitted) removes the raw style while keeping compiled styles.
    const { raw_css_path: _omittedRawCss, ...packWithoutRaw } = makeRawPack();
    act(() => {
      setActiveThemePack(packWithoutRaw);
    });
    expect(document.getElementById(ACTIVE_THEME_STYLE_ID)).not.toBeNull();
    expect(document.getElementById(ACTIVE_THEME_RAW_STYLE_ID)).toBeNull();
    expect(isRawCssActive()).toBe(false);

    // Clearing the active pack removes both stylesheets.
    act(() => {
      setActiveThemePack(withRaw);
      clearActiveThemePack();
    });
    expect(document.getElementById(ACTIVE_THEME_STYLE_ID)).toBeNull();
    expect(document.getElementById(ACTIVE_THEME_RAW_STYLE_ID)).toBeNull();
  });

  it('refuses to load raw CSS without a host resolver (HC6), from non-relative paths, data URLs, or unsafe characters', () => {
    act(() => {
      setActiveThemePack(makeRawPack());
    });
    expect(document.getElementById(ACTIVE_THEME_RAW_STYLE_ID)).toBeNull();
    expect(isRawCssActive()).toBe(false);

    // Installing the host resolver resolves the waiting active pack's raw CSS.
    act(() => {
      setThemeAssetResolver(DAEMON_RESOLVER);
    });
    expect(document.getElementById(ACTIVE_THEME_RAW_STYLE_ID)?.textContent).toBe(
      '@import url("http://127.0.0.1:4199/api/themes/phosphor/raw/r_hash_1.css") layer(pm-raw);',
    );

    // Non-relative raw_css_path is ignored even with a permissive resolver.
    act(() => {
      setActiveThemePack(makeRawPack({ raw_css_path: 'https://evil.example/raw.css' }), {
        resolveAsset: (path) => path,
      });
    });
    expect(document.getElementById(ACTIVE_THEME_RAW_STYLE_ID)).toBeNull();

    // data: URL returned by a resolver is refused for raw CSS.
    act(() => {
      setActiveThemePack(makeRawPack(), {
        resolveAsset: () => 'data:text/css;base64,Ym9keSB7fQ==',
      });
    });
    expect(document.getElementById(ACTIVE_THEME_RAW_STYLE_ID)).toBeNull();

    // Unsafe CSS URL characters are refused.
    act(() => {
      setActiveThemePack(makeRawPack(), {
        resolveAsset: () => 'http://127.0.0.1:4199/api/themes/phosphor/raw/a"); } body { display:none',
      });
    });
    expect(document.getElementById(ACTIVE_THEME_RAW_STYLE_ID)).toBeNull();

    // Same-origin relative path from host resolver is accepted.
    act(() => {
      setActiveThemePack(makeRawPack(), {
        resolveAsset: (path) => (path.startsWith('/api/themes/') ? path : null),
      });
    });
    expect(document.getElementById(ACTIVE_THEME_RAW_STYLE_ID)?.textContent).toBe(
      '@import url("/api/themes/phosphor/raw/r_hash_1.css") layer(pm-raw);',
    );
  });

  it('never loads raw CSS under ?theme=safe or inside ThemePreviewProvider', () => {
    window.history.replaceState(null, '', '/?theme=safe');
    act(() => {
      setActiveThemePack(makeRawPack(), { resolveAsset: DAEMON_RESOLVER });
    });
    expect(document.getElementById(ACTIVE_THEME_RAW_STYLE_ID)).toBeNull();
    expect(isRawCssActive()).toBe(false);
    expect(isRawCssEnabled()).toBe(false);

    window.history.replaceState(null, '', '/');
    clearActiveThemePack();

    // ThemePreviewProvider only renders data layers and never loads raw_css_path.
    render(
      <ThemePreviewProvider pack={makeRawPack()} resolveAsset={DAEMON_RESOLVER} testId="preview">
        <span>Specimen</span>
      </ThemePreviewProvider>,
    );
    expect(document.getElementById(ACTIVE_THEME_RAW_STYLE_ID)).toBeNull();
    expect(isRawCssActive()).toBe(false);
  });
});

describe('raw CSS suspension on locked surfaces and AlertDialog (§4.6)', () => {
  it('disables raw CSS before <Protected level="locked"> enters the DOM and re-enables only after unmount', () => {
    act(() => {
      setActiveThemePack(makeRawPack(), { resolveAsset: DAEMON_RESOLVER });
    });
    expect(hasEnabledRawStylesheet()).toBe(true);

    const observations: { readonly stage: string; readonly enabled: boolean; readonly inDom: boolean }[] = [];
    const observer = new MutationObserver(() => {
      assertNoCoexistence();
    });
    observer.observe(document.documentElement, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ['data-protected', 'media', 'disabled', 'role'],
    });

    function LockedChild(): ReactElement {
      const suspended = useRawCssSuspended();
      const active = useRawCssActive();
      useLayoutEffect(() => {
        observations.push({
          stage: 'child-layout',
          enabled: hasEnabledRawStylesheet(),
          inDom: document.querySelector('[data-protected="locked"]') !== null,
        });
        assertNoCoexistence();
      }, []);
      return (
        <div
          ref={(el): void => {
            if (el !== null) {
              observations.push({
                stage: 'child-ref',
                enabled: hasEnabledRawStylesheet(),
                inDom: document.contains(el),
              });
              assertNoCoexistence();
            }
          }}
          data-testid="locked-surface"
          data-raw-active={String(active)}
          data-raw-suspended={String(suspended)}
        >
          Locked notice
        </div>
      );
    }

    function Harness(): ReactElement {
      const [open, setOpen] = useState(false);
      return (
        <>
          <button type="button" onClick={(): void => setOpen((v) => !v)}>
            toggle
          </button>
          {open ? (
            <Protected level="locked">
              <div>
                <LockedChild />
              </div>
            </Protected>
          ) : null}
        </>
      );
    }

    try {
      render(<Harness />);
      expect(hasEnabledRawStylesheet()).toBe(true);

      fireEvent.click(screen.getByRole('button', { name: 'toggle' }));
      expect(screen.getByTestId('locked-surface').getAttribute('data-raw-active')).toBe('true');
      expect(screen.getByTestId('locked-surface').getAttribute('data-raw-suspended')).toBe('true');
      expect(hasEnabledRawStylesheet()).toBe(false);
      expect(isRawCssActive()).toBe(true);
      expect(isRawCssSuspended()).toBe(true);
      expect(isRawCssEnabled()).toBe(false);

      // Both ref attachment and child layout effect saw the raw stylesheet ALREADY disabled.
      const rawStyle = document.getElementById(ACTIVE_THEME_RAW_STYLE_ID);
      expect(rawStyle).toBeInstanceOf(HTMLStyleElement);
      if (rawStyle instanceof HTMLStyleElement) {
        expect(rawStyle.disabled).toBe(true);
        expect(rawStyle.media).toBe('not all');
        if (rawStyle.sheet !== null) expect(rawStyle.sheet.disabled).toBe(true);
      }
      expect(observations).toEqual([
        { stage: 'child-ref', enabled: false, inDom: true },
        { stage: 'child-layout', enabled: false, inDom: true },
      ]);

      // Closing removes the locked surface and re-enables the raw stylesheet.
      fireEvent.click(screen.getByRole('button', { name: 'toggle' }));
      expect(screen.queryByTestId('locked-surface')).toBeNull();
      expect(document.querySelector('[data-protected="locked"]')).toBeNull();
      expect(hasEnabledRawStylesheet()).toBe(true);
      if (rawStyle instanceof HTMLStyleElement) {
        expect(rawStyle.disabled).toBe(false);
        expect(rawStyle.hasAttribute('media')).toBe(false);
        if (rawStyle.sheet !== null) expect(rawStyle.sheet.disabled).toBe(false);
      }
      expect(isRawCssSuspended()).toBe(false);
      expect(isRawCssEnabled()).toBe(true);
    } finally {
      observer.disconnect();
    }
  });

  it('disables raw CSS before AlertDialogContent enters the DOM and re-enables on close, including nested and overlapping opens', () => {
    act(() => {
      setActiveThemePack(makeRawPack(), { resolveAsset: DAEMON_RESOLVER });
    });

    const childLayoutObserved: boolean[] = [];

    function DialogProbe(): ReactElement {
      useLayoutEffect(() => {
        childLayoutObserved.push(hasEnabledRawStylesheet());
        assertNoCoexistence();
      }, []);
      return <span>Confirm delete</span>;
    }

    function NestedHarness(): ReactElement {
      const [lockedOpen, setLockedOpen] = useState(false);
      const [alertAOpen, setAlertAOpen] = useState(false);
      const [alertBOpen, setAlertBOpen] = useState(false);
      return (
        <>
          <button type="button" onClick={(): void => setLockedOpen((v) => !v)}>
            locked
          </button>
          <button type="button" onClick={(): void => setAlertAOpen((v) => !v)}>
            alert-a
          </button>
          <button type="button" onClick={(): void => setAlertBOpen((v) => !v)}>
            alert-b
          </button>
          {lockedOpen ? (
            <Protected level="locked">
              <div data-testid="locked-outer">
                Locked outer
                <AlertDialog open={alertAOpen} onOpenChange={setAlertAOpen}>
                  <AlertDialogContent testId="alert-nested">
                    <AlertDialogHeader>
                      <AlertDialogTitle>Nested alert</AlertDialogTitle>
                    </AlertDialogHeader>
                    <DialogProbe />
                  </AlertDialogContent>
                </AlertDialog>
              </div>
            </Protected>
          ) : null}
          <AlertDialog open={alertBOpen} onOpenChange={setAlertBOpen}>
            <AlertDialogContent testId="alert-sibling">
              <AlertDialogHeader>
                <AlertDialogTitle>Sibling alert</AlertDialogTitle>
              </AlertDialogHeader>
              <DialogProbe />
            </AlertDialogContent>
          </AlertDialog>
        </>
      );
    }

    render(
      <StrictMode>
        <NestedHarness />
      </StrictMode>,
    );
    expect(hasEnabledRawStylesheet()).toBe(true);

    // 1. Open sibling AlertDialog alone -> disabled before mount.
    fireEvent.click(screen.getByRole('button', { name: 'alert-b' }));
    expect(screen.getByTestId('alert-sibling')).toBeDefined();
    expect(hasEnabledRawStylesheet()).toBe(false);
    assertNoCoexistence();

    // 2. Open locked surface while AlertDialog is open (overlapping) -> still disabled.
    fireEvent.click(screen.getByRole('button', { name: 'locked' }));
    expect(screen.getByTestId('locked-outer')).toBeDefined();
    expect(hasEnabledRawStylesheet()).toBe(false);

    // 3. Open AlertDialog nested inside the locked surface -> still disabled.
    fireEvent.click(screen.getByRole('button', { name: 'alert-a' }));
    expect(screen.getByTestId('alert-nested')).toBeDefined();
    expect(hasEnabledRawStylesheet()).toBe(false);

    // 4. Close sibling AlertDialog first -> locked + nested AlertDialog still open -> STILL disabled!
    fireEvent.click(screen.getByRole('button', { name: 'alert-b' }));
    expect(screen.queryByTestId('alert-sibling')).toBeNull();
    expect(hasEnabledRawStylesheet()).toBe(false);
    assertNoCoexistence();

    // 5. Close nested AlertDialog -> locked outer still open -> STILL disabled!
    fireEvent.click(screen.getByRole('button', { name: 'alert-a' }));
    expect(screen.queryByTestId('alert-nested')).toBeNull();
    expect(hasEnabledRawStylesheet()).toBe(false);
    assertNoCoexistence();

    // 6. Close locked outer -> last suspending surface gone -> raw CSS re-enabled!
    fireEvent.click(screen.getByRole('button', { name: 'locked' }));
    expect(screen.queryByTestId('locked-outer')).toBeNull();
    expect(hasEnabledRawStylesheet()).toBe(true);
    expect(isRawCssSuspended()).toBe(false);

    // Every child layout effect saw raw CSS disabled.
    expect(childLayoutObserved.length).toBeGreaterThanOrEqual(2);
    expect(childLayoutObserved.every((enabled) => !enabled)).toBe(true);
  });

  it('keeps raw CSS disabled if setActiveThemePack loads raw CSS while a locked surface is already open, and never suspends for guarded surfaces', () => {
    function Harness(): ReactElement {
      const [level, setLevel] = useState<'guarded' | 'locked'>('guarded');
      const [showLocked, setShowLocked] = useState(true);
      return (
        <>
          <button type="button" onClick={(): void => setLevel((l) => (l === 'guarded' ? 'locked' : 'guarded'))}>
            flip-level
          </button>
          <button type="button" onClick={(): void => setShowLocked(false)}>
            close-locked
          </button>
          <ErrorBanner messages={['Problem']} testId="guarded-banner" />
          <FieldErrorText message="Bad field" testId="guarded-field" />
          <Protected level={level}>
            <div data-testid="dynamic-protected">Dynamic</div>
          </Protected>
          {showLocked ? (
            <Protected level="locked">
              <div data-testid="early-locked">Already open</div>
            </Protected>
          ) : null}
        </>
      );
    }

    render(<Harness />);

    // Load raw CSS while `early-locked` is ALREADY mounted -> raw stylesheet enters disabled.
    act(() => {
      setActiveThemePack(makeRawPack(), { resolveAsset: DAEMON_RESOLVER });
    });
    expect(document.getElementById(ACTIVE_THEME_RAW_STYLE_ID)).not.toBeNull();
    expect(hasEnabledRawStylesheet()).toBe(false);
    assertNoCoexistence();

    // Close `early-locked` -> only guarded surfaces remain -> raw CSS enables!
    fireEvent.click(screen.getByRole('button', { name: 'close-locked' }));
    expect(screen.getByTestId('guarded-banner')).toBeDefined();
    expect(screen.getByTestId('guarded-field')).toBeDefined();
    expect(hasEnabledRawStylesheet()).toBe(true);

    // Flipping a mounted Protected surface from guarded -> locked suspends raw CSS, and back re-enables it.
    fireEvent.click(screen.getByRole('button', { name: 'flip-level' }));
    expect(screen.getByTestId('dynamic-protected').getAttribute('data-protected')).toBe('locked');
    expect(hasEnabledRawStylesheet()).toBe(false);

    fireEvent.click(screen.getByRole('button', { name: 'flip-level' }));
    expect(screen.getByTestId('dynamic-protected').getAttribute('data-protected')).toBe('guarded');
    expect(hasEnabledRawStylesheet()).toBe(true);
  });

  it('release functions are idempotent and clearing the pack while suspended does not recreate raw CSS on release', () => {
    act(() => {
      setActiveThemePack(makeRawPack(), { resolveAsset: DAEMON_RESOLVER });
    });
    const releaseA = acquireRawCssSuspension();
    const releaseB = acquireRawCssSuspension();
    expect(hasEnabledRawStylesheet()).toBe(false);

    // Double-releasing A must not release B's hold.
    releaseA();
    releaseA();
    expect(hasEnabledRawStylesheet()).toBe(false);
    expect(isRawCssSuspended()).toBe(true);

    // Clearing the pack (e.g. entering safe theme) while suspended removes raw CSS permanently.
    act(() => {
      clearActiveThemePack();
    });
    releaseB();
    expect(document.getElementById(ACTIVE_THEME_RAW_STYLE_ID)).toBeNull();
    expect(isRawCssSuspended()).toBe(false);
    expect(isRawCssActive()).toBe(false);
  });
});

describe('AlertDialog confirm button arms late while raw CSS is active (§4.6)', () => {
  it('ignores clicks and Enter/Space on danger and primary confirm buttons for 800 ms while letting Cancel work immediately', () => {
    vi.useFakeTimers();
    act(() => {
      setActiveThemePack(makeRawPack(), { resolveAsset: DAEMON_RESOLVER });
    });

    const onCancel = vi.fn();
    const onConfirm = vi.fn();
    const onPrimaryConfirm = vi.fn();
    const onKeyConfirm = vi.fn();
    const onSubmit = vi.fn((event: { preventDefault: () => void }) => {
      event.preventDefault();
    });

    function ConfirmHarness(props: { readonly open: boolean }): ReactElement {
      return (
        <AlertDialog open={props.open} onOpenChange={onCancel}>
          <AlertDialogContent testId="confirm-dialog">
            <AlertDialogHeader>
              <AlertDialogTitle>Delete flow?</AlertDialogTitle>
            </AlertDialogHeader>
            <form onSubmit={onSubmit}>
              <input aria-label="Reason" />
              <AlertDialogFooter>
                <Button variant="secondary" autoFocus testId="cancel-btn" onClick={onCancel}>
                  Cancel
                </Button>
                <Button variant="primary" testId="primary-btn" onClick={onPrimaryConfirm}>
                  Archive
                </Button>
                <Button
                  variant="danger"
                  testId="delete-btn"
                  onClick={onConfirm}
                  onKeyDown={onKeyConfirm}
                >
                  Delete
                </Button>
              </AlertDialogFooter>
            </form>
          </AlertDialogContent>
        </AlertDialog>
      );
    }

    const { rerender } = render(<ConfirmHarness open />);
    expect(hasEnabledRawStylesheet()).toBe(false);

    // Immediate clicks on confirming buttons are blocked and default-prevented.
    const deleteBtn = screen.getByTestId('delete-btn');
    const primaryBtn = screen.getByTestId('primary-btn');
    expect(fireEvent.click(deleteBtn)).toBe(false);
    expect(fireEvent.click(primaryBtn)).toBe(false);
    expect(onConfirm).not.toHaveBeenCalled();
    expect(onPrimaryConfirm).not.toHaveBeenCalled();

    // Enter and Space on confirming buttons are blocked while unarmed; Tab passes through.
    expect(fireEvent.keyDown(deleteBtn, { key: 'Enter' })).toBe(false);
    expect(fireEvent.keyDown(deleteBtn, { key: ' ' })).toBe(false);
    expect(onKeyConfirm).not.toHaveBeenCalled();
    expect(fireEvent.keyDown(deleteBtn, { key: 'Tab' })).toBe(true);
    expect(onKeyConfirm).toHaveBeenCalledTimes(1);

    // Form submission is blocked while unarmed.
    const form = screen.getByLabelText('Reason').closest('form');
    if (form === null) throw new Error('form expected');
    expect(fireEvent.submit(form)).toBe(false);
    expect(onSubmit).not.toHaveBeenCalled();

    // Cancel works immediately at 0 ms!
    expect(fireEvent.click(screen.getByTestId('cancel-btn'))).toBe(true);
    expect(onCancel).toHaveBeenCalledTimes(1);

    // Still unarmed at 799 ms.
    wait(ARMED_CONFIRM_DELAY_MS - 1);
    expect(fireEvent.click(deleteBtn)).toBe(false);
    expect(onConfirm).not.toHaveBeenCalled();

    // Armed at 800 ms: click, Enter, and submit succeed (onSubmit itself calls preventDefault).
    wait(1);
    expect(fireEvent.click(deleteBtn)).toBe(true);
    expect(onConfirm).toHaveBeenCalledTimes(1);
    expect(fireEvent.click(primaryBtn)).toBe(true);
    expect(onPrimaryConfirm).toHaveBeenCalledTimes(1);
    expect(fireEvent.keyDown(deleteBtn, { key: 'Enter' })).toBe(true);
    expect(onKeyConfirm).toHaveBeenCalledTimes(2);
    fireEvent.submit(form);
    expect(onSubmit).toHaveBeenCalledTimes(1);

    // Closing and reopening starts a fresh 800 ms countdown.
    rerender(<ConfirmHarness open={false} />);
    expect(hasEnabledRawStylesheet()).toBe(true);
    rerender(<ConfirmHarness open />);
    expect(hasEnabledRawStylesheet()).toBe(false);
    expect(fireEvent.click(screen.getByTestId('delete-btn'))).toBe(false);
    expect(onConfirm).toHaveBeenCalledTimes(1);
    wait(ARMED_CONFIRM_DELAY_MS);
    expect(fireEvent.click(screen.getByTestId('delete-btn'))).toBe(true);
    expect(onConfirm).toHaveBeenCalledTimes(2);
  });

  it('arms raw HTML confirm buttons in AlertDialogFooter late while raw CSS is active, and confirms immediately when raw CSS is off', () => {
    vi.useFakeTimers();
    const onCancel = vi.fn();
    const onConfirm = vi.fn();

    function RawButtonAlert(): ReactElement {
      return (
        <AlertDialog open onOpenChange={onCancel}>
          <AlertDialogContent testId="raw-btn-dialog">
            <AlertDialogTitle>Confirm</AlertDialogTitle>
            <AlertDialogFooter>
              <button type="button" data-testid="raw-cancel" onClick={onCancel}>
                Cancel
              </button>
              <button type="button" data-testid="raw-confirm" onClick={onConfirm}>
                Delete
              </button>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      );
    }

    // Without raw CSS: confirms immediately at 0 ms.
    const first = render(<RawButtonAlert />);
    expect(fireEvent.click(screen.getByTestId('raw-confirm'))).toBe(true);
    expect(onConfirm).toHaveBeenCalledTimes(1);
    first.unmount();

    // With raw CSS: Cancel works immediately; confirm waits 800 ms.
    act(() => {
      setActiveThemePack(makeRawPack(), { resolveAsset: DAEMON_RESOLVER });
    });
    render(<RawButtonAlert />);
    expect(fireEvent.click(screen.getByTestId('raw-cancel'))).toBe(true);
    expect(onCancel).toHaveBeenCalledTimes(1);
    expect(fireEvent.click(screen.getByTestId('raw-confirm'))).toBe(false);
    expect(onConfirm).toHaveBeenCalledTimes(1);
    wait(ARMED_CONFIRM_DELAY_MS);
    expect(fireEvent.click(screen.getByTestId('raw-confirm'))).toBe(true);
    expect(onConfirm).toHaveBeenCalledTimes(2);
  });
});

describe('ThemePreviewProvider inside <Protected level="locked"> (APPEARANCE-02 #287 follow-up)', () => {
  it('resets ProtectedLevelContext inside ThemePreviewProvider so the install specimen receives full preview slots, icons and graph while keeping the outer locked DOM attribute and raw CSS suspension', () => {
    const active = makeRawPack({
      id: 'active-pack',
      runtime: {
        slots: { 'nav.model': 'dock' },
      },
    });
    const preview = makeRawPack({
      id: 'preview-pack',
      raw_css_path: null,
      runtime: {
        slots: {
          'nav.model': 'topbar',
          'node.card': 'banner',
          'meter.quota': 'ring',
        },
        icons: {
          default: {
            grid: 16,
            style: 'stroke',
            stroke_width: 1.5,
            icons: {
              home: ['M1 8 L8 1 L15 8'],
            },
          },
        },
        graph: {
          ports: { shape: 'socket' },
        },
      },
    });

    act(() => {
      setActiveThemePack(active, { resolveAsset: DAEMON_RESOLVER });
    });

    function Probe(props: { readonly id: string }): ReactElement {
      const level = useProtectedLevel();
      const runtime = useThemeRuntime();
      const nav = useThemeSlot('nav.model');
      const card = useThemeSlot('node.card');
      const ports = runtime.graph['ports'];
      const portShape =
        typeof ports === 'object' && ports !== null && !Array.isArray(ports) && typeof ports['shape'] === 'string'
          ? ports['shape']
          : 'none';
      return (
        <div
          data-testid={props.id}
          data-level={level ?? 'none'}
          data-pack={runtime.packId ?? 'base'}
          data-nav={nav}
          data-card={card}
          data-port-shape={portShape}
        >
          <Icon name="home" data-testid={`${props.id}-icon`} />
        </div>
      );
    }

    render(
      <Protected level="locked" as="div">
        <div data-testid="install-dialog-chrome">
          <Probe id="dialog-chrome" />
          <ThemePreviewProvider pack={preview} mode="dark" testId="install-specimen">
            <Probe id="specimen" />
            <Protected level="guarded">
              <div>
                <Probe id="specimen-guarded" />
              </div>
            </Protected>
          </ThemePreviewProvider>
        </div>
      </Protected>,
    );

    // Active-pack raw CSS stays suspended by the outer locked surface.
    expect(hasEnabledRawStylesheet()).toBe(false);
    // The outer DOM still carries [data-protected="locked"], blocking active-pack Root CSS rules.
    expect(screen.getByTestId('install-specimen').closest('[data-protected="locked"]')).not.toBeNull();

    // Dialog chrome outside ThemePreviewProvider remains locked on `base` with built-in icons.
    const chrome = screen.getByTestId('dialog-chrome');
    expect(chrome.getAttribute('data-level')).toBe('locked');
    expect(chrome.getAttribute('data-pack')).toBe('base');
    expect(chrome.getAttribute('data-nav')).toBe('sidebar');
    expect(chrome.getAttribute('data-card')).toBe('standard');
    expect(screen.getByTestId('dialog-chrome-icon').classList.contains('lucide')).toBe(true);

    // Inside ThemePreviewProvider, the specimen receives the full previewed pack runtime, slots, icons and graph!
    const specimen = screen.getByTestId('specimen');
    expect(specimen.getAttribute('data-level')).toBe('none');
    expect(specimen.getAttribute('data-pack')).toBe('preview-pack');
    expect(specimen.getAttribute('data-nav')).toBe('topbar');
    expect(specimen.getAttribute('data-card')).toBe('banner');
    expect(specimen.getAttribute('data-port-shape')).toBe('socket');
    expect(screen.getByTestId('specimen-icon').getAttribute('data-icon')).toBe('home');

    // A <Protected level="guarded"> rendered inside the specimen keeps its own guarded level.
    const guarded = screen.getByTestId('specimen-guarded');
    expect(guarded.getAttribute('data-level')).toBe('guarded');
    expect(guarded.getAttribute('data-nav')).toBe('sidebar');
    expect(screen.getByTestId('specimen-guarded-icon').classList.contains('lucide')).toBe(true);
  });
});
