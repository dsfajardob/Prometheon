// The twin of the asset worker's rules in Rust (`flow-contracts/src/assets.rs` refuses a block
// when it is read; `flow-engine/src/asset_worker.rs` checks it against the agent). Same fields,
// codes, limits and sentences. A screen never works out a kind, a limit or a blocker by itself.
import type {
  AgentRuntimeConfig,
  AssetWay,
  AssetWorkerConfig,
  FieldValidationError,
  HarnessCapabilities,
  LibraryItemId,
  OutputContract,
  ToolPermissions,
} from './bindings';
import { isSafeRelativePath } from './projectsAgents';

/** What an agent is, read from its runtime and never stored: an asset worker is a CLI agent with an `asset_worker` block. */
export type AgentKind = 'cli_harness' | 'custom_program' | 'asset_worker';

export function agentKindOf(runtime: AgentRuntimeConfig): AgentKind {
  switch (runtime.runtime_kind) {
    case 'cli_harness':
      return runtime.asset_worker != null ? 'asset_worker' : 'cli_harness';
    case 'custom_program':
      return 'custom_program';
    default: {
      const unreachable: never = runtime;
      return unreachable;
    }
  }
}

/** Every way, in the order of the Rust enum (the order a block keeps them in). */
export const ASSET_WAYS: readonly AssetWay[] = ['template', 'code', 'picture', 'tool', 'by_hand'];

export const ASSET_TRIES_DEFAULT: number = 3;
export const ASSET_TRIES_MAX: number = 10;
export const ASSET_CANDIDATES_DEFAULT: number = 1;
export const ASSET_CANDIDATES_MAX: number = 4;
export const ASSET_NAME_MAX_CHARS: number = 80;
export const ASSET_FOLDER_MAX_CHARS: number = 200;

const DEFAULT_ASSET_FOLDER = 'assets';
const WORKSPACE_DIR_NAME = '.prometheon';
// Rust's `str::trim` and `char::is_control`, which JavaScript's `trim` and `\s` do not match exactly.
const EDGE_SPACE_RE = /^\p{White_Space}|\p{White_Space}$/u;
const BAD_FOLDER_CHAR_RE = /[\p{Cc}\\:*?"<>|]/u;
// Rust's `char::is_alphanumeric` (Alphabetic or a number), `-` and `_`.
const ASSET_NAME_RE = /^[\p{Alphabetic}\p{N}_-]+$/u;
const WINDOWS_DEVICES: ReadonlySet<string> = new Set([
  'CON', 'PRN', 'AUX', 'NUL',
  ...Array.from({ length: 10 }, (_, n) => `COM${String(n)}`),
  ...Array.from({ length: 10 }, (_, n) => `LPT${String(n)}`),
]);
const SUPERSCRIPT_DIGITS: Readonly<Record<string, string>> = { '\u00b9': '1', '\u00b2': '2', '\u00b3': '3' };

const FOLDER_SENTENCE = 'Choose a folder inside the project.';
const NAME_SENTENCE = "An asset name has 1 to 80 letters, digits, '-' or '_'.";

/** Characters as Rust counts them (`chars()`: code points). */
function charCount(text: string): number {
  return Array.from(text).length;
}

function rustTrim(text: string): string {
  return text.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, '');
}

function asciiUpper(text: string): string {
  return text.replace(/[a-z]/g, (c) => c.toUpperCase());
}

function isWindowsDevice(part: string): boolean {
  const stem = part.split('.')[0] ?? part;
  return WINDOWS_DEVICES.has(asciiUpper(stem.replace(/[\u00b9\u00b2\u00b3]/g, (c) => SUPERSCRIPT_DIGITS[c] ?? c)));
}

function isOutsidePart(part: string): boolean {
  const upper = asciiUpper(part);
  return (
    part === '' ||
    part === '.' ||
    part === '..' ||
    EDGE_SPACE_RE.test(part) ||
    part.endsWith('.') ||
    upper === '.GIT' ||
    upper === asciiUpper(WORKSPACE_DIR_NAME) ||
    isWindowsDevice(part)
  );
}

/** `AssetFolder::new`: `null` for a folder inside the project, else the sentence a person reads. */
export function assetFolderProblem(raw: string): string | null {
  const outside =
    charCount(raw) > ASSET_FOLDER_MAX_CHARS ||
    BAD_FOLDER_CHAR_RE.test(raw) ||
    !isSafeRelativePath(raw) ||
    raw.split('/').some(isOutsidePart);
  return outside ? FOLDER_SENTENCE : null;
}

/** `safe_asset_name`: the name is trimmed, then 1 to 80 letters (any language), digits, `-` or `_`. */
export function assetNameProblem(raw: string): string | null {
  const name = rustTrim(raw);
  const count = charCount(name);
  return count >= 1 && count <= ASSET_NAME_MAX_CHARS && ASSET_NAME_RE.test(name) ? null : NAME_SENTENCE;
}

/** The project's asset folder unless it is `.` or not a folder inside the project; else `assets`. */
export function defaultAssetFolder(projectSubdir: string): string {
  return assetFolderProblem(projectSubdir) === null ? projectSubdir : DEFAULT_ASSET_FOLDER;
}

function wholeNumberIn(value: number, min: number, max: number): boolean {
  return Number.isInteger(value) && value >= min && value <= max;
}

/**
 * Everything Rust refuses about a block: first what reading it refuses (no way, a folder outside
 * the project, candidates outside 1 to 4), then `validate_asset_worker` (tries, the Picture and
 * Library ways, the watched folder, the output). `capabilities` is `null` when the CLI is not
 * known; the Picture way is then not judged.
 */
export function validateAssetWorker(
  config: AssetWorkerConfig,
  tools: ToolPermissions,
  output: OutputContract,
  capabilities: HarnessCapabilities | null,
): FieldValidationError[] {
  const errors: FieldValidationError[] = [];
  const at = 'runtime.asset_worker';
  const refuse = (field: string, code: string, message: string): void => {
    errors.push({ field, code, message });
  };
  if (config.ways.length === 0) refuse(`${at}.ways`, 'required', 'Choose at least one way.');
  if (assetFolderProblem(config.output_path) !== null) refuse(`${at}.output_path`, 'invalid_relative_path', FOLDER_SENTENCE);
  if (!wholeNumberIn(config.candidate_count ?? ASSET_CANDIDATES_DEFAULT, 1, ASSET_CANDIDATES_MAX)) {
    refuse(`${at}.candidate_count`, 'out_of_range', `Candidates per picture must be between 1 and ${String(ASSET_CANDIDATES_MAX)}.`);
  }
  if (!wholeNumberIn(config.max_tries ?? ASSET_TRIES_DEFAULT, 1, ASSET_TRIES_MAX)) {
    refuse(`${at}.max_tries`, 'out_of_range', `Tries per asset must be between 1 and ${String(ASSET_TRIES_MAX)}.`);
  }
  if (config.ways.includes('picture') && capabilities !== null && capabilities.asset_generation !== true) {
    refuse(`${at}.ways`, 'picture_not_supported', 'This CLI cannot make pictures itself. Take that way off or choose another CLI.');
  }
  if (config.ways.includes('tool') && tools.library_item_ids.length === 0) {
    refuse(`${at}.ways`, 'tool_way_needs_tool', 'The Library way needs at least one tool from the Library.');
  }
  if (config.watch_folder != null) {
    if (assetFolderProblem(config.watch_folder) !== null) refuse(`${at}.watch_folder`, 'invalid_relative_path', FOLDER_SENTENCE);
    if (!config.ways.includes('by_hand')) {
      refuse(`${at}.watch_folder`, 'watch_folder_unused', 'A watched folder is only used when the agent may ask you for a picture.');
    }
  }
  if (output.kind !== 'asset') {
    refuse('output_contract.kind', 'asset_output_required', 'An asset worker hands in files: set its output to Asset.');
  }
  return errors;
}

export interface AssetWayBlocker {
  readonly way: AssetWay;
  readonly reason: string;
}

/**
 * The ways of `config` that cannot work for this CLI and these Library tools, in the order of
 * `ASSET_WAYS`. A form asks about every way with `{ ways: ASSET_WAYS }`.
 */
export function assetWayBlockers(
  config: { readonly ways: readonly AssetWay[] },
  capabilities: HarnessCapabilities,
  libraryToolsOn: readonly LibraryItemId[],
): AssetWayBlocker[] {
  const reasons: Partial<Record<AssetWay, string>> = {
    ...(capabilities.asset_generation !== true ? { picture: 'This CLI cannot make pictures itself.' } : {}),
    ...(libraryToolsOn.length === 0 ? { tool: 'No tool from the Library is on.' } : {}),
  };
  return ASSET_WAYS.flatMap((way) => {
    const reason = reasons[way];
    return config.ways.includes(way) && reason !== undefined ? [{ way, reason }] : [];
  });
}
