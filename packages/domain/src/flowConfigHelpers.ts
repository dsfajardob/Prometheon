import { createDefaultPortsForKind, getFlowNodeAgentId } from '@prometheon/contracts';
import type {
  AgentOverride,
  CodeProgramDef,
  EdgeInteraction,
  FlowAgentBindingDef,
  FlowConfigFile,
  FlowConnectionDef,
  FlowDefaultPinDef,
  FlowEdge,
  FlowGraphUiMeta,
  FlowInterfaceDef,
  FlowNode,
  FlowNodeTurnTask,
  FlowNodeUiMeta,
  FlowRepeat,
  FlowRouterBindingDef,
  FlowSubFlowBindingDef,
  FlowTalkLineDef,
  FlowTurnDef,
  FlowValue,
  LoopPolicy,
  NodeKind,
  RouterBranchRule,
  Value,
} from '@prometheon/contracts';

export function cloneJsonValue(value: Value): Value {
  if (value === null || typeof value === 'boolean' || typeof value === 'number' || typeof value === 'string') {
    return value;
  }
  if (Array.isArray(value)) return value.map((item) => cloneJsonValue(item));
  const cloned: Record<string, Value> = {};
  for (const [key, entry] of Object.entries(value)) {
    if (entry !== undefined) cloned[key] = cloneJsonValue(entry);
  }
  return cloned;
}

/** A copy of a Code node's program (`CodeProgramDef`), fields it does not hold left out. */
export function cloneCodeProgram(program: CodeProgramDef): CodeProgramDef {
  return {
    ...(program.file !== undefined ? { file: program.file } : {}),
    ...(program.runner !== undefined ? { runner: program.runner } : {}),
    ...(program.args != null ? { args: [...program.args] } : {}),
    ...(program.inputs != null
      ? {
          inputs: program.inputs.map((input) => ({
            ...input,
            ...(input.value != null ? { value: cloneJsonValue(input.value) } : {}),
          })),
        }
      : {}),
  };
}

export function cloneFlowValue(value: FlowValue): FlowValue {
  if (value === 'Skip') return 'Skip';
  if ('Text' in value) return { Text: value.Text };
  if ('Json' in value) return { Json: cloneJsonValue(value.Json) };
  if ('Asset' in value) return { Asset: { ...value.Asset } };
  if ('Workspace' in value) {
    return {
      Workspace: {
        ...value.Workspace,
        diff_asset: value.Workspace.diff_asset !== undefined && value.Workspace.diff_asset !== null
          ? { ...value.Workspace.diff_asset }
          : null,
      },
    };
  }
  return value satisfies never;
}

export function cloneLoopPolicy(policy: LoopPolicy): LoopPolicy {
  return {
    max_iterations: policy.max_iterations,
    max_duration_ms: policy.max_duration_ms ?? null,
    max_loop_tokens: policy.max_loop_tokens ?? null,
    max_run_tokens: policy.max_run_tokens ?? null,
    break_on_quota_warning: policy.break_on_quota_warning,
    until_data: policy.until_data.map((predicate) => {
      if ('Equals' in predicate) return { Equals: { port: predicate.Equals.port, expected: cloneJsonValue(predicate.Equals.expected) } };
      if ('JsonPointerTruthy' in predicate) return { JsonPointerTruthy: { ...predicate.JsonPointerTruthy } };
      if ('NumberAtLeast' in predicate) return { NumberAtLeast: { ...predicate.NumberAtLeast } };
      return predicate satisfies never;
    }),
    ...(policy.exit_when !== undefined ? { exit_when: policy.exit_when } : {}),
  };
}

export function cloneAgentOverride(overrides: AgentOverride | null | undefined): AgentOverride | null {
  return overrides !== undefined && overrides !== null ? structuredClone(overrides) : null;
}

export function cloneTurnTasks(tasks: readonly FlowNodeTurnTask[] | null | undefined): FlowNodeTurnTask[] | null {
  if (tasks === undefined || tasks === null) return null;
  return tasks.map((task) => ({
    turn_id: task.turn_id,
    ...(task.task_prompt !== undefined ? { task_prompt: task.task_prompt } : {}),
    ...(task.output_kind !== undefined ? { output_kind: task.output_kind } : {}),
    ...(task.position !== undefined ? { position: task.position !== null ? { ...task.position } : null } : {}),
    ...(task.parent_loop_id !== undefined ? { parent_loop_id: task.parent_loop_id } : {}),
  }));
}

export function cloneTalkLines(talks: readonly FlowTalkLineDef[] | null | undefined): FlowTalkLineDef[] | null {
  if (talks === undefined || talks === null) return null;
  return talks.map((talk) => ({
    id: talk.id,
    from_node: talk.from_node,
    to_node: talk.to_node,
    ...(talk.direction !== undefined ? { direction: talk.direction } : {}),
    ...(talk.turn_id !== undefined ? { turn_id: talk.turn_id } : {}),
    ...(talk.enabled !== undefined ? { enabled: talk.enabled } : {}),
    ...(talk.max_messages !== undefined ? { max_messages: talk.max_messages } : {}),
    ...(talk.purpose !== undefined ? { purpose: talk.purpose } : {}),
    ...(talk.step_overrides !== undefined
      ? { step_overrides: talk.step_overrides !== null ? talk.step_overrides.map((o) => ({ ...o })) : null }
      : {}),
  }));
}

export function cloneRouterBranchRule(rule: RouterBranchRule): RouterBranchRule {
  return {
    id: rule.id,
    ...(rule.label !== undefined ? { label: rule.label } : {}),
    ...(rule.when !== undefined ? { when: rule.when } : {}),
    is_default: rule.is_default,
    ...(rule.target_port !== undefined ? { target_port: rule.target_port } : {}),
  };
}

export function cloneTurnDef(turn: FlowTurnDef): FlowTurnDef {
  return {
    id: turn.id,
    order_index: turn.order_index,
    title: turn.title,
    description: turn.description,
    output_name: turn.output_name ?? null,
    output_kind: turn.output_kind ?? null,
    conversation_turns: turn.conversation_turns ?? null,
    ...(turn.gate !== undefined ? { gate: turn.gate !== null ? { ...turn.gate } : null } : {}),
    ...(turn.wait_for_me !== undefined ? { wait_for_me: turn.wait_for_me } : {}),
    ...(turn.inputs !== undefined ? { inputs: turn.inputs !== null ? turn.inputs.map((input) => ({ ...input })) : null } : {}),
    ...(turn.allow_subflow !== undefined ? { allow_subflow: turn.allow_subflow } : {}),
    ...(turn.requires !== undefined ? { requires: turn.requires !== null ? [...turn.requires] : null } : {}),
    ...(turn.app_tools !== undefined ? { app_tools: turn.app_tools !== null ? [...turn.app_tools] : null } : {}),
    ...(turn.optional !== undefined ? { optional: turn.optional } : {}),
    ...(turn.parallel_fan_out !== undefined ? { parallel_fan_out: turn.parallel_fan_out } : {}),
    ...(turn.conversations_allowed !== undefined ? { conversations_allowed: turn.conversations_allowed } : {}),
    ...(turn.skippable_when !== undefined ? { skippable_when: turn.skippable_when } : {}),
    ...(turn.step_mode !== undefined ? { step_mode: turn.step_mode } : {}),
    ...(turn.prerequisite_outputs !== undefined
      ? { prerequisite_outputs: turn.prerequisite_outputs !== null ? [...turn.prerequisite_outputs] : null }
      : {}),
    ...(turn.max_parallel_cards !== undefined ? { max_parallel_cards: turn.max_parallel_cards } : {}),
    ...(turn.check_by !== undefined ? { check_by: turn.check_by } : {}),
    ...(turn.max_check_retries !== undefined ? { max_check_retries: turn.max_check_retries } : {}),
    ...(turn.protected_documents !== undefined
      ? { protected_documents: turn.protected_documents !== null ? [...turn.protected_documents] : null }
      : {}),
    ...(turn.forbid_protected_doc_edits !== undefined ? { forbid_protected_doc_edits: turn.forbid_protected_doc_edits } : {}),
    ...(turn.allow_off_round_consults !== undefined ? { allow_off_round_consults: turn.allow_off_round_consults } : {}),
    ...(turn.question_policy !== undefined ? { question_policy: turn.question_policy } : {}),
    ...(turn.segment !== undefined ? { segment: turn.segment } : {}),
    ...(turn.after_cadence !== undefined ? { after_cadence: turn.after_cadence } : {}),
  };
}

export function extractAgentBindingDef(node: FlowNode): FlowAgentBindingDef {
  if (!('Agent' in node.kind)) throw new Error(`Expected Agent node: ${node.id}`);
  const clonedOverrides = cloneAgentOverride(node.kind.Agent.overrides);
  const clonedOverridePatch = cloneAgentOverride(node.ui_meta?.override_patch);
  const requiredOutput = node.kind.Agent.required_output ?? null;
  return {
    node_id: node.id,
    label: node.label,
    agent_id: getFlowNodeAgentId(node),
    ...(requiredOutput !== null ? { output_kind: requiredOutput } : {}),
    turn_id: node.ui_meta?.turn_id ?? null,
    round_id: node.ui_meta?.round_id ?? null,
    parent_loop_id: node.ui_meta?.parent_loop_id ?? null,
    gate_role: node.ui_meta?.gate_role ?? null,
    consult_agent_names: node.ui_meta?.consult_agent_names ? [...node.ui_meta.consult_agent_names] : null,
    output_globs: node.kind.Agent.output_globs.length > 0 ? [...node.kind.Agent.output_globs] : null,
    ...(clonedOverrides !== null ? { overrides: clonedOverrides } : {}),
    ...(clonedOverridePatch !== null ? { override_patch: clonedOverridePatch } : {}),
    ...(node.ui_meta?.enabled !== undefined ? { enabled: node.ui_meta.enabled } : {}),
    ...(node.ui_meta?.turn_tasks !== undefined ? { turn_tasks: cloneTurnTasks(node.ui_meta.turn_tasks) } : {}),
    ...(node.ui_meta?.owned_paths !== undefined
      ? { owned_paths: node.ui_meta.owned_paths !== null ? [...node.ui_meta.owned_paths] : null }
      : {}),
    ...(node.ui_meta?.stops_yolo !== undefined ? { stops_yolo: node.ui_meta.stops_yolo } : {}),
    position: { ...node.position },
  };
}

export function compileAgentBindingToNode(agentDef: FlowAgentBindingDef, emptyUiMeta: FlowNodeUiMeta): FlowNode {
  const kind: NodeKind = {
    Agent: {
      agent_id: agentDef.agent_id ?? null,
      overrides: cloneAgentOverride(agentDef.overrides),
      output_globs: agentDef.output_globs ? [...agentDef.output_globs] : [],
      required_output: agentDef.output_kind ?? null,
    },
  };
  const ports = createDefaultPortsForKind(kind);
  const clonedOverridePatch = cloneAgentOverride(agentDef.override_patch);
  return {
    id: agentDef.node_id,
    label: agentDef.label,
    position: { ...agentDef.position },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: {
      ...emptyUiMeta,
      turn_id: agentDef.turn_id ?? null,
      round_id: agentDef.round_id ?? null,
      parent_loop_id: agentDef.parent_loop_id ?? null,
      gate_role: agentDef.gate_role ?? null,
      consult_agent_names: agentDef.consult_agent_names ? [...agentDef.consult_agent_names] : null,
      ...(clonedOverridePatch !== null ? { override_patch: clonedOverridePatch } : {}),
      ...(agentDef.enabled !== undefined ? { enabled: agentDef.enabled } : {}),
      ...(agentDef.turn_tasks !== undefined ? { turn_tasks: cloneTurnTasks(agentDef.turn_tasks) } : {}),
      ...(agentDef.owned_paths !== undefined
        ? { owned_paths: agentDef.owned_paths !== null ? [...agentDef.owned_paths] : null }
        : {}),
      ...(agentDef.stops_yolo !== undefined ? { stops_yolo: agentDef.stops_yolo } : {}),
    },
  };
}

export function extractRouterBindingDef(node: FlowNode): FlowRouterBindingDef {
  if (!('Router' in node.kind)) throw new Error(`Expected Router node: ${node.id}`);
  return {
    node_id: node.id,
    label: node.label,
    turn_id: node.ui_meta?.turn_id ?? null,
    round_id: node.ui_meta?.round_id ?? null,
    parent_loop_id: node.ui_meta?.parent_loop_id ?? null,
    route_field: node.kind.Router.route_field ?? null,
    routes: (node.kind.Router.routes ?? []).map((rule) => cloneRouterBranchRule(rule)),
    position: { ...node.position },
    enabled: node.ui_meta?.enabled ?? null,
  };
}

export function compileRouterBindingToNode(routerDef: FlowRouterBindingDef, emptyUiMeta: FlowNodeUiMeta): FlowNode {
  const routerKind: NodeKind = {
    Router: {
      route_field: routerDef.route_field ?? null,
      routes: (routerDef.routes ?? []).map((rule) => cloneRouterBranchRule(rule)),
    },
  };
  const routerPorts = createDefaultPortsForKind(routerKind);
  return {
    id: routerDef.node_id,
    label: routerDef.label,
    position: { ...routerDef.position },
    kind: routerKind,
    inputs: routerPorts.inputs,
    outputs: routerPorts.outputs,
    ui_meta: {
      ...emptyUiMeta,
      turn_id: routerDef.turn_id ?? null,
      round_id: routerDef.round_id ?? null,
      parent_loop_id: routerDef.parent_loop_id ?? null,
      enabled: routerDef.enabled ?? null,
    },
  };
}

/** A flow step's entry in `subflow_nodes`: the fields of its kind and where it sits. */
export function extractSubFlowBindingDef(node: FlowNode): FlowSubFlowBindingDef {
  if (!('SubFlow' in node.kind)) throw new Error(`Expected SubFlow node: ${node.id}`);
  return {
    node_id: node.id,
    label: node.label,
    ...structuredClone(node.kind.SubFlow),
    turn_id: node.ui_meta?.turn_id ?? null,
    round_id: node.ui_meta?.round_id ?? null,
    parent_loop_id: node.ui_meta?.parent_loop_id ?? null,
    position: { ...node.position },
    enabled: node.ui_meta?.enabled ?? null,
  };
}

export function compileSubFlowBindingToNode(def: FlowSubFlowBindingDef, emptyUiMeta: FlowNodeUiMeta): FlowNode {
  const { node_id: id, label, turn_id, round_id, parent_loop_id, position, enabled, ...fields } = def;
  const kind: NodeKind = { SubFlow: structuredClone(fields) };
  const ports = createDefaultPortsForKind(kind);
  return {
    id,
    label,
    position: { ...position },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: {
      ...emptyUiMeta,
      turn_id: turn_id ?? null,
      round_id: round_id ?? null,
      parent_loop_id: parent_loop_id ?? null,
      enabled: enabled ?? null,
    },
  };
}

export function extractConnectionDef(edge: FlowEdge): FlowConnectionDef {
  const interaction: EdgeInteraction = edge.interaction ?? 'OutputHandoff';
  return {
    id: edge.id,
    from_node: edge.source_node,
    from_port: edge.source_port,
    to_node: edge.target_node,
    to_port: edge.target_port,
    kind: edge.kind,
    interaction,
    ...(edge.when !== undefined ? { when: edge.when } : {}),
    ...(edge.is_default !== undefined ? { is_default: edge.is_default } : {}),
    ...(edge.fan_out !== undefined ? { fan_out: edge.fan_out } : {}),
    ...(edge.handoff_mode !== undefined ? { handoff_mode: edge.handoff_mode } : {}),
  };
}

export function compileConnectionToEdge(conn: FlowConnectionDef): FlowEdge {
  return {
    id: conn.id,
    source_node: conn.from_node,
    source_port: conn.from_port,
    target_node: conn.to_node,
    target_port: conn.to_port,
    kind: conn.kind,
    interaction: conn.interaction,
    ...(conn.when !== undefined ? { when: conn.when } : {}),
    ...(conn.is_default !== undefined ? { is_default: conn.is_default } : {}),
    ...(conn.fan_out !== undefined ? { fan_out: conn.fan_out } : {}),
    ...(conn.handoff_mode !== undefined ? { handoff_mode: conn.handoff_mode } : {}),
  };
}

function cloneDefaultPins(
  pins: readonly FlowDefaultPinDef[] | null | undefined,
): FlowDefaultPinDef[] | null {
  if (pins === undefined || pins === null) return null;
  return pins.map((pin) => ({
    name: pin.name,
    ...(pin.label !== undefined ? { label: pin.label } : {}),
    source: { ...pin.source },
    ...(pin.value_kind !== undefined ? { value_kind: pin.value_kind } : {}),
    ...(pin.unit !== undefined ? { unit: pin.unit } : {}),
  }));
}

/** A copy of a flow's repeat that shares nothing with it. */
function cloneFlowRepeat(repeat: FlowRepeat | null): FlowRepeat | null {
  if (repeat === null) return null;
  const { rules, ...rest } = repeat;
  return {
    ...rest,
    mode: { ...repeat.mode },
    ...(rules !== undefined ? { rules: rules === null ? null : rules.map((rule) => ({ ...rule })) } : {}),
  };
}

/** A copy of what a flow takes and returns that shares nothing with it. */
function cloneFlowInterface(def: FlowInterfaceDef | null): FlowInterfaceDef | null {
  if (def === null) return null;
  return {
    ...(def.takes !== undefined ? { takes: def.takes.map((take) => ({ ...take })) } : {}),
    ...(def.returns !== undefined ? { returns: def.returns.map((value) => ({ ...value })) } : {}),
  };
}

export function extractGraphMetaExtras(
  uiMeta: FlowGraphUiMeta | null | undefined,
): Pick<FlowConfigFile, 'talk_lines' | 'prerequisites' | 'sort_index' | 'default_pins' | 'default_responder_agent_id' | 'question_policy' | 'max_questions_per_asking' | 'repeat' | 'interface' | 'archived_at_utc_ms'> {
  return {
    ...(uiMeta?.talk_lines !== undefined ? { talk_lines: cloneTalkLines(uiMeta.talk_lines) } : {}),
    ...(uiMeta?.prerequisites !== undefined
      ? { prerequisites: uiMeta.prerequisites !== null ? [...uiMeta.prerequisites] : null }
      : {}),
    ...(uiMeta?.sort_index !== undefined ? { sort_index: uiMeta.sort_index } : {}),
    ...(uiMeta?.default_pins !== undefined
      ? { default_pins: cloneDefaultPins(uiMeta.default_pins) }
      : {}),
    ...(uiMeta?.default_responder_agent_id !== undefined
      ? { default_responder_agent_id: uiMeta.default_responder_agent_id }
      : {}),
    ...(uiMeta?.question_policy !== undefined ? { question_policy: uiMeta.question_policy } : {}),
    ...(uiMeta?.max_questions_per_asking !== undefined ? { max_questions_per_asking: uiMeta.max_questions_per_asking } : {}),
    ...(uiMeta?.repeat !== undefined ? { repeat: cloneFlowRepeat(uiMeta.repeat) } : {}),
    ...(uiMeta?.interface !== undefined ? { interface: cloneFlowInterface(uiMeta.interface) } : {}),
    ...(uiMeta?.archived_at_utc_ms !== undefined ? { archived_at_utc_ms: uiMeta.archived_at_utc_ms } : {}),
  };
}

export function compileConfigMetaExtras(
  config: FlowConfigFile,
): Pick<FlowGraphUiMeta, 'talk_lines' | 'prerequisites' | 'sort_index' | 'default_pins' | 'default_responder_agent_id' | 'question_policy' | 'max_questions_per_asking' | 'repeat' | 'interface' | 'archived_at_utc_ms'> {
  return {
    ...(config.talk_lines !== undefined ? { talk_lines: cloneTalkLines(config.talk_lines) } : {}),
    ...(config.prerequisites !== undefined
      ? { prerequisites: config.prerequisites !== null ? [...config.prerequisites] : null }
      : {}),
    ...(config.sort_index !== undefined ? { sort_index: config.sort_index } : {}),
    ...(config.default_pins !== undefined
      ? { default_pins: cloneDefaultPins(config.default_pins) }
      : {}),
    ...(config.default_responder_agent_id !== undefined
      ? { default_responder_agent_id: config.default_responder_agent_id }
      : {}),
    ...(config.question_policy !== undefined ? { question_policy: config.question_policy } : {}),
    ...(config.max_questions_per_asking !== undefined ? { max_questions_per_asking: config.max_questions_per_asking } : {}),
    ...(config.repeat !== undefined ? { repeat: cloneFlowRepeat(config.repeat) } : {}),
    ...(config.interface !== undefined ? { interface: cloneFlowInterface(config.interface) } : {}),
    ...(config.archived_at_utc_ms !== undefined ? { archived_at_utc_ms: config.archived_at_utc_ms } : {}),
  };
}
