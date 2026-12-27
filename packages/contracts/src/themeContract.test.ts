/// <reference types="node" />
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import {
  THEME_ANNOTATION_ANCHORS,
  THEME_CONTRACT_VERSION,
  THEME_EFFECT_FLAGS,
  THEME_ICON_NAMES,
  THEME_LAYERS,
  THEME_PART_NAMES,
  THEME_PART_VARIANTS,
  THEME_PROTECTED_FILES,
  THEME_SLOT_DEFAULTS,
  THEME_SLOT_NAMES,
  THEME_TOKEN_VARS,
} from './themeContract.generated';

type Json = Readonly<Record<string, unknown>>;

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..');
const KEBAB = /^[a-z0-9]+(-[a-z0-9]+)*$/;
const DOTTED = /^[a-z0-9]+(-[a-z0-9]+)*(\.[a-z0-9]+(-[a-z0-9]+)*)*$/;
const SNAKE = /^[a-z]+(_[a-z]+)*$/;

function isRecord(value: unknown): value is Json {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function record(value: unknown, at: string): Json {
  if (!isRecord(value)) throw new Error(`${at} is not an object`);
  return value;
}

function list(value: unknown, at: string): readonly unknown[] {
  if (!Array.isArray(value)) throw new Error(`${at} is not a list`);
  return value;
}

function text(value: unknown, at: string): string {
  if (typeof value !== 'string') throw new Error(`${at} is not a name`);
  return value;
}

function names(value: unknown, at: string): readonly string[] {
  return list(value ?? [], at).map((item) => text(item, at));
}

/** Every value under `key`, at any depth. */
function collect(value: unknown, key: string, found: unknown[] = []): unknown[] {
  if (Array.isArray(value)) {
    for (const item of value) collect(item, key, found);
  } else if (isRecord(value)) {
    for (const [name, item] of Object.entries(value)) {
      if (name === key) found.push(item);
      collect(item, key, found);
    }
  }
  return found;
}

function expectNames(found: readonly string[], pattern: RegExp, at: string): void {
  expect(found.filter((name) => !pattern.test(name)), `${at}: wrong spelling`).toEqual([]);
  expect(found.filter((name, index) => found.indexOf(name) !== index), `${at}: twice`).toEqual([]);
}

const contract = record(JSON.parse(readFileSync(join(ROOT, 'definitions', 'theme-contract.json'), 'utf8')), 'contract');
const section = (name: string): Json => record(contract[name], name);
const parts = section('parts');
const slots = section('slots');
const tokens = section('tokens');
const flags = Object.keys(section('flags'));
const states = Object.keys(section('states'));
const statuses = Object.keys(section('statuses'));
const tones = names(contract['tones'], 'tones');
const colorTokens = Object.keys(record(tokens['color'], 'tokens.color'));
const FACETS = ['variants', 'sizes', 'tones', 'kinds', 'states', 'statuses'] as const;

describe('the theme contract', () => {
  it('is version 1, with the cascade layers in order', () => {
    expect(contract['version']).toBe(1);
    expect(THEME_CONTRACT_VERSION).toBe(1);
    expect(contract['layers']).toEqual([
      'pm-guard', 'theme', 'base', 'components', 'utilities', 'vendor', 'host', 'pm-pack', 'pm-raw',
    ]);
    expect(THEME_LAYERS).toEqual(contract['layers']);
    expect(contract['reserved_ids']).toEqual(['base', 'default', 'safe', 'system', 'light', 'dark']);
  });

  it('gives every slot a default, and every parameter a slot it belongs to', () => {
    for (const [name, value] of Object.entries(slots)) {
      const slot = record(value, name);
      if (slot['values'] !== undefined) {
        // The first value is the built-in one.
        const values = list(slot['values'], name);
        expect(values.length, name).toBeGreaterThan(1);
        expect(new Set(values).size, `${name}: a value twice`).toBe(values.length);
        expectNames(values.filter((item): item is string => typeof item === 'string'), KEBAB, name);
      } else {
        const { min, max, default: initial } = slot;
        if (typeof min !== 'number' || typeof max !== 'number' || typeof initial !== 'number') {
          throw new Error(`${name} has neither values nor bounds with a default`);
        }
        expect(min, name).toBeLessThan(max);
        expect(initial, name).toBeGreaterThanOrEqual(min);
        expect(initial, name).toBeLessThanOrEqual(max);
      }
      if (slot['param_of'] !== undefined) {
        const owner = record(slots[text(slot['param_of'], name)], `${name}.param_of`);
        const ownerValues = list(owner['values'], `${name}.param_of`);
        for (const when of names(slot['when'], `${name}.when`)) expect(ownerValues, name).toContain(when);
      }
    }
    expect(names(record(contract['guarded'], 'guarded')['slots'], 'guarded.slots')).toEqual([]);
    expect(contract['guarded']).toEqual({ slots: [], fonts: [], part_styles: false });
  });

  it('spells every name in kebab-case, once', () => {
    expectNames(Object.keys(parts), KEBAB, 'parts');
    expectNames(Object.keys(slots), DOTTED, 'slots');
    expectNames(Object.keys(section('effects')), KEBAB, 'effects');
    expectNames(names(section('icons')['names'], 'icons'), KEBAB, 'icons');
    expectNames(names(section('icons')['contexts'], 'icon contexts'), KEBAB, 'icon contexts');
    expectNames(Object.keys(record(section('annotations')['anchors'], 'anchors')), DOTTED, 'anchors');
    expectNames(Object.keys(record(record(section('assets')['slots'], 'asset slots')['images'], 'images')), DOTTED, 'art');
    expectNames(names(contract['layers'], 'layers'), KEBAB, 'layers');
    expectNames(names(contract['reserved_ids'], 'reserved ids'), KEBAB, 'reserved ids');
    expectNames([...states, ...statuses, ...tones], KEBAB, 'states, statuses and tones together');
    expectNames(flags, SNAKE, 'flags');
    // A state is also a key of a style block, beside these.
    for (const key of Object.keys(record(section('part_style')['entry'], 'part_style.entry'))) {
      expect(states, 'a state named like a style block key').not.toContain(key);
    }

    const variables: string[] = [];
    for (const [group, value] of Object.entries(tokens)) {
      expect(group).toMatch(KEBAB);
      expect(section('token_groups')[group], `token_groups.${group}`).toBeDefined();
      for (const [key, token] of Object.entries(record(value, group))) {
        expect(key, group).toMatch(KEBAB);
        variables.push(text(record(token, key)['css'], key));
      }
    }
    expectNames(variables, /^--[a-z][a-z0-9-]*$/, 'CSS variables');
    expect(Object.values(THEME_TOKEN_VARS)).toEqual(variables);

    const iconNames = names(section('icons')['names'], 'icons');
    expect([...iconNames].sort()).toEqual(iconNames);
    for (const [alias, name] of Object.entries(record(section('aliases')['icons'], 'aliases.icons'))) {
      expect(iconNames, alias).toContain(name);
      expect(iconNames, alias).not.toContain(alias);
    }
  });

  it('describes every part with names the contract knows', () => {
    const vocabularies: Readonly<Record<string, readonly string[]>> = { states, statuses, tones };
    for (const [name, value] of Object.entries(parts)) {
      const part = record(value, name);
      for (const facet of FACETS) {
        const found = names(part[facet], `${name}.${facet}`);
        expectNames(found, KEBAB, `${name}.${facet}`);
        for (const item of found) expect(vocabularies[facet] ?? found, `${name}.${facet}`).toContain(item);
      }
      const partFlags = names(part['flags'], `${name}.flags`);
      for (const flag of partFlags) expect(flags, name).toContain(flag);
      // `only` narrows a flag the part has to facet values the part has.
      for (const [flag, narrowing] of Object.entries(record(part['only'] ?? {}, `${name}.only`))) {
        expect(partFlags, `${name}.only`).toContain(flag);
        for (const [facet, allowed] of Object.entries(record(narrowing, `${name}.only.${flag}`))) {
          const plural = facet === 'status' ? 'statuses' : `${facet}s`;
          for (const item of names(allowed, name)) expect(names(part[plural], name), `${name}.only`).toContain(item);
        }
      }
    }
    // The parts §B names, beside the spec's.
    for (const name of [
      'context-bar', 'dock', 'rail', 'command-line', 'hero', 'hero-value', 'stat-value', 'session-tile', 'meter',
      'meter-numeral', 'segments', 'status-glyph', 'question-title', 'answer-key', 'annotation', 'edge-label',
      'kv-row', 'legend',
    ]) {
      expect(parts[name], name).toBeDefined();
    }
  });

  it('has every effect, property and token name a flag that some part carries', () => {
    const carried = new Set(Object.values(parts).flatMap((part) => names(record(part, 'part')['flags'], 'flags')));
    for (const [name, value] of Object.entries(section('effects'))) {
      const effect = record(value, name);
      expect(flags, name).toContain(effect['flag']);
      expect(THEME_EFFECT_FLAGS).toHaveProperty(name, effect['flag']);
      for (const state of [...names(effect['states'], name), ...names(collect(effect, 'or_state'), name)]) {
        expect(states, name).toContain(state);
      }
      for (const part of names(effect['parts'], name)) {
        expect(names(record(parts[part], part)['flags'], part), name).toContain(effect['flag']);
      }
    }
    for (const place of ['effects', 'part_style', 'tokens']) {
      for (const flag of collect(contract[place], 'flag')) {
        expect(flags, place).toContain(flag);
        expect([...carried], `${place}: a flag no part carries`).toContain(flag);
      }
    }
    // A mark's `when` names a state, a run status or a tone.
    for (const maps of collect(section('effects'), 'maps')) {
      for (const target of Object.values(record(maps, 'maps'))) {
        const { state, status, tone } = record(target, 'maps');
        expect([...states, ...statuses, ...tones]).toContain(state ?? status ?? tone);
      }
    }
  });

  it('types every value with a known type, with bounds the right way round', () => {
    const types = Object.keys(section('value_types'));
    const places = ['value_types', 'tokens', 'part_style', 'effects', 'slots', 'icons', 'assets', 'graph', 'terminal'];
    for (const place of places) {
      for (const type of collect(contract[place], 'type')) expect(types, place).toContain(type);
      for (const holder of collect(contract[place], 'fields')) {
        for (const [name, field] of Object.entries(record(holder, `${place} fields`))) {
          const { min, max } = record(field, name);
          if (typeof min === 'number' && typeof max === 'number') expect(min, name).toBeLessThan(max);
        }
      }
    }
    const units = names(record(section('value_types')['length'], 'length')['units'], 'units');
    const bounded = new Set(['length', 'time', 'number', 'integer', 'corners', 'font-weight']);
    for (const [name, css] of Object.entries(THEME_TOKEN_VARS)) {
      const [group = '', key = ''] = name.split('.');
      const token = record(record(tokens[group], group)[key], name);
      expect(token['css']).toBe(css);
      if (bounded.has(text(token['type'], name))) {
        expect(Number(token['min']), name).toBeLessThan(Number(token['max']));
      }
      if (token['type'] === 'length' || token['type'] === 'corners') expect(units, name).toContain(token['unit']);
    }
  });

  it('keeps the readability pairs on tokens and parts that exist', () => {
    const pairs = list(contract['contrast_pairs'], 'contrast_pairs').map((pair) => record(pair, 'pair'));
    const tokenPairs = pairs.filter((pair) => pair['part'] === undefined);
    expect(tokenPairs).toHaveLength(15);
    const seen: string[] = [];
    for (const pair of pairs) {
      expect(colorTokens).toContain(pair['text']);
      expect(colorTokens).toContain(pair['surface']);
      if (pair['part'] === undefined) continue;
      const name = text(pair['part'], 'pair.part');
      const partFlags = names(record(parts[name], name)['flags'], name);
      expect(partFlags, name).toContain('text');
      expect(pair['min_display'] !== undefined, name).toBe(partFlags.includes('display'));
      seen.push(name);
    }
    expectNames(seen, KEBAB, 'part pairs');
    for (const status of Object.values(section('statuses'))) {
      expect(colorTokens).toContain(record(status, 'status')['token']);
    }
    const avatars = section('avatars');
    for (const token of [...names(avatars['colors'], 'avatars'), avatars['foreground']]) {
      expect(colorTokens).toContain(token);
    }
  });

  it('lists protected files that exist, each with a known level', () => {
    const levels = Object.keys(record(section('protected')['levels'], 'levels'));
    expect(levels).toEqual(['locked', 'guarded']);
    const surfaces = list(section('protected')['surfaces'], 'surfaces').map((surface) => record(surface, 'surface'));
    expectNames(surfaces.map((surface) => text(surface['surface'], 'surface')), KEBAB, 'protected surfaces');
    const files = surfaces.flatMap((surface) => {
      expect(levels).toContain(surface['level']);
      return names(surface['files'], 'files');
    });
    expect(files.length).toBeGreaterThan(0);
    expect(files.filter((file) => !existsSync(join(ROOT, file)))).toEqual([]);
    expect(Object.keys(THEME_PROTECTED_FILES)).toEqual(files);
  });

  it('names twelve annotation anchors and the slots a voice sets', () => {
    expect(THEME_ANNOTATION_ANCHORS).toHaveLength(12);
    for (const [slot, value] of Object.entries(record(section('voice')['slots'], 'voice.slots'))) {
      expect(Object.keys(record(value, slot))).toEqual(list(record(slots[slot], slot)['values'], slot));
    }
    expect(slots[text(section('annotations')['slot'], 'slot')]).toBeDefined();
    expect(slots[text(section('annotations')['max_per_view'], 'max_per_view')]).toBeDefined();
    expect(parts[text(section('annotations')['part'], 'part')]).toBeDefined();
  });

  it('is what the generated TypeScript was written from', () => {
    // Exits 1 when the generated file is stale, or when the contract holds a name twice.
    const script = join(ROOT, 'scripts', 'export-theme-contract.mjs');
    expect(() => execFileSync(process.execPath, [script, '--check'], { cwd: ROOT, stdio: 'pipe' })).not.toThrow();
    expect(THEME_PART_NAMES).toEqual(Object.keys(parts));
    expect(THEME_SLOT_NAMES).toEqual(Object.keys(slots));
    expect(THEME_ICON_NAMES).toEqual(section('icons')['names']);
    expect(THEME_SLOT_DEFAULTS['nav.model']).toBe('sidebar');
    expect(THEME_SLOT_DEFAULTS['glass.max']).toBe(6);
    expect(THEME_PART_VARIANTS['node-card']).toEqual(['standard', 'banner']);
    expect(THEME_TOKEN_VARS['color.primary']).toBe('--primary');
  });
});
