import type {
  AgentProfile,
  FlowConfigFile,
  FlowGraph,
  HarnessCommandSpec,
  HarnessDefinitionFile,
  HarnessId,
  SessionTemplateDocument,
} from '@prometheon/contracts';
import { parseAndValidateAgentConfigJson } from './agentConfigValidator';
import {
  agentConfigFileToProfile,
  applyWorkspaceRepoPathOverride,
  buildExportableAgentConfigFile,
  computeSessionTemplateHasCardsContract,
  parseAndValidateFlowConfigJson,
  parseAndValidateSessionTemplateJson,
} from './definitionParsers';
import type {
  DefinitionRegistry,
  DefinitionRegistrySources,
  ExportFlowOptions,
  ParseAgentConfigResult,
  ParseFlowConfigResult,
  ParseSessionTemplateResult,
  RegisterFlowOptions,
  RegisteredAgentEntry,
} from './definitionParsers';
import { turnRoundFlowEngine } from './flowEngineClass';
import { harnessCommandDefToSpec } from './harnessDefinitionParser';

export function createDefinitionRegistryWithSources(
  sources: DefinitionRegistrySources,
): DefinitionRegistry {
  let harnessesInitialized = false;
  let agentsInitialized = false;
  let flowsInitialized = false;
  let sessionsInitialized = false;

  const harnessesById = new Map<string, HarnessDefinitionFile>();
  const agentsById = new Map<string, RegisteredAgentEntry>();
  const flowTemplatesById = new Map<string, FlowConfigFile>();
  const createdFlowsById = new Map<string, FlowConfigFile>();
  const sessionTemplatesById = new Map<string, SessionTemplateDocument>();

  const ensureHarnessesLoaded = (): void => {
    if (harnessesInitialized) {
      return;
    }
    harnessesInitialized = true;
    if (sources.loadHarnesses !== undefined) {
      for (const [id, definition] of sources.loadHarnesses()) {
        harnessesById.set(id, definition);
      }
    }
  };

  const ensureAgentsLoaded = (nowUtcMs?: number): void => {
    if (agentsInitialized) {
      return;
    }
    agentsInitialized = true;
    if (sources.loadAgents !== undefined) {
      for (const item of sources.loadAgents(nowUtcMs)) {
        agentsById.set(item.config.agent_id, item);
      }
    }
  };

  const ensureFlowsLoaded = (): void => {
    if (flowsInitialized) {
      return;
    }
    flowsInitialized = true;
    if (sources.loadFlows !== undefined) {
      for (const config of sources.loadFlows()) {
        if (config.is_template) {
          flowTemplatesById.set(config.flow_id, config);
        } else {
          createdFlowsById.set(config.flow_id, config);
        }
      }
    }
  };

  const listAgents = (nowUtcMs?: number): readonly AgentProfile[] => {
    ensureAgentsLoaded(nowUtcMs);
    const profiles: AgentProfile[] = [];
    for (const entry of agentsById.values()) {
      profiles.push(
        entry.isBuiltIn && nowUtcMs !== undefined
          ? agentConfigFileToProfile(entry.config, nowUtcMs)
          : entry.profile,
      );
    }
    return profiles;
  };

  const listFlowTemplates = (repoPath?: string): readonly FlowGraph[] => {
    ensureFlowsLoaded();
    const graphs: FlowGraph[] = [];
    for (const config of flowTemplatesById.values()) {
      const resolved = applyWorkspaceRepoPathOverride(config, repoPath);
      graphs.push(turnRoundFlowEngine.compileConfigToGraph(resolved));
    }
    return graphs;
  };

  const listCreatedFlows = (repoPath?: string): readonly FlowGraph[] => {
    ensureFlowsLoaded();
    const graphs: FlowGraph[] = [];
    for (const config of createdFlowsById.values()) {
      const resolved = applyWorkspaceRepoPathOverride(config, repoPath);
      graphs.push(turnRoundFlowEngine.compileConfigToGraph(resolved));
    }
    return graphs;
  };

  const ensureSessionsLoaded = (): void => {
    if (sessionsInitialized) {
      return;
    }
    sessionsInitialized = true;
    if (sources.loadSessions !== undefined) {
      const currentAgents = listAgents();
      const currentFlows = [...listFlowTemplates(), ...listCreatedFlows()];
      for (const document of sources.loadSessions(currentAgents, currentFlows)) {
        sessionTemplatesById.set(document.template_id, document);
      }
    }
  };

  return {
    getHarness(harnessId: HarnessId): HarnessDefinitionFile | undefined {
      ensureHarnessesLoaded();
      return harnessesById.get(harnessId);
    },

    listHarnesses(): readonly HarnessDefinitionFile[] {
      ensureHarnessesLoaded();
      return [...harnessesById.values()];
    },

    listHarnessCommands(harnessId: HarnessId): readonly HarnessCommandSpec[] {
      ensureHarnessesLoaded();
      const def = harnessesById.get(harnessId);
      return def !== undefined
        ? def.commands.map((cmd) => harnessCommandDefToSpec(def.binary_name, cmd))
        : [];
    },

    listAgents,
    listFlowTemplates,
    listCreatedFlows,

    listSessionTemplates(): readonly SessionTemplateDocument[] {
      ensureSessionsLoaded();
      const currentAgents = listAgents();
      const currentFlows = [...listFlowTemplates(), ...listCreatedFlows()];
      const docs: SessionTemplateDocument[] = [];
      for (const doc of sessionTemplatesById.values()) {
        docs.push({
          ...doc,
          has_cards_contract: computeSessionTemplateHasCardsContract(
            doc.config,
            currentAgents,
            currentFlows,
          ),
        });
      }
      return docs;
    },

    registerAgentJson(rawJson: string, tsMs?: number): ParseAgentConfigResult {
      ensureAgentsLoaded(tsMs);
      const result = parseAndValidateAgentConfigJson(rawJson, tsMs);
      if (!result.ok) {
        return result;
      }
      agentsById.set(result.config.agent_id, {
        config: result.config,
        profile: result.profile,
        isBuiltIn: false,
      });
      return result;
    },

    registerFlowJson(
      rawJson: string,
      options?: RegisterFlowOptions,
    ): ParseFlowConfigResult {
      ensureFlowsLoaded();
      const result = parseAndValidateFlowConfigJson(rawJson);
      if (!result.ok) {
        return result;
      }
      const targetIsTemplate = options?.asTemplate ?? result.config.is_template;
      const resolvedConfig: FlowConfigFile =
        targetIsTemplate === result.config.is_template
          ? result.config
          : {
              ...result.config,
              is_template: targetIsTemplate,
            };
      const resolvedGraph: FlowGraph =
        targetIsTemplate === result.config.is_template
          ? result.graph
          : turnRoundFlowEngine.compileConfigToGraph(resolvedConfig);

      if (targetIsTemplate) {
        flowTemplatesById.set(resolvedConfig.flow_id, resolvedConfig);
      } else {
        createdFlowsById.set(resolvedConfig.flow_id, resolvedConfig);
      }

      return {
        ok: true,
        config: resolvedConfig,
        graph: resolvedGraph,
      };
    },

    registerSessionTemplateJson(rawJson: string): ParseSessionTemplateResult {
      ensureSessionsLoaded();
      const currentAgents = listAgents();
      const currentFlows = [...listFlowTemplates(), ...listCreatedFlows()];
      const result = parseAndValidateSessionTemplateJson(
        rawJson,
        currentAgents,
        currentFlows,
      );
      if (!result.ok) {
        return result;
      }
      sessionTemplatesById.set(result.document.template_id, result.document);
      return result;
    },

    exportAgentJson(agent: AgentProfile): string | null {
      ensureHarnessesLoaded();
      const harnessDef =
        agent.runtime.runtime_kind === 'cli_harness'
          ? harnessesById.get(agent.runtime.provider)
          : undefined;
      const config = buildExportableAgentConfigFile(agent, harnessDef);
      if (config === null) {
        return null;
      }
      return JSON.stringify(config, null, 2);
    },

    exportFlowJson(graph: FlowGraph, options?: ExportFlowOptions): string {
      return turnRoundFlowEngine.buildConfigFileDocument(graph, options)
        .raw_json;
    },

    exportSessionTemplateJson(templateId: string): string | null {
      ensureSessionsLoaded();
      const doc = sessionTemplatesById.get(templateId);
      if (doc === undefined) {
        return null;
      }
      return doc.raw_json;
    },

    reset(): void {
      harnessesInitialized = false;
      agentsInitialized = false;
      flowsInitialized = false;
      sessionsInitialized = false;
      harnessesById.clear();
      agentsById.clear();
      flowTemplatesById.clear();
      createdFlowsById.clear();
      sessionTemplatesById.clear();
    },
  };
}

/**
 * Creates a clean runtime `DefinitionRegistry` with no bundled agent, flow, or session payloads.
 * Use this in live daemon-backed contexts instead of `defaultDefinitionRegistry` when you only
 * need dynamic registration/export without pulling ~208 KiB of offline fixture definitions.
 */
export function createEmptyDefinitionRegistry(): DefinitionRegistry {
  return createDefinitionRegistryWithSources({});
}
