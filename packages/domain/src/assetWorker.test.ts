import { afterEach, describe, expect, it, vi } from 'vitest';
import type { AssetWorkerConfig } from '@prometheon/contracts';
import { agentProfileToDraft, draftToUpdateRequest } from './agentFormRules';
import { useAgentRosterStore } from './agentRosterStore';
import { exportAgentProfileJson, parseAndValidateAgentConfigJson } from './definitionRegistry';
import { createSpec002ApiClient, parseAgentProfile } from './spec002ApiClient';

const BLOCK: AssetWorkerConfig = { ways: ['template', 'by_hand'], output_path: 'art/ui', max_tries: 4, candidate_count: 2, watch_folder: 'inbox' };
const TOOLS = { read: true, edit: true, shell: false, web: false, library_item_ids: [] };
const RUNTIME = { runtime_kind: 'cli_harness', provider: 'ClaudeCode', model: 'claude-sonnet-4-6', effort: null, system_prompt: 's', main_prompt: 'p', tools: TOOLS };

function wireAgent(assetWorker?: unknown): Record<string, unknown> {
  return {
    id: 'agt_art', project_id: null, name: 'Art', role: 'Makes pictures', avatar_cas_hash: null,
    runtime: assetWorker === undefined ? RUNTIME : { ...RUNTIME, asset_worker: assetWorker },
    output_contract: { kind: 'asset', accepted_mimes: [] },
    budgets: { timeout_secs: 300, max_turns: null, max_consults: null },
    ui_meta: null, created_at_utc_ms: 1, updated_at_utc_ms: 1,
  };
}

/** The body the roster sends to create a copy of `agent`. */
async function duplicateBody(agent: Record<string, unknown>): Promise<string> {
  const sent: string[] = [];
  vi.stubGlobal('fetch', vi.fn((_url: string, init: RequestInit) => {
    sent.push(typeof init.body === 'string' ? init.body : '');
    return Promise.resolve(new Response(JSON.stringify({ ...agent, id: 'agt_copy' }), { status: 201 }));
  }));
  const copy = await useAgentRosterStore.getState().duplicateAgent(createSpec002ApiClient('http://127.0.0.1:1'), parseAgentProfile(agent, 'AgentProfile'));
  expect(copy?.id).toBe('agt_copy');
  return sent[0] ?? '';
}

describe("an agent's asset settings survive every read, copy and save", () => {
  afterEach(() => { vi.unstubAllGlobals(); useAgentRosterStore.getState().reset(); });

  it('the block read from the API is kept by the roster copy and by a draft turned into an update', async () => {
    const parsed = parseAgentProfile(wireAgent({ ...BLOCK, ways: ['by_hand', 'template', 'by_hand'] }), 'AgentProfile');
    expect(parsed.runtime).toMatchObject({ asset_worker: BLOCK });
    expect(() => parseAgentProfile(wireAgent({ ways: ['paint'], output_path: 'art' }), 'AgentProfile')).toThrow(/AgentProfile\.runtime\.asset_worker\.ways\[0\]/);
    const copied: unknown = JSON.parse(await duplicateBody(wireAgent(BLOCK)));
    expect(copied).toMatchObject({ runtime: { asset_worker: BLOCK } });
    expect(draftToUpdateRequest(agentProfileToDraft(parsed)).runtime).toEqual({ ...RUNTIME, asset_worker: BLOCK });
  });

  it("a plain CLI agent's requests are byte for byte what they were", async () => {
    const plain = parseAgentProfile(wireAgent(), 'AgentProfile');
    const runtimeJson = '{"runtime_kind":"cli_harness","provider":"ClaudeCode","model":"claude-sonnet-4-6","effort":null,"system_prompt":"s","main_prompt":"p","tools":{"read":true,"edit":true,"shell":false,"web":false,"library_item_ids":[]}}';
    expect(JSON.stringify(plain.runtime)).toBe(runtimeJson);
    expect(JSON.stringify(draftToUpdateRequest(agentProfileToDraft(plain)).runtime)).toBe(runtimeJson);
    expect(await duplicateBody(wireAgent())).toContain(`"runtime":${runtimeJson},`);
  });

  const file = (block: unknown): string => JSON.stringify({
    schema_version: 1, agent_id: 'agt_art', name: 'Art', role: 'Makes pictures', category: 'Artist', harness_class: 'ClaudeCodeHarness',
    provider: 'ClaudeCode', model: 'claude-sonnet-4-6', effort: null, system_prompt: 's', main_prompt: 'p',
    output_contract: { kind: 'asset', accepted_mimes: [] }, tools: TOOLS, fallback_models: [], fallback_when_judging: false, capabilities: [],
    budgets: { timeout_secs: 300 }, asset_worker: block,
  });

  it.each([
    ['no way', { ways: [], output_path: 'art/ui' }, 'asset_worker.ways: Choose at least one way.'],
    ['an unsafe folder', { ...BLOCK, output_path: '../art' }, 'asset_worker.output_path: Choose a folder inside the project.'],
    ['11 tries', { ...BLOCK, max_tries: 11 }, 'asset_worker.max_tries: Tries per asset must be between 1 and 10.'],
    ['5 candidates', { ...BLOCK, candidate_count: 5 }, 'asset_worker.candidate_count: Candidates per picture must be between 1 and 4.'],
  ])('importing a file with %s is refused, naming the field', (_label, block, error) => {
    expect(parseAndValidateAgentConfigJson(file(block), 1)).toEqual({ ok: false, errors: [error] });
  });

  it('an imported asset worker keeps its block and the export writes it', () => {
    const imported = parseAndValidateAgentConfigJson(file(BLOCK), 1);
    if (!imported.ok) throw new Error(imported.errors.join(' '));
    expect(imported.profile.runtime).toMatchObject({ asset_worker: BLOCK });
    const exported: unknown = JSON.parse(exportAgentProfileJson(imported.profile) ?? '{}');
    expect(exported).toMatchObject({ asset_worker: BLOCK });
  });
});
