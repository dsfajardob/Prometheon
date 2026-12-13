#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';

const root = resolve(import.meta.dirname, '..');
const cargoBin = join(homedir(), '.cargo', 'bin');
const pathSep = process.platform === 'win32' ? ';' : ':';
const envPath = process.env.PATH ?? '';
const augmentedPath = existsSync(cargoBin) && !envPath.includes(cargoBin)
  ? `${cargoBin}${pathSep}${envPath}`
  : envPath;

const result = spawnSync(
  'cargo',
  [
    'run',
    '--quiet',
    '--manifest-path',
    join(root, 'crates', 'flow-contracts', 'Cargo.toml'),
    '--bin',
    'export-types',
    '--',
    join(root, 'packages', 'contracts', 'src', 'bindings.ts'),
    '--check',
  ],
  {
    cwd: root,
    stdio: 'inherit',
    env: {
      ...process.env,
      PATH: augmentedPath,
    },
  },
);

if (result.error) {
  console.error('Failed to invoke cargo:', result.error.message);
  process.exit(1);
}

process.exit(result.status ?? 1);
