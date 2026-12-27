import { afterEach, describe, expect, it, vi } from 'vitest';
import { createPromptPartsClient } from './promptPartsClient';

afterEach(() => {
  vi.unstubAllGlobals();
});

// `GET /api/runs/{id}/prompt-parts` as the daemon writes it: an array, with `item` and
// `tokenizer` left out when they are none (serde `skip_serializing_if`).
const RUN_ANSWER = JSON.stringify([
  {
    invocation_id: 'inv_a', recorded: true, total_tokens: 12,
    parts: [
      { section: 'system', origin: 'AgentSystem', category: 'agent', item: 'Porter', tokens: 4, method: 'estimated' },
      { section: 'main', origin: 'MainTemplate', category: 'flow', tokens: 2, method: 'estimated' },
      { section: 'main', origin: 'HandedInput', category: 'handoff', item: 'brief', tokens: 6, method: 'estimated' },
    ],
    shares: [
      { category: 'handoff', item: 'brief', tokens: 6, parts: 1, percent: 50.0, estimated: true },
      { category: 'agent', item: 'Porter', tokens: 4, parts: 1, percent: 33.333333333333336, estimated: true },
      { category: 'flow', tokens: 2, parts: 1, percent: 16.666666666666668, estimated: true },
    ],
  },
  {
    invocation_id: 'inv_b', recorded: true, total_tokens: 3, tokenizer: 'words',
    parts: [{ section: 'main', origin: 'PluginSkill', category: 'plugin_skill', item: 'notes-kit', tokens: 3, method: 'counted' }],
    shares: [{ category: 'plugin_skill', item: 'notes-kit', tokens: 3, parts: 1, percent: 100.0, estimated: false }],
  },
]);

describe('PromptPartsClient.runParts', () => {
  it('reads the run route\'s array of invocations in the order they ran', async () => {
    const asked: string[] = [];
    vi.stubGlobal('fetch', (url: string): Promise<Response> => {
      asked.push(url);
      return Promise.resolve(new Response(RUN_ANSWER, { status: 200 }));
    });
    const runs = await createPromptPartsClient('http://127.0.0.1:9').runParts('run_1', 'node a');
    expect(asked).toEqual(['http://127.0.0.1:9/api/runs/run_1/prompt-parts?node_id=node%20a']);
    expect(runs.map((r) => [r.invocation_id, r.total_tokens, r.tokenizer])).toEqual([['inv_a', 12, null], ['inv_b', 3, 'words']]);
    expect(runs[0]?.parts.map((p) => [p.origin, p.item])).toEqual([['AgentSystem', 'Porter'], ['MainTemplate', null], ['HandedInput', 'brief']]);
    expect(runs[1]?.shares[0]?.estimated).toBe(false);
  });
});
