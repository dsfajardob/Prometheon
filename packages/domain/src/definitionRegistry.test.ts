import { spawnSync } from 'node:child_process';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import type {
  AgentConfigFile,
  AgentProfile,
  AssetWorkerConfig,
  FallbackEntry,
  InvocationBudgets,
  LoopGuardConfig,
  PluginOverride,
  ToolPermissions,
} from '@prometheon/contracts';
import {
  defaultDefinitionRegistry,
  exportAgentProfileJson,
  findSecretPatternMatches,
  loadBuiltInFlowConfigDefinitions,
  loadBuiltInStarterAgents,
  parseAndValidateAgentConfigJson,
  parseAndValidateFlowConfigJson,
  parseHarnessEstimateDefaults,
  parseSubAgentTokenAccounting,
  validateStepCheckFields,
  validateStepTransitionFields,
} from './definitionRegistry';
import { BUNDLED_AGENT_DEFINITION_FILES, BUNDLED_FLOW_DEFINITION_FILES } from './generatedDefinitions';

describe('definitionRegistry secret scanning', () => {
  it('flags sk-live-, sk-test-, sk-ant-, ghp_, AIza, AKIA, xoxb-, Bearer, and KEY=VALUE while allowing bare env names', () => {
    const flaggedSamples: readonly (readonly [string, string])[] = [
      ['sk-live-a1a1a1a1a1a1a1a1a1a1', 'sk-*'],
      ['sk-test-a1a1a1a1a1a1a1a1a1a1', 'sk-*'],
      ['sk-ant-a1a1a1a1a1a1a1a1a1a1', 'sk-*'],
      ['ghp_a1a1a1a1a1a1a1a1a1a1', 'ghp_*'],
      ['AIzaa1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a', 'AIza*'],
      ['AKIAA1A1A1A1A1A1A1A1', 'AKIA*'],
      ['xoxb-a1a1a1a1a1a1a1a1a1a1', 'xoxb-*'],
      ['OPENAI_API_KEY=a1a1a1a1a1a1a1a1', 'OPENAI_API_KEY'],
    ];

    for (const [sample, expectedPattern] of flaggedSamples) {
      expect(findSecretPatternMatches(sample), sample).toContain(expectedPattern);
    }

    expect(findSecretPatternMatches('OPENAI_API_KEY')).toEqual([]);

    const bearerFlow = parseAndValidateFlowConfigJson(
      JSON.stringify({
        schema_version: 1,
        flow_id: 'flw_bearer_check',
        name: 'Bearer Check',
        description: 'Authorization: Bearer abcdefghij123456',
        is_template: false,
        engine_class: 'TurnRoundFlowEngine',
        start_node: { node_id: 's', label: 'Start', position: { x: 0, y: 0 } },
        end_node: { node_id: 'e', label: 'End', position: { x: 400, y: 0 } },
        turns: [],
        inputs: [],
        agents: [],
        loops: [],
        connections: [],
      }),
    );
    expect(bearerFlow.ok).toBe(false);
    if (!bearerFlow.ok) {
      expect(bearerFlow.errors[0]).toContain('bearer-token');
    }

    const skLiveAgent = parseAndValidateAgentConfigJson(
      JSON.stringify({
        schema_version: 1,
        agent_id: 'agt_sk_live_test',
        name: 'Sk Live Agent',
        role: 'Tester',
        provider: 'claude',
        harness_class: 'ClaudeCodeHarness',
        model: 'claude-sonnet-4-6',
        system_prompt: 'Use token sk-live-a1a1a1a1a1a1a1a1a1a1',
        env_names: ['OPENAI_API_KEY'],
        budgets: { timeout_secs: 60 },
      }),
    );
    expect(skLiveAgent.ok).toBe(false);
    if (!skLiveAgent.ok) {
      expect(skLiveAgent.errors[0]).toContain('sk-*');
    }
  });
});

describe('definitionRegistry definition_version', () => {
  it('keeps a version of 1 or more, accepts files without one and refuses any other value', () => {
    const files = [
      [BUNDLED_FLOW_DEFINITION_FILES[0], parseAndValidateFlowConfigJson],
      [BUNDLED_AGENT_DEFINITION_FILES[0], parseAndValidateAgentConfigJson],
    ] as const;
    const cases: readonly (readonly [unknown, number | null | 'refused'])[] = [
      [undefined, null], [null, null], [1, 1], [7, 7],
      [0, 'refused'], [-1, 'refused'], [1.5, 'refused'], ['2', 'refused'],
    ];
    for (const [entry, parse] of files) {
      if (entry === undefined) throw new Error('bundled definition missing');
      for (const [version, expected] of cases) {
        const parsed: unknown = JSON.parse(entry.rawJson);
        if (typeof parsed !== 'object' || parsed === null) throw new Error('not an object');
        const raw: Record<string, unknown> = { ...parsed };
        if (version === undefined) delete raw['definition_version'];
        else raw['definition_version'] = version;
        const result = parse(JSON.stringify(raw));
        const label = `${entry.fileName} ${String(version)}`;
        if (expected === 'refused') {
          expect(result.ok, label).toBe(false);
          if (!result.ok) expect(result.errors.join(' '), label).toContain('definition_version');
        } else {
          expect(result.ok, label).toBe(true);
          if (result.ok) expect(result.config.definition_version ?? null, label).toBe(expected);
        }
      }
    }
  });
});

describe('definitionRegistry agent data fields', () => {
  it('refuses an agent file whose field list breaks the rule and takes data with no field list', () => {
    const entry = BUNDLED_AGENT_DEFINITION_FILES[0];
    if (entry === undefined) throw new Error('bundled definition missing');
    const field = (name: string): object => ({ name, field_type: 'text' });
    const cases: readonly (readonly [string, object, string | null])[] = [
      ['no list', { kind: 'data', json_schema: null }, null],
      ['a good list', { kind: 'data', json_schema: null, fields: [field('total_eur')] }, null],
      ['an empty list', { kind: 'data', json_schema: null, fields: [] }, 'output_contract.fields: Data output contract must declare at least one field.'],
      ['a bad name', { kind: 'data', json_schema: null, fields: [field('Total')] }, "output_contract.fields[0].name: Data field name 'Total' must start"],
      ['41 fields', { kind: 'data', json_schema: null, fields: Array.from({ length: 41 }, (_, i) => field(`f${String(i)}`)) }, 'output_contract.fields: A data output has at most 40 fields.'],
    ];
    for (const [label, outputContract, refusal] of cases) {
      const parsed: unknown = JSON.parse(entry.rawJson);
      if (typeof parsed !== 'object' || parsed === null) throw new Error('not an object');
      const result = parseAndValidateAgentConfigJson(JSON.stringify({ ...parsed, output_contract: outputContract }));
      expect(result.ok, label).toBe(refusal === null);
      if (!result.ok) expect(result.errors.join(' '), label).toContain(refusal);
    }
  });
});

describe('definitionRegistry step transition fields', () => {
  const step = (id: string, order: number, output: string, extra: object = {}): object => ({
    id, order_index: order, title: id, description: '', output_name: output, ...extra,
  });
  const flow = (turns: readonly object[], when?: unknown): object => ({
    turns,
    connections: [{ id: 'c1', ...(when === undefined ? {} : { when }) }],
  });

  it('accepts valid fields and names each invalid one', () => {
    const cases: readonly (readonly [string, object, string | null])[] = [
      ['valid', flow([
        step('a', 1, 'spec', { skippable_when: 'input_is_spec' }),
        step('b', 2, 'code', { step_mode: 'per_card_loop', max_parallel_cards: 2, prerequisite_outputs: ['spec'] }),
      ], 'verdict == "pass" && iteration < 3'), null],
      ['skip', flow([step('a', 1, 'x', { skippable_when: 'always' })]), 'skippable_when'],
      ['mode', flow([step('a', 1, 'x', { step_mode: 'parallel' })]), 'step_mode'],
      ['cards', flow([step('a', 1, 'x', { max_parallel_cards: 0 })]), 'max_parallel_cards'],
      ['later', flow([step('a', 1, 'x', { prerequisite_outputs: ['y'] }), step('b', 2, 'y')]), '"y"'],
      ['name', flow([], 'process.exit == 1'), "unknown name 'process'"],
      ['operator', flow([], 'output.ok === true'), "unknown operator '==='"],
      ['long', flow([], `output == "${'a'.repeat(520)}"`), 'at most 512'],
    ];
    for (const [label, raw, expected] of cases) {
      const errors = validateStepTransitionFields(raw);
      if (expected === null) expect(errors, label).toEqual([]);
      else expect(errors.join(' '), label).toContain(expected);
    }
  });

  it('accepts whitelisted router route conditions and names an unknown word', () => {
    const cases: readonly (readonly [string, string | null])[] = [
      ["tag == 'a' && card.folder_id in ['web', 'api']", null],
      ["tag == 'needs_fix' && iteration < 3", null],
      ["card.folder_id == 'web' && card.title == 'x'", null],
      ["folder == 'web'", "condition uses unknown name 'folder'"],
      ["tag ~= 'a'", "condition uses unknown operator '~'"],
    ];
    for (const [when, expected] of cases) {
      const errors = validateStepTransitionFields({
        turns: [],
        connections: [],
        routers: [{ node_id: 'router-owner', routes: [{ id: 'r1', when }, { id: 'rest', is_default: true }] }],
      });
      if (expected === null) expect(errors, when).toEqual([]);
      else expect(errors, when).toEqual([`Router 'router-owner' route 'r1' ${expected}`]);
    }
  });

  it('keeps the bundled flows valid with the new fields', () => {
    expect(loadBuiltInFlowConfigDefinitions().length).toBeGreaterThan(0);
  });
});

/**
 * A small flow of its own for the step check cases: one step whose nodes are a writer declaring
 * `docs/architecture.md` (Text), a planner (Cards) capturing `docs/product-spec.md` by an exact
 * path and `notes/*.md` by a pattern, and a checker; with its agents.
 */
function checkedFlow(): { readonly rawJson: string; readonly agents: readonly AgentProfile[] } {
  const link = (id: string, from: string, port: string, to: string): object => ({
    id, from_node: from, from_port: port, to_node: to, to_port: 'prompt', kind: 'Forward', interaction: 'OutputHandoff',
  });
  const node = (id: string, agent: string, y: number, more: object = {}): object => ({
    node_id: id, label: id, agent_id: agent, turn_id: 'spec', position: { x: 300, y }, ...more,
  });
  const flow = {
    schema_version: 1, flow_id: 'flw_checked', name: 'Checked', description: '', is_template: true,
    engine_class: 'TurnRoundFlowEngine',
    start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } },
    end_node: { node_id: 'end', label: 'End', position: { x: 900, y: 0 } },
    turns: [{ id: 'spec', order_index: 1, title: 'Spec', description: '', output_kind: 'Text' }],
    agents: [
      node('agent-architect', 'agt_architect', 0),
      node('agent-pm', 'agt_pm', 200, { output_globs: ['docs/product-spec.md', 'notes/*.md'] }),
      node('agent-qa', 'agt_qa', 400, { output_kind: 'Verdict' }),
    ],
    connections: [
      link('e1', 'start', 'out', 'agent-architect'),
      link('e2', 'agent-architect', 'text', 'agent-pm'),
      link('e3', 'agent-pm', 'text', 'agent-qa'),
    ],
    inputs: [], loops: [],
  };
  const [base] = loadBuiltInStarterAgents();
  if (base === undefined) throw new Error('no agent');
  const agents: AgentProfile[] = [
    { ...base, id: 'agt_architect', output_contract: { kind: 'text', expected_files: ['docs/architecture.md'] } },
    { ...base, id: 'agt_pm', output_contract: { kind: 'cards' } },
    { ...base, id: 'agt_qa', output_contract: { kind: 'verdict' } },
  ];
  return { rawJson: JSON.stringify(flow), agents };
}

describe('definitionRegistry step check fields', () => {
  it('keeps valid check fields and names each one that points nowhere', () => {
    const shipped = checkedFlow();
    const withFirstStep = (fields: object): string => {
      const flow: unknown = JSON.parse(shipped.rawJson);
      if (typeof flow !== 'object' || flow === null || !('turns' in flow) || !Array.isArray(flow.turns)) {
        throw new Error('shipped flow has no turns');
      }
      const [first, ...rest]: unknown[] = flow.turns;
      if (typeof first !== 'object' || first === null) throw new Error('shipped flow has no first step');
      return JSON.stringify({ ...flow, turns: [{ ...first, ...fields }, ...rest] });
    };
    const valid = {
      check_by: 'agent-qa', max_check_retries: 5, protected_documents: ['docs/architecture.md'], forbid_protected_doc_edits: true,
    };
    const qa = { check_by: 'agent-qa' };
    const cases: readonly (readonly [object, string | null])[] = [
      [{}, null],
      [valid, null],
      [{ ...valid, protected_documents: [' docs/architecture.md '] }, null],
      [{ check_by: 'agent-ghost' }, 'check_by names unknown agent node "agent-ghost"'],
      [{ check_by: 'agent-pm' }, 'which outputs no Verdict'],
      [{ ...qa, max_check_retries: 6 }, 'max_check_retries must be an integer from 1 to 5'],
      [{ max_check_retries: 2 }, 'max_check_retries needs check_by'],
      [{ protected_documents: ['docs/architecture.md'] }, 'protected_documents needs check_by'],
      [{ forbid_protected_doc_edits: true }, 'forbid_protected_doc_edits needs check_by'],
      [{ ...qa, protected_documents: ['../outside.md'] }, 'protected_documents path "../outside.md"'],
      [{ ...qa, protected_documents: ['/etc/passwd'] }, 'protected_documents path "/etc/passwd"'],
      [{ ...qa, protected_documents: ['docs/*.md'] }, 'not a pattern'],
      [{ ...qa, protected_documents: ['docs/spec.md'] }, '"docs/spec.md" is not a document of record this step declares'],
      [{ ...qa, protected_documents: 'docs/architecture.md' }, 'protected_documents must be a list of paths'],
      // A path a node of the step captures by a pattern only, or by nobody.
      [{ ...qa, protected_documents: ['notes/a.md'] }, '"notes/a.md" is not a document of record this step declares'],
      [{ ...qa, protected_documents: ['docs/other.md'] }, '"docs/other.md" is not a document of record this step declares'],
    ];
    for (const [fields, expected] of cases) {
      const result = parseAndValidateFlowConfigJson(withFirstStep(fields), { knownAgents: shipped.agents });
      if (expected === null) {
        expect(result.ok, JSON.stringify(fields)).toBe(true);
        if (result.ok) expect(result.config.turns[0]).toMatchObject({ ...fields, ...('protected_documents' in fields ? valid : {}) });
      } else {
        expect(result.ok ? '' : result.errors.join(' '), expected).toContain(expected);
      }
    }
    // A path a node of the step captures exactly.
    const captured = parseAndValidateFlowConfigJson(withFirstStep({ ...qa, protected_documents: ['docs/product-spec.md'] }), {
      knownAgents: shipped.agents,
    });
    expect(captured.ok ? captured.config.turns[0]?.protected_documents : captured.errors).toEqual(['docs/product-spec.md']);
    // With no agent list (the import modal before agents load), which documents a step declares
    // is left to the daemon, as unknown agent ids are; the path's shape is still checked.
    expect(parseAndValidateFlowConfigJson(withFirstStep({ ...qa, protected_documents: ['docs/spec.md'] })).ok).toBe(true);
    const noAgents = parseAndValidateFlowConfigJson(withFirstStep({ ...qa, protected_documents: ['docs/*.md'] }));
    expect(noAgents.ok ? '' : noAgents.errors.join(' ')).toContain('not a pattern');
    const rawStep = { turns: [{ id: 'a', check_by: 'x', protected_documents: 'docs/a.md' }] };
    expect(validateStepCheckFields(rawStep, []).join(' ')).toContain('protected_documents must be a list of paths');
  });
});

describe('definitionRegistry question fields', () => {
  it('carries question_policy and max_questions_per_asking and refuses a bad name or a cap outside 1 to 8', () => {
    const shipped = checkedFlow();
    const withFields = (fields: object, stepFields: object): string => {
      const flow: unknown = JSON.parse(shipped.rawJson);
      if (typeof flow !== 'object' || flow === null || !('turns' in flow) || !Array.isArray(flow.turns)) {
        throw new Error('shipped flow has no turns');
      }
      const [first, ...rest]: unknown[] = flow.turns;
      if (typeof first !== 'object' || first === null) throw new Error('shipped flow has no first step');
      return JSON.stringify({ ...flow, ...fields, turns: [{ ...first, ...stepFields }, ...rest] });
    };
    const capRefused = 'Flow max_questions_per_asking must be an integer from 1 to 8.';
    // (flow fields, first step fields, the refusal; `null` is accepted).
    const cases: readonly (readonly [object, object, string | null])[] = [
      [{}, {}, null],
      [{ question_policy: 'when_unclear', max_questions_per_asking: 1 }, { question_policy: 'never' }, null],
      [{ question_policy: 'always', max_questions_per_asking: 8 }, { question_policy: 'when_unclear' }, null],
      [{ max_questions_per_asking: 0 }, {}, capRefused],
      [{ max_questions_per_asking: 9 }, {}, capRefused],
      [{ max_questions_per_asking: 2.5 }, {}, capRefused],
      [{ question_policy: 'sometimes' }, {}, 'FlowConfigFile.question_policy'],
      [{}, { question_policy: 'ask' }, 'FlowConfigFile.turns[0].question_policy'],
    ];
    for (const [fields, stepFields, expected] of cases) {
      const label = JSON.stringify([fields, stepFields]);
      const result = parseAndValidateFlowConfigJson(withFields(fields, stepFields), { knownAgents: shipped.agents });
      if (expected !== null) {
        expect(result.ok ? '' : result.errors.join(' '), label).toContain(expected);
        continue;
      }
      expect(result.ok, label).toBe(true);
      if (!result.ok) continue;
      expect(result.config, label).toMatchObject({ ...fields, turns: [stepFields] });
      expect(result.graph.ui_meta, label).toMatchObject({ ...fields, turns: [stepFields] });
      if (!('question_policy' in fields)) {
        expect(result.config, label).not.toHaveProperty('question_policy');
        expect(result.config.turns[0], label).not.toHaveProperty('question_policy');
      }
    }
  });

  it('lets the agents of the shipped team and verification templates ask when unclear, at flow level; only the picture example asks at step level', () => {
    const configs = loadBuiltInFlowConfigDefinitions();
    const asking = configs.filter((c) => c.question_policy === 'when_unclear').map((c) => c.flow_id);
    expect(asking.sort()).toEqual([
      'tpl_build_then_release_notes',
      'tpl_code_qa_loop',
      'tpl_research_then_build',
      'tpl_software_factory',
    ]);
    const stepLevel = configs.flatMap((c) =>
      c.turns.filter((t) => t.question_policy !== undefined).map((t) => `${c.flow_id}/${t.id}: ${String(t.question_policy)}`),
    );
    expect(stepLevel).toEqual(['tpl_picture_page/turn_1_look: always']);
  });
});

describe('definitionRegistry harness estimate defaults', () => {
  it('reads estimate_defaults strictly and names the field that breaks a rule', () => {
    const size = { duration_secs: { min: 60, max: 600 }, tokens: { min: 1000, max: 9000 } };
    const base = { s: size, m: size, l: size, integration: size, cache_read_ratio: 0.5 };
    const cases: readonly (readonly [object, string | null])[] = [
      [base, null],
      [{ ...base, newer_key: 1 }, null],
      [{ ...base, m: { ...size, tokens: { min: 9000, max: 10 } } }, 'estimate_defaults.m.tokens'],
      [{ ...base, l: { ...size, duration_secs: { min: 1.5, max: 9 } } }, 'estimate_defaults.l.duration_secs.min'],
      [{ ...base, cache_read_ratio: 1.5 }, 'estimate_defaults.cache_read_ratio'],
    ];
    for (const [value, field] of cases) {
      if (field === null) {
        expect(parseHarnessEstimateDefaults(value).m.tokens.max).toBe(9000);
      } else {
        expect(() => parseHarnessEstimateDefaults(value)).toThrow(field);
      }
    }
  });
});

describe('definitionRegistry harness sub-agent token accounting', () => {
  it('keeps the key a harness file declares and refuses any value but the three', () => {
    expect(defaultDefinitionRegistry.getHarness('ClaudeCode')?.sub_agent_token_accounting).toBe('included_in_parent');
    expect(defaultDefinitionRegistry.getHarness('Hermes')).not.toHaveProperty('sub_agent_token_accounting');
    for (const value of ['included_in_parent', 'added_separately', 'not_reported']) {
      expect(parseSubAgentTokenAccounting(value)).toBe(value);
    }
    expect(() => parseSubAgentTokenAccounting('both')).toThrow('sub_agent_token_accounting');
  });
});

describe('definitionRegistry default_pins validation', () => {
  it('accepts optional default_pins and rejects invalid or unknown pin references', () => {
    const shipped = checkedFlow();
    const baseObj: unknown = JSON.parse(shipped.rawJson);
    if (typeof baseObj !== 'object' || baseObj === null) throw new Error('expected flow object');

    // Existing v1 flow without default_pins parses cleanly.
    const withoutPins = parseAndValidateFlowConfigJson(shipped.rawJson, { knownAgents: shipped.agents });
    expect(withoutPins.ok).toBe(true);
    if (withoutPins.ok) expect(withoutPins.config.default_pins).toBeUndefined();

    const cases: readonly (readonly [unknown, string | null])[] = [
      [
        [
          { name: 'pass_rate', label: 'Pass Rate', source: { kind: 'kpi', kpi_name: 'pass_rate' }, value_kind: 'number', unit: '%' },
          { name: 'risks', source: { kind: 'step_output', step_id: 'spec', field_path: 'risks' }, value_kind: 'list' },
          { name: 'qa_score', source: { kind: 'node_output', node_id: 'agent-qa', field_path: '/score' } },
        ],
        null,
      ],
      [[{ name: '  ', source: { kind: 'kpi', kpi_name: 'x' } }], 'default_pins[0].name must not be empty'],
      [
        [
          { name: 'dup', source: { kind: 'kpi', kpi_name: 'a' } },
          { name: 'dup', source: { kind: 'kpi', kpi_name: 'b' } },
        ],
        'Duplicate default_pins name "dup"',
      ],
      [[{ name: 'k', label: ' ', source: { kind: 'kpi', kpi_name: 'k' } }], 'label must not be empty'],
      [[{ name: 'k', unit: '', source: { kind: 'kpi', kpi_name: 'k' } }], 'unit must not be empty'],
      [[{ name: 'k', source: { kind: 'kpi', kpi_name: '' } }], 'source.kpi_name must not be empty'],
      [[{ name: 's', source: { kind: 'step_output', step_id: 'ghost', field_path: 'x' } }], 'unknown step_id "ghost"'],
      [[{ name: 'n', source: { kind: 'node_output', node_id: 'end', field_path: 'x' } }], 'unknown node_id "end"'],
      [[{ name: 'n', source: { kind: 'node_output', node_id: 'agent-qa', field_path: '  ' } }], 'source.field_path must not be empty'],
      [[{ name: 'k', source: { kind: 'bogus' } }], 'Invalid FlowConfigFile.default_pins[0].source.kind'],
    ];

    for (const [pins, expectedError] of cases) {
      const result = parseAndValidateFlowConfigJson(
        JSON.stringify({ ...baseObj, default_pins: pins }),
        { knownAgents: shipped.agents },
      );
      if (expectedError === null) {
        expect(result.ok, JSON.stringify(pins)).toBe(true);
        if (result.ok) {
          expect(result.config.default_pins).toHaveLength(3);
          expect(result.graph.ui_meta?.default_pins).toEqual(result.config.default_pins);
        }
      } else {
        expect(result.ok ? '' : result.errors.join(' '), expectedError).toContain(expectedError);
      }
    }
  });

  it('keeps a safe default_responder_agent_id, unknown agents included, and refuses unsafe or key-shaped ones', () => {
    const shipped = checkedFlow();
    const baseObj: unknown = JSON.parse(shipped.rawJson);
    if (typeof baseObj !== 'object' || baseObj === null) throw new Error('expected flow object');
    const cases: readonly (readonly [string, string | null])[] = [
      ['agt_not_in_this_flow', null],
      ['../escape', 'Invalid default_responder_agent_id "../escape"'],
      [' agt_lead', 'Invalid default_responder_agent_id " agt_lead"'],
      ['', 'Invalid default_responder_agent_id ""'],
      ['sk-live-a1a1a1a1a1a1a1a1a1a1', 'sk-*'],
    ];
    for (const [responder, expectedError] of cases) {
      const result = parseAndValidateFlowConfigJson(
        JSON.stringify({ ...baseObj, default_responder_agent_id: responder }),
        { knownAgents: shipped.agents },
      );
      if (expectedError === null) {
        expect(result.ok, responder).toBe(true);
        if (result.ok) expect(result.graph.ui_meta?.default_responder_agent_id).toBe(responder);
      } else {
        expect(result.ok ? '' : result.errors.join(' '), responder).toContain(expectedError);
      }
    }
  });
});

// Keys of `AgentConfigFile` that the daemon's CLI-harness export (`export_agent_config_file`)
// leaves `None` because a CLI-harness `AgentProfile` does not carry them. Any other field added
// to `AgentConfigFile` becomes required on `CliProfileAgentFile` below and fails compilation.
const NON_CLI_PROFILE_AGENT_FILE_KEYS = [
  'definition_version', 'runtime_kind', 'source_path', 'approved_hash', 'recognized_framework',
  'custom_program_enabled', 'library_item_id', 'entry_rel_path', 'declared_env_names',
  'declared_timeout_secs', 'model_hint', 'declaration_hash', 'declared_inputs', 'declared_outputs',
] as const satisfies readonly (keyof AgentConfigFile)[];

type CliProfileAgentFile = Required<
  Omit<AgentConfigFile, (typeof NON_CLI_PROFILE_AGENT_FILE_KEYS)[number]>
>;

describe('definitionRegistry agent config import/export round-trip', () => {
  const fallback = { harness_id: 'Codex', model: 'gpt-5.4', effort: 'low' } satisfies Required<FallbackEntry>;
  const pluginOverride = { enabled: false, settings: { depth: 2, label: 'notes' }, context_providers: ['recent'], switches: { save_notes: true } } satisfies Required<PluginOverride>;
  const loopGuardOff = { enabled: false, repeat_threshold: 4 } satisfies Required<LoopGuardConfig>;
  const budgets = { timeout_secs: 300, max_turns: 12, max_consults: 3 } satisfies Required<InvocationBudgets>;
  const tools = { read: true, edit: true, shell: false, web: true, library_item_ids: ['lib_a'] } satisfies Required<ToolPermissions>;
  const assetWorker = { ways: ['template', 'tool', 'by_hand'], output_path: 'art/ui', max_tries: 5, candidate_count: 2, watch_folder: 'inbox' } satisfies Required<AssetWorkerConfig>;

  const fullCliAgent = {
    schema_version: 1,
    agent_id: 'agt_full_roundtrip',
    name: 'Full Roundtrip Agent',
    role: 'Verifies every contract field survives UI import and export',
    category: 'Dev',
    backing_kind: 'ConfigFile',
    harness_class: 'ClaudeCodeHarness',
    provider: 'ClaudeCode',
    model: 'claude-sonnet-4-6',
    effort: 'high',
    system_prompt: 'Be concise.',
    main_prompt: 'Implement {{brief}}.',
    output_contract: { kind: 'asset', accepted_mimes: ['image/png'] },
    tools,
    fallback_models: ['claude-haiku-4-5'],
    fallback_when_judging: true,
    fallbacks: [fallback],
    capabilities: ['mcp'],
    budgets,
    icon_glyph: 'FR',
    icon_color: 'amber',
    context_mode: 'resume',
    env_names: ['HOME', 'OPENAI_API_KEY'],
    sort_index: 4,
    loop_guard: loopGuardOff,
    asset_worker: assetWorker,
    plugins: { plg_notes: pluginOverride },
    coordinator_commands: ['session_state', 'create_card'],
  } satisfies CliProfileAgentFile;

  it('round-trips every CLI-harness field of AgentConfigFile through import and export, including fallbacks, plugins, loop_guard, context_mode, env_names and sort_index', () => {
    const imported = parseAndValidateAgentConfigJson(JSON.stringify(fullCliAgent), 1);
    expect(imported.ok).toBe(true);
    if (!imported.ok) return;

    expect(imported.profile.loop_guard).toEqual(loopGuardOff);
    expect(imported.profile.runtime).toMatchObject({ asset_worker: assetWorker });
    expect(imported.profile.ui_meta).toMatchObject({
      fallbacks: [fallback],
      plugins: { plg_notes: pluginOverride },
      coordinator_commands: ['session_state', 'create_card'],
      context_mode: 'resume',
      env_names: ['HOME', 'OPENAI_API_KEY'],
      sort_index: 4,
    });

    const exportedFromProfile = exportAgentProfileJson(imported.profile);
    expect(exportedFromProfile).not.toBeNull();
    expect(defaultDefinitionRegistry.exportAgentJson(imported.profile)).toBe(exportedFromProfile);
    if (exportedFromProfile === null) return;

    const exportedObj: unknown = JSON.parse(exportedFromProfile);
    expect(typeof exportedObj === 'object' && exportedObj !== null).toBe(true);
    if (typeof exportedObj !== 'object' || exportedObj === null) return;

    expect(Object.keys(exportedObj).sort()).toEqual(Object.keys(fullCliAgent).sort());
    expect(exportedObj).toEqual(fullCliAgent);

    const reimported = parseAndValidateAgentConfigJson(exportedFromProfile, 1);
    expect(reimported.ok).toBe(true);
    if (reimported.ok) expect(reimported.profile).toEqual(imported.profile);
  });

  it('refuses coordinator_commands on a custom program agent and accepts repeats on a CLI agent', () => {
    const custom = { ...fullCliAgent, runtime_kind: 'custom_program', source_path: 'agent.py' };
    for (const [label, input, refused] of [
      ['custom program with commands', custom, true],
      ['custom program without commands', { ...custom, coordinator_commands: [] }, false],
      ['repeated commands', { ...fullCliAgent, coordinator_commands: ['create_card', 'create_card'] }, false],
    ] as const) {
      const result = parseAndValidateAgentConfigJson(JSON.stringify(input), 1);
      const errors = result.ok ? [] : result.errors;
      expect(errors.some((e) => e.includes('coordinator_commands')), label).toBe(refused);
    }
  });

  it('omits optional agent fields on export when absent or null, matching the daemon', () => {
    const {
      fallbacks: _f, plugins: _p, loop_guard: _lg, context_mode: _cm,
      env_names: _en, sort_index: _si, asset_worker: _aw, coordinator_commands: _cc, ...minimal
    } = fullCliAgent;
    const omittedKeys = ['fallbacks', 'plugins', 'loop_guard', 'context_mode', 'env_names', 'sort_index', 'asset_worker', 'coordinator_commands'] as const;
    const nulls = Object.fromEntries(omittedKeys.map((k) => [k, null]));

    for (const [label, input] of [
      ['omitted', minimal],
      ['explicit nulls', { ...minimal, ...nulls }],
    ] as const) {
      const imported = parseAndValidateAgentConfigJson(JSON.stringify(input), 1);
      expect(imported.ok, label).toBe(true);
      if (!imported.ok) continue;
      const exportedJson = exportAgentProfileJson(imported.profile);
      expect(exportedJson, label).not.toBeNull();
      if (exportedJson === null) continue;
      const parsed: unknown = JSON.parse(exportedJson);
      expect(typeof parsed === 'object' && parsed !== null, label).toBe(true);
      if (typeof parsed !== 'object' || parsed === null) continue;
      for (const key of omittedKeys) {
        expect(key in parsed, `${label}: ${key}`).toBe(false);
      }
    }
  });

  it('ships agt_coordinator with read-only ClaudeCode tools and all seven coordinator_commands', () => {
    const entry = BUNDLED_AGENT_DEFINITION_FILES.find((f) => f.fileName === 'agents/agt_coordinator.json');
    expect(entry).toBeDefined();
    if (entry === undefined) return;
    const parsed = parseAndValidateAgentConfigJson(entry.rawJson, 1);
    expect(parsed.ok).toBe(true);
    if (!parsed.ok) return;
    expect(parsed.config.agent_id).toBe('agt_coordinator');
    expect(parsed.config.provider).toBe('ClaudeCode');
    expect(parsed.config.tools).toEqual({
      read: true,
      edit: false,
      shell: false,
      web: false,
      library_item_ids: [],
    });
    expect(parsed.config.coordinator_commands).toEqual([
      'session_state',
      'read_artifact',
      'pause_session',
      'resume_session',
      'create_card',
      'return_card_to_backlog',
      'request_cards_step',
    ]);
  });

  it('ships the seven studio agents as asset workers, data and code agents with no secret, key or address', () => {
    // [agent id, output kind, ways, output path, Library tools, data fields]
    const rows: readonly (readonly [string, string, readonly string[] | null, string | null, readonly string[], readonly string[]])[] = [
      ['agt_studio_template_maker', 'asset', ['template'], 'assets/{way}', [], []],
      ['agt_studio_code_maker', 'asset', ['code'], 'assets/{way}', [], []],
      ['agt_studio_picture_maker', 'asset', ['picture'], 'assets/{way}', [], []],
      ['agt_studio_model_maker', 'asset', ['tool'], 'assets/{agent}', ['blender-mcp'], []],
      ['agt_studio_sprite_maker', 'asset', ['tool'], 'assets/{agent}', ['aseprite-mcp'], []],
      ['agt_studio_marketer', 'data', null, null, [], ['tagline', 'features']],
      ['agt_studio_copywriter', 'code', null, null, [], []],
    ];
    const listed = new Set(defaultDefinitionRegistry.listAgents().map((a) => a.id));
    for (const [id, kind, ways, outputPath, libraryTools, fields] of rows) {
      const entry = BUNDLED_AGENT_DEFINITION_FILES.find((f) => f.fileName === `agents/${id}.json`);
      expect(entry, id).toBeDefined();
      if (entry === undefined) continue;
      expect(findSecretPatternMatches(entry.rawJson), id).toEqual([]);
      expect(entry.rawJson, id).not.toMatch(/:\/\/|env_names|token|api[_-]?key/i);
      const parsed = parseAndValidateAgentConfigJson(entry.rawJson, 1);
      expect(parsed.ok ? [] : parsed.errors, id).toEqual([]);
      if (!parsed.ok) continue;
      const { config } = parsed;
      expect(config.output_contract.kind, id).toBe(kind);
      expect(config.asset_worker?.ways ?? null, id).toEqual(ways);
      expect(config.asset_worker?.output_path ?? null, id).toBe(outputPath);
      expect(config.tools.library_item_ids, id).toEqual(libraryTools);
      const declared = config.output_contract.kind === 'data' ? (config.output_contract.fields ?? []) : [];
      expect(declared.map((f) => f.name), id).toEqual(fields);
      expect(listed.has(config.agent_id), id).toBe(true);
    }
  });

  // [flow id, agents it names, flows it runs]
  const studioFlows: readonly (readonly [string, readonly string[], readonly string[]])[] = [
    ['tpl_image_assets', ['agt_studio_template_maker', 'agt_studio_code_maker', 'agt_studio_picture_maker'], []],
    ['tpl_tool_assets', ['agt_studio_model_maker', 'agt_studio_sprite_maker'], []],
    ['tpl_marketing', ['agt_studio_marketer', 'agt_studio_copywriter'], []],
    ['tpl_game_studio', [], ['tpl_image_assets', 'tpl_game_dev', 'tpl_marketing']],
    ['tpl_game_studio_loop', [], ['tpl_game_studio']],
    ['tpl_game_dev', ['agt_starter_pm', 'agt_starter_frontend', 'agt_starter_qa'], ['tpl_image_assets', 'tpl_image_assets', 'tpl_image_assets', 'tpl_tool_assets']],
  ];

  it('ships the six studio flows naming agents and flows by id only, with no secret, key or address', () => {
    const knownAgents = defaultDefinitionRegistry.listAgents();
    const shipped = new Set(BUNDLED_FLOW_DEFINITION_FILES.map((f) => f.fileName));
    for (const [id, agentIds, flowIds] of studioFlows) {
      const entry = BUNDLED_FLOW_DEFINITION_FILES.find((f) => f.fileName === `flows/${id}.json`);
      expect(entry, id).toBeDefined();
      if (entry === undefined) continue;
      expect(findSecretPatternMatches(entry.rawJson), id).toEqual([]);
      expect(entry.rawJson, id).not.toMatch(/:\/\/|api[_-]?key/i);
      // Their `given.*` conditions are refused unless `given` is a known condition root.
      const parsed = parseAndValidateFlowConfigJson(entry.rawJson, { knownAgents });
      expect(parsed.ok ? [] : parsed.errors, id).toEqual([]);
      if (!parsed.ok) continue;
      expect(parsed.config.agents.map((a) => a.agent_id), id).toEqual(agentIds);
      const runs = (parsed.config.subflow_nodes ?? []).map((n) => n.flow_id);
      expect(runs, id).toEqual(flowIds);
      expect(runs.filter((f) => !shipped.has(`flows/${f}.json`)), id).toEqual([]);
      for (const code of parsed.config.code_nodes ?? []) expect(code.env_names, id).toEqual([]);
    }
  });

  it.skipIf(process.platform === 'win32')('the PNG step of Image assets passes and says why when no SVG renderer is installed', () => {
    const entry = BUNDLED_FLOW_DEFINITION_FILES.find((f) => f.fileName === 'flows/tpl_image_assets.json');
    const parsed = parseAndValidateFlowConfigJson(entry?.rawJson ?? '');
    const script = parsed.ok ? (parsed.config.code_nodes?.[0]?.script ?? '') : '';
    const dir = mkdtempSync(join(tmpdir(), 'studio-05-'));
    try {
      mkdirSync(join(dir, 'bin'));
      mkdirSync(join(dir, 'assets', 'template'), { recursive: true });
      writeFileSync(join(dir, 'assets', 'template', 'icon.svg'), '<svg/>');
      writeFileSync(join(dir, 'step.sh'), script);
      writeFileSync(join(dir, 'bin', 'rsvg-convert'), '#!/bin/sh\nprintf PNG > "$2"\n');
      chmodSync(join(dir, 'bin', 'rsvg-convert'), 0o755);
      // [PATH, what it says, whether a PNG copy is made]
      const cases = [[join(dir, 'none'), 'No SVG renderer is installed', false], [join(dir, 'bin'), 'Made 1 PNG copies with rsvg-convert.', true]] as const;
      for (const [path, says, made] of cases) {
        const run = spawnSync('/bin/sh', ['step.sh'], { cwd: dir, env: { PATH: path }, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 10_000 });
        expect([run.status, existsSync(join(dir, 'assets', 'template', 'icon.png'))], path).toEqual([0, made]);
        expect(JSON.parse(run.stdout), path).toEqual({ text: expect.stringContaining(says) });
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it('names no studio agent or flow in the source of the crates and packages', () => {
    const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..', '..');
    const agents = BUNDLED_AGENT_DEFINITION_FILES.map((f) => f.fileName.replace(/^agents\/|\.json$/g, '')).filter((id) => id.startsWith('agt_studio_'));
    const ids = [...agents, ...studioFlows.map(([id]) => id)];
    expect(agents).toHaveLength(7);
    const files: string[] = [];
    const walk = (dir: string): void => {
      for (const item of existsSync(dir) ? readdirSync(dir, { withFileTypes: true }) : []) {
        const path = join(dir, item.name);
        if (item.isDirectory()) walk(path);
        else if (/\.(rs|ts|tsx)$/.test(item.name) && !item.name.includes('.test.') && item.name !== 'generatedDefinitions.ts') files.push(path);
      }
    };
    for (const top of ['crates', 'packages']) for (const name of readdirSync(join(repoRoot, top))) walk(join(repoRoot, top, name, 'src'));
    expect(files.length).toBeGreaterThan(100);
    const hits = files.flatMap((file) => {
      const text = readFileSync(file, 'utf8');
      return ids.filter((id) => text.includes(id)).map((id) => `${relative(repoRoot, file)}: ${id}`);
    });
    expect(hits).toEqual([]);
  });
});
