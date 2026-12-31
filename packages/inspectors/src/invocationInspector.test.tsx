import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { SECRET_REMOVED_MARK, createDefaultPortsForKind, holdsSecretMark } from '@prometheon/contracts';
import type { FlowNode, InspectableBlobRef, InvocationDetailResponse, InvocationRecord, NodeKind } from '@prometheon/contracts';
import { loadInvocationInspectorDrawer } from './index';
import { InvocationInspectorDrawer } from './InvocationInspectorDrawer';
import type { LiveActivityView } from './LiveActivitySection';
import { NodeInspectorDrawer } from './NodeInspectorDrawer';

afterEach(() => { cleanup(); vi.restoreAllMocks(); });

const API_BASE = 'http://127.0.0.1:4310';

const makeBlob = (hash: string, size: number, truncated = true, path = `/api/blobs/${hash}`): InspectableBlobRef => ({
  blake3_hash: hash, size_bytes: size, mime: 'text/plain', truncated, download_url: path,
});

function makeDetail(over: Partial<InvocationDetailResponse> = {}): InvocationDetailResponse {
  return {
    id: 'inv_1', run_id: 'run_1', node_id: 'node_dev', agent_id: 'agt_dev',
    iteration: 2, is_demo: false, succeeded: true, started_at_utc_ms: 1_700_000_000_000,
    duration_ms: 1_250, input_tokens: 1_200, output_tokens: 450, cost_usd: 0.024, incomplete_metrics: false,
    kind: 'work', card_short_id: 'C-1', harness_id: 'ClaudeCode', model: 'claude-sonnet-4-6', effort: 'high',
    agent_definition_snapshot: {
      agent_id: 'agt_dev', name: 'Frontend Dev', role: 'Builds UI', harness_id: 'ClaudeCode',
      model: 'claude-sonnet-4-6', effort: 'high', system_prompt: 'Build cleanly.', main_prompt: 'Implement drawer.',
      output_contract: { kind: 'code', check_command: null },
    },
    session_agent_names: { agt_dev: 'Frontend Dev', agt_arch: 'Architect', agt_be: 'Backend Dev' },
    prompt_parts: [
      { section: 'system', origin: 'AgentSystem', source: 'agt_dev', content: 'Write clean TypeScript.', size_bytes: 23 },
      { section: 'main', origin: 'HandoffBrief', source: 'agt_arch', content: 'Follow DESIGN.md tokens.', size_bytes: 24 },
      { section: 'main', origin: 'PeerQuestion', source: 'agt_be', content: 'Does the route accept blob hashes?', size_bytes: 34 },
      { section: 'main', origin: 'ArtDirection', source: null, content: 'Flat shading.', size_bytes: 13 },
    ],
    tool_calls: [{
      id: 'tc_1', invocation_id: 'inv_1', seq: 1, tool: 'ask_agent',
      args_json: '{"agent_id":"agt_arch","question":"Use REST?"}', result_preview: 'Yes, use GET /api/invocations/{id}.',
      is_error: false, started_at_utc_ms: 1_700_000_000_100, duration_ms: 420, consult_invocation_id: 'inv_consult_1',
    }],
    consultation_messages: [{
      id: 'msg_1', conversation_id: 'talk_1', thread_id: 'conv_1', sender: 'agt_dev', recipient: 'agt_arch',
      kind: 'question', content: 'Use REST?', invocation_id: 'inv_1', created_at_utc_ms: 1_700_000_000_200,
    }],
    reasoning_text: 'Checked contract parity and strict TS types.',
    output_text: 'Implemented InvocationInspectorDrawer.',
    output_validation: [
      { expected_kind: 'Code', delivered_kind: 'Code', passed: false, attempt: 1, errors: [{ severity: 'error', path: 'src/drawer.tsx', message: 'Missing export' }] },
      { expected_kind: 'Code', delivered_kind: 'Code', passed: true, attempt: 2, errors: [] },
    ],
    log_blob: makeBlob('h_log', 12_400, false, '/api/assets/h_log'),
    artifacts: [{
      id: 'art_1', session_id: 'ses_1', turn_id: 'trn_1', invocation_id: 'inv_1', producer: 'agt_dev', iteration: 2,
      name: 'changes.diff', relative_path: 'artifacts/changes.diff', type: 'code_diff', mime: 'text/x-diff',
      blake3_hash: 'h_diff', size_bytes: 2_048, created_at_utc_ms: 1_700_000_001_000,
    }],
    ...over,
  };
}

describe('InvocationInspectorDrawer (1440x900 desktop baseline)', () => {
  it('renders inside DrawerShell with immutable snapshot, origin-labeled prompt parts, reasoning, validation, CAS links, and zero DESIGN.md violations', async () => {
    expect([window.innerWidth, window.innerHeight]).toEqual([1440, 900]);
    expect((await loadInvocationInspectorDrawer()).default).toBe(InvocationInspectorDrawer);

    render(<InvocationInspectorDrawer detail={makeDetail()} apiBaseUrl={API_BASE} onClose={vi.fn()} />);
    const drawer = screen.getByTestId('invocation-inspector-drawer');

    for (const [id, text] of [
      ['invocation-snapshot-cli', 'ClaudeCode'], ['invocation-snapshot-model', 'claude-sonnet-4-6'],
      ['invocation-snapshot-effort', 'high'], ['invocation-card-badge', 'C-1'], ['invocation-iteration', 'Iteration 2'],
      ['invocation-prompt-system-0-origin', 'Agent'], ['invocation-prompt-main-0-origin', 'Handoff'],
      ['invocation-prompt-main-0-source', 'Brief from Architect'], ['invocation-prompt-main-1-origin', 'Handoff'],
      ['invocation-prompt-main-1-source', 'Question from Backend Dev'], ['invocation-prompt-main-2-origin', 'Project'],
    ] as const) {
      expect(screen.getByTestId(id).textContent).toBe(text);
    }

    expect(screen.getByTestId('invocation-reasoning-text').textContent).toContain('Checked contract parity');
    expect(screen.getByTestId('invocation-output-text').textContent).toContain('Implemented InvocationInspectorDrawer.');
    expect(screen.getByTestId('output-validation-0').textContent).toContain('src/drawer.tsx: Missing export');
    expect(screen.getByTestId('output-validation-1').textContent).toContain('Passed');
    expect(screen.getByTestId('invocation-log-blob-download').getAttribute('href')).toBe(`${API_BASE}/api/assets/h_log`);
    expect(screen.getByTestId('invocation-artifact-download-art_1').getAttribute('href')).toBe(`${API_BASE}/api/assets/h_diff`);

    const classes = [...drawer.querySelectorAll('[class]')].map((el) => el.getAttribute('class') ?? '').join(' ');
    expect(classes).not.toMatch(/(bg|text|border|ring|from|to|via)-(zinc|slate|gray|neutral|black|white)|#[0-9a-fA-F]{3,8}|\bdark:|transition-all/);
    expect(screen.queryByTestId('invocation-secret-removed-notice')).toBeNull();
  });

  it('jumps to a linked consult invocation when clicking a tool call and exposes the launcher on NodeInspectorDrawer', () => {
    const onInspectInvocation = vi.fn();
    render(<InvocationInspectorDrawer detail={makeDetail()} apiBaseUrl={API_BASE} onInspectInvocation={onInspectInvocation} onClose={vi.fn()} />);

    expect(screen.getByTestId('consultation-msg-msg_1').textContent).toContain('Frontend Dev → Architect');
    fireEvent.click(screen.getByTestId('tool-call-consult-tc_1'));
    expect(onInspectInvocation).toHaveBeenCalledWith('inv_consult_1');

    cleanup();
    const kind: NodeKind = { Agent: { agent_id: 'agt_dev', output_globs: [] } };
    const ports = createDefaultPortsForKind(kind);
    const node: FlowNode = { id: 'node_dev', label: 'Frontend Dev', position: { x: 0, y: 0 }, kind, inputs: ports.inputs, outputs: ports.outputs };
    const inv: InvocationRecord = {
      id: 'inv_42', run_id: 'run_1', node_id: 'node_dev', agent_id: 'agt_dev', iteration: 1,
      is_demo: false, succeeded: true, started_at_utc_ms: 1_000, duration_ms: 500, input_tokens: 10, output_tokens: 5, incomplete_metrics: false,
    };
    render(<NodeInspectorDrawer node={node} runtime={undefined} logs={[]} apiBaseUrl={API_BASE} invocation={inv} onInspectInvocation={onInspectInvocation} onClose={vi.fn()} />);
    fireEvent.click(screen.getByTestId('node-inspector-open-invocation'));
    expect(onInspectInvocation).toHaveBeenCalledWith('inv_42');
  });

  it('draws one quiet Open session link in the header only when the host gives the way there (the Watch wall)', () => {
    const onOpenSession = vi.fn();
    render(<InvocationInspectorDrawer detail={makeDetail()} apiBaseUrl={API_BASE} onOpenSession={onOpenSession} onClose={vi.fn()} />);
    // One link (`getByTestId` throws on two), in the drawer's own header.
    const link = screen.getByTestId('invocation-open-session');
    expect(link.textContent).toBe('Open session');
    expect(link.closest('[data-testid="invocation-inspector-drawer"]')).not.toBeNull();
    fireEvent.click(link);
    expect(onOpenSession).toHaveBeenCalledTimes(1);
    cleanup();
    // Opened from its session: no way to the session it is already in.
    render(<InvocationInspectorDrawer detail={makeDetail()} apiBaseUrl={API_BASE} onClose={vi.fn()} />);
    expect(screen.queryByTestId('invocation-open-session')).toBeNull();
  });

  it('calls a run that asked "Asked a question" in a calm badge, never failed, cancelled or stopped', () => {
    const cut = makeDetail({ succeeded: false, incomplete_metrics: true, error_class: 'cancelled', error_message: 'Cancelled', output_validation: [] });
    render(<InvocationInspectorDrawer detail={cut} asked apiBaseUrl={API_BASE} onClose={vi.fn()} />);
    const badge = screen.getByTestId('invocation-status-badge');
    expect(badge.textContent).toBe('Asked a question');
    expect(badge.className).not.toMatch(/status-error|destructive/);
    expect(screen.queryByTestId('invocation-error-banner')).toBeNull();
    expect(screen.getByTestId('invocation-inspector-drawer').textContent).not.toMatch(/Failed|Cancelled|Stopped/);
    expect(screen.getByTestId('invocation-incomplete-badge').getAttribute('title')).not.toMatch(/Stopped/);
    cleanup();
    render(<InvocationInspectorDrawer detail={cut} apiBaseUrl={API_BASE} onClose={vi.fn()} />);
    expect(screen.getByTestId('invocation-status-badge').textContent).toBe('Failed');
    expect(screen.getByTestId('invocation-error-banner').textContent).toContain('Cancelled');
  });

  it('lists the agent\'s tries in the step, newest first, each opening its own run, with the step\'s totals of all tries (FINDINGS #21)', () => {
    const tries = [
      { invocationId: 'inv_ask', outcome: 'stopped', durationMs: 3_120, tokens: 2_688 },
      { invocationId: 'inv_1', outcome: 'succeeded', durationMs: 4_238, tokens: 3_043 },
    ] as const;
    const onInspect = vi.fn();
    const context = { stepName: 'Execute', tries, stepTotals: { durationMs: 17_000, tokens: 5_731 } };
    render(<InvocationInspectorDrawer detail={makeDetail({ duration_ms: 4_238, input_tokens: 2_724, output_tokens: 319 })} context={context} onInspectInvocation={onInspect} apiBaseUrl={API_BASE} onClose={vi.fn()} />);

    const section = screen.getByTestId('invocation-tries');
    expect(section.textContent).toContain('Tries in this step');
    expect(screen.getByTestId('invocation-tries-totals').textContent).toBe('All tries: 17.0s · 5,731 tokens');
    const rows = section.querySelectorAll('li');
    // Newest first, in "Try n of m" words; the open one is marked and is not a button.
    expect([...rows].map((li) => li.getAttribute('data-testid'))).toEqual(['invocation-try-2', 'invocation-try-1']);
    expect(screen.getByTestId('invocation-try-2').textContent).toContain('Try 2 of 2');
    expect(screen.getByTestId('invocation-try-2').getAttribute('data-open')).toBe('true');
    expect(screen.getByTestId('invocation-try-2').querySelector('[aria-current="true"]')).not.toBeNull();
    // Seen in a look that inverts a chosen row: the row's parts set no colour of their own, so its text stays readable.
    const openRow = screen.getByTestId('invocation-try-2').querySelector('[aria-current="true"]');
    expect(Array.from(openRow?.querySelectorAll('span') ?? []).filter((el) => /\btext-(foreground|muted-foreground)\b/.test(el.className))).toEqual([]);
    expect(screen.getByTestId('invocation-try-2').querySelector('button')).toBeNull();
    expect(screen.getByTestId('invocation-try-1').textContent).toContain('Try 1 of 2');
    expect(screen.getByTestId('invocation-try-1').textContent).toContain('3.1s · 2,688 tokens');
    // The first try is reachable: it opens its own run.
    fireEvent.click(screen.getByTestId('invocation-try-open-1'));
    expect(onInspect).toHaveBeenCalledWith('inv_ask');
    // The header keeps saying this try's own figures.
    expect(screen.getByTestId('invocation-header-duration').textContent).toBe('4.2s');
    expect(screen.getByTestId('invocation-header-tokens').textContent).toBe('3,043 tokens');
    cleanup();

    // Opened on the try that asked: it says so, never "Ended early"; one run alone lists no tries.
    const askDetail = makeDetail({ id: 'inv_ask', succeeded: false, error_class: 'cancelled', output_validation: [] });
    render(<InvocationInspectorDrawer detail={askDetail} asked context={context} onInspectInvocation={onInspect} apiBaseUrl={API_BASE} onClose={vi.fn()} />);
    expect(screen.getByTestId('invocation-try-1').textContent).toContain('Asked a question');
    expect(screen.getByTestId('invocation-try-1').textContent).not.toContain('Ended early');
    cleanup();
    render(<InvocationInspectorDrawer detail={makeDetail()} context={{ tries: [tries[1]] }} apiBaseUrl={API_BASE} onClose={vi.fn()} />);
    expect(screen.queryByTestId('invocation-tries')).toBeNull();
  });

  it('shows inline >64 KB truncation notices with byte sizes, one-click full preview expansion, and download links', async () => {
    const onLoadBlobText = vi.fn((blob: InspectableBlobRef): Promise<string> => Promise.resolve(`FULL CONTENT FOR ${blob.blake3_hash}`));
    const oversized = makeDetail({
      prompt_parts: [{ section: 'main', origin: 'HandoffBrief', source: 'agt_arch', content: 'Truncated preview...', truncated: true, size_bytes: 71_680, blob_hash: 'h_part' }],
      prompt_blob: makeBlob('h_prompt', 92_160),
      reasoning_blob: makeBlob('h_reason', 67_584),
      output_blob: makeBlob('h_out', 73_728),
      log_blob: makeBlob('h_log_big', 122_880),
      tool_calls: [{
        id: 'tc_big', invocation_id: 'inv_1', seq: 1, tool: 'state_get', args_json: '{}', result_preview: 'Partial result...',
        is_error: false, started_at_utc_ms: 1_700_000_000_100, duration_ms: 50, result_blob: makeBlob('h_res_big', 81_920),
      }],
    });

    render(<InvocationInspectorDrawer detail={oversized} apiBaseUrl={API_BASE} onLoadBlobText={onLoadBlobText} onClose={vi.fn()} />);

    for (const c of [
      { id: 'invocation-prompt-main-0-truncation', size: '70.0 KB', url: `${API_BASE}/api/assets/h_part` },
      { id: 'invocation-prompt-blob', size: '90.0 KB', url: `${API_BASE}/api/blobs/h_prompt` },
      { id: 'invocation-reasoning-blob', size: '66.0 KB', url: `${API_BASE}/api/blobs/h_reason` },
      { id: 'invocation-output-blob', size: '72.0 KB', url: `${API_BASE}/api/blobs/h_out` },
      { id: 'tool-call-result-blob-tc_big', size: '80.0 KB', url: `${API_BASE}/api/blobs/h_res_big` },
    ] as const) {
      const notice = screen.getByTestId(c.id);
      expect(notice.textContent).toContain('truncated above 64 KB');
      expect(notice.textContent).toContain(c.size);
      const link = screen.getByTestId(`${c.id}-download`);
      expect(link.getAttribute('href')).toBe(c.url);
      expect(link.hasAttribute('download')).toBe(true);
    }
    // The log is a section of its own: its size beside its name, its download always at hand.
    expect(screen.getByTestId('invocation-log-toggle').textContent).toContain('120 KB');
    expect(screen.getByTestId('invocation-log-blob-download').getAttribute('href')).toBe(`${API_BASE}/api/blobs/h_log_big`);

    fireEvent.click(screen.getByTestId('invocation-prompt-blob-preview-btn'));
    await waitFor(() => {
      expect(screen.getByTestId('invocation-prompt-blob-preview').textContent).toBe('FULL CONTENT FOR h_prompt');
    });
    expect(onLoadBlobText).toHaveBeenCalledWith(oversized.prompt_blob);
  });

  it('exports SECRET_REMOVED_MARK and holdsSecretMark from @prometheon/contracts', () => {
    expect(SECRET_REMOVED_MARK).toBe('[secret removed]');
    expect(holdsSecretMark(null)).toBe(false);
    expect(holdsSecretMark(undefined)).toBe(false);
    expect(holdsSecretMark('Plain output without marker.')).toBe(false);
    expect(holdsSecretMark(`Header held ${SECRET_REMOVED_MARK} in run log.`)).toBe(true);
  });

  it.each([
    [
      'prompt part',
      (): Partial<InvocationDetailResponse> => ({
        prompt_parts: [{ section: 'main', origin: 'HandoffBrief', source: 'agt_arch', content: `Brief with ${SECRET_REMOVED_MARK} inside.`, size_bytes: 38 }],
      }),
      `Brief with ${SECRET_REMOVED_MARK} inside.`,
    ],
    [
      'composed prompt fallback',
      (): Partial<InvocationDetailResponse> => ({
        prompt_parts: [],
        prompt: {
          system_parts: [{ origin: 'AgentSystem', content: `System note ${SECRET_REMOVED_MARK}` }],
          main_parts: [],
        },
      }),
      `System note ${SECRET_REMOVED_MARK}`,
    ],
    [
      'reasoning',
      (): Partial<InvocationDetailResponse> => ({
        reasoning_text: `Checked config value ${SECRET_REMOVED_MARK} and continued.`,
      }),
      `Checked config value ${SECRET_REMOVED_MARK} and continued.`,
    ],
    [
      'answer / final text',
      (): Partial<InvocationDetailResponse> => ({
        output_text: `Final summary mentions ${SECRET_REMOVED_MARK}.`,
      }),
      `Final summary mentions ${SECRET_REMOVED_MARK}.`,
    ],
    [
      'error message',
      (): Partial<InvocationDetailResponse> => ({
        succeeded: false,
        error_message: `CLI failed after printing ${SECRET_REMOVED_MARK}.`,
      }),
      `CLI failed after printing ${SECRET_REMOVED_MARK}.`,
    ],
    [
      'tool arguments',
      (): Partial<InvocationDetailResponse> => ({
        tool_calls: [{
          id: 'tc_arg', invocation_id: 'inv_1', seq: 1, tool: 'ask_agent',
          args_json: `{"question":"Why did ${SECRET_REMOVED_MARK} appear?"}`, result_preview: 'Clean reply.',
          is_error: false, started_at_utc_ms: 1_700_000_000_100, duration_ms: 120,
        }],
      }),
      SECRET_REMOVED_MARK,
    ],
    [
      'tool result',
      (): Partial<InvocationDetailResponse> => ({
        tool_calls: [{
          id: 'tc_res', invocation_id: 'inv_1', seq: 1, tool: 'state_get',
          args_json: '{"key":"cfg"}', result_preview: `Found ${SECRET_REMOVED_MARK} in record.`,
          is_error: false, started_at_utc_ms: 1_700_000_000_100, duration_ms: 80,
        }],
      }),
      `Found ${SECRET_REMOVED_MARK} in record.`,
    ],
    [
      'artifact / output validation',
      (): Partial<InvocationDetailResponse> => ({
        output_validation: [
          { expected_kind: 'Code', delivered_kind: 'Code', passed: false, attempt: 1, errors: [{ severity: 'error', message: `Rejected line containing ${SECRET_REMOVED_MARK}` }] },
        ],
      }),
      `Rejected line containing ${SECRET_REMOVED_MARK}`,
    ],
  ] as const)('shows the secret-removed sentence once with no reveal control when %s holds the mark', (_surface, buildOverrides, expectedSnippet) => {
    const expectedSentence = 'A value that looked like a key was removed before this run was stored. Your files were not changed.';
    render(<InvocationInspectorDrawer detail={makeDetail(buildOverrides())} apiBaseUrl={API_BASE} onClose={vi.fn()} />);

    const drawer = screen.getByTestId('invocation-inspector-drawer');
    const notices = screen.getAllByText(expectedSentence);
    expect(notices).toHaveLength(1);

    const notice = screen.getByTestId('invocation-secret-removed-notice');
    expect(notice.textContent).toBe(expectedSentence);
    expect(notice.className).toContain('text-muted-foreground');
    expect(drawer.textContent).toContain(expectedSnippet);
    expect(drawer.querySelectorAll('button, summary, a').length).toBeGreaterThan(0);
    for (const control of drawer.querySelectorAll('button, summary, a')) {
      expect(control.textContent ?? '').not.toMatch(/reveal|unmask|show value|show key|show secret/i);
    }

    const classes = [...drawer.querySelectorAll('[class]')].map((el) => el.getAttribute('class') ?? '').join(' ');
    expect(classes).not.toMatch(/(bg|text|border|ring|from|to|via)-(zinc|slate|gray|neutral|black|white)|#[0-9a-fA-F]{3,8}|\bdark:|transition-all/);
  });

  it('shows the secret-removed sentence once across multiple marked fields, raw CAS log preview, and live stream text', async () => {
    const expectedSentence = 'A value that looked like a key was removed before this run was stored. Your files were not changed.';

    // 1. Multiple fields marked simultaneously -> still shown only once.
    render(
      <InvocationInspectorDrawer
        detail={makeDetail({
          prompt_parts: [{ section: 'system', origin: 'AgentSystem', content: `System ${SECRET_REMOVED_MARK}` }],
          reasoning_text: `Reasoning ${SECRET_REMOVED_MARK}`,
          output_text: `Answer ${SECRET_REMOVED_MARK}`,
          error_message: `Error ${SECRET_REMOVED_MARK}`,
        })}
        apiBaseUrl={API_BASE}
        onClose={vi.fn()}
      />,
    );
    expect(screen.getAllByText(expectedSentence)).toHaveLength(1);
    cleanup();

    // 2. The raw log: absent until the log text with the mark is shown, and gone when its section closes.
    const onLoadBlobText = vi.fn((): Promise<string> => Promise.resolve(`[stdout] token=${SECRET_REMOVED_MARK}`));
    render(<InvocationInspectorDrawer detail={makeDetail()} apiBaseUrl={API_BASE} onLoadBlobText={onLoadBlobText} onClose={vi.fn()} />);
    expect(screen.queryByTestId('invocation-secret-removed-notice')).toBeNull();
    expect(onLoadBlobText).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId('invocation-log-toggle'));
    // The notice follows the log by one render (the log reports its mark from an effect).
    await waitFor(() => {
      expect(screen.getByTestId('invocation-log-view').textContent).toContain(SECRET_REMOVED_MARK);
      expect(screen.getAllByText(expectedSentence)).toHaveLength(1);
    });

    fireEvent.click(screen.getByTestId('invocation-log-toggle'));
    expect(screen.queryByTestId('invocation-secret-removed-notice')).toBeNull();
    cleanup();

    // 3. Live streamed log / activity holding the mark -> shown once with zero DESIGN.md violations.
    const liveView: LiveActivityView = {
      stateLabel: 'Writing',
      elapsedLabel: '2.0 s',
      tokens: null,
      lastAction: 'Streaming output',
      text: `Live stream line with ${SECRET_REMOVED_MARK}`,
      reasoning: '',
      toolCalls: [],
      toolCallsTotal: null,
      incomplete: false,
      agentName: 'Frontend Dev',
      cardCode: 'C-1',
    };
    render(<InvocationInspectorDrawer live={liveView} apiBaseUrl={API_BASE} onClose={vi.fn()} />);
    const drawer = screen.getByTestId('invocation-inspector-drawer');
    expect(screen.getAllByText(expectedSentence)).toHaveLength(1);
    expect(screen.getByTestId('live-activity-text').textContent).toContain(SECRET_REMOVED_MARK);
    const classes = [...drawer.querySelectorAll('[class]')].map((el) => el.getAttribute('class') ?? '').join(' ');
    expect(classes).not.toMatch(/(bg|text|border|ring|from|to|via)-(zinc|slate|gray|neutral|black|white)|#[0-9a-fA-F]{3,8}|\bdark:|transition-all/);
  });

  it('reads the log only when its section opens, aborts on unmount and re-select, never shows a stale log, and says an HTTP error', async () => {
    let resolveFirst: (res: Response) => void = (): void => {};
    const signals: Array<AbortSignal | null | undefined> = [];
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation((input, init) => {
      signals.push(init?.signal);
      const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
      if (url.endsWith('/api/assets/h_log_a')) {
        return new Promise<Response>((resolve) => { resolveFirst = resolve; });
      }
      if (url.endsWith('/api/assets/h_log_b')) {
        return Promise.resolve(new Response('BLOB B CONTENT', { status: 200 }));
      }
      return Promise.resolve(new Response('Blob missing', { status: 404 }));
    });

    const detailA = makeDetail({ id: 'inv_a', log_blob: makeBlob('h_log_a', 1024, false, '/api/assets/h_log_a') });
    const detailB = makeDetail({ id: 'inv_b', log_blob: makeBlob('h_log_b', 1024, false, '/api/assets/h_log_b') });
    const detailErr = makeDetail({ id: 'inv_err', log_blob: makeBlob('h_log_err', 1024, false, '/api/assets/h_log_err') });

    const { rerender, unmount } = render(
      <InvocationInspectorDrawer detail={detailA} apiBaseUrl={API_BASE} onClose={vi.fn()} />,
    );
    expect(signals).toHaveLength(0);
    fireEvent.click(screen.getByTestId('invocation-log-toggle'));
    expect(signals[0]).toBeInstanceOf(AbortSignal);
    expect(signals[0]?.aborted).toBe(false);

    // Another run opens with its log closed: run A's read is aborted.
    rerender(<InvocationInspectorDrawer detail={detailB} apiBaseUrl={API_BASE} onClose={vi.fn()} />);
    expect(signals[0]?.aborted).toBe(true);
    expect(screen.queryByTestId('invocation-log-view')).toBeNull();

    // Run B's log reads cleanly; run A's late answer never replaces it.
    fireEvent.click(screen.getByTestId('invocation-log-toggle'));
    await waitFor(() => {
      expect(screen.getByTestId('invocation-log-view').textContent).toContain('BLOB B CONTENT');
    });
    resolveFirst(new Response('STALE BLOB A CONTENT', { status: 200 }));
    await Promise.resolve();
    expect(screen.getByTestId('invocation-log-view').textContent).not.toContain('STALE');

    // A refused read is said in words.
    rerender(<InvocationInspectorDrawer detail={detailErr} apiBaseUrl={API_BASE} onClose={vi.fn()} />);
    fireEvent.click(screen.getByTestId('invocation-log-toggle'));
    await waitFor(() => {
      expect(screen.getByTestId('invocation-log-error').textContent).toContain('Blob missing');
    });

    // Closing the drawer while the log is read aborts the read.
    rerender(<InvocationInspectorDrawer detail={detailA} apiBaseUrl={API_BASE} onClose={vi.fn()} />);
    fireEvent.click(screen.getByTestId('invocation-log-toggle'));
    const unmountSignal = signals.at(-1);
    expect(unmountSignal).toBeInstanceOf(AbortSignal);
    expect(unmountSignal?.aborted).toBe(false);
    unmount();
    expect(unmountSignal?.aborted).toBe(true);
    expect(fetchSpy).toHaveBeenCalled();
  });
});
