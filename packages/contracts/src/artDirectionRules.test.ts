import { describe, expect, it } from 'vitest';
import {
  ART_AVOID_LINE_MAX_CHARS, ART_AVOID_MAX, ART_BRIEF_MAX_CHARS, ART_COLOR_NAME_MAX_CHARS,
  ART_PALETTE_MAX, ART_REFERENCES_MAX, ART_REFERENCE_MAX_BYTES, ART_REFERENCE_NAME_MAX_CHARS,
  ART_REFERENCE_NOTE_MAX_CHARS, ART_SIZES_MAX, ART_SIZE_LABEL_MAX_CHARS, ART_STYLE_MAX_CHARS,
  DEFAULT_PALETTE_HEX, HEX_COLOR_PLACEHOLDER, PICTURE_SIDE_MAX_PX, PICTURE_SIDE_MIN_PX,
  cleanReferenceLabel, isArtReferenceMime, isValidHexColor, normalizeHexColor, validateArtDirection,
} from './artDirectionRules';
import type { ArtDirectionDraft } from './artDirectionRules';

describe('artDirectionRules constants and helpers (matching Rust contracts)', () => {
  it('pins every limit and default colour constant', () => {
    expect({
      ART_STYLE_MAX_CHARS, ART_PALETTE_MAX, ART_COLOR_NAME_MAX_CHARS, ART_AVOID_MAX,
      ART_AVOID_LINE_MAX_CHARS, ART_SIZES_MAX, ART_SIZE_LABEL_MAX_CHARS, ART_REFERENCES_MAX,
      ART_REFERENCE_MAX_BYTES, ART_REFERENCE_NAME_MAX_CHARS, ART_REFERENCE_NOTE_MAX_CHARS,
      ART_BRIEF_MAX_CHARS, PICTURE_SIDE_MIN_PX, PICTURE_SIDE_MAX_PX,
    }).toEqual({
      ART_STYLE_MAX_CHARS: 2_000, ART_PALETTE_MAX: 16, ART_COLOR_NAME_MAX_CHARS: 40, ART_AVOID_MAX: 12,
      ART_AVOID_LINE_MAX_CHARS: 160, ART_SIZES_MAX: 8, ART_SIZE_LABEL_MAX_CHARS: 40, ART_REFERENCES_MAX: 6,
      ART_REFERENCE_MAX_BYTES: 10 * 1024 * 1024, ART_REFERENCE_NAME_MAX_CHARS: 120,
      ART_REFERENCE_NOTE_MAX_CHARS: 200, ART_BRIEF_MAX_CHARS: 6_000,
      PICTURE_SIDE_MIN_PX: 16, PICTURE_SIDE_MAX_PX: 4_096,
    });
    expect(isValidHexColor(DEFAULT_PALETTE_HEX)).toBe(true);
    expect(normalizeHexColor(DEFAULT_PALETTE_HEX)).toBe(DEFAULT_PALETTE_HEX);
    expect(HEX_COLOR_PLACEHOLDER).toBe('#1A2B3C');
  });

  it.each<[string, string | null]>([
    ['#abc', '#ABC'], ['#1a2B3c', '#1A2B3C'], ['#1A2B3C4d', '#1A2B3C4D'], ['#000', '#000'],
    ['', null], ['#', null], ['abc', null], ['#ab', null], ['#abcd', null], ['#abcde', null],
    ['#abcdefa', null], ['#abcdefabc', null], ['#abg', null], [' #abc', null], ['#abc ', null],
    ['##abc', null], ['#\uFF41\uFF42\uFF43', null], ['red', null],
  ])('hex colour %j -> %j', (raw, expected) => {
    expect(isValidHexColor(raw)).toBe(expected !== null);
    expect(normalizeHexColor(raw)).toBe(expected);
  });

  it.each<[string, boolean]>([
    ['image/png', true], ['image/jpeg', true], ['image/gif', true], ['image/webp', true],
    ['IMAGE/PNG', true], ['image/png; charset=binary', true],
    ['image/svg+xml', false], ['image/svg+xml; charset=utf-8', false],
    ['image/bmp', false], ['application/pdf', false], ['', false],
  ])('isArtReferenceMime(%j) -> %s', (mime, accepted) => {
    expect(isArtReferenceMime(mime)).toBe(accepted);
  });

  it.each<[string, string]>([
    ['../../x.png', 'x.png'], ['C:\\Users\\me\\art\\hero.png', 'hero.png'],
    ['  folder/sub\u0000/pic\u0007\n.webp  ', 'pic.webp'], ['..', ''], ['foo/bar/', ''],
    ['\u00e9'.repeat(150), '\u00e9'.repeat(120)],
  ])('cleanReferenceLabel(%j) -> %j', (raw, expected) => {
    expect(cleanReferenceLabel(raw)).toBe(expected);
  });
});

describe('validateArtDirection (matching Rust fields, codes and sentences)', () => {
  it('accepts maximum valid values', () => {
    expect(validateArtDirection({
      style: `${'a'.repeat(1000)}\n\t${'b'.repeat(998)}`,
      palette: Array.from({ length: 16 }, () => ({ hex: '#1A2B3C', name: 'c'.repeat(40) })),
      avoid: Array.from({ length: 12 }, () => 'x'.repeat(160)),
      sizes: Array.from({ length: 8 }, () => ({ label: 's'.repeat(40), size: { width: 16, height: 4096 } })),
      references: Array.from({ length: 6 }, () => ({ note: 'n'.repeat(200) })),
    })).toEqual([]);
  });

  it.each<[string, ArtDirectionDraft, string[]]>([
    ['style too long', { style: 'a'.repeat(2001) }, ['style|too_long|The style is longer than 2,000 characters.']],
    ['style control char', { style: 'ok\u0007bad' }, ['style|control_character|Remove the control character.']],
    ['too many colours', { palette: Array.from({ length: 17 }, () => ({ hex: '#ABC' })) }, ['palette|too_many|At most 16 colours.']],
    ['bad hex, long name, control name', { palette: [{ hex: 'red', name: 'n'.repeat(41) }, { hex: '#DEF', name: 'bad\nline' }] }, [
      'palette[0].hex|invalid_hex|A colour looks like #1A2B3C.',
      "palette[0].name|too_long|A colour's name has at most 40 characters.",
      'palette[1].name|control_character|Remove the control character.',
    ]],
    ['too many avoid lines', { avoid: Array.from({ length: 13 }, () => 'ok') }, ['avoid|too_many|At most 12 lines of what to avoid.']],
    ['avoid length and control', { avoid: ['x'.repeat(161), 'bad\tline'] }, [
      'avoid[0]|too_long|A line of what to avoid has at most 160 characters.',
      'avoid[1]|control_character|Remove the control character.',
    ]],
    ['too many sizes', { sizes: Array.from({ length: 9 }, () => ({ label: 'Icon', size: { width: 64, height: 64 } })) }, ['sizes|too_many|At most 8 usual sizes.']],
    ['size label and bounds', { sizes: [
      { label: '   ', size: { width: 64, height: 64 } }, { label: 'l'.repeat(41), size: { width: 64, height: 64 } },
      { label: 'bad\u001b', size: { width: 64, height: 64 } }, { label: 'Small', size: { width: 15, height: 64 } },
      { label: 'Huge', size: { width: 64, height: 4097 } },
    ] }, [
      'sizes[0].label|required|Give the size a name.',
      "sizes[1].label|too_long|A size's name has at most 40 characters.",
      'sizes[2].label|control_character|Remove the control character.',
      'sizes[3].size|out_of_range|A side is between 16 and 4096 pixels.',
      'sizes[4].size|out_of_range|A side is between 16 and 4096 pixels.',
    ]],
    ['too many references', { references: Array.from({ length: 7 }, () => ({ note: null })) }, ['references|too_many|At most 6 reference pictures. Remove one first.']],
    ['reference note length and control', { references: [{ note: 'n'.repeat(201) }, { note: 'line\nbreak' }] }, [
      "references[0].note|too_long|A reference's line has at most 200 characters.",
      'references[1].note|control_character|Remove the control character.',
    ]],
  ])('%s', (_label, draft, expected) => {
    expect(validateArtDirection(draft).map((e) => `${e.field}|${e.code}|${e.message}`)).toEqual(expected);
  });
});
