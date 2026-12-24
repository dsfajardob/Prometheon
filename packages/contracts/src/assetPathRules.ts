import type { AssetFolder, AssetWay, FieldValidationError, FolderAssetRules } from './bindings';

/*
 * The rules of an asset worker's output path and of a folder's asset rules that a form needs
 * before it saves: the twin of `AssetFolder::new` (`crates/flow-contracts/src/assets.rs`), of
 * the path check of `crates/flow-engine/src/clean_code.rs` and of the screen's part of
 * `crates/flow-engine/src/asset_paths.rs`, with the same codes and sentences. The daemon
 * decides; these only let a page say the same thing first.
 */

export const ASSET_FOLDER_MAX_CHARS = 200;
/** The largest file of a folder that sets no limit (`ASSET_FILE_MAX_BYTES`, 50 MiB). */
export const ASSET_FILE_MAX_BYTES: number = 50 * 1024 * 1024;
export const ASSET_FILE_LIMIT_MIN_BYTES: number = 1024 * 1024;
export const ASSET_FILE_LIMIT_MAX_BYTES: number = 1024 * 1024 * 1024;
export const ASSET_PATHS_MAX = 20;
export const ASSET_PATH_PATTERN_MAX_CHARS = 200;
export const PATH_NAME_VALUE_MAX_CHARS = 40;
/** Where files that are not text belong when a folder says nothing. */
export const DEFAULT_ASSET_PATHS: readonly string[] = ['assets/**'];

export type OutputPathName = 'way' | 'card' | 'round' | 'agent';
/** The names an output path may carry in braces. */
export const OUTPUT_PATH_NAMES: readonly OutputPathName[] = ['way', 'card', 'round', 'agent'];

export type OutputPathProblemCode = 'unknown_output_path_name' | 'output_path_braces' | 'output_path_needs_fixed_start';
export interface OutputPathProblem {
  readonly code: OutputPathProblemCode;
  readonly message: string;
}

/** The values put into a path when a run starts. `{way}` is put in per file, by the tool. */
export interface OutputPathNames {
  readonly card?: string | undefined;
  readonly round?: number | undefined;
  readonly agent?: string | undefined;
}

export type ExpandedOutputPath =
  | { readonly ok: true; readonly path: AssetFolder }
  | { readonly ok: false; readonly message: string };

const FOLDER_SENTENCE = 'Choose a folder inside the project.';

const isControl = (code: number): boolean => code <= 0x1f || (code >= 0x7f && code <= 0x9f);
// Unicode White_Space, which is what Rust's `trim` cuts.
const isWhite = (code: number): boolean =>
  (code >= 0x09 && code <= 0x0d) || code === 0x20 || code === 0x85 || code === 0xa0 || code === 0x1680
  || (code >= 0x2000 && code <= 0x200a) || code === 0x2028 || code === 0x2029 || code === 0x202f
  || code === 0x205f || code === 0x3000;

function codes(text: string): number[] {
  return Array.from(text, (char) => char.codePointAt(0) ?? 0);
}

function rustTrim(text: string): string {
  const chars = Array.from(text);
  const white = (char: string | undefined): boolean => char !== undefined && isWhite(char.codePointAt(0) ?? 0);
  while (white(chars[0])) chars.shift();
  while (white(chars[chars.length - 1])) chars.pop();
  return chars.join('');
}

const asciiUpper = (text: string): string => text.replace(/[a-z]/g, (char) => char.toUpperCase());

function isWindowsDevice(part: string): boolean {
  const stem = part.split('.')[0] ?? part;
  const superscript: Readonly<Record<string, string>> = { '\u00b9': '1', '\u00b2': '2', '\u00b3': '3' };
  const folded = asciiUpper(Array.from(stem, (char) => superscript[char] ?? char).join(''));
  return /^(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])$/.test(folded);
}

/**
 * Why `raw` is not a folder inside the project, as `AssetFolder::new` says it, or null. Refused:
 * nothing or `.`, more than 200 characters, an absolute path, `..`, a backslash, a control
 * character, one of `: * ? " < > |`, a part that is `.git` or `.prometheon` in any case, a part
 * with a space at an end or a dot at its end, and a name Windows keeps for a device.
 */
export function assetFolderProblem(raw: string): string | null {
  const badChar = (code: number): boolean => isControl(code) || '\\:*?"<>|'.includes(String.fromCodePoint(code));
  const outside = (part: string): boolean => {
    const lower = part.toLowerCase();
    return part.length === 0 || part.endsWith('.') || rustTrim(part) !== part
      || lower === '.git' || lower === '.prometheon' || isWindowsDevice(part);
  };
  const refused = codes(raw).length > ASSET_FOLDER_MAX_CHARS || codes(raw).some(badChar) || raw.split('/').some(outside);
  return refused ? FOLDER_SENTENCE : null;
}

/** The names in braces of `path`, in order, or null when a brace does not close. */
function braceNames(path: string): string[] | null {
  const names: string[] = [];
  let at = 0;
  while (at < path.length) {
    const open = path.indexOf('{', at);
    const close = path.indexOf('}', at);
    if (open < 0) return close < 0 ? names : null;
    const end = path.indexOf('}', open);
    if (close < open || end < 0 || path.slice(open + 1, end).includes('{')) return null;
    names.push(path.slice(open + 1, end));
    at = end + 1;
  }
  return names;
}

const isOutputPathName = (name: string): name is OutputPathName => OUTPUT_PATH_NAMES.some((known) => known === name);

/**
 * Why an output path (a folder that passed {@link assetFolderProblem}) cannot be used as it is
 * written, or null. Checked in this order: braces, names, a fixed first folder.
 */
export function outputPathProblem(path: AssetFolder): OutputPathProblem | null {
  const names = braceNames(path);
  if (names === null) {
    return { code: 'output_path_braces', message: "The output path has a '{' or '}' that does not close." };
  }
  const unknown = names.find((name) => !isOutputPathName(name));
  if (unknown !== undefined) {
    return {
      code: 'unknown_output_path_name',
      message: `The output path uses a name this app does not know: {${unknown}}. Use {way}, {card}, {round} or {agent}.`,
    };
  }
  if ((path.split('/')[0] ?? '').includes('{')) {
    return { code: 'output_path_needs_fixed_start', message: 'The output path must start with a folder name, not with a name in braces.' };
  }
  return null;
}

/**
 * A value made safe to be a part of a path: lower case, every character but ASCII letters,
 * digits, `-` and `_` becomes `-`, no `-` at an end, at most 40 characters. Null when nothing
 * is left.
 */
export function pathNameValue(raw: string): string | null {
  const mapped = Array.from(raw.toLowerCase(), (char) => (/^[a-z0-9_-]$/.test(char) ? char : '-')).join('');
  const kept = mapped.replace(/^-+|-+$/g, '').slice(0, PATH_NAME_VALUE_MAX_CHARS).replace(/-+$/, '');
  return kept.length > 0 ? kept : null;
}

/**
 * The output path with `{card}`, `{round}` and `{agent}` put in, as a run puts them in;
 * `{way}` is left. A part that is only a name without a value falls away; inside a longer part
 * that name becomes nothing and a `-` or `_` left at an end of the part is cut.
 */
export function expandOutputPath(path: AssetFolder, names: OutputPathNames): ExpandedOutputPath {
  const cannot: ExpandedOutputPath = { ok: false, message: `The output path '${path}' cannot be used for this run.` };
  if (assetFolderProblem(path) !== null || outputPathProblem(path) !== null) return cannot;
  const valueOf = (name: OutputPathName): string | null => {
    switch (name) {
      case 'card': return names.card === undefined ? null : pathNameValue(names.card);
      case 'round': return names.round === undefined ? null : pathNameValue(String(names.round));
      case 'agent': return names.agent === undefined ? null : pathNameValue(names.agent);
      case 'way': return `{way}`;
      default: return name satisfies never;
    }
  };
  const parts: string[] = [];
  for (const part of path.split('/')) {
    let emptied = false;
    const filled = part.split(/(\{[a-z]+\})/).map((piece, index) => {
      const name = piece.slice(1, -1);
      if (index % 2 === 0 || !isOutputPathName(name)) return piece;
      const value = valueOf(name);
      emptied ||= value === null;
      return value ?? '';
    }).join('');
    const kept = emptied ? filled.replace(/^[-_]+|[-_]+$/g, '') : filled;
    if (kept.length > 0) parts.push(kept);
  }
  const expanded = parts.join('/');
  return assetFolderProblem(expanded) === null ? { ok: true, path: expanded } : cannot;
}

/** An expanded output path for one way of making files: `{way}` becomes the way's name. */
export function outputPathForWay(expanded: AssetFolder, way: AssetWay): AssetFolder {
  return expanded.split('{way}').join(way);
}

/** A folder's asset paths: its own list (an empty one switches the check off), else the default. */
export function effectiveAssetPaths(rules: FolderAssetRules | null | undefined): readonly string[] {
  return rules?.asset_paths ?? DEFAULT_ASSET_PATHS;
}

/** The largest file an agent may leave in a folder, in bytes. */
export function folderFileLimit(rules: FolderAssetRules | null | undefined): number {
  return rules?.max_file_bytes ?? ASSET_FILE_MAX_BYTES;
}

function unsafePattern(pattern: string): boolean {
  const trimmed = rustTrim(pattern);
  return trimmed.length === 0 || codes(pattern).length > ASSET_PATH_PATTERN_MAX_CHARS || pattern.includes('\0')
    || trimmed.startsWith('/') || trimmed.startsWith('\\') || /^[A-Za-z]:/.test(trimmed)
    || trimmed.split(/[/\\]/).includes('..');
}

/** What is wrong with the asset rules of the `index`th linked folder, field by field. */
export function validateFolderAssetRules(index: number, rules: FolderAssetRules): FieldValidationError[] {
  const at = `linked_folders[${String(index)}].asset_rules`;
  const errors: FieldValidationError[] = [];
  const max = rules.max_file_bytes;
  if (max !== undefined && max !== null
    && !(Number.isInteger(max) && max >= ASSET_FILE_LIMIT_MIN_BYTES && max <= ASSET_FILE_LIMIT_MAX_BYTES)) {
    errors.push({ field: `${at}.max_file_bytes`, code: 'out_of_range', message: 'The largest asset file must be between 1 MB and 1 GB.' });
  }
  const paths = rules.asset_paths ?? [];
  if (paths.length > ASSET_PATHS_MAX) {
    errors.push({ field: `${at}.asset_paths`, code: 'too_many', message: 'At most 20 asset paths.' });
  }
  paths.forEach((pattern, j) => {
    if (unsafePattern(pattern)) {
      errors.push({
        field: `${at}.asset_paths[${String(j)}]`, code: 'unsafe_pattern',
        message: 'An asset path is a pattern inside the folder, like assets/**.',
      });
    }
  });
  return errors;
}

/** `clean_code.rs::glob` over code points: `**` crosses folders, `*` and `?` do not. */
function glob(pattern: readonly string[], text: readonly string[]): boolean {
  const [head, ...tail] = pattern;
  if (head === undefined) return text.length === 0;
  const from = (n: number): readonly string[] => text.slice(n);
  if (head === '*' && tail[0] === '*') {
    const afterStars = tail.slice(1);
    if (afterStars[0] === '/' && glob(afterStars.slice(1), text)) return true;
    return Array.from({ length: text.length + 1 }, (_, i) => i).some((i) => glob(afterStars, from(i)));
  }
  if (head === '*') {
    for (let i = 0; i <= text.length; i += 1) {
      if (glob(tail, from(i))) return true;
      if (text[i] === '/') return false;
    }
    return false;
  }
  if (head === '?') return text[0] !== undefined && text[0] !== '/' && glob(tail, from(1));
  return text[0] === head && glob(tail, from(1));
}

/** `clean_code.rs::path_matches`: a file, or a folder when `path` ends with `/`, against one pattern. */
function pathMatches(rawPattern: string, rawPath: string): boolean {
  let pattern = rustTrim(rawPattern);
  while (pattern.startsWith('./')) pattern = pattern.slice(2);
  pattern = pattern.toLowerCase();
  const foldersOnly = pattern.endsWith('/');
  pattern = pattern.replace(/^\/+|\/+$/g, '');
  if (pattern.length === 0) return false;
  const chars = Array.from(pattern);
  const path = rawPath.toLowerCase();
  const parts = path.replace(/\/+$/, '').split('/');
  const usable = foldersOnly && !path.endsWith('/') ? Math.max(parts.length - 1, 0) : parts.length;
  if (pattern.includes('/')) {
    return Array.from({ length: usable }, (_, k) => parts.slice(0, k + 1).join('/')).some((prefix) => glob(chars, Array.from(prefix)));
  }
  return parts.slice(0, usable).some((part) => glob(chars, Array.from(part)));
}

/**
 * True when neither `path` itself nor a file put directly in it matches one of `assetPaths`, so
 * that what an agent leaves there would be a stray file. False when the list is empty (no check).
 * `path` is a relative path, `/` between its parts: an output path may still name `{way}`.
 */
export function outsideAssetPaths(path: string, assetPaths: readonly string[]): boolean {
  // A file name no pattern can name: a NUL is refused in every pattern.
  const fileInIt = `${path.replace(/\/+$/, '')}/\0`;
  return assetPaths.length > 0 && !assetPaths.some((pattern) => pathMatches(pattern, path) || pathMatches(pattern, fileInIt));
}
