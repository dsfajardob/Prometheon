import type {
  AgentProfile,
  FlowGraph,
  SessionTemplateDocument,
} from '@prometheon/contracts';
import type { DefinitionRegistry } from './definitionParsers';

let bundledRegistryPromise: Promise<DefinitionRegistry> | null = null;

/**
 * Lazily loads the bundled offline/test definition registry in an async chunk so production
 * builds with a live daemon do not bundle the ~226 KiB `generatedDefinitions.ts` payload into
 * the eager entry chunk.
 */
export function loadBundledDefinitions(): Promise<DefinitionRegistry> {
  if (bundledRegistryPromise === null) {
    bundledRegistryPromise = import('./definitionRegistry')
      .then((mod) => mod.defaultDefinitionRegistry)
      .catch((err: unknown) => {
        bundledRegistryPromise = null;
        throw err;
      });
  }
  return bundledRegistryPromise;
}

export async function loadBundledStarterAgents(
  nowUtcMs?: number,
): Promise<readonly AgentProfile[]> {
  const registry = await loadBundledDefinitions();
  return registry.listAgents(nowUtcMs);
}

export async function loadBundledFlowTemplates(
  repoPath?: string,
): Promise<readonly FlowGraph[]> {
  const registry = await loadBundledDefinitions();
  return registry.listFlowTemplates(repoPath);
}

export async function loadBundledCreatedFlows(
  repoPath?: string,
): Promise<readonly FlowGraph[]> {
  const registry = await loadBundledDefinitions();
  return registry.listCreatedFlows(repoPath);
}

export async function loadBundledSessionTemplates(): Promise<
  readonly SessionTemplateDocument[]
> {
  const registry = await loadBundledDefinitions();
  return registry.listSessionTemplates();
}
