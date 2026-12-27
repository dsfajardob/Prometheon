#!/usr/bin/env node
/**
 * Writes the English catalog as data: `definitions/languages/en.json`.
 *
 * English is built into the app as typed source (`packages/ui/src/i18n/en.ts`), so a wrong key
 * is a compile error. A language pack is data and its checks run in the daemon, which cannot
 * read TypeScript: this export is the one list of English keys and messages the daemon checks a
 * pack against (`flow_engine::check_language_catalog`), and the file a translator copies to
 * start a pack (docs/LANGUAGES.md).
 *
 *   node scripts/export-english-catalog.mjs            # write the file
 *   node scripts/export-english-catalog.mjs --check    # exit 1 when the file is stale
 *   node scripts/export-english-catalog.mjs --source <en.ts> --out <en.json>
 *
 * The file is a flat map from key to message, keys in code-point order, two-space indent.
 * Requires Node >= 22.18 (native TypeScript type stripping).
 */
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const root = resolve(import.meta.dirname, '..');

// The same bounds the daemon holds a pack to (crates/flow-contracts/src/languages.rs).
const KEY_SHAPE = /^[A-Za-z0-9._-]{1,120}$/u;
const MESSAGE_MAX_CHARS = 4_000;
const CATALOG_MAX_KEYS = 20_000;
const CATALOG_MAX_BYTES = 2 * 1024 * 1024;

function fail(message) {
  console.error(`export-english-catalog: ${message}`);
  process.exit(1);
}

function parseArgs(argv) {
  const options = {
    check: false,
    source: join(root, 'packages', 'ui', 'src', 'i18n', 'en.ts'),
    out: join(root, 'definitions', 'languages', 'en.json'),
  };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === '--check') {
      options.check = true;
    } else if (arg === '--source' || arg === '--out') {
      const value = argv[index + 1];
      if (value === undefined) fail(`${arg} needs a path.`);
      options[arg.slice(2)] = resolve(value);
      index += 1;
    } else {
      fail(`unknown argument ${arg}. Use --check, --source <path> or --out <path>.`);
    }
  }
  return options;
}

/** Control characters other than a line break and a tab. */
function hasControlCharacter(text) {
  for (const char of text) {
    const code = char.codePointAt(0) ?? 0;
    const isControl = code < 0x20 || (code >= 0x7f && code <= 0x9f);
    if (isControl && char !== '\n' && char !== '\t') return true;
  }
  return false;
}

function catalogProblems(catalog) {
  const problems = [];
  const keys = Object.keys(catalog);
  if (keys.length === 0) problems.push('the catalog holds no key');
  if (keys.length > CATALOG_MAX_KEYS) {
    problems.push(`${keys.length} keys, more than the ${CATALOG_MAX_KEYS} a catalog may hold`);
  }
  for (const key of keys) {
    const message = catalog[key];
    if (!KEY_SHAPE.test(key)) {
      problems.push(`key ${JSON.stringify(key)} is not 1 to 120 of A-Z a-z 0-9 . _ -`);
    } else if (typeof message !== 'string') {
      problems.push(`${key}: the message is not a string`);
    } else if (message.trim() === '') {
      problems.push(`${key}: the message is blank`);
    } else if ([...message].length > MESSAGE_MAX_CHARS) {
      problems.push(`${key}: the message is longer than ${MESSAGE_MAX_CHARS} characters`);
    } else if (hasControlCharacter(message)) {
      problems.push(`${key}: the message holds a control character`);
    }
  }
  return problems;
}

function compareCodePoints(a, b) {
  if (a === b) return 0;
  // Code-point order, the order of a Rust BTreeMap<String, _> and of the daemon's reports.
  const left = [...a];
  const right = [...b];
  const shared = Math.min(left.length, right.length);
  for (let index = 0; index < shared; index += 1) {
    const difference = (left[index]?.codePointAt(0) ?? 0) - (right[index]?.codePointAt(0) ?? 0);
    if (difference !== 0) return difference;
  }
  return left.length - right.length;
}

/** A path as a message names it: relative inside the repository, whole outside it. */
function label(path) {
  const inside = relative(root, path);
  return inside.startsWith('..') ? path : inside;
}

const options = parseArgs(process.argv.slice(2));

if (!existsSync(options.source)) {
  fail(
    `${label(options.source)} does not exist. The English catalog is the typed ` +
      'source this export reads; nothing was written.',
  );
}

const module_ = await import(pathToFileURL(options.source).href);
const english = module_.en;
if (english === null || typeof english !== 'object' || Array.isArray(english)) {
  fail(`${label(options.source)} does not export an object named "en".`);
}

const problems = catalogProblems(english);
if (problems.length > 0) {
  fail(
    `the English catalog breaks the rules every catalog is held to:\n  ${problems
      .slice(0, 20)
      .join('\n  ')}${problems.length > 20 ? `\n  … and ${problems.length - 20} more` : ''}`,
  );
}

const sorted = Object.fromEntries(
  Object.keys(english)
    .sort(compareCodePoints)
    .map((key) => [key, english[key]]),
);
const json = `${JSON.stringify(sorted, null, 2)}\n`;
if (Buffer.byteLength(json, 'utf8') > CATALOG_MAX_BYTES) {
  fail(`the catalog is larger than ${CATALOG_MAX_BYTES} bytes.`);
}

const outLabel = label(options.out);
const current = existsSync(options.out) ? readFileSync(options.out, 'utf8') : null;

if (options.check) {
  if (current !== json) {
    fail(
      `${outLabel} is ${current === null ? 'missing' : 'stale'}. ` +
        'Run: node scripts/export-english-catalog.mjs',
    );
  }
  console.log(`export-english-catalog: ${outLabel} is current (${Object.keys(sorted).length} keys).`);
} else if (current === json) {
  console.log(`export-english-catalog: ${outLabel} unchanged (${Object.keys(sorted).length} keys).`);
} else {
  mkdirSync(dirname(options.out), { recursive: true });
  writeFileSync(options.out, json);
  console.log(`export-english-catalog: wrote ${outLabel} (${Object.keys(sorted).length} keys).`);
}
