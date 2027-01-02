/// <reference types="node" />
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import {
  THEME_ANNOTATION_ANCHORS,
  THEME_CONTRACT_VERSION,
  THEME_DRAWN_ICONS,
  THEME_EDGE_ALL,
  THEME_EDGE_STATE_ORDER,
  THEME_EFFECT_FLAGS,
  THEME_GUARDED_SURFACE_ANCHORS,
  THEME_GUARDED_SURFACE_SLOTS,
  THEME_GUARDED_TOKEN_GROUPS,
  THEME_HOST_EDGES,
  THEME_ICON_NAMES,
  THEME_LAYERS,
  THEME_PART_DISPLAY_MAX,
  THEME_PART_NAMES,
  THEME_PART_VARIANTS,
  THEME_PROTECTED_FILES,
  THEME_SLOT_DEFAULTS,
  THEME_SLOT_NAMES,
  THEME_STATUSES,
  THEME_STEP_ORDER_STATES,
  THEME_TOKEN_VARS,
  THEME_TOUCHES,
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

/** Every object at any depth, with the object that holds it and the key it is held under. */
function everyRecord(
  value: unknown,
  visit: (node: Json, holder: Json | undefined, key: string) => void,
  holder?: Json,
  key = '',
): void {
  if (Array.isArray(value)) {
    for (const item of value) everyRecord(item, visit, holder, key);
  } else if (isRecord(value)) {
    visit(value, holder, key);
    for (const [name, item] of Object.entries(value)) everyRecord(item, visit, value, name);
  }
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
const effects = section('effects');
const guarded = section('guarded');
const anchors = record(section('annotations')['anchors'], 'anchors');
const artSlots = record(record(section('assets')['slots'], 'asset slots')['images'], 'images');
const flags = Object.keys(section('flags'));
const states = Object.keys(section('states'));
const statuses = Object.keys(section('statuses'));
const tones = names(contract['tones'], 'tones');
const colorTokens = Object.keys(record(tokens['color'], 'tokens.color'));
const FACETS = ['variants', 'sizes', 'tones', 'kinds', 'states', 'statuses'] as const;
/** What a dotted path from the root of the contract names (assets.picture). */
const at = (path: string): Json => path.split('.').reduce<Json>((node, step) => record(node[step], path), contract);
/** A source file of the repo, to read a constant the contract must agree with. */
const source = (...path: string[]): string => readFileSync(join(ROOT, ...path), 'utf8');
const flagsOf = (part: string): readonly string[] => names(record(parts[part], part)['flags'], `${part}.flags`);
/** Whether one part carries both flags: a field that needs two flags can then be set somewhere. */
const together = (a: string, b: string): boolean =>
  Object.keys(parts).some((part) => flagsOf(part).includes(a) && flagsOf(part).includes(b));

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
  });

  it('spells every name in kebab-case, once', () => {
    expectNames(Object.keys(parts), KEBAB, 'parts');
    expectNames(Object.keys(slots), DOTTED, 'slots');
    expectNames(Object.keys(effects), KEBAB, 'effects');
    expectNames(names(section('icons')['names'], 'icons'), KEBAB, 'icons');
    expectNames(names(section('icons')['contexts'], 'icon contexts'), KEBAB, 'icon contexts');
    expectNames(Object.keys(anchors), DOTTED, 'anchors');
    expectNames(Object.keys(artSlots), DOTTED, 'art');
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
    // --x- belongs to a theme's own tokens.
    const prefix = text(section('custom_tokens')['css_prefix'], 'css_prefix');
    expect(variables.filter((variable) => variable.startsWith(prefix))).toEqual([]);

    const iconNames = names(section('icons')['names'], 'icons');
    expect([...iconNames].sort()).toEqual(iconNames);
    for (const [alias, name] of Object.entries(record(section('aliases')['icons'], 'aliases.icons'))) {
      expect(iconNames, alias).toContain(name);
      expect(iconNames, alias).not.toContain(alias);
    }
  });

  it('writes an alias as the name it stands for: a whole token name, in one group', () => {
    const aliases = section('aliases');
    expect(Object.keys(record(aliases['names'], 'aliases.names'))).toEqual(['tokens', 'parts', 'slots', 'icons']);
    for (const [from, to] of Object.entries(record(aliases['tokens'], 'aliases.tokens'))) {
      const [group = '', key = ''] = text(to, from).split('.');
      expect(from.split('.'), from).toHaveLength(2);
      expect(from.split('.')[0], from).toBe(group);
      expect(record(tokens[group], from)[key], from).toBeDefined();
      expect(record(tokens[group], from)[from.split('.')[1] ?? ''], from).toBeUndefined();
    }
    for (const [map, current] of [['parts', parts], ['slots', slots]] as const) {
      for (const [from, to] of Object.entries(record(aliases[map], `aliases.${map}`))) {
        expect(current[text(to, from)], from).toBeDefined();
        expect(current[from], from).toBeUndefined();
      }
    }
  });

  it("holds one pattern for a pack's own names", () => {
    const valueTypes = section('value_types');
    const { pattern, max_bytes: maxBytes } = record(section('naming')['pack_names'], 'pack_names');
    const written = [
      record(section('custom_tokens')['name'], 'custom token'),
      record(record(record(valueTypes['color'], 'color')['reference'], 'reference')['name'], 'reference'),
      record(valueTypes['asset'], 'asset'),
      record(valueTypes['vector'], 'vector'),
      record(record(section('assets')['vectors'], 'vectors')['id'], 'drawing'),
      record(valueTypes['sprite'], 'sprite'),
      record(record(section('assets')['sprite'], 'sprite')['id'], 'sprite id'),
    ];
    for (const name of written) {
      expect(name['pattern']).toBe(pattern);
      expect(name['max_bytes']).toBe(maxBytes);
    }
  });

  it('gives the pack id and the texts of the manifest the caps of the wire', () => {
    // CONTRACT-02 ruling: an underscore is allowed (ink_2), 2 to 40 characters.
    const packId = record(section('naming')['pack_id'], 'pack_id');
    const grammar = new RegExp(text(packId['pattern'], 'pack_id.pattern'));
    const devices = new RegExp(text(packId['device_names'], 'pack_id.device_names'));
    for (const id of ['kiln', 'ink_2', 'bored', 'galley', 'faceplate', 'bitfire', 'ab', 'a'.repeat(40)]) {
      expect(grammar.test(id) && !devices.test(id), id).toBe(true);
    }
    for (const id of ['a', 'a'.repeat(41), '2ink', 'Ink', 'ink.2', '-ink']) expect(grammar.test(id), id).toBe(false);
    for (const id of ['con', 'nul', 'com1', 'lpt9']) expect(grammar.test(id) && devices.test(id), id).toBe(true);
    // The reserved ids are well formed, so they are refused as reserved, not as malformed.
    for (const id of names(contract['reserved_ids'], 'reserved ids')) expect(grammar.test(id), id).toBe(true);
    const rust = (file: string, pattern: RegExp): string =>
      pattern.exec(readFileSync(join(ROOT, 'crates', 'flow-contracts', 'src', file), 'utf8'))?.[1] ?? '';
    expect(packId['pattern']).toBe(rust('themes.rs', /THEME_PACK_ID_PATTERN: &str = "([^"]+)"/));

    const manifest = section('manifest');
    const texts = record(manifest['texts'], 'manifest.texts');
    expect(String(texts['max_chars'])).toBe(rust('extensions.rs', /PACK_MANIFEST_TEXT_MAX_CHARS: usize = (\d+)/));
    expect(record(manifest['description'], 'description')['max_chars']).toBe(500);
    expect(names(texts['fields'], 'texts.fields')).not.toContain('description');
    const limits = record(section('assets')['limits'], 'limits');
    expect(text(limits['pack_bytes_note'], 'pack_bytes_note')).toContain('every file of the pack');
  });

  it('describes every part with names the contract knows', () => {
    const vocabularies: Readonly<Record<string, readonly string[]>> = { states, statuses, tones };
    const display = record(tokens['text'], 'text')['display-1'];
    const { min: smallest, max: largest } = record(display, 'display-1');
    for (const [name, value] of Object.entries(parts)) {
      const part = record(value, name);
      for (const facet of FACETS) {
        const found = names(part[facet], `${name}.${facet}`);
        expectNames(found, KEBAB, `${name}.${facet}`);
        for (const item of found) expect(vocabularies[facet] ?? found, `${name}.${facet}`).toContain(item);
      }
      const partFlags = flagsOf(name);
      for (const flag of partFlags) expect(flags, name).toContain(flag);
      // `only` narrows a flag the part has to facet values the part has.
      for (const [flag, narrowing] of Object.entries(record(part['only'] ?? {}, `${name}.only`))) {
        expect(partFlags, `${name}.only`).toContain(flag);
        for (const [facet, allowed] of Object.entries(record(narrowing, `${name}.only.${flag}`))) {
          const plural = facet === 'status' ? 'statuses' : `${facet}s`;
          for (const item of names(allowed, name)) expect(names(part[plural], name), `${name}.only`).toContain(item);
        }
      }
      // A display part has a ceiling of its own, inside the bounds of the display steps.
      expect(part['display_max'] !== undefined, `${name}.display_max`).toBe(partFlags.includes('display'));
      if (part['display_max'] !== undefined) {
        expect(part['display_max'], name).toBeGreaterThanOrEqual(Number(smallest));
        expect(part['display_max'], name).toBeLessThanOrEqual(Number(largest));
        expect(THEME_PART_DISPLAY_MAX).toHaveProperty(name, part['display_max']);
      }
    }
    // The parts §B names, beside the spec's.
    for (const name of [
      'context-bar', 'dock', 'rail', 'command-line', 'hero', 'hero-value', 'stat-value', 'session-tile', 'meter',
      'meter-numeral', 'segments', 'status-glyph', 'question-title', 'answer-key', 'annotation', 'edge-label',
      'kv-row', 'legend',
      // v1.1: the hero's lines, the tile title, the switch and the gauge.
      'hero-numeral', 'hero-word', 'hero-line', 'session-tile-title', 'switch', 'switch-thumb', 'meter-zone',
      'meter-needle', 'meter-scale', 'meter-note', 'meter-unit',
      // v1.2: what the overlay primitives draw (PARTS-04).
      'command', 'command-input', 'menu-label', 'dialog-header', 'resize-handle',
    ]) {
      expect(parts[name], name).toBeDefined();
    }
    // The bar that resizes says its direction as aria-orientation does, like a separator.
    expect(THEME_PART_VARIANTS['resize-handle']).toEqual(THEME_PART_VARIANTS['separator']);
    // An open menu's trigger is a button that says so with aria-expanded.
    expect(names(record(parts['button'], 'button')['states'], 'button')).toContain('open');
    expect(record(section('states')['open'], 'open')['aria']).toEqual(['expanded']);
  });

  it('orders the states that hold together, on parts and on edges', () => {
    // Later lies over earlier: a pressed control is also hovered, a critical meter is also low.
    for (const [under, over] of [['hover', 'active'], ['current', 'attention'], ['attention', 'critical']] as const) {
      expect(states.indexOf(under), `${under} under ${over}`).toBeLessThan(states.indexOf(over));
      expect(states).toContain(under);
    }
    for (const [name, value] of Object.entries(parts)) {
      const own = names(record(value, name)['states'], name);
      if (own.includes('critical')) expect(own, name).toContain('attention');
      expect(own.includes('first'), `${name}: first and last together`).toBe(own.includes('last'));
    }
    expect(names(record(parts['nav-item'], 'nav-item')['states'], 'nav-item')).toContain('attention');
    // The critical zone lies inside the low zone, and the good stretch of a gauge above it.
    const low = record(slots['meter.low-zone'], 'low');
    const critical = record(slots['meter.critical-zone'], 'critical');
    const good = record(slots['meter.good-zone'], 'good');
    expect(Number(critical['default'])).toBeLessThanOrEqual(Number(low['default']));
    expect(Number(critical['max'])).toBeLessThanOrEqual(Number(low['max']));
    expect(Number(good['default'])).toBeGreaterThanOrEqual(Number(low['max']));
    // The order is data: at_most and at_least name another number slot, and the defaults keep it.
    expect([critical['at_most'], good['at_least']]).toEqual(['meter.low-zone', 'meter.low-zone']);
    const order = [
      ['at_most', (a: number, b: number): boolean => a <= b],
      ['at_least', (a: number, b: number): boolean => a >= b],
    ] as const;
    for (const [name, value] of Object.entries(slots)) {
      const slot = record(value, name);
      for (const [key, holds] of order) {
        if (slot[key] === undefined) continue;
        const other = record(slots[text(slot[key], `${name}.${key}`)], `${name}.${key}`);
        expect(other['values'], `${name}.${key}`).toBeUndefined();
        expect(holds(Number(slot['default']), Number(other['default'])), `${name}.${key}`).toBe(true);
      }
    }
    expect(record(parts['meter-zone'], 'meter-zone')['kinds']).toEqual(['low', 'critical', 'good']);
    // galley rings its lowest numeral, set at 128 px.
    expect(flagsOf('meter-numeral')).toContain('markable');
    expect(THEME_PART_DISPLAY_MAX['meter-numeral']).toBe(128);

    const graph = section('graph');
    const kinds = names(graph['edge_kinds'], 'edge_kinds');
    const edgeStates = names(graph['edge_states'], 'edge_states');
    expectNames(kinds, KEBAB, 'edge kinds');
    expect(Object.keys(record(graph['edge_kinds_note'], 'edge_kinds_note'))).toEqual(kinds);
    expect(record(parts['edge-label'], 'edge-label')['kinds']).toEqual(kinds);
    expect([...names(graph['edge_state_order'], 'edge_state_order')].sort()).toEqual([...edgeStates].sort());
    expect(THEME_EDGE_STATE_ORDER).toEqual(graph['edge_state_order']);
    // A running edge keeps its color whether or not the person has picked it.
    expect(THEME_EDGE_STATE_ORDER.indexOf('selected')).toBeLessThan(THEME_EDGE_STATE_ORDER.indexOf('running'));
    for (const kind of Object.values(THEME_HOST_EDGES)) expect(kinds).toContain(kind);

    // The step order line is a kind a theme paints, in the states the host has for it on each canvas.
    const stepOrder = record(graph['step_order'], 'step_order');
    expect(stepOrder['kind']).toBe('step-order');
    expect(kinds).toContain(stepOrder['kind']);
    expect(THEME_STEP_ORDER_STATES).toEqual(stepOrder['states']);
    for (const given of Object.values(THEME_STEP_ORDER_STATES)) {
      for (const state of given) expect(edgeStates).toContain(state);
    }
    expect(THEME_STEP_ORDER_STATES['flow-editor']).toEqual(['idle', 'hover']);
    expect(THEME_STEP_ORDER_STATES['session-graph']).toEqual(['idle', 'ran', 'running', 'failed', 'selected']);
    expect(THEME_HOST_EDGES).toEqual({ anchor: 'step-order' });
    // The branch taken when no condition holds has a paint of its own (today: the warning color).
    expect(kinds).toContain(record(graph['conditional_default'], 'conditional_default')['kind']);
    // One entry holds for every kind, and no kind takes its name.
    expect(THEME_EDGE_ALL).toBe(record(graph['edge_all'], 'edge_all')['key']);
    expect(kinds).not.toContain(THEME_EDGE_ALL);
    // An arrowhead is a shape in the color of the line, or the same shapes with a color of its own.
    const arrow = record(record(record(record(graph['edge'], 'edge')['paint'], 'paint')['arrow'], 'arrow')['forms'], 'forms');
    const colored = record(record(arrow['colored'], 'colored')['fields'], 'fields');
    expect(record(colored['shape'], 'shape')['values']).toEqual(record(arrow['shape'], 'shape')['values']);
    expect(record(colored['color'], 'color')['left_out']).toBe('The color of the line.');
  });

  it('has every effect, property and token name flags that one part carries together', () => {
    const needed = (value: unknown): readonly string[] => [
      ...names(collect(value, 'flag'), 'flag'),
      ...collect(value, 'value_flags').flatMap((map) => names(Object.values(record(map, 'value_flags')), 'value_flags')),
    ];
    for (const [name, value] of Object.entries(effects)) {
      const effect = record(value, name);
      const flag = text(effect['flag'], name);
      expect(flags, name).toContain(flag);
      expect(THEME_EFFECT_FLAGS).toHaveProperty(name, flag);
      // A kind or a field with a flag of its own can be set only where the effect can.
      for (const inner of needed(effect)) expect(together(flag, inner), `${name}: ${flag} with ${inner}`).toBe(true);
      for (const state of [...names(effect['states'], name), ...names(collect(effect, 'or_state'), name)]) {
        expect(states, name).toContain(state);
      }
      for (const part of names(effect['parts'], name)) expect(flagsOf(part), name).toContain(flag);
      // or_state opens the effect to the parts it names only, each in that state.
      if (effect['or_state'] === undefined) continue;
      const listed = names(effect['or_state_parts'], `${name}.or_state_parts`);
      expect(listed.length, name).toBeGreaterThan(0);
      for (const part of listed) {
        expect(names(record(parts[part], part)['states'], part), `${name}: ${part}`).toContain(effect['or_state']);
      }
    }
    // Only a card in the hand tilts (galley, ink, ink_2): not a row being reordered, not a resize bar being held.
    expect(record(effects['tilt'], 'tilt')['or_state_parts']).toEqual(['card', 'board-card', 'node-card']);
    for (const [name, value] of Object.entries(record(section('part_style')['properties'], 'properties'))) {
      const outer = record(value, name)['flag'];
      for (const inner of needed(value)) {
        expect(flags, name).toContain(inner);
        expect(together(typeof outer === 'string' ? outer : inner, inner), `${name}: ${inner}`).toBe(true);
      }
    }
    // A text step with a flag is picked by text.size, which needs text.
    for (const flag of needed(tokens)) expect(together('text', flag), `tokens: text with ${flag}`).toBe(true);
    // A mark's `when` names a state, a run status or a tone.
    for (const maps of collect(effects, 'maps')) {
      for (const target of Object.values(record(maps, 'maps'))) {
        const { state, status, tone } = record(target, 'maps');
        expect([...states, ...statuses, ...tones]).toContain(state ?? status ?? tone);
      }
    }
    // Tape is set on a label, and the labels of the flow canvas take it.
    expect(record(effects['tape'], 'tape')['flag']).toBe('label');
    for (const part of ['step-title', 'edge-label', 'badge', 'board-column-title', 'session-tile-title', 'meter-note']) {
      expect(flagsOf(part), part).toContain('label');
    }
    // The tape face is 23 px: under the display steps, so a title on tape takes the note step.
    const { min: noteMin, max: noteMax } = record(record(tokens['text'], 'text')['note'], 'note');
    expect(Number(noteMin)).toBeLessThanOrEqual(23);
    expect(Number(noteMax)).toBeGreaterThanOrEqual(23);
    for (const part of ['step-title', 'board-column-title', 'session-tile-title']) {
      expect(flagsOf(part), part).toContain('note_text');
    }
    // Today's section headings and card titles are 14 px, galley's are 48 px: a heading step reaches both.
    for (const step of ['heading-1', 'heading-2', 'heading-3']) {
      const { min, max } = record(record(tokens['text'], 'text')[step], step);
      expect(Number(min), step).toBeLessThanOrEqual(14);
      expect(Number(max), step).toBeGreaterThanOrEqual(48);
    }
    // galley's page titles are 124 px, its numerals 128 px with a 60 px unit, its question 124 px.
    for (const [part, size] of [['page-title', 124], ['meter-numeral', 128], ['meter-unit', 60], ['question-title', 124]] as const) {
      expect(THEME_PART_DISPLAY_MAX[part], part).toBeGreaterThanOrEqual(size);
    }
    // D-098: a theme does not change the size of a Step, so its title stays inside the 54 px header.
    expect(THEME_PART_DISPLAY_MAX['step-title']).toBe(54);
    // The unit is read with its number and is never ringed apart from it.
    expect(flagsOf('meter-unit')).not.toContain('markable');
    expect(record(parts['meter-unit'], 'meter-unit')['states']).toEqual(record(parts['meter-numeral'], 'meter-numeral')['states']);
  });

  it('leaves no field of an effect without a value when it is left out', () => {
    // base draws no effect, so nothing is inherited: a default, required, or what leaving it out means.
    const open: string[] = [];
    for (const place of ['effects', 'graph']) {
      everyRecord(contract[place], (node, _holder, key) => {
        if (!isRecord(node['fields'])) return;
        const oneOf = names(node['exactly_one_of'], key);
        for (const [name, value] of Object.entries(node['fields'])) {
          const field = record(value, name);
          const settled =
            field['default'] !== undefined ||
            field['required'] === true ||
            typeof field['left_out'] === 'string' ||
            field['only_with'] !== undefined ||
            oneOf.includes(name);
          if (!settled) open.push(`${place} ${key}.${name}`);
        }
      });
    }
    expect(open).toEqual([]);
    // A field read only with a sibling value is required there unless it has a default or says left_out.
    // The four that stay required: the drawing and the tile of a vector pattern, on a part and on the canvas.
    const stillRequired: string[] = [];
    everyRecord(contract, (node, _holder, key) => {
      if (!isRecord(node['only_with'])) return;
      if (node['default'] === undefined && typeof node['left_out'] !== 'string') stillRequired.push(key);
    });
    expect(stillRequired.sort()).toEqual(['tile', 'tile', 'vector', 'vector']);
    for (const [name, value] of Object.entries(effects)) {
      const single = record(value, name)['value'];
      if (single === undefined) continue;
      const { default: initial, required } = record(single, name);
      expect(initial !== undefined || required === true, `${name}.value`).toBe(true);
    }
    for (const place of ['tokens', 'part_style', 'graph', 'terminal', 'slots', 'effects']) {
      expect(typeof section('defaults')[place], `defaults.${place}`).toBe('string');
    }
  });

  it('types every value with a known type, with bounds the right way round', () => {
    const types = Object.keys(section('value_types'));
    for (const place of ['value_types', 'tokens', 'part_style', 'effects', 'slots', 'icons', 'assets', 'graph', 'terminal']) {
      for (const type of collect(contract[place], 'type')) expect(types, place).toContain(type);
    }
    everyRecord(contract, (node, holder, key) => {
      const { min, max, default: initial, only_with: onlyWith } = node;
      if (typeof min === 'number' && typeof max === 'number') {
        expect(min, key).toBeLessThan(max);
        if (typeof initial === 'number') {
          expect(initial, key).toBeGreaterThanOrEqual(min);
          expect(initial, key).toBeLessThanOrEqual(max);
        }
      }
      // only_with names a sibling field and values that field takes. (The descriptor only describes the key.)
      for (const [sibling, allowed] of Object.entries(isRecord(onlyWith) ? onlyWith : {})) {
        const values = list(record(record(holder, key)[sibling], sibling)['values'], sibling);
        for (const value of list(allowed, key)) expect(values, `${key}.only_with.${sibling}`).toContain(value);
      }
    });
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
    // A control never shrinks under its floor at Compact, and the floor is under every control height.
    const { min_scaled_px: floor } = record(section('token_groups')['control'], 'control');
    for (const token of Object.values(record(tokens['control'], 'control'))) {
      expect(floor).toBeLessThanOrEqual(Number(record(token, 'control')['min']));
    }
    // A circle takes no size.
    const radial = record(record(record(section('value_types')['gradient'], 'gradient')['kinds'], 'kinds')['radial'], 'radial');
    expect(record(radial['size'], 'size')['only_with']).toEqual({ shape: ['ellipse'] });
  });

  it('tells the run statuses apart by glyph or label, not by color', () => {
    // D-100 as ruled: two statuses may share a color.
    const rule = section('status_rule');
    expect(rule['color_may_repeat']).toBe(true);
    expect(rule['distinct_by']).toEqual(['glyph', 'label']);
    const glyph = record(rule['glyph'], 'glyph');
    const glyphPart = record(parts[text(glyph['part'], 'glyph.part')], 'glyph part');
    expect(glyphPart['statuses']).toEqual(statuses);
    expect(glyphPart['variants']).toEqual(record(slots[text(glyph['slot'], 'glyph.slot')], 'glyph slot')['values']);
    expect(slots[text(record(rule['label'], 'label')['slot'], 'label.slot')]).toBeDefined();

    // The fold is for paint: each status is named after one of its own shapes, and no shape is lost.
    const shapes = Object.entries(section('statuses')).flatMap(([name, value]) => {
      const own = names(record(value, name)['shapes'], name);
      expect(own, name).toContain(name);
      expect(colorTokens).toContain(record(value, name)['token']);
      return own;
    });
    expect([...shapes].sort()).toEqual(['blocked', 'done', 'failed', 'idle', 'running', 'skipped', 'stuck', 'waiting']);
    expect(THEME_STATUSES).toEqual(['idle', 'running', 'blocked', 'done', 'failed']);
  });

  it('keeps the readability pairs on tokens and parts that exist, each on a floor', () => {
    const floors = Object.entries(section('contrast_floors')).filter(([, value]) => typeof value === 'number');
    const pairs = list(contract['contrast_pairs'], 'contrast_pairs').map((pair) => record(pair, 'pair'));
    // The 15 pairs of themeTokens.test.ts come first, in its order. Text on the canvas has its own token.
    for (const pair of pairs.slice(0, 15)) expect(Object.keys(pair)).toEqual(['text', 'surface', 'floor']);
    expect(pairs[1]).toEqual({ text: 'canvas-foreground', surface: 'canvas', floor: 'text' });
    // Then secondary text on the canvas, which has its own token too.
    expect(pairs[15]).toEqual({ text: 'canvas-muted-foreground', surface: 'canvas', floor: 'text' });

    const used = new Set<string>();
    const seen: string[] = [];
    for (const pair of pairs) {
      expect(colorTokens).toContain(pair['text'] ?? pair['signal']);
      expect(colorTokens).toContain(pair['surface']);
      expect(pair['floor']).toBe(pair['signal'] === undefined ? 'text' : 'signal');
      used.add(text(pair['floor'], 'floor'));
      if (pair['display_floor'] !== undefined) used.add(text(pair['display_floor'], 'display_floor'));
      if (pair['part'] === undefined) continue;
      const name = text(pair['part'], 'pair.part');
      expect(flagsOf(name), name).toContain('text');
      expect(pair['display_floor'] !== undefined, name).toBe(flagsOf(name).includes('display'));
      seen.push(name);
    }
    expectNames(seen, KEBAB, 'part pairs');
    // Every floor is the floor of some pair, and no pair names a floor that is not there.
    expect([...used].sort()).toEqual(floors.map(([name]) => name).sort());

    // Each status color and the focus ring is a signal on the three surfaces it is drawn on.
    const signals = [...Object.values(section('statuses')).map((status) => record(status, 'status')['token']), 'ring'];
    for (const signal of signals) {
      for (const surface of ['background', 'card', 'popover']) {
        expect(pairs, `${text(signal, 'signal')} on ${surface}`).toContainEqual({ signal, surface, floor: 'signal' });
      }
    }
    expect(pairs).toContainEqual({ text: 'term-foreground', surface: 'term-background', floor: 'text' });

    const avatars = section('avatars');
    for (const token of [...names(avatars['colors'], 'avatars'), avatars['foreground']]) {
      expect(colorTokens).toContain(token);
    }
    const backdrop = record(section('assets')['backdrop'], 'backdrop');
    for (const surface of Object.values(record(backdrop['surfaces'], 'surfaces'))) {
      expect(colorTokens).toContain(surface);
    }
    // What keeps text readable over a backdrop is set per mode: kiln's smoke passes to 0.82 in light, 0.52 in dark.
    expect(typeof section('descriptor')['per_mode']).toBe('string');
    for (const field of ['opacity', 'dim']) {
      expect(record(record(backdrop['fields'], 'fields')[field], field)['per_mode'], field).toBe(true);
    }
  });

  it('keeps the advisories apart from the pairs that refuse', () => {
    const advisories = section('contrast_advisories');
    expect(text(advisories['rule'], 'rule')).toContain('never refuses');
    const pairs = list(contract['contrast_pairs'], 'contrast_pairs');
    const advised = list(advisories['pairs'], 'advisories').map((pair) => record(pair, 'advisory'));
    for (const pair of advised) {
      const isText = pair['text'] !== undefined;
      expect(Object.keys(pair)).toEqual([isText ? 'text' : 'signal', 'surface', 'floor']);
      expect(colorTokens).toContain(pair['text'] ?? pair['signal']);
      expect(colorTokens).toContain(pair['surface']);
      expect(pair['floor']).toBe(isText ? 'text' : 'signal');
      // One pair is never both: a warning here, a refusal there.
      expect(pairs).not.toContainEqual(pair);
    }
    // The status words: refused under the signal floor, the floor of their status color, and advised
    // under the text floor, on the three surfaces a status is drawn on (contract 1.3).
    const wordStatuses = ['idle', 'running', 'success', 'warning', 'error', 'accent'];
    expect(advised.filter((pair) => pair['text'] !== undefined)).toHaveLength(wordStatuses.length * 3);
    for (const status of wordStatuses) {
      const word = `status-${status}-text`;
      expect(colorTokens).toContain(word);
      for (const surface of ['background', 'card', 'popover']) {
        expect(advised).toContainEqual({ text: word, surface, floor: 'text' });
        expect(pairs).toContainEqual({ signal: word, surface, floor: 'signal' });
      }
    }
    expect(text(advisories['status_text'], 'status_text')).toContain('signal floor');
    // The terminal's own colors (orchestrator ruling): all sixteen, on its background.
    const ansi = colorTokens.filter((token) => token.startsWith('term-ansi-'));
    expect(ansi).toHaveLength(16);
    for (const signal of ansi) expect(advised).toContainEqual({ signal, surface: 'term-background', floor: 'signal' });
    // Every edge color on the canvas, and an edge as it is drawn: at its opacity, over the canvas.
    for (const signal of colorTokens.filter((token) => token.startsWith('edge-'))) {
      expect(advised).toContainEqual({ signal, surface: 'canvas', floor: 'signal' });
    }
    const drawn = record(advisories['edges'], 'advisories.edges');
    expect(drawn['surface']).toBe('canvas');
    expect(text(drawn['rule'], 'edges.rule')).toContain('opacity');
  });

  it('lists protected files that exist, each with a known level', () => {
    const levels = Object.keys(record(section('protected')['levels'], 'levels'));
    expect(levels).toEqual(['locked', 'guarded']);
    const surfaces = list(section('protected')['surfaces'], 'surfaces').map((surface) => record(surface, 'surface'));
    expectNames(surfaces.map((surface) => text(surface['surface'], 'surface')), KEBAB, 'protected surfaces');
    const byFile = new Map<string, string>();
    for (const surface of surfaces) {
      const level = text(surface['level'], 'level');
      expect(levels).toContain(level);
      for (const file of names(surface['files'], 'files')) {
        const existing = byFile.get(file);
        if (existing !== undefined) expect(existing).toBe(level);
        byFile.set(file, level);
      }
    }
    const files = [...byFile.keys()];
    expect(files.length).toBeGreaterThan(0);
    expect(files.filter((file) => !existsSync(join(ROOT, file)))).toEqual([]);
    expect(Object.keys(THEME_PROTECTED_FILES)).toEqual(files);
  });

  it('keeps what reaches a guarded surface as data', () => {
    // D-099 as decided: colors and radius, and nothing else until this section lists it.
    expect(guarded).toMatchObject({
      token_groups: ['color', 'radius'], slots: [], anchors: [], art: [], fonts: [], effects: [], part_styles: false,
    });
    expect(THEME_GUARDED_TOKEN_GROUPS).toEqual(guarded['token_groups']);
    for (const group of names(guarded['token_groups'], 'token_groups')) expect(Object.keys(tokens)).toContain(group);
    for (const effect of names(guarded['effects'], 'effects')) expect(Object.keys(effects)).toContain(effect);
    for (const role of names(guarded['fonts'], 'fonts')) expect(Object.keys(record(tokens['font'], 'font'))).toContain(role);

    const guardedSurfaces = list(section('protected')['surfaces'], 'surfaces')
      .map((surface) => record(surface, 'surface'))
      .filter((surface) => surface['level'] === 'guarded')
      .map((surface) => surface['surface']);
    // Whatever is drawn inside a guarded surface names it and carries the mark; the lists only pick among those.
    const marked = (items: Json, allowed: unknown, what: string): readonly string[] => {
      const found = Object.entries(items).filter(([name, value]) => {
        const { surface, guarded: mark } = record(value, name);
        if (surface !== undefined) expect(guardedSurfaces, `${what} ${name}`).toContain(surface);
        expect(mark === true, `${what} ${name}`).toBe(surface !== undefined);
        return mark === true;
      });
      for (const name of names(allowed, what)) expect(found.map(([key]) => key), what).toContain(name);
      return found.map(([name]) => name);
    };
    expect(marked(slots, guarded['slots'], 'slot')).toEqual(['question.layout', 'question.art', 'stop.model']);
    expect(marked(anchors, guarded['anchors'], 'anchor')).toEqual(['question.recommended']);
    expect(marked(artSlots, guarded['art'], 'art')).toEqual(['question.art']);
    expect(THEME_GUARDED_SURFACE_SLOTS).toEqual(['question.layout', 'question.art', 'stop.model']);
    expect(THEME_GUARDED_SURFACE_ANCHORS).toEqual(['question.recommended']);
    for (const [name, value] of Object.entries(parts)) {
      const { surface } = record(value, name);
      expect(surface !== undefined, name).toBe(flagsOf(name).includes('protected'));
      if (surface !== undefined) expect(guardedSurfaces, name).toContain(surface);
    }
    // One place says what a protected surface takes; no effect says it again.
    expect(collect(effects, 'never_in')).toEqual([]);
  });

  it('holds as data the rules a pack reader would otherwise read from prose', () => {
    // How each touch is found: the same ten names, each with at least one term of a known kind.
    const touches = section('touches');
    const foundBy = record(touches['found_by'], 'found_by');
    const terms = Object.keys(record(foundBy['terms'], 'found_by.terms'));
    const tests = record(foundBy['tests'], 'found_by.tests');
    expect(Object.keys(tests)).toEqual(Object.keys(record(touches['names'], 'touches.names')));
    expect(Object.keys(tests)).toEqual([...THEME_TOUCHES]);
    const sections = Object.keys(record(section('theme_file')['sections'], 'theme_file.sections'));
    const assetKinds = Object.keys(record(section('assets')['kinds'], 'assets.kinds'));
    for (const [touch, value] of Object.entries(tests)) {
      const found = list(value, touch).map((term) => record(term, touch));
      expect(found.length, touch).toBeGreaterThan(0);
      for (const term of found) {
        const kind = Object.keys(term).filter((key) => key !== 'except');
        expect(kind, touch).toHaveLength(1);
        expect(terms, touch).toContain(kind[0]);
        if (term['theme'] !== undefined) {
          const pointer = text(term['theme'], touch);
          expect(sections, touch).toContain(pointer.split('/')[1]);
          for (const except of names(term['except'], touch)) expect(except.split('/')[1], touch).toBe(pointer.split('/')[1]);
        }
        if (term['asset_kind'] !== undefined) expect(assetKinds, touch).toContain(term['asset_kind']);
      }
    }
    // Annotations that name their anchors are layout, as the slot that turns them on is.
    expect(tests['layout']).toContainEqual({ theme: '/annotations/anchors' });

    // A font role left out follows another, as sync-builtin-theme.mjs writes base (FOLLOWS_SANS).
    const fonts = record(tokens['font'], 'font');
    const follows = Object.entries(fonts).flatMap(([role, value]) => {
      const to = record(value, role)['follows'];
      if (to !== undefined) expect(fonts[text(to, role)], role).toBeDefined();
      return to === undefined ? [] : [`${role}>${text(to, role)}`];
    });
    expect(follows).toEqual(['heading>sans', 'display>sans', 'note>sans']);
    const script = readFileSync(join(ROOT, 'scripts', 'sync-builtin-theme.mjs'), 'utf8');
    expect(/FOLLOWS_SANS = new Set\(\[([^\]]*)\]\)/.exec(script)?.[1]?.replaceAll(/['\s]/g, '')).toBe('heading,display,note');
    const terminalFont = record(record(section('terminal')['fields'], 'terminal.fields')['font'], 'terminal.font');
    expect(fonts[text(terminalFont['follows'], 'terminal.font')]).toBeDefined();
    // follows holds only while base leaves the followers out: base sets none of them, and no terminal font.
    const base = record(JSON.parse(source('definitions', 'themes', 'base', 'theme.json')), 'base');
    const followers = Object.keys(fonts).filter((role) => record(fonts[role], role)['follows'] !== undefined);
    for (const [block, value] of Object.entries(record(base['tokens'], 'base.tokens'))) {
      const font = record(value, block)['font'];
      for (const role of followers) expect(isRecord(font) ? font[role] : undefined, `${block}.${role}`).toBeUndefined();
    }
    expect(record(base['terminal'] ?? {}, 'base.terminal')['font']).toBeUndefined();

    // A path is held to its cap twice, and an arc to the box as drawn.
    const path = record(section('value_types')['path'], 'path');
    for (const key of ['rule', 'arcs', 'written_back', 'max_bytes_note']) expect(typeof path[key], key).toBe('string');
    // The engine's numbers (crates/flow-engine/src/theme_values.rs): the caps, the slack of an arc, the decimals.
    const values = source('crates', 'flow-engine', 'src', 'theme_values.rs');
    const constant = (name: string): number => {
      const found = new RegExp(`const ${name}: \\w+ = ([0-9_.* ]+);`).exec(values)?.[1];
      if (found === undefined) throw new Error(`theme_values.rs has no ${name}`);
      return found.split('*').reduce((product, factor) => product * Number(factor.trim().replaceAll('_', '')), 1);
    };
    expect(path['max_bytes']).toBe(constant('MAX_PATH_BYTES'));
    expect(path['arc_slack']).toBe(constant('SLACK'));
    expect(10 ** Number(record(section('value_types')['number'], 'number')['decimals'])).toBe(constant('SCALE'));
    expect(section('value_rules')['max_bytes']).toBe(constant('MAX_VALUE_BYTES'));
  });

  it('reads art, sprites and sounds from theme.json in forms the slots take', () => {
    const assets = section('assets');
    const sections = record(section('theme_file')['sections'], 'theme_file.sections');
    for (const [key, value] of Object.entries(sections)) expect(() => at(text(record(value, key)['described'], key))).not.toThrow();
    const art = record(assets['art'], 'art');
    const forms = record(art['forms'], 'art.forms');
    const takes = new Set(Object.values(artSlots).flatMap((slot) => names(record(slot, 'art slot')['takes'], 'takes')));
    expect(Object.keys(forms).sort()).toEqual([...takes].sort());
    const keys = Object.values(forms).map((form) => text(record(form, 'form')['key'], 'form.key'));
    expect(keys).toEqual(['image', 'vector', 'sprite']);
    const picture = record(forms['picture'], 'picture');
    // A picture is the fields of picture, its image first; on a backdrop slot those of backdrop as well.
    const fieldsOf = (key: string): readonly string[] =>
      Object.keys(record(at(text(picture[key], key))['fields'], `${key}.fields`));
    expect(fieldsOf('fields_of')[0]).toBe(picture['key']);
    expect(fieldsOf('backdrop_fields_of').filter((field) => fieldsOf('fields_of').includes(field))).toEqual([]);
    // The key that names a form is a field of that form.
    for (const [name, value] of Object.entries(forms)) {
      const form = record(value, name);
      if (form['fields'] !== undefined) expect(record(form['fields'], name)[text(form['key'], name)], name).toBeDefined();
    }
    // An art the core cannot read: two forms refuse the pack; none, or one the slot does not take, loses the slot only.
    const outcomes = record(art['outcomes'], 'art.outcomes');
    const outcome = (name: string): unknown => record(outcomes[name], name)['outcome'];
    expect(Object.keys(outcomes).map((name) => [name, outcome(name)])).toEqual([
      ['two_forms', 'refused'], ['no_form', 'ignored'], ['form_not_taken', 'ignored'],
    ]);
    const themes = source('crates', 'flow-contracts', 'src', 'themes.rs');
    const block = (head: string): string => themes.slice(themes.indexOf(head), themes.indexOf('\n}\n', themes.indexOf(head)));
    const refusals = [...block('pub enum ThemePackRefusal {').matchAll(/^ {4}([A-Z]\w+)\b/gm)].map(([, variant = '']) =>
      variant.replaceAll(/[A-Z]/g, (letter, index: number) => `${index > 0 ? '_' : ''}${letter.toLowerCase()}`));
    const reported = [...block('pub struct ThemePackReport {').matchAll(/^ {4}pub (\w+):/gm)].map(([, field = '']) => field);
    expect(refusals).toContain('invalid_value');
    for (const name of Object.keys(outcomes)) {
      const { code, reported_in: reportedIn } = record(outcomes[name], name);
      if (outcome(name) === 'refused') expect(refusals, name).toContain(code);
      else expect(reported, name).toContain(reportedIn);
    }
    expect(record(assets['sounds'], 'sounds')['value']).toEqual({ type: 'asset', kind: 'sound' });
    // The asset slots stay a list of slots: what fills them is described beside them, not inside.
    for (const [name, slot] of Object.entries(artSlots)) expect(Array.isArray(record(slot, name)['takes']), name).toBe(true);
  });

  it('marks the destructive confirmation where Dialog renders it', () => {
    // AlertDialogContent is DialogContent with role alertdialog: Dialog.tsx holds the <Protected>.
    const destructive = list(section('protected')['surfaces'], 'surfaces')
      .map((surface) => record(surface, 'surface'))
      .find((surface) => surface['surface'] === 'destructive-confirmation');
    const files = names(destructive?.['files'], 'destructive-confirmation');
    expect(files).toContain('packages/ui/src/overlays/Dialog.tsx');
    expect(files).not.toContain('packages/ui/src/ShadcnOverlays.tsx');
    const dialog = readFileSync(join(ROOT, 'packages', 'ui', 'src', 'overlays', 'Dialog.tsx'), 'utf8');
    expect(dialog).toMatch(/<Protected level="guarded"/);
  });

  it('names fifteen annotation anchors and the slots a voice sets', () => {
    expect(THEME_ANNOTATION_ANCHORS).toHaveLength(15);
    for (const [slot, value] of Object.entries(record(section('voice')['slots'], 'voice.slots'))) {
      expect(Object.keys(record(value, slot))).toEqual(list(record(slots[slot], slot)['values'], slot));
    }
    // Every voice of the hero fills its two lines, from the keys it lists.
    const hero = record(section('voice')['hero'], 'voice.hero');
    const lines = Object.keys(record(hero['lines'], 'lines'));
    for (const [name, value] of Object.entries(record(record(section('voice')['slots'], 'slots')['voice.hero'], 'hero'))) {
      const spoken = record(record(value, name)['lines'], `${name}.lines`);
      expect(Object.keys(spoken), name).toEqual(lines);
      expect(Object.values(spoken).flat(), name).toEqual(record(value, name)['keys']);
    }
    for (const place of [...Object.values(record(hero['lines'], 'lines')), ...Object.values(record(hero['marks'], 'marks'))]) {
      expect(flagsOf(text(record(place, 'hero')['part'], 'hero part'))).toContain('text');
    }
    // A number or a word is set apart in the first line only: the second line keeps one size.
    expect(hero['marked_lines']).toEqual(['first']);
    for (const line of names(hero['marked_lines'], 'marked_lines')) expect(lines).toContain(line);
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
    // ThemeToggle draws monitor, moon and sun through <Icon>, so no host-drawn icons remain.
    expect(THEME_DRAWN_ICONS).toEqual([]);
    for (const name of THEME_DRAWN_ICONS) expect(THEME_ICON_NAMES).toContain(name);
    // What a manifest's touches may name: the spec's nine and raw_css.
    expect(THEME_TOUCHES).toEqual([
      'tokens', 'fonts', 'icons', 'parts', 'layout', 'graph', 'terminal', 'images', 'sounds', 'raw_css',
    ]);
    expect(THEME_SLOT_DEFAULTS['nav.model']).toBe('dock');
    expect(THEME_SLOT_DEFAULTS['toast.corner']).toBe('bottom-center');
    expect(THEME_SLOT_DEFAULTS['glass.max']).toBe(6);
    expect(THEME_PART_VARIANTS['node-card']).toEqual(['standard', 'banner']);
    expect(THEME_TOKEN_VARS['color.primary']).toBe('--primary');
  });

  it('generates a valid draft 2020-12 JSON Schema covering theme.json and the starter template', () => {
    const schema = record(JSON.parse(source('definitions', 'theme.schema.json')), 'theme.schema.json');
    expect(schema['$schema']).toBe('https://json-schema.org/draft/2020-12/schema');
    const props = record(schema['properties'], 'schema.properties');
    expect(Object.keys(props)).toEqual([
      'tokens', 'parts', 'slots', 'graph', 'terminal', 'art', 'sprites', 'annotations', 'sounds',
    ]);
    expect(Object.keys(record(record(props['parts'], 'schema.parts')['properties'], 'parts.props'))).toEqual(Object.keys(parts));
    expect(Object.keys(record(record(props['slots'], 'schema.slots')['properties'], 'slots.props'))).toEqual(Object.keys(slots));
    expect(Object.keys(record(record(props['art'], 'schema.art')['properties'], 'art.props'))).toEqual(Object.keys(artSlots));

    const defs = record(schema['$defs'], 'schema.$defs');
    const styleProps = record(record(defs['style-block'], 'style-block')['properties'], 'style-block.properties');
    const transitionEasing = record(record(record(styleProps['transition'], 'transition')['properties'], 'transition.properties')['easing'], 'easing');
    expect(transitionEasing['anyOf']).toBeDefined();
    expect(transitionEasing['oneOf']).toBeUndefined();
    const decoration = record(styleProps['decoration'], 'decoration');
    expect(Object.keys(record(decoration['properties'], 'decoration.properties'))).toEqual(['before', 'after']);
    expect(decoration['additionalProperties']).toBe(false);
    const graphProps = record(props['graph'], 'schema.graph');
    const bgProps = record(record(record(graphProps['properties'], 'graph.properties')['background'], 'background')['properties'], 'bg.properties');
    const portProps = record(record(record(graphProps['properties'], 'graph.properties')['ports'], 'ports')['properties'], 'port.properties');
    expect(bgProps['transparent']).toBeUndefined();
    expect(portProps['target']).toBeUndefined();
    const tokenColorRe = new RegExp(text(record(defs['token-color'], 'token-color')['pattern'], 'token-color.pattern'));
    expect(tokenColorRe.test('{color.primary} / .5')).toBe(true);
    expect(tokenColorRe.test('{color.primary} / 50%')).toBe(true);
    const colorAnyOf = list(record(defs['color'], 'color')['anyOf'], 'color.anyOf').map((b) => record(b, 'branch'));
    expect(colorAnyOf.some((b) => typeof b['pattern'] === 'string' && new RegExp(b['pattern']).test('oklch(0.6 0.15 45deg / .5)'))).toBe(true);

    // Starter template is a valid token-only copy of kiln with matching manifest touches.
    const templateManifest = record(JSON.parse(source('docs', 'theme-template', 'prometheon-theme.json')), 'template manifest');
    const templateTheme = record(JSON.parse(source('docs', 'theme-template', 'theme.json')), 'template theme');
    expect(templateManifest['schema_version']).toBe(1);
    expect(templateManifest['contract']).toBe(1);
    expect(templateManifest['touches']).toEqual(['tokens', 'fonts']);
    expect(Object.keys(templateTheme)).toEqual(['tokens']);
    const shared = record(record(templateTheme['tokens'], 'tokens')['shared'], 'tokens.shared');
    expect(shared['font-variation']).toBeUndefined();
    const sharedFonts = record(shared['font'], 'tokens.shared.font');
    expect(record(sharedFonts['sans'], 'font.sans')['faces']).toBeUndefined();
    expect(record(sharedFonts['mono'], 'font.mono')['faces']).toBeUndefined();
  });
});
