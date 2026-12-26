import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { DataOutputRenderer } from './DataOutputRenderer';
import { MarkdownDocumentViewer } from './MarkdownDocumentViewer';
import { parseMermaidFlowchart } from './MermaidDiagramBlock';
import { RunFailureSummary, describeRunFailure } from './RunFailureSummary';
import type { RunFailureFacts } from './RunFailureSummary';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const HASH = 'a'.repeat(64);

describe('typed outputs, documents and failure summaries at 1440x900', () => {
  it('lays contract data out by type, with As JSON and Copy', async () => {
    const writeText = vi.fn((): Promise<void> => Promise.resolve());
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    const json = {
      duration_ms: 2500,
      size_bytes: 2048,
      finished_at: '2026-12-26',
      tags: ['fast', 'clean'],
      rows: [{ name: 'a', score: 1 }, { name: 'b', score: 2 }],
      notes: 'x'.repeat(300),
      docs: 'https://example.com/a',
      bad: 'javascript:alert(1)',
    };
    render(<DataOutputRenderer kind="Data" name="metrics" value={{ Json: json }} check={null} apiBaseUrl="" />);
    expect(screen.getByTestId('data-output-row-duration_ms').textContent).toContain('2.5 s');
    expect(screen.getByTestId('data-output-row-size_bytes').textContent).toContain('2.0 KB');
    expect(screen.getByTestId('data-output-row-finished_at').textContent).toContain('December 26, 2026');
    expect(screen.getByTestId('data-output-row-tags').querySelectorAll('li')).toHaveLength(2);
    expect(screen.getByTestId('data-output-list-table').querySelectorAll('tbody tr')).toHaveLength(2);
    expect(screen.getByTestId('data-output-folded').textContent).toContain('300 characters');
    expect(screen.getByRole('link', { name: 'https://example.com/a' }).getAttribute('rel')).toBe('noreferrer noopener');
    expect(screen.queryByRole('link', { name: /javascript/ })).toBeNull();

    fireEvent.click(screen.getByTestId('data-output-as-json'));
    expect(screen.queryByTestId('data-output-table')).toBeNull();
    expect(screen.getByTestId('output-renderer-data').textContent).toContain('"duration_ms": 2500');
    fireEvent.click(screen.getByTestId('data-output-copy'));
    expect(writeText).toHaveBeenCalledWith(JSON.stringify(json, null, 2));
    await waitFor(() => { expect(screen.getByTestId('data-output-copy').textContent).toBe('Copied'); });
  });

  it('renders headings, lists, tables and CAS images, and blocks scripts, handlers and outside loads', () => {
    const markdown = [
      '# Report',
      '- one',
      '- two',
      '',
      '| Name | Score |',
      '| --- | --- |',
      '| a | 1 |',
      '',
      `![chart](cas:${HASH}) ![remote](https://evil.example/x.png) ![inline](data:image/png;base64,AAAA)`,
      '',
      '<script>alert(1)</script> <img src=x onerror="alert(2)"> [click](javascript:alert(3)) [mail](mailto:a@b.c)',
    ].join('\n');
    const { container } = render(<MarkdownDocumentViewer markdown={markdown} apiBaseUrl="http://127.0.0.1:4310" />);
    expect(container.querySelector('h3')?.textContent).toBe('Report');
    expect(container.querySelectorAll('ul li')).toHaveLength(2);
    expect(container.querySelector('table td')?.textContent).toBe('a');
    const images = container.querySelectorAll('img');
    expect(images).toHaveLength(1);
    expect(images[0]?.getAttribute('src')).toBe(`http://127.0.0.1:4310/api/assets/${HASH}`);
    const blocked = screen.getAllByTestId('markdown-blocked-image').map((node) => node.textContent);
    expect(blocked).toEqual(['Image not loaded: https://evil.example/x.png', 'Image not loaded: data:image/png;base64,AAAA']);
    expect(container.querySelector('script')).toBeNull();
    expect(container.innerHTML).not.toMatch(/onerror|alert\(1\)|href="javascript/);
    expect(container.textContent).toContain('click (javascript:alert(3))');
    expect(screen.getByRole('link', { name: 'mail' }).getAttribute('href')).toBe('mailto:a@b.c');
  });

  it('draws valid Mermaid flowcharts and shows other diagrams as source with the reason', () => {
    const valid = parseMermaidFlowchart('flowchart LR\n  A[Plan] -->|ok| B(Build)\n  B --> C\n  C --> A');
    expect(valid).toEqual({
      ok: true,
      chart: {
        direction: 'LR',
        nodes: [{ id: 'A', label: 'Plan' }, { id: 'B', label: 'Build' }, { id: 'C', label: 'C' }],
        edges: [{ from: 'A', to: 'B', label: 'ok' }, { from: 'B', to: 'C', label: null }, { from: 'C', to: 'A', label: null }],
      },
    });
    expect(parseMermaidFlowchart('sequenceDiagram\nA->>B: hi')).toEqual({ ok: false, reason: "This kind of diagram isn't drawn here: sequenceDiagram" });
    expect(parseMermaidFlowchart('graph TD\nA -.-> B')).toEqual({ ok: false, reason: "This line isn't understood: A -.-> B" });
    expect(parseMermaidFlowchart('graph RL\nA --> B')).toEqual({ ok: false, reason: "This direction isn't drawn here: RL" });

    render(<MarkdownDocumentViewer markdown={'```mermaid\ngraph TD\nA[Start] --> B\n```\n\n```mermaid\npie\n"a": 1\n```'} />);
    expect(screen.getByTestId('mermaid-diagram').querySelectorAll('[data-testid="mermaid-edge"]')).toHaveLength(1);
    expect(screen.getByTestId('mermaid-node-A').textContent).toBe('Start');
    expect(screen.getByTestId('mermaid-raw').textContent).toContain("This kind of diagram isn't drawn here: pie");
    expect(screen.getByTestId('mermaid-raw').querySelector('pre')?.textContent).toBe('pie\n"a": 1');
  });

  it('says in one sentence what failed, what the app did and what to do', () => {
    const base: RunFailureFacts = { status: 'Failed', error: null, breakReason: null, quotaStatus: 'Healthy' };
    const now = 1_000_000;
    const cases: readonly (readonly [RunFailureFacts, string | null])[] = [
      [{ ...base, status: 'Succeeded' }, null],
      [{ ...base, status: 'RolledBack', quotaStatus: { Exhausted: { provider: 'cli-a', reset_unix_ms: now + 2 * 3_600_000 } } },
        'cli-a reached its usage limit, so Prometheon rolled this step back to its last saved round; run it again after it resets in 2 hours.'],
      [{ ...base, breakReason: 'TimeoutReached' }, "This step ran past its time limit, so Prometheon stopped this step; give it more time in the step's limits or run it again."],
      [{ ...base, error: 'The CLI exited with status 2.' }, 'The CLI exited with status 2, so Prometheon stopped this step; read the log below, fix the cause and run it again.'],
      [{ ...base, errorClass: 'model_not_found' }, 'The CLI does not know the chosen model, so Prometheon stopped this step; pick another model for this agent and run it again.'],
      [{ ...base, error: 'boom' }, 'This step failed, so Prometheon stopped this step; the log below shows why.'],
    ];
    for (const [facts, expected] of cases) {
      expect(describeRunFailure(facts, now)).toBe(expected);
    }
    render(<RunFailureSummary {...base} error="The CLI exited with status 2." />);
    expect(screen.getByTestId('run-failure-summary').textContent).toContain('exited with status 2');
  });
});
