#!/usr/bin/env node
/**
 * Compiles every shipped flow definition (`definitions/flows/*.json`) with the
 * TypeScript flow compiler (`compileConfigToGraph` in
 * `packages/domain/src/flowEngineClass.ts`), reduces each graph to the fields
 * both compilers must agree on, and writes `tests/fixtures/compiled-flows/<flow_id>.json`.
 *
 * These golden fixture files are the shared contract between the TypeScript
 * compiler (`TurnRoundFlowEngineClass.compileConfigToGraph`) and the Rust
 * compiler (`TurnRoundFlowEngine::compile_config_to_graph`): the Rust
 * comparison test will compare against these same checked-in files to guarantee
 * parity.
 *
 * Requires Node >= 22.18 (uses `node:module` `registerHooks` and native
 * unflagged TypeScript type stripping).
 */
import {
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { registerHooks } from 'node:module';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = resolve(import.meta.dirname, '..');

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier === '@prometheon/contracts') {
      return {
        shortCircuit: true,
        url: pathToFileURL(
          join(root, 'packages', 'contracts', 'src', 'index.ts'),
        ).href,
      };
    }
    if (specifier === '@prometheon/domain') {
      return {
        shortCircuit: true,
        url: pathToFileURL(
          join(root, 'packages', 'domain', 'src', 'index.ts'),
        ).href,
      };
    }
    if (
      (specifier.startsWith('./') || specifier.startsWith('../')) &&
      context.parentURL?.startsWith('file://')
    ) {
      const parentDir = dirname(fileURLToPath(context.parentURL));
      const basePath = resolve(parentDir, specifier);
      for (const candidate of [
        `${basePath}.ts`,
        `${basePath}.tsx`,
        join(basePath, 'index.ts'),
      ]) {
        if (existsSync(candidate)) {
          return { shortCircuit: true, url: pathToFileURL(candidate).href };
        }
      }
    }
    return nextResolve(specifier, context);
  },
});

const { parseFlowConfigFile } = await import(
  pathToFileURL(
    join(root, 'packages', 'domain', 'src', 'harnessApiClient.ts'),
  ).href
);
const { turnRoundFlowEngine } = await import(
  pathToFileURL(
    join(root, 'packages', 'domain', 'src', 'flowEngineClass.ts'),
  ).href
);
const { reduceCompiledFlowSnapshot } = await import(
  pathToFileURL(
    join(root, 'packages', 'domain', 'src', 'testing', 'compiledFlowGolden.ts'),
  ).href
);

const flowsDir = join(root, 'definitions', 'flows');
const outDir = join(root, 'tests', 'fixtures', 'compiled-flows');
mkdirSync(outDir, { recursive: true });

const flowFiles = readdirSync(flowsDir)
  .filter((name) => name.endsWith('.json'))
  .sort();

const expectedNames = new Set();
for (const filename of flowFiles) {
  const raw = readFileSync(join(flowsDir, filename), 'utf8');
  const config = parseFlowConfigFile(JSON.parse(raw), filename);
  const compiled = turnRoundFlowEngine.compileConfigToGraph(config);
  const snapshot = reduceCompiledFlowSnapshot(compiled);
  const outName = `${snapshot.flow_id}.json`;
  expectedNames.add(outName);
  writeFileSync(
    join(outDir, outName),
    `${JSON.stringify(snapshot, null, 2)}\n`,
    'utf8',
  );
}

for (const existing of readdirSync(outDir)) {
  if (existing.endsWith('.json') && !expectedNames.has(existing)) {
    rmSync(join(outDir, existing));
  }
}

console.log(
  `Exported ${String(expectedNames.size)} compiled flow golden fixtures to tests/fixtures/compiled-flows/.`,
);
