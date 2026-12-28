import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { DiagnosticCheckItem, DiagnosticsReport } from '@prometheon/contracts';
import type { DiagnosticsApiClient } from '@prometheon/domain';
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

  it('shows the error and no checks when the report cannot be read', async () => {
    const client: DiagnosticsApiClient = { getDiagnostics: () => Promise.reject(new Error('Invalid DiagnosticSeverity at DiagnosticsReport.overall')), rerunChecks: vi.fn() };
    render(<DiagnosticsPage client={client} />);
    expect((await screen.findByTestId('diagnostics-error')).textContent).toContain('Invalid DiagnosticSeverity');
    expect(screen.queryByTestId('diagnostics-check-git-0')).toBeNull();
  });

  it('lists installed plugins and language packs without altering overall status or exposing paths', async () => {
    const withExtensions: DiagnosticsReport = {
      ...HEALTHY,
      extensions: {
        plugins: [
          {
            plugin_id: 'prompt-lab',
            name: 'Prompt Lab',
            version: '1.2.0',
            author: 'Ada',
            source: 'LocalFolder',
            state: 'on',
            app_enabled: true,
            projects_enabled: 2,
            requested_grants: ['runs.start', 'records.read'],
            granted: ['runs.start'],
            projects_with_own_grants: 1,
          },
          {
            plugin_id: 'notes',
            name: 'Notes',
            version: '0.3.0',
            author: null,
            source: 'GitHub',
            state: 'incompatible',
            app_enabled: false,
            projects_enabled: 0,
            requested_grants: [],
            granted: [],
            projects_with_own_grants: 0,
          },
        ],
        language_packs: [
          {
            language: 'es',
            name: 'Español',
            version: '1.0.0',
            author: 'Translator',
            compatibility: { status: 'compatible' },
            translated: 420,
            english_keys: 500,
            active: true,
          },
          {
            language: 'fr',
            name: 'Français',
            version: '0.8.0',
            author: 'Jean',
            compatibility: { status: 'needs_newer_core', core: '0.1.0', min: '0.5.0' },
            translated: 100,
            english_keys: 500,
            active: false,
          },
        ],
      },
    };
    render(<DiagnosticsPage client={fakeClient(withExtensions)} />);
    const promptLab = await screen.findByTestId('diagnostics-plugin-prompt-lab');
    expect(promptLab.textContent).toContain('Prompt Lab');
    expect(promptLab.textContent).toContain('1.2.0');
    expect(promptLab.textContent).toContain('Ada');
    expect(promptLab.textContent).toContain('Local folder');
    expect(promptLab.textContent).toContain('On for app');
    expect(promptLab.textContent).toContain('On in 2 projects');
    expect(promptLab.textContent).toContain('runs.start, records.read');
    expect(promptLab.textContent).toContain('Granted for app: runs.start');
    expect(promptLab.textContent).toContain('1 project with own grant answers');

    const notes = screen.getByTestId('diagnostics-plugin-notes');
    expect(notes.textContent).toContain('No stated author');
    expect(notes.textContent).toContain('Git repository');
    expect(notes.textContent).toContain('Incompatible');

    const es = screen.getByTestId('diagnostics-language-es');
    expect(es.textContent).toContain('Español');
    expect(es.textContent).toContain('es');
    expect(es.textContent).toContain('420 of 500 keys translated');
    expect(es.textContent).toContain('Active');

    const fr = screen.getByTestId('diagnostics-language-fr');
    expect(fr.textContent).toContain('Needs Prometheon 0.5.0');
    expect(fr.textContent).not.toContain('Active');

    // Overall stays OK despite an incompatible plugin and language pack.
    expect(screen.getByTestId('diagnostics-overall').textContent).toBe('OK');
    expect(FORBIDDEN_CLASSES.test(screen.getByTestId('page-diagnostics').outerHTML)).toBe(false);
  });

  it('shows empty states when no plugins or language packs are installed', async () => {
    const empty: DiagnosticsReport = {
      ...HEALTHY,
      extensions: { plugins: [], language_packs: [] },
    };
    render(<DiagnosticsPage client={fakeClient(empty)} />);
    expect((await screen.findByTestId('diagnostics-plugins-empty')).textContent).toContain('No plugins installed.');
    expect(screen.getByTestId('diagnostics-languages-empty').textContent).toContain('No language packs installed.');
  });
});
