import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { DiagnosticCheckItem, DiagnosticsReport } from '@prometheon/contracts';
import type { DiagnosticsApiClient } from '@prometheon/domain';
import { setLocale } from '@prometheon/ui';
import { DiagnosticsPage } from './DiagnosticsPage';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

const GIT_OK: DiagnosticCheckItem = { id: 'git', severity: 'ok', summary: 'Git 2.45.1 is installed.' };
const CLI_OK: DiagnosticCheckItem = { id: 'harness', subject: 'claude', severity: 'ok', summary: 'The `claude` CLI is installed (1.2.3).' };
const PORT_OK: DiagnosticCheckItem = { id: 'port', subject: '8421', severity: 'ok', summary: 'Port 8421 is in use by Prometheon.' };
const DATA_OK: DiagnosticCheckItem = { id: 'data_dir', subject: '/Users/me/prometheon-data', severity: 'ok', summary: 'The data folder can be written.' };

function report(overall: DiagnosticsReport['overall'], swap: Partial<Record<DiagnosticCheckItem['id'], DiagnosticCheckItem>>): DiagnosticsReport {
  const checks = [GIT_OK, CLI_OK, PORT_OK, DATA_OK].map((c) => swap[c.id] ?? c);
  return { overall, checks, remediation_steps: checks.flatMap((c) => (c.remediation == null ? [] : [c.remediation])) };
}

const HEALTHY = report('ok', {});
const CASES: readonly (readonly [string, DiagnosticsReport, string, string | null])[] = [
  ['healthy', HEALTHY, 'git', null],
  ['outdated Git', report('error', { git: { id: 'git', severity: 'error', summary: 'Git 2.30.1 is older than 2.38.0, which Prometheon needs.', remediation: 'Install Git 2.38 or newer.' } }), 'git', 'Install Git 2.38 or newer.'],
  ['signed-out CLI', report('warning', { harness: { id: 'harness', subject: 'codex', severity: 'warning', summary: 'Codex is installed but signed out.', remediation: 'Run codex in a terminal and sign in, then check again.' } }), 'harness', 'Run codex in a terminal and sign in, then check again.'],
  ['port conflict', report('error', { port: { id: 'port', subject: '8421', severity: 'error', summary: 'Port 8421 is used by another program.', remediation: 'Stop the program that uses port 8421.' } }), 'port', 'Stop the program that uses port 8421.'],
];

function fakeClient(first: DiagnosticsReport, rerun: DiagnosticsReport = first): DiagnosticsApiClient & { rerunChecks: ReturnType<typeof vi.fn> } {
  return { getDiagnostics: vi.fn(() => Promise.resolve(first)), rerunChecks: vi.fn(() => Promise.resolve(rerun)) };
}

describe('DiagnosticsPage (1440x900)', () => {
  const writeText = vi.fn((_text: string) => Promise.resolve());
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
    writeText.mockClear();
  });
  afterEach(() => { cleanup(); });

  it.each(CASES)('renders the %s report from its checks', async (_name, shown, id, fix) => {
    render(<DiagnosticsPage client={fakeClient(shown)} />);
    const row = await screen.findByTestId(`diagnostics-check-${id}-0`);
    const check = shown.checks.find((c) => c.id === id);
    expect(row.getAttribute('data-severity')).toBe(check?.severity);
    expect(row.textContent).toContain(check?.summary);
    if (fix !== null) expect(row.textContent).toContain(fix);
    // One severity mark per row: a healthy row has its dot and no badge.
    expect(row.textContent?.includes('OK')).toBe(false);
    const mark = { ok: null, warning: 'Warning', error: 'Needs a fix' }[check?.severity ?? 'ok'];
    if (mark !== null) expect(row.textContent).toContain(mark);
    expect(screen.getByTestId('diagnostics-overall').textContent).toBe({ ok: 'OK', warning: 'Warning', error: 'Needs a fix' }[shown.overall]);
    expect(screen.getByTestId('diagnostics-check-data_dir-0').textContent).toContain(DATA_OK.subject);
    expect(screen.getByTestId('diagnostics-check-port-0').querySelector('.tabular-nums')).not.toBeNull();
    expect(screen.getAllByRole('button').filter((b) => b.textContent === 'Re-run checks')).toHaveLength(1);
    expect(FORBIDDEN_CLASSES.test(screen.getByTestId('page-diagnostics').outerHTML)).toBe(false);
  });

  it('re-runs the checks and copies the JSON report and the data path from the menu', async () => {
    const fixed = report('ok', { git: { ...GIT_OK, summary: 'Git 2.46.0 is installed.' } });
    const client = fakeClient(CASES[1]?.[1] ?? HEALTHY, fixed);
    render(<DiagnosticsPage client={client} />);
    await screen.findByTestId('diagnostics-check-git-0');
    fireEvent.click(screen.getByTestId('diagnostics-rerun'));
    await waitFor(() => { expect(screen.getByTestId('diagnostics-check-git-0').textContent).toContain('2.46.0'); });
    expect(client.rerunChecks).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByTestId('diagnostics-actions'));
    fireEvent.click(screen.getByTestId('diagnostics-copy-json'));
    await waitFor(() => { expect(writeText).toHaveBeenCalledTimes(1); });
    expect(JSON.parse(writeText.mock.calls[0]?.[0] ?? '')).toEqual(fixed);
    fireEvent.click(screen.getByTestId('diagnostics-actions'));
    fireEvent.click(screen.getByTestId('diagnostics-copy-path'));
    await waitFor(() => { expect(writeText).toHaveBeenLastCalledWith(DATA_OK.subject); });
  });

  it('speaks Spanish around the daemon\'s own sentences', async () => {
    setLocale('es');
    try {
      render(<DiagnosticsPage client={fakeClient(report('warning', { port: { ...PORT_OK, severity: 'warning', summary: 'Port 8421 is taken.' } }))} />);
      await screen.findByTestId('diagnostics-check-git-0');
      expect(screen.getByTestId('diagnostics-overall').textContent).toBe('Aviso');
      expect(screen.getByTestId('diagnostics-group-data_dir').textContent).toContain('Carpeta de datos');
      expect(screen.getByTestId('diagnostics-rerun').textContent).toBe('Volver a comprobar');
      expect(screen.getByTestId('diagnostics-check-port-0').textContent).toContain('Port 8421 is taken.');
    } finally {
      setLocale(null);
    }
  });

  it('shows the error and no checks when the report cannot be read', async () => {
    const client: DiagnosticsApiClient = { getDiagnostics: () => Promise.reject(new Error('Invalid DiagnosticSeverity at DiagnosticsReport.overall')), rerunChecks: vi.fn() };
    render(<DiagnosticsPage client={client} />);
    expect((await screen.findByTestId('diagnostics-error')).textContent).toContain('Invalid DiagnosticSeverity');
    expect(screen.queryByTestId('diagnostics-check-git-0')).toBeNull();
  });
});
