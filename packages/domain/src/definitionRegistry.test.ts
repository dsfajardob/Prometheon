import { describe, expect, it } from 'vitest';
import {
  findSecretPatternMatches,
  loadBuiltInFlowConfigDefinitions,
  loadBuiltInStarterAgents,
  parseAndValidateAgentConfigJson,
  parseAndValidateFlowConfigJson,
  parseHarnessEstimateDefaults,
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
        if (version !== undefined) raw['definition_version'] = version;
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

describe('definitionRegistry step check fields', () => {
  it('keeps valid check fields and names each one that points nowhere', () => {
    const shipped = BUNDLED_FLOW_DEFINITION_FILES.find((e) => e.fileName === 'flows/tpl_software_factory.json');
    if (shipped === undefined) throw new Error('shipped flow missing');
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
    ];
    for (const [fields, expected] of cases) {
      const result = parseAndValidateFlowConfigJson(withFirstStep(fields), { knownAgents: loadBuiltInStarterAgents() });
      if (expected === null) {
        expect(result.ok, JSON.stringify(fields)).toBe(true);
        if (result.ok) expect(result.config.turns[0]).toMatchObject({ ...fields, ...('protected_documents' in fields ? valid : {}) });
      } else {
        expect(result.ok ? '' : result.errors.join(' '), expected).toContain(expected);
      }
    }
    // With no agent list (the import modal before agents load), which documents a step declares
    // is left to the daemon, as unknown agent ids are; the path's shape is still checked.
    expect(parseAndValidateFlowConfigJson(withFirstStep({ ...qa, protected_documents: ['docs/spec.md'] })).ok).toBe(true);
    const noAgents = parseAndValidateFlowConfigJson(withFirstStep({ ...qa, protected_documents: ['docs/*.md'] }));
    expect(noAgents.ok ? '' : noAgents.errors.join(' ')).toContain('not a pattern');
    const rawStep = { turns: [{ id: 'a', check_by: 'x', protected_documents: 'docs/a.md' }] };
    expect(validateStepCheckFields(rawStep, []).join(' ')).toContain('protected_documents must be a list of paths');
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
