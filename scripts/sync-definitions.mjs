#!/usr/bin/env node
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '..');
const defsRoot = path.join(repoRoot, 'definitions');
const outPath = path.join(repoRoot, 'packages', 'domain', 'src', 'generatedDefinitions.ts');

function readDirJsonMap(subdir) {
  const dir = path.join(defsRoot, subdir);
  if (!fs.existsSync(dir)) {
    return [];
  }
  const files = fs
    .readdirSync(dir)
    .filter((f) => f.endsWith('.json'))
    .sort();
  return files.map((file) => ({
    fileName: `${subdir}/${file}`,
    rawJson: fs.readFileSync(path.join(dir, file), 'utf8'),
  }));
}

const agentDefs = readDirJsonMap('agents');
const flowDefs = readDirJsonMap('flows');
const sessionDefs = readDirJsonMap('sessions');

const lines = [
  '// Auto-synced from definitions/{agents,flows,sessions}/*.json via scripts/sync-definitions.mjs.',
  '// Do not edit hardcoded definitions here — edit or add JSON files under definitions/ instead.',
  '',
  'export interface BundledDefinitionEntry {',
  '  readonly fileName: string;',
  '  readonly rawJson: string;',
  '}',
  '',
  `export const BUNDLED_AGENT_DEFINITION_FILES: readonly BundledDefinitionEntry[] = ${JSON.stringify(agentDefs, null, 2)};`,
  '',
  `export const BUNDLED_FLOW_DEFINITION_FILES: readonly BundledDefinitionEntry[] = ${JSON.stringify(flowDefs, null, 2)};`,
  '',
  `export const BUNDLED_SESSION_DEFINITION_FILES: readonly BundledDefinitionEntry[] = ${JSON.stringify(sessionDefs, null, 2)};`,
  '',
];

const rendered = lines.join('\n');
const checkOnly = process.argv.includes('--check');

if (checkOnly) {
  const existing = fs.existsSync(outPath) ? fs.readFileSync(outPath, 'utf8') : '';
  if (existing !== rendered) {
    console.error('generatedDefinitions.ts is out of sync with definitions/*.json. Run: node scripts/sync-definitions.mjs');
    process.exit(1);
  }
  process.exit(0);
}

fs.writeFileSync(outPath, rendered, 'utf8');
