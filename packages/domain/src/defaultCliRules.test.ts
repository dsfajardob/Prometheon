import { describe, expect, it } from 'vitest';
import type { DefaultCliResolution, HarnessCapabilities, HarnessOverview } from '@prometheon/contracts';
import { defaultCliStatusLine, newAgentFallback } from './defaultCliRules';

const CAPS: HarnessCapabilities = {
  structured_stream: true, system_prompt: true, resume: false, fork: false, reasoning_stream: false, mcp: true, sub_agents: false,
  plan_windows: false, list_models: false, asset_generation: false, reasoning: false, session_resume: false, session_fork: false,
  cost_reporting: false, web_tools: false, permission_rules: false, local_model_server: false,
};
const harness = (id: string, installed: boolean): HarnessOverview => ({
  descriptor: { harness_id: id, harness_class: `${id}Harness`, display_name: `${id} CLI`, binary_name: id, capabilities: CAPS, commands: [], models: [{ id: `${id}-m1`, label: `${id} M1`, efforts: [] }] },
  detection: { harness_id: id, installed, login: 'unknown' },
});
const HARNESSES = [harness('Alpha', true), harness('Beta', false)];
const resolution = (over: Partial<DefaultCliResolution>): DefaultCliResolution => ({
  status: 'ready', source: 'user', can_run_builder: true, effective: { harness_id: 'Alpha', model: 'Alpha-m1' }, ...over,
});

describe('newAgentFallback (D-065)', () => {
  const alpha = { cli: 'Alpha CLI', model: 'Alpha M1', effort: null };
  it.each([
    ['not installed', resolution({ status: 'not_installed', chosen: { harness_id: 'Beta' } }), { problem: { kind: 'not_installed', cli: 'Beta CLI' }, effective: alpha }],
    ['model gone', resolution({ status: 'model_unavailable', chosen: { harness_id: 'Alpha', model: 'old-m' } }), { problem: { kind: 'model_unavailable', cli: 'Alpha CLI', model: 'old-m' }, effective: alpha }],
    ['ready', resolution({}), null],
    ['nothing installed', resolution({ status: 'none_installed', effective: null }), null],
  ] as const)('%s', (_name, res, expected) => {
    expect(newAgentFallback(res, HARNESSES)).toEqual(expected);
  });

  it('shares its problem with the Settings line', () => {
    const res = resolution({ status: 'not_installed', chosen: { harness_id: 'Beta' } });
    expect(defaultCliStatusLine(res, HARNESSES).problem).toEqual(newAgentFallback(res, HARNESSES)?.problem);
    expect(newAgentFallback(null, HARNESSES)).toBeNull();
  });
});
