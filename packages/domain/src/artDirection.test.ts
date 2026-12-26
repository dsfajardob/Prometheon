import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  ART_DIRECTION_CONFLICT_MESSAGE, ART_DIRECTION_INVALID_MESSAGE, ART_REFERENCE_NOT_SUPPORTED_MESSAGE,
  ART_REFERENCE_TOO_LARGE_MESSAGE, Spec002ApiError, createArtDirectionApiClient, parseArtDirectionResponse,
} from './index';

afterEach(() => { vi.unstubAllGlobals(); });

const HANDLE = { hash: 'h1', kind: 'Image', mime: 'image/png', size_bytes: 128, filename: 'hero.png', producer_node: 'art_direction' };
const WIRE = {
  art_direction: {
    style: 'Flat ink', palette: [{ hex: '#1a2b3c', name: 'Ink' }, { hex: '#fff' }], avoid: ['gradients'],
    sizes: [{ label: 'Icon', size: { width: 64, height: 64 } }],
    references: [{ id: 'arf_1', file: HANDLE, note: 'Thick lines', added_at_utc_ms: 9 }],
  },
  revision: 2, updated_at_utc_ms: 100, assets_made_before: 3,
};

function stubJson(body: unknown, status: number = 200): ReturnType<typeof vi.fn> {
  const fetchMock = vi.fn(async (): Promise<Response> =>
    new Response(typeof body === 'string' ? body : JSON.stringify(body), { status }),
  );
  vi.stubGlobal('fetch', fetchMock);
  return fetchMock;
}

describe('artDirectionApiClient', () => {
  it('parses full and minimal responses strictly and builds the reference content URL', async () => {
    const fetchMock = stubJson(WIRE);
    const client = createArtDirectionApiClient('http://127.0.0.1:9/');
    const got = await client.getArtDirection('prj 1');
    expect(fetchMock).toHaveBeenCalledWith('http://127.0.0.1:9/api/projects/prj%201/art-direction', { method: 'GET' });
    expect(got.art_direction.palette).toEqual([{ hex: '#1A2B3C', name: 'Ink' }, { hex: '#FFF' }]);
    expect(got.assets_made_before).toBe(3);

    const minimal = parseArtDirectionResponse({ art_direction: {}, revision: 0 });
    expect(minimal).toEqual({ art_direction: { style: '', palette: [], avoid: [], sizes: [], references: [] }, revision: 0 });
    expect(Object.keys(minimal)).toEqual(['art_direction', 'revision']);
    expect(client.referenceContentUrl('prj 1', 'arf 1')).toBe(
      'http://127.0.0.1:9/api/projects/prj%201/art-direction/references/arf%201/content',
    );
  });

  it.each<[string, unknown]>([
    ['invalid hex colour', { ...WIRE, art_direction: { palette: [{ hex: 'red' }] } }],
    ['negative revision', { art_direction: {}, revision: -1 }],
    ['bad size', { art_direction: { sizes: [{ label: 'Icon', size: { width: '64', height: 64 } }] }, revision: 1 }],
    ['missing reference file', { art_direction: { references: [{ id: 'arf_1', added_at_utc_ms: 1 }] }, revision: 1 }],
  ])('refuses %s', (_label, bad) => {
    expect(() => parseArtDirectionResponse(bad)).toThrow();
  });

  it('sends PUT save, raw upload with ?name=&note=, POST from-asset and DELETE reference', async () => {
    const client = createArtDirectionApiClient('http://127.0.0.1:9');
    const file = new Blob(['png'], { type: 'image/png' });

    const uploadMock = stubJson(WIRE);
    await client.uploadReference('prj_1', file, 'my hero.png', 'flat shading');
    expect(uploadMock).toHaveBeenCalledWith(
      'http://127.0.0.1:9/api/projects/prj_1/art-direction/references?name=my+hero.png&note=flat+shading',
      { method: 'POST', headers: { 'Content-Type': 'image/png' }, body: file },
    );

    const saveBody = { style: 'Flat', palette: [], avoid: [], sizes: [], references: [], base_revision: 2 };
    const saveMock = stubJson(WIRE);
    await client.saveArtDirection('prj_1', saveBody);
    expect(saveMock).toHaveBeenCalledWith('http://127.0.0.1:9/api/projects/prj_1/art-direction', {
      method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(saveBody),
    });

    const fromBody = { hash: 'h1', name: 'hero.png', note: 'Ink' };
    const fromMock = stubJson(WIRE);
    await client.useAssetAsReference('prj_1', fromBody);
    expect(fromMock).toHaveBeenCalledWith('http://127.0.0.1:9/api/projects/prj_1/art-direction/references/from-asset', {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(fromBody),
    });

    const delMock = stubJson(WIRE);
    await client.deleteReference('prj_1', 'arf_1');
    expect(delMock).toHaveBeenCalledWith('http://127.0.0.1:9/api/projects/prj_1/art-direction/references/arf_1', { method: 'DELETE' });
  });

  it.each<[string, 'save' | 'upload', number, unknown, string]>([
    ['409 stale revision', 'save', 409, { status: 409, detail: 'stale_revision', fields: [] }, ART_DIRECTION_CONFLICT_MESSAGE],
    ['413 raw body limit', 'upload', 413, 'length limit exceeded', ART_REFERENCE_TOO_LARGE_MESSAGE],
    ['422 unsupported picture', 'upload', 422, { status: 422, detail: 'unsupported', fields: [] }, ART_REFERENCE_NOT_SUPPORTED_MESSAGE],
    ['422 field error on save', 'save', 422, { status: 422, detail: 'invalid', fields: [{ field: 'style', code: 'secret_detected', message: 'Remove the secret.' }] }, 'Remove the secret.'],
    ['422 generic save error', 'save', 422, { status: 422, detail: 'unprocessable', fields: [] }, ART_DIRECTION_INVALID_MESSAGE],
  ])('turns %s into a plain sentence', async (_label, op, status, body, sentence) => {
    stubJson(body, status);
    const client = createArtDirectionApiClient('http://127.0.0.1:9');
    const call = op === 'save'
      ? client.saveArtDirection('prj_1', { style: '', palette: [], avoid: [], sizes: [], references: [] })
      : client.uploadReference('prj_1', new Blob(['x']), 'x.svg');
    await expect(call).rejects.toSatisfy(
      (err: unknown) => err instanceof Spec002ApiError && err.status === status && err.detail === sentence,
    );
  });
});
