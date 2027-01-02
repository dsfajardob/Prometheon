import { describe, expect, it } from 'vitest';
import type {
  AgentProfile,
  BreakRule,
  ContextRef,
  FlowEdge,
  FlowGraph,
  FlowNode,
  FlowRepeat,
  FlowTurnDef,
  FlowValue,
  NodeId,
  NodeKind,
  OutputContract,
  PortDataType,
  StepId,
} from '../../bindings';
import {
  DATA_FIELDS_MAX,
  DATA_FIELD_NAME_MAX_CHARS,
  RESERVED_DATA_FIELD_NAMES,
  validateDataFields,
  validateEnvNames,
} from '../../agentProfileRules';
import {
  checkContextRef,
  checkContextRefWithTakes,
  contextRefText,
  nodeContracts,
  parseContextRef,
} from '../../contextNames';
import {
  CHECKER_APPROVED_EXIT_WHEN,
  describeLoopEndCondition,
} from '../../loopPolicyRules';
import {
  mixedStepFindings,
  mixedStepProblems,
  stepAfterCadence,
  stepSegment,
} from '../../mixedFlowRules';
import {
  CANONICAL_PORTS,
  createDefaultPortsForKind,
  getFlowValueDataType,
  getNodeKindTag,
  isPortCompatible,
} from '../../plugins';
import type { NodeKindTag } from '../../plugins';
import { isSafeRelativePath } from '../../projectsAgents';
import {
  BREAK_RULES_MAX,
  REPEAT_MAX_DELAY_SECS,
  REPEAT_MAX_ROUNDS,
  breakRuleFindings,
  repeatProblems,
  repeatSaysNothing,
} from '../../repeatRules';
import {
  RESERVED_STEP_IDS,
  STEP_NAME_MAX_CHARS,
  stepIdProblem,
  stepLastNodes,
  stepNameError,
  stepNameProblem,
  stepNameRefusal,
  trimStepText,
} from '../../stepRules';

/** Deterministic seeded PRNG (Mulberry32) for reproducible property-style tests. */
function mulberry32(seed: number): () => number {
  let state = seed >>> 0;
  return (): number => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function makeStepNode(
  id: NodeId,
  kind: NodeKind,
  turnId: StepId,
  enabled: boolean = true,
): FlowNode {
  const ports = createDefaultPortsForKind(kind);
  return {
    id,
    label: id,
    position: { x: 0, y: 0 },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: { turn_id: turnId, enabled },
  };
}

const ALL_PORT_DATA_TYPES: readonly PortDataType[] = [
  'Text',
  'Json',
  'Asset',
  'Workspace',
  'Any',
];

describe('Start/End visual-only and NodeKind port invariants', () => {
  it('enforces End zero-port non-executable contract and Start single Text output', () => {
    const endPorts = createDefaultPortsForKind({ End: {} });
    expect(getNodeKindTag({ End: {} })).toBe('End');
    expect(endPorts.inputs).toEqual([]);
    expect(endPorts.outputs).toEqual([]);

    const startPorts = createDefaultPortsForKind({ Start: {} });
    expect(getNodeKindTag({ Start: {} })).toBe('Start');
    expect(startPorts.inputs).toEqual([]);
    expect(startPorts.outputs).toEqual([
      {
        id: CANONICAL_PORTS.START_OUT,
        label: 'Start',
        data_type: 'Text',
        required: false,
        is_loop_feedback: false,
      },
    ]);
  });

  it('maps every NodeKind variant to its canonical tag and default ports', () => {
    const cases: readonly {
      readonly kind: NodeKind;
      readonly expectedTag: NodeKindTag;
      readonly expectedInputIds: readonly string[];
      readonly expectedOutputIds: readonly string[];
    }[] = [
      {
        kind: { Start: {} },
        expectedTag: 'Start',
        expectedInputIds: [],
        expectedOutputIds: [CANONICAL_PORTS.START_OUT],
      },
      {
        kind: { End: {} },
        expectedTag: 'End',
        expectedInputIds: [],
        expectedOutputIds: [],
      },
      {
        kind: { Input: { value: { Text: 'brief' } } },
        expectedTag: 'Input',
        expectedInputIds: [],
        expectedOutputIds: [CANONICAL_PORTS.INPUT_OUT],
      },
      {
        kind: { Agent: { agent_id: 'agt_dev', output_globs: [] } },
        expectedTag: 'Agent',
        expectedInputIds: [
          CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
          CANONICAL_PORTS.HARNESS_IN_PROMPT,
          CANONICAL_PORTS.HARNESS_IN_ASSET,
          CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        ],
        expectedOutputIds: [
          CANONICAL_PORTS.HARNESS_OUT_WORKSPACE,
          CANONICAL_PORTS.HARNESS_OUT_RESULT,
          CANONICAL_PORTS.HARNESS_OUT_TEXT,
          CANONICAL_PORTS.HARNESS_OUT_ASSET,
        ],
      },
      {
        kind: {
          Harness: {
            cli_bin: 'fake',
            args_template: [],
            prompt_template: 'p',
            output_globs: [],
          },
        },
        expectedTag: 'Agent',
        expectedInputIds: [
          CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
          CANONICAL_PORTS.HARNESS_IN_PROMPT,
          CANONICAL_PORTS.HARNESS_IN_ASSET,
          CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        ],
        expectedOutputIds: [
          CANONICAL_PORTS.HARNESS_OUT_WORKSPACE,
          CANONICAL_PORTS.HARNESS_OUT_RESULT,
          CANONICAL_PORTS.HARNESS_OUT_TEXT,
          CANONICAL_PORTS.HARNESS_OUT_ASSET,
        ],
      },
      {
        kind: {
          Code: {
            language: 'Python',
            script: 'print(1)',
            output_kind: 'Text',
          },
        },
        expectedTag: 'Code',
        expectedInputIds: [
          CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
          CANONICAL_PORTS.HARNESS_IN_PROMPT,
          CANONICAL_PORTS.HARNESS_IN_ASSET,
          CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        ],
        expectedOutputIds: [
          CANONICAL_PORTS.HARNESS_OUT_WORKSPACE,
          CANONICAL_PORTS.HARNESS_OUT_RESULT,
          CANONICAL_PORTS.HARNESS_OUT_TEXT,
          CANONICAL_PORTS.HARNESS_OUT_ASSET,
        ],
      },
      {
        kind: { SubFlow: { flow_id: 'flw_sub', output_kind: 'Any' } },
        expectedTag: 'SubFlow',
        expectedInputIds: [
          CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
          CANONICAL_PORTS.HARNESS_IN_PROMPT,
          CANONICAL_PORTS.HARNESS_IN_ASSET,
          CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        ],
        expectedOutputIds: [
          CANONICAL_PORTS.HARNESS_OUT_WORKSPACE,
          CANONICAL_PORTS.HARNESS_OUT_RESULT,
          CANONICAL_PORTS.HARNESS_OUT_TEXT,
          CANONICAL_PORTS.HARNESS_OUT_ASSET,
        ],
      },
      {
        kind: {
          LoopController: {
            policy: {
              max_iterations: 3,
              max_duration_ms: null,
              max_loop_tokens: null,
              max_run_tokens: null,
              break_on_quota_warning: true,
              until_data: [],
            },
          },
        },
        expectedTag: 'LoopController',
        expectedInputIds: [CANONICAL_PORTS.LOOP_IN, CANONICAL_PORTS.LOOP_FEEDBACK],
        expectedOutputIds: [
          CANONICAL_PORTS.LOOP_CONTINUE,
          CANONICAL_PORTS.LOOP_EXIT,
          CANONICAL_PORTS.LOOP_BREAK_REASON,
        ],
      },
      {
        kind: { Router: { route_field: null, routes: [] } },
        expectedTag: 'Router',
        expectedInputIds: [CANONICAL_PORTS.ROUTER_IN],
        expectedOutputIds: [CANONICAL_PORTS.ROUTER_OUT],
      },
    ];

    for (const c of cases) {
      expect(getNodeKindTag(c.kind)).toBe(c.expectedTag);
      const ports = createDefaultPortsForKind(c.kind);
      expect(ports.inputs.map((p) => p.id)).toEqual(c.expectedInputIds);
      expect(ports.outputs.map((p) => p.id)).toEqual(c.expectedOutputIds);
    }

    // LoopController marks exclusively the feedback input as is_loop_feedback.
    const loopPorts = createDefaultPortsForKind({
      LoopController: {
        policy: {
          max_iterations: 2,
          max_duration_ms: null,
          max_loop_tokens: null,
          max_run_tokens: null,
          break_on_quota_warning: false,
          until_data: [],
        },
      },
    });
    expect(loopPorts.inputs.filter((p) => p.is_loop_feedback).map((p) => p.id)).toEqual([
      CANONICAL_PORTS.LOOP_FEEDBACK,
    ]);

    // Router with declared routes creates one output port per route using target_port ?? id.
    const routedPorts = createDefaultPortsForKind({
      Router: {
        route_field: 'verdict',
        routes: [
          { id: 'r_pass', label: 'Pass', when: 'verdict == "approved"', is_default: false, target_port: 'pass_out' },
          { id: 'r_else', label: null, when: null, is_default: true, target_port: null },
        ],
      },
    });
    expect(routedPorts.outputs.map((p) => ({ id: p.id, label: p.label, data_type: p.data_type }))).toEqual([
      { id: 'pass_out', label: 'Pass', data_type: 'Any' },
      { id: 'r_else', label: 'Default', data_type: 'Any' },
    ]);
  });

  it('derives Input node output port data_type from every FlowValue variant', () => {
    const samples: readonly (readonly [FlowValue, PortDataType | null, PortDataType])[] = [
      [{ Text: 'hello' }, 'Text', 'Text'],
      [{ Json: { count: 3 } }, 'Json', 'Json'],
      [
        {
          Asset: {
            hash: 'a'.repeat(64),
            kind: 'Image',
            mime: 'image/png',
            size_bytes: 128,
            filename: 'hero.png',
            producer_node: 'in_asset',
          },
        },
        'Asset',
        'Asset',
      ],
      [
        {
          Workspace: {
            repo_root: '/tmp/repo',
            commit_sha: 'HEAD',
            hidden_ref: 'HEAD',
            diff_asset: null,
          },
        },
        'Workspace',
        'Workspace',
      ],
      ['Skip', null, 'Any'],
    ];

    for (const [value, expectedValueType, expectedPortType] of samples) {
      expect(getFlowValueDataType(value)).toBe(expectedValueType);
      const ports = createDefaultPortsForKind({ Input: { value } });
      expect(ports.inputs).toEqual([]);
      expect(ports.outputs).toHaveLength(1);
      expect(ports.outputs[0]?.data_type).toBe(expectedPortType);
    }
  });

  it('pins the exhaustive PortDataType x PortDataType compatibility matrix', () => {
    for (const source of ALL_PORT_DATA_TYPES) {
      for (const target of ALL_PORT_DATA_TYPES) {
        const expected = target === 'Any' || source === target;
        expect(isPortCompatible(source, target), `${source} -> ${target}`).toBe(expected);
      }
    }
    // Explicitly confirm asymmetry: Any output is NOT compatible with a typed non-Any input.
    expect(isPortCompatible('Any', 'Text')).toBe(false);
    expect(isPortCompatible('Any', 'Json')).toBe(false);
    expect(isPortCompatible('Any', 'Asset')).toBe(false);
    expect(isPortCompatible('Any', 'Workspace')).toBe(false);
    expect(isPortCompatible('Any', 'Any')).toBe(true);
  });
});

describe('Step naming, IDs, and stepLastNodes invariants', () => {
  it('enforces step name length (Unicode code points), allowed charset, and case-insensitive uniqueness', () => {
    expect(stepNameProblem('   ')).toEqual({ kind: 'empty' });
    expect(stepNameProblem('a'.repeat(STEP_NAME_MAX_CHARS))).toBeNull();
    expect(stepNameProblem('a'.repeat(STEP_NAME_MAX_CHARS + 1))).toEqual({ kind: 'too_long' });

    // 40 emoji code points are valid; 41 exceed STEP_NAME_MAX_CHARS even though JS .length is 82.
    expect(stepNameProblem('🚀'.repeat(STEP_NAME_MAX_CHARS))).toBeNull();
    expect(stepNameProblem('🚀'.repeat(STEP_NAME_MAX_CHARS + 1))).toEqual({ kind: 'too_long' });

    // ASCII punctuation outside [A-Za-z0-9 _-] and refused non-ASCII controls/invisibles are rejected.
    expect(stepNameProblem('Plan/Build')).toEqual({ kind: 'character', character: '/' });
    expect(stepNameProblem('Step\u200BOne')).toEqual({ kind: 'character', character: '\u200B' });
    expect(stepNameProblem('Step\u00A0One')).toEqual({ kind: 'character', character: '\u00A0' });
    expect(stepNameError('Plan:1')).toContain("':'");

    // Case-insensitive uniqueness with trimming.
    expect(stepNameRefusal('  Build  ', ['plan', 'build'])).toBe("Two steps are named 'Build'");
    expect(stepNameRefusal('Verify_1-a', ['plan', 'build'])).toBeNull();

    // U+FEFF is NOT Unicode White_Space (unlike JS String.prototype.trim), so trimStepText preserves it.
    expect(trimStepText('  hello  ')).toBe('hello');
    expect(trimStepText('\u0085hello\u0085')).toBe('hello');
    expect(trimStepText('\uFEFFhello')).toBe('\uFEFFhello');
  });

  it('rejects non-alphabetic leading characters and reserved step IDs case-insensitively', () => {
    expect(stepIdProblem('')).toBe('no_leading_letter');
    expect(stepIdProblem('1_plan')).toBe('no_leading_letter');
    expect(stepIdProblem('_plan')).toBe('no_leading_letter');
    expect(stepIdProblem('plan_1')).toBeNull();
    expect(stepIdProblem('α_step')).toBeNull();

    for (const reserved of RESERVED_STEP_IDS) {
      expect(stepIdProblem(reserved), reserved).toBe('reserved');
      expect(stepIdProblem(reserved.toUpperCase()), reserved.toUpperCase()).toBe('reserved');
    }
  });

  it('property-checks stepLastNodes over seeded DAGs with disabled nodes, routers, and Conversation/NextRound edges', () => {
    const stepId: StepId = 'step_1';

    for (let seed = 1; seed <= 30; seed += 1) {
      const rand = mulberry32(seed * 7919);
      const count = 3 + Math.floor(rand() * 10);
      const nodes: FlowNode[] = [];

      for (let i = 0; i < count; i += 1) {
        const roll = rand();
        const kind: NodeKind =
          roll < 0.55
            ? { Agent: { agent_id: null, output_globs: [] } }
            : roll < 0.72
              ? { Code: { language: 'Python', script: 'print(1)', output_kind: 'Text' } }
              : roll < 0.85
                ? { Router: { route_field: null, routes: [] } }
                : { Input: { value: { Text: 'x' } } };
        const enabled = rand() > 0.2;
        nodes.push(makeStepNode(`n_${String(i)}`, kind, stepId, enabled));
      }

      const edges: FlowEdge[] = [];
      let edgeSeq = 0;
      for (let i = 0; i < count; i += 1) {
        for (let j = i + 1; j < count; j += 1) {
          if (rand() < 0.3) {
            edgeSeq += 1;
            const kindRoll = rand();
            const interaction =
              kindRoll < 0.65
                ? 'OutputHandoff'
                : kindRoll < 0.82
                  ? 'Conversation'
                  : 'NextRound';
            edges.push({
              id: `e_${String(edgeSeq)}`,
              source_node: `n_${String(i)}`,
              source_port: CANONICAL_PORTS.HARNESS_OUT_TEXT,
              target_node: `n_${String(j)}`,
              target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT,
              kind: 'Forward',
              interaction,
            });
          }
        }
      }

      const disabled = (n: FlowNode): boolean => n.ui_meta?.enabled === false;
      const actual = stepLastNodes({ nodes, edges }, stepId, disabled);
      const actualIds = actual.map((n) => n.id);

      // Independent oracle: returning enabled members that cannot reach another returning enabled member
      // via enabled-member intra-step Forward OutputHandoff paths.
      const enabledIds = new Set(nodes.filter((n) => !disabled(n)).map((n) => n.id));
      const isReturning = (n: FlowNode): boolean =>
        'Agent' in n.kind || 'Code' in n.kind || 'Harness' in n.kind || 'SubFlow' in n.kind;
      const returningIds = new Set(nodes.filter((n) => !disabled(n) && isReturning(n)).map((n) => n.id));

      const adj = new Map<string, string[]>();
      for (const e of edges) {
        if (
          e.kind === 'Forward' &&
          e.interaction !== 'Conversation' &&
          e.interaction !== 'NextRound' &&
          enabledIds.has(e.source_node) &&
          enabledIds.has(e.target_node)
        ) {
          const list = adj.get(e.source_node) ?? [];
          list.push(e.target_node);
          adj.set(e.source_node, list);
        }
      }

      const expectedIds = nodes
        .filter((n) => {
          if (!returningIds.has(n.id)) return false;
          const visited = new Set<string>([n.id]);
          const queue: string[] = [n.id];
          while (queue.length > 0) {
            const cur = queue.shift();
            if (cur === undefined) break;
            for (const nxt of adj.get(cur) ?? []) {
              if (visited.has(nxt)) continue;
              if (returningIds.has(nxt)) return false;
              visited.add(nxt);
              queue.push(nxt);
            }
          }
          return true;
        })
        .map((n) => n.id);

      expect(actualIds, `seed=${String(seed)}`).toEqual(expectedIds);
      // Invariant: if at least one enabled returning node exists in a DAG, at least one is a last node.
      if (returningIds.size > 0) {
        expect(actualIds.length, `seed=${String(seed)}`).toBeGreaterThan(0);
      }
    }
  });
});

describe('Repeat rules, loop policies, context refs, env names, and mixed-flow ordering', () => {
  it('enforces repeat bounds, break-rule findings, and loop end-condition descriptions', () => {
    const noopRepeat: FlowRepeat = { mode: { kind: 'once' }, delay_secs: 0 };
    expect(repeatSaysNothing(noopRepeat)).toBe(true);
    expect(repeatProblems(noopRepeat, false)).toEqual([]);

    const overflowingRepeat: FlowRepeat = {
      mode: { kind: 'rounds', count: REPEAT_MAX_ROUNDS + 1 },
      delay_secs: REPEAT_MAX_DELAY_SECS + 1,
      max_duration_ms: 0,
      max_tokens: 0,
      rules: Array.from({ length: BREAK_RULES_MAX + 1 }, () => ({ when: 'round >= 1', ends: 'session' as const })),
    };
    expect(repeatProblems(overflowingRepeat, true)).toEqual([
      { code: 'repeat_rounds_too_many' },
      { code: 'repeat_delay_too_long' },
      { code: 'repeat_limit_zero', field: 'max_duration_ms' },
      { code: 'repeat_limit_zero', field: 'max_tokens' },
      { code: 'repeat_with_cards' },
      { code: 'break_rules_too_many' },
    ]);

    const contracts = new Map<NodeId, OutputContract>([
      ['checker', { kind: 'verdict' }],
      ['metrics', { kind: 'data', fields: [{ name: 'score', field_type: 'number' }] }],
      ['untyped_data', { kind: 'data', json_schema: null }],
    ]);
    const rules: readonly BreakRule[] = [
      { when: 'checker.verdict == "pass" and metrics.score >= 90', ends: 'session', reason: 'passed {metrics.score}' },
      { when: '   ', ends: 'round' },
      { when: 'untyped_data.anything == 1', ends: 'session' },
      { when: 'metrics.missing_field == 1', ends: 'session', reason: 'saw {ghost.text}' },
    ];
    expect(breakRuleFindings(rules, contracts).map((f) => ({ rule: f.rule, code: f.code }))).toEqual([
      { rule: 2, code: 'break_rule_empty' },
      { rule: 3, code: 'break_rule_unchecked_name' },
      { rule: 4, code: 'break_rule_name' },
      { rule: 4, code: 'break_rule_reason_name' },
    ]);

    expect(describeLoopEndCondition({ exit_when: null, until_data: [] })).toMatchObject({
      count: 0,
      hasExitWhen: false,
      isCheckerApproval: false,
      dataConditionCount: 0,
    });
    expect(
      describeLoopEndCondition({
        exit_when: ` ${CHECKER_APPROVED_EXIT_WHEN} `,
        until_data: [{ JsonPointerTruthy: { port: 'result', pointer: '/done' } }],
      }),
    ).toEqual({
      count: 2,
      hasExitWhen: true,
      exitWhen: CHECKER_APPROVED_EXIT_WHEN,
      isCheckerApproval: true,
      dataConditionCount: 1,
      text: 'ends when the checker approves, 1 data condition',
    });
  });

  it('round-trips every ContextRef variant via contextRefText <-> parseContextRef and checks against nodeContracts', () => {
    const refs: readonly ContextRef[] = [
      { root: 'input' },
      { root: 'round' },
      { root: 'given', name: 'target_env' },
      { root: 'node', node_id: 'agent-qa', part: 'verdict' },
      { root: 'previous', node_id: 'code.v1', part: 'score_2' },
    ];
    for (const ref of refs) {
      const text = contextRefText(ref);
      expect(parseContextRef(text), text).toEqual({ ok: true, ref });
    }

    // previous.given.* is explicitly refused because inputs given to a flow never change across rounds.
    expect(parseContextRef('previous.given.target_env')).toEqual({
      ok: false,
      problem: { code: 'reserved', name: 'given' },
    });

    const graph: Pick<FlowGraph, 'nodes' | 'ui_meta'> = {
      nodes: [
        makeStepNode('agt_1', { Agent: { agent_id: 'p_verdict', output_globs: [] } }, 's1', true),
        makeStepNode('agt_off', { Agent: { agent_id: 'p_verdict', output_globs: [] } }, 's1', false),
        makeStepNode(
          'code_1',
          {
            Code: {
              language: 'Python',
              script: 'pass',
              output_kind: 'Data',
              data_fields: [{ name: 'score', field_type: 'number' }],
            },
          },
          's1',
          true,
        ),
      ],
      ui_meta: { turns: [{ id: 's1', order_index: 1, title: 'One', description: '' }], is_template: false },
    };
    const agents = new Map<string, Pick<AgentProfile, 'output_contract'>>([
      ['p_verdict', { output_contract: { kind: 'verdict' } }],
    ]);
    const contracts = nodeContracts(graph, agents, (n) => n.ui_meta?.enabled === false);

    expect(contracts.has('agt_off')).toBe(false);
    expect(checkContextRef({ root: 'node', node_id: 'agt_1', part: 'verdict' }, contracts)).toEqual({ check: 'known' });
    expect(checkContextRef({ root: 'node', node_id: 'agt_1', part: 'summary' }, contracts)).toEqual({
      check: 'refused',
      problem: { code: 'no_such_part', node_id: 'agt_1', part: 'summary', kind: 'Verdict' },
    });
    expect(checkContextRef({ root: 'node', node_id: 'code_1', part: 'score' }, contracts)).toEqual({ check: 'known' });
    expect(checkContextRef({ root: 'node', node_id: 'code_1', part: 'other' }, contracts)).toEqual({
      check: 'refused',
      problem: { code: 'undeclared_field', node_id: 'code_1', field: 'other' },
    });
    expect(
      checkContextRefWithTakes({ root: 'given', name: 'env_name' }, contracts, [{ name: 'env_name' }]),
    ).toEqual({ check: 'known' });
    expect(
      checkContextRefWithTakes({ root: 'given', name: 'missing' }, contracts, [{ name: 'env_name' }]),
    ).toEqual({
      check: 'refused',
      problem: { code: 'undeclared_given', name: 'missing' },
    });
  });

  it('enforces bare env_names, data field constraints, and safe relative path checks', () => {
    expect(validateEnvNames(['OPENAI_API_KEY', 'KNOWLEDGE_VECTOR_URL', '_LOCAL_1'])).toEqual({});
    const envErrors = validateEnvNames(['OPENAI_API_KEY=sk-123', 'OPENAI_API_KEY', 'openai_api_key', '9BAD']);
    expect(envErrors['env_names[0]']).toContain("no '='");
    expect(envErrors['env_names[1]']).toBeUndefined();
    expect(envErrors['env_names[2]']).toContain('already listed');
    expect(envErrors['env_names[3]']).toContain('Invalid environment variable name');

    expect(validateDataFields([])).toHaveProperty('output_contract.fields');
    expect(
      validateDataFields(
        Array.from({ length: DATA_FIELDS_MAX + 1 }, (_, i) => ({ name: `f_${String(i)}`, field_type: 'text' })),
      ),
    ).toHaveProperty('output_contract.fields');
    for (const reserved of RESERVED_DATA_FIELD_NAMES) {
      expect(validateDataFields([{ name: reserved, field_type: 'text' }])).toHaveProperty(
        'output_contract.fields[0].name',
      );
    }
    expect(
      validateDataFields([{ name: 'a'.repeat(DATA_FIELD_NAME_MAX_CHARS + 1), field_type: 'text' }]),
    ).toHaveProperty('output_contract.fields[0].name');

    expect(isSafeRelativePath('docs/spec.md')).toBe(true);
    expect(isSafeRelativePath('./docs/spec.md')).toBe(true);
    expect(isSafeRelativePath('../outside.md')).toBe(false);
    expect(isSafeRelativePath('/etc/passwd')).toBe(false);
    expect(isSafeRelativePath('C:\\Windows\\win.ini')).toBe(false);
    expect(isSafeRelativePath('docs/\0bad.md')).toBe(false);
    expect(isSafeRelativePath('   ')).toBe(false);
    expect(isSafeRelativePath('.')).toBe(false);
  });

  it('enforces mixed-flow Before* -> Main+ -> After(each_round)* -> After(session_end)* ordering', () => {
    const validMixed: readonly FlowTurnDef[] = [
      { id: 't1', order_index: 1, title: 'Prep', description: '', segment: 'before' },
      { id: 't2', order_index: 2, title: 'Plan', description: '', output_kind: 'Cards' },
      { id: 't3', order_index: 3, title: 'Build', description: '', step_mode: 'per_card_loop' },
      { id: 't4', order_index: 4, title: 'Integrate', description: '', segment: 'after', after_cadence: 'each_round' },
      { id: 't5', order_index: 5, title: 'Release', description: '', segment: 'after', after_cadence: 'session_end' },
    ];
    expect(mixedStepFindings(validMixed)).toEqual([]);
    expect(mixedStepProblems(validMixed)).toEqual([]);
    const mainStep = validMixed[1];
    expect(mainStep).toBeDefined();
    if (mainStep !== undefined) {
      expect(stepSegment(mainStep)).toBe('main');
    }
    expect(stepAfterCadence({ segment: 'after', after_cadence: null })).toBe('each_round');
    expect(stepAfterCadence({ segment: 'main', after_cadence: 'session_end' })).toBeNull();

    // Swapping after(session_end) before after(each_round) and putting before after main triggers exact errors.
    const invalidMixed: readonly FlowTurnDef[] = [
      { id: 't2', order_index: 1, title: 'Build', description: '', step_mode: 'per_card_loop' },
      { id: 't1', order_index: 2, title: 'Prep', description: '', segment: 'before' },
      { id: 't5', order_index: 3, title: 'Release', description: '', segment: 'after', after_cadence: 'session_end' },
      { id: 't4', order_index: 4, title: 'Integrate', description: '', segment: 'after', after_cadence: 'each_round' },
    ];
    expect(mixedStepFindings(invalidMixed).map((f) => ({ turn_id: f.turn_id, what: f.what }))).toEqual([
      { turn_id: 't1', what: 'before' },
      { turn_id: 't4', what: 'after_session_end' },
    ]);
  });
});
