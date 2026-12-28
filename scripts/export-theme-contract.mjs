#!/usr/bin/env node
/**
 * The tools of the theme contract (EPC-025, tasks CONTRACT-01 and CONTRACT-03).
 *
 * `definitions/theme-contract.json` is the one list of what a theme pack may name: tokens,
 * parts, slots, effects, icons, assets. The daemon reads it as data. The UI reads the
 * TypeScript this script writes from it (`packages/contracts/src/themeContract.generated.ts`),
 * so a wrong part, slot or icon name does not compile.
 *
 *   node scripts/export-theme-contract.mjs                       write the TypeScript
 *   node scripts/export-theme-contract.mjs --check               exit 1 when the TypeScript is stale, or the
 *                                                                contract is not in its canonical layout
 *
 * Every mode exits 1, and writes nothing, when the contract holds a name twice in one object.
 *   node scripts/export-theme-contract.mjs --scan-icons          rewrite the contract's icon names from the
 *                                                                `lucide-react` imports of packages/<pkg>/src
 *                                                                and the icons the host draws itself
 *                                                                (`icons.drawn`), then write the TypeScript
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
  const protectedFiles = contract.protected.surfaces.flatMap((surface) =>
    surface.files.map((file) => [file, quote(surface.level)]),
  );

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
  if (!check) {
    writeFileSync(GENERATED_PATH, rendered);
    console.log(`${show(GENERATED_PATH)}: written`);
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
  console.log(problems.length === 0 ? `${show(GENERATED_PATH)} is up to date` : problems.join('\n'));
  return problems.length === 0 ? 0 : 1;
}

if (process.argv[1] !== undefined && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exitCode = main(process.argv.slice(2));
}
