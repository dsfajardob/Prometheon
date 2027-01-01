/// <reference types="node" />
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { CANONICAL_PORTS, describeNodeAgent } from '@prometheon/contracts';
import type {
  AgentConfigFile,
  AgentConfigFileDocument,
  AgentOverride,
  AgentProfile,
  AssetWorkerConfig,
  CodeNodeTestRunRequest,
  CodeNodeTestRunResponse,
  CustomAgentContractInput,
  CustomAgentContractOutput,
  FallbackEntry,
  FlowAgentBindingDef,
  FlowCodeBindingDef,
  FlowConfigFile,
  FlowConfigFileDocument,
  FlowConnectionDef,
  FlowEndpointNodeDef,
  FlowGraph,
  FlowInputBindingDef,
  FlowInterfaceDef,
  FlowLoopBindingDef,
  FlowRepeat,
  FlowNode,
  FlowOverviewResponse,
  FlowRouterBindingDef,
  FlowSubFlowBindingDef,
  FlowSettings,
  FlowSummary,
  FlowTalkLineDef,
  FlowTurnDef,
  InvocationBudgets,
  LoopGuardConfig,
  LoopPolicy,
  NodeAgentState,
  OutputKind,
  PluginOverride,
  SessionTemplateConfigFile,
  SessionTemplateTurnDef,
  TurnOutputSpec,
} from '@prometheon/contracts';
import { createFlowApiClient, parseAgentOverride, parseFlowGraph, parseFlowRepeat, parseFlowTurnDef, parseNodeKind, parsePluginOverrides } from './apiClient';
import { cloneTurnDef } from './flowConfigHelpers';
import { mayCarryStopsYolo } from './reviewAdvisers';
import {
  agentConfigFileToProfile,
  exportAgentProfileJson,
  parseAndValidateAgentConfigJson,
  parseAndValidateFlowConfigJson,
  parseSessionTemplateConfigFile,
  validateStepTransitionFields,
} from './definitionRegistry';
import { useFlowGraphStore } from './flowGraphStore';
import {
  autoLayoutFlowGraph,
  deriveDefaultStepOutputName,
  formatFlowStepOutputBadge,
  getFlowEngineClass,
  getNodeCardDimensions,
  hasNodeCardOverlap,
  INTER_BLOCK_GAP_X,
  INTER_ROW_CORRIDOR_Y,
  resolveFlowStepOutputSpec,
  TURN_GROUP_CONSULT_FOOTER_HEIGHT,
  TURN_GROUP_MIN_HEIGHT,
  TURN_GROUP_MIN_WIDTH,
  TURN_GROUP_PAD_BOTTOM,
  TURN_GROUP_PAD_TOP,
  turnRoundFlowEngine,
  TurnRoundFlowEngineClass,
} from './flowEngineClass';
import type { TurnContainerLayout } from './flowEngineClass';
import { reduceCompiledFlowSnapshot } from './testing';
import {
  createBlankTurnAwareFlow,
  findBuiltInFlowGraphTemplate,
  instantiateFlowFromTemplate,
  listBuiltInFlowConfigDefinitions,
  listBuiltInFlowGraphTemplates,
} from './flowTemplatesLibrary';
import {
  createHarnessConfigApiClient,
  parseAgentConfigFile,
  parseAgentConfigFileDocument,
  parseFlowConfigFile,
  parseFlowConfigFileDocument,
  scanFlowConfigExportWarnings,
} from './harnessApiClient';
import { detectLoopExecutionGroups, ESTIMATED_NODE_CARD_HEIGHT } from './loopGroups';
import { createStarterAgents } from './sessionRules';
import { validateFlowGraph } from './validation';

function rectsOverlap(a: TurnContainerLayout, b: TurnContainerLayout): boolean {
  return (
    a.x < b.x + b.width &&
    a.x + a.width > b.x &&
    a.y < b.y + b.height &&
    a.y + a.height > b.y
  );
}

function rectGap(a: TurnContainerLayout, b: TurnContainerLayout): number {
  const gapX = Math.max(a.x - (b.x + b.width), b.x - (a.x + a.width));
  const gapY = Math.max(a.y - (b.y + b.height), b.y - (a.y + a.height));
  return Math.max(gapX, gapY);
}

/** Every field of a repeat set: a field a parser or a copy drops fails a deep equality. */
const FULL_INTERFACE: Required<FlowInterfaceDef> = {
  takes: [{ name: 'way', field_type: 'text', required: true, description: 'How to draw it' }],
  returns: [{ name: 'brief', source: 'given.way', field_type: 'text', description: 'The way it was drawn' }],
};

const FULL_REPEAT: Required<FlowRepeat> = {
  mode: { kind: 'until_stopped', max_rounds: 20 }, delay_secs: 30, on_failed_step: 'go_on',
  rules: [{ when: 'risk.verdict == "fail"', ends: 'round', reason: 'Rejected: {risk.findings}' }],
  max_duration_ms: 3_600_000, max_tokens: 200_000,
};

function isRecordForTest(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

describe('TurnRoundFlowEngineClass & declarative FlowConfigFile architecture', () => {
  it('registers singleton TurnRoundFlowEngineClass and resolves via getFlowEngineClass', () => {
    expect(turnRoundFlowEngine).toBeInstanceOf(TurnRoundFlowEngineClass);
    expect(turnRoundFlowEngine.className).toBe('TurnRoundFlowEngine');
    expect(getFlowEngineClass()).toBe(turnRoundFlowEngine);
    expect(getFlowEngineClass('TurnRoundFlowEngine')).toBe(turnRoundFlowEngine);
  });

  it('ensureStartAndEndNodes adds Start left of leftmost node and End right of rightmost node while preserving edges', () => {
    const baseParallel = findBuiltInFlowGraphTemplate(
      'tpl_parallel_fanout',
      '/tmp/repo',
    );
    const parallel: FlowGraph = {
      ...baseParallel,
      nodes: baseParallel.nodes.filter(
        (n) => !('Start' in n.kind) && !('End' in n.kind),
      ),
      edges: baseParallel.edges.filter((e) => e.source_node !== 'node-start'),
    };
    const originalEdges = parallel.edges;

    const ensured = turnRoundFlowEngine.ensureStartAndEndNodes(parallel);
    const startNode = ensured.nodes.find((n) => 'Start' in n.kind);
    const endNode = ensured.nodes.find((n) => 'End' in n.kind);

    expect(startNode).toBeDefined();
    expect(endNode).toBeDefined();
    expect(startNode?.id).toBe('node-start');
    expect(startNode?.label).toBe('Start');
    expect(endNode?.id).toBe('node-end');
    expect(endNode?.label).toBe('End');

    const minExistingX = Math.min(...parallel.nodes.map((n) => n.position.x));
    const maxExistingX = Math.max(...parallel.nodes.map((n) => n.position.x));
    expect(startNode!.position.x).toBeLessThan(minExistingX);
    expect(endNode!.position.x).toBeGreaterThan(maxExistingX);
    expect(ensured.edges).toEqual(originalEdges);
    expect(validateFlowGraph(ensured)).toEqual([]);

    // Idempotent when Start and End already exist
    expect(turnRoundFlowEngine.ensureStartAndEndNodes(ensured)).toBe(ensured);
  });

  it('extractConfigFile, buildConfigFileDocument, compileConfigToGraph, and validateConfigFile round-trip cleanly', () => {
    const sf = findBuiltInFlowGraphTemplate(
      'tpl_software_factory',
      '/tmp/prometheon-repo',
    );
    const config = turnRoundFlowEngine.extractConfigFile(sf);

    expect(config.schema_version).toBe(1);
    expect(config.engine_class).toBe('TurnRoundFlowEngine');
    expect(config.is_template).toBe(true);
    expect(config.start_node.node_id).toBe('node-start');
    expect(config.end_node.node_id).toBe('node-end');
    expect(config.rounds).toHaveLength(0);
    expect(config.turns).toHaveLength(3);
    expect(config.turns[0]?.output_name).toBe('spec');
    expect(config.turns[0]?.output_kind).toBe('Text');
    expect(config.turns[1]?.output_name).toBe('cards');
    expect(config.turns[1]?.output_kind).toBe('Cards');
    expect(config.loops).toHaveLength(1);
    expect(config.loops[0]?.node_id).toBe('dev-loop');
    // The shipped flow talks along talk lines only and checks no step, so a step's conversation
    // turns and its check are round-tripped on a copy whose Spec step declares them, checked by QA.
    const specStep = {
      conversation_turns: 4,
      check_by: 'agent-qa',
      max_check_retries: 2,
      protected_documents: ['docs/product-spec.md'],
      forbid_protected_doc_edits: true,
    };
    const talking: FlowGraph = {
      ...sf,
      ui_meta: {
        ...sf.ui_meta!,
        turns: sf.ui_meta!.turns.map((t, i) =>
          i === 0 ? { ...t, ...specStep } : t,
        ),
      },
    };
    expect(turnRoundFlowEngine.extractConfigFile(talking).turns[0]).toMatchObject(specStep);
    expect(turnRoundFlowEngine.validateConfigFile(config)).toEqual([]);

    const tplDoc = turnRoundFlowEngine.buildConfigFileDocument(sf);
    expect(tplDoc.file_path).toBe('flow-templates/tpl_software_factory.json');
    expect(tplDoc.is_template).toBe(true);
    expect(tplDoc.config.flow_id).toBe('tpl_software_factory');
    expect(JSON.parse(tplDoc.raw_json)).toEqual(tplDoc.config);

    const flowDoc = turnRoundFlowEngine.buildConfigFileDocument(sf, {
      isTemplate: false,
    });
    expect(flowDoc.file_path).toBe('flows/tpl_software_factory.json');
    expect(flowDoc.is_template).toBe(false);

    const recompiled = turnRoundFlowEngine.compileConfigToGraph(config);
    expect(validateFlowGraph(recompiled)).toEqual([]);
    expect(recompiled.ui_meta?.engine_class).toBe('TurnRoundFlowEngine');
    expect(recompiled.ui_meta?.config_file_path).toBe(
      'flow-templates/tpl_software_factory.json',
    );

    // The flow's chat default responder goes to the graph and comes back to the file.
    const withResponder = turnRoundFlowEngine.compileConfigToGraph({ ...config, default_responder_agent_id: 'agt_lead' });
    expect(withResponder.ui_meta?.default_responder_agent_id).toBe('agt_lead');
    expect(turnRoundFlowEngine.extractConfigFile(withResponder).default_responder_agent_id).toBe('agt_lead');

    // So does who may ask the person, and how much.
    const asking = { question_policy: 'when_unclear', max_questions_per_asking: 3 } as const;
    const withAsking = turnRoundFlowEngine.compileConfigToGraph({ ...config, ...asking });
    expect(withAsking.ui_meta).toMatchObject(asking);
    expect(turnRoundFlowEngine.extractConfigFile(withAsking)).toMatchObject(asking);
  });

  it('computes non-overlapping TurnContainerLayouts with consult footers on Software Factory', () => {
    const shipped = findBuiltInFlowGraphTemplate(
      'tpl_software_factory',
      '/tmp/prometheon-repo',
    );
    // The shipped flow declares talk lines, which draw no consult footer: every step has none.
    expect(
      turnRoundFlowEngine
        .computeTurnGroupContainers(shipped)
        .map((c) => c.consultAgentNames),
    ).toEqual([[], [], []]);
    // Its developers consult the Architect and the PM by name on a copy, in the loop step.
    const consulting = new Set([
      'agent-backend-dev',
      'agent-frontend-dev',
    ]);
    const sf: FlowGraph = {
      ...shipped,
      nodes: shipped.nodes.map((n) =>
        consulting.has(n.id) && n.ui_meta !== undefined && n.ui_meta !== null
          ? { ...n, ui_meta: { ...n.ui_meta, consult_agent_names: ['Architect', 'PM'] } }
          : n,
      ),
    };
    const containers = turnRoundFlowEngine.computeTurnGroupContainers(sf);
    const plain = turnRoundFlowEngine.computeTurnGroupContainers(shipped);

    expect(containers).toHaveLength(3);
    expect(containers.map((c) => c.turn.id)).toEqual([
      'turn_1_spec',
      'turn_2_plan',
      'turn_3_impl',
    ]);
    expect(containers.map((c) => c.tone)).toEqual([
      'slate',
      'violet',
      'slate',
    ]);

    const turn1 = containers[0]!;
    const turn2 = containers[1]!;
    const turn3 = containers[2]!;

    expect(turn1.consultAgentNames).toEqual([]);
    expect(turn2.consultAgentNames).toEqual([]);
    expect(turn3.consultAgentNames).toEqual(['Architect', 'PM']);

    // Footer height adds TURN_GROUP_CONSULT_FOOTER_HEIGHT (48px) when consultAgentNames.length > 0
    // A step of one card is as tall as that card with the step's padding, or the step's least.
    const oneCard = Math.max(TURN_GROUP_MIN_HEIGHT, TURN_GROUP_PAD_TOP + ESTIMATED_NODE_CARD_HEIGHT + TURN_GROUP_PAD_BOTTOM);
    expect(turn1.height).toBe(oneCard);
    expect(turn2.height).toBe(oneCard);
    // Implementation reaches from its router, above the loop, to the lower row of loop members:
    // that row's card and the loop's bottom padding (44), then the footer.
    const router = sf.nodes.find((n) => n.id === 'impl-router')!;
    const lowerRow = sf.nodes.find((n) => n.id === 'agent-qa')!;
    expect(turn3.height).toBe(
      TURN_GROUP_PAD_TOP +
        (lowerRow.position.y - router.position.y) +
        ESTIMATED_NODE_CARD_HEIGHT +
        44 +
        TURN_GROUP_PAD_BOTTOM +
        TURN_GROUP_CONSULT_FOOTER_HEIGHT,
    );
    expect(turn3.height - plain[2]!.height).toBe(TURN_GROUP_CONSULT_FOOTER_HEIGHT);

    for (let i = 0; i < containers.length; i += 1) {
      for (let j = i + 1; j < containers.length; j += 1) {
        expect(rectsOverlap(containers[i]!, containers[j]!)).toBe(false);
      }
    }
  });

  it('verifies getNodeCardDimensions, zero overlap across all 4 built-in templates + blank flow, and autoLayoutFlowGraph from (0, 0)', () => {
    const templates = listBuiltInFlowGraphTemplates('/tmp/prometheon-repo');
    expect(templates).toHaveLength(19);

    for (const tpl of [...templates, createBlankTurnAwareFlow('Blank Check')]) {
      expect(hasNodeCardOverlap(tpl)).toBe(false);
      expect(turnRoundFlowEngine.hasNodeCardOverlap(tpl)).toBe(false);

      const containers = turnRoundFlowEngine.computeTurnGroupContainers(tpl);
      for (let i = 0; i < containers.length; i += 1) {
        for (let j = i + 1; j < containers.length; j += 1) {
          expect(rectsOverlap(containers[i]!, containers[j]!)).toBe(false);
          const a = containers[i]!;
          const b = containers[j]!;
          expect(rectGap(a, b)).toBeGreaterThanOrEqual(36);
          const sameRowRightward = b.x >= a.x + a.width + 36;
          const wrappedDownward =
            b.y >= a.y + a.height + INTER_ROW_CORRIDOR_Y;
          expect(sameRowRightward || wrappedDownward).toBe(true);
        }
      }
    }

    const sf = findBuiltInFlowGraphTemplate(
      'tpl_software_factory',
      '/tmp/prometheon-repo',
    );
    const startNode = sf.nodes.find((n) => 'Start' in n.kind)!;
    const inputNode = sf.nodes.find((n) => 'Input' in n.kind)!;
    const loopNode = sf.nodes.find((n) => 'LoopController' in n.kind)!;
    const agentNode = sf.nodes.find(
      (n) =>
        ('Agent' in n.kind || 'Harness' in n.kind) &&
        n.ui_meta?.gate_role === null,
    )!;
    const reviewGateNode = {
      ...agentNode,
      id: 'synthetic-human-review-gate',
      ui_meta: { ...agentNode.ui_meta, gate_role: 'HumanReview' as const },
    };
    const autoGateNode = {
      ...agentNode,
      id: 'synthetic-auto-gate',
      ui_meta: { ...agentNode.ui_meta, gate_role: 'AutoDecision' as const },
    };

    expect(getNodeCardDimensions(startNode)).toEqual({ width: 96, height: 38 });
    expect(getNodeCardDimensions(inputNode)).toEqual({
      width: 204,
      height: 84,
    });
    expect(getNodeCardDimensions(loopNode)).toEqual({
      width: 240,
      height: 112,
    });
    expect(getNodeCardDimensions(autoGateNode)).toEqual({
      width: 132,
      height: 64,
    });
    expect(getNodeCardDimensions(reviewGateNode)).toEqual({
      width: 184,
      height: 76,
    });
    expect(getNodeCardDimensions(agentNode)).toEqual({
      width: 212,
      height: ESTIMATED_NODE_CARD_HEIGHT,
    });

    const scrambled: FlowGraph = {
      ...sf,
      nodes: sf.nodes.map((node) => ({
        ...node,
        position: { x: 0, y: 0 },
      })),
    };
    expect(hasNodeCardOverlap(scrambled)).toBe(true);

    const laidOut = autoLayoutFlowGraph(scrambled);
    expect(hasNodeCardOverlap(laidOut)).toBe(false);
    expect(validateFlowGraph(laidOut)).toEqual(validateFlowGraph(scrambled));
    for (const node of laidOut.nodes) {
      expect(node.position.x % 20).toBe(0);
      expect(node.position.y % 20).toBe(0);
    }

    const laidOutContainers =
      turnRoundFlowEngine.computeTurnGroupContainers(laidOut);
    expect(laidOutContainers).toHaveLength(3);
    for (let i = 0; i < laidOutContainers.length; i += 1) {
      for (let j = i + 1; j < laidOutContainers.length; j += 1) {
        expect(
          rectsOverlap(laidOutContainers[i]!, laidOutContainers[j]!),
        ).toBe(false);
      }
    }
  });

  it('duplicateFlowGraph clones with fresh ID, Copy name, and target template flag', () => {
    const sf = findBuiltInFlowGraphTemplate(
      'tpl_software_factory',
      '/tmp/prometheon-repo',
    );
    const copy = turnRoundFlowEngine.duplicateFlowGraph(sf);

    expect(copy.id).not.toBe(sf.id);
    expect(copy.name).toBe('Standard product team Copy');
    expect(copy.ui_meta?.is_template).toBe(false);
    expect(copy.ui_meta?.active_round_id).toBeNull();
    expect(copy.ui_meta?.turns[0]?.output_name).toBe('spec');
    expect(validateFlowGraph(copy)).toEqual([]);

    const templateCopy = turnRoundFlowEngine.duplicateFlowGraph(copy, {
      asTemplate: true,
      customName: 'Custom Factory Template',
    });
    expect(templateCopy.id).not.toBe(copy.id);
    expect(templateCopy.name).toBe('Custom Factory Template');
    expect(templateCopy.ui_meta?.is_template).toBe(true);
    expect(templateCopy.ui_meta?.config_file_path).toBe(
      `flow-templates/${templateCopy.id}.json`,
    );
  });
});

describe('Declarative built-in FlowConfigFile templates and blank flows', () => {
  it('defines 4 valid FlowConfigFile templates with Start, End, Rounds, and Turns', () => {
    const defs = listBuiltInFlowConfigDefinitions('/tmp/repo');
    const graphs = listBuiltInFlowGraphTemplates('/tmp/repo');
    expect(defs).toHaveLength(19);
    expect(graphs).toHaveLength(19);

    for (const def of defs) {
      expect(def.schema_version).toBe(1);
      expect(def.engine_class).toBe('TurnRoundFlowEngine');
      expect(def.rounds).toEqual([]);
      expect(def.turns.length).toBeGreaterThanOrEqual(1);
      for (const step of def.turns) {
        expect(step.output_name?.trim().length).toBeGreaterThan(0);
        expect(step.output_kind).toBeTruthy();
      }
      expect(def.inputs.every((inp) => inp.turn_id === null)).toBe(true);
      expect(def.start_node.node_id).toBe('node-start');
      expect(
        def.connections.some(
          (c) =>
            c.from_node === def.end_node.node_id ||
            c.to_node === def.end_node.node_id,
        ),
      ).toBe(false);
      expect(turnRoundFlowEngine.validateConfigFile(def)).toEqual([]);
    }

    const sfGraph = graphs[0]!;
    expect(sfGraph.ui_meta?.active_round_id).toBeNull();
    expect(sfGraph.ui_meta?.rounds).toEqual([]);
    expect(
      sfGraph.ui_meta?.turns.map((step) =>
        formatFlowStepOutputBadge(resolveFlowStepOutputSpec(step, [])),
      ),
    ).toEqual([
      'spec · Text',
      'cards · Cards',
      'implementation · Code',
    ]);
    expect(deriveDefaultStepOutputName('2 Planning & Cards', 2)).toBe(
      'planning_cards',
    );
    expect(
      sfGraph.edges.some((e) => e.interaction === 'NextRound'),
    ).toBe(false);

    const blank = createBlankTurnAwareFlow('My Blank Flow');
    expect(blank.name).toBe('My Blank Flow');
    expect(blank.nodes.some((n) => 'Start' in n.kind)).toBe(true);
    expect(blank.nodes.some((n) => 'End' in n.kind)).toBe(true);
    expect(blank.ui_meta?.turns.map((t) => t.title)).toEqual(['1 Spec']);
    expect(blank.ui_meta?.turns[0]?.output_name).toBe('spec');
    expect(blank.ui_meta?.rounds).toEqual([]);
    expect(validateFlowGraph(blank)).toEqual([]);

    const instantiated = instantiateFlowFromTemplate(
      findBuiltInFlowGraphTemplate('tpl_parallel_fanout', '/tmp/repo'),
      'Instantiated Parallel',
    );
    expect(instantiated.nodes.some((n) => 'Start' in n.kind)).toBe(true);
    expect(instantiated.nodes.some((n) => 'End' in n.kind)).toBe(true);
    expect(instantiated.ui_meta?.rounds).toEqual([]);
    expect(validateFlowGraph(instantiated)).toEqual([]);
  });
});

describe('useFlowGraphStore rounds, Start/End, and drag-drop agent actions', () => {
  beforeEach(() => {
    useFlowGraphStore.getState().loadFlow(createBlankTurnAwareFlow('Store Test'));
  });

  it('supports addFlowRound, setActiveFlowRound, removeFlowRound, and ensureStartAndEndNodes', () => {
    const initialRounds = useFlowGraphStore.getState().flowUiMeta?.rounds ?? [];
    expect(initialRounds).toHaveLength(0);

    const r1 = useFlowGraphStore.getState().addFlowRound('Round 1', ['turn_1_spec']);
    expect(r1.short_label).toBe('R1');
    const r2 = useFlowGraphStore.getState().addFlowRound();
    expect(r2.short_label).toBe('R2');
    expect(r2.title).toBe('Round 2');
    expect(useFlowGraphStore.getState().flowUiMeta?.rounds).toHaveLength(2);
    expect(useFlowGraphStore.getState().flowUiMeta?.active_round_id).toBe(
      r2.id,
    );

    useFlowGraphStore.getState().setActiveFlowRound(r1.id);
    expect(useFlowGraphStore.getState().flowUiMeta?.active_round_id).toBe(
      r1.id,
    );

    // Add a second step and test updateFlowStep + Undo + addFlowRound + empty step container
    const addedTurn = useFlowGraphStore
      .getState()
      .addFlowTurn('2 Build', 'Build deliverables');
    expect(addedTurn.output_name).toBe('build');
    expect(addedTurn.output_kind).toBe('Text');

    useFlowGraphStore.getState().updateFlowStep(addedTurn.id, {
      output_name: 'release bundle',
      output_kind: 'Code',
      conversation_turns: 3,
    });
    const patchedStep = useFlowGraphStore
      .getState()
      .flowUiMeta?.turns.find((t) => t.id === addedTurn.id);
    expect(patchedStep?.output_name).toBe('release_bundle');
    expect(patchedStep?.output_kind).toBe('Code');
    expect(patchedStep?.conversation_turns).toBe(3);

    expect(useFlowGraphStore.getState().undoGraphMutation()).toBe(true);
    const undoneStep = useFlowGraphStore
      .getState()
      .flowUiMeta?.turns.find((t) => t.id === addedTurn.id);
    expect(undoneStep?.output_name).toBe('build');
    expect(undoneStep?.output_kind).toBe('Text');
    expect(undoneStep?.conversation_turns).toBeNull();
    const containersWithEmpty = turnRoundFlowEngine.computeTurnGroupContainers(
      useFlowGraphStore.getState().toFlowGraph(),
    );
    expect(containersWithEmpty).toHaveLength(2);
    const emptyContainer = containersWithEmpty[1]!;
    expect(emptyContainer.turn.id).toBe(addedTurn.id);
    expect(emptyContainer.width).toBe(TURN_GROUP_MIN_WIDTH);
    expect(emptyContainer.height).toBe(TURN_GROUP_MIN_HEIGHT);
    expect(emptyContainer.memberNodeIds).toEqual([]);
    expect(emptyContainer.x).toBeGreaterThanOrEqual(
      containersWithEmpty[0]!.x + containersWithEmpty[0]!.width + INTER_BLOCK_GAP_X,
    );

    const customRound = useFlowGraphStore
      .getState()
      .addFlowRound('Build Pass', [addedTurn.id, 'nonexistent_turn', 'turn_1_spec']);
    expect(customRound.turn_ids).toEqual(['turn_1_spec', addedTurn.id]);

    useFlowGraphStore.getState().updateFlowRound(customRound.id, {
      title: '  Updated Build Pass  ',
      short_label: 'R-B',
      turn_ids: [addedTurn.id],
      auto_advance: false,
    });
    const updatedRound = useFlowGraphStore
      .getState()
      .flowUiMeta?.rounds?.find((r) => r.id === customRound.id);
    expect(updatedRound?.title).toBe('Updated Build Pass');
    expect(updatedRound?.short_label).toBe('R-B');
    expect(updatedRound?.turn_ids).toEqual([addedTurn.id]);
    expect(updatedRound?.auto_advance).toBe(false);

    useFlowGraphStore.getState().removeFlowRound(customRound.id);
    useFlowGraphStore.getState().removeFlowTurn(addedTurn.id);
    useFlowGraphStore.getState().removeFlowRound(r2.id);
    expect(useFlowGraphStore.getState().flowUiMeta?.rounds).toHaveLength(1);

    // Load a graph without Start/End and call ensureStartAndEndNodes
    const baseParallel = findBuiltInFlowGraphTemplate(
      'tpl_parallel_fanout',
      '/tmp/repo',
    );
    useFlowGraphStore.getState().loadFlow({
      ...baseParallel,
      nodes: baseParallel.nodes.filter(
        (n) => !('Start' in n.kind) && !('End' in n.kind),
      ),
      edges: baseParallel.edges.filter((e) => e.source_node !== 'node-start'),
    });
    expect(
      useFlowGraphStore.getState().nodes.some((n) => 'Start' in n.kind),
    ).toBe(false);
    useFlowGraphStore.getState().ensureStartAndEndNodes();
    expect(
      useFlowGraphStore.getState().nodes.some((n) => 'Start' in n.kind),
    ).toBe(true);
    expect(
      useFlowGraphStore.getState().nodes.some((n) => 'End' in n.kind),
    ).toBe(true);
  });

  it('supports addAgentProfileNode for CLI harness and custom_program agents with unique IDs', () => {
    const starterAgents = createStarterAgents(1_700_000_000_000);
    const backendAgent = starterAgents.find(
      (a) => a.id === 'agt_starter_backend',
    )!;

    const firstNode = useFlowGraphStore
      .getState()
      .addAgentProfileNode(backendAgent, { x: 412, y: 207 }, 'turn_2_impl');
    expect(firstNode.id).toBe('agent-backend-dev');
    expect(firstNode.position).toEqual({ x: 420, y: 200 });
    expect(firstNode.ui_meta?.turn_id).toBe('turn_2_impl');
    expect(firstNode.ui_meta?.round_id).toBeNull();
    expect('Agent' in firstNode.kind).toBe(true);
    if ('Agent' in firstNode.kind) {
      expect(firstNode.kind.Agent.agent_id).toBe('agt_starter_backend');
      expect(firstNode.kind.Agent.overrides).toBeNull();
    }
    const firstDesc = describeNodeAgent(firstNode, starterAgents);
    expect(firstDesc.state).toBe('resolved');
    expect(firstDesc.title).toBe('Backend Dev');
    expect(firstDesc.agentName).toBe('Backend Dev');
    expect(firstDesc.outputKind).toBe('Code');

    const secondNode = useFlowGraphStore
      .getState()
      .addAgentProfileNode(backendAgent, { x: 500, y: 220 }, 'turn_2_impl');
    expect(secondNode.id).toBe('agent-backend-dev-2');

    const customAgent: AgentProfile = {
      ...backendAgent,
      id: 'agt_custom_uv',
      name: 'Custom Python Worker',
      role: 'Custom Worker',
      output_contract: { kind: 'text', expected_files: ['out.md'] },
      runtime: {
        runtime_kind: 'custom_program',
        source_path: 'workers/custom.py',
        approved_hash: null,
        recognized_framework: 'uv',
        enabled: true,
      },
    };
    const customNode = useFlowGraphStore
      .getState()
      .addAgentProfileNode(customAgent, { x: 600, y: 220 });
    expect(
      describeNodeAgent(customNode, [...starterAgents, customAgent]).outputKind,
    ).toBe('Text');
    expect('Agent' in customNode.kind).toBe(true);
    if ('Agent' in customNode.kind) {
      expect(customNode.kind.Agent.agent_id).toBe('agt_custom_uv');
      expect(customNode.kind.Agent.output_globs).toEqual(['out.md']);
    }

    // Round-trip compile -> extract preserves overrides and rejects raw Harness nodes
    const extracted = turnRoundFlowEngine.extractConfigFile(
      findBuiltInFlowGraphTemplate('tpl_code_qa_loop', '/tmp/repo'),
    );
    expect(extracted.agents[0]?.overrides?.main_prompt).toBe(
      'Review the input code snippet and write strict boundary specifications.',
    );
    const recompiled = turnRoundFlowEngine.compileConfigToGraph(extracted);
    const reExtracted = turnRoundFlowEngine.extractConfigFile(recompiled);
    expect(reExtracted.agents[0]?.overrides).toEqual(
      extracted.agents[0]?.overrides,
    );
    expect(() =>
      turnRoundFlowEngine.extractConfigFile({
        ...recompiled,
        nodes: [
          ...recompiled.nodes,
          {
            id: 'raw-harness-1',
            label: 'Raw Worker',
            position: { x: 100, y: 100 },
            kind: {
              Harness: {
                cli_bin: 'claude',
                args_template: [],
                prompt_template: '',
                output_globs: [],
              },
            },
            inputs: [],
            outputs: [],
          },
        ],
      }),
    ).toThrow(/raw-harness-1/);
  });

  it('supports autoLayoutGraph, moveTurnNodes (with loop members), renameFlowTurn, updateEdgeModeAndInteraction, and quickConnectNewAgent', () => {
    const sf = findBuiltInFlowGraphTemplate('tpl_software_factory', '/tmp/repo');
    useFlowGraphStore.getState().loadFlow(sf);

    // 1. renameFlowTurn (ignores whitespace-only titles)
    useFlowGraphStore.getState().renameFlowTurn('turn_1_spec', '   ');
    expect(
      useFlowGraphStore
        .getState()
        .flowUiMeta?.turns.find((t) => t.id === 'turn_1_spec')?.title,
    ).toBe('1 Spec');

    useFlowGraphStore
      .getState()
      .renameFlowTurn('turn_1_spec', '1 Discovery and Spec');
    expect(
      useFlowGraphStore
        .getState()
        .flowUiMeta?.turns.find((t) => t.id === 'turn_1_spec')?.title,
    ).toBe('1 Discovery and Spec');
    expect(useFlowGraphStore.getState().isDirty).toBe(true);

    // 2. moveTurnNodes translates turn_3_impl LoopController + all packaged loop members snapped to 20px
    const beforeBackend = useFlowGraphStore
      .getState()
      .nodes.find((n) => n.id === 'agent-backend-dev')!.position;
    const beforeLoop = useFlowGraphStore
      .getState()
      .nodes.find((n) => n.id === 'dev-loop')!.position;
    const beforeSpecPm = useFlowGraphStore
      .getState()
      .nodes.find((n) => n.id === 'agent-pm-spec')!.position;

    useFlowGraphStore.getState().moveTurnNodes('turn_3_impl', 43, -19);
    const afterBackend = useFlowGraphStore
      .getState()
      .nodes.find((n) => n.id === 'agent-backend-dev')!.position;
    const afterLoop = useFlowGraphStore
      .getState()
      .nodes.find((n) => n.id === 'dev-loop')!.position;
    const afterSpecPm = useFlowGraphStore
      .getState()
      .nodes.find((n) => n.id === 'agent-pm-spec')!.position;

    expect(afterLoop).toEqual({
      x: beforeLoop.x + 40,
      y: beforeLoop.y - 20,
    });
    expect(afterBackend).toEqual({
      x: beforeBackend.x + 40,
      y: beforeBackend.y - 20,
    });
    expect(afterSpecPm).toEqual(beforeSpecPm);

    // 3. autoLayoutGraph resolves overlapping nodes cleanly
    const overlapped = sf.nodes.map((node) => ({
      ...node,
      position: { x: 0, y: 0 },
    }));
    useFlowGraphStore.setState({ nodes: overlapped, isDirty: false });
    expect(hasNodeCardOverlap(useFlowGraphStore.getState().toFlowGraph())).toBe(
      true,
    );
    useFlowGraphStore.getState().autoLayoutGraph();
    expect(hasNodeCardOverlap(useFlowGraphStore.getState().toFlowGraph())).toBe(
      false,
    );
    expect(useFlowGraphStore.getState().isDirty).toBe(true);

    // 4. updateEdgeModeAndInteraction: allow valid Forward interaction change & reject invalid LoopBack target
    const handoffEdge = useFlowGraphStore
      .getState()
      .edges.find((e) => e.id === 'edge-sf-spec-to-pm')!;
    const invalidLoopBack = useFlowGraphStore
      .getState()
      .updateEdgeModeAndInteraction(handoffEdge.id, 'LoopBack');
    expect(invalidLoopBack.ok).toBe(false);
    expect(
      invalidLoopBack.errors.some((e) => 'InvalidLoopBackTarget' in e),
    ).toBe(true);
    expect(useFlowGraphStore.getState().lastConnectionError).toContain(
      'LoopController feedback port',
    );
    expect(
      useFlowGraphStore
        .getState()
        .edges.find((e) => e.id === handoffEdge.id)?.kind,
    ).toBe('Forward');

    const toConversation = useFlowGraphStore
      .getState()
      .updateEdgeModeAndInteraction(handoffEdge.id, 'Forward', 'Conversation');
    expect(toConversation.ok).toBe(true);
    expect(useFlowGraphStore.getState().lastConnectionError).toBeNull();
    expect(
      useFlowGraphStore
        .getState()
        .edges.find((e) => e.id === handoffEdge.id)?.interaction,
    ).toBe('Conversation');

    // 5. quickConnectNewAgent from Start, Input, LoopController, Harness, and End (returns null)
    const endNode = useFlowGraphStore
      .getState()
      .nodes.find((n) => 'End' in n.kind)!;
    expect(
      useFlowGraphStore.getState().quickConnectNewAgent(endNode.id),
    ).toBeNull();

    const starterAgents = createStarterAgents(1_700_000_000_000);
    const researcher = starterAgents.find(
      (a) => a.id === 'agt_starter_researcher',
    )!;

    const fromInput = useFlowGraphStore
      .getState()
      .quickConnectNewAgent('input-workspace', researcher);
    expect(fromInput).not.toBeNull();
    expect(
      fromInput !== null && 'Agent' in fromInput.kind
        ? fromInput.kind.Agent.required_output
        : 'not-agent',
    ).toBeNull();
    expect(useFlowGraphStore.getState().selectedNodeId).toBe(fromInput?.id);
    const inputEdge = useFlowGraphStore
      .getState()
      .edges.find(
        (e) =>
          e.source_node === 'input-workspace' && e.target_node === fromInput?.id,
      );
    expect(inputEdge?.target_port).toBe(CANONICAL_PORTS.HARNESS_IN_WORKSPACE);

    // Calling quickConnectNewAgent a second time from same source shifts Y by +260 to avoid overlap
    const fromInputSecond = useFlowGraphStore
      .getState()
      .quickConnectNewAgent('input-workspace');
    expect(fromInputSecond).not.toBeNull();
    expect(fromInputSecond?.position.x).toBe(fromInput?.position.x);
    expect(fromInputSecond?.position.y).toBeGreaterThanOrEqual(
      (fromInput?.position.y ?? 0) + 260,
    );
    if (fromInputSecond !== null && 'Harness' in fromInputSecond.kind) {
      expect(fromInputSecond.kind.Harness.cli_bin).toBe('');
      expect(fromInputSecond.kind.Harness.args_template).toEqual([]);
      expect(fromInputSecond.kind.Harness.prompt_template).toBe('');
    }

    const fromStart = useFlowGraphStore
      .getState()
      .quickConnectNewAgent('node-start');
    expect(fromStart).not.toBeNull();
    expect(
      useFlowGraphStore
        .getState()
        .edges.find(
          (e) =>
            e.source_node === 'node-start' && e.target_node === fromStart?.id,
        )?.target_port,
    ).toBe(CANONICAL_PORTS.HARNESS_IN_FEEDBACK);

    const fromLoop = useFlowGraphStore
      .getState()
      .quickConnectNewAgent('dev-loop');
    expect(fromLoop).not.toBeNull();
    const loopExitEdge = useFlowGraphStore
      .getState()
      .edges.find(
        (e) => e.source_node === 'dev-loop' && e.target_node === fromLoop?.id,
      );
    expect(loopExitEdge?.source_port).toBe(CANONICAL_PORTS.LOOP_EXIT);
    expect(loopExitEdge?.target_port).toBe(CANONICAL_PORTS.HARNESS_IN_FEEDBACK);

    const fromHarness = useFlowGraphStore
      .getState()
      .quickConnectNewAgent('agent-pm-spec');
    expect(fromHarness).not.toBeNull();
    const harnessOutEdge = useFlowGraphStore
      .getState()
      .edges.find(
        (e) =>
          e.source_node === 'agent-pm-spec' &&
          e.target_node === fromHarness?.id,
      );
    expect(harnessOutEdge?.source_port).toBe(CANONICAL_PORTS.HARNESS_OUT_TEXT);
    expect(harnessOutEdge?.target_port).toBe(CANONICAL_PORTS.HARNESS_IN_PROMPT);
    expect(
      detectLoopExecutionGroups(
        useFlowGraphStore.getState().nodes,
        useFlowGraphStore.getState().edges,
      ).map((g) => g.loopNodeId),
    ).toEqual(['dev-loop']);
    expect(validateFlowGraph(useFlowGraphStore.getState().toFlowGraph())).toEqual(
      [],
    );
  });
});

describe('HarnessConfigApiClient flow config, duplicate, and delete endpoints', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('parseFlowConfigFile keeps the flow settings, and extractConfigFile gives back their YOLO part', () => {
    const sf = findBuiltInFlowGraphTemplate('tpl_software_factory', '/tmp/repo');
    const base = turnRoundFlowEngine.extractConfigFile(sf);
    expect(base.settings).toBeUndefined();
    expect(parseFlowConfigFile(JSON.parse(JSON.stringify(base)) as unknown)).not.toHaveProperty('settings');
    const settings = {
      auto_resolve_gates: ['approve_card'],
      auto_answer_questions: true,
      max_rounds: 3,
      delivery_policy: 'Manual',
      commit_author_mode: 'UseGitConfig',
    } as const;
    const parsed = parseFlowConfigFile(JSON.parse(JSON.stringify({ ...base, settings })) as unknown);
    expect(parsed.settings).toEqual(settings);
    expect(turnRoundFlowEngine.extractConfigFile(turnRoundFlowEngine.compileConfigToGraph(parsed)).settings).toEqual({
      auto_resolve_gates: ['approve_card'],
      auto_answer_questions: true,
    });
    expect(() =>
      parseFlowConfigFile(JSON.parse(JSON.stringify({ ...base, settings: { delivery_policy: 'Never' } })) as unknown),
    ).toThrow(/DeliveryPolicy/);
  });

  it("parseFlowConfigFile keeps the flow file's own minutes per size, so an import through the UI does not lose them", () => {
    const sf = findBuiltInFlowGraphTemplate('tpl_software_factory', '/tmp/repo');
    const base = turnRoundFlowEngine.extractConfigFile(sf);
    expect(parseFlowConfigFile(JSON.parse(JSON.stringify(base)) as unknown)).not.toHaveProperty('appetite');
    const appetite = { small_minutes: 30, medium_minutes: 90, large_minutes: 300, overflow_ratio: 1.25 };
    const text = JSON.stringify({ ...base, appetite });
    expect(parseFlowConfigFile(JSON.parse(text) as unknown).appetite).toEqual(appetite);
    // The import dialog parses the pasted file this way before it posts it.
    const imported = parseAndValidateFlowConfigJson(text);
    expect(imported.ok ? imported.config.appetite : imported.errors).toEqual(appetite);
    expect(parseFlowConfigFile(JSON.parse(JSON.stringify({ ...base, appetite: null })) as unknown).appetite).toBeNull();
    expect(() =>
      parseFlowConfigFile(JSON.parse(JSON.stringify({ ...base, appetite: { ...appetite, small_minutes: 'x' } })) as unknown),
    ).toThrow(/appetite\.small_minutes/);
    // The UI's type cannot hold a partial policy: the error names the number left out.
    expect(() =>
      parseFlowConfigFile(JSON.parse(JSON.stringify({ ...base, appetite: { small_minutes: 30 } })) as unknown),
    ).toThrow(/Missing FlowConfigFile\.appetite\.medium_minutes/);
  });

  it('a flow file, its graph and the file again keep repeat; the shared repeat cases read as in Rust', () => {
    const base = turnRoundFlowEngine.extractConfigFile(findBuiltInFlowGraphTemplate('tpl_software_factory', '/tmp/repo'));
    expect(base).not.toHaveProperty('repeat');
    const file = parseFlowConfigFile(JSON.parse(JSON.stringify({ ...base, repeat: FULL_REPEAT })) as unknown);
    const sent = JSON.parse(JSON.stringify(turnRoundFlowEngine.compileConfigToGraph(file))) as unknown;
    const graph = parseFlowGraph(sent, 'FlowGraph');
    expect(graph.ui_meta?.repeat).toEqual(FULL_REPEAT);
    expect(turnRoundFlowEngine.extractConfigFile(graph).repeat).toEqual(FULL_REPEAT);

    // `tests/fixtures/repeat-cases.json`, which the Rust contract test reads too.
    const root = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..', '..');
    const cases: unknown = JSON.parse(readFileSync(join(root, 'tests', 'fixtures', 'repeat-cases.json'), 'utf8'));
    const parse = isRecordForTest(cases) && Array.isArray(cases['parse']) ? cases['parse'] : [];
    expect(parse.length).toBeGreaterThan(5);
    for (const item of parse) {
      if (!isRecordForTest(item)) throw new Error('a parse case is an object');
      const read = (): FlowRepeat => parseFlowRepeat(item['repeat'], 'repeat');
      if (item['ok'] === true) expect(read(), JSON.stringify(item)).toEqual(item['repeat']);
      else expect(read, JSON.stringify(item)).toThrow();
    }
  });

  it('a flow file, its graph and the file again keep the step marks; the shared mixed cases read as in Rust', () => {
    const base = turnRoundFlowEngine.extractConfigFile(findBuiltInFlowGraphTemplate('tpl_software_factory', '/tmp/repo'));
    expect(base.turns.filter((turn) => 'segment' in turn || 'after_cadence' in turn)).toEqual([]);
    const last = base.turns.length - 1;
    const marks = (idx: number): Pick<FlowTurnDef, 'segment' | 'after_cadence'> =>
      idx === 0 ? { segment: 'before' } : idx === last ? { segment: 'after', after_cadence: 'session_end' } : {};
    const marked = { ...base, turns: base.turns.map((turn, idx) => ({ ...turn, ...marks(idx) })) };
    const file = parseFlowConfigFile(JSON.parse(JSON.stringify(marked)) as unknown);
    const graph = parseFlowGraph(JSON.parse(JSON.stringify(turnRoundFlowEngine.compileConfigToGraph(file))) as unknown, 'FlowGraph');
    const back = turnRoundFlowEngine.extractConfigFile(graph).turns;
    expect(back.map((turn) => ({ segment: turn.segment, after_cadence: turn.after_cadence }))).toEqual(
      base.turns.map((_, idx) => ({ segment: undefined, after_cadence: undefined, ...marks(idx) })),
    );

    // `tests/fixtures/mixed-flow-cases.json`, which the Rust contract test reads too.
    const root = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..', '..');
    const cases: unknown = JSON.parse(readFileSync(join(root, 'tests', 'fixtures', 'mixed-flow-cases.json'), 'utf8'));
    const parse = isRecordForTest(cases) && Array.isArray(cases['parse']) ? cases['parse'] : [];
    expect(parse.length).toBeGreaterThan(5);
    for (const item of parse) {
      if (!isRecordForTest(item) || !isRecordForTest(item['turn'])) throw new Error('a parse case holds a step');
      const raw = item['turn'];
      const read = (): FlowTurnDef => parseFlowTurnDef(raw, 'turn');
      const refused = validateStepTransitionFields({ turns: [raw] });
      if (item['ok'] === true) {
        expect(read(), JSON.stringify(item)).toMatchObject(raw);
        expect(refused, JSON.stringify(item)).toEqual([]);
      } else {
        expect(read, JSON.stringify(item)).toThrow();
        expect(refused, JSON.stringify(item)).toHaveLength(1);
      }
    }
    const problems = isRecordForTest(cases) && Array.isArray(cases['problems']) ? cases['problems'] : [];
    for (const item of problems) {
      const turns = isRecordForTest(item) && Array.isArray(item['turns']) ? item['turns'] : [];
      expect(turns.map((turn, idx) => parseFlowTurnDef(turn, `turns[${String(idx)}]`))).toHaveLength(turns.length);
    }
  });

  it('a flow file, its graph and the file again keep what the flow takes and returns; an import refuses a bad take', () => {
    const base = turnRoundFlowEngine.extractConfigFile(findBuiltInFlowGraphTemplate('tpl_software_factory', '/tmp/repo'));
    expect(base).not.toHaveProperty('interface');
    const file = parseFlowConfigFile(JSON.parse(JSON.stringify({ ...base, interface: FULL_INTERFACE })) as unknown);
    const sent = JSON.parse(JSON.stringify(turnRoundFlowEngine.compileConfigToGraph(file))) as unknown;
    const graph = parseFlowGraph(sent, 'FlowGraph');
    expect(graph.ui_meta?.interface).toEqual(FULL_INTERFACE);
    expect(turnRoundFlowEngine.extractConfigFile(graph).interface).toEqual(FULL_INTERFACE);

    const imported = parseAndValidateFlowConfigJson(JSON.stringify({ ...base, interface: FULL_INTERFACE }));
    expect(imported.ok ? imported.config.interface : imported.errors).toEqual(FULL_INTERFACE);
    const badTake = { takes: [{ name: 'Way', field_type: 'text' }] };
    const refused = parseAndValidateFlowConfigJson(JSON.stringify({ ...base, interface: badTake }));
    expect(refused.ok ? [] : refused.errors).toEqual([expect.stringMatching(/^Takes: Data field name 'Way'/)]);
    expect(parseAndValidateFlowConfigJson(JSON.stringify({ ...base, interface: {} })).ok).toBe(true);
  });

  it('a flow file, its graph and the file again keep when the flow was archived; a shipped flow has no time', () => {
    const base = turnRoundFlowEngine.extractConfigFile(findBuiltInFlowGraphTemplate('tpl_software_factory', '/tmp/repo'));
    expect(base).not.toHaveProperty('archived_at_utc_ms');
    const sent = JSON.parse(JSON.stringify(turnRoundFlowEngine.compileConfigToGraph({ ...base, archived_at_utc_ms: 1_700 }))) as unknown;
    const graph = parseFlowGraph(sent, 'FlowGraph');
    expect(graph.ui_meta?.archived_at_utc_ms).toBe(1_700);
    expect(turnRoundFlowEngine.extractConfigFile(graph).archived_at_utc_ms).toBe(1_700);
  });

  it('compiles a flow step to a SubFlow node and back, writes no key without one, and scans its texts', () => {
    const base = turnRoundFlowEngine.extractConfigFile(findBuiltInFlowGraphTemplate('tpl_software_factory', '/tmp/repo'));
    expect(base).not.toHaveProperty('subflow_nodes');
    const sub: FlowSubFlowBindingDef = {
      node_id: 'sub_1', label: 'Art', flow_id: 'flw_art', output_kind: 'Text', input_template: 'Draw {input}',
      given_bindings: [{ name: 'tone', value: { from: 'text', text: 'calm' } }],
      turn_id: base.turns[0]?.id ?? null, round_id: null, parent_loop_id: null, position: { x: 4000, y: 4000 }, enabled: null,
    };
    const graph = turnRoundFlowEngine.compileConfigToGraph({ ...base, subflow_nodes: [sub] });
    const node = graph.nodes.find((n) => n.id === 'sub_1');
    expect(node !== undefined && 'SubFlow' in node.kind ? node.kind.SubFlow.flow_id : null).toBe('flw_art');
    expect(turnRoundFlowEngine.extractConfigFile(graph).subflow_nodes).toEqual([sub]);

    const leaky: FlowSubFlowBindingDef = {
      ...sub,
      input_template: 'Use sk-a1a1a1a1a1a1a1a1a1a1',
      given_bindings: [{ name: 'k', value: { from: 'text', text: 'sk-a1a1a1a1a1a1a1a1a1a1' } }],
    };
    const found = scanFlowConfigExportWarnings({ ...base, subflow_nodes: [leaky] }).map((w) => w.location);
    expect(found).toEqual(expect.arrayContaining(['subflow_nodes.sub_1.input_template', 'subflow_nodes.sub_1.given_bindings.k']));
  });

  it('parseFlowConfigFile keeps every key of FlowConfigFile, so a new field cannot be dropped silently', () => {
    const base = turnRoundFlowEngine.extractConfigFile(findBuiltInFlowGraphTemplate('tpl_software_factory', '/tmp/repo'));
    const codeNode: Required<FlowCodeBindingDef> = {
      node_id: 'code_1', label: 'Lint', language: 'Shell', script: 'echo ok', output_kind: 'Text',
      writes_code: true, timeout_secs: 30, env_names: ['HOME'], reviewed: true,
      data_fields: [{ name: 'warnings', field_type: 'number', required: true, description: 'How many warnings' }],
      program: { file: 'scripts/lint.sh', runner: 'Shell', args: ['--all'], inputs: [{ name: 'paths', value: ['src'], required: false }] },
      turn_id: 'turn_1', round_id: null, parent_loop_id: null, position: { x: 1, y: 2 }, enabled: false,
    };
    // Every nested value Required too: a field the parser drops fails the deep equality below.
    const overrides: Required<AgentOverride> = {
      provider: 'codex', model: 'gpt-5', effort: 'high', temperature: 0.2, system_prompt: 'Be brief.', main_prompt: 'Review it.',
      tools: { read: true, edit: false, shell: true, web: false, library_item_ids: ['lib_a'] }, sub_agents: true, multi_agent: true,
      items_added: ['lib_b'], items_removed: ['lib_c'],
      budgets: { timeout_secs: 600, max_turns: 4, max_consults: 2 }, fallback_models: ['gpt-5-mini'],
      fallbacks: [{ harness_id: 'claude', model: 'sonnet', effort: 'low' }], fallback_when_judging: true, context_mode: 'fresh',
      env_names: ['HOME'], enabled: true,
      plugins: { plg_notes: { enabled: true, settings: { depth: 2, tags: ['a'] }, context_providers: ['recent'], switches: { save_notes: true } } },
      asset_output_path: 'assets/{agent}',
    };
    const agent: Required<FlowAgentBindingDef> = {
      node_id: 'agent_1', label: 'Reviewer', agent_id: 'agt_reviewer', output_kind: 'Verdict', turn_id: 'turn_1', round_id: 'round_1',
      parent_loop_id: 'loop_1', gate_role: 'HumanReview', consult_agent_names: ['Writer'], output_globs: ['docs/**'], position: { x: 3, y: 4 },
      overrides, override_patch: { ...overrides, model: 'gpt-5-mini' }, enabled: true,
      turn_tasks: [{ turn_id: 'turn_1', task_prompt: 'Check', output_kind: 'Text', position: { x: 5, y: 6 }, parent_loop_id: 'loop_1' }],
      owned_paths: ['docs/review.md'],
      stops_yolo: false,
    };
    const turn: Required<FlowTurnDef> = {
      id: 'turn_1', order_index: 0, title: 'Review', description: 'Check the work', output_name: 'verdict', output_kind: 'Verdict',
      wait_for_me: true, inputs: [{ mode: 'none', source: 'input' }, { mode: 'selected_fields', source: 'agent_0', fields: ['price'] }], allow_subflow: false,
      conversation_turns: 2, gate: { kind: 'approve_output', prompt: 'Ship it?' }, requires: ['turn_0'],
      app_tools: ['ask_agent', 'host_module_tool', 'plugin_tool'], optional: true, parallel_fan_out: false, conversations_allowed: true,
      skippable_when: 'input_is_spec', step_mode: 'standard', prerequisite_outputs: ['spec'], max_parallel_cards: 2, check_by: 'agent_1',
      max_check_retries: 1, protected_documents: ['docs/spec.md'], forbid_protected_doc_edits: true, allow_off_round_consults: true,
      question_policy: 'always', segment: 'after', after_cadence: 'session_end',
    };
    const settings: Required<FlowSettings> = {
      auto_resolve_gates: ['approve_card'], auto_answer_questions: true, max_rounds: 2, delivery_policy: 'AfterEachCard', commit_author_mode: 'UseGitConfig',
    };
    const talkLine: Required<FlowTalkLineDef> = {
      id: 'tl_1', from_node: 'agent_1', to_node: 'agent_2', direction: 'two_way', turn_id: 'turn_1', enabled: true, max_messages: 3,
      purpose: 'Ask about the spec', step_overrides: [{ turn_id: 'turn_1', enabled: false, max_messages: 1 }],
    };
    const connection: Required<FlowConnectionDef> = {
      id: 'e_1', from_node: 'agent_1', from_port: 'out', to_node: 'router_1', to_port: 'in', kind: 'Forward', interaction: 'OutputHandoff',
      when: 'approved', is_default: false, fan_out: true, handoff_mode: 'summary',
    };
    const router: Required<FlowRouterBindingDef> = {
      node_id: 'router_1', label: 'Route', turn_id: 'turn_1', round_id: 'round_1', parent_loop_id: 'loop_1', route_field: 'verdict',
      routes: [{ id: 'r_1', label: 'Yes', when: 'approved', is_default: true, target_port: 'yes' }], position: { x: 7, y: 8 }, enabled: true,
    };
    const subflow: Required<FlowSubFlowBindingDef> = {
      node_id: 'sub_1', label: 'Art', flow_id: 'flw_art', pinned_version: 2, output_kind: 'Asset', input_template: 'Draw {input}',
      given_bindings: [
        { name: 'brief', value: { from: 'context', source: 'agent_1.text' } },
        { name: 'tone', value: { from: 'text', text: 'calm' } },
      ],
      folder_access: [{ folder_id: 'fld_1', access: 'ReadOnly' }], yolo: 'Off',
      limits: { max_rounds: 2, max_tokens: 5000, loop_guard: { enabled: true, repeat_threshold: 3 } },
      skip_spec_if_card_is_spec: true, turn_id: 'turn_1', round_id: 'round_1', parent_loop_id: null, position: { x: 9, y: 10 },
      enabled: false,
    };
    // Typed Required: a field added to the generated type fails to compile until it is given here.
    const full: Required<FlowConfigFile> = {
      ...base,
      template_badge: 'Team',
      rounds: [],
      turns: [turn],
      agents: [agent],
      routers: [router],
      code_nodes: [codeNode],
      subflow_nodes: [subflow],
      connections: [connection],
      talk_lines: [talkLine],
      prerequisites: ['git'],
      settings,
      sort_index: 3,
      appetite: { small_minutes: 30, medium_minutes: 90, large_minutes: 300, overflow_ratio: 1.25 },
      default_pins: [
        { name: 'pass_rate', label: 'Pass Rate', source: { kind: 'kpi', kpi_name: 'pass_rate' }, value_kind: 'number', unit: '%' },
      ],
      repeat: FULL_REPEAT,
      definition_version: 2,
      default_responder_agent_id: 'agt_lead',
      question_policy: 'when_unclear',
      max_questions_per_asking: 3,
      interface: FULL_INTERFACE,
      archived_at_utc_ms: 1_700_000_000_000,
    };
    const parsed = parseFlowConfigFile(JSON.parse(JSON.stringify(full)) as unknown);
    expect(Object.keys(parsed).sort()).toEqual(Object.keys(full).sort());
    expect(parsed).toEqual(full);

    // The read path: a graph as the daemon sends it keeps a node's provider override.
    const graph = findBuiltInFlowGraphTemplate('tpl_software_factory', '/tmp/repo');
    const sent = { ...graph, nodes: graph.nodes.map((n) => ('Agent' in n.kind ? { ...n, kind: { Agent: { ...n.kind.Agent, overrides: { provider: 'codex' } } } } : n)) };
    const read = parseFlowGraph(JSON.parse(JSON.stringify(sent)) as unknown, 'FlowGraph');
    expect(read.nodes.flatMap((n) => ('Agent' in n.kind ? [n.kind.Agent.overrides?.provider] : []))).toContain('codex');
    // And the flow's chat default responder, which a save from the editor writes back to the file.
    const withResponder = { ...sent, ui_meta: { ...sent.ui_meta, default_responder_agent_id: 'agt_lead' } };
    expect(parseFlowGraph(JSON.parse(JSON.stringify(withResponder)) as unknown, 'FlowGraph').ui_meta?.default_responder_agent_id).toBe('agt_lead');
    const asking = { question_policy: 'never', max_questions_per_asking: 2 } as const;
    const withAsking = { ...sent, ui_meta: { ...sent.ui_meta, ...asking } };
    expect(parseFlowGraph(JSON.parse(JSON.stringify(withAsking)) as unknown, 'FlowGraph').ui_meta).toMatchObject(asking);

    // cloneTurnDef must preserve every Required<FlowTurnDef> field (step_mode, skippable_when, etc.).
    expect(cloneTurnDef(turn)).toEqual(turn);
    // So the shipped Implementation step still holds each card at approval: its QA checks the
    // loop and advises nothing, while a second Verdict agent there is a review adviser.
    const qa = graph.nodes.find((n) => n.id === 'agent-qa');
    expect(qa !== undefined && mayCarryStopsYolo(graph, qa)).toBe(false);
    const adviser = qa === undefined ? undefined : { ...qa, id: 'agent-review-adviser' };
    expect(adviser !== undefined && mayCarryStopsYolo({ ...graph, nodes: [...graph.nodes, adviser] }, adviser)).toBe(true);
  });

  // Every nested value Required too, so a key the agent parser drops fails the deep equality.
  const fallback: Required<FallbackEntry> = { harness_id: 'Codex', model: 'gpt-5', effort: 'low' };
  const plugin: Required<PluginOverride> = { enabled: true, settings: { depth: 2 }, context_providers: ['recent'], switches: { save_notes: true } };
  const contractInput: Required<CustomAgentContractInput> = { name: 'topic', field_type: 'String', required: true, description: 'What to write' };
  const contractOutput: Required<CustomAgentContractOutput> = { name: 'draft', field_type: 'String', description: 'The draft' };
  const loopGuard: Required<LoopGuardConfig> = { enabled: true, repeat_threshold: 3 };
  const budgets: Required<InvocationBudgets> = { timeout_secs: 300, max_turns: 12, max_consults: 3 };
  // Typed Required: a field added to the generated type fails to compile until it is given here.
  const assetWorker: Required<AssetWorkerConfig> = { ways: ['code', 'by_hand'], output_path: 'art', max_tries: 4, candidate_count: 2, watch_folder: 'inbox' };
  const fullAgent: Required<AgentConfigFile> = {
    schema_version: 1, agent_id: 'agt_writer', name: 'Writer', role: 'Writes docs', category: 'Writer', backing_kind: 'ConfigFile',
    harness_class: 'ClaudeCodeHarness', provider: 'ClaudeCode', model: 'claude-opus-4-6', effort: 'high', system_prompt: 'Be brief.',
    main_prompt: 'Write it.', output_contract: { kind: 'text', expected_files: ['docs/a.md'] },
    tools: { read: true, edit: true, shell: false, web: false, library_item_ids: ['lib_a'] }, fallback_models: ['sonnet'],
    fallback_when_judging: true, fallbacks: [fallback], capabilities: ['mcp'], budgets, icon_glyph: 'WR', icon_color: 'amber',
    context_mode: 'resume', env_names: ['HOME'], sort_index: 4, runtime_kind: 'custom_program',
    source_path: 'agents/writer', approved_hash: 'abc123', recognized_framework: 'plain', custom_program_enabled: false,
    library_item_id: 'lib_writer', entry_rel_path: 'main.py', declared_env_names: ['PATH'], declared_timeout_secs: 60,
    model_hint: 'small', declaration_hash: 'def456', declared_inputs: [contractInput], declared_outputs: [contractOutput],
    loop_guard: loopGuard, asset_worker: assetWorker, definition_version: 2, plugins: { plg_notes: plugin },
    coordinator_commands: ['session_state', 'request_cards_step'],
  };

  it('parseAgentConfigFile keeps every key of AgentConfigFile and names the field it refuses', () => {
    const parsed = parseAgentConfigFile(JSON.parse(JSON.stringify(fullAgent)) as unknown);
    expect(Object.keys(parsed).sort()).toEqual(Object.keys(fullAgent).sort());
    expect(parsed).toEqual(fullAgent);
    for (const [key, bad] of [
      ['fallbacks', [{ model: 'x' }]], ['context_mode', 'later'], ['env_names', 'HOME'], ['sort_index', 'x'],
      ['custom_program_enabled', 1], ['declared_inputs', [{}]], ['loop_guard', { enabled: 'x' }], ['plugins', { plg_notes: { enabled: 'x' } }],
      ['asset_worker', { ways: ['paint'], output_path: 'art' }],
      ['coordinator_commands', ['approve']],
    ] as const) {
      expect(() => parseAgentConfigFile({ ...fullAgent, [key]: bad })).toThrow(new RegExp(`AgentConfigFile\\.${key}`));
    }
  });

  it("agentConfigFileToProfile carries the file's plugins, context_mode, env_names and sort_index, and the export writes them back", () => {
    const profile = agentConfigFileToProfile(fullAgent, 1);
    expect(profile.ui_meta).toMatchObject({ plugins: { plg_notes: plugin }, context_mode: 'resume', env_names: ['HOME'], sort_index: 4 });
    expect(JSON.parse(exportAgentProfileJson(profile) ?? 'null') as unknown).toMatchObject({
      plugins: { plg_notes: plugin }, context_mode: 'resume', env_names: ['HOME'], sort_index: 4,
    });
  });

  it('one parsePluginOverrides reads an agent file and a node override alike', () => {
    const raw = JSON.parse(JSON.stringify({ plg_notes: plugin })) as unknown;
    expect(parsePluginOverrides(raw, 'plugins')).toEqual({ plg_notes: plugin });
    expect(parseAgentOverride({ plugins: raw }, 'AgentOverride').plugins).toEqual(parseAgentConfigFile({ ...fullAgent, plugins: raw }).plugins);
    expect(parsePluginOverrides(null, 'plugins')).toBeNull();
    expect(() => parsePluginOverrides({ plg_notes: { enabled: 'x' } }, 'plugins')).toThrow(/plugins\.plg_notes\.enabled/);
  });

  it('a bound harness node keeps harness_id, scratch_files, stdin and static_vars, and drops env, in parseFlowGraph and parseNodeKind', () => {
    const graph = findBuiltInFlowGraphTemplate('tpl_software_factory', '/tmp/repo');
    const kept = {
      harness_id: 'ClaudeCode', scratch_files: [{ relative_path: 'a.md', contents: 'hi' }], stdin: 'go', static_vars: { lang: 'en' },
    };
    const kind = {
      Harness: { cli_bin: 'claude', args_template: ['-p'], prompt_template: '{p}', output_globs: [], ...kept, env: { set: { TOKEN: 'v' } } },
    };
    const node = graph.nodes.find((n) => 'Agent' in n.kind);
    if (node === undefined) throw new Error('no agent node');
    const sent = JSON.parse(JSON.stringify({ ...graph, nodes: [{ ...node, kind }] })) as unknown;
    const fromGraph = parseFlowGraph(sent, 'FlowGraph').nodes[0]?.kind;
    const fromKind = parseNodeKind(JSON.parse(JSON.stringify(kind)) as unknown, 'kind');
    const expected = { Harness: { cli_bin: 'claude', args_template: ['-p'], prompt_template: '{p}', output_globs: [], ...kept } };
    expect(fromGraph).toEqual(expected);
    expect(fromKind).toEqual(expected);
  });

  it('the agent and flow documents, the session template and the loop, input and endpoint bindings keep every key', () => {
    const agentDoc: Required<AgentConfigFileDocument> = {
      agent_id: 'agt_writer', backing_kind: 'ConfigFile', harness_class: 'ClaudeCodeHarness', file_path: 'agents/agt_writer.json',
      config: fullAgent, raw_json: '{}', update_available_version: 3,
    };
    expect(parseAgentConfigFileDocument(JSON.parse(JSON.stringify(agentDoc)) as unknown, 'AgentConfigFileDocument')).toEqual(agentDoc);

    const policy: Required<LoopPolicy> = {
      max_iterations: 3, max_duration_ms: 1000, max_loop_tokens: 500, max_run_tokens: 900, break_on_quota_warning: true,
      until_data: [{ Equals: { port: 'out', expected: 'done' } }], exit_when: 'approved',
    };
    const loop: Required<FlowLoopBindingDef> = {
      node_id: 'loop_1', label: 'Fix', turn_id: 'turn_1', round_id: 'round_1', member_node_ids: ['agent_1'], policy, position: { x: 1, y: 2 },
    };
    const input: Required<FlowInputBindingDef> = {
      node_id: 'in_1', label: 'Brief', media_kind: 'Text', value: { Text: 'Write the spec' }, turn_id: 'turn_1', position: { x: 3, y: 4 },
    };
    const endpoint: Required<FlowEndpointNodeDef> = { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } };
    const config = turnRoundFlowEngine.extractConfigFile(findBuiltInFlowGraphTemplate('tpl_software_factory', '/tmp/repo'));
    const flowDoc: Required<FlowConfigFileDocument> = {
      flow_id: config.flow_id, is_template: true, engine_class: config.engine_class, file_path: 'flows/x.json', raw_json: '{}',
      config: { ...config, start_node: endpoint, end_node: { ...endpoint, node_id: 'end' }, loops: [loop], inputs: [input] },
      secret_warnings: [{ location: 'description', pattern_id: 'sk-*', message: 'Possible credential' }],
      source_plugin_id: 'plg_notes', update_available_version: 2,
    };
    const parsedFlowDoc = parseFlowConfigFileDocument(JSON.parse(JSON.stringify(flowDoc)) as unknown);
    expect(Object.keys(parsedFlowDoc).sort()).toEqual(Object.keys(flowDoc).sort());
    expect(parsedFlowDoc).toEqual(flowDoc);

    const outputSpec: Required<TurnOutputSpec> = { requirement: 'Required', expected_kind: 'Cards', description: 'The backlog' };
    const sessionTurn: Required<SessionTemplateTurnDef> = {
      id: 't1', order_index: 0, round: 1, title: 'Plan', requires: 'A brief', output_spec: outputSpec, human_gate: true,
      loop_label: 'Fix loop', agent_ids: ['agt_writer'],
    };
    const template: Required<SessionTemplateConfigFile> = {
      schema_version: 1, template_id: 'st_1', name: 'Plan', description: 'Plan it', flow_id: 'flow_1', delivery_policy: 'Manual',
      commit_author_mode: 'UseGitConfig', yolo_default: false, turns: [sessionTurn], sort_index: 2,
    };
    expect(parseSessionTemplateConfigFile(JSON.parse(JSON.stringify(template)) as unknown)).toEqual(template);
  });

  it("an agent file imported through the UI's own path reaches the daemon whole, and a key in a kept field is refused", async () => {
    // `fullAgent` sets every key, so it is a custom program: an import refuses its asset settings
    // and takes its coordinator_commands key only empty.
    const importable = { ...fullAgent, asset_worker: null, coordinator_commands: [] };
    const imported = parseAndValidateAgentConfigJson(JSON.stringify(importable), 1);
    if (!imported.ok) throw new Error(imported.errors.join('; '));
    let posted: unknown = null;
    vi.stubGlobal('fetch', (_input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
      posted = typeof init?.body === 'string' ? (JSON.parse(init.body) as unknown) : null;
      return Promise.resolve(new Response(JSON.stringify(imported.profile), { status: 200 }));
    });
    await createHarnessConfigApiClient('http://daemon.test').importAgentConfig?.(imported.config);
    expect(posted).toMatchObject({
      env_names: ['HOME'], fallbacks: [fallback], plugins: { plg_notes: plugin }, loop_guard: loopGuard, context_mode: 'resume',
    });

    const leaked = { ...fullAgent, plugins: { plg_notes: { ...plugin, settings: { token: 'sk-ant-a1a1a1a1a1a1a1a1a1a1' } } } };
    const refused = parseAndValidateAgentConfigJson(JSON.stringify(leaked), 1);
    expect(refused.ok ? 'accepted' : refused.errors.join(' ')).toMatch(/credentials/);
  });

  it('parses FlowConfigFile & FlowConfigFileDocument and calls flow/template config, duplicate, and delete endpoints', async () => {
    const sf = findBuiltInFlowGraphTemplate('tpl_software_factory', '/tmp/repo');
    const doc = turnRoundFlowEngine.buildConfigFileDocument(sf);
    const parsedConfig = parseFlowConfigFile(
      JSON.parse(JSON.stringify(doc.config)) as unknown,
    );
    expect(parsedConfig).toEqual(doc.config);
    const parsedDoc = parseFlowConfigFileDocument(
      JSON.parse(JSON.stringify(doc)) as unknown,
    );
    expect(parsedDoc).toEqual(doc);

    const duplicatedFlow: FlowGraph = turnRoundFlowEngine.duplicateFlowGraph(
      sf,
      { asTemplate: false, customName: 'Software Factory Copy' },
    );
    const duplicatedTemplate: FlowGraph =
      turnRoundFlowEngine.duplicateFlowGraph(sf, {
        asTemplate: true,
        customName: 'Software Factory Template Copy',
      });

    const calls: string[] = [];

    vi.stubGlobal(
      'fetch',
      (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
        const url =
          typeof input === 'string'
            ? input
            : input instanceof URL
              ? input.href
              : input.url;
        const method = init?.method ?? 'GET';
        calls.push(`${method} ${url}`);

        if (url.endsWith('/api/flows/flow-1/config-file') && method === 'GET') {
          return Promise.resolve(
            new Response(JSON.stringify(doc), { status: 200 }),
          );
        }
        if (url.endsWith('/api/flows/flow-1/duplicate') && method === 'POST') {
          return Promise.resolve(
            new Response(JSON.stringify(duplicatedFlow), { status: 200 }),
          );
        }
        if (url.endsWith('/api/flows/flow-1') && method === 'DELETE') {
          return Promise.resolve(new Response(null, { status: 204 }));
        }
        if (
          url.endsWith('/api/flow-graph-templates/tpl_software_factory/config-file') &&
          method === 'GET'
        ) {
          return Promise.resolve(
            new Response(JSON.stringify(doc), { status: 200 }),
          );
        }
        if (
          url.endsWith('/api/flow-graph-templates/tpl_software_factory/duplicate') &&
          method === 'POST'
        ) {
          return Promise.resolve(
            new Response(JSON.stringify(duplicatedTemplate), { status: 200 }),
          );
        }
        if (
          url.endsWith('/api/flow-graph-templates/tpl_software_factory') &&
          method === 'DELETE'
        ) {
          return Promise.resolve(new Response(null, { status: 204 }));
        }
        return Promise.resolve(new Response('Not found', { status: 404 }));
      },
    );

    const client = createHarnessConfigApiClient('http://127.0.0.1:4321/');

    const flowDoc = await client.getFlowConfigFile('flow-1');
    expect(flowDoc.engine_class).toBe('TurnRoundFlowEngine');

    const dupFlow = await client.duplicateFlow('flow-1');
    expect(dupFlow.name).toBe('Software Factory Copy');

    await client.deleteFlow('flow-1');

    const tplDoc = await client.getFlowTemplateConfigFile(
      'tpl_software_factory',
    );
    expect(tplDoc.is_template).toBe(true);

    const dupTpl = await client.duplicateFlowTemplate('tpl_software_factory');
    expect(dupTpl.ui_meta?.is_template).toBe(true);

    await client.deleteFlowTemplate('tpl_software_factory');

    expect(calls).toEqual([
      'GET http://127.0.0.1:4321/api/flows/flow-1/config-file',
      'POST http://127.0.0.1:4321/api/flows/flow-1/duplicate',
      'DELETE http://127.0.0.1:4321/api/flows/flow-1',
      'GET http://127.0.0.1:4321/api/flow-graph-templates/tpl_software_factory/config-file',
      'POST http://127.0.0.1:4321/api/flow-graph-templates/tpl_software_factory/duplicate',
      'DELETE http://127.0.0.1:4321/api/flow-graph-templates/tpl_software_factory',
    ]);
  });

  it('describeNodeAgent resolves roster states and legacy flow files load without display copies', async () => {
    const backend = createStarterAgents(1_700_000_000_000).find((a) => a.id === 'agt_starter_backend');
    expect(backend).toBeDefined();
    if (backend === undefined) {
      return;
    }
    const renamed: readonly AgentProfile[] = [
      { ...backend, name: 'Lead Systems Engineer', role: 'Rust & Systems', output_contract: { kind: 'verdict' } },
    ];
    const baseNode = useFlowGraphStore.getState().addAgentProfileNode(backend, { x: 200, y: 120 }, 'turn_1');
    const cases: readonly {
      label: string;
      kind: FlowNode['kind'];
      gateRole?: 'AutoDecision';
      state: NodeAgentState;
      title: string;
      subtitle: string;
      agentName: string;
      role: string | null;
      outputKind: OutputKind;
      outputKindKnown: boolean;
    }[] = [
      { label: 'Branch A Worker', kind: baseNode.kind, state: 'resolved', title: 'Branch A Worker', subtitle: 'Lead Systems Engineer · Rust & Systems', agentName: 'Lead Systems Engineer', role: 'Rust & Systems', outputKind: 'Verdict', outputKindKnown: true },
      { label: '', kind: baseNode.kind, state: 'resolved', title: 'Lead Systems Engineer', subtitle: 'Rust & Systems', agentName: 'Lead Systems Engineer', role: 'Rust & Systems', outputKind: 'Verdict', outputKindKnown: true },
      { label: 'Draft Node', kind: { Agent: { agent_id: null, overrides: null, output_globs: [] } }, state: 'unassigned', title: 'Draft Node', subtitle: 'No agent chosen', agentName: 'No agent chosen', role: null, outputKind: 'Any', outputKindKnown: false },
      { label: 'select · auto', kind: { Agent: { agent_id: null, overrides: null, output_globs: [] } }, gateRole: 'AutoDecision', state: 'unassigned', title: 'select · auto', subtitle: 'No agent chosen', agentName: 'No agent chosen', role: null, outputKind: 'Verdict', outputKindKnown: true },
      { label: 'Branch A Worker', kind: { Agent: { agent_id: 'agt_deleted_42', overrides: null, output_globs: [] } }, state: 'unknown', title: 'Branch A Worker', subtitle: 'Unknown agent agt_deleted_42', agentName: 'Unknown agent', role: null, outputKind: 'Any', outputKindKnown: false },
      { label: 'Worker', kind: { Harness: { cli_bin: '/usr/bin/codex', args_template: ['exec'], prompt_template: '{{prompt}}', output_globs: [], agent_id: backend.id } }, state: 'resolved', title: 'Worker', subtitle: 'Lead Systems Engineer · Rust & Systems', agentName: 'Lead Systems Engineer', role: 'Rust & Systems', outputKind: 'Verdict', outputKindKnown: true },
    ];
    for (const c of cases) {
      const desc = describeNodeAgent(
        { ...baseNode, label: c.label, kind: c.kind, ui_meta: { ...(baseNode.ui_meta ?? {}), gate_role: c.gateRole ?? null } },
        renamed,
      );
      expect(desc.state).toBe(c.state);
      expect(desc.title).toBe(c.title);
      expect(desc.subtitle).toBe(c.subtitle);
      expect(desc.agentName).toBe(c.agentName);
      expect(desc.role).toBe(c.role);
      expect(desc.outputKind).toBe(c.outputKind);
      expect(desc.outputKindKnown).toBe(c.outputKindKnown);
    }

    const legacyFlowDoc = {
      flow_id: 'flw_legacy', is_template: false, engine_class: 'TurnRoundFlowEngine', file_path: 'flows/flw_legacy.json', raw_json: '{}',
      config: {
        schema_version: 1, flow_id: 'flw_legacy', name: 'Legacy', description: '', is_template: false, engine_class: 'TurnRoundFlowEngine',
        start_node: { node_id: 'node-start', label: 'Start', position: { x: 0, y: 0 } },
        end_node: { node_id: 'node-end', label: 'End', position: { x: 500, y: 0 } },
        rounds: [], turns: [{ id: 't1', order_index: 1, title: 'Step 1', description: '' }], inputs: [], loops: [], connections: [],
        agents: [{ node_id: 'n1', label: 'Stale', agent_id: backend.id, agent_name: 'Stale Name', agent_role: 'Stale Role', output_kind: 'Code', turn_id: 't1', position: { x: 200, y: 0 } }],
      },
    };
    vi.spyOn(globalThis, 'fetch').mockResolvedValueOnce(new Response(JSON.stringify(legacyFlowDoc), { status: 200, headers: { 'Content-Type': 'application/json' } }));
    const parsedDoc = await createHarnessConfigApiClient('http://127.0.0.1:4321').getFlowConfigFile('flw_legacy');
    expect(parsedDoc.config.agents[0]?.agent_id).toBe(backend.id);
    expect(parsedDoc.config.agents[0]?.output_kind).toBe('Code');
    const compiledLegacy = turnRoundFlowEngine.compileConfigToGraph(parsedDoc.config);
    const compiledNode = compiledLegacy.nodes.find((n) => n.id === 'n1');
    expect(
      compiledNode !== undefined && 'Agent' in compiledNode.kind
        ? compiledNode.kind.Agent.required_output
        : null,
    ).toBe('Code');
    const reExtracted = turnRoundFlowEngine.extractConfigFile(compiledLegacy);
    expect(reExtracted.agents[0]?.output_kind).toBe('Code');
  });

  it('toggleNodeConsultPartner removes a conversation edge by agent id when the peer label differs from its agent name', () => {
    const store = useFlowGraphStore.getState();
    const graph: FlowGraph = {
      id: 'flw_consult_id',
      name: 'Consult By Agent Id',
      description: '',
      nodes: [
        { id: 'node-start', label: 'Start', position: { x: 0, y: 0 }, kind: { Start: {} }, inputs: [], outputs: [{ id: 'out', label: 'Out', data_type: 'Text', required: false, is_loop_feedback: false }] },
        { id: 'node-a', label: 'Reviewer', position: { x: 160, y: 0 }, kind: { Agent: { agent_id: 'agt_starter_qa', overrides: null, output_globs: [] } }, inputs: [{ id: 'feedback', label: 'Feedback', data_type: 'Any', required: false, is_loop_feedback: false }], outputs: [{ id: 'text', label: 'Text', data_type: 'Text', required: false, is_loop_feedback: false }], ui_meta: { turn_id: 't1' } },
        { id: 'node-b', label: 'Iterative Worker', position: { x: 360, y: 0 }, kind: { Agent: { agent_id: 'agt_starter_backend', overrides: null, output_globs: [] } }, inputs: [{ id: 'feedback', label: 'Feedback', data_type: 'Any', required: false, is_loop_feedback: false }], outputs: [{ id: 'text', label: 'Text', data_type: 'Text', required: false, is_loop_feedback: false }], ui_meta: { turn_id: 't1' } },
        { id: 'node-c', label: 'Draft Helper', position: { x: 560, y: 0 }, kind: { Agent: { agent_id: null, overrides: null, output_globs: [] } }, inputs: [{ id: 'feedback', label: 'Feedback', data_type: 'Any', required: false, is_loop_feedback: false }], outputs: [{ id: 'text', label: 'Text', data_type: 'Text', required: false, is_loop_feedback: false }], ui_meta: { turn_id: 't1' } },
        { id: 'node-end', label: 'End', position: { x: 760, y: 0 }, kind: { End: {} }, inputs: [], outputs: [] },
      ],
      edges: [
        { id: 'e-conv-agent', source_node: 'node-a', source_port: 'text', target_node: 'node-b', target_port: 'feedback', kind: 'Forward', interaction: 'Conversation' },
        { id: 'e-conv-unassigned', source_node: 'node-a', source_port: 'text', target_node: 'node-c', target_port: 'feedback', kind: 'Forward', interaction: 'Conversation' },
      ],
      ui_meta: { is_template: false, turns: [{ id: 't1', order_index: 1, title: 'Step 1', description: '' }], rounds: [] },
    };
    store.loadFlow(graph);

    useFlowGraphStore.getState().toggleNodeConsultPartner('node-a', 'Systems Engineer', 'agt_starter_backend');
    let next = useFlowGraphStore.getState();
    expect(next.edges.some((e) => e.id === 'e-conv-agent')).toBe(false);
    expect(next.nodes.find((n) => n.id === 'node-a')?.ui_meta?.consult_agent_names ?? []).toEqual([]);

    // Fallback by label still works when the peer node has no agent assigned.
    useFlowGraphStore.getState().toggleNodeConsultPartner('node-a', 'Draft Helper', null);
    next = useFlowGraphStore.getState();
    expect(next.edges.some((e) => e.id === 'e-conv-unassigned')).toBe(false);
  });

  it('compiled flow golden fixtures in tests/fixtures/compiled-flows/ match compileConfigToGraph for every shipped flow', () => {
    const STALE_MESSAGE = 'stale: run node scripts/export-compiled-flows.mjs';
    const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..', '..');
    const flowsDir = join(repoRoot, 'definitions', 'flows');
    const fixturesDir = join(repoRoot, 'tests', 'fixtures', 'compiled-flows');
    expect(existsSync(fixturesDir), STALE_MESSAGE).toBe(true);
    const flowFiles = readdirSync(flowsDir).filter((name: string) => name.endsWith('.json')).sort();
    const fixtureFiles = readdirSync(fixturesDir).filter((name: string) => name.endsWith('.json')).sort();
    expect(flowFiles.length).toBeGreaterThan(0);

    const expectedFixtureNames: string[] = [];
    for (const filename of flowFiles) {
      const parsedFlow: unknown = JSON.parse(
        readFileSync(join(flowsDir, filename), 'utf8'),
      );
      const config = parseFlowConfigFile(parsedFlow, filename);
      const actual = reduceCompiledFlowSnapshot(
        turnRoundFlowEngine.compileConfigToGraph(config),
      );
      const fixtureName = `${actual.flow_id}.json`;
      expectedFixtureNames.push(fixtureName);
      const fixturePath = join(fixturesDir, fixtureName);
      expect(existsSync(fixturePath), `${fixtureName}: ${STALE_MESSAGE}`).toBe(true);
      const expected: unknown = JSON.parse(readFileSync(fixturePath, 'utf8'));
      expect(actual, `${fixtureName}: ${STALE_MESSAGE}`).toEqual(expected);
    }
    expect(fixtureFiles, STALE_MESSAGE).toEqual([...expectedFixtureNames].sort());
  });

  it('round-trips multi-turn turn_tasks, Router nodes & ports, conditional/fan-out connections, talk_lines, prerequisites, sort_index, and exit_when', () => {
    const config: FlowConfigFile = {
      schema_version: 1,
      flow_id: 'flw_v2_roundtrip',
      name: 'V2 Round Trip',
      description: 'Covers routers, talk_lines, turn_tasks, exit_when',
      is_template: false,
      template_badge: null,
      engine_class: 'TurnRoundFlowEngine',
      start_node: {
        node_id: 'node-start',
        label: 'Start',
        position: { x: 20, y: 120 },
      },
      end_node: {
        node_id: 'node-end',
        label: 'End',
        position: { x: 960, y: 120 },
      },
      rounds: [],
      turns: [
        {
          id: 'turn_1',
          order_index: 1,
          title: 'Draft',
          description: 'Draft',
          output_name: 'draft',
          output_kind: 'Cards',
          conversation_turns: 2,
          parallel_fan_out: true,
        },
        {
          id: 'turn_2',
          order_index: 2,
          title: 'Review',
          description: 'Review',
          output_name: 'verdict',
          output_kind: 'Verdict',
          conversation_turns: null,
          requires: ['turn_1'],
        },
      ],
      inputs: [],
      agents: [
        {
          node_id: 'agent-1',
          label: 'Lead',
          agent_id: 'agt_lead',
          output_kind: 'Verdict',
          turn_id: 'turn_1',
          round_id: null,
          parent_loop_id: 'loop-1',
          gate_role: null,
          consult_agent_names: null,
          output_globs: null,
          override_patch: { model: 'claude-opus-4-6', enabled: true },
          enabled: true,
          turn_tasks: [
            {
              turn_id: 'turn_1',
              task_prompt: 'Draft plan',
              output_kind: 'Cards',
              position: { x: 260, y: 120 },
              parent_loop_id: null,
            },
            {
              turn_id: 'turn_2',
              task_prompt: 'Approve',
              output_kind: 'Verdict',
              position: { x: 260, y: 260 },
              parent_loop_id: 'loop-1',
            },
          ],
          position: { x: 260, y: 120 },
        },
      ],
      loops: [
        {
          node_id: 'loop-1',
          label: 'Review Loop',
          turn_id: 'turn_2',
          round_id: null,
          member_node_ids: ['agent-1'],
          policy: {
            max_iterations: 3,
            max_duration_ms: null,
            max_loop_tokens: null,
            max_run_tokens: null,
            break_on_quota_warning: false,
            until_data: [],
            exit_when: "verdict == 'approved'",
          },
          position: { x: 140, y: 120 },
        },
      ],
      routers: [
        {
          node_id: 'router-1',
          label: 'Decision',
          turn_id: 'turn_2',
          round_id: null,
          parent_loop_id: 'loop-1',
          route_field: 'verdict',
          routes: [
            {
              id: 'approved',
              label: 'Approved',
              when: "verdict == 'approved'",
              is_default: false,
              target_port: 'pass',
            },
            {
              id: 'fallback',
              label: 'Fallback',
              is_default: true,
            },
          ],
          position: { x: 520, y: 120 },
          enabled: true,
        },
      ],
      connections: [
        {
          id: 'c_start',
          from_node: 'node-start',
          from_port: CANONICAL_PORTS.START_OUT,
          to_node: 'loop-1',
          to_port: CANONICAL_PORTS.LOOP_IN,
          kind: 'Forward',
          interaction: 'OutputHandoff',
        },
        {
          id: 'c_loop_agent',
          from_node: 'loop-1',
          from_port: CANONICAL_PORTS.LOOP_CONTINUE,
          to_node: 'agent-1',
          to_port: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
          kind: 'Forward',
          interaction: 'OutputHandoff',
          fan_out: true,
          handoff_mode: 'summary',
        },
        {
          id: 'c_agent_router',
          from_node: 'agent-1',
          from_port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
          to_node: 'router-1',
          to_port: CANONICAL_PORTS.ROUTER_IN,
          kind: 'Forward',
          interaction: 'OutputHandoff',
          when: 'output.ready == true',
          is_default: false,
          fan_out: false,
          handoff_mode: 'data_only',
        },
        {
          id: 'c_router_loop',
          from_node: 'router-1',
          from_port: 'pass',
          to_node: 'loop-1',
          to_port: CANONICAL_PORTS.LOOP_FEEDBACK,
          kind: 'LoopBack',
          interaction: 'OutputHandoff',
        },
      ],
      talk_lines: [
        {
          id: 'talk-1',
          from_node: 'agent-1',
          to_node: 'router-1',
          direction: 'two_way',
          turn_id: 'turn_1',
        },
      ],
      prerequisites: ['git'],
      sort_index: 7,
    };

    const parsedConfig = parseFlowConfigFile(
      JSON.parse(JSON.stringify(config)) as unknown,
    );
    expect(parsedConfig).toEqual(config);

    const validated = parseAndValidateFlowConfigJson(JSON.stringify(config));
    expect(validated.ok).toBe(true);
    if (!validated.ok) {
      return;
    }

    const routerNode = validated.graph.nodes.find((n) => n.id === 'router-1');
    expect(routerNode?.inputs.map((p) => p.id)).toEqual([
      CANONICAL_PORTS.ROUTER_IN,
    ]);
    expect(routerNode?.outputs.map((p) => p.id)).toEqual(['pass', 'fallback']);

    const agentNode = validated.graph.nodes.find((n) => n.id === 'agent-1');
    expect(agentNode?.ui_meta?.turn_tasks).toHaveLength(2);
    expect(agentNode?.ui_meta?.override_patch?.model).toBe('claude-opus-4-6');
    expect(validated.graph.ui_meta?.talk_lines).toEqual(config.talk_lines);
    expect(validated.graph.ui_meta?.prerequisites).toEqual(['git']);
    expect(validated.graph.ui_meta?.sort_index).toBe(7);

    const extracted = turnRoundFlowEngine.extractConfigFile(validated.graph);
    expect(extracted).toEqual(config);
  });

  it('parseAndValidateFlowConfigJson rejects invalid router branches, unknown talk_line nodes, and invalid turn_tasks references', () => {
    const base = turnRoundFlowEngine.extractConfigFile(
      createBlankTurnAwareFlow('Validation Check'),
    );
    const badRouter = parseAndValidateFlowConfigJson(
      JSON.stringify({
        ...base,
        routers: [
          {
            node_id: 'r1',
            label: 'R1',
            position: { x: 200, y: 120 },
            routes: [
              { id: 'dup', is_default: true },
              { id: 'dup', is_default: true },
            ],
          },
        ],
        talk_lines: [
          {
            id: 't1',
            from_node: 'missing-a',
            to_node: 'node-start',
            turn_id: 'missing-turn',
          },
        ],
        agents: [
          {
            node_id: 'a1',
            label: 'A1',
            agent_id: 'agt_starter_backend',
            turn_id: base.turns[0]!.id,
            position: { x: 200, y: 200 },
            turn_tasks: [{ turn_id: 'missing-turn' }],
          },
        ],
        prerequisites: ['   '],
      }),
    );
    expect(badRouter.ok).toBe(false);
    if (!badRouter.ok) {
      const joined = badRouter.errors.join('\n');
      expect(joined).toContain('duplicate route id "dup"');
      expect(joined).toContain('more than one default branch');
      expect(joined).toContain('unknown from_node "missing-a"');
      expect(joined).toContain('unknown turn_id "missing-turn"');
      expect(joined).toContain('prerequisites[0] must not be empty');
    }
  });

  it('FlowApiClient supports createFlow, getFlowOverview, and decodes extended FlowSummary & FlowGraph fields', async () => {
    const sf = findBuiltInFlowGraphTemplate('tpl_software_factory', '/tmp/repo');
    const overviewPayload: FlowOverviewResponse = {
      flow_id: sf.id,
      name: sf.name,
      description: sf.description,
      turns: [
        {
          turn_id: 'turn_1_spec',
          title: '1 Spec',
          active_node_ids: ['agent-architect'],
          entry_node_ids: ['agent-architect'],
          output_name: 'spec',
          output_kind: 'Text',
          gate: { kind: 'approve_output', prompt: 'Approve spec?' },
        },
      ],
      active_node_ids: ['agent-architect'],
      entry_node_ids: ['agent-architect'],
      input_node_ids: ['input-workspace'],
      loop_node_ids: ['dev-loop'],
      router_node_ids: [],
      talk_lines: [
        {
          id: 'talk-sf-1',
          from_node: 'agent-architect',
          to_node: 'agent-pm',
          direction: 'two_way',
          turn_id: 'turn_1_spec',
        },
      ],
      // A flow step and what the flow it runs takes and returns (TREE-01).
      subflow_nodes: [
        {
          node_id: 'sub_1', label: 'Art', flow_id: 'flw_art', pinned_version: 2, turn_id: 'turn_1_spec', output_kind: 'Asset',
          interface: { takes: [{ name: 'way', field_type: 'text', required: true }] },
        },
      ],
    };
    const summariesPayload: FlowSummary[] = [
      {
        id: 'flw_1',
        name: 'Flow 1',
        description: 'Desc',
        node_count: 3,
        edge_count: 2,
        updated_at_ms: 1_700_000_000_000,
        current_version_id: 'ver_004',
        session_count: 5,
        last_run_at_utc_ms: 1_700_000_100_000,
        archived_at_utc_ms: 1_700_000_200_000,
      },
    ];

    const requests: { method: string; url: string; body: string | null }[] = [];
    vi.stubGlobal(
      'fetch',
      (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
        const url =
          typeof input === 'string'
            ? input
            : input instanceof URL
              ? input.href
              : input.url;
        const method = init?.method ?? 'GET';
        const body = typeof init?.body === 'string' ? init.body : null;
        requests.push({ method, url, body });

        if (url.endsWith('/api/flows') && method === 'POST') {
          return Promise.resolve(
            new Response(JSON.stringify(sf), {
              status: 201,
              headers: { ETag: '"3"' },
            }),
          );
        }
        if (url.endsWith(`/api/flows/${sf.id}/overview`) && method === 'GET') {
          return Promise.resolve(
            new Response(JSON.stringify(overviewPayload), { status: 200 }),
          );
        }
        if (url.endsWith('/api/flows') && method === 'GET') {
          return Promise.resolve(
            new Response(JSON.stringify(summariesPayload), { status: 200 }),
          );
        }
        return Promise.resolve(new Response('Not found', { status: 404 }));
      },
    );

    const client = createFlowApiClient('http://127.0.0.1:4321/');
    try {
      const created = await client.createFlow({
        name: 'New Flow',
        description: 'Created from client',
      });
      expect(created.id).toBe(sf.id);
      expect(client.getFlowRevision?.(sf.id)).toBe(3);

      const overview = await client.getFlowOverview(sf.id);
      expect(overview).toEqual(overviewPayload);

      const summaries = await client.listFlows();
      expect(summaries).toEqual(summariesPayload);

      expect(requests.map((r) => `${r.method} ${r.url}`)).toEqual([
        'POST http://127.0.0.1:4321/api/flows',
        `GET http://127.0.0.1:4321/api/flows/${sf.id}/overview`,
        'GET http://127.0.0.1:4321/api/flows',
      ]);
      expect(JSON.parse(requests[0]!.body!)).toEqual({
        name: 'New Flow',
        description: 'Created from client',
      });
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it('TurnRoundFlowEngineClass preserves code_nodes <-> NodeKind::Code across compileConfigToGraph and extractConfigFile', () => {
    const base = turnRoundFlowEngine.extractConfigFile(
      createBlankTurnAwareFlow('Code Roundtrip'),
    );
    const codeBinding: FlowCodeBindingDef = {
      node_id: 'code-1',
      label: 'Summarize Diff',
      language: 'Python',
      script: 'print(\'{"ok":true,"brief":"done"}\')',
      output_kind: 'Data',
      writes_code: false,
      timeout_secs: 45,
      env_names: ['CI_BRANCH'],
      reviewed: false,
      turn_id: base.turns[0]!.id,
      round_id: base.rounds?.[0]?.id ?? null,
      parent_loop_id: null,
      position: { x: 260, y: 180 },
      enabled: true,
    };
    const config: FlowConfigFile = {
      ...base,
      code_nodes: [codeBinding],
      connections: [
        {
          id: 'edge-start-code',
          from_node: base.start_node.node_id,
          from_port: CANONICAL_PORTS.START_OUT,
          to_node: 'code-1',
          to_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
          kind: 'Forward',
          interaction: 'OutputHandoff',
        },
      ],
    };

    const compiled = turnRoundFlowEngine.compileConfigToGraph(config);
    const codeNode = compiled.nodes.find((n) => n.id === 'code-1');
    expect(codeNode).toBeDefined();
    expect(codeNode?.kind).toEqual({
      Code: {
        language: 'Python',
        script: 'print(\'{"ok":true,"brief":"done"}\')',
        output_kind: 'Data',
        writes_code: false,
        timeout_secs: 45,
        env_names: ['CI_BRANCH'],
        reviewed: false,
      },
    });
    expect(codeNode?.ui_meta?.turn_id).toBe(base.turns[0]!.id);
    expect(codeNode?.ui_meta?.enabled).toBe(true);
    expect(codeNode?.outputs.map((p) => p.id)).toContain(
      CANONICAL_PORTS.HARNESS_OUT_RESULT,
    );

    const extracted = turnRoundFlowEngine.extractConfigFile(compiled);
    expect(extracted.code_nodes).toEqual([codeBinding]);
    expect(codeNode?.kind).not.toHaveProperty('Code.data_fields');
    expect(extracted.code_nodes?.[0]).not.toHaveProperty('data_fields');

    // A code node that declares its fields keeps them through the parsers and both conversions.
    const withFields: FlowConfigFile = {
      ...config,
      code_nodes: [{ ...codeBinding, data_fields: [{ name: 'ok', field_type: 'yes_no', required: true, description: 'Whether it went well' }] }],
    };
    const parsedConfig = parseFlowConfigFile(JSON.parse(JSON.stringify(withFields)) as unknown);
    expect(parsedConfig.code_nodes).toEqual(withFields.code_nodes);
    const compiledWithFields = turnRoundFlowEngine.compileConfigToGraph(parsedConfig);
    const kindWithFields = compiledWithFields.nodes.find((n) => n.id === 'code-1')?.kind;
    expect(kindWithFields).toHaveProperty('Code.data_fields', withFields.code_nodes?.[0]?.data_fields);
    expect(parseNodeKind(JSON.parse(JSON.stringify(kindWithFields)) as unknown, 'kind')).toEqual(kindWithFields);
    expect(turnRoundFlowEngine.extractConfigFile(compiledWithFields).code_nodes).toEqual(withFields.code_nodes);
    expect(kindWithFields).not.toHaveProperty('Code.program');

    // The program it runs keeps every field through the parsers and both conversions.
    const program = {
      file: 'scripts/fetch.py', runner: 'Python' as const, args: ['--rounds', '7'],
      inputs: [{ name: 'names' }, { name: 'times_asked', value: 0, required: false }, { name: 'seen', value: { a: [1, null] } }],
    };
    const withProgram: FlowConfigFile = { ...config, code_nodes: [{ ...codeBinding, program }] };
    const parsedProgram = parseFlowConfigFile(JSON.parse(JSON.stringify(withProgram)) as unknown);
    expect(parsedProgram.code_nodes).toEqual(withProgram.code_nodes);
    const kindWithProgram = turnRoundFlowEngine.compileConfigToGraph(parsedProgram).nodes.find((n) => n.id === 'code-1')?.kind;
    expect(kindWithProgram).toHaveProperty('Code.program', program);
    expect(parseNodeKind(JSON.parse(JSON.stringify(kindWithProgram)) as unknown, 'kind')).toEqual(kindWithProgram);
    expect(turnRoundFlowEngine.extractConfigFile(turnRoundFlowEngine.compileConfigToGraph(parsedProgram)).code_nodes).toEqual(withProgram.code_nodes);

    // Its fixed words and values are scanned on export, as the engine's `prepare_flow_export` does.
    const leaky = { ...program, args: ['--token', 'ghp_a1a1a1a1a1a1a1a1a1a1'], inputs: [{ name: 'auth', value: { key: 'sk-live-a1a1a1a1a1a1a1a1a1a1' } }] };
    const found = scanFlowConfigExportWarnings({ ...config, code_nodes: [{ ...codeBinding, program: leaky }] }).map((w) => `${w.location} ${w.pattern_id}`);
    expect(found).toEqual(expect.arrayContaining(['code_nodes.code-1.program.args ghp_*', 'code_nodes.code-1.program.inputs.auth.value sk-*']));
  });

  it('FlowApiClient supports testRunCodeNode and markCodeNodeReviewed with NodeKind::Code decoding', async () => {
    const base = turnRoundFlowEngine.extractConfigFile(
      createBlankTurnAwareFlow('Code Client Flow'),
    );
    const reviewedGraph = turnRoundFlowEngine.compileConfigToGraph({
      ...base,
      code_nodes: [
        {
          node_id: 'code-1',
          label: 'Shell Checker',
          language: 'Shell',
          script: 'echo \'{"ok":true}\'',
          output_kind: 'Data',
          writes_code: false,
          timeout_secs: 30,
          env_names: [],
          reviewed: true,
          turn_id: base.turns[0]!.id,
          round_id: base.rounds?.[0]?.id ?? null,
          parent_loop_id: null,
          position: { x: 240, y: 180 },
        },
      ],
    });
    const testRunResp: CodeNodeTestRunResponse = {
      ok: true,
      exit_code: 0,
      timed_out: false,
      duration_ms: 14,
      parsed_output: { Json: { ok: true } },
      brief: 'passed',
      stdout: '{"ok":true,"brief":"passed"}\n',
      stderr: '',
    };

    const requests: { method: string; url: string; body: string | null }[] = [];
    vi.stubGlobal(
      'fetch',
      (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
        const url =
          typeof input === 'string'
            ? input
            : input instanceof URL
              ? input.href
              : input.url;
        const method = init?.method ?? 'GET';
        const body = typeof init?.body === 'string' ? init.body : null;
        requests.push({ method, url, body });

        if (
          url.endsWith(`/api/flows/${reviewedGraph.id}/nodes/code-1/test-run`) &&
          method === 'POST'
        ) {
          return Promise.resolve(
            new Response(JSON.stringify(testRunResp), { status: 200 }),
          );
        }
        if (
          url.endsWith(`/api/flows/${reviewedGraph.id}/nodes/code-1/review-code`) &&
          method === 'POST'
        ) {
          return Promise.resolve(
            new Response(JSON.stringify(reviewedGraph), {
              status: 200,
              headers: { ETag: '"5"' },
            }),
          );
        }
        return Promise.resolve(new Response('Not found', { status: 404 }));
      },
    );

    const client = createFlowApiClient('http://127.0.0.1:4321');
    try {
      const reqPayload: CodeNodeTestRunRequest = {
        workspace_root: '/tmp/ws',
        language: 'Shell',
        script: 'echo \'{"ok":true,"brief":"passed"}\'',
        output_kind: 'Data',
        writes_code: false,
        timeout_secs: 30,
        env_names: [],
        inputs: {},
      };
      const testRes = await client.testRunCodeNode(
        reviewedGraph.id,
        'code-1',
        reqPayload,
      );
      expect(testRes).toEqual(testRunResp);

      const reviewed = await client.markCodeNodeReviewed(
        reviewedGraph.id,
        'code-1',
      );
      expect(client.getFlowRevision?.(reviewedGraph.id)).toBe(5);
      const codeNode = reviewed.nodes.find((n) => n.id === 'code-1');
      expect(codeNode?.kind).toEqual({
        Code: {
          language: 'Shell',
          script: 'echo \'{"ok":true}\'',
          output_kind: 'Data',
          writes_code: false,
          timeout_secs: 30,
          env_names: [],
          reviewed: true,
        },
      });
      expect(requests.map((r) => `${r.method} ${r.url}`)).toEqual([
        `POST http://127.0.0.1:4321/api/flows/${reviewedGraph.id}/nodes/code-1/test-run`,
        `POST http://127.0.0.1:4321/api/flows/${reviewedGraph.id}/nodes/code-1/review-code`,
      ]);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
