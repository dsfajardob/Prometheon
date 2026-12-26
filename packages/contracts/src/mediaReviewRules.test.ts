import { describe, expect, it } from 'vitest';
import type { AssetMeasures, MediaCommentAnchor } from './bindings';
import {
  formatMediaAnchor, formatTimestampMs, isPassiveAudioMime, isPassiveMediaMime,
  isPassiveRasterImageMime, isPassiveVideoMime, mediaAnchorChip, normToPx, validateMediaAnchor,
} from './mediaReviewRules';

describe('mediaReviewRules', () => {
  const pt = (x_norm: number, y_norm: number): MediaCommentAnchor => ({ kind: 'image_point', x_norm, y_norm });
  const bx = (x_norm: number, y_norm: number, width_norm: number, height_norm: number): MediaCommentAnchor => ({ kind: 'image_box', x_norm, y_norm, width_norm, height_norm });
  const ts = (start_ms: number, end_ms?: number | null): MediaCommentAnchor =>
    end_ms === undefined ? { kind: 'media_timestamp', start_ms } : { kind: 'media_timestamp', start_ms, end_ms };
  const cand = (try_id: string, candidate_index: number): MediaCommentAnchor => ({ kind: 'candidate_choice', try_id, candidate_index });

  it.each<[string, MediaCommentAnchor, readonly [string, string] | null]>([
    ['point_edges', pt(0, 1), null],
    ['point_x_neg', pt(-0.01, 0.5), ['media_anchor.x_norm', 'out_of_range']],
    ['point_y_gt1', pt(0.5, 1.01), ['media_anchor.y_norm', 'out_of_range']],
    ['point_nan', pt(Number.NaN, 0.5), ['media_anchor.x_norm', 'out_of_range']],
    ['point_inf', pt(0.5, Number.POSITIVE_INFINITY), ['media_anchor.y_norm', 'out_of_range']],
    ['box_valid', bx(0.25, 0.5, 0.75, 0.5), null],
    ['box_w_zero', bx(0.1, 0.1, 0, 0.2), ['media_anchor.width_norm', 'out_of_range']],
    ['box_h_zero', bx(0.1, 0.1, 0.2, 0), ['media_anchor.height_norm', 'out_of_range']],
    ['box_xw_over', bx(0.6, 0.1, 0.5, 0.2), ['media_anchor.width_norm', 'out_of_bounds']],
    ['box_yh_over', bx(0.1, 0.8, 0.2, 0.3), ['media_anchor.height_norm', 'out_of_bounds']],
    ['ts_point', ts(1500), null],
    ['ts_equal', ts(1500, 1500), null],
    ['ts_range', ts(1500, 2750), null],
    ['ts_inverted', ts(2750, 1500), ['media_anchor.end_ms', 'inverted_range']],
    ['ts_neg_start', ts(-1), ['media_anchor.start_ms', 'out_of_range']],
    ['cand_0', cand('ast_1', 0), null],
    ['cand_3', cand('ast_1', 3), null],
    ['cand_max', cand('ast_1', 4), ['media_anchor.candidate_index', 'out_of_range']],
    ['cand_empty', cand('  ', 0), ['media_anchor.try_id', 'required']],
  ])('validateMediaAnchor mirrors Rust for %s', (_label, anchor, expected) => {
    const err = validateMediaAnchor(anchor);
    expect(err === null ? null : [err.field, err.code]).toEqual(expected);
  });

  it.each<[MediaCommentAnchor, AssetMeasures | null | undefined, string]>([
    [pt(0.25, 0.5), { width_px: 1024, height_px: 512 }, 'point (0.25, 0.5; 256, 256 px of 1024x512 px)'],
    [pt(0, 1), null, 'point (0.0, 1.0)'],
    [bx(0.1, 0.2, 0.3, 0.4), { width_px: 1000, height_px: 500 }, 'box (0.1, 0.2, 0.3x0.4; 100, 100, 300x200 px of 1000x500 px)'],
    [ts(1500, 2750), { duration_ms: 65_432 }, 'timestamp 00:01.500-00:02.750 of 01:05.432'],
    [ts(0), undefined, 'timestamp 00:00.000'],
    [cand('ast_1', 1), undefined, 'candidate #2 (index 1, try ast_1)'],
  ])('formatMediaAnchor formats %j', (anchor, measures, expected) => {
    expect(formatMediaAnchor(anchor, measures)).toBe(expected);
  });

  it('formats mm:ss.mmm timestamps and clamps normalized pixels', () => {
    expect([formatTimestampMs(65_432), formatTimestampMs(6_000_005)]).toEqual(['01:05.432', '100:00.005']);
    expect([normToPx(0.5, 3), normToPx(-0.2, 100), normToPx(1.2, 100)]).toEqual([2, 0, 100]);
  });

  it.each<[string, boolean, boolean, boolean, boolean]>([
    ['image/png', true, false, false, true],
    ['IMAGE/WEBP; charset=binary', true, false, false, true],
    ['image/jpeg', true, false, false, true],
    ['image/gif', true, false, false, true],
    ['AUDIO/OGG; codecs=opus', false, true, false, true],
    ['audio/wav', false, true, false, true],
    ['audio/mpeg', false, true, false, true],
    ['audio/flac', false, true, false, true],
    ['audio/mp4', false, true, false, true],
    ['video/mp4', false, false, true, true],
    ['video/quicktime', false, false, true, true],
    ['VIDEO/WEBM', false, false, true, true],
    ['image/svg+xml', false, false, false, false],
    ['text/html; charset=utf-8', false, false, false, false],
    ['application/xhtml+xml', false, false, false, false],
    ['application/javascript', false, false, false, false],
  ])('passive MIME predicates classify %s and reject SVG/HTML', (mime, raster, audio, video, anyMedia) => {
    expect([isPassiveRasterImageMime(mime), isPassiveAudioMime(mime), isPassiveVideoMime(mime), isPassiveMediaMime(mime)])
      .toEqual([raster, audio, video, anyMedia]);
  });

  it('names an anchor in a plain chip and keeps the details in its title', () => {
    const measures: AssetMeasures = { width_px: 640, height_px: 360 };
    expect(mediaAnchorChip(pt(0.62, 0.3), measures)).toEqual({ label: 'Point', title: formatMediaAnchor(pt(0.62, 0.3), measures) });
    expect(mediaAnchorChip(bx(0.1, 0.6, 0.5, 0.3), measures).label).toBe('Box');
    expect(mediaAnchorChip(ts(12_400)).label).toBe('0:12');
    expect(mediaAnchorChip(ts(65_000, 3_725_000)).label).toBe('1:05–1:02:05');
    const choice = mediaAnchorChip({ kind: 'candidate_choice', try_id: 'ast_try_1', candidate_index: 1 });
    expect(choice).toEqual({ label: 'Candidate 2', title: 'Candidate 2' });
  });
});
