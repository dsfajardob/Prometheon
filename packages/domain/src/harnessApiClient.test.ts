import { afterEach, describe, expect, it, vi } from 'vitest';
import type { HarnessOverview, InvocationPreview } from '@prometheon/contracts';
import { createHarnessConfigApiClient } from './harnessApiClient';
import { makeHarnessOverviewsFromDefinitions } from './testing/harnessFixtures';

describe('HarnessConfigApiClient invocation preview', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('posts InvocationPreviewRequest to /api/harnesses/{id}/invocation-preview and parses InvocationPreview', async () => {
    const requests: { url: string; method: string; body: string }[] = [];
    const expected: InvocationPreview = {
      program: 'claude',
      args: ['--print', '--output-format', 'json', '--model', 'claude-opus-4-6', 'Ship it'],
    };

    vi.stubGlobal(
      'fetch',
      (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
        const url =
          typeof input === 'string'
            ? input
            : input instanceof URL
              ? input.href
              : input.url;
        requests.push({
          url,
          method: init?.method ?? 'GET',
          body: typeof init?.body === 'string' ? init.body : '',
        });
        if (url.endsWith('/api/harnesses/ClaudeCode/invocation-preview')) {
          return Promise.resolve(
            new Response(JSON.stringify(expected), { status: 200 }),
          );
        }
        return Promise.resolve(new Response('Not found', { status: 404 }));
      },
    );

    const client = createHarnessConfigApiClient('http://127.0.0.1:4321/');
    const preview = await client.previewHarnessInvocation('ClaudeCode', {
      model: 'claude-opus-4-6',
      effort: 'high',
      system_prompt: 'Be strict.',
      prompt: 'Ship it',
    });

    expect(preview).toEqual(expected);
    expect(requests).toHaveLength(1);
    expect(requests[0]?.method).toBe('POST');
    expect(requests[0]?.url).toBe(
      'http://127.0.0.1:4321/api/harnesses/ClaudeCode/invocation-preview',
    );
    expect(JSON.parse(requests[0]?.body ?? '{}')).toEqual({
      model: 'claude-opus-4-6',
      effort: 'high',
      system_prompt: 'Be strict.',
      prompt: 'Ship it',
    });
  });

  it('lists harnesses via GET /api/harnesses and refreshes via POST /api/harnesses/refresh', async () => {
    const requests: { url: string; method: string }[] = [];
    const expected: HarnessOverview[] = makeHarnessOverviewsFromDefinitions();

    vi.stubGlobal(
      'fetch',
      (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
        const url =
          typeof input === 'string'
            ? input
            : input instanceof URL
              ? input.href
              : input.url;
        const method = init?.method ?? 'GET';
        requests.push({ url, method });
        if (
          (url.endsWith('/api/harnesses') && method === 'GET') ||
          (url.endsWith('/api/harnesses/refresh') && method === 'POST')
        ) {
          return Promise.resolve(
            new Response(JSON.stringify(expected), {
              status: 200,
              headers: { 'Content-Type': 'application/json' },
            }),
          );
        }
        return Promise.resolve(new Response('Not found', { status: 404 }));
      },
    );

    const client = createHarnessConfigApiClient('http://127.0.0.1:4321/');
    const listed = await client.listHarnesses();
    const refreshed = await client.refreshHarnesses();

    expect(listed).toHaveLength(expected.length);
    expect(refreshed).toHaveLength(expected.length);
    expect(refreshed[0]?.descriptor.harness_id).toBe(
      expected[0]?.descriptor.harness_id,
    );
    expect(requests).toEqual([
      { url: 'http://127.0.0.1:4321/api/harnesses', method: 'GET' },
      { url: 'http://127.0.0.1:4321/api/harnesses/refresh', method: 'POST' },
    ]);
  });
});

describe('HarnessConfigApiClient definition updates', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('reads the offers, lists and restores template versions, and refuses a malformed answer', async () => {
    const requests: string[] = [];
    const answers: Record<string, unknown> = {
      'GET /api/definition-updates': {
        flow_templates: [{ id: 'tpl a', installed_version: 1, available_version: 2 }],
        agents: [],
      },
      'GET /api/flow-graph-templates/tpl%20a/versions': [
        { revision: 2, saved_at_utc_ms: 20, summary: 'Shipped version' },
        { revision: 1, saved_at_utc_ms: 10, summary: 'My copy' },
      ],
      'POST /api/flow-graph-templates/tpl%20a/versions/1/restore': {
        version: { revision: 3, saved_at_utc_ms: 30, summary: 'Restored', restored_from: 1 },
        definition: { name: 'A' },
      },
    };
    let malformed = false;
    vi.stubGlobal('fetch', (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
      const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
      const key = `${init?.method ?? 'GET'} ${url.replace('http://127.0.0.1:4321', '')}`;
      requests.push(key);
      const body = malformed ? { flow_templates: [{ id: 'tpl a', installed_version: '1' }], agents: [] } : answers[key];
      return Promise.resolve(body === undefined ? new Response('Not found', { status: 404 }) : new Response(JSON.stringify(body), { status: 200 }));
    });

    const client = createHarnessConfigApiClient('http://127.0.0.1:4321/');
    expect(await client.getDefinitionUpdates()).toEqual(answers['GET /api/definition-updates']);
    const versions = await client.listFlowTemplateVersions('tpl a');
    expect(versions.map((v) => v.revision)).toEqual([2, 1]);
    const restored = await client.restoreFlowTemplateVersion('tpl a', 1);
    expect(restored.version.restored_from).toBe(1);
    expect(requests).toEqual([
      'GET /api/definition-updates',
      'GET /api/flow-graph-templates/tpl%20a/versions',
      'POST /api/flow-graph-templates/tpl%20a/versions/1/restore',
    ]);
    await expect(client.installAgentUpdate('agt/x')).rejects.toThrow();
    expect(requests.at(-1)).toBe('POST /api/agents/agt%2Fx/install-update');
    malformed = true;
    await expect(client.getDefinitionUpdates()).rejects.toThrow(/installed_version/);
  });
});
