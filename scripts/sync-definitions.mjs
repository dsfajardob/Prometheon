#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
// The editor's own rule for a list of data fields, read as it is written (Node >= 22.18 reads
// TypeScript without a build step, as `export-compiled-flows.mjs` does).
import { validateDataFields } from '../packages/contracts/src/agentProfileRules.ts';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, '..');
// `--definitions-dir <dir>` checks another folder and writes nothing (the self-test's bad files).
const defsDirArg = process.argv.indexOf('--definitions-dir');
const defsRoot =
  defsDirArg === -1 ? path.join(repoRoot, 'definitions') : path.resolve(process.argv[defsDirArg + 1] ?? '');
const outPath = path.join(repoRoot, 'packages', 'domain', 'src', 'generatedDefinitions.ts');
const secretPatternsOutPath = path.join(repoRoot, 'packages', 'domain', 'src', 'generatedSecretPatterns.ts');
const harnessesOutPath = path.join(repoRoot, 'packages', 'domain', 'src', 'generatedHarnesses.ts');

const MIN_BOUNDING_BOX_GAP_PX = 36;
const UPPERCASE_ASCII_MONOGRAM_RE = /^[A-Z0-9]{1,3}$/;
const MAX_U32 = 0xffff_ffff;

function compareAscii(a, b) {
  if (a < b) return -1;
  if (a > b) return 1;
  return 0;
}

function validateOptionalSortIndex(fileName, data, errors) {
  if (data.sort_index === undefined || data.sort_index === null) {
    return;
  }
  if (
    typeof data.sort_index !== 'number' ||
    !Number.isInteger(data.sort_index) ||
    data.sort_index < 0 ||
    data.sort_index > MAX_U32
  ) {
    errors.push(
      `${fileName}: sort_index must be a non-negative 32-bit integer when present (got ${JSON.stringify(data.sort_index)})`,
    );
  }
}

// `definition_version` of an agent or flow file (not `schema_version`): missing or null means
// version 1, anything else must be an integer of 1 or more, as in the daemon and the UI.
function validateOptionalDefinitionVersion(fileName, data, errors) {
  const version = data.definition_version;
  if (version === undefined || version === null) {
    return;
  }
  if (typeof version !== 'number' || !Number.isInteger(version) || version < 1 || version > MAX_U32) {
    errors.push(
      `${fileName}: definition_version must be an integer of 1 or more when present (got ${JSON.stringify(version)})`,
    );
  }
}

// Who may ask the person (`question_policy`, on a flow and on each step) and the most questions
// of one asking (`max_questions_per_asking`, on the flow): the names of Rust
// `QuestionAskingPolicy` and the cap `QUESTIONS_PER_ASKING_MAX`, as in the daemon and the UI.
// Missing or null means the default.
const QUESTION_POLICIES = new Set(['never', 'when_unclear', 'always']);
const QUESTIONS_PER_ASKING_MAX = 8;

function validateQuestionFields(fileName, data, turns, errors) {
  const policyProblem = (where, value) =>
    value === undefined || value === null || QUESTION_POLICIES.has(value)
      ? []
      : [`${fileName}: ${where}question_policy must be one of ${[...QUESTION_POLICIES].join(', ')} (got ${JSON.stringify(value)})`];
  errors.push(...policyProblem('', data.question_policy));
  for (const turn of turns) {
    if (isNonNullObject(turn)) errors.push(...policyProblem(`turn '${String(turn.id)}' `, turn.question_policy));
  }
  const cap = data.max_questions_per_asking;
  if (cap !== undefined && cap !== null && (!Number.isInteger(cap) || cap < 1 || cap > QUESTIONS_PER_ASKING_MAX)) {
    errors.push(
      `${fileName}: max_questions_per_asking must be an integer from 1 to ${String(QUESTIONS_PER_ASKING_MAX)} (got ${JSON.stringify(cap)})`,
    );
  }
}

function getDefinitionNodeDimensions(node, role) {
  if (role === 'endpoint') {
    return { width: 96, height: 38 };
  }
  if (role === 'input') {
    return { width: 204, height: 84 };
  }
  if (role === 'router') {
    return { width: 180, height: 88 };
  }
  if (role === 'code') {
    return { width: 212, height: 96 };
  }
  const gateRole = node.gate_role ?? null;
  if (gateRole === 'AutoDecision' || gateRole === 'LoopRouter') {
    return { width: 132, height: 64 };
  }
  if (gateRole === 'HumanReview') {
    return { width: 184, height: 76 };
  }
  return { width: 212, height: 96 };
}

function isNonNullObject(value) {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function readDirJsonEntries(subdir, errors) {
  const dir = path.join(defsRoot, subdir);
  if (!fs.existsSync(dir)) {
    errors.push(`Missing definitions directory: definitions/${subdir}`);
    return [];
  }
  const files = fs
    .readdirSync(dir)
    .filter((f) => {
      if (f.startsWith('.') || !f.endsWith('.json')) {
        return false;
      }
      return fs.statSync(path.join(dir, f)).isFile();
    })
    .sort(compareAscii);
  const entries = [];
  for (const file of files) {
    const fileName = `${subdir}/${file}`;
    const rawJson = fs.readFileSync(path.join(dir, file), 'utf8');
    try {
      const data = JSON.parse(rawJson);
      if (!isNonNullObject(data)) {
        errors.push(`${fileName}: root value must be a JSON object`);
        continue;
      }
      entries.push({ fileName, rawJson, data });
    } catch (error) {
      const msg = error instanceof Error ? error.message : String(error);
      errors.push(`${fileName}: invalid JSON (${msg})`);
    }
  }
  return entries;
}

const COORDINATOR_COMMAND_KINDS = new Set([
  'session_state',
  'read_artifact',
  'pause_session',
  'resume_session',
  'create_card',
  'return_card_to_backlog',
  'request_cards_step',
]);

function validateCoordinatorCommands(fileName, data, errors) {
  const cmds = data.coordinator_commands;
  if (cmds === undefined || cmds === null) {
    return;
  }
  if (!Array.isArray(cmds)) {
    errors.push(
      `${fileName}: coordinator_commands must be an array when present (got ${JSON.stringify(cmds)})`,
    );
    return;
  }
  if (data.runtime_kind === 'custom_program' && cmds.length > 0) {
    errors.push(`${fileName}: custom_program agent cannot declare coordinator_commands`);
  }
  const seen = new Set();
  for (const cmd of cmds) {
    if (typeof cmd !== 'string' || !COORDINATOR_COMMAND_KINDS.has(cmd)) {
      errors.push(`${fileName}: coordinator_commands contains unknown command '${String(cmd)}'`);
    } else if (seen.has(cmd)) {
      errors.push(`${fileName}: coordinator_commands contains duplicate command '${cmd}'`);
    } else {
      seen.add(cmd);
    }
  }
}

function validateAgents(agentEntries, errors) {
  const knownAgentIds = new Set();
  for (const { fileName, data } of agentEntries) {
    if (data.schema_version !== 1) {
      errors.push(`${fileName}: schema_version must be 1 (got ${String(data.schema_version)})`);
    }
    if (typeof data.agent_id !== 'string' || data.agent_id.trim().length === 0) {
      errors.push(`${fileName}: agent_id must be a non-empty string`);
    } else if (knownAgentIds.has(data.agent_id)) {
      errors.push(`${fileName}: duplicate agent_id '${data.agent_id}'`);
    } else {
      knownAgentIds.add(data.agent_id);
    }
    if (typeof data.icon_glyph !== 'string' || !UPPERCASE_ASCII_MONOGRAM_RE.test(data.icon_glyph)) {
      errors.push(
        `${fileName}: icon_glyph must be 1-3 uppercase ASCII alphanumeric characters (got ${JSON.stringify(data.icon_glyph)})`,
      );
    }
    validateOptionalSortIndex(fileName, data, errors);
    validateOptionalDefinitionVersion(fileName, data, errors);
    validateAssetWorkerBlock(fileName, data, errors);
    validateCoordinatorCommands(fileName, data, errors);
    // A shipped agent that is to leave files behind may write them (night-20261230 #28: the
    // fix planner expected docs/fix-plan.md with no tool that writes a file).
    const expected = data.output_contract?.kind === 'text' ? data.output_contract.expected_files : null;
    if (Array.isArray(expected) && expected.length > 0 && data.tools?.edit !== true && data.tools?.shell !== true) {
      errors.push(
        `${fileName}: output_contract.expected_files lists ${expected.join(', ')} but tools.edit and tools.shell are off, so the agent cannot write them`,
      );
    }
    // A shipped agent's data fields follow the rule an imported agent file follows.
    const fields = data.output_contract?.kind === 'data' ? data.output_contract.fields : null;
    if (Array.isArray(fields)) {
      for (const [field, message] of Object.entries(validateDataFields(fields))) {
        errors.push(`${fileName}: ${field}: ${message}`);
      }
    }
  }
  return knownAgentIds;
}

function hasValidPosition(node) {
  return (
    isNonNullObject(node) &&
    isNonNullObject(node.position) &&
    typeof node.position.x === 'number' &&
    Number.isFinite(node.position.x) &&
    typeof node.position.y === 'number' &&
    Number.isFinite(node.position.y)
  );
}

// Step transition fields. These rules match `DefinitionRegistry` (packages/domain) and the
// whitelist of `crates/flow-engine/src/conditions.rs`.
const STEP_SKIP_CONDITIONS = new Set(['input_is_spec', 'user_authored_cards']);
const STEP_MODES = new Set(['standard', 'per_card_loop']);
const STEP_SEGMENTS = new Set(['before', 'main', 'after']);
const AFTER_CADENCES = new Set(['each_round', 'session_end']);
const MAX_CONDITION_LEN = 512;
const CONDITION_WORDS = new Set(['output', 'card', 'tag', 'iteration', 'context', 'verdict', 'approved', 'given', 'true', 'false', 'null']);
const CONDITION_KEYWORDS = new Set(['and', 'or', 'not', 'in', 'contains']);
const CONDITION_OPERATORS = new Set(['==', '!=', '<', '<=', '>', '>=', '&&', '||', '!']);

function findConditionProblem(raw) {
  const chars = Array.from(raw.trim());
  if (chars.length > MAX_CONDITION_LEN) {
    return `is ${String(chars.length)} characters long; at most ${String(MAX_CONDITION_LEN)}`;
  }
  const isDigit = (c) => c !== undefined && c >= '0' && c <= '9';
  let i = 0;
  let afterOperand = false;
  let afterDot = false;
  while (i < chars.length) {
    const start = i;
    const ch = chars[i];
    i += 1;
    if (/\s/.test(ch)) continue;
    if (ch === '"' || ch === "'") {
      while (i < chars.length) {
        const c = chars[i];
        i += c === '\\' ? 2 : 1;
        if (c === ch) break;
      }
      afterOperand = true;
    } else if (isDigit(ch) || (ch === '-' && !afterOperand && isDigit(chars[i]))) {
      while (isDigit(chars[i]) || chars[i] === '.') i += 1;
      afterOperand = true;
      afterDot = false;
    } else if (/[A-Za-z_]/.test(ch)) {
      while (chars[i] !== undefined && /[A-Za-z0-9_-]/.test(chars[i])) i += 1;
      const word = chars.slice(start, i).join('');
      const isOperand = afterDot || CONDITION_WORDS.has(word);
      if (!isOperand && !CONDITION_KEYWORDS.has(word)) {
        return afterOperand ? `uses unknown operator '${word}'` : `uses unknown name '${word}'`;
      }
      afterOperand = isOperand;
      afterDot = false;
    } else if ('=!<>&|'.includes(ch)) {
      while ('=!<>&|'.includes(chars[i] ?? 'x')) i += 1;
      const op = chars.slice(start, i).join('');
      if (!CONDITION_OPERATORS.has(op)) return `uses unknown operator '${op}'`;
      afterOperand = false;
    } else if (ch === '.') {
      afterDot = true;
    } else if (ch === ')' || ch === ']') {
      afterOperand = true;
    } else if (ch === '(' || ch === '[' || ch === ',') {
      afterOperand = false;
    } else {
      return `uses unknown operator '${ch}'`;
    }
  }
  return null;
}

// The most revisions a step check may ask for; the same cap as Rust `MAX_CHECK_RETRIES`.
const MAX_CHECK_RETRIES = 5;

function isSafeRelativePath(raw) {
  if (typeof raw !== 'string' || raw.includes('\0')) return false;
  const trimmed = raw.trim();
  if (trimmed.length === 0 || /^[/\\]/.test(trimmed) || /^[A-Za-z]:/.test(trimmed)) return false;
  const segments = trimmed.split(/[/\\]/);
  return !segments.includes('..') && segments.some((s) => s.length > 0 && s !== '.');
}

// One concrete file inside the documents folder: the rule of Rust `documents_of_record_paths`.
function isDocumentOfRecordPath(docPath) {
  return !/[*?[{]/.test(docPath) && isSafeRelativePath(docPath);
}

// A protected document is a safe relative file path that an agent bound to the step declares
// in its Text contract's expected files, or that an agent node of the step lists in its
// `output_globs` as an exact path (no `*`, `?`, `[` or `{`).
//
// The documents a step may protect; the rule of Rust `protectable_documents`.
function stepProtectableDocuments(stepId, agents, agentContracts) {
  const may = new Set();
  for (const binding of agents.filter((a) => isNonNullObject(a) && a.turn_id === stepId)) {
    const contract = agentContracts.get(binding.agent_id);
    const declared = contract?.kind === 'text' && Array.isArray(contract.expected_files) ? contract.expected_files : [];
    const captured = Array.isArray(binding.output_globs) ? binding.output_globs.filter((g) => typeof g === 'string') : [];
    for (const file of [...declared, ...captured].map((f) => String(f).trim())) {
      if (isDocumentOfRecordPath(file)) may.add(file);
    }
  }
  return may;
}

function validateStepCheckFields(fileName, turns, agents, agentContracts, errors) {
  const steps = turns.filter(isNonNullObject);
  for (const turn of steps) {
    const id = String(turn.id);
    if (turn.check_by != null) {
      const agent = agents.find((a) => isNonNullObject(a) && a.node_id === turn.check_by);
      const kind = agent?.output_kind ?? steps.find((s) => agent && s.id === agent.turn_id)?.output_kind;
      if (!agent) errors.push(`${fileName}: turn '${id}' check_by names unknown agent node '${String(turn.check_by)}'`);
      else if (kind !== 'Verdict') errors.push(`${fileName}: turn '${id}' check_by names '${String(turn.check_by)}', which outputs no Verdict`);
    }
    for (const field of ['max_check_retries', 'protected_documents', 'forbid_protected_doc_edits']) {
      if (turn[field] != null && turn.check_by == null) errors.push(`${fileName}: turn '${id}' ${field} needs check_by`);
    }
    const cap = turn.max_check_retries;
    if (cap != null && (!Number.isInteger(cap) || cap < 1 || cap > MAX_CHECK_RETRIES)) {
      errors.push(`${fileName}: turn '${id}' max_check_retries must be an integer from 1 to ${MAX_CHECK_RETRIES}`);
    }
    const docs = turn.protected_documents;
    if (docs != null && !Array.isArray(docs)) {
      errors.push(`${fileName}: turn '${id}' protected_documents must be a list of paths`);
    } else if (Array.isArray(docs)) {
      const declared = stepProtectableDocuments(turn.id, agents, agentContracts);
      for (const doc of docs) {
        const docPath = typeof doc === 'string' ? doc.trim() : null;
        if (docPath === null || !isDocumentOfRecordPath(docPath)) {
          errors.push(`${fileName}: turn '${id}' protected_documents path '${String(doc)}' must name one file inside the documents folder, not a pattern`);
        } else if (!declared.has(docPath)) {
          errors.push(`${fileName}: turn '${id}' protected_documents path '${docPath}' is not a document of record this step declares or captures by an exact path`);
        }
      }
    }
    if (turn.forbid_protected_doc_edits != null && typeof turn.forbid_protected_doc_edits !== 'boolean') {
      errors.push(`${fileName}: turn '${id}' forbid_protected_doc_edits must be true or false`);
    }
  }
}

// Router route conditions: the prefix and whitelist text of Rust `check_router_routes` and of
// `DefinitionRegistry` (packages/domain). An owner route reads a card as the router reads an
// output: `tag` is the card's tag and `card.folder_id` its folder.
function validateRouterRoutes(fileName, routers, errors) {
  for (const router of (Array.isArray(routers) ? routers : []).filter(isNonNullObject)) {
    for (const route of (Array.isArray(router.routes) ? router.routes : []).filter(isNonNullObject)) {
      if (route.when == null) continue;
      const problem = typeof route.when === 'string' ? findConditionProblem(route.when) : 'must be a string';
      if (problem !== null) {
        errors.push(`${fileName}: Router '${String(router.node_id)}' route '${String(route.id)}' condition ${problem}`);
      }
    }
  }
}

function validateStepTransitionFields(fileName, turns, connections, errors) {
  const steps = turns.filter(isNonNullObject);
  for (const turn of steps) {
    const id = String(turn.id);
    if (turn.skippable_when != null && !STEP_SKIP_CONDITIONS.has(turn.skippable_when)) {
      errors.push(`${fileName}: turn '${id}' skippable_when must be input_is_spec or user_authored_cards`);
    }
    if (turn.step_mode != null && !STEP_MODES.has(turn.step_mode)) {
      errors.push(`${fileName}: turn '${id}' step_mode must be standard or per_card_loop`);
    }
    if (turn.segment != null && !STEP_SEGMENTS.has(turn.segment)) {
      errors.push(`${fileName}: turn '${id}' segment must be before, main or after`);
    }
    if (turn.after_cadence != null && !AFTER_CADENCES.has(turn.after_cadence)) {
      errors.push(`${fileName}: turn '${id}' after_cadence must be each_round or session_end`);
    }
    const maxCards = turn.max_parallel_cards;
    if (maxCards != null && (!Number.isInteger(maxCards) || maxCards < 1 || maxCards > MAX_U32)) {
      errors.push(`${fileName}: turn '${id}' max_parallel_cards must be an integer >= 1`);
    }
    if (turn.prerequisite_outputs == null) continue;
    if (!Array.isArray(turn.prerequisite_outputs)) {
      errors.push(`${fileName}: turn '${id}' prerequisite_outputs must be an array of output names`);
      continue;
    }
    const upstream = new Set(
      steps.filter((other) => Number(other.order_index) < Number(turn.order_index)).map((other) => other.output_name),
    );
    for (const name of turn.prerequisite_outputs) {
      if (typeof name !== 'string' || !upstream.has(name)) {
        errors.push(`${fileName}: turn '${id}' prerequisite_outputs names '${String(name)}', which no earlier step outputs`);
      }
    }
  }
  for (const conn of connections.filter(isNonNullObject)) {
    if (conn.when == null) continue;
    const problem = typeof conn.when === 'string' ? findConditionProblem(conn.when) : 'must be a string';
    if (problem !== null) errors.push(`${fileName}: connection '${String(conn.id)}' condition ${problem}`);
  }
}

function validateFlows(flowEntries, knownAgentIds, agentContracts, errors) {
  const knownFlowById = new Map();

  for (const { fileName, data } of flowEntries) {
    if (data.schema_version !== 1) {
      errors.push(`${fileName}: schema_version must be 1 (got ${String(data.schema_version)})`);
    }
    if (typeof data.flow_id !== 'string' || data.flow_id.trim().length === 0) {
      errors.push(`${fileName}: flow_id must be a non-empty string`);
    } else if (knownFlowById.has(data.flow_id)) {
      errors.push(`${fileName}: duplicate flow_id '${data.flow_id}'`);
    } else {
      knownFlowById.set(data.flow_id, data);
    }
    validateOptionalSortIndex(fileName, data, errors);
    validateOptionalDefinitionVersion(fileName, data, errors);

    const rounds = Array.isArray(data.rounds) ? data.rounds : [];
    const turns = Array.isArray(data.turns) ? data.turns : [];
    const inputs = Array.isArray(data.inputs) ? data.inputs : [];
    const agents = Array.isArray(data.agents) ? data.agents : [];
    const loops = Array.isArray(data.loops) ? data.loops : [];
    const routers = Array.isArray(data.routers) ? data.routers : [];
    const codeNodes = Array.isArray(data.code_nodes) ? data.code_nodes : [];
    const subflowNodes = Array.isArray(data.subflow_nodes) ? data.subflow_nodes : [];
    const connections = Array.isArray(data.connections) ? data.connections : [];

    if (!Array.isArray(data.rounds)) errors.push(`${fileName}: rounds must be an array`);
    if (!Array.isArray(data.turns)) errors.push(`${fileName}: turns must be an array`);
    if (!Array.isArray(data.inputs)) errors.push(`${fileName}: inputs must be an array`);
    if (!Array.isArray(data.agents)) errors.push(`${fileName}: agents must be an array`);
    if (!Array.isArray(data.loops)) errors.push(`${fileName}: loops must be an array`);
    if (!Array.isArray(data.connections)) errors.push(`${fileName}: connections must be an array`);
    validateQuestionFields(fileName, data, turns, errors);

    const VALID_OUTPUT_KINDS = new Set(['Any', 'Code', 'Asset', 'Cards', 'Verdict', 'Text', 'Data']);
    const turnIds = new Set();
    for (const turn of turns) {
      if (isNonNullObject(turn) && typeof turn.id === 'string' && turn.id.length > 0) {
        turnIds.add(turn.id);
        if (
          turn.output_name !== undefined &&
          turn.output_name !== null &&
          (typeof turn.output_name !== 'string' || turn.output_name.trim().length === 0)
        ) {
          errors.push(`${fileName}: turn '${turn.id}' output_name must be a non-empty string when present`);
        }
        if (
          turn.output_kind !== undefined &&
          turn.output_kind !== null &&
          !VALID_OUTPUT_KINDS.has(turn.output_kind)
        ) {
          errors.push(`${fileName}: turn '${turn.id}' has invalid output_kind '${String(turn.output_kind)}'`);
        }
        if (
          turn.conversation_turns !== undefined &&
          turn.conversation_turns !== null &&
          (!Number.isInteger(turn.conversation_turns) || turn.conversation_turns < 1)
        ) {
          errors.push(`${fileName}: turn '${turn.id}' conversation_turns must be an integer >= 1 when present`);
        }
      } else {
        errors.push(`${fileName}: turn missing valid string id`);
      }
    }

    const roundIds = new Set();
    for (const round of rounds) {
      if (isNonNullObject(round) && typeof round.id === 'string' && round.id.length > 0) {
        roundIds.add(round.id);
        if (Array.isArray(round.turn_ids)) {
          for (const turnId of round.turn_ids) {
            if (!turnIds.has(turnId)) {
              errors.push(`${fileName}: round '${round.id}' references unknown turn_id '${String(turnId)}'`);
            }
          }
        } else {
          errors.push(`${fileName}: round '${round.id}' turn_ids must be an array`);
        }
      } else {
        errors.push(`${fileName}: round missing valid string id`);
      }
    }

    const loopIds = new Set();
    for (const loop of loops) {
      if (isNonNullObject(loop) && typeof loop.node_id === 'string' && loop.node_id.length > 0) {
        loopIds.add(loop.node_id);
      } else {
        errors.push(`${fileName}: loop missing valid node_id`);
      }
    }

    const agentNodeIds = new Set();
    for (const agent of agents) {
      if (isNonNullObject(agent) && typeof agent.node_id === 'string' && agent.node_id.length > 0) {
        agentNodeIds.add(agent.node_id);
      } else {
        errors.push(`${fileName}: agent missing valid node_id`);
      }
    }

    const allNodeIds = new Set();
    const startNode = isNonNullObject(data.start_node) ? data.start_node : null;
    const endNode = isNonNullObject(data.end_node) ? data.end_node : null;

    if (!startNode || typeof startNode.node_id !== 'string' || !hasValidPosition(startNode)) {
      errors.push(`${fileName}: start_node must have a valid node_id and numeric position`);
    } else {
      allNodeIds.add(startNode.node_id);
    }

    if (!endNode || typeof endNode.node_id !== 'string' || !hasValidPosition(endNode)) {
      errors.push(`${fileName}: end_node must have a valid node_id and numeric position`);
    } else if (allNodeIds.has(endNode.node_id)) {
      errors.push(`${fileName}: duplicate node_id '${endNode.node_id}'`);
    } else {
      allNodeIds.add(endNode.node_id);
    }

    for (const groupNode of [...inputs, ...agents, ...loops, ...routers, ...codeNodes, ...subflowNodes]) {
      if (isNonNullObject(groupNode) && typeof groupNode.node_id === 'string') {
        if (allNodeIds.has(groupNode.node_id)) {
          errors.push(`${fileName}: duplicate node_id '${groupNode.node_id}'`);
        } else {
          allNodeIds.add(groupNode.node_id);
        }
      }
    }

    for (const input of inputs) {
      if (!isNonNullObject(input)) continue;
      if (input.turn_id !== null && input.turn_id !== undefined && !turnIds.has(input.turn_id)) {
        errors.push(`${fileName}: input '${String(input.node_id)}' references unknown turn_id '${String(input.turn_id)}'`);
      }
      if (!hasValidPosition(input)) {
        errors.push(`${fileName}: input '${String(input.node_id)}' missing numeric position`);
      }
    }

    for (const agent of agents) {
      if (!isNonNullObject(agent)) continue;
      if (agent.turn_id !== null && agent.turn_id !== undefined && !turnIds.has(agent.turn_id)) {
        errors.push(`${fileName}: agent '${String(agent.node_id)}' references unknown turn_id '${String(agent.turn_id)}'`);
      }
      if (agent.round_id !== null && agent.round_id !== undefined && !roundIds.has(agent.round_id)) {
        errors.push(`${fileName}: agent '${String(agent.node_id)}' references unknown round_id '${String(agent.round_id)}'`);
      }
      if (agent.parent_loop_id !== null && agent.parent_loop_id !== undefined && !loopIds.has(agent.parent_loop_id)) {
        errors.push(
          `${fileName}: agent '${String(agent.node_id)}' references unknown parent_loop_id '${String(agent.parent_loop_id)}'`,
        );
      }
      if (agent.agent_id !== null && agent.agent_id !== undefined && !knownAgentIds.has(agent.agent_id)) {
        errors.push(`${fileName}: agent '${String(agent.node_id)}' references unknown agent_id '${String(agent.agent_id)}'`);
      }
      if (!hasValidPosition(agent)) {
        errors.push(`${fileName}: agent '${String(agent.node_id)}' missing numeric position`);
      }
    }

    const agentByNodeId = new Map(
      agents
        .filter((a) => isNonNullObject(a) && typeof a.node_id === 'string')
        .map((a) => [a.node_id, a]),
    );
    const loopByNodeId = new Map(
      loops
        .filter((l) => isNonNullObject(l) && typeof l.node_id === 'string')
        .map((l) => [l.node_id, l]),
    );

    for (const agent of agents) {
      if (!isNonNullObject(agent)) continue;
      if (agent.parent_loop_id !== null && agent.parent_loop_id !== undefined) {
        const parentLoop = loopByNodeId.get(agent.parent_loop_id);
        if (parentLoop && Array.isArray(parentLoop.member_node_ids) && !parentLoop.member_node_ids.includes(agent.node_id)) {
          errors.push(
            `${fileName}: agent '${String(agent.node_id)}' declares parent_loop_id '${String(agent.parent_loop_id)}' but is missing from its member_node_ids`,
          );
        }
      }
    }

    for (const loop of loops) {
      if (!isNonNullObject(loop)) continue;
      if (loop.turn_id !== null && loop.turn_id !== undefined && !turnIds.has(loop.turn_id)) {
        errors.push(`${fileName}: loop '${String(loop.node_id)}' references unknown turn_id '${String(loop.turn_id)}'`);
      }
      if (loop.round_id !== null && loop.round_id !== undefined && !roundIds.has(loop.round_id)) {
        errors.push(`${fileName}: loop '${String(loop.node_id)}' references unknown round_id '${String(loop.round_id)}'`);
      }
      if (!Array.isArray(loop.member_node_ids)) {
        errors.push(`${fileName}: loop '${String(loop.node_id)}' member_node_ids must be an array`);
      } else {
        for (const memberId of loop.member_node_ids) {
          if (!agentNodeIds.has(memberId)) {
            errors.push(
              `${fileName}: loop '${String(loop.node_id)}' member_node_ids references unknown agent '${String(memberId)}'`,
            );
          } else {
            const memberAgent = agentByNodeId.get(memberId);
            if (memberAgent && memberAgent.parent_loop_id !== loop.node_id) {
              errors.push(
                `${fileName}: loop '${String(loop.node_id)}' includes '${String(memberId)}' whose parent_loop_id is '${String(memberAgent.parent_loop_id)}'`,
              );
            }
          }
        }
      }
    }

    validateStepTransitionFields(fileName, turns, connections, errors);
    validateRouterRoutes(fileName, data.routers, errors);
    validateStepCheckFields(fileName, turns, agents, agentContracts, errors);

    const endNodeId = endNode && typeof endNode.node_id === 'string' ? endNode.node_id : null;
    for (const conn of connections) {
      if (!isNonNullObject(conn)) continue;
      if (endNodeId !== null && (conn.from_node === endNodeId || conn.to_node === endNodeId)) {
        errors.push(
          `${fileName}: connection '${String(conn.id)}' must not reference visual-only end_node '${endNodeId}'`,
        );
      }
      if (!allNodeIds.has(conn.from_node)) {
        errors.push(`${fileName}: connection '${String(conn.id)}' references unknown from_node '${String(conn.from_node)}'`);
      }
      if (!allNodeIds.has(conn.to_node)) {
        errors.push(`${fileName}: connection '${String(conn.id)}' references unknown to_node '${String(conn.to_node)}'`);
      }
    }

    const nonLoopNodes = [
      ...(hasValidPosition(startNode) ? [{ node: startNode, role: 'endpoint' }] : []),
      ...(hasValidPosition(endNode) ? [{ node: endNode, role: 'endpoint' }] : []),
      ...inputs.filter(hasValidPosition).map((node) => ({ node, role: 'input' })),
      ...agents.filter(hasValidPosition).map((node) => ({ node, role: 'agent' })),
      ...routers.filter(hasValidPosition).map((node) => ({ node, role: 'router' })),
      ...codeNodes.filter(hasValidPosition).map((node) => ({ node, role: 'code' })),
      // A flow step's card is as large as a code node's.
      ...subflowNodes.filter(hasValidPosition).map((node) => ({ node, role: 'code' })),
    ];
    for (let i = 0; i < nonLoopNodes.length; i += 1) {
      const entryA = nonLoopNodes[i];
      const dimsA = getDefinitionNodeDimensions(entryA.node, entryA.role);
      for (let j = i + 1; j < nonLoopNodes.length; j += 1) {
        const entryB = nonLoopNodes[j];
        const dimsB = getDefinitionNodeDimensions(entryB.node, entryB.role);
        const gapX = Math.max(
          entryA.node.position.x - (entryB.node.position.x + dimsB.width),
          entryB.node.position.x - (entryA.node.position.x + dimsA.width),
        );
        const gapY = Math.max(
          entryA.node.position.y - (entryB.node.position.y + dimsB.height),
          entryB.node.position.y - (entryA.node.position.y + dimsA.height),
        );
        if (Math.max(gapX, gapY) < MIN_BOUNDING_BOX_GAP_PX) {
          errors.push(
            `${fileName}: colliding nodes '${String(entryA.node.node_id)}' (${String(entryA.node.position.x)}, ${String(entryA.node.position.y)}) and '${String(entryB.node.node_id)}' (${String(entryB.node.position.x)}, ${String(entryB.node.position.y)}) — require bounding-box clearance >= ${String(MIN_BOUNDING_BOX_GAP_PX)}px (gapX=${String(gapX)}, gapY=${String(gapY)})`,
          );
        }
      }
    }
  }

  return knownFlowById;
}

function validateSessions(sessionEntries, knownAgentIds, knownFlowById, errors) {
  const seenTemplateIds = new Set();

  for (const { fileName, data } of sessionEntries) {
    if (data.schema_version !== 1) {
      errors.push(`${fileName}: schema_version must be 1 (got ${String(data.schema_version)})`);
    }
    if (typeof data.template_id !== 'string' || data.template_id.trim().length === 0) {
      errors.push(`${fileName}: template_id must be a non-empty string`);
    } else if (seenTemplateIds.has(data.template_id)) {
      errors.push(`${fileName}: duplicate template_id '${data.template_id}'`);
    } else {
      seenTemplateIds.add(data.template_id);
    }
    validateOptionalSortIndex(fileName, data, errors);

    const flow = typeof data.flow_id === 'string' ? knownFlowById.get(data.flow_id) : undefined;
    if (!flow) {
      errors.push(`${fileName}: flow_id '${String(data.flow_id)}' does not match any definitions/flows/*.json flow_id`);
    }

    if (!Array.isArray(data.turns)) {
      errors.push(`${fileName}: turns must be an array`);
      continue;
    }

    const flowLoops = flow && Array.isArray(flow.loops) ? flow.loops : [];
    for (const turn of data.turns) {
      if (!isNonNullObject(turn)) continue;
      if (!Array.isArray(turn.agent_ids)) {
        errors.push(`${fileName}: turn '${String(turn.id)}' agent_ids must be an array`);
      } else {
        for (const agentId of turn.agent_ids) {
          if (!knownAgentIds.has(agentId)) {
            errors.push(`${fileName}: turn '${String(turn.id)}' references unknown agent_id '${String(agentId)}'`);
          }
        }
      }
      if (turn.loop_label !== null && turn.loop_label !== undefined && flow) {
        const matchesLoop = flowLoops.some(
          (l) => isNonNullObject(l) && (l.label === turn.loop_label || l.node_id === turn.loop_label),
        );
        if (!matchesLoop) {
          errors.push(
            `${fileName}: turn '${String(turn.id)}' loop_label '${String(turn.loop_label)}' not found in flow '${String(data.flow_id)}'`,
          );
        }
      }
    }
  }
}

function compareDefinitionEntries(a, b, idField) {
  const sortA = typeof a.data.sort_index === 'number' ? a.data.sort_index : null;
  const sortB = typeof b.data.sort_index === 'number' ? b.data.sort_index : null;

  if (sortA !== null && sortB === null) {
    return -1;
  }
  if (sortA === null && sortB !== null) {
    return 1;
  }
  if (sortA !== null && sortB !== null && sortA !== sortB) {
    return sortA - sortB;
  }

  const idA = typeof a.data[idField] === 'string' ? a.data[idField] : a.fileName;
  const idB = typeof b.data[idField] === 'string' ? b.data[idField] : b.fileName;
  const idCmp = compareAscii(idA, idB);
  return idCmp !== 0 ? idCmp : compareAscii(a.fileName, b.fileName);
}

function toBundledEntries(entries, idField) {
  return [...entries]
    .sort((a, b) => compareDefinitionEntries(a, b, idField))
    .map(({ fileName, rawJson }) => ({ fileName, rawJson }));
}

const SAFE_ID_RE = /^[A-Za-z0-9][A-Za-z0-9_-]*$/;
const VALID_SECRET_CHARSETS = new Set(['key', 'upper_alnum']);
const SECRET_VAR_NAME_RE = /^[A-Za-z_][A-Za-z0-9_]*$/;

function readJsonFileEntry(fileName, errors) {
  const filePath = path.join(defsRoot, fileName);
  if (!fs.existsSync(filePath) || !fs.statSync(filePath).isFile()) {
    errors.push(`Missing definition file: definitions/${fileName}`);
    return null;
  }
  try {
    const rawJson = fs.readFileSync(filePath, 'utf8');
    const data = JSON.parse(rawJson);
    if (!isNonNullObject(data)) {
      errors.push(`${fileName}: root value must be a JSON object`);
      return null;
    }
    return { fileName, rawJson, data };
  } catch (error) {
    errors.push(`${fileName}: invalid JSON (${error instanceof Error ? error.message : String(error)})`);
    return null;
  }
}

function validateSecretPatterns(entry, errors) {
  if (!entry) return;
  const { fileName, data } = entry;
  const nonEmptyStr = (v) => typeof v === 'string' && v.trim().length > 0;
  if (data.schema_version !== 1) errors.push(`${fileName}: schema_version must be 1`);
  const seenIds = new Set();
  const claimId = (id, label) => {
    if (!nonEmptyStr(id)) errors.push(`${fileName}: ${label} must be a non-empty string`);
    else if (seenIds.has(id)) errors.push(`${fileName}: duplicate pattern id '${id}'`);
    else seenIds.add(id);
  };
  if (!Array.isArray(data.key_shapes)) errors.push(`${fileName}: key_shapes must be an array`);
  else {
    for (const [idx, s] of data.key_shapes.entries()) {
      const tag = `key_shapes[${String(idx)}]`;
      if (!isNonNullObject(s)) { errors.push(`${fileName}: ${tag} must be an object`); continue; }
      claimId(s.id, `${tag}.id`);
      if (!nonEmptyStr(s.description)) errors.push(`${fileName}: ${tag}.description must be non-empty`);
      if (!nonEmptyStr(s.prefix)) errors.push(`${fileName}: ${tag}.prefix must be non-empty`);
      if (typeof s.charset !== 'string' || !VALID_SECRET_CHARSETS.has(s.charset)) {
        errors.push(`${fileName}: ${tag}.charset has unknown charset '${String(s.charset)}'`);
      }
      if (!Number.isInteger(s.min_length) || s.min_length < 1) errors.push(`${fileName}: ${tag}.min_length must be >= 1`);
      if (s.requires_digit !== undefined && typeof s.requires_digit !== 'boolean') {
        errors.push(`${fileName}: ${tag}.requires_digit must be a boolean`);
      }
    }
  }
  if (!Array.isArray(data.line_markers)) errors.push(`${fileName}: line_markers must be an array`);
  else {
    for (const [idx, m] of data.line_markers.entries()) {
      const tag = `line_markers[${String(idx)}]`;
      if (!isNonNullObject(m)) { errors.push(`${fileName}: ${tag} must be an object`); continue; }
      claimId(m.id, `${tag}.id`);
      if (!nonEmptyStr(m.description) || !nonEmptyStr(m.starts) || !nonEmptyStr(m.ends)) {
        errors.push(`${fileName}: ${tag} requires non-empty description, starts, and ends`);
      }
    }
  }
  if (!Array.isArray(data.key_variables)) errors.push(`${fileName}: key_variables must be an array`);
  else {
    for (const [idx, name] of data.key_variables.entries()) {
      if (typeof name !== 'string' || !SECRET_VAR_NAME_RE.test(name)) {
        errors.push(`${fileName}: key_variables[${String(idx)}] must be a valid variable name`);
      } else {
        claimId(name, `key_variables[${String(idx)}]`);
      }
    }
  }
}

// A key-shaped run (a shape's prefix at a word start, then at least min_length of its charset)
// or a key variable with a value assigned, read from secret-patterns.json.
function findSecretShape(text, secretPatterns) {
  if (!secretPatterns) return null;
  const isKey = (c) => /[A-Za-z0-9_-]/.test(c);
  const inCharset = (c, charset) => (charset === 'upper_alnum' ? /[A-Z0-9]/.test(c) : isKey(c));
  for (const shape of secretPatterns.key_shapes ?? []) {
    for (let start = text.indexOf(shape.prefix); start !== -1; start = text.indexOf(shape.prefix, start + 1)) {
      if (start > 0 && isKey(text[start - 1])) continue;
      let len = 0;
      let hasDigit = false;
      for (let i = start + shape.prefix.length; i < text.length && inCharset(text[i], shape.charset); i += 1) {
        len += 1;
        if (/[0-9]/.test(text[i])) hasDigit = true;
      }
      if (len >= shape.min_length && (shape.requires_digit !== true || hasDigit)) return shape.id;
    }
  }
  for (const name of secretPatterns.key_variables ?? []) {
    if (new RegExp(`(^|[^A-Za-z0-9_])${name}\\s*[=:]\\s*\\S`).test(text)) return name;
  }
  return null;
}

// A flow step's input template and fixed given values become a child session's brief, and what
// a flow takes and returns is described in its prompts: no secret-shaped value may sit in any
// `subflow_nodes` entry or in `interface` (Rust scans the whole flow file). What a flow takes
// follows the rule of a data output's fields.
function validateSubflowSecrets(flowEntries, secretPatterns, errors) {
  for (const { fileName, data } of flowEntries) {
    for (const [idx, node] of (Array.isArray(data.subflow_nodes) ? data.subflow_nodes : []).entries()) {
      const hit = findSecretShape(JSON.stringify(node), secretPatterns);
      if (hit !== null) errors.push(`${fileName}: subflow_nodes[${String(idx)}] holds a secret-shaped value (${hit})`);
    }
    if (data.interface === undefined) continue;
    const hit = findSecretShape(JSON.stringify(data.interface), secretPatterns);
    if (hit !== null) errors.push(`${fileName}: interface holds a secret-shaped value (${hit})`);
    const takes = Array.isArray(data.interface?.takes) ? data.interface.takes : [];
    if (takes.length === 0) continue;
    for (const why of Object.values(validateDataFields(takes))) errors.push(`${fileName}: interface.takes: ${why}`);
  }
}

// environment.json holds variable names and name patterns only, never a value. Each pattern
// follows flow_engine::env_filter::validate_env_patterns: the characters of a variable name
// plus `*`, at most 128, not `*` alone, no repeat (case ignored). Required lists: true.
const ENV_CATALOG_LISTS = { secret_name_patterns: true, secret_names: false, not_secret_names: false, strict_names: true };
const ENV_PATTERN_RE = /^[A-Za-z_*][A-Za-z0-9_*]{0,127}$/;

function validateEnvironmentCatalog(entry, secretPatterns, errors) {
  if (!entry) return;
  const { fileName, rawJson, data } = entry;
  if (data.schema_version !== 1) errors.push(`${fileName}: schema_version must be 1`);
  for (const key of Object.keys(data)) {
    if (key !== 'schema_version' && !Object.hasOwn(ENV_CATALOG_LISTS, key)) errors.push(`${fileName}: unknown key '${key}'`);
  }
  for (const [key, required] of Object.entries(ENV_CATALOG_LISTS)) {
    const list = data[key];
    if (list === undefined && !required) continue;
    if (!Array.isArray(list) || (required && list.length === 0)) {
      errors.push(`${fileName}: ${key} must be ${required ? 'a non-empty' : 'an'} array`);
      continue;
    }
    const seen = new Set();
    for (const [idx, pattern] of list.entries()) {
      const tag = `${key}[${String(idx)}]`;
      if (typeof pattern !== 'string' || !ENV_PATTERN_RE.test(pattern) || /^\*+$/.test(pattern)) {
        errors.push(`${fileName}: ${tag} must be a variable name pattern (letters, digits, _ and *; not * alone)`);
      } else if (seen.has(pattern.toUpperCase())) {
        errors.push(`${fileName}: ${tag} repeats an earlier pattern`);
      } else {
        seen.add(pattern.toUpperCase());
      }
    }
  }
  const hit = findSecretShape(rawJson, secretPatterns);
  if (hit !== null) errors.push(`${fileName}: holds a secret-shaped value (${hit})`);
}

function validateCleanCodePatterns(entry, secretPatterns, errors) {
  if (!entry) return;
  const { fileName, data } = entry;
  if (data.schema_version !== 1) errors.push(`${fileName}: schema_version must be 1`);
  if (!Array.isArray(data.patterns) || data.patterns.length === 0) {
    errors.push(`${fileName}: patterns must be a non-empty array`);
    return;
  }
  const seen = new Set();
  for (const [idx, p] of data.patterns.entries()) {
    const tag = `patterns[${String(idx)}]`;
    if (!isNonNullObject(p) || typeof p.pattern !== 'string' || p.pattern.trim().length === 0) {
      errors.push(`${fileName}: ${tag}.pattern must be a non-empty string`);
      continue;
    }
    if (p.why !== undefined && (typeof p.why !== 'string' || p.why.trim().length === 0)) {
      errors.push(`${fileName}: ${tag}.why must be a non-empty string when present`);
    }
    const key = p.pattern.trim().toLowerCase();
    if (seen.has(key)) errors.push(`${fileName}: duplicate pattern '${p.pattern}'`);
    seen.add(key);
    for (const text of [p.pattern, p.why ?? '']) {
      const hit = findSecretShape(text, secretPatterns);
      if (hit !== null) errors.push(`${fileName}: ${tag} holds a secret-shaped value (${hit})`);
    }
  }
}

// Mirrors HarnessEstimateDefaults::validate (crates/flow-contracts/src/catalog.rs). Unknown
// keys are allowed so a newer key never drops the harness.
function validateEstimateDefaults(fileName, defaults, errors) {
  if (defaults === undefined || defaults === null) return;
  if (!isNonNullObject(defaults)) {
    errors.push(`${fileName}: estimate_defaults must be an object`);
    return;
  }
  for (const size of ['s', 'm', 'l', 'integration']) {
    for (const field of ['duration_secs', 'tokens']) {
      const range = isNonNullObject(defaults[size]) ? defaults[size][field] : undefined;
      const tag = `estimate_defaults.${size}.${field}`;
      const isCount = (n) => Number.isSafeInteger(n) && n >= 0;
      if (!isNonNullObject(range) || !isCount(range.min) || !isCount(range.max)) {
        errors.push(`${fileName}: ${tag} needs min and max as whole numbers of 0 or more`);
      } else if (range.min > range.max) {
        errors.push(`${fileName}: ${tag}: min ${String(range.min)} is above max ${String(range.max)}`);
      }
    }
  }
  const ratio = defaults.cache_read_ratio;
  if (typeof ratio !== 'number' || !(ratio >= 0 && ratio <= 1)) {
    errors.push(`${fileName}: estimate_defaults.cache_read_ratio must be a number between 0 and 1`);
  }
}

function validateHarnesses(harnessEntries, errors) {
  const seenHarnesses = new Set();
  const validNum = (n) => typeof n === 'number' && Number.isFinite(n) && n >= 0;
  for (const { fileName, data } of harnessEntries) {
    const stem = path.basename(fileName, '.json');
    if (data.schema_version !== 1) errors.push(`${fileName}: schema_version must be 1`);
    if (typeof data.harness_id !== 'string' || !SAFE_ID_RE.test(data.harness_id) || data.harness_id !== stem) {
      errors.push(`${fileName}: harness_id must match file stem '${stem}'`);
    } else if (seenHarnesses.has(data.harness_id)) {
      errors.push(`${fileName}: duplicate harness_id '${data.harness_id}'`);
    } else {
      seenHarnesses.add(data.harness_id);
    }
    for (const field of ['harness_class', 'display_name', 'binary_name']) {
      if (typeof data[field] !== 'string' || data[field].trim().length === 0) {
        errors.push(`${fileName}: ${field} must be a non-empty string`);
      }
    }
    for (const codeOnly of ['capabilities', 'login_probe', 'clean_run_env']) {
      if (codeOnly in data) errors.push(`${fileName}: '${codeOnly}' belongs in the harness class (D-036)`);
    }
    validateOptionalSortIndex(fileName, data, errors);
    if (data.polling_tools !== undefined && (!Array.isArray(data.polling_tools) || !data.polling_tools.every((t) => typeof t === 'string' && t.length > 0 && !/\s/.test(t)))) {
      errors.push(`${fileName}: polling_tools must be an array of tool names without spaces`);
    }
    validateEstimateDefaults(fileName, data.estimate_defaults, errors);
    const accounting = data.sub_agent_token_accounting;
    if (accounting !== undefined && accounting !== null && !['included_in_parent', 'added_separately', 'not_reported'].includes(accounting)) {
      errors.push(`${fileName}: sub_agent_token_accounting must be included_in_parent, added_separately or not_reported`);
    }

    const seenCmds = new Set();
    if (!Array.isArray(data.commands)) {
      errors.push(`${fileName}: commands must be an array`);
    } else {
      for (const cmd of data.commands) {
        if (!isNonNullObject(cmd) || typeof cmd.command !== 'string' || !cmd.command.startsWith('/') || cmd.command.trim().length < 2 || seenCmds.has(cmd.command)) {
          errors.push(`${fileName}: invalid or duplicate command '${String(cmd?.command)}'`);
        } else {
          seenCmds.add(cmd.command);
        }
        if (!isNonNullObject(cmd) || typeof cmd.label !== 'string' || cmd.label.trim().length === 0 || typeof cmd.description !== 'string' || cmd.description.trim().length === 0) {
          errors.push(`${fileName}: command '${String(cmd?.command)}' must have non-empty label and description`);
        }
        if (isNonNullObject(cmd) && cmd.args !== undefined && cmd.args !== null && (!Array.isArray(cmd.args) || !cmd.args.every((a) => typeof a === 'string'))) {
          errors.push(`${fileName}: command '${String(cmd.command)}' args must be a string array`);
        }
      }
    }

    const modelIds = new Set();
    if (!Array.isArray(data.models)) {
      errors.push(`${fileName}: models must be an array`);
    } else {
      for (const m of data.models) {
        if (!isNonNullObject(m) || typeof m.id !== 'string' || m.id.trim().length === 0 || modelIds.has(m.id)) {
          errors.push(`${fileName}: invalid or duplicate model id '${String(m?.id)}'`);
        } else {
          modelIds.add(m.id);
        }
        if (!isNonNullObject(m) || typeof m.label !== 'string' || m.label.trim().length === 0) {
          errors.push(`${fileName}: model '${String(m?.id)}' must have non-empty label`);
        }
        if (!isNonNullObject(m) || !Array.isArray(m.efforts) || !m.efforts.every((e) => typeof e === 'string' && e.trim().length > 0)) {
          errors.push(`${fileName}: model '${String(m?.id)}' efforts must be non-empty strings`);
        } else if (m.default_effort !== undefined && m.default_effort !== null && !m.efforts.includes(m.default_effort)) {
          errors.push(`${fileName}: model '${m.id}' default_effort must be in efforts`);
        }
        if (isNonNullObject(m) && m.price_per_mtok !== undefined && m.price_per_mtok !== null) {
          const p = m.price_per_mtok;
          if (!isNonNullObject(p) || !validNum(p.input) || !validNum(p.output) || (p.cached_input !== undefined && p.cached_input !== null && !validNum(p.cached_input))) {
            errors.push(`${fileName}: model '${String(m.id)}' has invalid price_per_mtok`);
          }
          // A shipped price is the provider's list, dated: a real calendar day (YYYY-MM-DD).
          const day = isNonNullObject(p) && typeof p.effective_date === 'string' ? p.effective_date : '';
          const parsed = /^\d{4}-\d{2}-\d{2}$/.test(day) ? new Date(`${day}T00:00:00Z`) : null;
          const realDay = parsed !== null && !Number.isNaN(parsed.getTime()) && parsed.toISOString().slice(0, 10) === day;
          if (isNonNullObject(p) && (p.source !== 'provider_list' || !realDay)) {
            errors.push(`${fileName}: model '${String(m.id)}' price_per_mtok needs source "provider_list" and a real effective_date`);
          }
        }
        if (isNonNullObject(m) && m.local !== undefined && m.local !== null && typeof m.local !== 'boolean') {
          errors.push(`${fileName}: model '${String(m.id)}' local must be true or false`);
        }
        if (isNonNullObject(m) && m.supports_vision !== undefined && m.supports_vision !== null && typeof m.supports_vision !== 'boolean') {
          errors.push(`${fileName}: model '${String(m.id)}' supports_vision must be true or false`);
        }
      }
    }
    if (data.default_model !== undefined && data.default_model !== null && !modelIds.has(data.default_model)) {
      errors.push(`${fileName}: default_model '${String(data.default_model)}' must match a model id`);
    }
  }
}

// Asset workers and templates: the rules of `AssetWorkerConfig`, `AssetFolder` and `AssetTemplate`
// (crates/flow-contracts/src/assets.rs) and of the template check (flow-engine asset_templates.rs).
const ASSET_WAYS = ['template', 'code', 'picture', 'tool', 'by_hand'];
const ASSET_WORKER_KEYS = ['ways', 'output_path', 'max_tries', 'candidate_count', 'watch_folder'];
const COLOUR_RE = /^#([0-9A-Fa-f]{3}|[0-9A-Fa-f]{6}|[0-9A-Fa-f]{8})$/;
// oxlint-disable-next-line no-control-regex -- control characters are what this refuses
const CONTROL_RE = /[\u0000-\u001f\u007f-\u009f]/;
const WINDOWS_DEVICE_RE = /^(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])$/;
const PATH_D_RE = /^[MmLlHhVvCcSsQqTtAaZz0-9 .,+\-eE]+$/;
const TEMPLATE_KEYS = ['schema_version', 'id', 'name', 'description', 'sort_index', 'view_width', 'view_height', 'params', 'shapes'];
const PARAM_KEYS = { color: ['name', 'default'], text: ['name', 'default', 'max_chars'], size: ['name', 'default', 'min', 'max'] };
const STYLE_KEYS = ['fill', 'stroke', 'stroke_width', 'opacity'];
// Each shape: [numbers it needs, numbers it may have, its other keys].
const SHAPES = {
  rect: [['x', 'y', 'width', 'height'], ['radius'], ['style']],
  circle: [['cx', 'cy', 'r'], [], ['style']],
  ellipse: [['cx', 'cy', 'rx', 'ry'], [], ['style']],
  line: [['x1', 'y1', 'x2', 'y2'], [], ['style']],
  polygon: [[], [], ['points', 'style']],
  path: [[], [], ['d', 'style']],
  text: [['x', 'y', 'size'], [], ['text', 'anchor', 'weight', 'style']],
  group: [[], ['dx', 'dy'], ['shapes']],
};

const isWhole = (n, min, max) => Number.isInteger(n) && n >= min && n <= max;
const isTemplateNumber = (n) => typeof n === 'number' && Number.isFinite(n) && Math.abs(n) <= 100_000;
const unknownKeys = (obj, allowed) => Object.keys(obj).filter((key) => !allowed.includes(key));
const isPlainText = (text, maxChars) => typeof text === 'string' && !CONTROL_RE.test(text) && Array.from(text).length <= maxChars;

// `AssetFolder::new`: relative, inside the project, never `.git` or `.prometheon`.
function isAssetFolder(raw) {
  if (typeof raw !== 'string' || Array.from(raw).length > 200 || CONTROL_RE.test(raw) || /[\\:*?"<>|]/.test(raw)) return false;
  const device = (part) => {
    const stem = part.split('.')[0].replace(/[a-z]/g, (c) => c.toUpperCase());
    return WINDOWS_DEVICE_RE.test(stem.replace(/\u00b9/g, '1').replace(/\u00b2/g, '2').replace(/\u00b3/g, '3'));
  };
  const inside = (part) =>
    part.length > 0 && part !== '.' && part !== '..' && part.trim() === part && !part.endsWith('.') &&
    !['.git', '.prometheon'].includes(part.toLowerCase()) && !device(part);
  return isSafeRelativePath(raw) && raw.split('/').every(inside);
}

function validateAssetWorkerBlock(fileName, data, errors) {
  const block = data.asset_worker;
  if (block === undefined || block === null) return;
  const tag = `${fileName}: asset_worker`;
  if (!isNonNullObject(block)) {
    errors.push(`${tag} must be an object`);
    return;
  }
  if (data.runtime_kind === 'custom_program') errors.push(`${tag} belongs to a CLI agent, not a custom program`);
  for (const key of unknownKeys(block, ASSET_WORKER_KEYS)) errors.push(`${tag} has an unknown key '${key}'`);
  if (!Array.isArray(block.ways) || block.ways.length === 0) {
    errors.push(`${tag}.ways must list at least one way`);
  } else {
    for (const way of block.ways.filter((w) => !ASSET_WAYS.includes(w))) {
      errors.push(`${tag}.ways has an unknown way ${JSON.stringify(way)} (known: ${ASSET_WAYS.join(', ')})`);
    }
  }
  for (const key of ['output_path', 'watch_folder']) {
    const optional = key === 'watch_folder' && (block[key] === undefined || block[key] === null);
    if (!optional && !isAssetFolder(block[key])) {
      errors.push(`${tag}.${key} must be a relative folder inside the project (got ${JSON.stringify(block[key])})`);
    }
  }
  if (block.max_tries !== undefined && !isWhole(block.max_tries, 1, 10)) {
    errors.push(`${tag}.max_tries must be a whole number from 1 to 10 (got ${JSON.stringify(block.max_tries)})`);
  }
  if (block.candidate_count !== undefined && !isWhole(block.candidate_count, 1, 4)) {
    errors.push(`${tag}.candidate_count must be a whole number from 1 to 4 (got ${JSON.stringify(block.candidate_count)})`);
  }
}

function checkPaint(paint, at, paramKinds, problems) {
  if (paint === undefined || paint === null || paint === 'none') return;
  const keys = isNonNullObject(paint) ? Object.keys(paint) : [];
  if (keys.length === 1 && keys[0] === 'param') {
    if (paramKinds.get(paint.param) !== 'color') problems.push(`${at} names no colour param ${JSON.stringify(paint.param)}`);
  } else if (!(keys.length === 1 && keys[0] === 'hex' && typeof paint.hex === 'string' && COLOUR_RE.test(paint.hex))) {
    problems.push(`${at} must be "none", {"hex": "#RRGGBB"} or {"param": "<colour param>"} (got ${JSON.stringify(paint)})`);
  }
}

function checkTemplateShapes(shapes, tag, groupDepth, paramKinds, count, problems) {
  for (const [i, shape] of shapes.entries()) {
    const at = `${tag}[${String(i)}]`;
    count.shapes += 1;
    const kind = isNonNullObject(shape) && typeof shape.shape === 'string' && Object.hasOwn(SHAPES, shape.shape) ? shape.shape : null;
    if (kind === null) {
      problems.push(`${at}.shape must be one of ${Object.keys(SHAPES).join(', ')} (got ${JSON.stringify(shape?.shape)})`);
      continue;
    }
    const [needed, optional, others] = SHAPES[kind];
    for (const key of unknownKeys(shape, ['shape', ...needed, ...optional, ...others])) problems.push(`${at} has an unknown key '${key}'`);
    for (const key of [...needed, ...optional.filter((k) => shape[k] !== undefined)]) {
      if (!isTemplateNumber(shape[key])) problems.push(`${at}.${key} must be a finite number within ±100000`);
    }
    if (shape.style !== undefined) {
      if (!isNonNullObject(shape.style)) problems.push(`${at}.style must be an object`);
      else {
        for (const key of unknownKeys(shape.style, STYLE_KEYS)) problems.push(`${at}.style has an unknown key '${key}'`);
        checkPaint(shape.style.fill, `${at}.style.fill`, paramKinds, problems);
        checkPaint(shape.style.stroke, `${at}.style.stroke`, paramKinds, problems);
        for (const key of ['stroke_width', 'opacity']) {
          const value = shape.style[key];
          if (value !== undefined && value !== null && !isTemplateNumber(value)) problems.push(`${at}.style.${key} must be a finite number`);
        }
      }
    }
    if (kind === 'polygon' && !(Array.isArray(shape.points) && shape.points.every((p) => Array.isArray(p) && p.length === 2 && p.every(isTemplateNumber)))) {
      problems.push(`${at}.points must be a list of [x, y] numbers`);
    }
    if (kind === 'path' && !(typeof shape.d === 'string' && PATH_D_RE.test(shape.d))) {
      problems.push(`${at}.d holds only path letters, digits, spaces and . , + - e E`);
    }
    if (kind === 'text') {
      const text = shape.text;
      const keys = isNonNullObject(text) ? Object.keys(text) : [];
      if (keys.length === 1 && keys[0] === 'param') {
        if (paramKinds.get(text.param) !== 'text') problems.push(`${at}.text names no text param ${JSON.stringify(text.param)}`);
      } else if (!(keys.length === 1 && keys[0] === 'literal' && isPlainText(text.literal, 200))) {
        problems.push(`${at}.text must be {"literal": "<at most 200 characters>"} or {"param": "<text param>"}`);
      }
      if (shape.anchor !== undefined && !['start', 'middle', 'end'].includes(shape.anchor)) problems.push(`${at}.anchor must be start, middle or end`);
      if (shape.weight !== undefined && !['normal', 'bold'].includes(shape.weight)) problems.push(`${at}.weight must be normal or bold`);
    }
    if (kind === 'group') {
      if (groupDepth >= 4) problems.push(`${at} is a fifth level of groups (at most 4)`);
      else if (!Array.isArray(shape.shapes)) problems.push(`${at}.shapes must be a list`);
      else checkTemplateShapes(shape.shapes, `${at}.shapes`, groupDepth + 1, paramKinds, count, problems);
    }
  }
}

function validateAssetTemplates(templateEntries, secretPatterns, errors) {
  for (const { fileName, rawJson, data } of templateEntries) {
    const problems = [];
    const stem = path.basename(fileName, '.json');
    for (const key of unknownKeys(data, TEMPLATE_KEYS)) problems.push(`unknown key '${key}'`);
    if (data.schema_version !== 1) problems.push('schema_version must be 1');
    if (typeof data.id !== 'string' || !SAFE_ID_RE.test(data.id) || data.id !== stem) {
      problems.push(`id must equal the file name '${stem}' (got ${JSON.stringify(data.id)})`);
    }
    for (const key of ['name', 'description']) {
      if (typeof data[key] !== 'string' || data[key].trim().length === 0) problems.push(`${key} must be a non-empty string`);
    }
    validateOptionalSortIndex(fileName, data, errors);
    for (const key of ['view_width', 'view_height']) {
      if (!isWhole(data[key], 1, 4096)) problems.push(`${key} must be a whole number from 1 to 4096`);
    }
    const paramKinds = new Map();
    let sizeParams = 0;
    if (!Array.isArray(data.params) || data.params.length > 24) problems.push('params must be a list of at most 24');
    else {
      for (const [i, param] of data.params.entries()) {
        const at = `params[${String(i)}]`;
        if (!isNonNullObject(param) || typeof param.kind !== 'string' || !Object.hasOwn(PARAM_KEYS, param.kind)) {
          problems.push(`${at}.kind must be color, text or size (got ${JSON.stringify(param?.kind)})`);
          continue;
        }
        for (const key of unknownKeys(param, ['kind', ...PARAM_KEYS[param.kind]])) problems.push(`${at} has an unknown key '${key}'`);
        if (typeof param.name !== 'string' || !/^[a-z0-9_]{1,40}$/.test(param.name)) problems.push(`${at}.name must be 1 to 40 of a-z, 0-9 and _`);
        else if (paramKinds.has(param.name)) problems.push(`${at}.name '${param.name}' is used twice`);
        else paramKinds.set(param.name, param.kind);
        if (param.kind === 'color' && !(typeof param.default === 'string' && COLOUR_RE.test(param.default))) {
          problems.push(`${at}.default must be a colour #RGB, #RRGGBB or #RRGGBBAA (got ${JSON.stringify(param.default)})`);
        }
        if (param.kind === 'text') {
          if (!isWhole(param.max_chars, 1, MAX_U32)) problems.push(`${at}.max_chars must be a whole number of 1 or more`);
          else if (param.default !== undefined && param.default !== null && !isPlainText(param.default, param.max_chars)) {
            problems.push(`${at}.default must be plain text of at most ${String(param.max_chars)} characters`);
          }
        }
        if (param.kind === 'size') {
          sizeParams += 1;
          if (!(isWhole(param.min, 16, 4096) && isWhole(param.max, param.min, 4096) && isWhole(param.default, param.min, param.max))) {
            problems.push(`${at} needs whole numbers 16 <= min <= default <= max <= 4096`);
          }
        }
      }
    }
    if (sizeParams > 1) problems.push(`has ${String(sizeParams)} size params; a template has at most one`);
    const count = { shapes: 0 };
    if (!Array.isArray(data.shapes)) problems.push('shapes must be a list');
    else checkTemplateShapes(data.shapes, 'shapes', 0, paramKinds, count, problems);
    if (count.shapes > 500) problems.push(`has ${String(count.shapes)} shapes; a template has at most 500`);
    const hit = findSecretShape(rawJson, secretPatterns);
    if (hit !== null) problems.push(`holds a secret-shaped value (${hit})`);
    for (const problem of problems) errors.push(`${fileName}: ${problem}`);
  }
}

// `--self-test`: a copy of the shipped definitions with one bad file at a time must fail and
// name that file; with good files it must pass. The copy lives in the system's temp folder.
function runSelfTest() {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'prometheon-defs-'));
  const failures = [];
  try {
    fs.cpSync(defsRoot, tmp, { recursive: true });
    const read = (rel) => JSON.parse(fs.readFileSync(path.join(defsRoot, rel), 'utf8'));
    const goodTemplate = { ...read('asset-templates/icon.json'), id: 'bad' };
    const goodAgent = {
      ...read('agents/agt_cli_claude.json'),
      agent_id: 'agt_self_test',
      asset_worker: { ways: ['template', 'by_hand'], output_path: 'art/ui', max_tries: 3, candidate_count: 2, watch_folder: 'art/in' },
    };
    const templateFile = 'asset-templates/bad.json';
    const agentFile = 'agents/agt_self_test.json';
    const flowFile = 'flows/flw_single_agent.json';
    const goodFlow = read(flowFile);
    const when = (raw) => (f) => { f.connections[0].when = raw; };
    const cases = [
      ['good files', null, null, null],
      ['a condition on a value the session is given', flowFile, when("given.way == 'all'"), null],
      ['a condition on an unknown name', flowFile, when("secret.key == 'x'"), "uses unknown name 'secret'"],
      ['an id that differs from the file name', templateFile, (t) => { t.id = 'other'; }, "id must equal the file name 'bad'"],
      ['an unknown shape', templateFile, (t) => { t.shapes.push({ shape: 'image', x: 0 }); }, 'shape must be one of'],
      ['a param reference that does not resolve', templateFile, (t) => { t.shapes.push({ shape: 'circle', cx: 1, cy: 1, r: 1, style: { fill: { param: 'missing' } } }); }, 'names no colour param "missing"'],
      ['a bad colour default', templateFile, (t) => { t.params.find((p) => p.kind === 'color').default = 'red'; }, 'default must be a colour'],
      ['two size params', templateFile, (t) => { t.params.push({ kind: 'size', name: 'height', default: 64, min: 16, max: 512 }); }, 'has 2 size params'],
      ['an unknown key', templateFile, (t) => { t.script = 'alert(1)'; }, "unknown key 'script'"],
      ['no way', agentFile, (a) => { a.asset_worker.ways = []; }, 'ways must list at least one way'],
      ['an unknown way', agentFile, (a) => { a.asset_worker.ways = ['magic']; }, 'unknown way "magic"'],
      ['an absolute output_path', agentFile, (a) => { a.asset_worker.output_path = '/tmp/art'; }, 'output_path must be a relative folder'],
      ['an output_path with ..', agentFile, (a) => { a.asset_worker.output_path = 'art/../../x'; }, 'output_path must be a relative folder'],
      ['0 tries', agentFile, (a) => { a.asset_worker.max_tries = 0; }, 'max_tries must be a whole number from 1 to 10'],
      ['11 tries', agentFile, (a) => { a.asset_worker.max_tries = 11; }, 'max_tries must be a whole number from 1 to 10'],
      ['5 candidates', agentFile, (a) => { a.asset_worker.candidate_count = 5; }, 'candidate_count must be a whole number from 1 to 4'],
      [
        'expected files with no tool that writes',
        agentFile,
        (a) => { a.output_contract = { kind: 'text', expected_files: ['docs/plan.md'] }; a.tools = { ...a.tools, edit: false, shell: false }; },
        'lists docs/plan.md but tools.edit and tools.shell are off',
      ],
    ];
    for (const [label, badFile, spoil, expected] of cases) {
      const files = { [templateFile]: structuredClone(goodTemplate), [agentFile]: structuredClone(goodAgent), [flowFile]: structuredClone(goodFlow) };
      if (badFile !== null) spoil(files[badFile]);
      for (const [rel, value] of Object.entries(files)) fs.writeFileSync(path.join(tmp, rel), JSON.stringify(value, null, 2));
      const run = spawnSync(process.execPath, [fileURLToPath(import.meta.url), '--definitions-dir', tmp], {
        encoding: 'utf8',
        stdio: ['ignore', 'pipe', 'pipe'],
        timeout: 30_000,
      });
      const passed = expected === null ? run.status === 0 : run.status === 1 && run.stderr.includes(`${String(badFile)}: `) && run.stderr.includes(expected);
      if (!passed) failures.push(`${String(label)}: exit ${String(run.status)}\n${run.stderr.trim()}`);
    }
    if (failures.length > 0) console.error(`sync-definitions self-test failed:\n${failures.join('\n')}`);
    else console.log(`sync-definitions self-test: ${String(cases.length)} cases ok`);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
  return failures.length > 0 ? 1 : 0;
}

const DISCLAIMER_TOPICS = [
  'user_permissions', 'file_edits', 'shell_commands', 'network', 'plan_costs', 'review_duty', 'no_app_telemetry',
];

function validateDisclaimer(entry, errors) {
  if (!entry) return;
  const { fileName, data } = entry;
  const nonEmptyStr = (v) => typeof v === 'string' && v.trim().length > 0;
  if (data.schema_version !== 1) errors.push(`${fileName}: schema_version must be 1`);
  if (!Number.isInteger(data.text_version) || data.text_version < 1) errors.push(`${fileName}: text_version must be an integer >= 1`);
  for (const key of ['title', 'summary', 'accept_label']) {
    if (!nonEmptyStr(data[key])) errors.push(`${fileName}: ${key} must be non-empty`);
  }
  if (!Array.isArray(data.sections)) { errors.push(`${fileName}: sections must be an array`); return; }
  for (const [idx, s] of data.sections.entries()) {
    if (!isNonNullObject(s) || !nonEmptyStr(s.heading) || !nonEmptyStr(s.body) || !DISCLAIMER_TOPICS.includes(s.topic)) {
      errors.push(`${fileName}: sections[${String(idx)}] needs a known topic and a non-empty heading and body`);
    }
  }
  for (const topic of DISCLAIMER_TOPICS) {
    const count = data.sections.filter((s) => isNonNullObject(s) && s.topic === topic).length;
    if (count !== 1) errors.push(`${fileName}: topic '${topic}' must appear exactly once, found ${String(count)}`);
  }
}

if (process.argv.includes('--self-test')) process.exit(runSelfTest());

const errors = [];
// `--self-test`: the step marks of `tests/fixtures/mixed-flow-cases.json` that Rust and the UI
// read are read alike here, and an unknown one is refused.
if (process.argv.includes('--self-test')) {
  const cases = JSON.parse(fs.readFileSync(path.join(repoRoot, 'tests', 'fixtures', 'mixed-flow-cases.json'), 'utf8'));
  const wrong = cases.parse.filter(({ turn, ok }) => {
    const found = [];
    validateStepTransitionFields('case', [turn], [], found);
    return (found.length === 0) !== ok;
  });
  for (const { turn } of wrong) console.error(`mixed-flow case read wrongly: ${JSON.stringify(turn)}`);
  process.exit(wrong.length === 0 && cases.parse.length > 0 ? 0 : 1);
}

const harnessEntries = readDirJsonEntries('harnesses', errors);
const agentEntries = readDirJsonEntries('agents', errors);
const flowEntries = readDirJsonEntries('flows', errors);
const sessionEntries = readDirJsonEntries('sessions', errors);
// Checked only: no screen reads templates yet, so nothing of them goes into the bundle.
const assetTemplateEntries = readDirJsonEntries('asset-templates', errors);
const secretPatternsEntry = readJsonFileEntry('secret-patterns.json', errors);
const cleanCodePatternsEntry = readJsonFileEntry('clean-code-patterns.json', errors);
const disclaimerEntry = readJsonFileEntry('disclaimer.json', errors);
const environmentEntry = readJsonFileEntry('environment.json', errors);

validateHarnesses(harnessEntries, errors);
const knownAgentIds = validateAgents(agentEntries, errors);
const agentContracts = new Map(agentEntries.map(({ data }) => [data?.agent_id, data?.output_contract]));
const knownFlowById = validateFlows(flowEntries, knownAgentIds, agentContracts, errors);
validateSessions(sessionEntries, knownAgentIds, knownFlowById, errors);
validateSecretPatterns(secretPatternsEntry, errors);
validateSubflowSecrets(flowEntries, secretPatternsEntry?.data, errors);
validateCleanCodePatterns(cleanCodePatternsEntry, secretPatternsEntry?.data, errors);
validateDisclaimer(disclaimerEntry, errors);
validateAssetTemplates(assetTemplateEntries, secretPatternsEntry?.data, errors);
// Not bundled for the UI: the UI reads the catalog in effect from the daemon.
validateEnvironmentCatalog(environmentEntry, secretPatternsEntry?.data, errors);

if (errors.length > 0) {
  console.error('Definition validation failed:');
  for (const err of errors) {
    console.error(`  - ${err}`);
  }
  process.exit(1);
}
if (defsDirArg !== -1) process.exit(0);

const harnessDefs = toBundledEntries(harnessEntries, 'harness_id');
const agentDefs = toBundledEntries(agentEntries, 'agent_id');
const flowDefs = toBundledEntries(flowEntries, 'flow_id');
const sessionDefs = toBundledEntries(sessionEntries, 'template_id');

const secretPatternsRendered = [
  '// Auto-synced from definitions/secret-patterns.json via scripts/sync-definitions.mjs.',
  '// Do not edit hardcoded definitions here — edit definitions/secret-patterns.json instead.',
  '',
  "export type SecretPatternCharset = 'key' | 'upper_alnum';",
  '',
  'export interface SecretKeyShapePattern {',
  '  readonly id: string;',
  '  readonly description: string;',
  '  readonly prefix: string;',
  '  readonly charset: SecretPatternCharset;',
  '  readonly min_length: number;',
  '  readonly requires_digit?: boolean;',
  '}',
  '',
  'export interface SecretLineMarkerPattern {',
  '  readonly id: string;',
  '  readonly description: string;',
  '  readonly starts: string;',
  '  readonly ends: string;',
  '}',
  '',
  'export interface SecretPatternsConfig {',
  '  readonly schema_version: number;',
  '  readonly key_shapes: readonly SecretKeyShapePattern[];',
  '  readonly line_markers: readonly SecretLineMarkerPattern[];',
  '  readonly key_variables: readonly string[];',
  '}',
  '',
  `export const BUNDLED_SECRET_PATTERNS: SecretPatternsConfig = ${JSON.stringify(secretPatternsEntry.data)};`,
  '',
].join('\n');

const harnessesRendered = [
  '// Auto-synced from definitions/harnesses/*.json via scripts/sync-definitions.mjs.',
  '// Do not edit hardcoded definitions here — edit or add JSON files under definitions/harnesses/ instead.',
  '',
  'export interface BundledDefinitionEntry {',
  '  readonly fileName: string;',
  '  readonly rawJson: string;',
  '}',
  '',
  `export const BUNDLED_HARNESS_DEFINITION_FILES: readonly BundledDefinitionEntry[] = ${JSON.stringify(harnessDefs, null, 2)};`,
  '',
].join('\n');

const rendered = [
  '// Auto-synced from definitions/{agents,flows,harnesses,sessions}/*.json and definitions/secret-patterns.json via scripts/sync-definitions.mjs.',
  '// Do not edit hardcoded definitions here — edit or add JSON files under definitions/ instead.',
  '',
  "import type { BundledDefinitionEntry } from './generatedHarnesses';",
  '',
  "export type { BundledDefinitionEntry } from './generatedHarnesses';",
  "export { BUNDLED_HARNESS_DEFINITION_FILES } from './generatedHarnesses';",
  'export type {',
  '  SecretKeyShapePattern,',
  '  SecretLineMarkerPattern,',
  '  SecretPatternCharset,',
  '  SecretPatternsConfig,',
  "} from './generatedSecretPatterns';",
  "export { BUNDLED_SECRET_PATTERNS } from './generatedSecretPatterns';",
  '',
  `export const BUNDLED_AGENT_DEFINITION_FILES: readonly BundledDefinitionEntry[] = ${JSON.stringify(agentDefs, null, 2)};`,
  '',
  `export const BUNDLED_FLOW_DEFINITION_FILES: readonly BundledDefinitionEntry[] = ${JSON.stringify(flowDefs, null, 2)};`,
  '',
  `export const BUNDLED_SESSION_DEFINITION_FILES: readonly BundledDefinitionEntry[] = ${JSON.stringify(sessionDefs, null, 2)};`,
  '',
].join('\n');

const generatedOutputs = [
  { filePath: secretPatternsOutPath, name: 'generatedSecretPatterns.ts', content: secretPatternsRendered },
  { filePath: harnessesOutPath, name: 'generatedHarnesses.ts', content: harnessesRendered },
  { filePath: outPath, name: 'generatedDefinitions.ts', content: rendered },
];

const checkOnly = process.argv.includes('--check');

if (checkOnly) {
  const outOfSync = generatedOutputs.filter(({ filePath, content }) => {
    const existing = fs.existsSync(filePath) ? fs.readFileSync(filePath, 'utf8') : '';
    return existing !== content;
  });
  if (outOfSync.length > 0) {
    console.error(
      `${outOfSync.map((item) => item.name).join(', ')} is out of sync with definitions/*.json. Run: node scripts/sync-definitions.mjs`,
    );
    process.exit(1);
  }
  process.exit(0);
}

for (const { filePath, content } of generatedOutputs) {
  fs.writeFileSync(filePath, content, 'utf8');
}
