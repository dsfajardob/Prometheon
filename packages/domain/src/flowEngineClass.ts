import { createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  EdgeInteraction,
  FlowAgentBindingDef,
  FlowConfigFile,
  FlowConfigFileDocument,
  FlowConnectionDef,
  FlowEdge,
  FlowEndpointNodeDef,
  FlowGraph,
  FlowGraphUiMeta,
  FlowInputBindingDef,
  FlowInputMediaKind,
  FlowLoopBindingDef,
  FlowNode,
  FlowNodeUiMeta,
  FlowRoundDef,
  FlowTurnDef,
  FlowValue,
  LoopPolicy,
  NodeId,
  NodeKind,
  OutputKind,
  ValidationError,
  Value,
} from '@prometheon/contracts';
import { validateFlowGraph } from './validation';

export type TurnContainerTone =
  | 'slate'
  | 'violet'
  | 'emerald'
  | 'amber'
  | 'sky';

export interface TurnContainerLayout {
  readonly turn: FlowTurnDef;
  readonly tone: TurnContainerTone;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly memberNodeIds: readonly NodeId[];
  readonly consultAgentNames: readonly string[];
}

export interface FlowEngineBackendInterface {
  readonly className: string;
  ensureStartAndEndNodes(graph: FlowGraph): FlowGraph;
  extractConfigFile(
    graph: FlowGraph,
    options?: { readonly isTemplate?: boolean | undefined },
  ): FlowConfigFile;
  buildConfigFileDocument(
    graph: FlowGraph,
    options?: { readonly isTemplate?: boolean | undefined },
  ): FlowConfigFileDocument;
  compileConfigToGraph(config: FlowConfigFile): FlowGraph;
  validateConfigFile(config: FlowConfigFile): readonly ValidationError[];
  computeTurnGroupContainers(graph: FlowGraph): readonly TurnContainerLayout[];
  duplicateFlowGraph(
    source: FlowGraph,
    options?: {
      readonly asTemplate?: boolean | undefined;
      readonly customName?: string | undefined;
    },
  ): FlowGraph;
}

const TURN_CONTAINER_TONES: readonly TurnContainerTone[] = [
  'slate',
  'violet',
  'emerald',
  'amber',
  'sky',
];

const CONTAINER_PADDING_X = 32;
const CONTAINER_HEADER_HEIGHT = 52;
const CONTAINER_PADDING_BOTTOM = 24;
const CONTAINER_FOOTER_CONSULT_HEIGHT = 36;
const STANDARD_CARD_WIDTH = 270;
const STANDARD_CARD_HEIGHT = 165;
const LOOP_BOX_WIDTH = 220;
const LOOP_BOX_HEIGHT = 140;
const ENDPOINT_WIDTH = 120;
const ENDPOINT_HEIGHT = 48;

let duplicateCounter = 0;

function nextDuplicateFlowId(isTemplate: boolean): string {
  duplicateCounter += 1;
  const prefix = isTemplate ? 'tpl' : 'flow';
  return `${prefix}-${Date.now().toString(36)}-${String(duplicateCounter)}`;
}

function cloneJsonValue(value: Value): Value {
  if (
    value === null ||
    typeof value === 'boolean' ||
    typeof value === 'number' ||
    typeof value === 'string'
  ) {
    return value;
  }
  if (Array.isArray(value)) {
    return value.map((item) => cloneJsonValue(item));
  }
  const cloned: Record<string, Value> = {};
  for (const [key, entry] of Object.entries(value)) {
    if (entry !== undefined) {
      cloned[key] = cloneJsonValue(entry);
    }
  }
  return cloned;
}

function cloneFlowValue(value: FlowValue): FlowValue {
  if (value === 'Skip') {
    return 'Skip';
  }
  if ('Text' in value) {
    return { Text: value.Text };
  }
  if ('Json' in value) {
    return { Json: cloneJsonValue(value.Json) };
  }
  if ('Asset' in value) {
    return { Asset: { ...value.Asset } };
  }
  if ('Workspace' in value) {
    return {
      Workspace: {
        ...value.Workspace,
        diff_asset:
          value.Workspace.diff_asset !== undefined &&
          value.Workspace.diff_asset !== null
            ? { ...value.Workspace.diff_asset }
            : null,
      },
    };
  }
  return value satisfies never;
}

function cloneLoopPolicy(policy: LoopPolicy): LoopPolicy {
  return {
    max_iterations: policy.max_iterations,
    max_duration_ms: policy.max_duration_ms ?? null,
    max_loop_tokens: policy.max_loop_tokens ?? null,
    max_run_tokens: policy.max_run_tokens ?? null,
    break_on_quota_warning: policy.break_on_quota_warning,
    until_data: policy.until_data.map((predicate) => {
      if ('Equals' in predicate) {
        return {
          Equals: {
            port: predicate.Equals.port,
            expected: cloneJsonValue(predicate.Equals.expected),
          },
        };
      }
      if ('JsonPointerTruthy' in predicate) {
        return {
          JsonPointerTruthy: {
            port: predicate.JsonPointerTruthy.port,
            pointer: predicate.JsonPointerTruthy.pointer,
          },
        };
      }
      if ('NumberAtLeast' in predicate) {
        return {
          NumberAtLeast: {
            port: predicate.NumberAtLeast.port,
            pointer: predicate.NumberAtLeast.pointer,
            min: predicate.NumberAtLeast.min,
          },
        };
      }
      return predicate satisfies never;
    }),
  };
}

function inferInputMediaKind(
  node: FlowNode,
  value: FlowValue,
): FlowInputMediaKind {
  if (
    node.ui_meta?.input_media_kind !== undefined &&
    node.ui_meta.input_media_kind !== null
  ) {
    return node.ui_meta.input_media_kind;
  }
  if (value === 'Skip') {
    return 'Text';
  }
  if ('Workspace' in value) {
    return 'Workspace';
  }
  if ('Asset' in value) {
    return value.Asset.kind === 'Video' ? 'Video' : 'Image';
  }
  if ('Text' in value || 'Json' in value) {
    return 'Text';
  }
  return value satisfies never;
}

function generateUniqueEndpointId(
  preferredId: NodeId,
  existingNodes: readonly FlowNode[],
): NodeId {
  const existingIds = new Set<NodeId>(existingNodes.map((node) => node.id));
  if (!existingIds.has(preferredId)) {
    return preferredId;
  }
  let suffix = 2;
  while (existingIds.has(`${preferredId}-${String(suffix)}`)) {
    suffix += 1;
  }
  return `${preferredId}-${String(suffix)}`;
}

function makeEmptyNodeUiMeta(): FlowNodeUiMeta {
  return {
    turn_id: null,
    round_id: null,
    parent_loop_id: null,
    gate_role: null,
    consult_agent_names: null,
    agent_id: null,
    agent_name: null,
    agent_role: null,
    agent_output_kind: null,
    input_media_kind: null,
    loop_member_ids: null,
  };
}

function createEndpointNode(
  id: NodeId,
  label: string,
  x: number,
  y: number,
  kind: NodeKind,
): FlowNode {
  const ports = createDefaultPortsForKind(kind);
  return {
    id,
    label,
    position: { x, y },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: makeEmptyNodeUiMeta(),
  };
}

function getNodeCardDimensions(node: FlowNode): {
  readonly width: number;
  readonly height: number;
} {
  if ('Start' in node.kind || 'End' in node.kind) {
    return { width: ENDPOINT_WIDTH, height: ENDPOINT_HEIGHT };
  }
  if ('LoopController' in node.kind) {
    return { width: LOOP_BOX_WIDTH, height: LOOP_BOX_HEIGHT };
  }
  return { width: STANDARD_CARD_WIDTH, height: STANDARD_CARD_HEIGHT };
}

function resolveFlowConfigPath(flowId: string, isTemplate: boolean): string {
  return isTemplate
    ? `flow-templates/${flowId}.json`
    : `flows/${flowId}.json`;
}

export class TurnRoundFlowEngineClass implements FlowEngineBackendInterface {
  readonly className: string = 'TurnRoundFlowEngine';

  ensureStartAndEndNodes(graph: FlowGraph): FlowGraph {
    const hasStart = graph.nodes.some((node) => 'Start' in node.kind);
    const hasEnd = graph.nodes.some((node) => 'End' in node.kind);

    if (hasStart && hasEnd) {
      return graph;
    }

    let minX = Number.POSITIVE_INFINITY;
    let maxX = Number.NEGATIVE_INFINITY;
    let anchorY = 210;

    if (graph.nodes.length > 0) {
      let ySum = 0;
      for (const node of graph.nodes) {
        if (node.position.x < minX) {
          minX = node.position.x;
        }
        if (node.position.x > maxX) {
          maxX = node.position.x;
        }
        ySum += node.position.y;
      }
      anchorY = Math.round(ySum / graph.nodes.length);
    }

    const nextNodes: FlowNode[] = [...graph.nodes];

    if (!hasStart) {
      const startId = generateUniqueEndpointId('node-start', nextNodes);
      const startX = graph.nodes.length > 0 ? minX - 220 : 40;
      const startNode = createEndpointNode(
        startId,
        'Start',
        startX,
        anchorY,
        { Start: {} },
      );
      nextNodes.unshift(startNode);
    }

    if (!hasEnd) {
      const endId = generateUniqueEndpointId('node-end', nextNodes);
      const endX = graph.nodes.length > 0 ? maxX + 360 : 640;
      const endNode = createEndpointNode(
        endId,
        'End',
        endX,
        anchorY,
        { End: {} },
      );
      nextNodes.push(endNode);
    }

    return {
      ...graph,
      nodes: nextNodes,
    };
  }

  extractConfigFile(
    graph: FlowGraph,
    options?: { readonly isTemplate?: boolean | undefined },
  ): FlowConfigFile {
    const normalized = this.ensureStartAndEndNodes(graph);

    const startFlowNode = normalized.nodes.find((node) => 'Start' in node.kind);
    const endFlowNode = normalized.nodes.find((node) => 'End' in node.kind);

    const startNodeDef: FlowEndpointNodeDef =
      startFlowNode !== undefined
        ? {
            node_id: startFlowNode.id,
            label: startFlowNode.label,
            position: { ...startFlowNode.position },
          }
        : {
            node_id: 'node-start',
            label: 'Start',
            position: { x: 40, y: 210 },
          };

    const endNodeDef: FlowEndpointNodeDef =
      endFlowNode !== undefined
        ? {
            node_id: endFlowNode.id,
            label: endFlowNode.label,
            position: { ...endFlowNode.position },
          }
        : {
            node_id: 'node-end',
            label: 'End',
            position: { x: 640, y: 210 },
          };

    const rounds: FlowRoundDef[] = (normalized.ui_meta?.rounds ?? []).map(
      (round) => ({
        id: round.id,
        order_index: round.order_index,
        short_label: round.short_label,
        title: round.title,
        turn_ids: [...round.turn_ids],
        auto_advance: round.auto_advance,
      }),
    );

    const turns: FlowTurnDef[] = (normalized.ui_meta?.turns ?? []).map(
      (turn) => ({
        id: turn.id,
        order_index: turn.order_index,
        title: turn.title,
        description: turn.description,
      }),
    );

    const inputs: FlowInputBindingDef[] = [];
    const agents: FlowAgentBindingDef[] = [];
    const loops: FlowLoopBindingDef[] = [];

    for (const node of normalized.nodes) {
      if ('Start' in node.kind || 'End' in node.kind) {
        continue;
      }
      if ('Input' in node.kind) {
        const value = node.kind.Input.value;
        inputs.push({
          node_id: node.id,
          label: node.label,
          media_kind: inferInputMediaKind(node, value),
          value: cloneFlowValue(value),
          turn_id: node.ui_meta?.turn_id ?? null,
          position: { ...node.position },
        });
        continue;
      }
      if ('Harness' in node.kind) {
        const outputKind: OutputKind = node.ui_meta?.agent_output_kind ?? 'Any';
        agents.push({
          node_id: node.id,
          label: node.label,
          agent_id: node.ui_meta?.agent_id ?? null,
          agent_name: node.ui_meta?.agent_name ?? node.label,
          agent_role: node.ui_meta?.agent_role ?? 'Agent',
          cli_bin: node.kind.Harness.cli_bin,
          args_template: [...node.kind.Harness.args_template],
          prompt_template: node.kind.Harness.prompt_template,
          output_kind: outputKind,
          turn_id: node.ui_meta?.turn_id ?? null,
          round_id: node.ui_meta?.round_id ?? null,
          parent_loop_id: node.ui_meta?.parent_loop_id ?? null,
          gate_role: node.ui_meta?.gate_role ?? null,
          consult_agent_names:
            node.ui_meta?.consult_agent_names !== undefined &&
            node.ui_meta.consult_agent_names !== null
              ? [...node.ui_meta.consult_agent_names]
              : null,
          position: { ...node.position },
        });
        continue;
      }
      if ('LoopController' in node.kind) {
        loops.push({
          node_id: node.id,
          label: node.label,
          turn_id: node.ui_meta?.turn_id ?? null,
          round_id: node.ui_meta?.round_id ?? null,
          member_node_ids:
            node.ui_meta?.loop_member_ids !== undefined &&
            node.ui_meta.loop_member_ids !== null
              ? [...node.ui_meta.loop_member_ids]
              : [],
          policy: cloneLoopPolicy(node.kind.LoopController.policy),
          position: { ...node.position },
        });
        continue;
      }
      const unreachable: never = node.kind;
      throw new Error(`Unsupported node kind: ${String(unreachable)}`);
    }

    const connections: FlowConnectionDef[] = normalized.edges.map((edge) => {
      const interaction: EdgeInteraction = edge.interaction ?? 'OutputHandoff';
      return {
        id: edge.id,
        from_node: edge.source_node,
        from_port: edge.source_port,
        to_node: edge.target_node,
        to_port: edge.target_port,
        kind: edge.kind,
        interaction,
      };
    });

    const isTemplate =
      options?.isTemplate ?? normalized.ui_meta?.is_template ?? false;

    return {
      schema_version: 1,
      flow_id: normalized.id,
      name: normalized.name,
      description: normalized.description,
      is_template: isTemplate,
      template_badge: normalized.ui_meta?.template_badge ?? null,
      engine_class: this.className,
      start_node: startNodeDef,
      end_node: endNodeDef,
      rounds,
      turns,
      inputs,
      agents,
      loops,
      connections,
    };
  }

  buildConfigFileDocument(
    graph: FlowGraph,
    options?: { readonly isTemplate?: boolean | undefined },
  ): FlowConfigFileDocument {
    const config = this.extractConfigFile(graph, options);
    return {
      flow_id: config.flow_id,
      is_template: config.is_template,
      engine_class: config.engine_class,
      file_path: resolveFlowConfigPath(config.flow_id, config.is_template),
      config,
      raw_json: JSON.stringify(config, null, 2),
    };
  }

  compileConfigToGraph(config: FlowConfigFile): FlowGraph {
    const nodes: FlowNode[] = [];

    nodes.push(
      createEndpointNode(
        config.start_node.node_id,
        config.start_node.label,
        config.start_node.position.x,
        config.start_node.position.y,
        { Start: {} },
      ),
    );

    for (const inputDef of config.inputs) {
      const kind: NodeKind = { Input: { value: cloneFlowValue(inputDef.value) } };
      const ports = createDefaultPortsForKind(kind);
      nodes.push({
        id: inputDef.node_id,
        label: inputDef.label,
        position: { ...inputDef.position },
        kind,
        inputs: ports.inputs,
        outputs: ports.outputs,
        ui_meta: {
          ...makeEmptyNodeUiMeta(),
          turn_id: inputDef.turn_id ?? null,
          input_media_kind: inputDef.media_kind,
        },
      });
    }

    for (const loopDef of config.loops) {
      const kind: NodeKind = {
        LoopController: {
          policy: cloneLoopPolicy(loopDef.policy),
        },
      };
      const ports = createDefaultPortsForKind(kind);
      nodes.push({
        id: loopDef.node_id,
        label: loopDef.label,
        position: { ...loopDef.position },
        kind,
        inputs: ports.inputs,
        outputs: ports.outputs,
        ui_meta: {
          ...makeEmptyNodeUiMeta(),
          turn_id: loopDef.turn_id ?? null,
          round_id: loopDef.round_id ?? null,
          loop_member_ids: [...loopDef.member_node_ids],
        },
      });
    }

    for (const agentDef of config.agents) {
      const kind: NodeKind = {
        Harness: {
          cli_bin: agentDef.cli_bin,
          args_template: [...agentDef.args_template],
          prompt_template: agentDef.prompt_template,
          output_globs: [],
        },
      };
      const ports = createDefaultPortsForKind(kind);
      nodes.push({
        id: agentDef.node_id,
        label: agentDef.label,
        position: { ...agentDef.position },
        kind,
        inputs: ports.inputs,
        outputs: ports.outputs,
        ui_meta: {
          ...makeEmptyNodeUiMeta(),
          turn_id: agentDef.turn_id ?? null,
          round_id: agentDef.round_id ?? null,
          parent_loop_id: agentDef.parent_loop_id ?? null,
          gate_role: agentDef.gate_role ?? null,
          consult_agent_names:
            agentDef.consult_agent_names !== undefined &&
            agentDef.consult_agent_names !== null
              ? [...agentDef.consult_agent_names]
              : null,
          agent_id: agentDef.agent_id ?? null,
          agent_name: agentDef.agent_name,
          agent_role: agentDef.agent_role,
          agent_output_kind: agentDef.output_kind,
        },
      });
    }

    nodes.push(
      createEndpointNode(
        config.end_node.node_id,
        config.end_node.label,
        config.end_node.position.x,
        config.end_node.position.y,
        { End: {} },
      ),
    );

    const edges: FlowEdge[] = config.connections.map((conn) => ({
      id: conn.id,
      source_node: conn.from_node,
      source_port: conn.from_port,
      target_node: conn.to_node,
      target_port: conn.to_port,
      kind: conn.kind,
      interaction: conn.interaction,
    }));

    const rounds: FlowRoundDef[] = config.rounds.map((round) => ({
      id: round.id,
      order_index: round.order_index,
      short_label: round.short_label,
      title: round.title,
      turn_ids: [...round.turn_ids],
      auto_advance: round.auto_advance,
    }));

    const turns: FlowTurnDef[] = config.turns.map((turn) => ({
      id: turn.id,
      order_index: turn.order_index,
      title: turn.title,
      description: turn.description,
    }));

    const activeRoundId =
      rounds.length > 0 ? (rounds[rounds.length - 1]?.id ?? null) : null;

    const uiMeta: FlowGraphUiMeta = {
      turns,
      is_template: config.is_template,
      template_badge: config.template_badge ?? null,
      rounds,
      active_round_id: activeRoundId,
      engine_class: config.engine_class,
      config_file_path: resolveFlowConfigPath(
        config.flow_id,
        config.is_template,
      ),
    };

    return {
      id: config.flow_id,
      name: config.name,
      description: config.description,
      nodes,
      edges,
      ui_meta: uiMeta,
    };
  }

  validateConfigFile(config: FlowConfigFile): readonly ValidationError[] {
    return validateFlowGraph(this.compileConfigToGraph(config));
  }

  computeTurnGroupContainers(graph: FlowGraph): readonly TurnContainerLayout[] {
    const turns = graph.ui_meta?.turns ?? [];
    if (turns.length === 0) {
      return [];
    }

    const sortedTurns = [...turns].sort(
      (a, b) => a.order_index - b.order_index,
    );
    const layouts: TurnContainerLayout[] = [];

    for (let index = 0; index < sortedTurns.length; index += 1) {
      const turn = sortedTurns[index];
      if (turn === undefined) {
        continue;
      }

      const memberNodes = graph.nodes.filter(
        (node) => node.ui_meta?.turn_id === turn.id,
      );
      if (memberNodes.length === 0) {
        continue;
      }

      let minX = Number.POSITIVE_INFINITY;
      let minY = Number.POSITIVE_INFINITY;
      let maxRight = Number.NEGATIVE_INFINITY;
      let maxBottom = Number.NEGATIVE_INFINITY;

      const consultAgentNames: string[] = [];
      const seenConsultNames = new Set<string>();

      for (const node of memberNodes) {
        const dims = getNodeCardDimensions(node);
        const left = node.position.x;
        const top = node.position.y;
        const right = left + dims.width;
        const bottom = top + dims.height;

        if (left < minX) {
          minX = left;
        }
        if (top < minY) {
          minY = top;
        }
        if (right > maxRight) {
          maxRight = right;
        }
        if (bottom > maxBottom) {
          maxBottom = bottom;
        }

        const nodeConsults = node.ui_meta?.consult_agent_names ?? [];
        for (const agentName of nodeConsults) {
          const trimmed = agentName.trim();
          if (trimmed.length > 0 && !seenConsultNames.has(trimmed)) {
            seenConsultNames.add(trimmed);
            consultAgentNames.push(trimmed);
          }
        }
      }

      const footerHeight =
        consultAgentNames.length > 0 ? CONTAINER_FOOTER_CONSULT_HEIGHT : 0;
      const tone =
        TURN_CONTAINER_TONES[index % TURN_CONTAINER_TONES.length] ?? 'slate';

      layouts.push({
        turn: { ...turn },
        tone,
        x: minX - CONTAINER_PADDING_X,
        y: minY - CONTAINER_HEADER_HEIGHT,
        width: maxRight - minX + CONTAINER_PADDING_X * 2,
        height:
          maxBottom -
          minY +
          CONTAINER_HEADER_HEIGHT +
          CONTAINER_PADDING_BOTTOM +
          footerHeight,
        memberNodeIds: memberNodes.map((node) => node.id),
        consultAgentNames,
      });
    }

    return layouts;
  }

  duplicateFlowGraph(
    source: FlowGraph,
    options?: {
      readonly asTemplate?: boolean | undefined;
      readonly customName?: string | undefined;
    },
  ): FlowGraph {
    const asTemplate = options?.asTemplate === true;
    const baseConfig = this.extractConfigFile(source, {
      isTemplate: asTemplate,
    });
    const trimmedCustomName = options?.customName?.trim() ?? '';
    const resolvedName =
      trimmedCustomName.length > 0
        ? trimmedCustomName
        : `${source.name} Copy`;

    const duplicatedConfig: FlowConfigFile = {
      ...baseConfig,
      flow_id: nextDuplicateFlowId(asTemplate),
      name: resolvedName,
      is_template: asTemplate,
    };

    const compiled = this.compileConfigToGraph(duplicatedConfig);
    const sourceActiveRoundId = source.ui_meta?.active_round_id ?? null;
    if (
      sourceActiveRoundId !== null &&
      compiled.ui_meta !== undefined &&
      compiled.ui_meta !== null &&
      compiled.ui_meta.rounds?.some((r) => r.id === sourceActiveRoundId) === true
    ) {
      return {
        ...compiled,
        ui_meta: {
          ...compiled.ui_meta,
          active_round_id: sourceActiveRoundId,
        },
      };
    }

    return compiled;
  }
}

export const turnRoundFlowEngine: FlowEngineBackendInterface =
  new TurnRoundFlowEngineClass();

export function getFlowEngineClass(
  className?: string,
): FlowEngineBackendInterface {
  if (
    className === undefined ||
    className.trim().length === 0 ||
    className === turnRoundFlowEngine.className
  ) {
    return turnRoundFlowEngine;
  }
  return turnRoundFlowEngine;
}
