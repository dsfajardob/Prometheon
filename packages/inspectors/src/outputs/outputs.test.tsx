import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { setLocale } from '@prometheon/ui';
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

  it('prints a unit only when the key states it, and reads small date numbers as seconds', () => {
    const json = { duration: 90, cost: 3, size: 12, started_at: 1766700000, created_at_utc_ms: 1766700000000 };
    render(<DataOutputRenderer kind="Data" name="metrics" value={{ Json: json }} check={null} apiBaseUrl="" />);
    expect(screen.getByTestId('data-output-row-duration').textContent).toBe('durationnumber90');
    expect(screen.getByTestId('data-output-row-cost').textContent).toBe('costnumber3');
    expect(screen.getByTestId('data-output-row-size').textContent).toBe('sizenumber12');
    const seconds = screen.getByTestId('data-output-row-started_at').textContent;
    expect(seconds).toContain('2025');
    expect(seconds).toBe(screen.getByTestId('data-output-row-created_at_utc_ms').textContent?.replace('created_at_utc_ms', 'started_at'));
  });

  it('writes the data viewer chrome, numbers and dates in Spanish and keeps keys and text as written (LANGUAGE-08)', () => {
    setLocale('es');
    try {
      const json = { duration_ms: 2500, total_tokens: 1234567, finished_at: '2026-12-26', ok: true, note: 'Ship it', empty: [] };
      render(<DataOutputRenderer kind="Data" name="metrics" value={{ Json: json }} check={null} apiBaseUrl="" />);
      const row = (key: string): string => screen.getByTestId(`data-output-row-${key}`).textContent ?? '';
      const cases: readonly (readonly [string, string])[] = [
        [row('duration_ms'), 'duration_msnúmero2,5 s'],
        [row('total_tokens'), 'total_tokensnúmero1.234.567 tokens'],
        [row('finished_at'), 'finished_attexto26 de diciembre de 2026'],
        [row('ok'), 'oksí / noSí'],
        [row('note'), 'notetextoShip it'],
        [row('empty'), 'emptylistalista vacía'],
        [screen.getByTestId('data-output-copy').textContent ?? '', 'Copiar'],
        [screen.getByTestId('data-output-as-json').textContent ?? '', 'Como JSON'],
      ];
      for (const [written, expected] of cases) expect(written).toBe(expected);
    } finally {
      setLocale(null);
    }
  });

  it('a refused clipboard leaves Copy as it was', async () => {
    const writeText = vi.fn((): Promise<void> => Promise.reject(new Error('denied')));
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    render(<DataOutputRenderer kind="Data" name="metrics" value={{ Json: { a: 1 } }} check={null} apiBaseUrl="" />);
    fireEvent.click(screen.getByTestId('data-output-copy'));
    await waitFor(() => { expect(writeText).toHaveBeenCalled(); });
    expect(screen.getByTestId('data-output-copy').textContent).toBe('Copy');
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
    expect(container.querySelector('[onerror]')).toBeNull();
    expect(container.querySelector('a[href^="javascript"]')).toBeNull();
    expect(container.textContent).toContain('<script>alert(1)</script>');
    expect(container.textContent).toContain('click (javascript:alert(3))');
    expect(screen.getByRole('link', { name: 'mail' }).getAttribute('href')).toBe('mailto:a@b.c');
  });

  it('keeps angle-bracket text in prose as written', () => {
    const { container } = render(<MarkdownDocumentViewer markdown={'The function returns Vec<String> and takes Option<T>.\n\n- Result<u8, Error>\n\n| Map<K, V> |\n| --- |\n| <main> |'} />);
    expect(container.querySelector('p')?.textContent).toBe('The function returns Vec<String> and takes Option<T>.');
    expect(container.querySelector('li')?.textContent).toBe('Result<u8, Error>');
    expect(container.querySelector('th')?.textContent).toBe('Map<K, V>');
    expect(container.querySelector('td')?.textContent).toBe('<main>');
    expect(container.querySelector('main')).toBeNull();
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

  it('reads decision nodes and edge labels, keeps a ; inside a label, and gives each diagram its own arrow (browser check 6)', () => {
    expect(parseMermaidFlowchart('graph TD\nA[Start] --> B{Jump?}; B -->|yes; now| C[Go]')).toEqual({
      ok: true,
      chart: {
        direction: 'TD',
        nodes: [{ id: 'A', label: 'Start' }, { id: 'B', label: 'Jump?', decision: true }, { id: 'C', label: 'Go' }],
        edges: [{ from: 'A', to: 'B', label: null }, { from: 'B', to: 'C', label: 'yes; now' }],
      },
    });
    render(<MarkdownDocumentViewer markdown={'```mermaid\ngraph TD\nA --> B{Ok?}\n```\n\n```mermaid\ngraph LR\nC --> D\n```'} />);
    const diagrams = screen.getAllByTestId('mermaid-diagram');
    const ids = diagrams.map((svg) => svg.querySelector('marker')?.id);
    expect(new Set(ids).size).toBe(2);
    expect(diagrams[0]?.querySelector('line')?.getAttribute('marker-end')).toBe(`url(#${ids[0] ?? ''})`);
    expect(screen.getByTestId('mermaid-node-B').querySelector('polygon')).not.toBeNull();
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
