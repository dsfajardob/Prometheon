import { describe, expect, it } from 'vitest';
import {
  createBlankTurnAwareFlow,
  createEmptyDefinitionRegistry,
  defaultDefinitionRegistry,
  exportAgentProfileJson,
  loadBundledCreatedFlows,
  loadBundledDefinitions,
  loadBundledFlowTemplates,
  loadBundledSessionTemplates,
  loadBundledStarterAgents,
  parseAndValidateAgentConfigJson,
  parseAndValidateFlowConfigJson,
  parseAndValidateSessionTemplateJson,
  sortFlowTemplates,
} from './index';
import { parseAndValidateFlowConfigJson as parseFlowFromParsers } from './definitionParsers';
import { createEmptyDefinitionRegistry as createEmptyFromParsers } from './definitionRegistryCore';
import { createBlankTurnAwareFlow as createBlankFromHelpers } from './flowTemplateHelpers';

const SAMPLE_AGENT_JSON = JSON.stringify({
  schema_version: 1,
  agent_id: 'custom_split_agent',
  name: 'Split Agent',
  role: 'Reviewer',
  category: 'Qa',
  backing_kind: 'ConfigFile',
  harness_class: 'ClaudeCodeHarness',
  provider: 'ClaudeCode',
  model: 'claude-sonnet-4-6',
  effort: 'high',
  system_prompt: 'Review carefully.',
  main_prompt: 'Inspect the diff.',
  output_contract: { kind: 'text', expected_files: ['review.md'] },
  tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] },
  fallback_models: [],
  fallback_when_judging: false,
  capabilities: ['review'],
  budgets: { timeout_secs: 120, max_turns: 4, max_consults: null },
});

const SAMPLE_FLOW_JSON = JSON.stringify({
  schema_version: 1,
  flow_id: 'flw_split_test',
  name: 'Split Test Flow',
  description: 'Minimal flow for empty registry verification.',
  is_template: false,
  engine_class: 'TurnRoundFlowEngine',
  start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } },
  end_node: { node_id: 'end', label: 'End', position: { x: 400, y: 0 } },
  rounds: [],
  turns: [
    {
      id: 'turn_1',
      order_index: 1,
      title: '1 Work',
      description: 'Do work',
      output_name: 'work',
      output_kind: 'Text',
      conversation_turns: null,
    },
  ],
  inputs: [],
  agents: [],
  loops: [],
  connections: [],
});

const SAMPLE_SESSION_TEMPLATE_JSON = JSON.stringify({
  schema_version: 1,
  template_id: 'tpl_split_session',
  name: 'Split Session Template',
  description: 'Minimal session template.',
  delivery_policy: 'AfterFinalTurn',
  commit_author_mode: 'KeepAgentName',
  yolo_default: false,
  turns: [
    {
      id: 't1',
      order_index: 1,
      round: 1,
      title: 'Plan',
      requires: 'Brief',
      output_spec: {
        requirement: 'Optional',
        expected_kind: 'Text',
        description: 'Plan output',
      },
      human_gate: false,
      loop_label: null,
    },
  ],
});

describe('definition registry lazy split and empty runtime registry', () => {
  it('starts createEmptyDefinitionRegistry completely empty without loading bundled payloads', () => {
    const registry = createEmptyDefinitionRegistry();
    expect(createEmptyFromParsers).toBe(createEmptyDefinitionRegistry);
    expect(registry.listHarnesses()).toEqual([]);
    expect(registry.getHarness('ClaudeCode')).toBeUndefined();
    expect(registry.listHarnessCommands('ClaudeCode')).toEqual([]);
    expect(registry.listAgents()).toEqual([]);
    expect(registry.listFlowTemplates()).toEqual([]);
    expect(registry.listCreatedFlows()).toEqual([]);
    expect(registry.listSessionTemplates()).toEqual([]);

    const registeredAgent = registry.registerAgentJson(SAMPLE_AGENT_JSON, 1_700_000_000_000);
    expect(registeredAgent.ok).toBe(true);
    if (!registeredAgent.ok) return;
    expect(registry.listAgents()).toHaveLength(1);
    expect(registry.exportAgentJson(registeredAgent.profile)).not.toBeNull();
    expect(exportAgentProfileJson(registeredAgent.profile)).not.toBeNull();

    const registeredFlow = registry.registerFlowJson(SAMPLE_FLOW_JSON);
    expect(registeredFlow.ok).toBe(true);
    if (!registeredFlow.ok) return;
    expect(registry.listCreatedFlows()).toHaveLength(1);
    expect(registry.listFlowTemplates()).toHaveLength(0);
    expect(registry.exportFlowJson(registeredFlow.graph)).toContain('flw_split_test');

    const registeredSession = registry.registerSessionTemplateJson(SAMPLE_SESSION_TEMPLATE_JSON);
    expect(registeredSession.ok).toBe(true);
    expect(registry.listSessionTemplates()).toHaveLength(1);
    expect(registry.exportSessionTemplateJson('tpl_split_session')).toContain('tpl_split_session');

    registry.reset();
    expect(registry.listAgents()).toEqual([]);
    expect(registry.listCreatedFlows()).toEqual([]);
    expect(registry.listSessionTemplates()).toEqual([]);
  });

  it('validates agent, flow, and session JSON via pure parsers without touching defaultDefinitionRegistry', () => {
    expect(parseFlowFromParsers).toBe(parseAndValidateFlowConfigJson);
    expect(createBlankFromHelpers).toBe(createBlankTurnAwareFlow);

    const agentResult = parseAndValidateAgentConfigJson(SAMPLE_AGENT_JSON, 1_700_000_000_000);
    expect(agentResult.ok).toBe(true);

    const badHarnessResult = parseAndValidateAgentConfigJson(
      JSON.stringify({ ...JSON.parse(SAMPLE_AGENT_JSON), provider: 'no-such-harness' }),
    );
    expect(badHarnessResult.ok).toBe(false);
    if (!badHarnessResult.ok) {
      expect(badHarnessResult.errors.join(' ')).toContain('Unknown harness "no-such-harness"');
    }

    const flowResult = parseAndValidateFlowConfigJson(SAMPLE_FLOW_JSON);
    expect(flowResult.ok).toBe(true);

    const sessionResult = parseAndValidateSessionTemplateJson(SAMPLE_SESSION_TEMPLATE_JSON);
    expect(sessionResult.ok).toBe(true);

    const blank = createBlankTurnAwareFlow('Blank Flow');
    expect(sortFlowTemplates([blank])).toEqual([blank]);
  });

  it('lazily loads defaultDefinitionRegistry and bundled lists via async helpers', async () => {
    const first = await loadBundledDefinitions();
    const second = await loadBundledDefinitions();
    expect(first).toBe(defaultDefinitionRegistry);
    expect(second).toBe(first);

    const [agents, templates, created, sessions] = await Promise.all([
      loadBundledStarterAgents(1_700_000_000_000),
      loadBundledFlowTemplates(),
      loadBundledCreatedFlows(),
      loadBundledSessionTemplates(),
    ]);
    expect(agents.length).toBeGreaterThan(0);
    expect(agents).toEqual(defaultDefinitionRegistry.listAgents(1_700_000_000_000));
    expect(templates.length).toBeGreaterThan(0);
    expect(templates.map((f) => f.id)).toEqual(
      defaultDefinitionRegistry.listFlowTemplates().map((f) => f.id),
    );
    expect(created.map((f) => f.id)).toEqual(
      defaultDefinitionRegistry.listCreatedFlows().map((f) => f.id),
    );
    expect(sessions.map((s) => s.template_id)).toEqual(
      defaultDefinitionRegistry.listSessionTemplates().map((s) => s.template_id),
    );
  });
});
