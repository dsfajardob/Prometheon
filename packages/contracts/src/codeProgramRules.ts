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

/**
 * `[a-z][a-z0-9_]{0,63}` (`is_valid_code_input_name`): the shape of a data field's name, so an input and
 * the field of the same name that a loop hands back always match.
 */
export function isValidCodeInputName(name: string): boolean {
  return /^[a-z][a-z0-9_]{0,63}$/.test(name);
}

/** A name kept for the program's inputs (`PROMETHEON_IN_*`, any case). */
export function isCodeInputEnvName(name: string): boolean {
  return name.slice(0, CODE_INPUT_ENV_PREFIX.length).toUpperCase() === CODE_INPUT_ENV_PREFIX;
}

/**
 * What `program` breaks, as a flow is written (`validate_code_program`): a file path that is empty,
 * absolute, holds `..` or a NUL; no file and blank `script`; `Direct` with no file; a bad or repeated
 * input name, or a 33rd input; bad fixed words. `label` names the node (its id when empty).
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
    if (trimmed(script).length === 0) push('code_program_empty', 'code_program_empty', `Code node '${node}' has no program: pick a file or write its text`);
    if (program.runner === 'Direct') push('code_runner_needs_file', 'code_runner_needs_file', `Code node '${node}' starts its program by itself, so it needs a file`);
  }
  const inputs = program.inputs ?? [];
  if (inputs.length > CODE_INPUTS_MAX) push('code_input_invalid', 'code_inputs_many', `Code node '${node}' has more than ${String(CODE_INPUTS_MAX)} inputs`, { max: CODE_INPUTS_MAX });
  const seen = new Set<string>();
  for (const input of inputs) {
    if (!isValidCodeInputName(input.name)) {
      push('code_input_invalid', 'code_input_name', `Code node '${node}': the input name '${quotedName(input.name)}' must start with a small letter and hold only small letters, digits and '_', at most ${String(CODE_INPUT_NAME_MAX_CHARS)}`, { name: quotedName(input.name), max: CODE_INPUT_NAME_MAX_CHARS });
    } else if (seen.has(input.name)) {
      push('code_input_invalid', 'code_input_twice', `Code node '${node}' names the input '${input.name}' twice`, { name: input.name });
    } else {
      seen.add(input.name);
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

/** The white space of the engine's `char::is_whitespace`, which `trim` leaves out (no byte order mark). */
const SPACES: ReadonlySet<string> = new Set(Array.from('\t\n\v\f\r \u0085\u00a0\u1680\u2000\u2001\u2002\u2003\u2004\u2005\u2006\u2007\u2008\u2009\u200a\u2028\u2029\u202f\u205f\u3000'));
const isSpace = (c: string | undefined): boolean => c !== undefined && SPACES.has(c);

/** `text` without the engine's white space at either end (every one of them is one UTF-16 unit). */
function trimmed(text: string): string {
  let start = 0;
  let end = text.length;
  while (start < end && isSpace(text[start])) start += 1;
  while (end > start && isSpace(text[end - 1])) end -= 1;
  return text.slice(start, end);
}

/** The white space at the start of `line`. */
function indentOf(line: string): string {
  let end = 0;
  while (end < line.length && isSpace(line[end])) end += 1;
  return line.slice(0, end);
}

/** `text` without one byte order mark at its start. */
const withoutBom = (text: string): string => (text.startsWith('\ufeff') ? text.slice(1) : text);

/**
 * The values a program printed (`read_code_stdout`). A stdout that is, as a whole, one JSON document is
 * that document. Otherwise what gives values is merged, a key printed again replacing the earlier value:
 * an object printed over several lines (a line that is only `{` up to the line that is only `}` at the
 * same indent, read as one object and never line by line), and each other line that gives values
 * (`readCodeLine`). Nothing with a key answers `NO_VALUES_PRINTED`. One byte order mark at the start is
 * left out.
 */
export function readCodeStdout(stdout: string, declared: readonly string[]): CodeStdoutReading {
  const text = withoutBom(stdout);
  const whole = parseJson(trimmed(text));
  if (whole !== null) return { ok: true, value: whole.value };
  const merged = new Map<string, Value>();
  const lines = text.split('\n');
  if (lines[lines.length - 1] === '') lines.pop();
  const ends = blockEnds(lines);
  let at = 0;
  while (at < lines.length) {
    const end = ends[at] ?? null;
    const read = end === null ? readCodeLine(lines[at] ?? '', declared) : readObject(lines.slice(at, end + 1).join('\n'));
    for (const [key, value] of Object.entries(read ?? {})) merged.set(key, value);
    at = end === null ? at + 1 : end + 1;
  }
  if (merged.size === 0) return { ok: false, error: NO_VALUES_PRINTED };
  return { ok: true, value: Object.fromEntries(merged) };
}

/** For each line that is only `{`: the first line after it that is only `}` at the same indent. */
function blockEnds(lines: readonly string[]): (number | null)[] {
  const nextClose = new Map<string, number>();
  const ends: (number | null)[] = lines.map(() => null);
  for (let at = lines.length - 1; at >= 0; at -= 1) {
    const line = lines[at] ?? '';
    const text = trimmed(line);
    if (text === '{') ends[at] = nextClose.get(indentOf(line)) ?? null;
    else if (text === '}') nextClose.set(indentOf(line), at);
  }
  return ends;
}

/** The object `text` is as a whole: JSON, else loose. */
function readObject(text: string): { readonly [key: string]: Value } | null {
  const json = parseJson(text);
  if (json !== null) return isRecordValue(json.value) ? json.value : null;
  const loose = readLoose(text);
  return loose !== undefined && isRecordValue(loose.v) ? loose.v : null;
}

/**
 * The values of one printed line (`read_code_line`): a JSON object; a loose object (single quotes,
 * `True` / `False` / `None`, bare word keys, a trailing comma); `key: value` or `key = value` when `key`
 * is declared, the value read as JSON, else as a loose value (`True`, `['a', 'b']`, `'pikachu'`), else as
 * the text. `null` is a log line.
 */
export function readCodeLine(line: string, declared: readonly string[]): { readonly [key: string]: Value } | null {
  const text = trimmed(withoutBom(line));
  if (text.startsWith('{')) return readObject(text);
  const sep = text.search(/[:=]/);
  if (sep < 0) return null;
  const key = unquoted(trimmed(text.slice(0, sep)));
  if (!declared.includes(key)) return null;
  const rest = trimmed(text.slice(sep + 1));
  const json = parseJson(rest);
  const loose = json === null ? readLoose(rest) : undefined;
  return Object.fromEntries([[key, json !== null ? json.value : loose !== undefined ? loose.v : rest]]);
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
function readLoose(text: string): Got {
  const chars = Array.from(text);
  let at = 0;
  let depth = 0;
  const peek = (): string | undefined => chars[at];
  const space = (): void => { while (isSpace(chars[at])) at += 1; };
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
  const numberText = (): string => {
    const start = at;
    while (/[0-9+\-.eE]/.test(chars[at] ?? '')) at += 1;
    return chars.slice(start, at).join('');
  };
  // `[+-]?(1|1.|1.5|.5)`, then `e[+-]?7` at will; a finite one.
  const num = (): number | null => {
    const t = numberText();
    return /^[+-]?(\d+\.?\d*|\.\d+)([eE][+-]?\d+)?$/.test(t) && Number.isFinite(Number(t)) ? Number(t) : null;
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
    // A whole number, kept as written (`{1: 'a'}`); `{1.0: 'a'}` is refused.
    if (c !== undefined && /[0-9-]/.test(c)) {
      const t = numberText();
      return /^-?\d+$/.test(t) ? t : null;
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
  return at === chars.length ? got : undefined;
}
