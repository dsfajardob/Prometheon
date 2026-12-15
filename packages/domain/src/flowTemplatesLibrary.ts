import type {
  FlowConfigFile,
  FlowGraph,
  FlowValue,
} from '@prometheon/contracts';
import {
  loadBuiltInFlowConfigDefinitions,
  loadBuiltInFlowGraphTemplates,
} from './definitionRegistry';
import { turnRoundFlowEngine } from './flowEngineClass';

let generatedIdCounter = 0;

function nextUniqueSuffix(): string {
  generatedIdCounter += 1;
  return `${Date.now().toString(36)}-${String(generatedIdCounter)}`;
}

function makeWorkspaceValue(repoPath: string): FlowValue {
  return {
    Workspace: {
      repo_root: repoPath,
      commit_sha: 'HEAD',
      hidden_ref: 'HEAD',
      diff_asset: null,
    },
  };
}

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

export function instantiateFlowFromTemplate(
  template: FlowGraph,
  customName?: string,
): FlowGraph {
  const trimmedName = customName?.trim() ?? '';
  const resolvedName = trimmedName.length > 0 ? trimmedName : template.name;
  const normalized = turnRoundFlowEngine.ensureStartAndEndNodes(template);
  const duplicated = turnRoundFlowEngine.duplicateFlowGraph(normalized, {
    asTemplate: false,
    customName: resolvedName,
  });

  return {
    ...duplicated,
    ui_meta: {
      turns: duplicated.ui_meta?.turns ?? [],
      is_template: false,
      template_badge: duplicated.ui_meta?.template_badge ?? null,
      rounds: duplicated.ui_meta?.rounds ?? [],
      active_round_id: duplicated.ui_meta?.active_round_id ?? null,
      engine_class:
        duplicated.ui_meta?.engine_class ?? turnRoundFlowEngine.className,
      config_file_path:
        duplicated.ui_meta?.config_file_path ?? `flows/${duplicated.id}.json`,
    },
  };
}

export function createBlankTurnAwareFlow(
  name?: string,
  repoPath?: string,
): FlowGraph {
  const trimmedName = name?.trim() ?? '';
  const resolvedName = trimmedName.length > 0 ? trimmedName : 'Untitled Flow';
  const resolvedRepo = repoPath ?? '.';
  const flowId = `flow-${nextUniqueSuffix()}`;

  const config: FlowConfigFile = {
    schema_version: 1,
    flow_id: flowId,
    name: resolvedName,
    description: 'Custom step-DAG flow graph.',
    is_template: false,
    template_badge: null,
    engine_class: turnRoundFlowEngine.className,
    start_node: {
      node_id: 'node-start',
      label: 'Start',
      position: { x: 20, y: 120 },
    },
    end_node: {
      node_id: 'node-end',
      label: 'End',
      position: { x: 744, y: 120 },
    },
    rounds: [],
    turns: [
      {
        id: 'turn_1_spec',
        order_index: 1,
        title: '1 Spec',
        description: 'Initial step — add agents or loops here',
        output_name: 'spec',
        output_kind: 'Text',
        conversation_turns: null,
      },
    ],
    inputs: [
      {
        node_id: 'input-workspace',
        label: 'Workspace',
        media_kind: 'Workspace',
        value: makeWorkspaceValue(resolvedRepo),
        turn_id: null,
        position: { x: 164, y: 96 },
      },
    ],
    agents: [],
    loops: [],
    connections: [],
  };

  return turnRoundFlowEngine.compileConfigToGraph(config);
}
