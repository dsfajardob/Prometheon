import { afterEach, describe, expect, it, vi } from 'vitest';
import type { InstalledLanguagePack, LanguagePackPreview, LanguagesListResponse } from '@prometheon/contracts';
import { LanguagesApiError, createLanguagesApiClient, isUsableLanguagePack, parseLanguagePackFile, useLanguagesStore } from './languagesApiClient';
import type { LanguagesApiClient } from './languagesApiClient';

const BASE = 'http://127.0.0.1:4310';

const MANIFEST = { schema_version: 1, language: 'qps', name: 'Pseudo', version: '1.0.0', author: 'Pat', core: { min: '0.1.0' }, catalog: 'qps.json' };
const REPORT = { english_keys: 10, translated: 8, missing: 2, missing_keys: ['a', 'b'], unknown: 0, unknown_keys: [], mismatched: 0, placeholder_mismatches: [] };
const INSTALLED = { manifest: MANIFEST, compatibility: { status: 'compatible' }, report: REPORT, record: { installed_at_utc_ms: 5, confirmed_notice_hash: 'n1', content_hash: 'c1' } };
const NOTICE = { language: 'qps', name: 'Pseudo', version: '1.0.0', author: 'Pat', reviewed_by_prometheon: false, notice_hash: 'n1' };

type Call = { readonly url: string; readonly method: string; readonly body: unknown };

/** Answers each request with the next reply and records what was sent. */
function serve(...replies: readonly (readonly [number, unknown])[]): Call[] {
  const calls: Call[] = [];
  let next = 0;
  vi.stubGlobal('fetch', vi.fn((url: string, init: RequestInit) => {
    const body: unknown = typeof init.body === 'string' ? JSON.parse(init.body) : undefined;
    calls.push({ url, method: init.method ?? 'GET', body });
    const [status, payload] = replies[next] ?? [500, null];
    next += 1;
    return Promise.resolve(new Response(payload === null ? null : JSON.stringify(payload), { status }));
  }));
  return calls;
}

afterEach(() => {
  vi.unstubAllGlobals();
  useLanguagesStore.setState({ list: null, error: null });
});

describe('the languages client (C2)', () => {
  it('calls the six language routes and reads their answers', async () => {
    const preview: LanguagePackPreview = { manifest: { ...MANIFEST, english_name: null, homepage: null, license: null, core: { min: '0.1.0', max: null } }, compatibility: { status: 'compatible' }, report: REPORT, notice: NOTICE, replaces_version: '0.9.0', unchanged: false };
    const calls = serve(
      [200, { core_version: '0.9.0', builtin: { language: 'en', name: 'English', keys: 10 }, installed: [INSTALLED] }],
      [200, { ...preview, unchanged: undefined }],
      [201, INSTALLED],
      [200, INSTALLED],
      [200, { language: 'qps', name: 'Pseudo', version: '1.0.0', messages_hash: 'h1', messages: { 'language.label': '[Language]' } }],
      [200, INSTALLED],
      [204, null],
    );
    const client = createLanguagesApiClient(`${BASE}/`);
    const list = await client.list();
    expect(list.installed.map((p) => [p.manifest.language, p.manifest.english_name, p.unusable_reason])).toEqual([['qps', null, null]]);
    expect(await client.preview({ kind: 'folder', path: '/packs/qps' })).toEqual(preview);
    const request = { source: { kind: 'folder', path: '/packs/qps' }, confirmed_notice_hash: 'n1', replace: true } as const;
    // 201 for a new install, 200 for the same content again: both are an install.
    expect((await client.install(request)).record.content_hash).toBe('c1');
    expect((await client.install(request)).manifest.language).toBe('qps');
    expect(await client.catalog('qps')).toEqual({ language: 'qps', name: 'Pseudo', version: '1.0.0', messages_hash: 'h1', messages: { 'language.label': '[Language]' } });
    expect((await client.get('pt-BR')).manifest.name).toBe('Pseudo');
    await client.remove('qps');
    expect(calls.map((c) => [c.method, c.url])).toEqual([
      ['GET', `${BASE}/api/languages`],
      ['POST', `${BASE}/api/languages/preview`],
      ['POST', `${BASE}/api/languages`],
      ['POST', `${BASE}/api/languages`],
      ['GET', `${BASE}/api/languages/qps/catalog`],
      ['GET', `${BASE}/api/languages/pt-BR`],
      ['DELETE', `${BASE}/api/languages/qps`],
    ]);
    expect(calls[1]?.body).toEqual({ kind: 'folder', path: '/packs/qps' });
    expect(calls[2]?.body).toEqual(request);
  });

  it('turns a refusal into a LanguagesApiError with its structured reason', async () => {
    serve(
      [422, { detail: 'The pack needs a newer Prometheon.', language_refusal: { code: 'needs_newer_core', core: '0.9.0', min: '1.0.0' } }],
      [409, { detail: 'Confirm the notice.', language_refusal: { code: 'some_future_code' } }],
    );
    const client = createLanguagesApiClient(BASE);
    const refused = await client.install({ source: { kind: 'file', path: '/x.json' }, confirmed_notice_hash: 'n', replace: false }).catch((e: unknown) => e);
    expect(refused).toBeInstanceOf(LanguagesApiError);
    expect(refused instanceof LanguagesApiError ? [refused.status, refused.message, refused.refusal] : null)
      .toEqual([422, 'The pack needs a newer Prometheon.', { code: 'needs_newer_core', core: '0.9.0', min: '1.0.0' }]);
    const unknown = await client.list().catch((e: unknown) => e);
    expect(unknown instanceof LanguagesApiError ? [unknown.status, unknown.refusal] : null).toEqual([409, null]);
  });

  it('reads a picked single-file pack and refuses anything else', () => {
    expect(parseLanguagePackFile({ manifest: MANIFEST, catalog: { 'language.label': '[Language]' } }).catalog).toEqual({ 'language.label': '[Language]' });
    expect(() => parseLanguagePackFile({ manifest: MANIFEST, catalog: { 'language.label': 3 } })).toThrow();
    expect(() => parseLanguagePackFile([])).toThrow();
  });

  it('a pack is usable when it reads and this version can use it; an outdated one still can', () => {
    const pack = (over: Partial<InstalledLanguagePack>): InstalledLanguagePack => ({ ...INSTALLED, compatibility: { status: 'compatible' }, ...over });
    expect([
      pack({}),
      pack({ compatibility: { status: 'outdated', core: '2.0.0', max: '1.9.0' } }),
      pack({ compatibility: { status: 'needs_newer_core', core: '0.9.0', min: '1.0.0' } }),
      pack({ compatibility: { status: 'unsupported_schema_version', schema_version: 2 } }),
      pack({ unusable_reason: 'Its files were changed by hand.' }),
    ].map(isUsableLanguagePack)).toEqual([true, true, false, false, false]);
  });

  it('the store keeps only the latest answer, and a failed read keeps the last list', async () => {
    const answers: ((value: LanguagesListResponse) => void)[] = [];
    const list = { core_version: '0.9.0', builtin: { language: 'en', name: 'English', keys: 10 }, installed: [] };
    const client: LanguagesApiClient = {
      list: vi.fn(() => new Promise<LanguagesListResponse>((resolve) => { answers.push(resolve); })),
      preview: vi.fn(), install: vi.fn(), get: vi.fn(), catalog: vi.fn(), remove: vi.fn(),
    };
    const first = useLanguagesStore.getState().refresh(client);
    const second = useLanguagesStore.getState().refresh(client);
    answers[1]?.({ ...list, core_version: 'latest' });
    answers[0]?.({ ...list, core_version: 'stale' });
    await Promise.all([first, second]);
    expect(useLanguagesStore.getState().list?.core_version).toBe('latest');
    await useLanguagesStore.getState().refresh({ ...client, list: vi.fn(() => Promise.reject(new Error('offline'))) });
    expect(useLanguagesStore.getState()).toMatchObject({ list: { core_version: 'latest' }, error: 'offline' });
  });
});
