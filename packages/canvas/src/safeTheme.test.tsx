import { useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { BUILTIN_THEME_ID } from '@prometheon/contracts';
import type { AppSettings, CompiledThemePack, EffectivePreferences, InstalledThemePack, ThemesListResponse } from '@prometheon/contracts';
import {
  KEYBOARD_PREFS_STORAGE_KEY,
  ThemesApiError,
  resolveShortcut,
  useAppSettingsStore,
  useThemePackStore,
} from '@prometheon/domain';
import type { ShortcutKeyInput, ThemesApiClient } from '@prometheon/domain';
import {
  ACTIVE_THEME_STYLE_ID,
  Dialog,
  DialogContent,
  LiveAnnouncer,
  clearActiveThemePack,
  clearStoredEffectsProbe,
  getActiveThemePack,
  setActiveThemePack,
  setEffectsLevel,
  translate,
} from '@prometheon/ui';
import { GlobalCommandPalette } from './search/GlobalCommandPalette';
import { useAppShortcuts } from './search/KeyboardShortcutsModal';
import { SafeThemeBanner } from './settings/SafeThemeBanner';
import { ThemePackProvider } from './settings/ThemePackProvider';
import { THEME_PACK_STORAGE_KEY, startApplyingSettings } from './settings/applySettings';
import {
  enterSafeTheme,
  formatThemeActiveFailure,
  useSafeThemeStore,
  writeThemePackCopy,
} from './settings/themeRuntimeHost';

const PACK: CompiledThemePack = {
  id: 'kiln',
  version: '1.0.0',
  modes: ['light', 'dark'],
  compiled_hash: 'h_kiln',
  stylesheet: '@layer pm-pack { :root[data-theme-pack="kiln"] { --primary: oklch(0.6 0.2 30); } }',
  runtime: { slots: { 'nav.model': 'dock' } },
};

const INSTALLED: InstalledThemePack = {
  manifest: {
    schema_version: 1, id: 'kiln', name: 'Kiln', version: '1.0.0', author: 'Prometheon',
    core: { min: '0.1.0' }, contract: 1, modes: ['light', 'dark'], theme: 'theme.json', touches: ['tokens'],
  },
  compatibility: { status: 'compatible' },
  report: { applied: [{ layer: 'tokens', applied: 1 }], unknown: 0, unknown_names: [], aliased: 0, aliases: [], contrast: [], assets: [] },
  record: { installed_at_utc_ms: 1, confirmed_notice_hash: 'nh', content_hash: 'ch', origin: 'user' },
  compiled_hash: 'h_kiln',
};

function fakeSettingsClient(initial: AppSettings) {
  let saved = initial;
  return {
    getSettings: vi.fn(async () => saved),
    getEffectivePreferences: vi.fn(async (): Promise<EffectivePreferences> => ({
      settings: saved, sources: {}, default_cli: { status: 'not_set', source: 'app_default', can_run_builder: true },
    })),
    patchSettings: vi.fn(async (patch: AppSettings) => {
      saved = {
        ...saved,
        ...(patch.appearance !== undefined
          ? { appearance: { ...(saved.appearance ?? {}), ...(patch.appearance ?? {}) } }
          : {}),
      };
      return saved;
    }),
  };
}

function fakeThemesClient(overrides: Partial<ThemesApiClient> = {}): ThemesApiClient {
  return {
    list: vi.fn(async (): Promise<ThemesListResponse> => ({
      core_version: '0.1.0', contract_version: 1,
      builtin: { id: BUILTIN_THEME_ID, name: 'Base', modes: ['light', 'dark'] },
      installed: [INSTALLED],
    })),
    preview: vi.fn(),
    install: vi.fn(),
    get: vi.fn(async () => INSTALLED),
    compiled: vi.fn(async () => PACK),
    setRawCss: vi.fn(async () => INSTALLED),
    remove: vi.fn(async () => undefined),
    address: (p: string) => p,
    ...overrides,
  };
}

let stopApplying: (() => void) | null = null;

beforeEach(() => {
  localStorage.clear();
  clearStoredEffectsProbe();
  clearActiveThemePack();
  setEffectsLevel('full');
  useSafeThemeStore.setState({ active: false });
  useAppSettingsStore.setState({ settings: {}, effective: null, projectEffective: {} });
  useThemePackStore.setState({ list: null, listError: null, preview: null, previewing: false, failure: null, active: null, activeFailure: null });
  window.history.replaceState(null, '', '/');
});

afterEach(() => {
  stopApplying?.();
  stopApplying = null;
  cleanup();
  clearActiveThemePack();
  window.history.replaceState(null, '', '/');
});

const press = (extra: Partial<ShortcutKeyInput>): ShortcutKeyInput => ({
  key: '0', code: 'Digit0', metaKey: false, ctrlKey: false, altKey: true, shiftKey: true, editable: false, dialogOpen: false, ...extra,
});

describe('safe theme shortcut, banner and ThemePackProvider (APPEARANCE-01, §4.5)', () => {
  it('resolves Mod+Alt+Shift+0 even while typing, over a dialog, with single keys off, and across macOS Option+Shift key glyphs', () => {
    const cases: readonly ShortcutKeyInput[] = [
      press({ metaKey: true, editable: true }),
      press({ ctrlKey: true, dialogOpen: true }),
      press({ metaKey: true, key: '‚', code: 'Digit0', editable: true, dialogOpen: true }),
      press({ ctrlKey: true, key: ')', code: undefined, editable: true }),
    ];
    for (const input of cases) {
      expect(resolveShortcut(input, false, false).action).toEqual({ kind: 'safe-theme' });
    }
    // Without Alt or Shift it must not trigger safe-theme.
    expect(resolveShortcut(press({ metaKey: true, altKey: false }), false, true).action).toBeNull();
    expect(resolveShortcut(press({ metaKey: true, shiftKey: false }), false, true).action).toBeNull();
  });

  it('triggers safe theme via Mod+Alt+Shift+0 while typing inside an open dialog without changing settings', () => {
    setActiveThemePack(PACK);
    writeThemePackCopy(PACK);
    const settingsClient = fakeSettingsClient({ appearance: { theme_pack: 'kiln', effects: 'full' } });
    const themesClient = fakeThemesClient();
    stopApplying = startApplyingSettings(settingsClient, themesClient);

    function Harness(): ReactElement {
      const [dialogOpen] = useState(true);
      useAppShortcuts({
        onPalette: vi.fn(),
        onShortcuts: vi.fn(),
        onSidebar: vi.fn(),
        onSafeTheme: enterSafeTheme,
        onGo: vi.fn(),
      });
      return (
        <>
          <LiveAnnouncer />
          <SafeThemeBanner themesClient={themesClient} workerClient={settingsClient} />
          <Dialog open={dialogOpen} onOpenChange={vi.fn()}>
            <DialogContent ariaLabel="Test dialog" testId="open-dialog">
              <input aria-label="Editor field" />
            </DialogContent>
          </Dialog>
        </>
      );
    }

    localStorage.setItem(KEYBOARD_PREFS_STORAGE_KEY, JSON.stringify({ singleKeys: false }));
    render(<Harness />);
    expect(screen.queryByTestId('safe-theme-banner')).toBeNull();

    const input = screen.getByLabelText('Editor field');
    input.focus();
    fireEvent.keyDown(input, { key: '‚', code: 'Digit0', metaKey: true, altKey: true, shiftKey: true });

    expect(useSafeThemeStore.getState().active).toBe(true);
    expect(getActiveThemePack()).toBeNull();
    expect(document.documentElement.dataset['themePack']).toBeUndefined();
    expect(document.getElementById(ACTIVE_THEME_STYLE_ID)).toBeNull();
    expect(document.documentElement.dataset['effects']).toBe('reduced');
    expect(screen.getByTestId('safe-theme-banner').getAttribute('data-protected')).toBe('locked');
    expect(screen.getByTestId('live-announcer').textContent).toContain('The safe theme is on');
    // No setting was patched and the cached boot copy stays intact until the user chooses Remove.
    expect(settingsClient.patchSettings).not.toHaveBeenCalled();
    expect(localStorage.getItem(THEME_PACK_STORAGE_KEY)).not.toBeNull();
  });

  it('banner "Use my theme again" clears ?theme=safe and restores the user theme without modifying settings', async () => {
    window.history.replaceState(null, '', '/?theme=safe&keep=1');
    const settingsClient = fakeSettingsClient({ appearance: { theme_pack: 'kiln', effects: 'full' } });
    const themesClient = fakeThemesClient();
    stopApplying = startApplyingSettings(settingsClient, themesClient);
    await useAppSettingsStore.getState().load(settingsClient);

    expect(useSafeThemeStore.getState().active).toBe(true);
    expect(getActiveThemePack()).toBeNull();
    expect(document.documentElement.dataset['effects']).toBe('reduced');

    render(<SafeThemeBanner themesClient={themesClient} workerClient={settingsClient} />);
    fireEvent.click(screen.getByTestId('safe-theme-use-mine'));

    await waitFor(() => expect(getActiveThemePack()?.id).toBe('kiln'));
    expect(useSafeThemeStore.getState().active).toBe(false);
    expect(window.location.search).toBe('?keep=1');
    expect(document.documentElement.dataset['themePack']).toBe('kiln');
    expect(document.documentElement.dataset['effects']).toBe('full');
    expect(settingsClient.patchSettings).not.toHaveBeenCalled();
  });

  it('banner shows "Use my theme without its raw CSS" when raw CSS is active and withdraws consent', async () => {
    const rawPack: CompiledThemePack = { ...PACK, raw_css_path: '/api/themes/kiln/raw/r1.css' };
    useSafeThemeStore.setState({ active: true });
    useAppSettingsStore.setState({ settings: { appearance: { theme_pack: 'kiln', raw_theme_css: true } } });
    useThemePackStore.setState({ active: rawPack });
    const themesClient = fakeThemesClient();
    render(<SafeThemeBanner themesClient={themesClient} />);

    fireEvent.click(screen.getByTestId('safe-theme-without-raw-css'));
    await waitFor(() => expect(themesClient.setRawCss).toHaveBeenCalledWith('kiln', { use: false }));
    expect(useSafeThemeStore.getState().active).toBe(false);
  });

  it('banner "Remove the theme" removes the pack, clears the setting and boot copy, and formats refusal errors without raw detail', async () => {
    writeThemePackCopy(PACK);
    useSafeThemeStore.setState({ active: true });
    const settingsClient = fakeSettingsClient({ appearance: { theme_pack: 'kiln' } });
    await useAppSettingsStore.getState().load(settingsClient);

    // First verify refusal formatting on failure (never leaks raw detail).
    const failingThemes = fakeThemesClient({
      remove: vi.fn(async () => {
        throw new ThemesApiError(404, 'SECRET_INTERNAL_DETAIL', [], { code: 'not_installed', id: 'kiln' });
      }),
    });
    const { rerender } = render(<SafeThemeBanner themesClient={failingThemes} workerClient={settingsClient} />);
    fireEvent.click(screen.getByTestId('safe-theme-remove'));
    const errEl = await screen.findByTestId('safe-theme-error');
    expect(errEl.textContent).toContain('No theme with the id "kiln" is installed.');
    expect(errEl.textContent).not.toContain('SECRET_INTERNAL_DETAIL');

    // Now succeed on removal.
    const okThemes = fakeThemesClient();
    rerender(<SafeThemeBanner themesClient={okThemes} workerClient={settingsClient} />);
    fireEvent.click(screen.getByTestId('safe-theme-remove'));
    await waitFor(() => expect(okThemes.remove).toHaveBeenCalledWith('kiln'));
    await waitFor(() => expect(useSafeThemeStore.getState().active).toBe(false));
    expect(settingsClient.patchSettings).toHaveBeenCalledWith({ appearance: { theme_pack: null } });
    expect(localStorage.getItem(THEME_PACK_STORAGE_KEY)).toBeNull();
  });

  it('never exposes raw English activeFailure.detail (PACK-04 #10)', () => {
    const t = (key: Parameters<typeof translate>[1], params?: Parameters<typeof translate>[2]): string =>
      translate('en', key, params);
    const noRefusal = formatThemeActiveFailure('Kiln', { refusal: null, detail: 'This theme cannot be used.' }, t);
    expect(noRefusal).not.toContain('This theme cannot be used.');
    expect(noRefusal).toContain('"Kiln"');
    const missing = formatThemeActiveFailure('Kiln', { refusal: { code: 'not_installed', id: 'kiln' }, detail: 'raw' }, t);
    expect(missing).toContain('"kiln"');
    expect(missing).not.toContain('raw');
  });

  it('command palette offers "Use the built-in theme" to enter safe theme', () => {
    const onEnterSafeTheme = vi.fn();
    render(
      <GlobalCommandPalette
        open
        onOpenChange={vi.fn()}
        settingsSections={[]}
        needsYou={[]}
        onGoTo={vi.fn()}
        onStartSession={vi.fn()}
        onOpenSettings={vi.fn()}
        onOpenNeedsYou={vi.fn()}
        onOpenHit={vi.fn()}
        onEnterSafeTheme={onEnterSafeTheme}
      />,
    );
    fireEvent.click(screen.getByTestId('palette-safe-theme'));
    expect(onEnterSafeTheme).toHaveBeenCalledTimes(1);
  });

  it('ThemePackProvider mounts GlassBudget and keeps data-effects synced with settings and safe theme', async () => {
    useAppSettingsStore.setState({ settings: { appearance: { effects: 'reduced' } } });
    render(
      <ThemePackProvider>
        <div data-testid="app-child">hello</div>
      </ThemePackProvider>,
    );
    expect(document.querySelector('[data-fx-glass-budget]')).not.toBeNull();
    await waitFor(() => expect(document.documentElement.dataset['effects']).toBe('reduced'));

    act(() => { useAppSettingsStore.setState({ settings: { appearance: { effects: 'full' } } }); });
    await waitFor(() => expect(document.documentElement.dataset['effects']).toBe('full'));

    act(() => { enterSafeTheme(); });
    await waitFor(() => expect(document.documentElement.dataset['effects']).toBe('reduced'));
  });
});
