#!/usr/bin/env node
/**
 * The tools of the theme contract (EPC-025, tasks CONTRACT-01 and CONTRACT-03).
 *
 * `definitions/theme-contract.json` is the one list of what a theme pack may name: tokens,
 * parts, slots, effects, icons, assets. The daemon reads it as data. The UI reads the
 * TypeScript this script writes from it (`packages/contracts/src/themeContract.generated.ts`),
 * so a wrong part, slot or icon name does not compile.
 *
 *   node scripts/export-theme-contract.mjs                       write the TypeScript and JSON Schema
 *   node scripts/export-theme-contract.mjs --check               exit 1 when the TypeScript or JSON Schema
 *                                                                is stale, or the contract is not in its
 *                                                                canonical layout
 *
 * Every mode exits 1, and writes nothing, when the contract holds a name twice in one object.
 *   node scripts/export-theme-contract.mjs --scan-icons          rewrite the contract's icon names from the
 *                                                                `lucide-react` imports of packages/<pkg>/src
 *                                                                and the icons the host draws itself
 *                                                                (`icons.drawn`), then write the TypeScript
 *                                                                and JSON Schema
 *   node scripts/export-theme-contract.mjs --scan-icons --check  exit 1 when the icon names are stale
 *   node scripts/export-theme-contract.mjs --format              rewrite the contract in its canonical layout
 *
 * Plain Node, no dependency. After editing the contract by hand, run `--format` and then the
 * plain command, so the file keeps one layout and the TypeScript follows it.
 */
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = resolve(import.meta.dirname, '..');
export const CONTRACT_PATH = join(ROOT, 'definitions', 'theme-contract.json');
export const GENERATED_PATH = join(ROOT, 'packages', 'contracts', 'src', 'themeContract.generated.ts');
export const SCHEMA_PATH = join(ROOT, 'definitions', 'theme.schema.json');

/** The widest line of the contract file and of the generated TypeScript. */
const WIDTH = 120;

// ---------------------------------------------------------------------------------------------
// The contract's layout: plain JSON, short values on one line, lists of names wrapped.
// ---------------------------------------------------------------------------------------------

const isScalar = (value) => value === null || typeof value !== 'object';

function inline(value) {
  if (Array.isArray(value)) {
    return value.length === 0 ? '[]' : `[${value.map(inline).join(', ')}]`;
  }
  if (!isScalar(value)) {
    const entries = Object.entries(value);
    if (entries.length === 0) return '{}';
    return `{ ${entries.map(([key, item]) => `${JSON.stringify(key)}: ${inline(item)}`).join(', ')} }`;
  }
  return JSON.stringify(value);
}

/** Packs items onto lines of at most `room` characters, joined by `separator`. */
function wrapItems(items, room, separator = ', ') {
  const lines = [];
  let line = '';
  for (const item of items) {
    const next = line === '' ? item : `${line}${separator}${item}`;
    if (line !== '' && next.length > room) {
      lines.push(line);
      line = item;
    } else {
      line = next;
    }
  }
  if (line !== '') lines.push(line);
  return lines;
}

function layout(value, indent, room) {
  const one = inline(value);
  if (isScalar(value) || one.length <= room) return one;
  const pad = ' '.repeat(indent + 2);
  const close = ' '.repeat(indent);
  const inner = WIDTH - indent - 2 - 1; // one column kept for the comma
  if (Array.isArray(value)) {
    const rows = value.every(isScalar)
      ? wrapItems(value.map((item) => JSON.stringify(item)), inner)
      : value.map((item) => layout(item, indent + 2, inner));
    return `[\n${rows.map((row) => pad + row).join(',\n')}\n${close}]`;
  }
  const rows = Object.entries(value).map(([key, item]) => {
    const name = `${JSON.stringify(key)}: `;
    return name + layout(item, indent + 2, inner - name.length);
  });
  return `{\n${rows.map((row) => pad + row).join(',\n')}\n${close}}`;
}

/** The contract as text, in the one layout the file is kept in. */
export function formatContract(contract) {
  return `${layout(contract, 0, 0)}\n`;
}

// ---------------------------------------------------------------------------------------------
// The icon scan: which icons the UI imports from `lucide-react` today.
// ---------------------------------------------------------------------------------------------

/** Plain order by code unit, the same on every machine. */
const byName = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

/** Type-only names of `lucide-react`: not icons. */
const NOT_ICONS = new Set(['LucideIcon', 'LucideProps', 'IconNode', 'Icon', 'createLucideIcon', 'icons']);

/**
 * The contract name of an imported icon: `Trash2` is `trash-2`, `ArrowDownRight` is
 * `arrow-down-right`, `XCircle` is `x-circle`. Lucide's doubled spellings (`ImageIcon`,
 * `LucideImage`) are the icon itself.
 */
export function iconName(identifier) {
  const base = identifier.replace(/^Lucide(?=[A-Z])/, '').replace(/(?<=[a-z0-9])Icon$/, '');
  return base
    .replace(/([A-Z])([A-Z][a-z])/g, '$1-$2')
    .replace(/([a-z0-9])([A-Z])/g, '$1-$2')
    .replace(/([A-Za-z])([0-9])/g, '$1-$2')
    .toLowerCase();
}

/**
 * The names written twice inside one object of a JSON text, as dotted paths. `JSON.parse` keeps
 * only the last of the two, so nothing downstream can see the loss.
 */
export function duplicateKeys(source) {
  const found = [];
  const open = []; // one entry per open object or list: its keys (null for a list) and its path
  let pending = null; // the key just read: the path of the value that follows
  let i = 0;
  while (i < source.length) {
    const ch = source[i];
    if (ch === '"') {
      let end = i + 1;
      while (source[end] !== '"') end += source[end] === '\\' ? 2 : 1;
      const text = source.slice(i + 1, end);
      i = end + 1;
      let next = i;
      while (next < source.length && /\s/.test(source[next])) next += 1;
      const top = open.at(-1);
      if (top !== undefined && top.keys !== null && source[next] === ':') {
        if (top.keys.has(text)) found.push(`${top.path}${text}`);
        top.keys.add(text);
        pending = text;
      }
      continue;
    }
    if (ch === '{' || ch === '[') {
      const parent = open.at(-1)?.path ?? '';
      open.push({ keys: ch === '{' ? new Set() : null, path: pending === null ? parent : `${parent}${pending}.` });
      pending = null;
    } else if (ch === '}' || ch === ']') {
      open.pop();
    }
    i += 1;
  }
  return found;
}

function sourceFiles(dir, found) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) {
      if (entry.name !== 'node_modules' && entry.name !== 'dist') sourceFiles(path, found);
    } else if (/\.tsx?$/.test(entry.name) && !/\.(test|d)\.tsx?$/.test(entry.name)) {
      found.push(path);
    }
  }
  return found;
}

/**
 * Reads `<Icon name="...">` usages (and any remaining `lucide-react` imports outside `Icon.tsx`)
 * in every non-test source file of `packages/<pkg>/src`. Answers how many files draw icons and the
 * names/identifiers they use.
 */
export function scanIcons(root = ROOT) {
  const identifiers = new Set();
  let files = 0;
  const packages = join(root, 'packages');
  for (const entry of readdirSync(packages, { withFileTypes: true })) {
    if (!entry.isDirectory()) continue;
    let sources;
    try {
      sources = sourceFiles(join(packages, entry.name, 'src'), []);
    } catch {
      continue; // a package without a src folder
    }
    for (const file of sources) {
      const rel = relative(root, file).replaceAll('\\', '/');
      if (rel === 'packages/ui/src/theming/Icon.tsx') continue;
      const text = readFileSync(file, 'utf8');
      let found = false;
      for (const match of text.matchAll(/import\s+(type\s+)?\{([^}]*)\}\s*from\s*['"]lucide-react['"]/g)) {
        found = true;
        if (match[1] !== undefined) continue; // `import type { … }` holds no icon
        for (const part of (match[2] ?? '').split(',')) {
          const name = part.trim().split(/\s+as\s+/)[0]?.trim() ?? '';
          if (name === '' || name.startsWith('type ') || NOT_ICONS.has(name)) continue;
          identifiers.add(name);
        }
      }
      for (const match of text.matchAll(/<Icon\b[^>]*\bname=(?:['"]([a-z0-9-]+)['"]|\{([^}]*)\})/g)) {
        found = true;
        if (match[1] !== undefined) {
          identifiers.add(match[1]);
        } else if (match[2] !== undefined) {
          for (const lit of match[2].matchAll(/['"]([a-z0-9-]+)['"]/g)) {
            if (lit[1] !== undefined) identifiers.add(lit[1]);
          }
        }
      }
      if (found) files += 1;
    }
  }
  return { files, identifiers: [...identifiers].sort(byName) };
}

/**
 * The contract's icon names for a scan: every identifier's name and the icons the host draws
 * itself (`drawn`, which no import shows), less the alias spellings.
 */
export function iconNames(identifiers, aliases, drawn = []) {
  const found = new Set([...identifiers.map(iconName), ...drawn]);
  for (const alias of Object.keys(aliases)) found.delete(alias);
  return [...found].sort(byName);
}

// ---------------------------------------------------------------------------------------------
// The TypeScript: unions and const maps, every export with a written type.
// ---------------------------------------------------------------------------------------------

const quote = (text) => `'${String(text).replace(/\\/g, '\\\\').replace(/'/g, "\\'")}'`;
const literal = (value) => (typeof value === 'string' ? quote(value) : String(value));
const keys = (object) => Object.keys(object ?? {});

function unionType(name, values, doc) {
  const head = `/** ${doc} */\nexport type ${name} =`;
  if (values.length === 0) return `${head} never;`;
  const one = `${head} ${values.map(literal).join(' | ')};`;
  if (one.split('\n').every((line) => line.length <= WIDTH)) return one;
  const rows = wrapItems(values.map(literal), WIDTH - 5, ' | ');
  return `${head}\n${rows.map((row) => `  | ${row}`).join('\n')};`;
}

function listConst(name, type, values, doc) {
  const head = `/** ${doc} */\nexport const ${name}: readonly ${type}[] =`;
  const one = `${head} [${values.map(literal).join(', ')}];`;
  if (one.split('\n').every((line) => line.length <= WIDTH)) return one;
  const rows = wrapItems(values.map(literal), WIDTH - 3);
  return `${head} [\n${rows.map((row) => `  ${row},`).join('\n')}\n];`;
}

function mapConst(name, type, entries, doc) {
  const rows = entries.map(([key, value]) => `  ${quote(key)}: ${value},`);
  return `/** ${doc} */\nexport const ${name}: ${type} = {\n${rows.join('\n')}\n};`;
}

function names(name, listName, values, doc, listDoc) {
  return [unionType(name, values, doc), listConst(listName, name, values, listDoc)];
}

/** One facet of the parts (variants, sizes, …): an interface of unions and a map of lists. */
function partFacet(parts, field, typeName, constName, word) {
  const having = Object.entries(parts).filter(([, part]) => (part[field] ?? []).length > 0);
  const members = having.map(
    ([part, spec]) => `  readonly ${quote(part)}: ${spec[field].map(literal).join(' | ')};`,
  );
  return [
    `/** The ${word} of each part that has any. */\nexport interface ${typeName} {\n${members.join('\n')}\n}`,
    mapConst(
      constName,
      `{ readonly [P in keyof ${typeName}]: readonly ${typeName}[P][] }`,
      having.map(([part, spec]) => [part, `[${spec[field].map(literal).join(', ')}]`]),
      `The ${word} of each part, in the contract's order.`,
    ),
  ];
}

function slotValueType(slot) {
  if (Array.isArray(slot.values)) return slot.values.map(literal).join(' | ');
  return 'number';
}

/** The whole generated file as text. */
export function renderTypes(contract) {
  const tokenNames = [];
  const tokenVars = [];
  for (const [group, tokens] of Object.entries(contract.tokens)) {
    for (const [key, token] of Object.entries(tokens)) {
      tokenNames.push(`${group}.${key}`);
      tokenVars.push([`${group}.${key}`, quote(token.css)]);
    }
  }
  const parts = contract.parts;
  const slots = Object.entries(contract.slots);
  const choiceSlots = slots.filter(([, slot]) => Array.isArray(slot.values));
  const numberSlots = slots.filter(([, slot]) => !Array.isArray(slot.values));
  const protectedFileLevels = new Map();
  for (const surface of contract.protected.surfaces) {
    for (const file of surface.files) {
      const existing = protectedFileLevels.get(file);
      if (existing !== undefined && existing !== surface.level) {
        throw new Error(`protected file "${file}" has conflicting levels "${existing}" and "${surface.level}"`);
      }
      protectedFileLevels.set(file, surface.level);
    }
  }
  const protectedFiles = [...protectedFileLevels.entries()].map(([file, level]) => [file, quote(level)]);

  const blocks = [
    '// GENERATED by scripts/export-theme-contract.mjs from definitions/theme-contract.json. Do not edit.\n' +
      '// After changing the contract: node scripts/export-theme-contract.mjs',
    `/** The version of the theme contract these names belong to. */\nexport const THEME_CONTRACT_VERSION = ${contract.version} as const;`,

    ...names('ThemeMode', 'THEME_MODES', contract.modes, 'A color mode a theme pack may carry.', 'The color modes.'),
    ...names(
      'ThemeTouch',
      'THEME_TOUCHES',
      keys(contract.touches.names),
      'What a pack changes, as the `touches` of its manifest names it.',
      'Every name `touches` may hold; the contract says what each counts.',
    ),
    ...names(
      'ThemeLayerName',
      'THEME_LAYERS',
      contract.layers,
      'A cascade layer of the app stylesheet.',
      'The cascade layers, lowest first.',
    ),
    ...names(
      'ThemeFlagName',
      'THEME_FLAGS',
      keys(contract.flags),
      'What a part allows: an effect or a property names the flag it needs.',
      'The part flags.',
    ),
    ...names(
      'ThemeStateName',
      'THEME_STATES',
      keys(contract.states),
      'A state a part can be in (`data-state`, or the browser form the contract lists).',
      'The part states.',
    ),
    ...names(
      'ThemeStatusName',
      'THEME_STATUSES',
      keys(contract.statuses),
      'A run status a part can show (`data-status`).',
      'The run statuses.',
    ),
    ...names('ThemeToneName', 'THEME_TONES', contract.tones, 'A tone a part can take (`data-tone`).', 'The tones.'),

    ...names(
      'ThemeTokenGroup',
      'THEME_TOKEN_GROUPS',
      keys(contract.tokens),
      'A group of tokens, as `theme.json` names it.',
      'The token groups.',
    ),
    ...names(
      'ThemeTokenName',
      'THEME_TOKEN_NAMES',
      tokenNames,
      'A token, as `<group>.<key>`.',
      'Every token of the contract.',
    ),
    mapConst(
      'THEME_TOKEN_VARS',
      'Readonly<Record<ThemeTokenName, string>>',
      tokenVars,
      'The CSS variable each token is written to.',
    ),
    unionType(
      'ThemeColorToken',
      keys(contract.tokens.color),
      'A color token: the name inside a `{color.<name>}` reference.',
    ),
    unionType('ThemeFontRole', keys(contract.tokens.font), 'A font role.'),

    ...names('ThemePartName', 'THEME_PART_NAMES', keys(parts), 'A part: a named building block of the UI.', 'Every part.'),
    ...partFacet(parts, 'variants', 'ThemePartVariants', 'THEME_PART_VARIANTS', 'variants'),
    ...partFacet(parts, 'sizes', 'ThemePartSizes', 'THEME_PART_SIZES', 'sizes'),
    ...partFacet(parts, 'tones', 'ThemePartTones', 'THEME_PART_TONES', 'tones'),
    ...partFacet(parts, 'kinds', 'ThemePartKinds', 'THEME_PART_KINDS', 'kinds'),
    ...partFacet(parts, 'states', 'ThemePartStates', 'THEME_PART_STATES', 'states'),
    ...partFacet(parts, 'statuses', 'ThemePartStatuses', 'THEME_PART_STATUSES', 'run statuses'),
    ...[
      ['ThemePartVariant', 'ThemePartVariants', 'variants'],
      ['ThemePartSize', 'ThemePartSizes', 'sizes'],
      ['ThemePartTone', 'ThemePartTones', 'tones'],
      ['ThemePartKind', 'ThemePartKinds', 'kinds'],
      ['ThemePartState', 'ThemePartStates', 'states'],
      ['ThemePartStatus', 'ThemePartStatuses', 'run statuses'],
    ].map(
      ([name, map, word]) =>
        `/** The ${word} \`part()\` may write for the part \`P\`; \`never\` where it has none. */\n` +
        `export type ${name}<P extends ThemePartName> = P extends keyof ${map} ? ${map}[P] : never;`,
    ),
    mapConst(
      'THEME_PART_DISPLAY_MAX',
      'Readonly<Partial<Record<ThemePartName, number>>>',
      Object.entries(parts)
        .filter(([, spec]) => spec.display_max !== undefined)
        .map(([part, spec]) => [part, String(spec.display_max)]),
      'The largest size in px a display part may be set at; the host holds a display step to it.',
    ),
    mapConst(
      'THEME_PART_FLAGS',
      'Readonly<Record<ThemePartName, readonly ThemeFlagName[]>>',
      Object.entries(parts).map(([part, spec]) => [part, `[${(spec.flags ?? []).map(literal).join(', ')}]`]),
      'The flags of each part.',
    ),

    `/** The value of each slot. */\nexport interface ThemeSlotValues {\n${slots
      .map(([slot, spec]) => `  readonly ${quote(slot)}: ${slotValueType(spec)};`)
      .join('\n')}\n}`,
    '/** A slot: a choice point where a theme picks among what the host built. */\nexport type ThemeSlotName = keyof ThemeSlotValues;',
    listConst('THEME_SLOT_NAMES', 'ThemeSlotName', slots.map(([slot]) => slot), 'Every slot.'),
    mapConst(
      'THEME_SLOT_DEFAULTS',
      'ThemeSlotValues',
      slots.map(([slot, spec]) => [slot, literal(Array.isArray(spec.values) ? spec.values[0] : spec.default)]),
      'The built-in value of each slot.',
    ),
    unionType('ThemeChoiceSlotName', choiceSlots.map(([slot]) => slot), 'A slot that takes one of a list of values.'),
    mapConst(
      'THEME_SLOT_CHOICES',
      '{ readonly [S in ThemeChoiceSlotName]: readonly ThemeSlotValues[S][] }',
      choiceSlots.map(([slot, spec]) => [slot, `[${spec.values.map(literal).join(', ')}]`]),
      'The values of each choice slot, the built-in one first.',
    ),
    unionType('ThemeNumberSlotName', numberSlots.map(([slot]) => slot), 'A slot that takes a number inside bounds.'),
    '/** The bounds of a number slot. */\nexport interface ThemeSlotRange {\n  readonly min: number;\n  readonly max: number;\n  readonly integer: boolean;\n}',
    mapConst(
      'THEME_SLOT_RANGES',
      'Readonly<Record<ThemeNumberSlotName, ThemeSlotRange>>',
      numberSlots.map(([slot, spec]) => [
        slot,
        `{ min: ${spec.min}, max: ${spec.max}, integer: ${spec.type === 'integer'} }`,
      ]),
      'The bounds of each number slot.',
    ),
    listConst(
      'THEME_GUARDED_SURFACE_SLOTS',
      'ThemeSlotName',
      slots.filter(([, spec]) => spec.guarded === true).map(([slot]) => slot),
      'The slots drawn inside a guarded surface: one takes effect only if `THEME_GUARDED_SLOTS` lists it.',
    ),
    listConst(
      'THEME_GUARDED_SLOTS',
      'ThemeSlotName',
      contract.guarded.slots,
      'The slots a guarded surface honours (D-099); every other slot keeps its built-in value there.',
    ),
    listConst(
      'THEME_GUARDED_TOKEN_GROUPS',
      'ThemeTokenGroup',
      contract.guarded.token_groups,
      'The token groups whose theme values reach a guarded surface; every other group keeps its built-in values there.',
    ),

    unionType('ThemeEffectName', keys(contract.effects), 'An effect a part style may set.'),
    mapConst(
      'THEME_EFFECT_FLAGS',
      'Readonly<Record<ThemeEffectName, ThemeFlagName>>',
      Object.entries(contract.effects).map(([effect, spec]) => [effect, quote(spec.flag)]),
      'The flag a part needs for each effect.',
    ),

    ...names(
      'ThemeIconName',
      'THEME_ICON_NAMES',
      contract.icons.names,
      'An icon the UI draws; a theme may replace its drawing.',
      'Every icon name.',
    ),
    ...names(
      'ThemeIconContext',
      'THEME_ICON_CONTEXTS',
      contract.icons.contexts,
      'Where an icon is drawn; a theme may carry one icon set per context.',
      'The icon contexts.',
    ),
    listConst(
      'THEME_DRAWN_ICONS',
      'ThemeIconName',
      contract.icons.drawn.names,
      'The icons the host draws itself, which no `lucide-react` import shows.',
    ),
    mapConst(
      'THEME_ICON_ALIASES',
      'Readonly<Record<string, ThemeIconName>>',
      Object.entries(contract.aliases.icons).map(([alias, name]) => [alias, quote(name)]),
      'Other spellings of an icon name, each with the name it stands for.',
    ),

    ...names(
      'ThemeArtSlot',
      'THEME_ART_SLOTS',
      keys(contract.assets.slots.images),
      'A place the host shows a theme picture, vector or sprite.',
      'The art slots.',
    ),
    ...names(
      'ThemeSoundSlot',
      'THEME_SOUND_SLOTS',
      keys(contract.assets.slots.sounds),
      'A place the host plays a theme sound.',
      'The sound slots.',
    ),

    unionType('ThemeEdgeKind', contract.graph.edge_kinds, 'A kind of edge a theme paints.'),
    unionType('ThemeEdgeState', contract.graph.edge_states, 'A state of an edge a theme paints.'),
    listConst(
      'THEME_EDGE_STATE_ORDER',
      'ThemeEdgeState',
      contract.graph.edge_state_order,
      'The edge states, lowest first: the paint of a later state lies over that of an earlier one.',
    ),
    `/** The entry of \`graph.edges\` that holds for every kind, under the kinds of the same theme. */\nexport const THEME_EDGE_ALL = ${quote(contract.graph.edge_all.key)} as const;`,
    mapConst(
      'THEME_STEP_ORDER_STATES',
      'Readonly<Record<string, readonly ThemeEdgeState[]>>',
      Object.entries(contract.graph.step_order.states).map(([canvas, states]) => [
        canvas,
        `[${states.map(literal).join(', ')}]`,
      ]),
      'The states the host gives the step order line, per canvas.',
    ),
    mapConst(
      'THEME_HOST_EDGES',
      'Readonly<Record<string, ThemeEdgeKind>>',
      Object.entries(contract.graph.host_edges.follows).map(([line, kind]) => [line, quote(kind)]),
      'Lines of the canvas that are no kind of their own, each with the kind it is drawn as.',
    ),
    unionType('ThemeEdgePath', keys(contract.graph.edge.path.forms), 'A shape an edge path can take.'),
    unionType(
      'ThemeEdgeArrow',
      contract.graph.edge.paint.arrow.forms.shape.values,
      'The shape of an arrowhead. Named alone it takes the color of the line.',
    ),
    unionType('ThemePortShape', contract.graph.port.shape.values, 'The shape of a port inside its 14 px target.'),
    unionType(
      'ThemePortLit',
      contract.graph.port.lit.values,
      'Whether a port with an edge takes the color of that edge.',
    ),
    unionType(
      'ThemeCanvasPattern',
      contract.graph.background.pattern.values,
      'The background of the flow canvas.',
    ),
    unionType('ThemeChartFill', contract.graph.charts.fills, 'A fill pattern of a chart series.'),

    ...names(
      'ThemeAnnotationAnchor',
      'THEME_ANNOTATION_ANCHORS',
      keys(contract.annotations.anchors),
      'A fixed place where the host may show a margin note.',
      'The annotation anchors.',
    ),
    mapConst(
      'THEME_ANNOTATION_KEYS',
      'Readonly<Record<ThemeAnnotationAnchor, string>>',
      Object.entries(contract.annotations.anchors).map(([anchor, spec]) => [anchor, quote(spec.key)]),
      'The catalog key of the words each anchor shows.',
    ),

    listConst(
      'THEME_GUARDED_SURFACE_ANCHORS',
      'ThemeAnnotationAnchor',
      Object.entries(contract.annotations.anchors)
        .filter(([, spec]) => spec.guarded === true)
        .map(([anchor]) => anchor),
      'The anchors drawn inside a guarded surface. One shows only if `THEME_GUARDED_ANCHORS` lists it.',
    ),
    listConst(
      'THEME_GUARDED_ANCHORS',
      'ThemeAnnotationAnchor',
      contract.guarded.anchors,
      'The anchors a guarded surface honours.',
    ),

    unionType('ThemeProtectedLevel', keys(contract.protected.levels), 'How far a protected surface follows the theme.'),
    mapConst(
      'THEME_PROTECTED_FILES',
      'Readonly<Record<string, ThemeProtectedLevel>>',
      protectedFiles,
      'The files that must render `<Protected>`, each with its level.',
    ),
    listConst('THEME_RESERVED_IDS', 'string', contract.reserved_ids, 'Ids no theme pack may take.'),
  ];
  return `${blocks.join('\n\n')}\n`;
}

// ---------------------------------------------------------------------------------------------
// The JSON Schema (draft 2020-12) for `theme.json`, derived directly from the contract.
// ---------------------------------------------------------------------------------------------

/** Turns a bounded numeric descriptor into a JSON Schema number or integer. */
function numericSchema(spec, extra = {}) {
  const out = { type: spec.type === 'integer' ? 'integer' : 'number', ...extra };
  if (typeof spec.min === 'number') out.minimum = spec.min;
  if (typeof spec.max === 'number') out.maximum = spec.max;
  if (spec.default !== undefined && typeof spec.default === 'number') out.default = spec.default;
  return out;
}

/** A number or a string ending in `unit`, optionally accepting `{custom.<name>}`. */
function lengthOrTimeSchema(spec, allowCustomRef = true) {
  const unit = spec.unit ?? 'px';
  const unitPattern = unit === '%' ? '%' : unit;
  const num = numericSchema(spec);
  const str = { type: 'string', pattern: `^-?(?:[0-9]+(?:\\.[0-9]+)?|\\.[0-9]+)${unitPattern}$` };
  const oneOf = [num, str];
  if (allowCustomRef && unit === 'px') oneOf.push({ $ref: '#/$defs/custom-ref' });
  return { oneOf, ...(spec.default !== undefined ? { default: spec.default } : {}) };
}

/** Turns a contract field/property descriptor into a JSON Schema node. */
function descriptorToSchema(spec, contract, opts = {}) {
  if (spec === null || typeof spec !== 'object') return {};
  if (spec.effect !== undefined) {
    return effectToSchema(spec.effect, contract);
  }
  const type = spec.type;
  const wrapNone = (schema) => (spec.none === true ? { oneOf: [{ const: 'none' }, schema] } : schema);
  if (type === 'number') {
    if (opts.allowCustomRef === false) return wrapNone(numericSchema(spec));
    return wrapNone({ oneOf: [numericSchema(spec), { $ref: '#/$defs/custom-ref' }] });
  }
  if (type === 'integer') return wrapNone(numericSchema(spec));
  if (type === 'boolean') {
    const out = { type: 'boolean' };
    if (typeof spec.default === 'boolean') out.default = spec.default;
    return out;
  }
  if (type === 'choice') {
    const out = { enum: [...spec.values] };
    if (spec.default !== undefined) out.default = spec.default;
    return out;
  }
  if (type === 'length' || type === 'time') {
    return lengthOrTimeSchema(spec, opts.allowCustomRef !== false);
  }
  if (type === 'corners') {
    const single = lengthOrTimeSchema({ ...spec, type: 'length' }, false);
    return {
      oneOf: [
        single,
        { type: 'array', items: single, minItems: 4, maxItems: 4 },
      ],
    };
  }
  if (type === 'color') return { $ref: '#/$defs/color' };
  if (type === 'token-color') return { $ref: '#/$defs/token-color' };
  if (type === 'vector-color') return { $ref: '#/$defs/vector-color' };
  if (type === 'easing') return { $ref: '#/$defs/easing' };
  if (type === 'animation') return { $ref: '#/$defs/animation' };
  if (type === 'shadow') return wrapNone({ $ref: '#/$defs/shadow' });
  if (type === 'gradient') return wrapNone({ $ref: '#/$defs/gradient' });
  if (type === 'font') return { $ref: '#/$defs/font' };
  if (type === 'font-family') return { $ref: '#/$defs/font-family' };
  if (type === 'font-weight') return { $ref: '#/$defs/font-weight' };
  if (type === 'font-axes') return { $ref: '#/$defs/font-axes' };
  if (type === 'asset') return spec.per_mode ? perModeSchema({ $ref: '#/$defs/pack-name' }) : { $ref: '#/$defs/pack-name' };
  if (type === 'vector') return { $ref: '#/$defs/pack-name' };
  if (type === 'sprite') return { $ref: '#/$defs/pack-name' };
  if (type === 'list') {
    const out = {
      type: 'array',
      items: descriptorToSchema(spec.items ?? {}, contract, { allowCustomRef: false }),
    };
    if (typeof spec.min_items === 'number') out.minItems = spec.min_items;
    if (typeof spec.max_items === 'number') out.maxItems = spec.max_items;
    if (Array.isArray(spec.default)) out.default = spec.default;
    return out;
  }
  if (type === 'object') {
    return fieldsObjectSchema(spec.fields ?? {}, contract, spec.exactly_one_of, opts);
  }
  if (type === 'one-of') {
    const forms = Object.values(spec.forms ?? {}).map((form) =>
      descriptorToSchema(form, contract, opts),
    );
    return { anyOf: forms };
  }
  return {};
}

function perModeSchema(inner) {
  return {
    oneOf: [
      inner,
      {
        type: 'object',
        additionalProperties: false,
        required: ['light', 'dark'],
        properties: { light: inner, dark: inner },
      },
    ],
  };
}

function fieldsObjectSchema(fields, contract, exactlyOneOf, opts = {}) {
  const properties = {};
  const required = [];
  for (const [key, spec] of Object.entries(fields)) {
    if (spec === null || typeof spec !== 'object' || Array.isArray(spec)) continue;
    const base = descriptorToSchema(spec, contract, opts);
    properties[key] = spec.per_mode && spec.type !== 'asset' ? perModeSchema(base) : base;
    if (spec.required === true) required.push(key);
  }
  const out = { type: 'object', properties, additionalProperties: true };
  if (required.length > 0) out.required = required;
  if (Array.isArray(exactlyOneOf) && exactlyOneOf.length > 0) {
    out.oneOf = exactlyOneOf.map((k) => ({ required: [k] }));
  }
  return out;
}

function effectToSchema(name, contract) {
  const spec = contract.effects[name];
  if (spec === undefined) return {};
  if (Array.isArray(spec.layers) && spec.kinds !== undefined) {
    const kindSchemas = Object.entries(spec.kinds).map(([kindName, kindSpec]) => {
      const schema = fieldsObjectSchema(kindSpec.fields ?? {}, contract);
      if (kindName === 'layer') {
        schema.not = { required: ['kind'] };
      }
      return schema;
    });
    const layerSchema = { anyOf: kindSchemas };
    const properties = {};
    for (const layer of spec.layers) properties[layer] = layerSchema;
    return { type: 'object', properties, additionalProperties: false };
  }
  if (spec.fields !== undefined) {
    return fieldsObjectSchema(spec.fields, contract, spec.exactly_one_of);
  }
  if (spec.value !== undefined) {
    return descriptorToSchema(spec.value, contract);
  }
  return { type: 'object' };
}

function renderTokenGroupProps(contract) {
  const groups = {};
  for (const [group, entries] of Object.entries(contract.tokens)) {
    const properties = {};
    for (const [key, spec] of Object.entries(entries)) {
      properties[key] = descriptorToSchema(spec, contract, { allowCustomRef: false });
    }
    groups[group] = {
      type: 'object',
      properties,
      additionalProperties: true,
    };
  }
  groups.custom = { $ref: '#/$defs/custom-tokens' };
  return groups;
}

function renderPartEntrySchema(partSpec, stateRef) {
  const props = {
    base: { $ref: '#/$defs/style-block' },
  };
  for (const state of partSpec.states ?? []) {
    props[state] = { $ref: '#/$defs/style-block' };
  }
  const facet = (list) => {
    if (!Array.isArray(list) || list.length === 0) return undefined;
    const properties = {};
    for (const item of list) properties[item] = { $ref: stateRef };
    return { type: 'object', properties, additionalProperties: true };
  };
  const variant = facet(partSpec.variants);
  if (variant !== undefined) props.variant = variant;
  const size = facet(partSpec.sizes);
  if (size !== undefined) props.size = size;
  const tone = facet(partSpec.tones);
  if (tone !== undefined) props.tone = tone;
  const kind = facet(partSpec.kinds);
  if (kind !== undefined) props.kind = kind;
  const status = facet(partSpec.statuses);
  if (status !== undefined) props.status = status;
  return {
    type: 'object',
    properties: props,
    additionalProperties: true,
  };
}

/** Generates the JSON Schema (draft 2020-12) for `theme.json` from `definitions/theme-contract.json`. */
export function renderSchema(contract) {
  const packNamePattern = contract.naming.pack_names.pattern;
  const packNameMax = contract.naming.pack_names.max_bytes;
  const fontAxesSpec = contract.value_types['font-axes'];
  const fontAxesProps = {};
  for (const [axis, spec] of Object.entries(fontAxesSpec.axes)) {
    fontAxesProps[axis] = numericSchema({ ...spec, type: spec.integer ? 'integer' : 'number' });
  }

  const colorTokenKeys = Object.keys(contract.tokens.color).sort(byName);
  const shadowDef = contract.value_types.shadow;
  const shadowLayerProps = {};
  const shadowLayerReq = [];
  for (const [k, v] of Object.entries(shadowDef.layer)) {
    shadowLayerProps[k] = descriptorToSchema(v, contract, { allowCustomRef: false });
    if (v.required === true) shadowLayerReq.push(k);
  }

  const gradientDef = contract.value_types.gradient;
  const gradStopProps = {};
  const gradStopReq = [];
  for (const [k, v] of Object.entries(gradientDef.stops.stop)) {
    gradStopProps[k] = descriptorToSchema(v, contract, { allowCustomRef: false });
    if (v.required === true) gradStopReq.push(k);
  }
  const gradStop = {
    type: 'object',
    properties: gradStopProps,
    ...(gradStopReq.length > 0 ? { required: gradStopReq } : {}),
    additionalProperties: true,
  };
  const gradStops = {
    type: 'array',
    items: gradStop,
    minItems: gradientDef.stops.min_items,
    maxItems: gradientDef.stops.max_items,
  };
  const gradientForms = Object.entries(gradientDef.kinds).map(([kind, fields]) => {
    const props = { kind: { const: kind }, stops: gradStops };
    for (const [fk, fv] of Object.entries(fields)) {
      props[fk] = descriptorToSchema(fv, contract, { allowCustomRef: false });
    }
    return {
      type: 'object',
      required: ['kind', 'stops'],
      properties: props,
      additionalProperties: true,
    };
  });

  const animDef = contract.value_types.animation;
  const easingDef = contract.value_types.easing;
  const fontDef = contract.value_types.font;
  const tokenBlockProps = renderTokenGroupProps(contract);

  const styleBlockProps = {};
  for (const [prop, spec] of Object.entries(contract.part_style.properties)) {
    styleBlockProps[prop] = descriptorToSchema(spec, contract);
  }
  for (const eff of Object.keys(contract.effects)) {
    if (styleBlockProps[eff] === undefined) {
      styleBlockProps[eff] = effectToSchema(eff, contract);
    }
  }

  const partsProps = {};
  for (const [partName, partSpec] of Object.entries(contract.parts)) {
    partsProps[partName] = renderPartEntrySchema(partSpec, '#/$defs/state-style-map');
  }

  const slotsProps = {};
  for (const [slotName, slotSpec] of Object.entries(contract.slots)) {
    slotsProps[slotName] = Array.isArray(slotSpec.values)
      ? { enum: [...slotSpec.values], default: slotSpec.values[0] }
      : numericSchema(slotSpec);
  }

  const edgePathForms = Object.entries(contract.graph.edge.path.forms).map(([kind, form]) => {
    const props = { kind: { const: kind } };
    const req = ['kind'];
    for (const [fk, fv] of Object.entries(form.fields ?? {})) {
      props[fk] = descriptorToSchema(fv, contract, { allowCustomRef: false });
      if (fv.required === true) req.push(fk);
    }
    return {
      oneOf: [
        { const: kind },
        { type: 'object', required: req, properties: props, additionalProperties: true },
      ],
    };
  });

  const edgePaintProps = {};
  for (const [pk, pv] of Object.entries(contract.graph.edge.paint)) {
    edgePaintProps[pk] = descriptorToSchema(pv, contract, { allowCustomRef: false });
  }
  const edgeEntryProps = {
    path: { oneOf: edgePathForms },
    ...edgePaintProps,
  };
  for (const state of contract.graph.edge_states) {
    edgeEntryProps[state] = { $ref: '#/$defs/edge-paint' };
  }
  const edgePaintSchema = { type: 'object', properties: edgePaintProps, additionalProperties: true };
  const edgeEntrySchema = { type: 'object', properties: edgeEntryProps, additionalProperties: true };
  const edgesProps = { [contract.graph.edge_all.key]: { $ref: '#/$defs/edge-entry' } };
  for (const kind of contract.graph.edge_kinds) edgesProps[kind] = { $ref: '#/$defs/edge-entry' };

  const terminalProps = {};
  for (const [tk, tv] of Object.entries(contract.terminal.fields)) {
    terminalProps[tk] = descriptorToSchema(tv, contract, { allowCustomRef: false });
  }

  const artForms = contract.assets.art.forms;
  const pictureArtProps = {
    ...fieldsObjectSchema(contract.assets.picture.fields, contract, undefined, { allowCustomRef: false }).properties,
  };
  const backdropArtProps = {
    ...pictureArtProps,
    ...fieldsObjectSchema(contract.assets.backdrop.fields, contract, undefined, { allowCustomRef: false }).properties,
  };
  const backdropSlotSet = new Set(Object.keys(contract.assets.backdrop.surfaces));
  const artProps = {};
  for (const [slotName, slotSpec] of Object.entries(contract.assets.slots.images)) {
    const forms = [];
    for (const take of slotSpec.takes) {
      if (take === 'picture') {
        const props = backdropSlotSet.has(slotName) ? backdropArtProps : pictureArtProps;
        forms.push({ type: 'object', required: ['image'], properties: props, additionalProperties: true });
      } else if (artForms[take]?.fields !== undefined) {
        forms.push(fieldsObjectSchema(artForms[take].fields, contract, undefined, { allowCustomRef: false }));
      }
    }
    artProps[slotName] = forms.length === 1 ? forms[0] : { oneOf: forms };
  }

  const soundProps = {};
  for (const slotName of Object.keys(contract.assets.slots.sounds)) {
    soundProps[slotName] = { $ref: '#/$defs/pack-name' };
  }

  const schema = {
    $schema: 'https://json-schema.org/draft/2020-12/schema',
    $id: 'https://prometheon.local/schemas/theme.schema.json',
    title: 'Prometheon Theme (theme.json)',
    description:
      `JSON Schema for a Prometheon theme pack's theme.json, generated from definitions/theme-contract.json (contract version ${contract.version}). ` +
      'Unknown keys are reported and ignored by the daemon unless --strict is passed.',
    type: 'object',
    additionalProperties: true,
    properties: {
      tokens: {
        type: 'object',
        additionalProperties: true,
        properties: {
          shared: { $ref: '#/$defs/token-block' },
          light: { $ref: '#/$defs/token-block' },
          dark: { $ref: '#/$defs/token-block' },
        },
      },
      parts: {
        type: 'object',
        additionalProperties: true,
        properties: partsProps,
      },
      slots: {
        type: 'object',
        additionalProperties: true,
        properties: slotsProps,
      },
      graph: {
        type: 'object',
        additionalProperties: true,
        properties: {
          background: fieldsObjectSchema(contract.graph.background, contract, undefined, { allowCustomRef: false }),
          edges: {
            type: 'object',
            additionalProperties: true,
            properties: edgesProps,
          },
          ports: fieldsObjectSchema(contract.graph.port, contract, undefined, { allowCustomRef: false }),
          charts: {
            type: 'object',
            additionalProperties: true,
            properties: {
              series: descriptorToSchema(contract.graph.charts.series, contract, { allowCustomRef: false }),
              fills: {
                type: 'array',
                items: { enum: [...contract.graph.charts.fills] },
              },
            },
          },
        },
      },
      terminal: {
        type: 'object',
        additionalProperties: true,
        properties: terminalProps,
      },
      art: {
        type: 'object',
        additionalProperties: true,
        properties: artProps,
      },
      sprites: {
        type: 'object',
        patternProperties: {
          [contract.assets.sprite.id.pattern]: fieldsObjectSchema(
            contract.assets.sprite.fields,
            contract,
            undefined,
            { allowCustomRef: false },
          ),
        },
        additionalProperties: false,
      },
      annotations: {
        type: 'object',
        additionalProperties: true,
        properties: {
          anchors: {
            type: 'array',
            items: { enum: Object.keys(contract.annotations.anchors) },
          },
        },
      },
      sounds: {
        type: 'object',
        additionalProperties: true,
        properties: soundProps,
      },
    },
    $defs: {
      'pack-name': {
        type: 'string',
        pattern: packNamePattern,
        maxLength: packNameMax,
      },
      'custom-ref': {
        type: 'string',
        pattern: '^\\{custom\\.[a-z][a-z0-9_-]*\\}$',
      },
      'token-color': {
        type: 'string',
        pattern: '^\\{(?:color|custom)\\.[a-z][a-z0-9_-]*\\}(?:\\s*/\\s*(?:[0-9]+(?:\\.[0-9]+)?|\\.[0-9]+)%?)?$',
        maxLength: contract.value_rules.max_bytes,
      },
      color: {
        type: 'string',
        maxLength: contract.value_rules.max_bytes,
        description:
          'oklch(L C H [/ A]), #rgb/#rgba/#rrggbb/#rrggbbaa, rgb()/rgba(), transparent, {color.<token>} [/ A], or {custom.<name>} [/ A].',
        anyOf: [
          { const: 'transparent' },
          { pattern: '^#(?:[0-9a-fA-F]{3,4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$' },
          {
            pattern:
              '^oklch\\(\\s*(?:[0-9]+(?:\\.[0-9]+)?|\\.[0-9]+)%?\\s+(?:[0-9]+(?:\\.[0-9]+)?|\\.[0-9]+)%?\\s+(?:[0-9]+(?:\\.[0-9]+)?|\\.[0-9]+)(?:deg)?(?:\\s*/\\s*(?:[0-9]+(?:\\.[0-9]+)?|\\.[0-9]+)%?)?\\s*\\)$',
          },
          {
            pattern:
              '^rgba?\\(\\s*(?:[0-9]+(?:\\.[0-9]+)?|\\.[0-9]+)%?[\\s,]+(?:[0-9]+(?:\\.[0-9]+)?|\\.[0-9]+)%?[\\s,]+(?:[0-9]+(?:\\.[0-9]+)?|\\.[0-9]+)%?(?:(?:\\s*,\\s*|\\s*/\\s*|\\s+)(?:[0-9]+(?:\\.[0-9]+)?|\\.[0-9]+)%?)?\\s*\\)$',
          },
          {
            pattern: '^\\{(?:color|custom)\\.[a-z][a-z0-9_-]*\\}(?:\\s*/\\s*(?:[0-9]+(?:\\.[0-9]+)?|\\.[0-9]+)%?)?$',
          },
        ],
      },
      'vector-color': {
        type: 'string',
        maxLength: contract.value_rules.max_bytes,
        oneOf: [
          { enum: ['current', 'none', ...colorTokenKeys] },
          { pattern: '^custom\\.[a-z][a-z0-9_-]*$' },
        ],
      },
      easing: {
        type: 'string',
        maxLength: contract.value_rules.max_bytes,
        oneOf: [
          { enum: [...easingDef.keywords] },
          { pattern: '^cubic-bezier\\(\\s*-?[0-9.]+\\s*,\\s*-?[0-9.]+\\s*,\\s*-?[0-9.]+\\s*,\\s*-?[0-9.]+\\s*\\)$' },
          { pattern: '^steps\\(\\s*(?:[1-9]|[12][0-9]|3[0-2])\\s*\\)$' },
        ],
      },
      animation: {
        oneOf: [
          { enum: [...animDef.fields.name.values] },
          fieldsObjectSchema(animDef.fields, contract, undefined, { allowCustomRef: false }),
        ],
      },
      shadow: {
        type: 'array',
        maxItems: shadowDef.max_layers,
        items: {
          type: 'object',
          properties: shadowLayerProps,
          ...(shadowLayerReq.length > 0 ? { required: shadowLayerReq } : {}),
          additionalProperties: true,
        },
      },
      gradient: {
        oneOf: gradientForms,
      },
      'font-family': {
        type: 'string',
        pattern: contract.value_types['font-family'].pattern,
        maxLength: contract.value_types['font-family'].max_bytes,
      },
      'font-weight': numericSchema(contract.value_types['font-weight']),
      'font-axes': {
        type: 'object',
        properties: fontAxesProps,
        additionalProperties: false,
      },
      font: {
        oneOf: [
          { enum: Object.keys(contract.tokens.font).map((role) => `{font.${role}}`) },
          fieldsObjectSchema(fontDef.fields, contract, undefined, { allowCustomRef: false }),
        ],
      },
      'custom-tokens': {
        type: 'object',
        additionalProperties: false,
        properties: {
          color: {
            type: 'object',
            patternProperties: { [packNamePattern]: { $ref: '#/$defs/color' } },
            additionalProperties: false,
          },
          number: {
            type: 'object',
            patternProperties: { [packNamePattern]: { type: 'number' } },
            additionalProperties: false,
          },
          length: {
            type: 'object',
            patternProperties: {
              [packNamePattern]: lengthOrTimeSchema({ type: 'length', unit: 'px' }, false),
            },
            additionalProperties: false,
          },
        },
      },
      'token-block': {
        type: 'object',
        additionalProperties: true,
        properties: tokenBlockProps,
      },
      'style-block': {
        type: 'object',
        additionalProperties: true,
        properties: styleBlockProps,
      },
      'state-style-map': {
        type: 'object',
        additionalProperties: true,
        properties: {
          base: { $ref: '#/$defs/style-block' },
          ...Object.fromEntries(
            Object.keys(contract.states).map((state) => [state, { $ref: '#/$defs/style-block' }]),
          ),
        },
      },
      'edge-paint': edgePaintSchema,
      'edge-entry': edgeEntrySchema,
    },
  };
  return `${JSON.stringify(schema, null, 2)}\n`;
}

// ---------------------------------------------------------------------------------------------
// The command line.
// ---------------------------------------------------------------------------------------------

function main(args) {
  const known = new Set(['--check', '--scan-icons', '--format']);
  const unknown = args.find((arg) => !known.has(arg));
  if (unknown !== undefined) {
    console.error(`export-theme-contract: unknown option ${unknown}`);
    return 2;
  }
  const check = args.includes('--check');
  const show = (path) => relative(ROOT, path);
  const source = readFileSync(CONTRACT_PATH, 'utf8');
  let contract = JSON.parse(source);
  // Reading the file keeps the last of two equal names, so every mode stops here: writing the
  // file back, or the types from it, would drop the other one without a word.
  const twice = duplicateKeys(source);
  if (twice.length > 0) {
    console.error(`${show(CONTRACT_PATH)} holds a name twice: ${twice.join(', ')}. Remove one by hand; --format would drop the first.`);
    return 1;
  }

  if (args.includes('--scan-icons')) {
    const scan = scanIcons();
    const drawn = contract.icons.drawn?.names ?? [];
    const found = iconNames(scan.identifiers, contract.aliases.icons, drawn);
    const scanned = `${scan.identifiers.length} identifiers in ${scan.files} files`;
    const counts = `${found.length} icon names from ${scanned} and ${drawn.length} drawn by the host`;
    const next = {
      ...contract,
      icons: {
        ...contract.icons,
        scan: { ...contract.icons.scan, files: scan.files, identifiers: scan.identifiers.length },
        names: found,
      },
    };
    if (check) {
      const stale = formatContract(next) !== formatContract(contract);
      console.log(stale ? `${show(CONTRACT_PATH)}: the icon names are stale (run --scan-icons)` : counts);
      return stale ? 1 : 0;
    }
    contract = next;
    writeFileSync(CONTRACT_PATH, formatContract(contract));
    console.log(`${show(CONTRACT_PATH)}: ${counts}`);
  } else if (args.includes('--format') && !check) {
    writeFileSync(CONTRACT_PATH, formatContract(contract));
    console.log(`${show(CONTRACT_PATH)}: formatted`);
  }

  const rendered = renderTypes(contract);
  const renderedSchema = renderSchema(contract);
  if (!check) {
    writeFileSync(GENERATED_PATH, rendered);
    console.log(`${show(GENERATED_PATH)}: written`);
    writeFileSync(SCHEMA_PATH, renderedSchema);
    console.log(`${show(SCHEMA_PATH)}: written`);
    return 0;
  }
  const problems = [];
  if (formatContract(contract) !== source) {
    problems.push(`${show(CONTRACT_PATH)} is not in its canonical layout (run --format)`);
  }
  let current = '';
  try {
    current = readFileSync(GENERATED_PATH, 'utf8');
  } catch {
    current = '';
  }
  if (current !== rendered) {
    problems.push(`${show(GENERATED_PATH)} is stale (run node scripts/export-theme-contract.mjs)`);
  }
  let currentSchema = '';
  try {
    currentSchema = readFileSync(SCHEMA_PATH, 'utf8');
  } catch {
    currentSchema = '';
  }
  if (currentSchema !== renderedSchema) {
    problems.push(`${show(SCHEMA_PATH)} is stale (run node scripts/export-theme-contract.mjs)`);
  }
  console.log(problems.length === 0 ? `${show(GENERATED_PATH)} and ${show(SCHEMA_PATH)} are up to date` : problems.join('\n'));
  return problems.length === 0 ? 0 : 1;
}

if (process.argv[1] !== undefined && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exitCode = main(process.argv.slice(2));
}
