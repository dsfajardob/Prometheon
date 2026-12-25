import { afterEach, describe, expect, it, vi } from 'vitest';
import type { NewReviewComment } from '@prometheon/contracts';
import {
  createMediaReviewApiClient, parseAssetDiffPair, parseAssetUsedBy, parseMediaCommentAnchor,
  parseSelectCandidateResponse, parseSessionReportAssetManifest,
} from './mediaReviewApiClient';
import { createSpec003ApiClient } from './spec003ApiClient';

afterEach(() => { vi.unstubAllGlobals(); });

const stubFetch = (body: unknown): ReturnType<typeof vi.fn> => {
  const fetchMock = vi.fn(async (): Promise<Response> =>
    new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } }));
  vi.stubGlobal('fetch', fetchMock);
  return fetchMock;
};

const baseComment = {
  id: 'cmt_1', session_id: 'ses_1', card_id: 'crd_1', folder_id: 'fld_1', commit_sha: 'abc1234',
  path: 'assets/hero.png', side: 'New', start_line: 0, end_line: 0, line_text: '', body: 'Swap to #2',
  state: 'Draft', anchor_status: 'Anchored', created_at_ms: 10, updated_at_ms: 10,
};

describe('createMediaReviewApiClient', () => {
  it('fetches and strictly parses AssetDiffPair, SelectCandidateResponse, and SessionReportAssetManifest', async () => {
    const client = createMediaReviewApiClient('http://127.0.0.1:1/');
    const before = { commit_sha: 'abc1234', relative_path: 'assets/icon.svg', kind: 'Image', mime: 'image/svg+xml', size_bytes: 6, svg_text: '<svg/>' };
    const after = { asset_id: 'asc_2', relative_path: 'assets/hero.png', kind: 'Image', mime: 'image/png', size_bytes: 8, version: 2, measures: { width_px: 64, height_px: 32 } };
    const diffMock = stubFetch({ change: 'modified', before, after });
    expect(await client.getAssetDiffPair('ses 1', 'asc 2')).toEqual({ change: 'modified', before, after });
    expect(diffMock).toHaveBeenCalledWith('http://127.0.0.1:1/api/sessions/ses%201/assets/asc%202/diff-pair', { method: 'GET' });
    expect(parseAssetDiffPair({ change: 'added', after })).toEqual({ change: 'added', after });
    expect(parseAssetDiffPair({ change: 'removed', before })).toEqual({ change: 'removed', before });

    const swapResp = {
      comment: { ...baseComment, asset_id: 'asc_2', media_anchor: { kind: 'candidate_choice', try_id: 'ast_1', candidate_index: 1 } },
      swap: { comment_id: 'cmt_1', session_id: 'ses_1', card_id: 'crd_1', asset_id: 'asc_2', try_id: 'ast_1', candidate_index: 1, created_at_ms: 10 },
    };
    const swapMock = stubFetch(swapResp);
    expect(await client.selectCandidate('ses_1', 'crd_1', { asset_id: 'asc_2', candidate_index: 1, note: 'Swap to #2' })).toEqual(swapResp);
    expect(swapMock).toHaveBeenCalledWith(
      'http://127.0.0.1:1/api/sessions/ses_1/cards/crd_1/select-candidate',
      { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ asset_id: 'asc_2', candidate_index: 1, note: 'Swap to #2' }) },
    );

    const manifest = {
      entries: [
        { asset_id: 'asc_1', relative_path: 'assets/hero.png', kind: 'Image', mime: 'image/png', size_bytes: 8, inline_base64: 'iVBO', omitted_large_binary: false },
        { asset_id: 'asc_2', relative_path: 'assets/theme.ogg', kind: 'Audio', mime: 'audio/ogg', size_bytes: 900000, omitted_large_binary: true },
      ],
      inlined_bytes: 8,
      truncated: false,
    };
    const manifestMock = stubFetch(manifest);
    expect(await client.getSessionReportAssetManifest('ses_1')).toEqual(manifest);
    expect(manifestMock).toHaveBeenCalledWith('http://127.0.0.1:1/api/sessions/ses_1/assets/report-manifest', { method: 'GET' });
    expect(parseAssetUsedBy({ by: 'art_direction_reference', project_id: 'prj_1' })).toEqual({ by: 'art_direction_reference', project_id: 'prj_1' });
  });

  it.each<[string, () => unknown]>([
    ['unknown AssetDiffPair change', () => parseAssetDiffPair({ change: 'renamed', before: {} })],
    ['unknown MediaCommentAnchor kind', () => parseMediaCommentAnchor({ kind: 'polygon' })],
    ['negative media_timestamp start_ms', () => parseMediaCommentAnchor({ kind: 'media_timestamp', start_ms: -5 })],
    ['missing SelectCandidateResponse swap', () => parseSelectCandidateResponse({ comment: baseComment })],
    ['non-boolean manifest truncated', () => parseSessionReportAssetManifest({ entries: [], inlined_bytes: 0, truncated: 'no' })],
    ['unknown AssetUsedBy tag', () => parseAssetUsedBy({ by: 'unknown' })],
  ])('rejects invalid payload: %s', (_label, run) => { expect(run).toThrow(); });

  it('carries optional asset_id and media_anchor through spec003ApiClient card comments', async () => {
    const pinned = { ...baseComment, asset_id: 'asc_1', media_anchor: { kind: 'image_box', x_norm: 0.1, y_norm: 0.2, width_norm: 0.3, height_norm: 0.4 } };
    const fetchMock = stubFetch(pinned);
    const req: NewReviewComment = {
      commit_sha: 'abc1234', path: 'assets/hero.png', side: 'New', start_line: 0, end_line: 0, line_text: '',
      body: 'Brighten top edge', asset_id: 'asc_1',
      media_anchor: { kind: 'image_box', x_norm: 0.1, y_norm: 0.2, width_norm: 0.3, height_norm: 0.4 },
    };
    const client = createSpec003ApiClient('http://127.0.0.1:1');
    expect(await client.createCardComment?.('ses_1', 'crd_1', req)).toEqual(pinned);
    expect(fetchMock).toHaveBeenCalledWith(
      'http://127.0.0.1:1/api/sessions/ses_1/cards/crd_1/comments',
      { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(req) },
    );
    stubFetch([baseComment]);
    const listed = await client.listCardComments?.('ses_1', 'crd_1');
    expect(listed?.[0]).toEqual(baseComment);
    expect('asset_id' in (listed?.[0] ?? {})).toBe(false);
    expect('media_anchor' in (listed?.[0] ?? {})).toBe(false);
  });
});
