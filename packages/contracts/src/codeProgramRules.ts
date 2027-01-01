import type { CodeProgramDef, Value } from './bindings';
import { quotedName } from './contextNames';
import { isSafeRelativePath } from './projectsAgents';

// The rules of a Code node's program: twin of the engine's `flow_engine::code_program`
// (`validate_code_program`) and `flow_engine::code_output` (`read_code_stdout`), with the same
// answers and the same sentences. Both sides run `tests/fixtures/code-output-cases.json`.

/** The most seconds a Code node may run (`CODE_TIMEOUT_MAX_SECS`). */
export const CODE_TIMEOUT_MAX_SECS: number = 3600;
/** The start of the variable a program reads a named input from (`CODE_INPUT_ENV_PREFIX`). */
export const CODE_INPUT_ENV_PREFIX: string = 'PROMETHEON_IN_';
/** The most named inputs of one Code node (`CODE_INPUTS_MAX`). */
export const CODE_INPUTS_MAX: number = 32;
/** The most characters of an input's name (`CODE_INPUT_NAME_MAX_CHARS`). */
export const CODE_INPUT_NAME_MAX_CHARS: number = 64;
/** The most fixed words after the program (`CODE_ARGS_MAX`). */
export const CODE_ARGS_MAX: number = 16;
/** The most characters of one fixed word (`CODE_ARG_MAX_CHARS`). */
export const CODE_ARG_MAX_CHARS: number = 512;
/** What a program that printed nothing readable is told (`NO_VALUES_PRINTED`). */
export const NO_VALUES_PRINTED: string = 'The program printed no values';

/** The key of a problem's words in the catalog (`validation.<key>`). */
export type CodeProgramWordsKey =
  | 'code_program_path' | 'code_program_empty' | 'code_runner_needs_file' | 'code_inputs_many' | 'code_input_name'
  | 'code_input_twice' | 'code_args_many' | 'code_arg_long' | 'code_arg_line';

/** One thing a Code node's program breaks: its diagnostic code, the engine's sentence and its words. */
export interface CodeProgramProblem {
  readonly code: 'code_program_path_invalid' | 'code_program_empty' | 'code_runner_needs_file' | 'code_input_invalid' | 'code_args_invalid';
  readonly message: string;
  readonly key: CodeProgramWordsKey;
  readonly params: Readonly<Record<string, string | number>>;
}

/** `[A-Za-z_][A-Za-z0-9_]{0,63}`: what a program reads an input as. */
export function isValidCodeInputName(name: string): boolean {
  return /^[A-Za-z_][A-Za-z0-9_]{0,63}$/.test(name);
}

/** A name kept for the program's inputs (`PROMETHEON_IN_*`, any case). */
export function isCodeInputEnvName(name: string): boolean {
  return name.slice(0, CODE_INPUT_ENV_PREFIX.length).toUpperCase() === CODE_INPUT_ENV_PREFIX;
}

/**
 * What `program` breaks, as a flow is written (`validate_code_program`): a file path that is empty,
 * absolute, holds `..` or a NUL; no file and blank `script`; `Direct` with no file; a bad, repeated
 * (ignoring case) or 33rd input name; bad fixed words. `label` names the node (its id when empty).
 */
export function codeProgramProblems(program: CodeProgramDef, script: string, label: string): CodeProgramProblem[] {
  const node = quotedName(label);
  const found: CodeProgramProblem[] = [];
  const push = (code: CodeProgramProblem['code'], key: CodeProgramWordsKey, message: string, params: Record<string, string | number> = {}): void => {
    found.push({ code, key, message, params: { label: node, ...params } });
  };
  const file = program.file ?? null;
  if (file !== null) {
    if (!isSafeRelativePath(file)) push('code_program_path_invalid', 'code_program_path', `Code node '${node}': the program file '${quotedName(file)}' must be a relative path inside the project folder`, { file: quotedName(file) });
  } else {
    if (script.trim().length === 0) push('code_program_empty', 'code_program_empty', `Code node '${node}' has no program: pick a file or write its text`);
    if (program.runner === 'Direct') push('code_runner_needs_file', 'code_runner_needs_file', `Code node '${node}' starts its program by itself, so it needs a file`);
  }
  const inputs = program.inputs ?? [];
  if (inputs.length > CODE_INPUTS_MAX) push('code_input_invalid', 'code_inputs_many', `Code node '${node}' has more than ${String(CODE_INPUTS_MAX)} inputs`, { max: CODE_INPUTS_MAX });
  const seen = new Set<string>();
  for (const input of inputs) {
    if (!isValidCodeInputName(input.name)) {
      push('code_input_invalid', 'code_input_name', `Code node '${node}': the input name '${quotedName(input.name)}' must start with a letter or '_' and hold only letters, digits and '_', at most ${String(CODE_INPUT_NAME_MAX_CHARS)}`, { name: quotedName(input.name), max: CODE_INPUT_NAME_MAX_CHARS });
    } else if (seen.has(input.name.toLowerCase())) {
      push('code_input_invalid', 'code_input_twice', `Code node '${node}' names the input '${input.name}' twice`, { name: input.name });
    } else {
      seen.add(input.name.toLowerCase());
    }
  }
  const args = program.args ?? [];
  if (args.length > CODE_ARGS_MAX) push('code_args_invalid', 'code_args_many', `Code node '${node}' has more than ${String(CODE_ARGS_MAX)} fixed words`, { max: CODE_ARGS_MAX });
  args.forEach((word, at) => {
    const n = at + 1;
    if (Array.from(word).length > CODE_ARG_MAX_CHARS) push('code_args_invalid', 'code_arg_long', `Code node '${node}': fixed word ${String(n)} is longer than ${String(CODE_ARG_MAX_CHARS)} characters`, { n, max: CODE_ARG_MAX_CHARS });
    if (/[\n\r\0]/.test(word)) push('code_args_invalid', 'code_arg_line', `Code node '${node}': fixed word ${String(n)} holds a line break`, { n });
  });
  return found;
}

/**
 * The first field of each `output.<field>` a loop's `exit_when` reads, once each, in the order written.
 * Quoted text is skipped; a path that is not at the start of a name (`a.output.x`) is not `output`'s.
 */
export function exitWhenOutputFields(exitWhen: string): string[] {
  const chars = Array.from(exitWhen);
  const fields: string[] = [];
  const isWord = (c: string | undefined): boolean => c !== undefined && /[A-Za-z0-9_]/.test(c);
  let at = 0;
  while (at < chars.length) {
    const c = chars[at];
    if (c === '\'' || c === '"') {
      at += 1;
      while (at < chars.length && chars[at] !== c) at += chars[at] === '\\' ? 2 : 1;
      at += 1;
      continue;
    }
    if (!isWord(c)) { at += 1; continue; }
    const start = at;
    while (isWord(chars[at])) at += 1;
    const word = chars.slice(start, at).join('');
    const afterDot = start > 0 && chars[start - 1] === '.';
    if (word === 'output' && !afterDot && chars[at] === '.' && /[A-Za-z_]/.test(chars[at + 1] ?? '')) {
      let end = at + 1;
      while (isWord(chars[end])) end += 1;
      const field = chars.slice(at + 1, end).join('');
      if (!fields.includes(field)) fields.push(field);
      at = end;
    }
  }
  return fields;
}

/** What `read_code_stdout` read: the value, or the sentence when none was printed. */
export type CodeStdoutReading = { readonly ok: true; readonly value: Value } | { readonly ok: false; readonly error: string };

const parseJson = (text: string): { readonly value: Value } | null => {
  try {
    const value: unknown = JSON.parse(text);
    return isValue(value) ? { value } : null;
  } catch {
    return null;
  }
};

function isValue(value: unknown): value is Value {
  if (value === null || typeof value === 'boolean' || typeof value === 'string') return true;
  if (typeof value === 'number') return Number.isFinite(value);
  if (Array.isArray(value)) return value.every(isValue);
  return typeof value === 'object' && Object.values(value).every(isValue);
}

const isRecordValue = (value: Value): value is { [key in string]: Value } => typeof value === 'object' && value !== null && !Array.isArray(value);

/**
 * The values a program printed (`read_code_stdout`). A stdout that is, as a whole, one JSON document is
 * that document. Otherwise each line that gives values (`readCodeLine`) is merged, a key printed again
 * replacing the earlier value; no line with a key answers `NO_VALUES_PRINTED`.
 */
export function readCodeStdout(stdout: string, declared: readonly string[]): CodeStdoutReading {
  const whole = parseJson(stdout.trim());
  if (whole !== null) return { ok: true, value: whole.value };
  const merged = new Map<string, Value>();
  const lines = stdout.split('\n');
  if (lines[lines.length - 1] === '') lines.pop();
  for (const line of lines) {
    for (const [key, value] of Object.entries(readCodeLine(line, declared) ?? {})) merged.set(key, value);
  }
  if (merged.size === 0) return { ok: false, error: NO_VALUES_PRINTED };
  return { ok: true, value: Object.fromEntries(merged) };
}

/**
 * The values of one printed line (`read_code_line`): a JSON object; a loose object (single quotes,
 * `True` / `False` / `None`, bare word keys, a trailing comma); `key: value` or `key = value` when `key`
 * is declared, the value read as JSON when it is JSON, else as text. `null` is a log line.
 */
export function readCodeLine(line: string, declared: readonly string[]): { readonly [key: string]: Value } | null {
  const trimmed = line.trim();
  if (trimmed.startsWith('{')) {
    const json = parseJson(trimmed);
    if (json !== null) return isRecordValue(json.value) ? json.value : null;
    const loose = readLoose(trimmed);
    return loose !== null && isRecordValue(loose) ? loose : null;
  }
  const sep = trimmed.search(/[:=]/);
  if (sep < 0) return null;
  const key = unquoted(trimmed.slice(0, sep).trim());
  if (!declared.includes(key)) return null;
  const text = trimmed.slice(sep + 1).trim();
  const json = parseJson(text);
  return Object.fromEntries([[key, json === null ? text : json.value]]);
}

function unquoted(text: string): string {
  for (const q of ['"', '\'']) if (text.length >= 2 && text.startsWith(q) && text.endsWith(q)) return text.slice(1, -1);
  return text;
}

/** The deepest a loose value nests (`LOOSE_DEPTH_MAX`). */
const LOOSE_DEPTH_MAX = 64;

/** A value read, boxed so that JSON `null` is told from nothing read. */
type Got = { readonly v: Value } | undefined;

const SIMPLE_ESCAPES: Readonly<Record<string, string>> = { n: '\n', t: '\t', r: '\r', b: '\b', f: '\f', '0': '\0', '\\': '\\', '\'': '\'', '"': '"', '/': '/' };

/** The one loose value `text` holds as a whole, as Python's `print(dict)` or JavaScript's `console.log` show it. */
function readLoose(text: string): Value | null {
  const chars = Array.from(text);
  let at = 0;
  let depth = 0;
  const peek = (): string | undefined => chars[at];
  const space = (): void => { while (/\s/.test(chars[at] ?? '')) at += 1; };
  const eat = (c: string): boolean => {
    space();
    if (peek() !== c) return false;
    at += 1;
    return true;
  };
  const word = (): string | null => {
    const start = at;
    while (/[A-Za-z0-9_$]/.test(chars[at] ?? '')) at += 1;
    const w = chars.slice(start, at).join('');
    return w.length > 0 && !/[0-9]/.test(w[0] ?? '') ? w : null;
  };
  const num = (): number | null => {
    const start = at;
    while (/[0-9+\-.eE]/.test(chars[at] ?? '')) at += 1;
    const raw = chars.slice(start, at).join('');
    const t = raw.startsWith('+') ? raw.slice(1) : raw;
    const json = parseJson(t);
    if (json !== null) return typeof json.value === 'number' ? json.value : null;
    return /^-?(\d+\.?\d*|\.\d+)([eE][+-]?\d+)?$/.test(t) && Number.isFinite(Number(t)) ? Number(t) : null;
  };
  const hex = (digits: number): number | null => {
    const h = chars.slice(at, at + digits).join('');
    at += digits;
    return h.length === digits && /^[0-9A-Fa-f]+$/.test(h) ? Number.parseInt(h, 16) : null;
  };
  const codePoint = (code: number | null): string | null => (code === null || code > 0x10ffff || (code >= 0xd800 && code < 0xe000) ? null : String.fromCodePoint(code));
  const escaped = (e: string): string | null => {
    const known = SIMPLE_ESCAPES[e];
    if (known !== undefined) return known;
    if (e === 'x' || e === 'U') return codePoint(hex(e === 'x' ? 2 : 8));
    if (e !== 'u') return `\\${e}`;
    const first = hex(4);
    if (first === null || first < 0xd800 || first >= 0xdc00) return codePoint(first);
    if (chars[at] !== '\\' || chars[at + 1] !== 'u') return null;
    at += 2;
    const low = hex(4);
    return low === null || low < 0xdc00 || low >= 0xe000 ? null : codePoint(0x10000 + ((first - 0xd800) << 10) + (low - 0xdc00));
  };
  const str = (): string | null => {
    const quote = chars[at];
    at += 1;
    let out = '';
    for (;;) {
      const c = chars[at];
      at += 1;
      if (c === undefined) return null;
      if (c === quote) return out;
      if (c !== '\\') { out += c; continue; }
      const e = chars[at];
      at += 1;
      const piece = e === undefined ? null : escaped(e);
      if (piece === null) return null;
      out += piece;
    }
  };
  const nested = (read: () => Got): Got => {
    if (depth >= LOOSE_DEPTH_MAX) return undefined;
    depth += 1;
    at += 1;
    const got = read();
    depth -= 1;
    return got;
  };
  const key = (): string | null => {
    space();
    const c = peek();
    if (c === '\'' || c === '"') return str();
    if (c !== undefined && /[0-9-]/.test(c)) {
      const n = num();
      return n === null ? null : String(n);
    }
    return word();
  };
  const object = (): Got => {
    const map = new Map<string, Value>();
    for (;;) {
      if (eat('}')) return { v: Object.fromEntries(map) };
      const k = key();
      if (k === null || !eat(':')) return undefined;
      const got = value();
      if (got === undefined) return undefined;
      map.set(k, got.v);
      if (eat('}')) return { v: Object.fromEntries(map) };
      if (!eat(',')) return undefined;
    }
  };
  const list = (close: string): Got => {
    const items: Value[] = [];
    for (;;) {
      if (eat(close)) return { v: items };
      const got = value();
      if (got === undefined) return undefined;
      items.push(got.v);
      if (eat(close)) return { v: items };
      if (!eat(',')) return undefined;
    }
  };
  const boxed = (v: string | number | null): Got => (v === null ? undefined : { v });
  function value(): Got {
    space();
    const c = peek();
    if (c === undefined) return undefined;
    if (c === '{') return nested(object);
    if (c === '[') return nested(() => list(']'));
    if (c === '(') return nested(() => list(')'));
    if (c === '\'' || c === '"') return boxed(str());
    if (/[-+.0-9]/.test(c)) return boxed(num());
    const w = word() ?? '';
    if (w === 'True' || w === 'true') return { v: true };
    if (w === 'False' || w === 'false') return { v: false };
    return w === 'None' || w === 'null' || w === 'undefined' ? { v: null } : undefined;
  }
  const got = value();
  space();
  return got !== undefined && at === chars.length ? got.v : null;
}
