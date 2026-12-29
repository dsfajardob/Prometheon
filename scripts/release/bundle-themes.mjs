#!/usr/bin/env node
// Release helper: validates packaged theme pack files against definitions/bundled-themes.json
// and copies them into the desktop app's bundled-themes resources directory.
//
// Usage:
//   node scripts/release/bundle-themes.mjs [--out <dir>] [--list <path>] <pack-file>...
//
// Exit codes:
//   0  all packs validated and copied
//   1  a pack was refused (unlisted id, duplicate id, invalid file, symlink)
//   2  bad usage

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(SCRIPT_DIR, '..', '..');
const DEFAULT_LIST_PATH = path.join(REPO_ROOT, 'definitions', 'bundled-themes.json');
const DEFAULT_OUT_DIR = path.join(REPO_ROOT, 'crates', 'flow-tauri', 'bundled-themes');
const PACK_FILE_SUFFIX = '.prometheon-theme-pack.json';
const PACK_ID_PATTERN = /^[a-z][a-z0-9_-]{1,39}$/;
const WINDOWS_RESERVED = new Set([
  'con', 'prn', 'aux', 'nul',
  'com1', 'com2', 'com3', 'com4', 'com5', 'com6', 'com7', 'com8', 'com9',
  'lpt1', 'lpt2', 'lpt3', 'lpt4', 'lpt5', 'lpt6', 'lpt7', 'lpt8', 'lpt9',
]);

function usage(message) {
  if (message) {
    process.stderr.write(`bundle-themes: ${message}\n`);
  }
  process.stderr.write(
    'usage: node scripts/release/bundle-themes.mjs [--out <dir>] [--list <bundled-themes.json>] <pack-file>...\n',
  );
  process.exit(2);
}

function refuse(message) {
  process.stderr.write(`bundle-themes: refused: ${message}\n`);
  process.exit(1);
}

function parseArgs(argv) {
  let outDir = DEFAULT_OUT_DIR;
  let listPath = DEFAULT_LIST_PATH;
  const files = [];

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--help' || arg === '-h') {
      process.stdout.write(
        'usage: node scripts/release/bundle-themes.mjs [--out <dir>] [--list <bundled-themes.json>] <pack-file>...\n',
      );
      process.exit(0);
    } else if (arg === '--out') {
      const value = argv[i + 1];
      if (!value) usage('missing value for --out');
      outDir = path.resolve(value);
      i += 1;
    } else if (arg === '--list') {
      const value = argv[i + 1];
      if (!value) usage('missing value for --list');
      listPath = path.resolve(value);
      i += 1;
    } else if (arg === '--') {
      for (const rest of argv.slice(i + 1)) files.push(rest);
      break;
    } else if (arg.startsWith('-')) {
      usage(`unknown option '${arg}'`);
    } else {
      files.push(arg);
    }
  }

  if (files.length === 0) {
    usage('provide at least one packaged theme file');
  }
  return { outDir, listPath, files };
}

function isSafeThemeId(id) {
  return typeof id === 'string' && PACK_ID_PATTERN.test(id) && !WINDOWS_RESERVED.has(id);
}

function loadAllowedIds(listPath) {
  let raw;
  try {
    raw = fs.readFileSync(listPath, 'utf8');
  } catch (err) {
    refuse(`cannot read bundled themes list '${listPath}': ${err.message}`);
  }
  let doc;
  try {
    doc = JSON.parse(raw);
  } catch (err) {
    refuse(`bundled themes list '${listPath}' is not valid JSON: ${err.message}`);
  }
  if (!doc || !Array.isArray(doc.bundled)) {
    refuse(`bundled themes list '${listPath}' has no 'bundled' array`);
  }
  const allowed = new Set();
  for (const item of doc.bundled) {
    if (!isSafeThemeId(item)) {
      refuse(`bundled themes list contains invalid id '${String(item)}'`);
    }
    allowed.add(item);
  }
  return allowed;
}

function validatePackFile(filePath, allowedIds) {
  const resolved = path.resolve(filePath);
  let stat;
  try {
    stat = fs.lstatSync(resolved);
  } catch (err) {
    refuse(`cannot access '${filePath}': ${err.message}`);
  }
  if (stat.isSymbolicLink()) {
    refuse(`'${filePath}' is a symlink; pass the pack file itself`);
  }
  if (!stat.isFile()) {
    refuse(`'${filePath}' is not a regular file`);
  }

  let bytes;
  try {
    bytes = fs.readFileSync(resolved);
  } catch (err) {
    refuse(`cannot read '${filePath}': ${err.message}`);
  }

  let doc;
  try {
    doc = JSON.parse(bytes.toString('utf8'));
  } catch (err) {
    refuse(`'${filePath}' is not valid JSON: ${err.message}`);
  }

  if (!doc || typeof doc !== 'object' || Array.isArray(doc)) {
    refuse(`'${filePath}' is not a JSON object`);
  }
  const manifest = doc.manifest;
  if (!manifest || typeof manifest !== 'object' || Array.isArray(manifest)) {
    refuse(`'${filePath}' has no manifest object`);
  }
  if (manifest.schema_version !== 1) {
    refuse(`'${filePath}' has unsupported schema_version '${String(manifest.schema_version)}'`);
  }
  const id = manifest.id;
  if (!isSafeThemeId(id)) {
    refuse(`'${filePath}' has invalid theme id '${String(id)}'`);
  }
  if (!allowedIds.has(id)) {
    refuse(`'${id}' (${filePath}) is not listed in bundled-themes.json`);
  }
  if (!doc.theme || typeof doc.theme !== 'object' || Array.isArray(doc.theme)) {
    refuse(`'${filePath}' has no theme object`);
  }
  return { id, bytes };
}

function main() {
  const { outDir, listPath, files } = parseArgs(process.argv.slice(2));
  const allowedIds = loadAllowedIds(listPath);
  const seen = new Set();
  const validated = [];

  for (const file of files) {
    const entry = validatePackFile(file, allowedIds);
    if (seen.has(entry.id)) {
      refuse(`duplicate theme pack id '${entry.id}'`);
    }
    seen.add(entry.id);
    validated.push(entry);
  }

  fs.mkdirSync(outDir, { recursive: true });
  for (const { id, bytes } of validated) {
    const dest = path.join(outDir, `${id}${PACK_FILE_SUFFIX}`);
    const tmp = path.join(outDir, `.${id}.${process.pid}.tmp`);
    try {
      fs.writeFileSync(tmp, bytes);
      fs.renameSync(tmp, dest);
    } catch (err) {
      try {
        fs.unlinkSync(tmp);
      } catch {
        // Ignore cleanup errors for missing temp files.
      }
      refuse(`cannot write '${dest}': ${err.message}`);
    }
    process.stdout.write(`bundled ${id} -> ${dest} (${bytes.length} bytes)\n`);
  }
}

main();
