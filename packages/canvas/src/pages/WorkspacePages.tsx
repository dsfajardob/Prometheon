import type { ReactElement } from 'react';
import type { FlowId, FlowSummary } from '@prometheon/contracts';
import {
  formatBreakReason,
  useRunTelemetryStore,
} from '@prometheon/domain';
import type { AppPage, ProjectEntry } from '@prometheon/domain';
import {
  Badge,
  Button,
  NodeStatusBadge,
  Panel,
  RunStatusBadge,
  TokenChip,
} from '@prometheon/ui';
import {
  Activity,
  ArrowRight,
  BookOpen,
  Bot,
  Boxes,
  Cpu,
  Eye,
  FolderGit2,
  GitBranch,
  Home,
  Layers,
  LayoutDashboard,
  Repeat,
  ShieldCheck,
  Terminal,
  Workflow,
} from 'lucide-react';

export interface WorkspacePagesProps {
  readonly activePage: Exclude<AppPage, 'flows'>;
  readonly activeProject: ProjectEntry | undefined;
  readonly savedFlows: readonly FlowSummary[];
  readonly onOpenFlows: () => void;
  readonly onLoadTemplate: (template: 'parallel' | 'loop') => void;
  readonly onSelectFlow: (flowId: FlowId) => void;
}

interface HarnessCatalogEntry {
  readonly id: string;
  readonly name: string;
  readonly transport: string;
  readonly description: string;
}

const HOST_CLI_HARNESSES: readonly HarnessCatalogEntry[] = [
  {
    id: 'claude',
    name: 'claude',
    transport: 'Headless JSON / PTY',
    description:
      'Inherits local Claude CLI login, terminal environment, and OS keychain.',
  },
  {
    id: 'codex',
    name: 'codex',
    transport: 'Headless JSON / PTY',
    description:
      'Executes Codex CLI directly inside isolated per-branch git worktrees.',
  },
  {
    id: 'agy',
    name: 'agy',
    transport: 'ACP / PTY',
    description:
      'Agent Client Protocol & PTY harness with structured telemetry capture.',
  },
  {
    id: 'pi',
    name: 'pi',
    transport: 'PTY / Stream',
    description:
      'Local CLI coding agent inheriting active host shell subscriptions.',
  },
  {
    id: 'hermes',
    name: 'hermes',
    transport: 'ACP / PTY',
    description:
      'Local host orchestration CLI with deterministic worktree snapshots.',
  },
];

function HomePage(props: {
  readonly activeProject: ProjectEntry | undefined;
  readonly savedFlows: readonly FlowSummary[];
  readonly onOpenFlows: () => void;
  readonly onLoadTemplate: (template: 'parallel' | 'loop') => void;
  readonly onSelectFlow: (flowId: FlowId) => void;
}): ReactElement {
  const {
    activeProject,
    savedFlows,
    onOpenFlows,
    onLoadTemplate,
    onSelectFlow,
  } = props;

  return (
    <main
      data-testid="page-home"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto bg-slate-950 p-8"
    >
      <div className="mx-auto max-w-5xl space-y-6">
        <header className="flex flex-wrap items-start justify-between gap-4 border-b border-slate-800/80 pb-6">
          <div className="space-y-2">
            <div className="flex items-center gap-2">
              <span
                aria-hidden="true"
                className="flex h-8 w-8 items-center justify-center rounded-lg border border-cyan-500/40 bg-cyan-500/15 text-cyan-300"
              >
                <Home className="h-4 w-4" />
              </span>
              <h1 className="text-xl font-semibold tracking-tight text-slate-100">
                Prometheon Workbench
              </h1>
            </div>
            <p className="max-w-2xl text-sm text-slate-400">
              Orchestrate host-native CLI LLM harnesses and bounded cyclic
              execution graphs across isolated git worktrees.
            </p>
          </div>

          <Badge tone="success" testId="home-zero-credential-pill">
            <ShieldCheck className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
            <span>Host-Native · Zero Stored Credentials</span>
          </Badge>
        </header>

        <div className="grid grid-cols-1 gap-4 lg:grid-cols-3">
          <Panel
            title="Active Project"
            className="lg:col-span-2"
            testId="home-active-project"
          >
            <div className="flex items-start gap-3">
              <span
                aria-hidden="true"
                className="flex h-10 w-10 shrink-0 items-center justify-center rounded-lg border border-cyan-500/35 bg-cyan-500/10 text-cyan-300"
              >
                <FolderGit2 className="h-5 w-5" />
              </span>
              <div className="min-w-0 flex-1 space-y-1">
                <div className="flex flex-wrap items-center gap-2">
                  <h2 className="text-sm font-semibold text-slate-100">
                    {activeProject?.name ?? 'Current Workspace'}
                  </h2>
                  {activeProject?.isDefault === true ? (
                    <Badge tone="neutral">Default</Badge>
                  ) : (
                    <Badge tone="info">Local Repo</Badge>
                  )}
                </div>
                <p className="truncate font-mono text-xs text-cyan-300/90">
                  {activeProject?.repoPath ?? '.'}
                </p>
                {activeProject !== undefined &&
                activeProject.description.length > 0 ? (
                  <p className="text-xs text-slate-400">
                    {activeProject.description}
                  </p>
                ) : null}
              </div>
            </div>
          </Panel>

          <Panel title="Quick Actions" testId="home-quick-actions">
            <div className="flex flex-col gap-2">
              <Button
                variant="primary"
                onClick={onOpenFlows}
                testId="home-open-flows"
                className="w-full justify-between"
              >
                <span className="inline-flex items-center gap-1.5">
                  <Workflow className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>Open Flow Editor</span>
                </span>
                <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
              </Button>
              <Button
                variant="secondary"
                onClick={(): void => {
                  onLoadTemplate('parallel');
                }}
                testId="home-template-parallel"
                className="w-full justify-start"
              >
                <GitBranch
                  className="h-3.5 w-3.5 text-sky-400"
                  aria-hidden="true"
                />
                <span>New Parallel Fan-Out</span>
              </Button>
              <Button
                variant="secondary"
                onClick={(): void => {
                  onLoadTemplate('loop');
                }}
                testId="home-template-loop"
                className="w-full justify-start"
              >
                <Repeat
                  className="h-3.5 w-3.5 text-violet-400"
                  aria-hidden="true"
                />
                <span>New Bounded Loop</span>
              </Button>
            </div>
          </Panel>
        </div>

        <Panel title="Recent Saved Flows" testId="home-recent-flows">
          {savedFlows.length === 0 ? (
            <div className="flex items-center justify-between gap-4 py-2">
              <p className="text-xs text-slate-400">
                No saved flows loaded from the daemon yet. Open the Flow Editor
                to save your first graph.
              </p>
              <Button variant="secondary" size="sm" onClick={onOpenFlows}>
                Open Flows
              </Button>
            </div>
          ) : (
            <div className="divide-y divide-slate-800/80">
              {savedFlows.map((flow) => (
                <div
                  key={flow.id}
                  className="flex items-center justify-between gap-3 py-2.5 first:pt-0 last:pb-0"
                >
                  <div className="min-w-0">
                    <div className="truncate text-xs font-semibold text-slate-100">
                      {flow.name}
                    </div>
                    <div className="truncate text-[11px] text-slate-400">
                      {flow.description.length > 0
                        ? flow.description
                        : `${String(flow.node_count)} nodes · ${String(flow.edge_count)} edges`}
                    </div>
                  </div>
                  <Button
                    variant="secondary"
                    size="sm"
                    onClick={(): void => {
                      onSelectFlow(flow.id);
                    }}
                    testId={`home-open-flow-${flow.id}`}
                  >
                    <span>Open</span>
                    <ArrowRight className="h-3 w-3" aria-hidden="true" />
                  </Button>
                </div>
              ))}
            </div>
          )}
        </Panel>
      </div>
    </main>
  );
}

function DashboardActiveRunCard(props: {
  readonly onOpenFlows: () => void;
}): ReactElement | null {
  const activeRunId = useRunTelemetryStore((state) => state.activeRunId);
  const runStatus = useRunTelemetryStore((state) => state.runStatus);
  const totalTokens = useRunTelemetryStore((state) => state.totalTokens);

  if (activeRunId === null) {
    return null;
  }

  return (
    <Panel title="Active Run Telemetry" testId="dashboard-active-run">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex flex-wrap items-center gap-2.5">
          <span className="font-mono text-xs text-slate-300">
            {activeRunId}
          </span>
          {runStatus !== null ? <RunStatusBadge status={runStatus} /> : null}
          <TokenChip
            inputTokens={totalTokens.input_tokens}
            outputTokens={totalTokens.output_tokens}
          />
        </div>
        <Button variant="primary" size="sm" onClick={props.onOpenFlows}>
          <span>Inspect in Flows</span>
          <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
        </Button>
      </div>
    </Panel>
  );
}

function DashboardPage(props: {
  readonly onOpenFlows: () => void;
}): ReactElement {
  return (
    <main
      data-testid="page-dashboard"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto bg-slate-950 p-8"
    >
      <div className="mx-auto max-w-5xl space-y-6">
        <header className="flex flex-wrap items-start justify-between gap-4 border-b border-slate-800/80 pb-6">
          <div className="space-y-2">
            <div className="flex items-center gap-2.5">
              <span
                aria-hidden="true"
                className="flex h-8 w-8 items-center justify-center rounded-lg border border-cyan-500/40 bg-cyan-500/15 text-cyan-300"
              >
                <LayoutDashboard className="h-4 w-4" />
              </span>
              <h1 className="text-xl font-semibold tracking-tight text-slate-100">
                Dashboard
              </h1>
              <Badge tone="accent">Coming Soon</Badge>
            </div>
            <p className="max-w-2xl text-sm text-slate-400">
              Cross-run analytics for token budget burn, deterministic loop
              break reasons, and local CLI subscription quota health.
            </p>
          </div>
          <Button variant="secondary" onClick={props.onOpenFlows}>
            <span>Open Flows</span>
            <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
          </Button>
        </header>

        <DashboardActiveRunCard onOpenFlows={props.onOpenFlows} />

        <div className="grid grid-cols-1 gap-4 md:grid-cols-3">
          <Panel title="Token Budget Burn">
            <p className="text-xs leading-relaxed text-slate-400">
              Aggregated input/output token tracking per flow run and per loop
              iteration cap.
            </p>
          </Panel>
          <Panel title="Loop Break Reasons">
            <p className="text-xs leading-relaxed text-slate-400">
              Historical distribution of data predicates, iteration caps,
              wall-clock timeouts, and rollback snapshots.
            </p>
          </Panel>
          <Panel title="Subscription Quota Health">
            <p className="text-xs leading-relaxed text-slate-400">
              Real-time warnings and backoff metrics parsed directly from host
              CLI harness streams.
            </p>
          </Panel>
        </div>
      </div>
    </main>
  );
}

function WatchPage(props: { readonly onOpenFlows: () => void }): ReactElement {
  const activeRunId = useRunTelemetryStore((state) => state.activeRunId);
  const runStatus = useRunTelemetryStore((state) => state.runStatus);
  const totalTokens = useRunTelemetryStore((state) => state.totalTokens);
  const nodesById = useRunTelemetryStore((state) => state.nodesById);
  const wsState = useRunTelemetryStore((state) => state.wsState);

  const nodeSnapshots = Object.values(nodesById);

  return (
    <main
      data-testid="page-watch"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto bg-slate-950 p-8"
    >
      <div className="mx-auto max-w-5xl space-y-6">
        <header className="flex flex-wrap items-start justify-between gap-4 border-b border-slate-800/80 pb-6">
          <div className="space-y-2">
            <div className="flex items-center gap-2.5">
              <span
                aria-hidden="true"
                className="flex h-8 w-8 items-center justify-center rounded-lg border border-cyan-500/40 bg-cyan-500/15 text-cyan-300"
              >
                <Eye className="h-4 w-4" />
              </span>
              <h1 className="text-xl font-semibold tracking-tight text-slate-100">
                Watch
              </h1>
              {activeRunId !== null ? (
                <Badge tone="info">Live Run</Badge>
              ) : (
                <Badge tone="accent">Coming Soon</Badge>
              )}
            </div>
            <p className="max-w-2xl text-sm text-slate-400">
              Live execution monitor for active node telemetry, loop iterations,
              and host CLI session streams.
            </p>
          </div>
          <Button variant="primary" onClick={props.onOpenFlows}>
            <span>
              {activeRunId !== null ? 'Inspect in Flows' : 'Go to Flows'}
            </span>
            <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
          </Button>
        </header>

        {activeRunId !== null ? (
          <div className="space-y-4">
            <Panel title="Active Run Summary" testId="watch-active-run">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="flex flex-wrap items-center gap-2.5">
                  <Activity
                    className="h-4 w-4 text-cyan-400"
                    aria-hidden="true"
                  />
                  <span className="font-mono text-xs text-slate-200">
                    {activeRunId}
                  </span>
                  {runStatus !== null ? (
                    <RunStatusBadge status={runStatus} />
                  ) : null}
                  <Badge tone="neutral">{`WS: ${wsState}`}</Badge>
                </div>
                <TokenChip
                  inputTokens={totalTokens.input_tokens}
                  outputTokens={totalTokens.output_tokens}
                />
              </div>
            </Panel>

            <Panel title="Per-Node Runtime Status">
              {nodeSnapshots.length === 0 ? (
                <p className="text-xs text-slate-400">
                  Waiting for node execution events...
                </p>
              ) : (
                <div className="overflow-x-auto">
                  <table className="w-full border-collapse text-left text-xs">
                    <thead>
                      <tr className="border-b border-slate-800 text-[10px] uppercase tracking-wider text-slate-400">
                        <th className="py-2 pr-4 font-semibold">Node</th>
                        <th className="py-2 pr-4 font-semibold">Status</th>
                        <th className="py-2 pr-4 font-semibold">Iteration</th>
                        <th className="py-2 pr-4 font-semibold">Tokens</th>
                        <th className="py-2 font-semibold">Break Reason</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-slate-800/70">
                      {nodeSnapshots.map((snapshot) => (
                        <tr key={snapshot.nodeId}>
                          <td className="py-2 pr-4 font-mono text-slate-200">
                            {snapshot.nodeId}
                          </td>
                          <td className="py-2 pr-4">
                            <NodeStatusBadge status={snapshot.status} />
                          </td>
                          <td className="py-2 pr-4 font-mono tabular-nums text-slate-300">
                            {String(snapshot.iteration)}
                          </td>
                          <td className="py-2 pr-4">
                            <TokenChip
                              inputTokens={snapshot.tokenUsage.input_tokens}
                              outputTokens={snapshot.tokenUsage.output_tokens}
                              compact
                            />
                          </td>
                          <td className="py-2 text-slate-400">
                            {snapshot.breakReason !== null
                              ? formatBreakReason(snapshot.breakReason)
                              : '—'}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
            </Panel>
          </div>
        ) : (
          <Panel title="Multi-Run Watch Stream" testId="watch-idle-placeholder">
            <div className="flex flex-col items-start gap-3 py-2">
              <p className="text-xs leading-relaxed text-slate-400">
                No run is currently active. Start a flow from the Flows editor
                to monitor live status, token usage, and per-node loop
                iterations here. Multi-run fleet monitoring is coming soon.
              </p>
              <Button variant="secondary" size="sm" onClick={props.onOpenFlows}>
                <span>Go to Flows</span>
                <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
              </Button>
            </div>
          </Panel>
        )}
      </div>
    </main>
  );
}

function AgentsPage(props: { readonly onOpenFlows: () => void }): ReactElement {
  return (
    <main
      data-testid="page-agents"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto bg-slate-950 p-8"
    >
      <div className="mx-auto max-w-5xl space-y-6">
        <header className="flex flex-wrap items-start justify-between gap-4 border-b border-slate-800/80 pb-6">
          <div className="space-y-2">
            <div className="flex items-center gap-2.5">
              <span
                aria-hidden="true"
                className="flex h-8 w-8 items-center justify-center rounded-lg border border-cyan-500/40 bg-cyan-500/15 text-cyan-300"
              >
                <Bot className="h-4 w-4" />
              </span>
              <h1 className="text-xl font-semibold tracking-tight text-slate-100">
                Agents &amp; Harnesses
              </h1>
              <Badge tone="accent">Coming Soon</Badge>
            </div>
            <p className="max-w-2xl text-sm text-slate-400">
              CLI LLM harnesses execute directly as your local OS user,
              inheriting active terminal sessions, SSH agents, and OS keyrings —
              zero API keys or secrets are ever stored in Prometheon.
            </p>
          </div>
          <Button variant="secondary" onClick={props.onOpenFlows}>
            <span>Configure in Flows</span>
            <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
          </Button>
        </header>

        <Panel title="Supported Host-Native CLI Harnesses">
          <div className="grid grid-cols-1 gap-3 md:grid-cols-2 lg:grid-cols-3">
            {HOST_CLI_HARNESSES.map((harness) => (
              <div
                key={harness.id}
                className="rounded-lg border border-slate-800 bg-slate-950/70 p-3 space-y-1.5"
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="inline-flex items-center gap-1.5 font-mono text-xs font-semibold text-cyan-300">
                    <Terminal className="h-3.5 w-3.5" aria-hidden="true" />
                    <span>{harness.name}</span>
                  </span>
                  <Badge tone="neutral">{harness.transport}</Badge>
                </div>
                <p className="text-[11px] leading-relaxed text-slate-400">
                  {harness.description}
                </p>
              </div>
            ))}
          </div>
        </Panel>

        <Panel title="Coded Agent Workers (Upcoming)">
          <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
            <div className="rounded-lg border border-slate-800 bg-slate-950/70 p-3 space-y-1.5">
              <div className="flex items-center justify-between">
                <span className="inline-flex items-center gap-1.5 font-mono text-xs font-semibold text-slate-100">
                  <Cpu className="h-3.5 w-3.5 text-amber-400" aria-hidden="true" />
                  <span>Bun TypeScript Worker</span>
                </span>
                <Badge tone="accent">Coming Soon</Badge>
              </div>
              <p className="text-[11px] leading-relaxed text-slate-400">
                Local JSON-RPC TypeScript worker processes for custom transforms
                and deterministic verification steps.
              </p>
            </div>
            <div className="rounded-lg border border-slate-800 bg-slate-950/70 p-3 space-y-1.5">
              <div className="flex items-center justify-between">
                <span className="inline-flex items-center gap-1.5 font-mono text-xs font-semibold text-slate-100">
                  <Cpu className="h-3.5 w-3.5 text-emerald-400" aria-hidden="true" />
                  <span>uv Python Worker</span>
                </span>
                <Badge tone="accent">Coming Soon</Badge>
              </div>
              <p className="text-[11px] leading-relaxed text-slate-400">
                Isolated local Python JSON-RPC workers managed via uv without
                containers or cloud credential proxies.
              </p>
            </div>
          </div>
        </Panel>
      </div>
    </main>
  );
}

function LibraryPage(props: {
  readonly onLoadTemplate: (template: 'parallel' | 'loop') => void;
}): ReactElement {
  return (
    <main
      data-testid="page-library"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto bg-slate-950 p-8"
    >
      <div className="mx-auto max-w-5xl space-y-6">
        <header className="flex flex-wrap items-start justify-between gap-4 border-b border-slate-800/80 pb-6">
          <div className="space-y-2">
            <div className="flex items-center gap-2.5">
              <span
                aria-hidden="true"
                className="flex h-8 w-8 items-center justify-center rounded-lg border border-cyan-500/40 bg-cyan-500/15 text-cyan-300"
              >
                <BookOpen className="h-4 w-4" />
              </span>
              <h1 className="text-xl font-semibold tracking-tight text-slate-100">
                Library
              </h1>
              <Badge tone="accent">Coming Soon</Badge>
            </div>
            <p className="max-w-2xl text-sm text-slate-400">
              Starter flow templates ready to launch into the Flows workbench,
              plus upcoming reusable subflows and BLAKE3 CAS asset catalogs.
            </p>
          </div>
        </header>

        <Panel title="Starter Flow Templates">
          <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
            <div className="flex flex-col justify-between gap-4 rounded-lg border border-slate-800 bg-slate-950/75 p-4">
              <div className="space-y-2">
                <div className="flex items-center justify-between gap-2">
                  <span className="inline-flex items-center gap-2 text-sm font-semibold text-slate-100">
                    <GitBranch
                      className="h-4 w-4 text-sky-400"
                      aria-hidden="true"
                    />
                    <span>Parallel Fan-Out</span>
                  </span>
                  <Badge tone="info">DAG</Badge>
                </div>
                <p className="text-xs leading-relaxed text-slate-400">
                  Fans a local Git Workspace out to two parallel Harness nodes
                  running in isolated git worktrees.
                </p>
              </div>
              <Button
                variant="primary"
                size="sm"
                onClick={(): void => {
                  props.onLoadTemplate('parallel');
                }}
                testId="library-load-parallel"
                className="self-start"
              >
                <span>Load Parallel Fan-Out</span>
                <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
              </Button>
            </div>

            <div className="flex flex-col justify-between gap-4 rounded-lg border border-violet-500/35 bg-slate-950/75 p-4">
              <div className="space-y-2">
                <div className="flex items-center justify-between gap-2">
                  <span className="inline-flex items-center gap-2 text-sm font-semibold text-slate-100">
                    <Repeat
                      className="h-4 w-4 text-violet-400"
                      aria-hidden="true"
                    />
                    <span>Bounded Loop</span>
                  </span>
                  <Badge tone="accent">Loop Package Grid</Badge>
                </div>
                <p className="text-xs leading-relaxed text-slate-400">
                  Packages iterative Harness steps inside a snap-to-grid Loop
                  Execution Package with iteration caps, data predicates, and
                  quota-safe rollback refs.
                </p>
              </div>
              <Button
                variant="primary"
                size="sm"
                onClick={(): void => {
                  props.onLoadTemplate('loop');
                }}
                testId="library-load-loop"
                className="self-start"
              >
                <span>Load Bounded Loop</span>
                <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
              </Button>
            </div>
          </div>
        </Panel>

        <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
          <Panel title="Reusable Subflows">
            <div className="flex items-center justify-between gap-2">
              <p className="text-xs text-slate-400">
                Save and share parameterized loop packages and verification
                pipelines across local projects.
              </p>
              <Layers
                className="h-4 w-4 shrink-0 text-slate-600"
                aria-hidden="true"
              />
            </div>
          </Panel>
          <Panel title="CAS Asset Catalog">
            <div className="flex items-center justify-between gap-2">
              <p className="text-xs text-slate-400">
                Browse content-addressed diffs, logs, images, and 3D models
                produced by prior runs.
              </p>
              <Boxes
                className="h-4 w-4 shrink-0 text-slate-600"
                aria-hidden="true"
              />
            </div>
          </Panel>
        </div>
      </div>
    </main>
  );
}

export function WorkspacePages(props: WorkspacePagesProps): ReactElement {
  const {
    activePage,
    activeProject,
    savedFlows,
    onOpenFlows,
    onLoadTemplate,
    onSelectFlow,
  } = props;

  switch (activePage) {
    case 'home':
      return (
        <HomePage
          activeProject={activeProject}
          savedFlows={savedFlows}
          onOpenFlows={onOpenFlows}
          onLoadTemplate={onLoadTemplate}
          onSelectFlow={onSelectFlow}
        />
      );
    case 'dashboard':
      return <DashboardPage onOpenFlows={onOpenFlows} />;
    case 'watch':
      return <WatchPage onOpenFlows={onOpenFlows} />;
    case 'agents':
      return <AgentsPage onOpenFlows={onOpenFlows} />;
    case 'library':
      return <LibraryPage onLoadTemplate={onLoadTemplate} />;
    default:
      return activePage satisfies never;
  }
}
