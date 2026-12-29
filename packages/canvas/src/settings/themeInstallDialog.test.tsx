import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import type { CompiledThemePack, InstalledThemePack, ThemePackPreview } from '@prometheon/contracts';
import { useAppSettingsStore, useThemePackStore } from '@prometheon/domain';
import type { ThemesApiClient } from '@prometheon/domain';
import { ARMED_CONFIRM_DELAY_MS } from '@prometheon/ui';
import { ThemeInstallDialog, resolveThemeInstallSource } from './ThemeInstallDialog';

const COMPILED: CompiledThemePack = {
  id: 'galley',
  version: '1.0.0',
  modes: ['light', 'dark'],
  compiled_hash: 'hash-galley-1',
  stylesheet: '[data-theme-preview="galley"] { --card: var(--background); }',
  runtime: { slots: {} },
  assets: [],
};

const PREVIEW: ThemePackPreview = {
  manifest: {
    schema_version: 1,
    id: 'galley',
    name: 'Galley',
    description: 'Editorial print look.',
    version: '1.0.0',
    author: 'Prometheon',
    core: { min: '0.1.0' },
    contract: 1,
    modes: ['light', 'dark'],
    theme: 'theme.json',
    touches: ['tokens'],
  },
  compatibility: { status: 'compatible' },
  report: {
    applied: [{ layer: 'tokens', applied: 10 }],
    unknown: 0,
    unknown_names: [],
    aliased: 0,
    aliases: [],
    contrast: [],
    assets: [],
  },
  notice: {
    id: 'galley',
    name: 'Galley',
    version: '1.0.0',
    author: 'Prometheon',
    reviewed_by_prometheon: false,
    touches: ['tokens'],
    modes: ['light', 'dark'],
    ignored: 0,
    notice_hash: 'nh-galley-1',
  },
  compiled: COMPILED,
};

const INSTALLED: InstalledThemePack = {
  manifest: PREVIEW.manifest,
  compatibility: PREVIEW.compatibility,
  report: PREVIEW.report,
  record: {
    installed_at_utc_ms: 1700000000000,
    confirmed_notice_hash: 'nh-galley-1',
    content_hash: 'ch-galley-1',
    origin: 'user',
  },
  compiled_hash: 'hash-galley-1',
};

function fakeThemesClient() {
  const preview = vi.fn<ThemesApiClient['preview']>(() => Promise.resolve(PREVIEW));
  const install = vi.fn<ThemesApiClient['install']>(() => Promise.resolve(INSTALLED));
  const client: ThemesApiClient = {
    list: vi.fn<ThemesApiClient['list']>(() =>
      Promise.resolve({
        core_version: '0.2.0',
        contract_version: 1,
        builtin: { id: 'base', name: 'Base', modes: ['light', 'dark'] },
        installed: [INSTALLED],
      }),
    ),
    preview,
    install,
    get: vi.fn(() => Promise.resolve(INSTALLED)),
    compiled: vi.fn(() => Promise.resolve(COMPILED)),
    setRawCss: vi.fn(() => Promise.resolve(INSTALLED)),
    remove: vi.fn(() => Promise.resolve()),
    address: (path) => path,
  };
  return { client, preview, install };
}

const flush = (): Promise<void> =>
  act(async () => {
    for (let i = 0; i < 6; i += 1) await Promise.resolve();
  });

describe('ThemeInstallDialog one-link GitHub installer (1440x900)', () => {
  beforeEach(() => {
    useAppSettingsStore.setState({ settings: {}, effective: null, projectEffective: {}, loading: false, fieldErrors: {} });
    useThemePackStore.setState({
      list: null,
      listError: null,
      preview: null,
      previewing: false,
      failure: null,
      active: null,
      activeFailure: null,
    });
  });

  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it.each([
    ['https://github.com/prometheon-ai/theme-galley', { kind: 'github', url: 'https://github.com/prometheon-ai/theme-galley' }],
    ['https://www.github.com/prometheon-ai/theme-galley', { kind: 'github', url: 'https://github.com/prometheon-ai/theme-galley' }],
    ['www.github.com/prometheon-ai/theme-galley', { kind: 'github', url: 'https://github.com/prometheon-ai/theme-galley' }],
    ['github.com/prometheon-ai/theme-galley', { kind: 'github', url: 'https://github.com/prometheon-ai/theme-galley' }],
    ['prometheon-ai/theme-galley', { kind: 'github', url: 'https://github.com/prometheon-ai/theme-galley' }],
    [
      'https://raw.githubusercontent.com/prometheon-ai/theme-galley/main/galley.prometheon-theme-pack.json',
      { kind: 'github', url: 'https://raw.githubusercontent.com/prometheon-ai/theme-galley/main/galley.prometheon-theme-pack.json' },
    ],
    [
      'https://github.com/prometheon-ai/theme-galley/releases/download/v1.0.0/galley.prometheon-theme-pack.json',
      { kind: 'github', url: 'https://github.com/prometheon-ai/theme-galley/releases/download/v1.0.0/galley.prometheon-theme-pack.json' },
    ],
    ['/Users/dev/themes/galley', { kind: 'folder', path: '/Users/dev/themes/galley' }],
    ['/Users/dev/themes/galley.prometheon-theme-pack.json', { kind: 'file', path: '/Users/dev/themes/galley.prometheon-theme-pack.json' }],
    ['C:\\Users\\dev\\themes\\galley', { kind: 'folder', path: 'C:\\Users\\dev\\themes\\galley' }],
    ['C:\\Users\\dev\\galley.prometheon-theme-pack.json', { kind: 'file', path: 'C:\\Users\\dev\\galley.prometheon-theme-pack.json' }],
    ['./themes/galley', { kind: 'folder', path: './themes/galley' }],
    ['themes/galley.prometheon-theme-pack.json', { kind: 'file', path: 'themes/galley.prometheon-theme-pack.json' }],
  ] as const)('classifies "%s" accurately', (input, expected) => {
    expect(resolveThemeInstallSource(input)).toEqual(expected);
  });

  it('auto-detects a pasted GitHub URL and sends { kind: "github", url } to preview and install', async () => {
    vi.useFakeTimers();
    const { client, preview, install } = fakeThemesClient();
    const onInstalled = vi.fn();

    render(
      <ThemeInstallDialog
        open
        client={client}
        onOpenChange={vi.fn()}
        onInstalled={onInstalled}
      />,
    );

    const input = screen.getByTestId('theme-install-path');
    expect(input.getAttribute('placeholder')).toContain('github.com');

    fireEvent.change(input, { target: { value: 'https://github.com/prometheon-ai/theme-galley' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    await flush();

    expect(preview).toHaveBeenCalledWith({
      kind: 'github',
      url: 'https://github.com/prometheon-ai/theme-galley',
    });
    expect(screen.getByTestId('theme-install-notice')).toBeDefined();

    act(() => {
      vi.advanceTimersByTime(ARMED_CONFIRM_DELAY_MS);
    });
    fireEvent.click(screen.getByTestId('theme-install-confirm'));
    await flush();

    expect(install).toHaveBeenCalledWith({
      source: { kind: 'github', url: 'https://github.com/prometheon-ai/theme-galley' },
      confirmed_notice_hash: 'nh-galley-1',
    });
    expect(onInstalled).toHaveBeenCalledWith(INSTALLED);
  });

  it('normalizes owner/repo shorthand and raw GitHub JSON URLs as { kind: "github", url }', async () => {
    const { client, preview } = fakeThemesClient();
    render(
      <ThemeInstallDialog
        open
        client={client}
        onOpenChange={vi.fn()}
        onInstalled={vi.fn()}
      />,
    );

    const input = screen.getByTestId('theme-install-path');
    fireEvent.change(input, { target: { value: 'prometheon-ai/theme-galley' } });
    fireEvent.click(screen.getByTestId('theme-install-preview-button'));
    await flush();
    expect(preview).toHaveBeenLastCalledWith({
      kind: 'github',
      url: 'https://github.com/prometheon-ai/theme-galley',
    });

    const rawUrl = 'https://raw.githubusercontent.com/prometheon-ai/theme-galley/main/galley.prometheon-theme-pack.json';
    fireEvent.change(input, { target: { value: rawUrl } });
    fireEvent.click(screen.getByTestId('theme-install-preview-button'));
    await flush();
    expect(preview).toHaveBeenLastCalledWith({
      kind: 'github',
      url: rawUrl,
    });
  });
});
