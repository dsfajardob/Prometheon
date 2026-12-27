import { describe, expect, it } from 'vitest';
import { en } from './en';
import { es } from './es';
import type { Catalog } from './types';

const placeholders = (message: string): string[] => [...message.matchAll(/\{(\w+)\}/gu)].map((m) => m[1] ?? '').sort();

/** Every key both catalogs hold, read without the type that already demands it. */
function entries(catalog: Catalog): ReadonlyMap<string, string> {
  return new Map(Object.entries(catalog));
}

describe('catalog parity', () => {
  const english = entries(en);
  const spanish = entries(es);

  it.each([
    ['missing from es.ts', [...english.keys()].filter((key) => !spanish.has(key))],
    ['missing from en.ts', [...spanish.keys()].filter((key) => !english.has(key))],
    ['empty in en.ts', [...english].filter(([, text]) => text.trim() === '').map(([key]) => key)],
    ['empty in es.ts', [...spanish].filter(([, text]) => text.trim() === '').map(([key]) => key)],
    [
      'with other {placeholders} in es.ts',
      [...english].filter(([key, text]) => placeholders(text).join() !== placeholders(spanish.get(key) ?? text).join()).map(([key]) => key),
    ],
  ])('has no key %s', (_problem, keys) => {
    expect(keys).toEqual([]);
  });
});
