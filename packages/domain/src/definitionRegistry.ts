import type {
  AgentProfile,
  FlowConfigFile,
  FlowGraph,
  SessionTemplateDocument,
} from '@prometheon/contracts';
import { parseAndValidateAgentConfigJson } from './agentConfigValidator';
import { loadBundledHarnessMap } from './bundledHarnesses';
import {
  applyWorkspaceRepoPathOverride,
  parseAndValidateFlowConfigJson,
  parseAndValidateSessionTemplateJson,
} from './definitionParsers';
import type { DefinitionRegistry, RegisteredAgentEntry } from './definitionParsers';
import { createDefinitionRegistryWithSources } from './definitionRegistryCore';
import { turnRoundFlowEngine } from './flowEngineClass';
import {
  BUNDLED_AGENT_DEFINITION_FILES,
  BUNDLED_FLOW_DEFINITION_FILES,
  BUNDLED_SESSION_DEFINITION_FILES,
} from './generatedDefinitions';

export type {
  DefinitionRegistry,
  ExportFlowOptions,
  ParseAgentConfigResult,
  ParseFlowConfigOptions,
  ParseFlowConfigResult,
  ParseFlowTreeBundleResult,
  ParseSessionTemplateResult,
  RegisterFlowOptions,
} from './definitionParsers';
export { parseAndValidateAgentConfigJson } from './agentConfigValidator';
export {
  FLOW_TREE_BUNDLE_SCHEMA_VERSION,
  MAX_BUNDLE_FLOWS,
  agentConfigFileToProfile,
  computeSessionTemplateHasCardsContract,
  definitionVersionError,
  exportAgentProfileJson,
  findConditionProblem,
  findSecretPatternMatches,
  parseAndValidateFlowConfigJson,
  parseAndValidateFlowTreeBundleJson,
  parseAndValidateSessionTemplateJson,
  parseSessionTemplateConfigFile,
  parseSessionTemplateDocument,
  parseSessionTemplateTurnDef,
  validateStepCheckFields,
  validateStepTransitionFields,
} from './definitionParsers';
export { createEmptyDefinitionRegistry } from './definitionRegistryCore';
export {
  parseHarnessEstimateDefaults,
  parseSubAgentTokenAccounting,
} from './harnessDefinitionParser';

function loadBuiltInRegisteredAgentEntries(
  nowUtcMs?: number,
): readonly RegisteredAgentEntry[] {
  const cliEntries: RegisteredAgentEntry[] = [];
  const configEntries: RegisteredAgentEntry[] = [];

  for (const entry of BUNDLED_AGENT_DEFINITION_FILES) {
    const result = parseAndValidateAgentConfigJson(entry.rawJson, nowUtcMs);
    if (!result.ok) {
      throw new Error(
        `Invalid bundled agent definition "${entry.fileName}": ${result.errors.join('; ')}`,
      );
    }
    const record: RegisteredAgentEntry = {
      config: result.config,
      profile: result.profile,
      isBuiltIn: true,
    };
    if (result.profile.ui_meta?.backing_kind === 'CliHarnessClass') {
      cliEntries.push(record);
    } else {
      configEntries.push(record);
    }
  }

  return [...cliEntries, ...configEntries];
}

export function loadBuiltInStarterAgents(
  nowUtcMs: number = Date.now(),
): readonly AgentProfile[] {
  return loadBuiltInRegisteredAgentEntries(nowUtcMs).map(
    (entry) => entry.profile,
  );
}

export function createStarterAgents(
  nowUtcMs: number = Date.now(),
): readonly AgentProfile[] {
  return loadBuiltInStarterAgents(nowUtcMs);
}

export function loadBuiltInFlowConfigDefinitions(
  repoPath?: string,
): readonly FlowConfigFile[] {
  const configs: FlowConfigFile[] = [];

  for (const entry of BUNDLED_FLOW_DEFINITION_FILES) {
    const result = parseAndValidateFlowConfigJson(entry.rawJson);
    if (!result.ok) {
      throw new Error(
        `Invalid bundled flow definition "${entry.fileName}": ${result.errors.join('; ')}`,
      );
    }
    configs.push(applyWorkspaceRepoPathOverride(result.config, repoPath));
  }

  return configs;
}

export function loadBuiltInFlowGraphTemplates(
  repoPath?: string,
): readonly FlowGraph[] {
  return loadBuiltInFlowConfigDefinitions(repoPath).map((config) =>
    turnRoundFlowEngine.compileConfigToGraph(config),
  );
}

export function listBuiltInSessionTemplates(
  agents?: readonly AgentProfile[],
  flows?: readonly FlowGraph[],
): readonly SessionTemplateDocument[] {
  const resolvedAgents = agents ?? loadBuiltInStarterAgents();
  const resolvedFlows = flows ?? loadBuiltInFlowGraphTemplates();
  const docs: SessionTemplateDocument[] = [];

  for (const entry of BUNDLED_SESSION_DEFINITION_FILES) {
    const result = parseAndValidateSessionTemplateJson(
      entry.rawJson,
      resolvedAgents,
      resolvedFlows,
    );
    if (!result.ok) {
      throw new Error(
        `Invalid bundled session template "${entry.fileName}": ${result.errors.join('; ')}`,
      );
    }
    docs.push(result.document);
  }

  return docs;
}

export function createDefinitionRegistry(): DefinitionRegistry {
  return createDefinitionRegistryWithSources({
    loadHarnesses: loadBundledHarnessMap,
    loadAgents: loadBuiltInRegisteredAgentEntries,
    loadFlows: (): readonly FlowConfigFile[] => loadBuiltInFlowConfigDefinitions(),
    loadSessions: (
      currentAgents: readonly AgentProfile[],
      currentFlows: readonly FlowGraph[],
    ): readonly SessionTemplateDocument[] =>
      listBuiltInSessionTemplates(currentAgents, currentFlows),
  });
}

export const defaultDefinitionRegistry: DefinitionRegistry =
  /*#__PURE__*/ createDefinitionRegistry();
