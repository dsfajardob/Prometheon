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
