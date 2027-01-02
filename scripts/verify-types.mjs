#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { homedir } from 'node:os';
import { delimiter, join, resolve } from 'node:path';

const root = resolve(import.meta.dirname, '..');
const cargoName = process.platform === 'win32' ? 'cargo.exe' : 'cargo';
const cargoBin = join(homedir(), '.cargo', 'bin');
const cargoExe = join(cargoBin, cargoName);
const envPath = process.env.PATH ?? '';
const pathEntries = envPath.split(delimiter).filter((entry) => entry.length > 0);
const cargoOnPath = pathEntries.find((dir) => existsSync(join(dir, cargoName)));
const preferredBin = cargoOnPath ?? (existsSync(cargoExe) ? cargoBin : null);
const cargoCommand = preferredBin !== null ? join(preferredBin, cargoName) : 'cargo';
const augmentedPath = preferredBin !== null
  ? [preferredBin, ...pathEntries.filter((entry) => entry !== preferredBin)].join(delimiter)
  : envPath;

const result = spawnSync(
  cargoCommand,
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
