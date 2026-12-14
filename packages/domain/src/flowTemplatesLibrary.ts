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

function findBuiltInFlowConfigOrThrow(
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

export function createSoftwareFactoryConfigDefinition(
  repoPath?: string,
): FlowConfigFile {
  return findBuiltInFlowConfigOrThrow('tpl_software_factory', repoPath);
}

export function createNanoBananaStudioConfigDefinition(
  repoPath?: string,
): FlowConfigFile {
  return findBuiltInFlowConfigOrThrow('tpl_nano_banana_studio', repoPath);
}

export function createCodeVerificationLoopConfigDefinition(
  repoPath?: string,
): FlowConfigFile {
  return findBuiltInFlowConfigOrThrow('tpl_code_qa_loop', repoPath);
}

export function createDirectCliHarnessConfigDefinition(
  repoPath?: string,
): FlowConfigFile {
  return findBuiltInFlowConfigOrThrow('tpl_direct_cli_harness', repoPath);
}

export function createSoftwareFactoryTemplateFlow(
  repoPath?: string,
): FlowGraph {
  return turnRoundFlowEngine.compileConfigToGraph(
    createSoftwareFactoryConfigDefinition(repoPath),
  );
}

export function createNanoBananaStudioTemplateFlow(
  repoPath?: string,
): FlowGraph {
  return turnRoundFlowEngine.compileConfigToGraph(
    createNanoBananaStudioConfigDefinition(repoPath),
  );
}

export function createCodeVerificationLoopTemplateFlow(
  repoPath?: string,
): FlowGraph {
  return turnRoundFlowEngine.compileConfigToGraph(
    createCodeVerificationLoopConfigDefinition(repoPath),
  );
}

export function createDirectCliHarnessTemplateFlow(
  repoPath?: string,
): FlowGraph {
  return turnRoundFlowEngine.compileConfigToGraph(
    createDirectCliHarnessConfigDefinition(repoPath),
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

  const existingRounds = duplicated.ui_meta?.rounds ?? [];
  if (existingRounds.length > 0) {
    return duplicated;
  }

  const starterTurnIds = (duplicated.ui_meta?.turns ?? []).map(
    (turn) => turn.id,
  );
  const defaultRound = {
    id: 'round_1',
    order_index: 1,
    short_label: 'R1',
    title: 'Round 1',
    turn_ids: starterTurnIds,
    auto_advance: true,
  };

  return {
    ...duplicated,
    ui_meta: {
      turns: duplicated.ui_meta?.turns ?? [],
      is_template: false,
      template_badge: duplicated.ui_meta?.template_badge ?? null,
      rounds: [defaultRound],
      active_round_id: defaultRound.id,
      engine_class:
        duplicated.ui_meta?.engine_class ?? turnRoundFlowEngine.className,
      config_file_path:
        duplicated.ui_meta?.config_file_path ?? `flows/${duplicated.id}.json`,
    },
  };
}

export function createBlankTurnAwareFlow(name?: string): FlowGraph {
  const trimmedName = name?.trim() ?? '';
  const resolvedName = trimmedName.length > 0 ? trimmedName : 'Untitled Flow';
  const flowId = `flow-${nextUniqueSuffix()}`;

  const config: FlowConfigFile = {
    schema_version: 1,
    flow_id: flowId,
    name: resolvedName,
    description: 'Custom turn-aware flow graph.',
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
      position: { x: 500, y: 120 },
    },
    rounds: [
      {
        id: 'round_1',
        order_index: 1,
        short_label: 'R1',
        title: 'Round 1 · Initial Pass',
        turn_ids: ['turn_1_spec'],
        auto_advance: true,
      },
    ],
    turns: [
      {
        id: 'turn_1_spec',
        order_index: 1,
        title: '1 Spec',
        description: 'Initial turn — add inputs or agents here',
      },
    ],
    inputs: [
      {
        node_id: 'input-workspace',
        label: 'Workspace',
        media_kind: 'Workspace',
        value: makeWorkspaceValue('.'),
        turn_id: 'turn_1_spec',
        position: { x: 200, y: 100 },
      },
    ],
    agents: [],
    loops: [],
    connections: [],
  };

  return turnRoundFlowEngine.compileConfigToGraph(config);
}
