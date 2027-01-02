import type { FlowConfigFile, FlowGraph } from '@prometheon/contracts';
import {
  loadBuiltInFlowConfigDefinitions,
  loadBuiltInFlowGraphTemplates,
} from './definitionRegistry';
import { turnRoundFlowEngine } from './flowEngineClass';

export {
  createBlankTurnAwareFlow,
  getFlowTemplatePrerequisites,
  getFlowTemplateSortIndex,
  instantiateFlowFromTemplate,
  instantiateTemplateWithFallback,
  sortFlowTemplates,
} from './flowTemplateHelpers';

export function findBuiltInFlowConfigDefinition(
  flowId: string,
  repoPath?: string,
): FlowConfigFile {
  const found = loadBuiltInFlowConfigDefinitions(repoPath).find(
    (def) => def.flow_id === flowId,
  );
  if (found === undefined) {
    throw new Error(`Missing bundled flow template definition "${flowId}".`);
  }
  return found;
}

export function findBuiltInFlowGraphTemplate(
  flowId: string,
  repoPath?: string,
): FlowGraph {
  return turnRoundFlowEngine.compileConfigToGraph(
    findBuiltInFlowConfigDefinition(flowId, repoPath),
  );
}

export function listBuiltInFlowConfigDefinitions(
  repoPath?: string,
): readonly FlowConfigFile[] {
  return loadBuiltInFlowConfigDefinitions(repoPath);
}

export function listBuiltInFlowGraphTemplates(
  repoPath?: string,
): readonly FlowGraph[] {
  return loadBuiltInFlowGraphTemplates(repoPath);
}
