import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  createDefaultPortsForKind,
  createPluginRegistry,
} from '@prometheon/contracts';
import type {
  AssetHandle,
  FlowNode,
  FlowValue,
  GitSnapshot,
  LogLineEntry,
  NodeKind,
  NodeKindTag,
  NodePlugin,
  NodeRuntimeState,
  OutputCheckResult,
  OutputKind,
} from '@prometheon/contracts';
import { setThemePreference } from '@prometheon/ui';
import {
  STARTER_INSPECTOR_PLUGINS,
  STARTER_OUTPUT_RENDERER_PLUGINS,
  dataOutputRendererPlugin,
  defaultOutputRendererPlugin,
  extractAssetHandles,
  extractWorkspaceSnapshots,
  formatBytes,
  nodeInspectorPlugin,
  summarizeUnifiedDiff,
  textOutputRendererPlugin,
  verdictOutputRendererPlugin,
} from './index';
import {
  NodeInspectorDrawer,
  XtermLogViewer,
  buildTerminalPalette,
  formatBreakReason,
  formatLogChunkForXterm,
  formatLogsForClipboard,
} from './drawer';

afterEach(() => {
  cleanup();
  setThemePreference('light');
  vi.restoreAllMocks();
});

function makeHarnessNode(id: string, label: string): FlowNode {
  const kind: NodeKind = {
    Harness: {
      cli_bin: 'codex',
      args_template: ['exec', '--json'],
      prompt_template: 'Fix failing unit tests in crates/flow-engine.',
      output_globs: ['target/test-report.txt'],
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

    const { rerender } = render(
      <NodeInspectorDrawer
        node={node}
        runtime={runtime}
        logs={initialLogs}
        apiBaseUrl={apiBaseUrl}
        onClose={onClose}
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

    // 3. Switch to Details tab
    fireEvent.click(screen.getByTestId('inspector-tab-details'));
    expect(screen.getByTestId('inspector-node-metadata').textContent).toContain(
      'node_coder',
    );
    expect(screen.getByTestId('inspector-kind-metadata').textContent).toContain(
      'codex',
    );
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

  it('supports dual-theme XtermLogViewer palettes, clipboard copy, and smart bottom-pinned auto-scroll', async () => {
    const lightPalette = buildTerminalPalette('light');
    const darkPalette = buildTerminalPalette('dark');

    expect(lightPalette.background).toBe('rgb(240, 242, 245)');
    expect(lightPalette.foreground).toBe('rgb(17, 19, 24)');
    expect(darkPalette.background).toBe('rgb(12, 14, 19)');
    expect(darkPalette.foreground).toBe('rgb(241, 243, 247)');

    for (const colorValue of [
      ...Object.values(lightPalette),
      ...Object.values(darkPalette),
    ]) {
      expect(String(colorValue).startsWith('#')).toBe(false);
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
});

function makeStubNodePlugin(kind: NodeKindTag): NodePlugin {
  return {
    kind,
    displayName: kind,
    description: '',
    accentClass: '',
    createDefaultNode: (id, position) => ({
      id,
      label: kind,
      position,
      kind: { Start: {} },
      inputs: [],
      outputs: [],
    }),
    getPorts: () => ({ inputs: [], outputs: [] }),
    CardComponent: () => null,
  };
}

function makeOutputTestRegistry() {
  const nodePlugins = (
    ['Start', 'End', 'Input', 'Harness', 'LoopController'] as const
  ).map(makeStubNodePlugin);
  return createPluginRegistry(nodePlugins, STARTER_INSPECTOR_PLUGINS, {
    outputRenderers: STARTER_OUTPUT_RENDERER_PLUGINS,
    defaultOutputRenderer: defaultOutputRendererPlugin,
  });
}

describe('output renderer plugins', () => {
  it('resolves lazy renderers for Text, Data, and Verdict and plain fallback for other kinds', async () => {
    const registry = makeOutputTestRegistry();

    expect(registry.getOutputRenderer('Text')).toBe(textOutputRendererPlugin);
    expect(registry.getOutputRenderer('Data')).toBe(dataOutputRendererPlugin);
    expect(registry.getOutputRenderer('Verdict')).toBe(
      verdictOutputRendererPlugin,
    );

    const fallbackKinds: readonly OutputKind[] = [
      'Any',
      'Code',
      'Asset',
      'Cards',
    ];
    for (const kind of fallbackKinds) {
      expect(registry.getOutputRenderer(kind)).toBe(
        defaultOutputRendererPlugin,
      );
    }

    const [textMod, dataMod, verdictMod, plainMod] = await Promise.all([
      textOutputRendererPlugin.loadComponent(),
      dataOutputRendererPlugin.loadComponent(),
      verdictOutputRendererPlugin.loadComponent(),
      defaultOutputRendererPlugin.loadComponent(),
    ]);

    expect(typeof textMod.default).toBe('function');
    expect(typeof dataMod.default).toBe('function');
    expect(typeof verdictMod.default).toBe('function');
    expect(typeof plainMod.default).toBe('function');
    expect(new Set([textMod.default, dataMod.default, verdictMod.default, plainMod.default]).size).toBe(4);
  });

  it('renders one fixture per OutputKind through the registered lazy renderer', async () => {
    const registry = makeOutputTestRegistry();
    const apiBaseUrl = 'http://127.0.0.1:4310';

    const sampleAsset: AssetHandle = {
      hash: 'aabbccdd11223344556677889900aabb',
      kind: 'Image',
      mime: 'image/png',
      size_bytes: 18_432,
      filename: 'diagram.png',
      producer_node: 'node_step_asset',
    };

    const sampleDiff: AssetHandle = {
      hash: 'ffeeddcc99887766554433221100ffed',
      kind: 'Code',
      mime: 'text/x-diff',
      size_bytes: 1_536,
      filename: 'step.patch',
      producer_node: 'node_step_code',
    };

    const fixtures: readonly {
      readonly kind: OutputKind;
      readonly name: string;
      readonly value: FlowValue;
      readonly check: OutputCheckResult | null;
      readonly expectedRootTestId: string;
      readonly expectedSubstrings: readonly string[];
    }[] = [
      {
        kind: 'Text',
        name: 'release_summary',
        value: {
          Text: 'Completed schema validation.\nUpdated documentation links.',
        },
        check: { findings: [] },
        expectedRootTestId: 'output-renderer-text',
        expectedSubstrings: [
          'release_summary',
          'Text',
          'Passed',
          'Completed schema validation.',
          '2 lines',
        ],
      },
      {
        kind: 'Data',
        name: 'benchmark_metrics',
        value: {
          Json: {
            suite: 'unit',
            passed: true,
            duration_ms: 420,
            suites: [
              { name: 'contracts', tests: 14, ok: true },
              { name: 'inspectors', tests: 9, ok: true },
            ],
          },
        },
        check: null,
        expectedRootTestId: 'output-renderer-data',
        expectedSubstrings: [
          'benchmark_metrics',
          'Data',
          'unit',
          '420',
          'contracts',
          '4 fields',
        ],
      },
      {
        kind: 'Verdict',
        name: 'review_verdict',
        value: {
          Json: {
            verdict: 'changes_requested',
            summary: 'One edge case needs handling before approval.',
            criteria: [
              { label: 'Types pass', passed: true },
              {
                label: 'Empty input handled',
                passed: false,
                detail: 'Missing null guard on empty payload.',
              },
            ],
            issues: ['Add empty-value assertion to unit test.'],
            round: 2,
          },
        },
        check: {
          findings: [
            {
              severity: 'warning',
              message: 'Optional summary exceeded 120 chars',
              path: '$.summary',
            },
          ],
        },
        expectedRootTestId: 'output-renderer-verdict',
        expectedSubstrings: [
          'review_verdict',
          'Verdict',
          'Changes requested',
          'One edge case needs handling before approval.',
          'Types pass',
          'Empty input handled',
          'Add empty-value assertion to unit test.',
          '1 warning',
          '$.summary',
        ],
      },
      {
        kind: 'Any',
        name: 'general_notes',
        value: { Text: 'Collected workspace context notes.' },
        check: null,
        expectedRootTestId: 'output-renderer-plain',
        expectedSubstrings: [
          'general_notes',
          'Any',
          'Collected workspace context notes.',
        ],
      },
      {
        kind: 'Code',
        name: 'workspace_patch',
        value: {
          Workspace: {
            repo_root: '/workspace/demo',
            commit_sha: '1234567890abcdef1234567890abcdef12345678',
            hidden_ref: 'refs/flows/run_1/node_1/iter_1',
            diff_asset: sampleDiff,
          },
        },
        check: null,
        expectedRootTestId: 'output-renderer-plain',
        expectedSubstrings: [
          'workspace_patch',
          'Code',
          '/workspace/demo',
          '1234567890ab',
          'step.patch',
        ],
      },
      {
        kind: 'Asset',
        name: 'architecture_diagram',
        value: { Asset: sampleAsset },
        check: null,
        expectedRootTestId: 'output-renderer-plain',
        expectedSubstrings: [
          'architecture_diagram',
          'Asset',
          'diagram.png',
          'image/png',
          '18.0 KB',
        ],
      },
      {
        kind: 'Cards',
        name: 'work_items',
        value: {
          Json: [
            { code: 'C-1', title: 'Register output renderer plugins' },
          ],
        },
        check: null,
        expectedRootTestId: 'output-renderer-plain',
        expectedSubstrings: [
          'work_items',
          'Cards',
          'C-1',
          'Register output renderer plugins',
        ],
      },
    ];

    for (const fixture of fixtures) {
      const plugin = registry.getOutputRenderer(fixture.kind);
      expect(plugin).toBeDefined();
      if (plugin === undefined) {
        continue;
      }
      const { default: Renderer } = await plugin.loadComponent();
      const { unmount } = render(
        <Renderer
          kind={fixture.kind}
          name={fixture.name}
          value={fixture.value}
          check={fixture.check}
          apiBaseUrl={apiBaseUrl}
        />,
      );

      const root = screen.getByTestId(fixture.expectedRootTestId);
      for (const expected of fixture.expectedSubstrings) {
        expect(root.textContent).toContain(expected);
      }

      if (fixture.kind === 'Data') {
        expect(screen.getByTestId('data-output-table')).toBeTruthy();
        fireEvent.click(screen.getByTestId('data-output-mode-json'));
        expect(screen.getByTestId('data-output-raw-json').textContent).toContain(
          '"duration_ms": 420',
        );
        fireEvent.click(screen.getByTestId('data-output-mode-formatted'));
        expect(screen.getByTestId('data-output-formatted')).toBeTruthy();
      }

      if (fixture.kind === 'Asset') {
        expect(screen.getByTestId('output-asset-link').getAttribute('href')).toBe(
          `${apiBaseUrl}/api/assets/${sampleAsset.hash}`,
        );
      }

      if (fixture.kind === 'Code') {
        expect(
          screen.getByTestId('output-workspace-diff-link').getAttribute('href'),
        ).toBe(`${apiBaseUrl}/api/assets/${sampleDiff.hash}`);
      }

      unmount();
    }
  });

  it('handles empty and skipped values, failed checks, JSON-in-text data, and approve/reject verdicts', async () => {
    const [{ default: TextRenderer }, { default: DataRenderer }, { default: VerdictRenderer }] =
      await Promise.all([
        textOutputRendererPlugin.loadComponent(),
        dataOutputRendererPlugin.loadComponent(),
        verdictOutputRendererPlugin.loadComponent(),
      ]);

    const { rerender } = render(
      <TextRenderer
        kind="Text"
        name="spec_doc"
        value={null}
        check={{
          findings: [
            {
              severity: 'error',
              message: 'Expected file missing',
              path: 'docs/spec.md',
            },
          ],
        }}
        apiBaseUrl="http://127.0.0.1:4310"
      />,
    );

    expect(screen.getByTestId('output-empty-state').textContent).toContain(
      'No output submitted.',
    );
    expect(screen.getByTestId('output-check-status').textContent).toBe(
      '1 error',
    );
    expect(screen.getByTestId('output-check-findings').textContent).toContain(
      'Expected file missing',
    );
    expect(screen.getByTestId('output-check-findings').textContent).toContain(
      'docs/spec.md',
    );

    rerender(
      <TextRenderer
        kind="Text"
        name="spec_doc"
        value="Skip"
        check={null}
        apiBaseUrl="http://127.0.0.1:4310"
      />,
    );
    expect(screen.getByTestId('output-skipped-state').textContent).toContain(
      'Output was skipped.',
    );

    rerender(
      <DataRenderer
        kind="Data"
        name="parsed_payload"
        value={{ Text: '{"passed":true,"count":3}' }}
        check={null}
        apiBaseUrl="http://127.0.0.1:4310"
      />,
    );
    expect(screen.getByTestId('data-output-fields').textContent).toContain(
      'passed',
    );
    expect(screen.getByTestId('data-output-summary').textContent).toContain(
      'Parsed from text',
    );

    rerender(
      <VerdictRenderer
        kind="Verdict"
        name="gate_result"
        value={{ Text: 'APPROVE: All checks passed.' }}
        check={null}
        apiBaseUrl="http://127.0.0.1:4310"
      />,
    );
    expect(screen.getByTestId('verdict-outcome-badge').textContent).toBe(
      'Approved',
    );
    expect(screen.getByTestId('verdict-output-summary').textContent).toBe(
      'All checks passed.',
    );

    rerender(
      <VerdictRenderer
        kind="Verdict"
        name="gate_result"
        value={{ Json: { approved: false, reason: 'Regression detected.' } }}
        check={null}
        apiBaseUrl="http://127.0.0.1:4310"
      />,
    );
    expect(screen.getByTestId('verdict-outcome-badge').textContent).toBe(
      'Rejected',
    );
    expect(screen.getByTestId('verdict-output-summary').textContent).toBe(
      'Regression detected.',
    );
  });
});
