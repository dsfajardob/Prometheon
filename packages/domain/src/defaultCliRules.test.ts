import { describe, expect, it } from 'vitest';
import type { DefaultCliResolution, HarnessCapabilities, HarnessOverview } from '@prometheon/contracts';
import { defaultCliStatusLine, newAgentFallbackNote } from './defaultCliRules';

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

describe('newAgentFallbackNote (D-065)', () => {
  it.each([
    ['not installed', resolution({ status: 'not_installed', chosen: { harness_id: 'Beta' } }), 'Beta CLI is not installed. This agent starts from Alpha CLI · Alpha M1 instead.'],
    ['model gone', resolution({ status: 'model_unavailable', chosen: { harness_id: 'Alpha', model: 'old-m' } }), 'Alpha CLI no longer offers old-m. This agent starts from Alpha CLI · Alpha M1 instead.'],
    ['ready', resolution({}), null],
    ['nothing installed', resolution({ status: 'none_installed', effective: null }), null],
  ] as const)('%s', (_name, res, expected) => {
    expect(newAgentFallbackNote(res, HARNESSES)).toBe(expected);
  });

  it('shares its first sentence with the Settings line', () => {
    const res = resolution({ status: 'not_installed', chosen: { harness_id: 'Beta' } });
    expect(defaultCliStatusLine(res, HARNESSES).text.startsWith('Beta CLI is not installed. ')).toBe(true);
    expect(newAgentFallbackNote(null, HARNESSES)).toBeNull();
  });
});
