import { afterEach, describe, expect, it, vi } from 'vitest';
import type { DiagnosticsReport } from '@prometheon/contracts';
import { createDiagnosticsApiClient, parseDiagnosticsReport } from './diagnosticsApiClient';

const REPORT: DiagnosticsReport = {
  overall: 'error',
  checks: [
    { id: 'git', severity: 'error', summary: 'Git 2.30.1 is older than 2.38.0, which Prometheon needs.', remediation: 'Install Git 2.38 or newer.' },
    { id: 'data_dir', subject: '/data', severity: 'ok', summary: 'The data folder can be written.' },
  ],
  remediation_steps: ['Install Git 2.38 or newer.'],
};

function reply(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
}

describe('diagnosticsApiClient', () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it.each([
    ['an unknown severity', { ...REPORT, overall: 'fine' }],
    ['an unknown check id', { ...REPORT, checks: [{ id: 'disk', severity: 'ok', summary: 'x' }] }],
    ['a check without a summary', { ...REPORT, checks: [{ id: 'git', severity: 'ok' }] }],
    ['no checks list', { overall: 'ok', remediation_steps: [] }],
  ])('refuses a report with %s instead of making checks up', (_name, raw) => {
    expect(() => parseDiagnosticsReport(raw)).toThrow();
  });

  it('reads GET /api/diagnostics, and re-runs by refreshing the CLIs first', async () => {
    const fetchMock = vi.fn((url: string, _init: RequestInit) => Promise.resolve(url.endsWith('/refresh') ? reply([]) : reply(REPORT)));
    vi.stubGlobal('fetch', fetchMock);
    const client = createDiagnosticsApiClient('http://127.0.0.1:9/');
    const read = await client.getDiagnostics();
    expect(read.checks[1]).toEqual({ ...REPORT.checks[1], remediation: null });
    await client.rerunChecks();
    expect(fetchMock.mock.calls.map((call) => [call[0], call[1]])).toEqual([
      ['http://127.0.0.1:9/api/diagnostics', { method: 'GET' }],
      ['http://127.0.0.1:9/api/harnesses/refresh', { method: 'POST' }],
      ['http://127.0.0.1:9/api/diagnostics', { method: 'GET' }],
    ]);
  });

  it('fails when the daemon answers an error', async () => {
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(reply({ error: 'boom' }, 500))));
    await expect(createDiagnosticsApiClient('http://x').getDiagnostics()).rejects.toThrow();
  });
});
