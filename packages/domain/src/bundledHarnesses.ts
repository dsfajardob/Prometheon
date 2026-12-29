import type { HarnessDefinitionFile, HarnessId } from '@prometheon/contracts';
import { BUNDLED_HARNESS_DEFINITION_FILES } from './generatedHarnesses';
import { parseHarnessDefinitionObject } from './harnessDefinitionParser';
import { expectRecord } from './wireHelpers';

let cachedBundledHarnesses: ReadonlyMap<string, HarnessDefinitionFile> | null = null;

function parseJsonUnknown(rawJson: string): unknown {
  const parsed: unknown = JSON.parse(rawJson);
  return parsed;
}

export function loadBundledHarnessMap(): Map<string, HarnessDefinitionFile> {
  const harnesses = new Map<string, HarnessDefinitionFile>();
  for (const entry of BUNDLED_HARNESS_DEFINITION_FILES) {
    const parsed = expectRecord(
      parseJsonUnknown(entry.rawJson),
      entry.fileName,
    );
    const definition = parseHarnessDefinitionObject(parsed);
    harnesses.set(definition.harness_id, definition);
  }
  return harnesses;
}

function getCachedBundledHarnesses(): ReadonlyMap<string, HarnessDefinitionFile> {
  if (cachedBundledHarnesses === null) {
    cachedBundledHarnesses = loadBundledHarnessMap();
  }
  return cachedBundledHarnesses;
}

export function getBundledHarness(harnessId: HarnessId): HarnessDefinitionFile | undefined {
  return getCachedBundledHarnesses().get(harnessId);
}

export function listBundledHarnesses(): readonly HarnessDefinitionFile[] {
  return [...getCachedBundledHarnesses().values()];
}
