import type { ArtReference, FieldValidationError, HexColor, PaletteColor, UsualSize } from './bindings';

/*
 * Pure rules of a project's art direction: the TypeScript twin of `crates/flow-contracts/src/art_direction.rs`
 * and `crates/flow-engine/src/art_direction.rs`, with the same limits, fields, codes and sentences.
 * The daemon decides; these let forms and clients check and clean values the same way first.
 */

export const ART_STYLE_MAX_CHARS: number = 2_000;
export const ART_PALETTE_MAX: number = 16;
export const ART_COLOR_NAME_MAX_CHARS: number = 40;
export const ART_AVOID_MAX: number = 12;
export const ART_AVOID_LINE_MAX_CHARS: number = 160;
export const ART_SIZES_MAX: number = 8;
export const ART_SIZE_LABEL_MAX_CHARS: number = 40;
export const ART_REFERENCES_MAX: number = 6;
export const ART_REFERENCE_MAX_BYTES: number = 10 * 1024 * 1024;
export const ART_REFERENCE_NAME_MAX_CHARS: number = 120;
export const ART_REFERENCE_NOTE_MAX_CHARS: number = 200;
export const ART_BRIEF_MAX_CHARS: number = 6_000;
export const PICTURE_SIDE_MIN_PX: number = 16;
export const PICTURE_SIDE_MAX_PX: number = 4_096;

/** Starting hex colour when adding a swatch; keeps literal hex values out of UI files. */
export const DEFAULT_PALETTE_HEX: HexColor = '#1A2B3C';
/** Example hex colour shown in inputs and colour errors. */
export const HEX_COLOR_PLACEHOLDER: HexColor = '#1A2B3C';

/** MIME types accepted for reference pictures (raster only; SVG is refused). */
export const ART_REFERENCE_MIMES: readonly string[] = [
  'image/png',
  'image/jpeg',
  'image/gif',
  'image/webp',
];

const HEX_COLOR_RE = /^#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/;
const ANY_CONTROL_RE = /\p{Cc}/u;
const MULTILINE_CONTROL_RE = /(?![\n\r\t])\p{Cc}/u;
const CONTROL_CHAR_MESSAGE = 'Remove the control character.';
const HEX_COLOR_REFUSAL = 'A colour looks like #1A2B3C.';

export interface ArtDirectionDraft {
  readonly style?: string | undefined;
  readonly palette?: readonly PaletteColor[] | undefined;
  readonly avoid?: readonly string[] | undefined;
  readonly sizes?: readonly UsualSize[] | undefined;
  readonly references?: readonly Pick<ArtReference, 'note'>[] | undefined;
}

function charCount(text: string): number {
  return Array.from(text).length;
}

function rustTrim(text: string): string {
  return text.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, '');
}

function rustTrimEnd(text: string): string {
  return text.replace(/\p{White_Space}+$/gu, '');
}

/** True when `raw` is `#` followed by 3, 6 or 8 ASCII hex digits (`HexColor::new`). */
export function isValidHexColor(raw: string): boolean {
  return HEX_COLOR_RE.test(raw);
}

/** Returns `#RGB`, `#RRGGBB` or `#RRGGBBAA` in ASCII upper case, or `null` when invalid. */
export function normalizeHexColor(raw: string): HexColor | null {
  return HEX_COLOR_RE.test(raw) ? raw.toUpperCase() : null;
}

/** Accepts PNG, JPEG, GIF and WebP; rejects `image/svg+xml` and all other MIME types. */
export function isArtReferenceMime(mime: string): boolean {
  const base = (mime.split(';')[0] ?? '').trim().toLowerCase();
  return ART_REFERENCE_MIMES.includes(base);
}

/**
 * Display label of an uploaded or promoted reference picture: strips folder parts (`/` and `\`)
 * and control characters, trims whitespace, drops dot-only names, and cuts to 120 characters.
 */
export function cleanReferenceLabel(raw: string): string {
  const parts = raw.split(/[/\\]/);
  const last = parts[parts.length - 1] ?? '';
  const cleaned = last.replace(/\p{Cc}/gu, '');
  const cut = Array.from(rustTrim(cleaned)).slice(0, ART_REFERENCE_NAME_MAX_CHARS).join('');
  const kept = rustTrimEnd(cut);
  return /^\.*$/.test(kept) ? '' : kept;
}

function checkSingleLine(
  errors: FieldValidationError[],
  field: string,
  text: string,
  max: number,
  tooLongMessage: string,
): void {
  if (charCount(text) > max) {
    errors.push({ field, code: 'too_long', message: tooLongMessage });
  }
  if (ANY_CONTROL_RE.test(text)) {
    errors.push({ field, code: 'control_character', message: CONTROL_CHAR_MESSAGE });
  }
}

function isValidPictureSide(side: number): boolean {
  return Number.isInteger(side) && side >= PICTURE_SIDE_MIN_PX && side <= PICTURE_SIDE_MAX_PX;
}

/** Checks every bound, colour syntax and control-character rule in one pass. */
export function validateArtDirection(art: ArtDirectionDraft): FieldValidationError[] {
  const errors: FieldValidationError[] = [];
  const style = art.style ?? '';
  const palette = art.palette ?? [];
  const avoid = art.avoid ?? [];
  const sizes = art.sizes ?? [];
  const references = art.references ?? [];

  if (charCount(style) > ART_STYLE_MAX_CHARS) {
    errors.push({ field: 'style', code: 'too_long', message: 'The style is longer than 2,000 characters.' });
  }
  if (MULTILINE_CONTROL_RE.test(style)) {
    errors.push({ field: 'style', code: 'control_character', message: CONTROL_CHAR_MESSAGE });
  }

  if (palette.length > ART_PALETTE_MAX) {
    errors.push({ field: 'palette', code: 'too_many', message: 'At most 16 colours.' });
  }
  palette.forEach((color, i) => {
    if (!isValidHexColor(color.hex)) {
      errors.push({ field: `palette[${String(i)}].hex`, code: 'invalid_hex', message: HEX_COLOR_REFUSAL });
    }
    if (color.name !== undefined && color.name !== null) {
      checkSingleLine(errors, `palette[${String(i)}].name`, color.name, ART_COLOR_NAME_MAX_CHARS, "A colour's name has at most 40 characters.");
    }
  });

  if (avoid.length > ART_AVOID_MAX) {
    errors.push({ field: 'avoid', code: 'too_many', message: 'At most 12 lines of what to avoid.' });
  }
  avoid.forEach((line, i) => {
    checkSingleLine(errors, `avoid[${String(i)}]`, line, ART_AVOID_LINE_MAX_CHARS, 'A line of what to avoid has at most 160 characters.');
  });

  if (sizes.length > ART_SIZES_MAX) {
    errors.push({ field: 'sizes', code: 'too_many', message: 'At most 8 usual sizes.' });
  }
  sizes.forEach((entry, i) => {
    const labelField = `sizes[${String(i)}].label`;
    if (rustTrim(entry.label).length === 0) {
      errors.push({ field: labelField, code: 'required', message: 'Give the size a name.' });
    }
    checkSingleLine(errors, labelField, entry.label, ART_SIZE_LABEL_MAX_CHARS, "A size's name has at most 40 characters.");
    if (!isValidPictureSide(entry.size.width) || !isValidPictureSide(entry.size.height)) {
      errors.push({ field: `sizes[${String(i)}].size`, code: 'out_of_range', message: 'A side is between 16 and 4096 pixels.' });
    }
  });

  if (references.length > ART_REFERENCES_MAX) {
    errors.push({ field: 'references', code: 'too_many', message: 'At most 6 reference pictures. Remove one first.' });
  }
  references.forEach((reference, i) => {
    if (reference.note !== undefined && reference.note !== null) {
      checkSingleLine(errors, `references[${String(i)}].note`, reference.note, ART_REFERENCE_NOTE_MAX_CHARS, "A reference's line has at most 200 characters.");
    }
  });

  return errors;
}
