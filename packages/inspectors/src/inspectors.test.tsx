import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  AgentProfile,
  AssetHandle,
  CompiledThemePack,
  ComposedSystemPrompt,
  FlowNode,
  FlowValue,
  GitSnapshot,
  LogLineEntry,
  NodeExecutionSnapshot,
  NodeKind,
  NodeRuntimeState,
  OutputCheckResult,
  OutputKind,
  Value,
} from '@prometheon/contracts';
import {
  BUILTIN_THEME_RUNTIME,
  ThemePreviewProvider,
  clearActiveThemePack,
  setThemePreference,
} from '@prometheon/ui';
import {
  STARTER_INSPECTOR_PLUGINS,
  STARTER_OUTPUT_RENDERER_PLUGINS,
  defaultOutputRendererPlugin,
  extractAssetHandles,
  extractWorkspaceSnapshots,
  formatBytes,
  nodeInspectorPlugin,
  summarizeUnifiedDiff,
} from './index';
import {
  DEFAULT_TERMINAL_FONT_FAMILY,
  NodeInspectorDrawer,
  XtermLogViewer,
  buildTerminalPalette,
  formatBreakReason,
  formatLogChunkForXterm,
  formatLogsForClipboard,
  resolveTerminalOptions,
  resolveTerminalScheme,
} from './drawer';
import { terminalTakesKey } from './XtermLogViewer';

afterEach(() => {
  cleanup();
  clearActiveThemePack();
  setThemePreference('light');
  vi.restoreAllMocks();
});

function makeRosterAgent(id: string, name: string, role: string): AgentProfile {
  return {
    id, project_id: null, name, role, avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness', provider: 'Codex', model: 'gpt-5.4', effort: null,
      system_prompt: '', main_prompt: '{{prompt}}',
      tools: { read: true, edit: true, shell: true, web: false, library_item_ids: [] },
    },
    output_contract: { kind: 'code', check_command: null },
    budgets: { timeout_secs: 300, max_turns: null, max_consults: null },
    created_at_utc_ms: 0, updated_at_utc_ms: 0,
  };
}

function makeHarnessNode(
  id: string,
  label: string,
  agentId: string | null = 'agt_coder',
): FlowNode {
  const kind: NodeKind = {
    Harness: {
      cli_bin: 'codex',
      args_template: ['exec', '--json'],
      prompt_template: 'Fix failing unit tests in crates/flow-engine.',
      output_globs: ['target/test-report.txt'],
      ...(agentId !== null ? { agent_id: agentId } : {}),
    },
  };
  const ports = createDefaultPortsForKind(kind);
  return {
    id,
    label,
    position: { x: 240, y: 120 },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
  };
}

describe('@prometheon/inspectors (1440x900 desktop baseline)', () => {
  it('runs against the 1440x900 desktop viewport baseline', () => {
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);
  });

  it('resolves NodeInspectorDrawer lazily via nodeInspectorPlugin.loadComponent()', async () => {
    expect(nodeInspectorPlugin.id).toBe('prometheon-node-inspector');
    expect(nodeInspectorPlugin.label).toBe('Node Inspector');
    expect(STARTER_INSPECTOR_PLUGINS).toContain(nodeInspectorPlugin);

    const sampleNode = makeHarnessNode('node_coder', 'Codex Agent');
    expect(nodeInspectorPlugin.supports(sampleNode)).toBe(true);

    const loadedModule = await nodeInspectorPlugin.loadComponent();
    expect(loadedModule.default).toBe(NodeInspectorDrawer);
  });

  it('extracts workspace snapshots, deduplicates CAS assets, and formats byte sizes', () => {
    expect(extractWorkspaceSnapshots(undefined)).toEqual([]);
    expect(extractAssetHandles(undefined)).toEqual([]);

    expect(formatBytes(0)).toBe('0 B');
    expect(formatBytes(-10)).toBe('0 B');
    expect(formatBytes(512)).toBe('512 B');
    expect(formatBytes(1024)).toBe('1.0 KB');
    expect(formatBytes(1536)).toBe('1.5 KB');
    expect(formatBytes(1_048_576)).toBe('1.0 MB');
    expect(formatBytes(1_073_741_824)).toBe('1.0 GB');

    const diffAsset: AssetHandle = {
      hash: 'aaaa1111bbbb2222cccc3333dddd4444',
      kind: 'Code',
      mime: 'text/x-diff',
      size_bytes: 2048,
      filename: 'iter_2.patch',
      producer_node: 'node_coder',
    };

    const outputAsset: AssetHandle = {
      hash: 'eeee5555ffff6666aaaa7777bbbb8888',
      kind: 'Text',
      mime: 'text/plain',
      size_bytes: 640,
      filename: 'report.txt',
      producer_node: 'node_coder',
    };

    const logAsset: AssetHandle = {
      hash: '99990000111122223333444455556666',
      kind: 'Log',
      mime: 'text/plain',
      size_bytes: 4096,
      filename: 'node_coder.log',
      producer_node: 'node_coder',
    };

    const snapshot: GitSnapshot = {
      repo_root: '/workspace/prometheon',
      commit_sha: 'f00ba123456789abcdef0123456789abcdef0123',
      hidden_ref: 'refs/flows/run_42/node_coder/iter_2',
      diff_asset: diffAsset,
    };

    const runtime: NodeRuntimeState = {
      nodeId: 'node_coder',
      status: 'Succeeded',
      iteration: 2,
      tokenUsage: { input_tokens: 1500, output_tokens: 450 },
      quotaStatus: 'Healthy',
      breakReason: null,
      outputs: {
        workspace: { Workspace: snapshot },
        asset: { Asset: outputAsset },
        text: { Text: 'completed' },
        skipped: 'Skip',
      },
      logAsset,
      error: null,
    };

    const snapshots = extractWorkspaceSnapshots(runtime);
    expect(snapshots).toHaveLength(1);
    const firstSnapshot = snapshots[0];
    expect(firstSnapshot).toBeDefined();
    if (firstSnapshot !== undefined) {
      expect(firstSnapshot.portId).toBe('workspace');
      expect(firstSnapshot.snapshot.hidden_ref).toBe(
        'refs/flows/run_42/node_coder/iter_2',
      );
    }

    const assets = extractAssetHandles(runtime);
    expect(assets).toHaveLength(3);
    expect(assets.map((entry) => entry.source)).toEqual([
      'workspace:workspace:diff',
      'output:asset',
      'runtime:log',
    ]);
    expect(assets.map((entry) => entry.handle.hash)).toEqual([
      diffAsset.hash,
      outputAsset.hash,
      logAsset.hash,
    ]);
  });

  it('formats xterm ANSI log chunks, break reasons, and unified diff stats', () => {
    const stdoutChunk = formatLogChunkForXterm({
      stream: 'Stdout',
      text: 'running tests',
      timestampUnixMs: 1_700_000_000_000,
    });
    expect(stdoutChunk).toBe('running tests\n');

    const stderrChunk = formatLogChunkForXterm({
      stream: 'Stderr',
      text: '429 rate limited\n',
      timestampUnixMs: 1_700_000_000_100,
    });
    expect(stderrChunk).toBe('\x1b[31m429 rate limited\n\x1b[0m');

    const systemChunk = formatLogChunkForXterm({
      stream: 'System',
      text: 'rolling back worktree',
      timestampUnixMs: 1_700_000_000_200,
    });
    expect(systemChunk).toBe('\x1b[36mrolling back worktree\n\x1b[0m');

    expect(formatBreakReason('MaxIterationsReached')).toBe(
      'Max iterations reached',
    );
    expect(formatBreakReason({ DataConditionMet: { predicate_index: 1 } })).toBe(
      'Data condition #1 met',
    );
    expect(
      formatBreakReason({
        QuotaTriggered: {
          status: { Exhausted: { provider: 'codex', reset_unix_ms: null } },
        },
      }),
    ).toBe('Quota triggered (Exhausted: codex)');

    const stat = summarizeUnifiedDiff(
      [
        'diff --git a/src/lib.rs b/src/lib.rs',
        '--- a/src/lib.rs',
        '+++ b/src/lib.rs',
        '@@ -1,3 +1,4 @@',
        ' pub fn add(a: i32, b: i32) -> i32 {',
        '-    a - b',
        '+    a + b',
        '+    // fixed addition',
        ' }',
      ].join('\n'),
    );
    expect(stat).toEqual({
      filesChanged: 1,
      insertions: 2,
      deletions: 1,
    });
  });

  it('renders telemetry, live logs, Git snapshot diff fetch, CAS asset links, and details', async () => {
    const apiBaseUrl = 'http://127.0.0.1:4310';
    const diffHash = '1111aaaa2222bbbb3333cccc4444dddd';
    const reportHash = '5555eeee6666ffff7777aaaa8888bbbb';
    const logHash = '9999cccc0000dddd1111eeee2222ffff';

    const sampleDiff = [
      'diff --git a/crates/flow-engine/src/scheduler.rs b/crates/flow-engine/src/scheduler.rs',
      '--- a/crates/flow-engine/src/scheduler.rs',
      '+++ b/crates/flow-engine/src/scheduler.rs',
      '@@ -10,3 +10,4 @@',
      ' fn evaluate() {',
      '-    old_call();',
      '+    new_call();',
      '+    record_snapshot();',
      ' }',
    ].join('\n');

    const fetchSpy = vi
      .spyOn(globalThis, 'fetch')
      .mockImplementation((input) => {
        const url =
          typeof input === 'string'
            ? input
            : input instanceof URL
              ? input.toString()
              : input.url;
        if (url === `${apiBaseUrl}/api/assets/${diffHash}`) {
          return Promise.resolve(
            new Response(sampleDiff, {
              status: 200,
              headers: { 'Content-Type': 'text/x-diff' },
            }),
          );
        }
        if (url === `${apiBaseUrl}/api/assets/${reportHash}`) {
          return Promise.resolve(
            new Response('All 12 unit tests passed.\n', {
              status: 200,
              headers: { 'Content-Type': 'text/plain' },
            }),
          );
        }
        return Promise.resolve(new Response('Not Found', { status: 404 }));
      });

    const node = makeHarnessNode('node_coder', 'Codex Harness');
    const diffAsset: AssetHandle = {
      hash: diffHash,
      kind: 'Code',
      mime: 'text/x-diff',
      size_bytes: sampleDiff.length,
      filename: 'iter_3.diff',
      producer_node: node.id,
    };
    const reportAsset: AssetHandle = {
      hash: reportHash,
      kind: 'Text',
      mime: 'text/plain',
      size_bytes: 26,
      filename: 'test-report.txt',
      producer_node: node.id,
    };
    const logAsset: AssetHandle = {
      hash: logHash,
      kind: 'Log',
      mime: 'text/plain',
      size_bytes: 1536,
      filename: 'node_coder.log',
      producer_node: node.id,
    };

    const runtime: NodeRuntimeState = {
      nodeId: node.id,
      status: 'RolledBack',
      iteration: 3,
      tokenUsage: { input_tokens: 2400, output_tokens: 600 },
      quotaStatus: {
        Exhausted: {
          provider: 'codex',
          reset_unix_ms: 1_700_000_000_000,
        },
      },
      breakReason: {
        QuotaTriggered: {
          status: {
            Exhausted: {
              provider: 'codex',
              reset_unix_ms: 1_700_000_000_000,
            },
          },
        },
      },
      outputs: {
        workspace: {
          Workspace: {
            repo_root: '/repo/prometheon',
            commit_sha: 'abcdef1234567890abcdef1234567890abcdef12',
            hidden_ref: 'refs/flows/run_99/node_coder/iter_3',
            diff_asset: diffAsset,
          },
        },
        asset: {
          Asset: reportAsset,
        },
      },
      logAsset,
      error: 'CLI harness exited with HTTP 429 subscription quota exhausted',
    };

    const initialLogs: readonly LogLineEntry[] = [
      {
        stream: 'Stdout',
        text: 'Running cargo test --workspace',
        timestampUnixMs: 1_700_000_000_000,
      },
      {
        stream: 'Stderr',
        text: 'HTTP 429 quota exhausted for codex',
        timestampUnixMs: 1_700_000_000_500,
      },
    ];

    const onClose = vi.fn<() => void>();
    const rosterAgents = [
      makeRosterAgent('agt_coder', 'Codex Builder', 'Backend Engineer'),
    ];

    const { rerender } = render(
      <NodeInspectorDrawer
        node={node}
        runtime={runtime}
        logs={initialLogs}
        apiBaseUrl={apiBaseUrl}
        onClose={onClose}
        rosterAgents={rosterAgents}
      />,
    );

    // 1. Default tab: Logs & Telemetry
    expect(screen.getByTestId('inspector-node-status').textContent).toContain(
      'Rolled Back',
    );
    expect(screen.getByTestId('inspector-iteration').textContent).toContain(
      'Iteration 3',
    );
    expect(screen.getByTestId('inspector-token-chip').textContent).toContain(
      '2,400 in',
    );
    expect(screen.getByTestId('inspector-token-chip').textContent).toContain(
      '600 out',
    );
    expect(screen.getByTestId('inspector-token-chip').textContent).toContain(
      '3,000 tok',
    );
    expect(screen.getByTestId('inspector-quota-status').textContent).toContain(
      'Quota Exhausted',
    );
    expect(screen.getByTestId('inspector-quota-status').textContent).toContain(
      'codex',
    );
    expect(screen.getByTestId('inspector-break-reason').textContent).toContain(
      'Quota triggered (Exhausted: codex',
    );
    expect(screen.getByTestId('inspector-error-banner').textContent).toContain(
      'HTTP 429 subscription quota exhausted',
    );

    // Live streamed logs present (Stdout + Stderr)
    const logViewer = screen.getByTestId('inspector-xterm-logs');
    const failureSummary = screen.getByTestId('run-failure-summary');
    expect(failureSummary.textContent).toContain('codex reached its usage limit, so Prometheon rolled this step back');
    expect(failureSummary.compareDocumentPosition(logViewer) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(logViewer.textContent).toContain('Running cargo test --workspace');
    expect(logViewer.textContent).toContain(
      'HTTP 429 quota exhausted for codex',
    );

    // Incremental log chunk update appends new chunk
    const updatedLogs: readonly LogLineEntry[] = [
      ...initialLogs,
      {
        stream: 'System',
        text: 'Rolled back to refs/flows/run_99/node_coder/iter_2',
        timestampUnixMs: 1_700_000_000_900,
      },
    ];
    rerender(
      <NodeInspectorDrawer
        node={node}
        runtime={runtime}
        logs={updatedLogs}
        apiBaseUrl={apiBaseUrl}
        onClose={onClose}
        rosterAgents={rosterAgents}
      />,
    );
    expect(screen.getByTestId('inspector-xterm-logs').textContent).toContain(
      'Rolled back to refs/flows/run_99/node_coder/iter_2',
    );

    // 2. Switch to Diffs & Assets tab
    expect(screen.getByTestId('inspector-assets-count').textContent).toBe('4');
    fireEvent.click(screen.getByTestId('inspector-tab-assets'));

    const snapshotCard = screen.getByTestId('workspace-snapshot-workspace');
    expect(snapshotCard.textContent).toContain(
      'refs/flows/run_99/node_coder/iter_3',
    );
    expect(snapshotCard.textContent).toContain('/repo/prometheon');

    await waitFor(() => {
      expect(screen.getByTestId('diff-stat-workspace').textContent).toContain(
        '1 file',
      );
      expect(screen.getByTestId('diff-stat-workspace').textContent).toContain(
        '+2',
      );
      expect(screen.getByTestId('diff-stat-workspace').textContent).toContain(
        '-1',
      );
      expect(
        screen.getByTestId('diff-preview-workspace').textContent,
      ).toContain('+    record_snapshot();');
    });

    const calledUrls = fetchSpy.mock.calls.map(([arg]) =>
      typeof arg === 'string'
        ? arg
        : arg instanceof URL
          ? arg.toString()
          : arg.url,
    );
    expect(calledUrls).toContain(`${apiBaseUrl}/api/assets/${diffHash}`);

    // Verify CAS asset download links for all produced AssetHandles
    expect(
      screen.getByTestId(`asset-download-${diffHash}`).getAttribute('href'),
    ).toBe(`${apiBaseUrl}/api/assets/${diffHash}`);
    expect(
      screen.getByTestId(`asset-download-${reportHash}`).getAttribute('href'),
    ).toBe(`${apiBaseUrl}/api/assets/${reportHash}`);
    expect(
      screen.getByTestId(`asset-download-${logHash}`).getAttribute('href'),
    ).toBe(`${apiBaseUrl}/api/assets/${logHash}`);

    // Inline text preview toggle fetches and displays text asset content
    fireEvent.click(screen.getByTestId(`asset-preview-btn-${reportHash}`));
    await waitFor(() => {
      expect(
        screen.getByTestId(`asset-preview-${reportHash}`).textContent,
      ).toContain('All 12 unit tests passed.');
    });

    // 3. Switch to Details tab: shows agent from roster, zero raw CLI/args/prompt fields
    fireEvent.click(screen.getByTestId('inspector-tab-details'));
    expect(screen.getByTestId('inspector-node-metadata').textContent).toContain(
      'node_coder',
    );
    expect(screen.getByTestId('inspector-agent-name').textContent).toBe(
      'Codex Builder',
    );
    expect(screen.queryByTestId('inspector-agent-role')).toBeNull();
    expect(screen.queryByTestId('inspector-agent-output-kind')).toBeNull();
    expect(
      screen.getByTestId('inspector-kind-metadata').textContent,
    ).not.toContain('CLI Harness Binary');
    expect(
      screen.getByTestId('inspector-kind-metadata').textContent,
    ).not.toContain('Arguments Template');
    expect(
      screen.getByTestId('inspector-kind-metadata').textContent,
    ).not.toContain('Prompt Template');
    expect(screen.getByTestId('inspector-raw-outputs').textContent).toContain(
      'refs/flows/run_99/node_coder/iter_3',
    );

    // 4. Switching selected node resets live logs cleanly to the new node
    fireEvent.click(screen.getByTestId('inspector-tab-logs'));
    const secondNode = makeHarnessNode('node_reviewer', 'Claude Reviewer');
    const secondLogs: readonly LogLineEntry[] = [
      {
        stream: 'Stdout',
        text: 'Reviewing diff for node_reviewer',
        timestampUnixMs: 1_700_000_002_000,
      },
    ];
    rerender(
      <NodeInspectorDrawer
        node={secondNode}
        runtime={undefined}
        logs={secondLogs}
        apiBaseUrl={apiBaseUrl}
        onClose={onClose}
      />,
    );
    const secondLogViewer = screen.getByTestId('inspector-xterm-logs');
    expect(secondLogViewer.textContent).toContain(
      'Reviewing diff for node_reviewer',
    );
    expect(secondLogViewer.textContent).not.toContain(
      'Running cargo test --workspace',
    );

    // 5. Close button invokes onClose
    fireEvent.click(screen.getByRole('button', { name: 'Close drawer' }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('presents user-centric configuration titles and supports ArrowLeft/ArrowRight tablist keyboard navigation', () => {
    const agentNode = makeHarnessNode('node_agent', 'Claude Engineer');
    const loopKind: NodeKind = {
      LoopController: {
        policy: {
          max_iterations: 4,
          max_duration_ms: 60_000,
          max_loop_tokens: 12_000,
          max_run_tokens: null,
          break_on_quota_warning: true,
          until_data: [],
        },
      },
    };
    const loopPorts = createDefaultPortsForKind(loopKind);
    const loopNode: FlowNode = {
      id: 'node_loop',
      label: 'Review Cycle',
      position: { x: 480, y: 240 },
      kind: loopKind,
      inputs: loopPorts.inputs,
      outputs: loopPorts.outputs,
    };

    const { rerender } = render(
      <NodeInspectorDrawer
        node={agentNode}
        runtime={undefined}
        logs={[]}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={vi.fn()}
      />,
    );

    const logsTab = screen.getByTestId('inspector-tab-logs');
    const assetsTab = screen.getByTestId('inspector-tab-assets');
    const detailsTab = screen.getByTestId('inspector-tab-details');

    const logsPanelId = logsTab.getAttribute('aria-controls');
    expect(logsPanelId).toBeTruthy();
    expect(screen.getByRole('tabpanel').getAttribute('id')).toBe(logsPanelId);
    expect(screen.getByRole('tabpanel').getAttribute('aria-labelledby')).toBe(
      logsTab.getAttribute('id'),
    );

    // ArrowRight moves Logs -> Assets -> Details, ArrowLeft moves Details -> Assets
    fireEvent.keyDown(logsTab, { key: 'ArrowRight' });
    expect(assetsTab.getAttribute('aria-selected')).toBe('true');
    expect(screen.getByRole('tabpanel').getAttribute('id')).toBe(
      assetsTab.getAttribute('aria-controls'),
    );

    fireEvent.keyDown(assetsTab, { key: 'ArrowRight' });
    expect(detailsTab.getAttribute('aria-selected')).toBe('true');
    expect(screen.getByRole('tabpanel').getAttribute('id')).toBe(
      detailsTab.getAttribute('aria-controls'),
    );

    const kindMetadataPanel = screen.getByTestId('inspector-kind-metadata');
    expect(kindMetadataPanel.textContent).toContain('Agent Configuration');
    expect(kindMetadataPanel.textContent).not.toContain('Harness Configuration');

    rerender(
      <NodeInspectorDrawer
        node={loopNode}
        runtime={undefined}
        logs={[]}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={vi.fn()}
      />,
    );
    const loopMetadataPanel = screen.getByTestId('inspector-kind-metadata');
    expect(loopMetadataPanel.textContent).toContain('Loop Configuration');
    expect(loopMetadataPanel.textContent).not.toContain(
      'LoopController Configuration',
    );

    fireEvent.keyDown(screen.getByTestId('inspector-tab-details'), {
      key: 'ArrowLeft',
    });
    expect(
      screen.getByTestId('inspector-tab-assets').getAttribute('aria-selected'),
    ).toBe('true');
  });

  it('keeps the log terminal read-only: Tab, Shift+Tab and Esc pass it by (browser check 3)', async () => {
    expect(['Tab', 'Escape'].map((key) => terminalTakesKey({ key }))).toEqual([false, false]);
    expect(terminalTakesKey({ key: 'c' })).toBe(true);
    const onParentKey = vi.fn();
    render(
      <div onKeyDown={(event) => { onParentKey(event.key, event.defaultPrevented); }}>
        <XtermLogViewer nodeId="node_coder" logs={[]} testId="read-only-xterm" />
      </div>,
    );
    const input = await waitFor(() => {
      const found = screen.getByTestId('read-only-xterm').querySelector('textarea');
      if (found === null) throw new Error('no terminal input yet');
      return found;
    });
    for (const [key, keyCode] of [['Tab', 9], ['Escape', 27]] as const) fireEvent.keyDown(input, { key, keyCode, shiftKey: key === 'Tab' });
    expect(onParentKey.mock.calls).toEqual([['Tab', false], ['Escape', false]]);
    // No renderer's name on screen (calm, FIX-016-C).
    expect(screen.queryByText(/DOM Renderer/)).toBeNull();
  });

  it('supports dual-theme XtermLogViewer palettes, clipboard copy, and smart bottom-pinned auto-scroll', async () => {
    const lightPalette = buildTerminalPalette('light');
    const darkPalette = buildTerminalPalette('dark');
    const recordOf = (v: Value | undefined): Readonly<Record<string, Value>> =>
      typeof v === 'object' && v !== null && !Array.isArray(v) ? v : {};
    const baseColors = recordOf(BUILTIN_THEME_RUNTIME.terminal?.['colors']);
    const lightBase = recordOf(baseColors['light']);
    const darkBase = recordOf(baseColors['dark']);

    expect(lightPalette.background).toBe(lightBase['background']);
    expect(lightPalette.foreground).toBe(lightBase['foreground']);
    expect(lightPalette.cursor).toBe(lightBase['cursor']);
    expect(lightPalette.cursorAccent).toBe(lightBase['background']);
    expect(lightPalette.selectionBackground).toBe(lightBase['selection']);
    expect(darkPalette.background).toBe(darkBase['background']);
    expect(darkPalette.foreground).toBe(darkBase['foreground']);
    expect(darkPalette.cursor).toBe(darkBase['cursor']);
    expect(darkPalette.cursorAccent).toBe(darkBase['background']);
    expect(darkPalette.selectionBackground).toBe(darkBase['selection']);

    for (const colorValue of [
      ...Object.values(lightPalette),
      ...Object.values(darkPalette),
    ]) {
      expect(typeof colorValue).toBe('string');
      expect(String(colorValue).startsWith('#')).toBe(true);
      expect(String(colorValue)).not.toMatch(/rgba?\(/);
    }

    const writeTextMock = vi
      .fn<(data: string) => Promise<void>>()
      .mockResolvedValue(undefined);
    Object.defineProperty(globalThis.navigator, 'clipboard', {
      configurable: true,
      value: { writeText: writeTextMock },
    });

    act(() => {
      setThemePreference('light');
    });

    const initialLogs: readonly LogLineEntry[] = [
      {
        stream: 'Stdout',
        text: 'Compiling crates/flow-engine',
        timestampUnixMs: 1_700_000_010_000,
      },
      {
        stream: 'Stderr',
        text: 'warning: quota nearing threshold',
        timestampUnixMs: 1_700_000_010_100,
      },
    ];

    expect(formatLogsForClipboard(initialLogs)).toBe(
      'Compiling crates/flow-engine\n[STDERR] warning: quota nearing threshold',
    );

    const { rerender } = render(
      <XtermLogViewer
        nodeId="node_coder"
        logs={initialLogs}
        testId="live-xterm-viewer"
      />,
    );

    const viewer = screen.getByTestId('live-xterm-viewer');
    expect(viewer.getAttribute('data-resolved-theme')).toBe('light');

    // Live theme switch updates resolved theme without losing streamed logs
    act(() => {
      setThemePreference('dark');
    });
    expect(viewer.getAttribute('data-resolved-theme')).toBe('dark');

    // Copy button writes formatted log output to clipboard
    fireEvent.click(screen.getByTestId('xterm-copy-logs'));
    await waitFor(() => {
      expect(writeTextMock).toHaveBeenCalledWith(
        'Compiling crates/flow-engine\n[STDERR] warning: quota nearing threshold',
      );
      expect(screen.getByTestId('xterm-copy-logs').textContent).toContain(
        'Copied',
      );
    });

    // Resolve the active scroll viewport (.xterm-viewport or fallback <pre>)
    let scrollViewport: HTMLElement | null = null;
    await waitFor(() => {
      const fallback = screen.queryByTestId('xterm-fallback-log');
      const xtermViewport =
        screen
          .queryByTestId('xterm-container')
          ?.querySelector<HTMLElement>('.xterm-viewport') ?? null;
      scrollViewport = fallback ?? xtermViewport;
      expect(scrollViewport).not.toBeNull();
    });

    if (scrollViewport === null) {
      throw new Error('Expected active terminal scroll viewport');
    }
    const targetViewport: HTMLElement = scrollViewport;

    // Initially pinned to bottom -> no "Jump to live tail" pill
    expect(screen.queryByTestId('xterm-jump-live-tail')).toBeNull();

    let currentScrollHeight = 640;
    const currentClientHeight = 200;
    let currentScrollTop = 120;

    Object.defineProperty(targetViewport, 'scrollHeight', {
      configurable: true,
      get: (): number => currentScrollHeight,
    });
    Object.defineProperty(targetViewport, 'clientHeight', {
      configurable: true,
      get: (): number => currentClientHeight,
    });
    Object.defineProperty(targetViewport, 'scrollTop', {
      configurable: true,
      get: (): number => currentScrollTop,
      set: (value: number): void => {
        currentScrollTop = value;
      },
    });

    // User scrolls up (640 - 120 - 200 = 320 > 24) -> unpins and shows floating pill
    fireEvent.scroll(targetViewport);
    expect(screen.getByTestId('xterm-jump-live-tail')).toBeTruthy();

    // Streaming new log lines while unpinned MUST NOT hijack scrollTop
    currentScrollHeight = 840;
    const streamedLogs: readonly LogLineEntry[] = [
      ...initialLogs,
      {
        stream: 'Stdout',
        text: 'Running unit test suite...',
        timestampUnixMs: 1_700_000_010_500,
      },
    ];
    rerender(
      <XtermLogViewer
        nodeId="node_coder"
        logs={streamedLogs}
        testId="live-xterm-viewer"
      />,
    );
    expect(currentScrollTop).toBe(120);
    expect(screen.getByTestId('xterm-jump-live-tail')).toBeTruthy();

    // Clicking "Jump to live tail" scrolls back to bottom and re-pins
    fireEvent.click(screen.getByTestId('xterm-jump-live-tail'));
    expect(currentScrollTop).toBe(640);
    expect(screen.queryByTestId('xterm-jump-live-tail')).toBeNull();

    // Subsequent streaming lines auto-scroll to the new bottom while pinned
    currentScrollHeight = 960;
    const tailLogs: readonly LogLineEntry[] = [
      ...streamedLogs,
      {
        stream: 'System',
        text: 'Snapshot committed cleanly',
        timestampUnixMs: 1_700_000_010_900,
      },
    ];
    rerender(
      <XtermLogViewer
        nodeId="node_coder"
        logs={tailLogs}
        testId="live-xterm-viewer"
      />,
    );
    expect(currentScrollTop).toBe(760);
  });

  it('reads all 16 ANSI colors, typography, cursor, blink, reduced motion, and scheme: dark from theme runtime', async () => {
    const kilnAnsiDark = Array.from({ length: 16 }, (_, i) =>
      `#${String(i * 16 + 10).padStart(2, '0')}2030`,
    );
    const kilnTerminal = {
      font: '"theme-terminal", "Mona Mono", monospace',
      font_size: 14,
      line_height: 1.5,
      cursor: 'bar',
      blink: true,
      colors: {
        light: {
          scheme: 'dark',
          background: '#f5f5f5',
          foreground: '#111111',
          cursor: '#111111',
          selection: '#0000ff33',
          ansi: Array.from({ length: 16 }, () => '#222222'),
        },
        dark: {
          scheme: 'dark',
          background: '#050506',
          foreground: '#ededed',
          cursor: '#ff7a2f',
          selection: '#ff7a2f44',
          ansi: kilnAnsiDark,
        },
      },
    };

    expect(resolveTerminalScheme('light', kilnTerminal)).toBe('dark');
    expect(resolveTerminalScheme('dark', kilnTerminal)).toBe('dark');
    expect(resolveTerminalScheme('light')).toBe('light');

    const kilnPaletteInLight = buildTerminalPalette('light', kilnTerminal);
    expect(kilnPaletteInLight.background).toBe('#050506');
    expect(kilnPaletteInLight.foreground).toBe('#ededed');
    expect(kilnPaletteInLight.cursor).toBe('#ff7a2f');
    expect(kilnPaletteInLight.cursorAccent).toBe('#050506');
    expect(kilnPaletteInLight.selectionBackground).toBe('#ff7a2f44');
    expect(kilnPaletteInLight.black).toBe(kilnAnsiDark[0]);
    expect(kilnPaletteInLight.red).toBe(kilnAnsiDark[1]);
    expect(kilnPaletteInLight.green).toBe(kilnAnsiDark[2]);
    expect(kilnPaletteInLight.yellow).toBe(kilnAnsiDark[3]);
    expect(kilnPaletteInLight.blue).toBe(kilnAnsiDark[4]);
    expect(kilnPaletteInLight.magenta).toBe(kilnAnsiDark[5]);
    expect(kilnPaletteInLight.cyan).toBe(kilnAnsiDark[6]);
    expect(kilnPaletteInLight.white).toBe(kilnAnsiDark[7]);
    expect(kilnPaletteInLight.brightBlack).toBe(kilnAnsiDark[8]);
    expect(kilnPaletteInLight.brightRed).toBe(kilnAnsiDark[9]);
    expect(kilnPaletteInLight.brightGreen).toBe(kilnAnsiDark[10]);
    expect(kilnPaletteInLight.brightYellow).toBe(kilnAnsiDark[11]);
    expect(kilnPaletteInLight.brightBlue).toBe(kilnAnsiDark[12]);
    expect(kilnPaletteInLight.brightMagenta).toBe(kilnAnsiDark[13]);
    expect(kilnPaletteInLight.brightCyan).toBe(kilnAnsiDark[14]);
    expect(kilnPaletteInLight.brightWhite).toBe(kilnAnsiDark[15]);

    const fullOpts = resolveTerminalOptions('light', 'full', kilnTerminal);
    expect(fullOpts).toEqual({
      fontFamily: '"theme-terminal", "Mona Mono", monospace',
      fontSize: 14,
      lineHeight: 1.5,
      cursorStyle: 'bar',
      cursorBlink: true,
      scheme: 'dark',
    });

    const reducedOpts = resolveTerminalOptions('light', 'reduced', kilnTerminal);
    expect(reducedOpts.cursorBlink).toBe(false);
    expect(reducedOpts.cursorStyle).toBe('bar');

    // Base theme keeps today's macOS xterm font stack ordering (GAPS.md BASE-01).
    const baseOpts = resolveTerminalOptions('light', 'full', undefined, '"Other Mono", monospace');
    expect(baseOpts.fontFamily).toBe('"Other Mono", monospace');
    const baseNoFallback = resolveTerminalOptions('light', 'full');
    expect(baseNoFallback.fontFamily).toBe(DEFAULT_TERMINAL_FONT_FAMILY);
    expect(baseNoFallback.fontSize).toBe(12);
    expect(baseNoFallback.lineHeight).toBe(1.35);
    expect(baseNoFallback.cursorStyle).toBe('block');
    expect(baseNoFallback.cursorBlink).toBe(false);

    // Out-of-bounds values clamp to contract bounds.
    const clampedOpts = resolveTerminalOptions('light', 'full', {
      font_size: 40,
      line_height: 0.2,
      cursor: 'underline',
      blink: true,
    });
    expect(clampedOpts.fontSize).toBe(16);
    expect(clampedOpts.lineHeight).toBe(1);
    expect(clampedOpts.cursorStyle).toBe('underline');

    // ThemePreviewProvider applies kiln terminal options live without losing logs.
    const kilnPack: CompiledThemePack = {
      id: 'kiln',
      version: '1.0.0',
      compiled_hash: 'kiln-hash-1',
      modes: ['light', 'dark'],
      stylesheet: '',
      runtime: {
        slots: {},
        annotations: [],
        graph: {},
        terminal: kilnTerminal,
        icons: {},
        art: {},
        sounds: {},
      },
      assets: [],
      preload_fonts: [],
    };
    const logs: readonly LogLineEntry[] = [
      { stream: 'Stdout', text: 'first line kept', timestampUnixMs: 1_700_000_020_000 },
      { stream: 'Stderr', text: 'second line kept', timestampUnixMs: 1_700_000_020_100 },
    ];
    act(() => {
      setThemePreference('light');
    });
    const { rerender } = render(
      <ThemePreviewProvider pack={null} effectsLevel="full">
        <XtermLogViewer nodeId="node_kiln" logs={logs} testId="themed-xterm" />
      </ThemePreviewProvider>,
    );
    const viewer = screen.getByTestId('themed-xterm');
    expect(viewer.getAttribute('data-resolved-theme')).toBe('light');
    expect(viewer.getAttribute('data-terminal-scheme')).toBe('light');

    await waitFor(() => {
      const container = screen.queryByTestId('xterm-container');
      const fallback = screen.queryByTestId('xterm-fallback-log');
      expect(container ?? fallback).not.toBeNull();
    });

    // Wait for xterm mount (if active) before switching themes to prove it does not recreate or clear scrollback.
    await new Promise((resolve) => {
      requestAnimationFrame(() => {
        resolve(undefined);
      });
    });

    rerender(
      <ThemePreviewProvider pack={kilnPack} effectsLevel="full">
        <XtermLogViewer nodeId="node_kiln" logs={logs} testId="themed-xterm" />
      </ThemePreviewProvider>,
    );
    expect(viewer.getAttribute('data-part')).toBe('terminal');
    expect(viewer.getAttribute('data-resolved-theme')).toBe('light');
    expect(viewer.getAttribute('data-terminal-scheme')).toBe('dark');
    const kilnContainer = screen.queryByTestId('xterm-container');
    if (kilnContainer !== null) {
      expect(kilnContainer.style.backgroundColor).toBe('#050506');
    }
    expect(screen.getByTestId('xterm-accessible-log').textContent).toContain('first line kept');
    expect(screen.getByTestId('xterm-accessible-log').textContent).toContain('second line kept');

    // Switching to reduced effects keeps scheme and logs intact while disabling cursor blink.
    rerender(
      <ThemePreviewProvider pack={kilnPack} effectsLevel="reduced">
        <XtermLogViewer nodeId="node_kiln" logs={logs} testId="themed-xterm" />
      </ThemePreviewProvider>,
    );
    expect(viewer.getAttribute('data-resolved-theme')).toBe('light');
    expect(viewer.getAttribute('data-terminal-scheme')).toBe('dark');
    expect(screen.getByTestId('xterm-accessible-log').textContent).toContain('first line kept');
    expect(screen.getByTestId('xterm-accessible-log').textContent).toContain('second line kept');
  });
});

describe('output renderer plugins', () => {
  it('renders one fixture per OutputKind and shows failed check messages', async () => {
    const fixtures: readonly {
      readonly kind: OutputKind;
      readonly value: FlowValue;
      readonly check?: OutputCheckResult;
      readonly testId: string;
      readonly expected: string;
    }[] = [
      { kind: 'Text', value: { Text: 'Schema validation passed.' }, testId: 'output-renderer-text', expected: 'Schema validation passed.' },
      { kind: 'Data', value: { Json: { suite: 'unit', duration_ms: 420 } }, testId: 'output-renderer-data', expected: 'duration_ms' },
      {
        kind: 'Verdict',
        value: { Text: 'Ready to merge after check fix.' },
        check: { findings: [{ severity: 'error', message: 'Missing sign-off', path: '$.signoff' }] },
        testId: 'output-renderer-verdict',
        expected: 'Ready to merge after check fix.',
      },
      { kind: 'Any', value: { Text: 'Workspace context notes.' }, testId: 'output-renderer-plain', expected: 'Workspace context notes.' },
      {
        kind: 'Code',
        value: {
          Workspace: {
            repo_root: '/workspace/demo',
            commit_sha: '1234567890abcdef1234567890abcdef12345678',
            hidden_ref: 'refs/flows/run_1/node_1/iter_1',
          },
        },
        testId: 'output-renderer-plain',
        expected: '/workspace/demo',
      },
      {
        kind: 'Asset',
        value: {
          Asset: {
            hash: 'aabbccdd11223344',
            kind: 'Image',
            mime: 'image/png',
            size_bytes: 18_432,
            filename: 'diagram.png',
            producer_node: 'node_1',
          },
        },
        testId: 'output-renderer-asset',
        expected: 'diagram.png',
      },
      { kind: 'Cards', value: { Json: [{ code: 'C-1', title: 'Register output renderers' }] }, testId: 'output-renderer-plain', expected: 'Register output renderers' },
    ];

    for (const fixture of fixtures) {
      const plugin =
        STARTER_OUTPUT_RENDERER_PLUGINS.find((p) => p.kind === fixture.kind) ??
        defaultOutputRendererPlugin;
      const { default: Renderer } = await plugin.loadComponent();
      const { unmount } = render(
        <Renderer
          kind={fixture.kind}
          name={fixture.kind.toLowerCase()}
          value={fixture.value}
          check={fixture.check ?? null}
          apiBaseUrl="http://127.0.0.1:4310"
        />,
      );
      const root = screen.getByTestId(fixture.testId);
      expect(root.textContent).toContain(fixture.expected);
      if (fixture.check !== undefined) {
        expect(root.textContent).toContain('Missing sign-off');
      }
      unmount();
    }
  });

  it('renders Asset, Workspace, and Text fallback values across Text, Verdict, and Data renderers', async () => {
    const assetValue: FlowValue = {
      Asset: { hash: 'aabbccdd11223344', kind: 'Image', mime: 'image/png', size_bytes: 2048, filename: 'report.png', producer_node: 'node_1' },
    };
    const workspaceValue: FlowValue = {
      Workspace: { repo_root: '/workspace/app', commit_sha: 'abcdef1234567890abcdef1234567890abcdef12', hidden_ref: 'refs/flows/run_1/node_1/iter_1' },
    };
    const cases: readonly { readonly kind: OutputKind; readonly value: FlowValue; readonly testId: string; readonly expected: string }[] = [
      { kind: 'Text', value: assetValue, testId: 'output-renderer-text', expected: 'report.png' },
      { kind: 'Text', value: workspaceValue, testId: 'output-renderer-text', expected: '/workspace/app · abcdef123456' },
      { kind: 'Verdict', value: assetValue, testId: 'output-renderer-verdict', expected: 'report.png' },
      { kind: 'Verdict', value: workspaceValue, testId: 'output-renderer-verdict', expected: '/workspace/app · abcdef123456' },
      { kind: 'Data', value: assetValue, testId: 'output-renderer-data', expected: 'report.png' },
      { kind: 'Data', value: workspaceValue, testId: 'output-renderer-data', expected: '/workspace/app · abcdef123456' },
      { kind: 'Data', value: { Text: 'Plain fallback summary' }, testId: 'output-renderer-data', expected: 'Plain fallback summary' },
    ];
    for (const entry of cases) {
      const plugin = STARTER_OUTPUT_RENDERER_PLUGINS.find((p) => p.kind === entry.kind);
      expect(plugin).toBeDefined();
      if (plugin === undefined) continue;
      const { default: Renderer } = await plugin.loadComponent();
      const { unmount } = render(
        <Renderer kind={entry.kind} name={entry.kind.toLowerCase()} value={entry.value} check={null} apiBaseUrl="http://127.0.0.1:4310" />,
      );
      expect(screen.getByTestId(entry.testId).textContent).toContain(entry.expected);
      unmount();
    }
  });

  it('VerdictOutputRenderer shows a badge only from the typed verdict { passed, reason }', async () => {
    const plugin = STARTER_OUTPUT_RENDERER_PLUGINS.find((p) => p.kind === 'Verdict');
    expect(plugin).toBeDefined();
    if (plugin === undefined) return;
    const { default: Renderer } = await plugin.loadComponent();
    const show = (value: FlowValue) => render(
      <Renderer kind="Verdict" name="review_verdict" value={value} check={null} apiBaseUrl="http://127.0.0.1:4310" />,
    );
    const rejected = show({ Json: { passed: false, reason: 'Two blocking issues remain.' } });
    expect(rejected.container.innerHTML).not.toMatch(
      /\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)-|#[0-9a-fA-F]{3,8}|\bdark:|transition-all/,
    );
    expect(screen.getByTestId('verdict-badge').textContent).toBe('rejected');
    expect(screen.getByTestId('verdict-summary').textContent).toContain('Two blocking issues remain.');
    rejected.unmount();

    const approved = show({ Json: { passed: true, reason: 'All checks passed.' } });
    expect(screen.getByTestId('verdict-badge').textContent).toBe('approved');
    approved.unmount();

    // Words and a `verdict` key are never read as an outcome.
    for (const value of [{ Text: 'failed' }, { Json: { verdict: 'approved' } }, { Json: { passed: 'yes' } }] satisfies FlowValue[]) {
      const view = show(value);
      expect(screen.queryByTestId('verdict-badge')).toBeNull();
      view.unmount();
    }
  });

  it('DataOutputRenderer renders structured key, type, and value table for JSON objects', async () => {
    const plugin = STARTER_OUTPUT_RENDERER_PLUGINS.find((p) => p.kind === 'Data');
    expect(plugin).toBeDefined();
    if (plugin === undefined) return;
    const { default: Renderer } = await plugin.loadComponent();
    const { container } = render(
      <Renderer
        kind="Data"
        name="metrics"
        value={{
          Json: {
            score: 94,
            passed: true,
            tags: ['fast', 'clean'],
          },
        }}
        check={null}
        apiBaseUrl="http://127.0.0.1:4310"
      />,
    );
    expect(container.innerHTML).not.toMatch(
      /\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)-|#[0-9a-fA-F]{3,8}|\bdark:|transition-all/,
    );
    const table = screen.getByTestId('data-output-table');
    expect(table.textContent).toContain('Key');
    expect(table.textContent).toContain('Type');
    expect(table.textContent).toContain('Value');
    expect(screen.getByTestId('data-output-row-score').textContent).toContain('number');
    expect(screen.getByTestId('data-output-row-score').textContent).toContain('94');
    expect(screen.getByTestId('data-output-row-passed').textContent).toContain('yes / no');
    expect(screen.getByTestId('data-output-row-passed').textContent).toContain('Yes');
    expect(screen.getByTestId('data-output-row-tags').textContent).toContain('list');
  });

  it('shows current roster agent, No agent chosen, and Unknown agent with id in NodeInspectorDrawer details', () => {
    const cases: readonly { id: string; agentId: string | null; roster: readonly AgentProfile[]; expected: string; unknownId?: string }[] = [
      { id: 'n_live', agentId: 'agt_live', roster: [makeRosterAgent('agt_live', 'Current Name', 'Lead Reviewer')], expected: 'Current Name' },
      { id: 'n_empty', agentId: null, roster: [], expected: 'No agent chosen' },
      { id: 'n_missing', agentId: 'agt_gone_77', roster: [], expected: 'Unknown agent', unknownId: 'agt_gone_77' },
    ];
    for (const c of cases) {
      const node: FlowNode = { ...makeHarnessNode(c.id, 'Stale Label', c.agentId), kind: { Agent: { agent_id: c.agentId, overrides: null, output_globs: [] } } };
      const { unmount } = render(
        <NodeInspectorDrawer node={node} runtime={undefined} logs={[]} apiBaseUrl="http://127.0.0.1:4310" onClose={(): void => undefined} rosterAgents={c.roster} />,
      );
      fireEvent.click(screen.getByTestId('inspector-tab-details'));
      expect(screen.getByTestId('inspector-agent-name').textContent).toContain(c.expected);
      if (c.unknownId !== undefined) {
        expect(screen.getByTestId('inspector-agent-unknown-id').textContent).toBe(c.unknownId);
      }
      unmount();
    }
  });

  it('renders all four ComposedSystemPrompt origin labels and source badges from nodeSnapshot and runtime without DESIGN.md violations', () => {
    const composedPrompt: ComposedSystemPrompt = {
      parts: [
        { origin: 'AgentSystem', source: 'Architect', content: 'Always verify invariants.' },
        { origin: 'ProjectInstruction', source: 'Prometheon', content: 'Enforce strict contracts.' },
        { origin: 'ProjectFolders', source: '2 linked folders', content: '## Project Folders\nRoot: /repo' },
        { origin: 'SkillsAndRules', source: 'rust-style', content: 'Prefer pure functions.' },
        { origin: 'SkillsAndRules', source: null, content: 'Fallback rule without source label.' },
      ],
      rendered: 'Always verify invariants.\n\nEnforce strict contracts.',
    };
    const node = makeHarnessNode('node_architect', 'Architect');
    const nodeSnapshot: NodeExecutionSnapshot = {
      node_id: node.id,
      status: 'Succeeded',
      iteration: 1,
      token_usage: { input_tokens: 100, output_tokens: 50 },
      quota_status: 'Healthy',
      break_reason: null,
      outputs: {},
      log_asset: null,
      error: null,
      composed_prompt: composedPrompt,
    };

    const { rerender, unmount } = render(
      <NodeInspectorDrawer
        node={node}
        runtime={undefined}
        logs={[]}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={(): void => undefined}
        nodeSnapshot={nodeSnapshot}
      />,
    );

    fireEvent.click(screen.getByTestId('inspector-tab-details'));

    const panel = screen.getByTestId('inspector-prompt-sources-panel');
    expect(screen.getByTestId('prompt-sources-system-0-origin').textContent).toBe('Agent');
    expect(screen.getByTestId('prompt-sources-system-0-source').textContent).toBe('Architect');
    expect(screen.getByTestId('prompt-sources-system-1-origin').textContent).toBe('Project');
    expect(screen.getByTestId('prompt-sources-system-1-source').textContent).toBe('Prometheon');
    expect(screen.getByTestId('prompt-sources-system-2-origin').textContent).toBe('Project');
    expect(screen.getByTestId('prompt-sources-system-2-source').textContent).toBe('2 linked folders');
    expect(screen.getByTestId('prompt-sources-system-3-origin').textContent).toBe('Library skill');
    expect(screen.getByTestId('prompt-sources-system-3-source').textContent).toBe('rust-style');
    expect(screen.getByTestId('prompt-sources-system-4-origin').textContent).toBe('Library skill');
    expect(screen.queryByTestId('prompt-sources-system-4-source')).toBeNull();
    expect(screen.queryByTestId('prompt-sources-main')).toBeNull();
    expect(panel.textContent).toContain('Prefer pure functions.');

    // Verify zero DESIGN.md token violations in rendered markup
    const html = panel.innerHTML;
    expect(html).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
    expect(html).not.toMatch(/\b(?:bg|text|border)-(?:zinc|slate|gray|neutral|black|white)-|\bdark:|transition-all/);

    // Also verify reading composed_prompt directly from runtime when nodeSnapshot is absent
    const runtimeWithPrompt: NodeRuntimeState & { readonly composed_prompt: ComposedSystemPrompt } = {
      nodeId: node.id,
      status: 'Succeeded',
      iteration: 1,
      tokenUsage: { input_tokens: 100, output_tokens: 50 },
      quotaStatus: 'Healthy',
      breakReason: null,
      outputs: {},
      logAsset: null,
      error: null,
      composed_prompt: composedPrompt,
    };
    rerender(
      <NodeInspectorDrawer
        node={node}
        runtime={runtimeWithPrompt}
        logs={[]}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={(): void => undefined}
      />,
    );
    expect(screen.getByTestId('prompt-sources-system-0-origin').textContent).toBe('Agent');
    expect(screen.getByTestId('prompt-sources-system-3-origin').textContent).toBe('Library skill');
    expect(screen.getByTestId('prompt-sources-system-3-source').textContent).toBe('rust-style');
    unmount();
  });
});
