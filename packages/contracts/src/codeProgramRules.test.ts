import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import type { CodeInputDef, CodeProgramDef, CodeRunner, Value } from './bindings';
import { codeProgramProblems, exitWhenOutputFields, isCodeInputEnvName, isValidCodeInputName, readCodeLine, readCodeStdout } from './codeProgramRules';

// `tests/fixtures/code-output-cases.json` is the file the engine's `flow_engine::code_output` and
// `flow_engine::code_program` tests read too; its `about` says how a case is read.

const record = (value: unknown): Record<string, unknown> => {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) throw new Error(`not an object: ${JSON.stringify(value)}`);
  return Object.fromEntries(Object.entries(value));
};
const list = (value: unknown): readonly unknown[] => (Array.isArray(value) ? value : []);
const text = (value: unknown): string => {
  if (typeof value !== 'string') throw new Error(`not text: ${JSON.stringify(value)}`);
  return value;
};
const asValue = (value: unknown): Value => {
  if (value === null || typeof value === 'boolean' || typeof value === 'number' || typeof value === 'string') return value;
  if (Array.isArray(value)) return value.map(asValue);
  return Object.fromEntries(Object.entries(record(value)).map(([k, v]) => [k, asValue(v)]));
};
const RUNNERS: readonly CodeRunner[] = ['Python', 'Uv', 'Node', 'Shell', 'Direct'];
const runner = (value: unknown): CodeRunner => {
  const found = RUNNERS.find((r) => r === value);
  if (found === undefined) throw new Error(`unknown runner: ${JSON.stringify(value)}`);
  return found;
};
const input = (value: unknown): CodeInputDef => {
  const rec = record(value);
  return {
    name: text(rec['name']),
    ...(rec['value'] !== undefined ? { value: asValue(rec['value']) } : {}),
    ...(typeof rec['required'] === 'boolean' ? { required: rec['required'] } : {}),
  };
};
const program = (value: unknown): CodeProgramDef => {
  const rec = record(value);
  return {
    ...(rec['file'] !== undefined ? { file: text(rec['file']) } : {}),
    ...(rec['runner'] !== undefined ? { runner: runner(rec['runner']) } : {}),
    ...(rec['args'] !== undefined ? { args: list(rec['args']).map(text) } : {}),
    ...(rec['inputs'] !== undefined ? { inputs: list(rec['inputs']).map(input) } : {}),
  };
};

const SHARED = record(JSON.parse(readFileSync(join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', 'tests', 'fixtures', 'code-output-cases.json'), 'utf8')));

describe('code node program rules (twin of flow_engine::code_program and code_output)', () => {
  it('reads what a program printed as the engine reads it', () => {
    for (const raw of list(SHARED['stdout_cases'])) {
      const c = record(raw);
      const read = readCodeStdout(text(c['stdout']), list(c['declared']).map(text));
      const expected = c['error'] !== undefined ? { ok: false, error: text(c['error']) } : { ok: true, value: asValue(c['values']) };
      expect(read, text(c['name'])).toEqual(expected);
    }
  });

  it('finds the problems of a program with the engine sentences', () => {
    for (const raw of list(SHARED['program_cases'])) {
      const c = record(raw);
      const found = codeProgramProblems(program(c['program']), text(c['script']), text(c['label'])).map((p) => ({ code: p.code, message: p.message }));
      expect(found).toEqual(list(c['problems']).map(record).map((p) => ({ code: text(p['code']), message: text(p['message']) })));
    }
  });

  it('reads a key: value line only for a declared field and never lets a prototype key through', () => {
    expect(readCodeLine('step: 5', [])).toBeNull();
    expect(readCodeLine('done: null', ['done'])).toEqual({ done: null });
    const merged = readCodeStdout('{"__proto__": {"polluted": true}}\nstep: 1\n', ['step']);
    expect(merged.ok && Object.getPrototypeOf(merged.value)).toBe(Object.prototype);
    expect(readCodeLine(`{'deep': ${'['.repeat(80)}1${']'.repeat(80)}}`, [])).toBeNull();
  });

  it('names the fields a loop stops on and keeps the input variables for the program', () => {
    expect(exitWhenOutputFields("output.fetched_pokemons >= output.wanted or output.times_asked >= 7 or output.wanted == 'output.x'")).toEqual(['fetched_pokemons', 'wanted', 'times_asked']);
    expect(exitWhenOutputFields('previous.output.step > 1')).toEqual([]);
    expect(isCodeInputEnvName('prometheon_in_n')).toBe(true);
    expect(['step', 'fetched_pokemons', 'n2'].every(isValidCodeInputName)).toBe(true);
    expect(['Step', '_n', '2nd', 'a-b', 'a'.repeat(65)].some(isValidCodeInputName)).toBe(false);
    expect(isCodeInputEnvName('PROMETHEON_INPUT')).toBe(false);
  });
});
