import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  CompiledThemePack, InstalledThemePack, ThemePackManifest, ThemePackPreview, ThemePackRefusal, ThemePackReport, ThemesListResponse,
} from '@prometheon/contracts';
import { ThemesApiError, createThemesApiClient } from './themesApiClient';
import type { ThemesApiClient } from './themesApiClient';
import { useThemePackStore } from './themePackStore';

const MANIFEST: ThemePackManifest = {
  schema_version: 1, id: 'phosphor', name: 'Phosphor', description: 'A green terminal look.', version: '1.0.0', author: 'Ada',
  license: 'MIT', core: { min: '0.2.0', max: '0.2.0' }, contract: 1, modes: ['dark'], theme: 'theme.json', icons: 'icons.json',
  raw_css: 'raw.css', touches: ['tokens', 'fonts', 'layout', 'images', 'raw_css'],
  assets: [{ id: 'mono', kind: 'font', file: 'assets/fonts/Mono.woff2', axes: ['wght'] }, { id: 'grid', kind: 'image', file: 'assets/images/grid.webp' }],
  preview: 'grid',
  app_icon: 'grid',
};
const PAIR = { mode: 'dark', color: 'card-foreground', surface: 'card', part: 'stat-value', ratio: 12.4, floor: 3 } as const;
const REPORT: ThemePackReport = {
  applied: [{ layer: 'tokens', applied: 3 }], unknown: 1, unknown_names: ['theme.json#/slots/later.slot'],
  ignored: ['theme.json#/slots/question.layout'],
  aliased: 1, aliases: [{ path: 'icons.json#/sets/default/icons/house', name: 'home' }],
  contrast: [{ ...PAIR }], advisories: [{ mode: 'dark', color: 'term-ansi-4', surface: 'term-background', ratio: 2.1, floor: 3 }],
  assets: [{ id: 'grid', kind: 'image', bytes: 2048 }], raw_css: { bytes: 17, used: false },
};
const COMPILED: CompiledThemePack = {
  id: 'phosphor', version: '1.0.0', modes: ['dark'], compiled_hash: 'c1', stylesheet: '@layer pm-guard;',
  assets: [
    { id: 'mono', hash: 'a', media_type: 'font/woff2', path: '/api/themes/phosphor/assets/a.woff2' },
    { id: 'frame-card-dark', hash: 'b', media_type: 'image/svg+xml', path: '/api/themes/phosphor/assets/b.svg', generated: true },
  ],
  preload_fonts: ['mono'],
  runtime: { slots: { 'nav.model': 'dock', 'voice.hero': 'sentence' }, annotations: ['home.live'], terminal: { cursor: 'block' } },
  app_icon_path: '/api/themes/phosphor/assets/g.webp',
};
const INSTALLED: InstalledThemePack = {
  manifest: MANIFEST, compatibility: { status: 'outdated', core: '0.3.0', max: '0.2.0' }, report: REPORT,
  record: { installed_at_utc_ms: 1, confirmed_notice_hash: 'h', content_hash: 'c', origin: 'bundled', confirmed_raw_css_notice_hash: 'r' },
  compiled_hash: 'c1', preview_path: '/api/themes/phosphor/assets/g.webp', app_icon_path: '/api/themes/phosphor/assets/g.webp', raw_css: { bytes: 17, notice_hash: 'r' },
};
const PREVIEW: ThemePackPreview = {
  manifest: MANIFEST, compatibility: { status: 'compatible' }, report: REPORT,
  notice: {
    id: 'phosphor', name: 'Phosphor', version: '1.1.0', author: 'Ada', reviewed_by_prometheon: false, touches: MANIFEST.touches,
    modes: ['dark'], ignored: 1, raw_css: { bytes: 17, notice_hash: 'r2', css: '.x { color: red }' }, notice_hash: 'h2',
  },
  replaces_version: '1.0.0', replaces_author: 'Bea', new_touches: ['images'], unchanged: true,
  compiled: { ...COMPILED, assets: [{ id: 'grid', hash: 'g', media_type: 'image/webp', path: 'data:image/webp;base64,UklGRg==' }] },
};
const LIST: ThemesListResponse = {
  core_version: '0.3.0', contract_version: 1, builtin: { id: 'base', name: 'Base', modes: ['light', 'dark'] }, default_pack: 'kiln',
  installed: [INSTALLED, { ...INSTALLED, manifest: { ...MANIFEST, id: 'broken' }, unusable: { code: 'low_contrast', pair: { ...PAIR } } }],
};
const SOURCE = { kind: 'folder', path: '/packs/phosphor' } as const;

function reply(body: unknown, status = 200): Response {
  return new Response(body === undefined ? null : JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
}

/** A theme refusal as the daemon's one error envelope carries it. */
function refused(refusal: ThemePackRefusal, status = 422): Response {
  return reply({ status, detail: `refused: ${refusal.code}`, fields: [], theme_refusal: refusal }, status);
}

describe('themesApiClient', () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it('calls every route with its method and body, and reads each answer as the wire type', async () => {
    const answers: readonly Response[] = [
      reply(LIST), reply(PREVIEW), reply(INSTALLED, 201), reply(INSTALLED), reply(COMPILED), reply(INSTALLED), reply(undefined, 204),
    ];
    let call = 0;
    const fetchMock = vi.fn((_url: string, _init: RequestInit) => Promise.resolve(answers[call++] ?? reply({}, 500)));
    vi.stubGlobal('fetch', fetchMock);
    const client = createThemesApiClient('http://127.0.0.1:9/');
    const install = { source: SOURCE, confirmed_notice_hash: 'h2', replace: true, confirmed_raw_css_notice_hash: 'r2' };

    expect(await client.list()).toEqual(LIST);
    expect(await client.preview(SOURCE)).toEqual(PREVIEW);
    expect(await client.install(install)).toEqual(INSTALLED);
    expect(await client.get('phosphor')).toEqual(INSTALLED);
    expect(await client.compiled('phosphor')).toEqual(COMPILED);
    expect(await client.setRawCss('phosphor', { use: true, confirmed_notice_hash: 'r' })).toEqual(INSTALLED);
    await client.remove('phosphor');

    const json = { 'Content-Type': 'application/json' };
    expect(fetchMock.mock.calls.map(([url, init]) => [url, init])).toEqual([
      ['http://127.0.0.1:9/api/themes', { method: 'GET' }],
      ['http://127.0.0.1:9/api/themes/preview', { method: 'POST', headers: json, body: JSON.stringify(SOURCE) }],
      ['http://127.0.0.1:9/api/themes', { method: 'POST', headers: json, body: JSON.stringify(install) }],
      ['http://127.0.0.1:9/api/themes/phosphor', { method: 'GET' }],
      ['http://127.0.0.1:9/api/themes/phosphor/compiled', { method: 'GET' }],
      ['http://127.0.0.1:9/api/themes/phosphor/raw-css', { method: 'PUT', headers: json, body: JSON.stringify({ use: true, confirmed_notice_hash: 'r' }) }],
      ['http://127.0.0.1:9/api/themes/phosphor', { method: 'DELETE' }],
    ]);
  });

  it('leaves out what the wire leaves out, and reads null as missing', async () => {
    const bare = { schema_version: 1, id: 'plain', name: 'Plain', version: '0.1.0', author: 'Ada', core: { min: '0.1.0', max: null }, contract: 1, modes: ['light', 'dark'], theme: 'theme.json', touches: ['tokens'], description: null };
    const compiled = { id: 'plain', version: '0.1.0', modes: ['light'], compiled_hash: 'x', stylesheet: '', runtime: {}, raw_css_path: null };
    vi.stubGlobal('fetch', vi.fn((url: string) => Promise.resolve(url.endsWith('/compiled') ? reply(compiled) : reply({
      core_version: '0.3.0', contract_version: 1, builtin: LIST.builtin, installed: [{
        manifest: bare, compatibility: { status: 'compatible' }, record: { installed_at_utc_ms: 2, confirmed_notice_hash: 'h', content_hash: 'c', origin: 'user' },
        report: { applied: [], unknown: 0, unknown_names: [], aliased: 0, aliases: [], contrast: [], assets: [] },
      }],
    }))));
    const client = createThemesApiClient('');
    const list = await client.list();
    expect(list.default_pack).toBeUndefined();
    expect(list.installed[0]?.manifest).toEqual({
      schema_version: 1, id: 'plain', name: 'Plain', version: '0.1.0', author: 'Ada', core: { min: '0.1.0' }, contract: 1,
      modes: ['light', 'dark'], theme: 'theme.json', touches: ['tokens'],
    });
    expect(list.installed[0]?.compiled_hash).toBeUndefined();
    expect(await client.compiled('plain')).toEqual({ id: 'plain', version: '0.1.0', modes: ['light'], compiled_hash: 'x', stylesheet: '', runtime: {} });
  });

  it.each<[string, unknown]>([
    ['a touch this core does not name', { ...LIST, installed: [{ ...INSTALLED, manifest: { ...MANIFEST, touches: ['sparkles'] } }] }],
    ['an unknown refusal code as the reason a pack is unusable', { ...LIST, installed: [{ ...INSTALLED, unusable: { code: 'cursed' } }] }],
    ['an unknown origin', { ...LIST, installed: [{ ...INSTALLED, record: { ...INSTALLED.record, origin: 'store' } }] }],
    ['a contrast ratio that is not a number', { ...LIST, installed: [{ ...INSTALLED, report: { ...REPORT, contrast: [{ ...PAIR, ratio: '12' }] } }] }],
    ['no built-in theme', { ...LIST, builtin: undefined }],
  ])('refuses a list with %s instead of guessing', async (_name, body) => {
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(reply(body))));
    await expect(createThemesApiClient('http://x').list()).rejects.toThrow();
  });

  it('refuses a preview without the notice hash the install has to confirm', async () => {
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(reply({ ...PREVIEW, notice: { ...PREVIEW.notice, notice_hash: undefined } }))));
    await expect(createThemesApiClient('http://x').preview(SOURCE)).rejects.toThrow();
  });

  it.each<ThemePackRefusal>([
    { code: 'unreadable', detail: 'not JSON' },
    { code: 'unsafe_id', id: 'con' },
    { code: 'builtin_theme', id: 'base' },
    { code: 'unsupported_schema_version', schema_version: 2 },
    { code: 'invalid_manifest', field: 'version', reason: 'not MAJOR.MINOR.PATCH' },
    { code: 'needs_newer_core', core: '0.2.0', min: '0.4.0' },
    { code: 'too_large', path: 'grid', size: 5000, max: 4096, unit: 'pixels' },
    { code: 'invalid_value', path: 'theme.json#/tokens/dark/color/card', reason: 'not a color' },
    { code: 'out_of_bounds', path: 'theme.json#/graph/edges/talk/dash', min: 0, max: 4, items: true },
    { code: 'bad_asset', asset: 'assets/images/extra.png', cause: 'unlisted' },
    { code: 'low_contrast', pair: { ...PAIR } },
    { code: 'touches_mismatch', stated: ['tokens'], found: ['tokens', 'sounds'] },
    { code: 'secret_found', location: 'raw.css', pattern_id: 'aws-access-key' },
    { code: 'raw_css_invalid', line: 4, cause: 'takes_address' },
    { code: 'raw_css_off' },
    { code: 'nothing_to_use' },
    { code: 'notice_not_confirmed' },
    { code: 'already_installed', id: 'phosphor' },
    { code: 'not_installed', id: 'phosphor' },
    { code: 'too_many_packs', max: 64 },
  ])('throws the refusal $code with its fields, for the app to word', async (refusal) => {
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(refused(refusal))));
    const error: unknown = await createThemesApiClient('http://x').install({ source: SOURCE, confirmed_notice_hash: 'h' }).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(ThemesApiError);
    expect(error).toMatchObject({ status: 422, detail: `refused: ${refusal.code}`, refusal });
  });

  it('keeps the detail of an error whose refusal it cannot read, or that has none', async () => {
    vi.stubGlobal('fetch', vi.fn()
      .mockResolvedValueOnce(reply({ status: 422, detail: 'odd', fields: [], theme_refusal: { code: 'cursed' } }, 422))
      .mockResolvedValueOnce(new Response('gateway down', { status: 502, statusText: 'Bad Gateway' })));
    const client = createThemesApiClient('http://x');
    await expect(client.get('phosphor')).rejects.toMatchObject({ status: 422, detail: 'odd', refusal: null });
    await expect(client.get('phosphor')).rejects.toMatchObject({ status: 502, detail: 'Bad Gateway', refusal: null });
  });

  it('gives the address of a pack file only for the two forms an answer may name', () => {
    const client = createThemesApiClient('http://127.0.0.1:9/');
    expect(client.address('/api/themes/phosphor/assets/a1b2.woff2')).toBe('http://127.0.0.1:9/api/themes/phosphor/assets/a1b2.woff2');
    expect(client.address('/api/themes/ink_2/raw/r9.css')).toBe('http://127.0.0.1:9/api/themes/ink_2/raw/r9.css');
    expect(client.address('data:image/svg+xml;base64,PHN2Zz4=')).toBe('data:image/svg+xml;base64,PHN2Zz4=');
    expect(createThemesApiClient('').address('/api/themes/kiln/assets/x.webp')).toBe('/api/themes/kiln/assets/x.webp');
    for (const path of [
      '//elsewhere.example/api/themes/kiln/assets/x.webp', 'https://elsewhere.example/x.webp', '/api/themes/kiln/../../api/settings',
      '/api/themes/kiln/assets/x', '/api/plugins/x/assets/a.png', 'data:text/html,<p>', 'javascript:alert(1)', '',
    ]) expect(client.address(path)).toBeNull();
  });
});

describe('themePackStore', () => {
  const initial = useThemePackStore.getInitialState();
  beforeEach(() => { useThemePackStore.setState(initial, true); });

  function fakeClient(overrides: Partial<ThemesApiClient> = {}): ThemesApiClient {
    return {
      list: vi.fn(() => Promise.resolve(LIST)), preview: vi.fn(() => Promise.resolve(PREVIEW)), install: vi.fn(() => Promise.resolve(INSTALLED)),
      get: vi.fn(() => Promise.resolve(INSTALLED)), compiled: vi.fn(() => Promise.resolve(COMPILED)), setRawCss: vi.fn(() => Promise.resolve(INSTALLED)),
      remove: vi.fn(() => Promise.resolve()), address: () => null, ...overrides,
    };
  }

  it('installs exactly what the preview showed: its source, its notice hash, replace and the raw CSS consent', async () => {
    const client = fakeClient();
    await useThemePackStore.getState().startPreview(client, SOURCE);
    expect(useThemePackStore.getState().preview).toEqual({ source: SOURCE, preview: PREVIEW });
    const installed = await useThemePackStore.getState().installPreview(client, { rawCssConsent: true });
    expect(installed).toEqual(INSTALLED);
    expect(client.install).toHaveBeenCalledWith({ source: SOURCE, confirmed_notice_hash: 'h2', replace: true, confirmed_raw_css_notice_hash: 'r2' });
    expect(useThemePackStore.getState()).toMatchObject({ preview: null, list: LIST, failure: null });
  });

  it('sends no raw CSS consent and no replace that the user and the preview did not give', async () => {
    const { replaces_version: _gone, ...withoutReplace } = PREVIEW;
    const client = fakeClient({ preview: vi.fn(() => Promise.resolve(withoutReplace)) });
    await useThemePackStore.getState().startPreview(client, SOURCE);
    await useThemePackStore.getState().installPreview(client);
    expect(client.install).toHaveBeenCalledWith({ source: SOURCE, confirmed_notice_hash: 'h2' });
  });

  it('keeps the preview and the refusal when the install is refused', async () => {
    const refusal: ThemePackRefusal = { code: 'notice_not_confirmed' };
    const client = fakeClient({ install: vi.fn(() => Promise.reject(new ThemesApiError(422, 'changed', [], refusal))) });
    await useThemePackStore.getState().startPreview(client, SOURCE);
    await expect(useThemePackStore.getState().installPreview(client)).rejects.toBeInstanceOf(ThemesApiError);
    expect(useThemePackStore.getState()).toMatchObject({ preview: { source: SOURCE }, failure: { refusal, detail: 'changed' } });
    expect(client.list).not.toHaveBeenCalled();
  });

  it('drops a preview answer that a newer preview or a cancel overtook', async () => {
    let resolveFirst: (p: ThemePackPreview) => void = () => undefined;
    const first = new Promise<ThemePackPreview>((resolve) => { resolveFirst = resolve; });
    const client = fakeClient({ preview: vi.fn<ThemesApiClient['preview']>().mockReturnValueOnce(first).mockResolvedValueOnce(PREVIEW) });
    const slow = useThemePackStore.getState().startPreview(client, { kind: 'folder', path: '/packs/old' });
    await useThemePackStore.getState().startPreview(client, SOURCE);
    resolveFirst({ ...PREVIEW, manifest: { ...MANIFEST, id: 'old' } });
    await slow;
    expect(useThemePackStore.getState().preview?.source).toEqual(SOURCE);
    useThemePackStore.getState().cancelPreview();
    expect(useThemePackStore.getState()).toMatchObject({ preview: null, previewing: false });
  });

  it('fetches the compiled theme only when the hash or the raw CSS use changed', async () => {
    const client = fakeClient();
    await useThemePackStore.getState().syncActive(client, 'phosphor');
    await useThemePackStore.getState().syncActive(client, 'phosphor');
    expect(client.compiled).toHaveBeenCalledTimes(1);
    expect(useThemePackStore.getState().active).toEqual(COMPILED);
    // The consent turned the raw CSS on: same stylesheet hash, but the compiled answer now names the raw file.
    vi.mocked(client.get).mockResolvedValue({ ...INSTALLED, report: { ...REPORT, raw_css: { bytes: 17, used: true } } });
    await useThemePackStore.getState().syncActive(client, 'phosphor');
    expect(client.compiled).toHaveBeenCalledTimes(2);
  });

  it('wears the built-in look for null, the built-in id, a pack that is gone and a pack that is unusable', async () => {
    const client = fakeClient();
    await useThemePackStore.getState().refresh(client);
    await useThemePackStore.getState().syncActive(client, 'phosphor');
    await useThemePackStore.getState().syncActive(client, 'base');
    expect(useThemePackStore.getState()).toMatchObject({ active: null, activeFailure: null });

    const gone: ThemePackRefusal = { code: 'not_installed', id: 'phosphor' };
    vi.mocked(client.get).mockRejectedValueOnce(new ThemesApiError(404, 'gone', [], gone));
    await useThemePackStore.getState().syncActive(client, 'phosphor');
    expect(useThemePackStore.getState()).toMatchObject({ active: null, activeFailure: { refusal: gone } });

    const unusable: ThemePackRefusal = { code: 'nothing_to_use' };
    const { compiled_hash: _none, ...withoutHash } = INSTALLED;
    vi.mocked(client.get).mockResolvedValueOnce({ ...withoutHash, unusable });
    await useThemePackStore.getState().syncActive(client, 'phosphor');
    expect(useThemePackStore.getState()).toMatchObject({ active: null, activeFailure: { refusal: unusable } });
  });

  it('keeps the worn theme when the daemon is out of reach', async () => {
    const client = fakeClient();
    await useThemePackStore.getState().syncActive(client, 'phosphor');
    vi.mocked(client.get).mockRejectedValueOnce(new TypeError('Failed to fetch'));
    await useThemePackStore.getState().syncActive(client, 'phosphor');
    expect(useThemePackStore.getState()).toMatchObject({ active: COMPILED, activeFailure: { refusal: null, detail: 'Failed to fetch' } });
  });

  it('lets go of a removed pack that was worn, and reads the list again', async () => {
    const client = fakeClient();
    await useThemePackStore.getState().syncActive(client, 'phosphor');
    await useThemePackStore.getState().remove(client, 'phosphor');
    expect(client.remove).toHaveBeenCalledWith('phosphor');
    expect(useThemePackStore.getState()).toMatchObject({ active: null, list: LIST });
  });

  it('previews and installs a one-link GitHub theme source via ThemeInstallSource', async () => {
    const githubSource = { kind: 'github', url: 'https://github.com/prometheon-ai/theme-galley' } as const;
    const client = fakeClient();
    await useThemePackStore.getState().startPreview(client, githubSource);
    expect(client.preview).toHaveBeenCalledWith(githubSource);
    expect(useThemePackStore.getState().preview).toEqual({ source: githubSource, preview: PREVIEW });
    await useThemePackStore.getState().installPreview(client);
    expect(client.install).toHaveBeenCalledWith({
      source: githubSource,
      confirmed_notice_hash: 'h2',
      replace: true,
    });
  });
});
