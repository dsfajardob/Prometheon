import type { AssetMeasures, FieldValidationError, MediaCommentAnchor } from './bindings';
import { ASSET_CANDIDATES_MAX } from './assetWorkerRules';

/** Largest picture a shared report puts inline (`REPORT_INLINE_ASSET_MAX_BYTES`, 200 KiB). */
export const REPORT_INLINE_ASSET_MAX_BYTES: number = 200 * 1024;
/** All pictures one shared report puts inline, together (`REPORT_INLINE_TOTAL_MAX_BYTES`, 4 MiB). */
export const REPORT_INLINE_TOTAL_MAX_BYTES: number = 4 * 1024 * 1024;
/** Assets one report manifest lists (`REPORT_ASSETS_MAX`). */
export const REPORT_ASSETS_MAX: number = 500;
/** Text of one side of an SVG compare, shown as plain lines (`SVG_DIFF_TEXT_MAX_BYTES`, 64 KiB). */
export const SVG_DIFF_TEXT_MAX_BYTES: number = 64 * 1024;

export const PASSIVE_RASTER_IMAGE_MIMES: readonly string[] = ['image/png', 'image/jpeg', 'image/gif', 'image/webp'];
export const PASSIVE_AUDIO_MIMES: readonly string[] = ['audio/wav', 'audio/ogg', 'audio/mpeg', 'audio/flac', 'audio/mp4'];
export const PASSIVE_VIDEO_MIMES: readonly string[] = ['video/mp4', 'video/quicktime', 'video/webm'];

const mimeEssence = (mime: string): string => (mime.split(';')[0] ?? '').trim().toLowerCase();

/** True only for passive raster image MIMEs (`png`/`jpeg`/`gif`/`webp`); rejects SVG and HTML. */
export function isPassiveRasterImageMime(mime: string): boolean {
  return PASSIVE_RASTER_IMAGE_MIMES.includes(mimeEssence(mime));
}

/** True only for allow-listed passive audio MIMEs. */
export function isPassiveAudioMime(mime: string): boolean {
  return PASSIVE_AUDIO_MIMES.includes(mimeEssence(mime));
}

/** True only for allow-listed passive video MIMEs. */
export function isPassiveVideoMime(mime: string): boolean {
  return PASSIVE_VIDEO_MIMES.includes(mimeEssence(mime));
}

/** True only for passive raster image, audio, or video MIMEs (rejects SVG, HTML, and scripts). */
export function isPassiveMediaMime(mime: string): boolean {
  return isPassiveRasterImageMime(mime) || isPassiveAudioMime(mime) || isPassiveVideoMime(mime);
}

const anchorErr = (field: string, code: string, message: string): FieldValidationError => ({ field, code, message });

function checkUnit(field: string, value: number): FieldValidationError | null {
  return Number.isFinite(value) && value >= 0 && value <= 1
    ? null
    : anchorErr(field, 'out_of_range', `${field} must be finite and between 0.0 and 1.0.`);
}

function checkPositiveUnit(field: string, value: number): FieldValidationError | null {
  return Number.isFinite(value) && value > 0 && value <= 1
    ? null
    : anchorErr(field, 'out_of_range', `${field} must be finite, greater than 0.0, and at most 1.0.`);
}

/** Validates a `MediaCommentAnchor`, mirroring `flow_engine::media_review::validate_media_anchor`. */
export function validateMediaAnchor(anchor: MediaCommentAnchor): FieldValidationError | null {
  switch (anchor.kind) {
    case 'image_point':
      return checkUnit('media_anchor.x_norm', anchor.x_norm) ?? checkUnit('media_anchor.y_norm', anchor.y_norm);
    case 'image_box': {
      const base =
        checkUnit('media_anchor.x_norm', anchor.x_norm) ??
        checkUnit('media_anchor.y_norm', anchor.y_norm) ??
        checkPositiveUnit('media_anchor.width_norm', anchor.width_norm) ??
        checkPositiveUnit('media_anchor.height_norm', anchor.height_norm);
      if (base !== null) return base;
      if (anchor.x_norm + anchor.width_norm > 1) {
        return anchorErr('media_anchor.width_norm', 'out_of_bounds', 'Box x_norm + width_norm must be at most 1.0.');
      }
      if (anchor.y_norm + anchor.height_norm > 1) {
        return anchorErr('media_anchor.height_norm', 'out_of_bounds', 'Box y_norm + height_norm must be at most 1.0.');
      }
      return null;
    }
    case 'media_timestamp': {
      if (!Number.isInteger(anchor.start_ms) || anchor.start_ms < 0) {
        return anchorErr('media_anchor.start_ms', 'out_of_range', 'Timestamp start_ms must be a non-negative integer.');
      }
      if (anchor.end_ms !== undefined && anchor.end_ms !== null) {
        if (!Number.isInteger(anchor.end_ms) || anchor.end_ms < 0) {
          return anchorErr('media_anchor.end_ms', 'out_of_range', 'Timestamp end_ms must be a non-negative integer.');
        }
        if (anchor.end_ms < anchor.start_ms) {
          return anchorErr('media_anchor.end_ms', 'inverted_range', 'Timestamp end_ms must be greater than or equal to start_ms.');
        }
      }
      return null;
    }
    case 'candidate_choice': {
      if (anchor.try_id.trim().length === 0) {
        return anchorErr('media_anchor.try_id', 'required', 'Candidate choice requires a try_id.');
      }
      if (!Number.isInteger(anchor.candidate_index) || anchor.candidate_index < 0 || anchor.candidate_index >= ASSET_CANDIDATES_MAX) {
        return anchorErr('media_anchor.candidate_index', 'out_of_range', `Candidate index must be less than ${String(ASSET_CANDIDATES_MAX)}.`);
      }
      return null;
    }
    default:
      return anchor satisfies never;
  }
}

/** Formats milliseconds as `mm:ss.mmm`, matching `flow_engine::media_review::format_timestamp_ms`. */
export function formatTimestampMs(ms: number): string {
  const safe = Number.isFinite(ms) && ms > 0 ? Math.floor(ms) : 0;
  const totalSecs = Math.floor(safe / 1000);
  const mins = String(Math.floor(totalSecs / 60)).padStart(2, '0');
  const secs = String(totalSecs % 60).padStart(2, '0');
  return `${mins}:${secs}.${String(safe % 1000).padStart(3, '0')}`;
}

function formatNorm(value: number): string {
  const trimmed = (value === 0 ? 0 : value).toFixed(4).replace(/0+$/, '');
  return trimmed.endsWith('.') ? `${trimmed}0` : trimmed;
}

/** Converts a normalized coordinate `[0.0, 1.0]` to an integer pixel coordinate within `[0, extentPx]`. */
export function normToPx(norm: number, extentPx: number): number {
  if (!Number.isFinite(norm) || !Number.isFinite(extentPx) || extentPx <= 0) return 0;
  const scaled = Math.round(Math.min(1, Math.max(0, norm)) * extentPx);
  if (!Number.isFinite(scaled) || scaled <= 0) return 0;
  return scaled >= extentPx ? Math.floor(extentPx) : scaled;
}

/** A clock time as a person reads it: `0:12`, `12:05`, `1:02:03`. */
function clockTime(ms: number): string {
  const total = Math.floor((Number.isFinite(ms) && ms > 0 ? ms : 0) / 1000);
  const [h, m, sec] = [Math.floor(total / 3600), Math.floor((total % 3600) / 60), total % 60];
  const ss = String(sec).padStart(2, '0');
  return h > 0 ? `${String(h)}:${String(m).padStart(2, '0')}:${ss}` : `${String(m)}:${ss}`;
}

/**
 * The short chip a comment shows for where it points: `Point`, `Box`, `0:12` (or `0:12–0:15`) or
 * `Candidate 2`. The details (`formatMediaAnchor`) go in its title; a candidate's id never shows.
 */
export function mediaAnchorChip(anchor: MediaCommentAnchor, measures?: AssetMeasures | null): { readonly label: string; readonly title: string } {
  switch (anchor.kind) {
    case 'image_point':
      return { label: 'Point', title: formatMediaAnchor(anchor, measures) };
    case 'image_box':
      return { label: 'Box', title: formatMediaAnchor(anchor, measures) };
    case 'media_timestamp': {
      const end = anchor.end_ms !== undefined && anchor.end_ms !== null ? `–${clockTime(anchor.end_ms)}` : '';
      return { label: `${clockTime(anchor.start_ms)}${end}`, title: formatMediaAnchor(anchor, measures) };
    }
    case 'candidate_choice': {
      const label = `Candidate ${String(anchor.candidate_index + 1)}`;
      return { label, title: label };
    }
    default:
      return anchor satisfies never;
  }
}

/** Formats a `MediaCommentAnchor` with optional pixel or duration measures, mirroring Rust `format_media_anchor`. */
export function formatMediaAnchor(anchor: MediaCommentAnchor, measures?: AssetMeasures | null): string {
  const w = measures?.width_px;
  const h = measures?.height_px;
  const dims: readonly [number, number] | null = typeof w === 'number' && typeof h === 'number' && w > 0 && h > 0 ? [w, h] : null;
  switch (anchor.kind) {
    case 'image_point': {
      const xs = formatNorm(anchor.x_norm);
      const ys = formatNorm(anchor.y_norm);
      return dims !== null
        ? `point (${xs}, ${ys}; ${String(normToPx(anchor.x_norm, dims[0]))}, ${String(normToPx(anchor.y_norm, dims[1]))} px of ${String(dims[0])}x${String(dims[1])} px)`
        : `point (${xs}, ${ys})`;
    }
    case 'image_box': {
      const [xs, ys, ws, hs] = [formatNorm(anchor.x_norm), formatNorm(anchor.y_norm), formatNorm(anchor.width_norm), formatNorm(anchor.height_norm)];
      return dims !== null
        ? `box (${xs}, ${ys}, ${ws}x${hs}; ${String(normToPx(anchor.x_norm, dims[0]))}, ${String(normToPx(anchor.y_norm, dims[1]))}, ${String(normToPx(anchor.width_norm, dims[0]))}x${String(normToPx(anchor.height_norm, dims[1]))} px of ${String(dims[0])}x${String(dims[1])} px)`
        : `box (${xs}, ${ys}, ${ws}x${hs})`;
    }
    case 'media_timestamp': {
      const start = formatTimestampMs(anchor.start_ms);
      const range = anchor.end_ms !== undefined && anchor.end_ms !== null ? `${start}-${formatTimestampMs(anchor.end_ms)}` : start;
      const dur = measures?.duration_ms;
      return typeof dur === 'number' && dur > 0 ? `timestamp ${range} of ${formatTimestampMs(dur)}` : `timestamp ${range}`;
    }
    case 'candidate_choice':
      return `candidate #${String(anchor.candidate_index + 1)} (index ${String(anchor.candidate_index)}, try ${anchor.try_id})`;
    default:
      return anchor satisfies never;
  }
}
