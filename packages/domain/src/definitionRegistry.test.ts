import { describe, expect, it } from 'vitest';
import {
  findSecretPatternMatches,
  parseAndValidateAgentConfigJson,
  parseAndValidateFlowConfigJson,
} from './definitionRegistry';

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
