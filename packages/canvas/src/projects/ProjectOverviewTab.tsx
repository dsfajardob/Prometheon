import { useContext, useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentId,
  AgentProfile,
  DashboardResponse,
  DashboardRow,
  FlowGraph,
  HarnessOverview,
  Project,
  ProjectFlowView,
  Session,
  SessionId,
  SessionViewTab,
  UsageTotals,
} from '@prometheon/contracts';
import {
  createUsageApiClient,
  moneyFigureParts,
  projectRowSessions,
  tokensShownParts,
  useNavigationStore,
} from '@prometheon/domain';
import type { FigureParts, ProjectWorkspaceTab, UsageApiClient } from '@prometheon/domain';
import {
  Badge,
  Button,
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  Icon,
  PageContainer,
  SectionHeading,
  StatTile,
  formatDate,
  formatNumber,
  part,
  useI18n,
} from '@prometheon/ui';
import type { Locale } from '@prometheon/ui';
import { SessionFailureLine } from '../session/SessionFailureBanner';
import { figureText, moneyFiguresIn } from '../dashboard/consumptionWords';
import {
  DashboardClientContext,
  FolderUsageLine,
  useDashboardRead,
  useFolderUsage,
} from '../dashboard/dashboardLinks';
import { isTopSession } from '../home/SessionsInside';
import { formatCompactTokens } from '../home/homeFormat';
import { resolveApiBaseUrl } from '../origin';
import { describeSessionRounds } from '../session/describeSessionRounds';
import {
  formatSessionStand,
  formatSessionStatusLabel,
  getSessionStatusTone,
} from '../session/sessionFormatters';
import { FolderUnavailableNote } from '../workspace/FolderUnavailableNote';
import { formatUtcTimestamp, getFolderAccessMeta } from '../workspace/shared';
import type { MessageKey, StatTileTone } from '@prometheon/ui';
import { UNKNOWN_FIGURE, countFigure, figureOfParts, figuresToDraw, moneyFigure, ratioFigure } from '../figureSignal';
import type { Figure } from '../figureSignal';

const THIRTY_DAYS_MS = 30 * 86_400_000;
const OVERVIEW_SESSION_LIMIT = 6;

export interface ProjectOverviewTabProps {
  readonly project: Project;
  readonly sessions: readonly Session[];
  readonly agents: readonly AgentProfile[];
  readonly harnesses: readonly HarnessOverview[];
  readonly projectFlows: readonly ProjectFlowView[];
  readonly flows?: readonly FlowGraph[] | undefined;
  readonly onSelectTab: (tab: ProjectWorkspaceTab) => void;
  readonly onOpenSession?:
    | ((sessionId: SessionId, tab?: SessionViewTab) => void)
    | undefined;
  readonly onStartSession?: (() => void) | undefined;
  readonly usageClient?: UsageApiClient | undefined;
}

interface UsedProjectFlow {
  readonly id: string;
  readonly name: string;
  readonly summary: string;
  readonly sessions: number;
  readonly runs: number;
  readonly readyToRun: boolean | null;
  readonly lastUsedAtUtcMs: number;
}

interface MergedProjectAgent {
  readonly id: AgentId;
  readonly name: string;
  readonly role: string | null;
  readonly harnessLabel: string | null;
  readonly model: string | null;
  readonly scope: 'project' | 'global' | 'historical';
  readonly runs: number;
  readonly sessions: number;
  readonly turnExecutions: number;
  readonly tokensText: string | null;
  readonly moneyText: string | null;
  readonly lastRunAtUtcMs: number | null;
  readonly usedInRuns: boolean;
}

function formatDurationMs(durationMs: number, locale: Locale): string {
  if (!Number.isFinite(durationMs) || durationMs <= 0) return '0s';
  const totalSeconds = Math.round(durationMs / 1000);
  if (totalSeconds < 60) return `${formatNumber(totalSeconds, locale)}s`;
  const totalMinutes = Math.round(totalSeconds / 60);
  if (totalMinutes < 60) return `${formatNumber(totalMinutes, locale)}m`;
  const hours = Math.floor(totalMinutes / 60);
  const mins = totalMinutes % 60;
  return mins > 0
    ? `${formatNumber(hours, locale)}h ${formatNumber(mins, locale)}m`
    : `${formatNumber(hours, locale)}h`;
}

function describeAgentRuntime(
  agent: AgentProfile,
  harnessNames: ReadonlyMap<string, string>,
): { readonly harnessLabel: string; readonly model: string | null } {
  switch (agent.runtime.runtime_kind) {
    case 'cli_harness': {
      const provider = agent.runtime.provider;
      const harnessLabel = harnessNames.get(provider) ?? provider;
      const model = agent.runtime.model.trim().length > 0 ? agent.runtime.model : null;
      return { harnessLabel, model };
    }
    case 'custom_program':
      return {
        harnessLabel: agent.runtime.recognized_framework ?? agent.runtime.source_path,
        model: null,
      };
    default:
      return agent.runtime satisfies never;
  }
}

function useProjectUsageTotals(
  projectId: string,
  explicitClient: UsageApiClient | undefined,
): UsageTotals | null {
  const dashboardClient = useContext(DashboardClientContext);
  const shouldRead = explicitClient !== undefined || dashboardClient !== null;
  const resolvedClient = useMemo<UsageApiClient | null>(
    () => (shouldRead ? (explicitClient ?? createUsageApiClient(resolveApiBaseUrl())) : null),
    [explicitClient, shouldRead],
  );
  const [read, setRead] = useState<{
    readonly projectId: string;
    readonly totals: UsageTotals;
  } | null>(null);

  useEffect(() => {
    const loadTotals = resolvedClient?.usageTotals;
    if (loadTotals === undefined) return undefined;
    let live = true;
    const since = Date.now() - THIRTY_DAYS_MS;
    loadTotals(since, projectId).then(
      (totals) => {
        if (live) setRead({ projectId, totals });
      },
      () => undefined,
    );
    return (): void => {
      live = false;
    };
  }, [resolvedClient, projectId]);

  return read?.projectId === projectId ? read.totals : null;
}

/** A metric tile before the quiet-number rule decides whether it is drawn. */
interface OverviewTile {
  readonly key: string;
  readonly label: string;
  readonly figure: Figure;
  readonly value: string;
  readonly valueTestId: string;
  readonly tone?: StatTileTone | undefined;
}

/** The project's last 30 days in a fixed order: tokens, run time, tool calls, checked outputs, then money once priced. */
function projectUsageTiles(
  r: DashboardResponse | null,
  usage: UsageTotals | null,
  locale: Locale,
  t: (key: MessageKey) => string,
): readonly OverviewTile[] {
  const ran = usage !== null && usage.invocations > 0 ? usage : null;
  const tokens: FigureParts | null = r === null
    ? null
    : r.runs == null ? { kind: 'value', amount: r.tokens.current } : tokensShownParts(Math.round(r.tokens.current), r.runs, r.tokens_not_reported);
  const money = r?.money == null ? null : moneyFigureParts(r.money, r.runs ?? 0);
  const moneyWords = r?.money == null ? null : moneyFiguresIn(r.money, r.runs ?? 0, locale);
  // An older daemon gives no money breakdown: whether a run was priced is unknown, so no money is drawn.
  const moneyTile = (key: 'billed' | 'apiEquivalent', label: MessageKey): OverviewTile => ({
    key, label: t(label), valueTestId: `project-usage-${key === 'billed' ? 'billed' : 'api-equivalent'}`,
    figure: r === null || money === null ? UNKNOWN_FIGURE : moneyFigure(money[key], r.runs ?? 0),
    value: moneyWords === null ? '' : moneyWords[key],
  });
  return [
    {
      key: 'tokens', label: t('dashboard.col.tokens'), valueTestId: 'project-usage-tokens',
      figure: tokens === null ? UNKNOWN_FIGURE : figureOfParts(tokens),
      value: tokens === null ? '' : figureText(tokens, locale, (n) => formatNumber(n, locale)),
    },
    {
      key: 'duration', label: t('projectsPage.overview.duration'), valueTestId: 'project-usage-duration',
      figure: ran === null ? UNKNOWN_FIGURE : countFigure(ran.duration_ms), value: formatDurationMs(ran?.duration_ms ?? 0, locale),
    },
    {
      key: 'toolCalls', label: t('projectsPage.overview.toolCalls'), valueTestId: 'project-usage-tool-calls',
      figure: ran === null ? UNKNOWN_FIGURE : countFigure(ran.tool_calls), value: formatNumber(ran?.tool_calls ?? 0, locale),
    },
    {
      key: 'validOutputs', label: t('projectsPage.overview.validOutputs'), valueTestId: 'project-usage-valid-outputs',
      figure: ran === null ? UNKNOWN_FIGURE : ratioFigure(ran.valid_outputs, ran.checked_outputs),
      value: ran === null ? '' : `${formatNumber(ran.valid_outputs, locale)} / ${formatNumber(ran.checked_outputs, locale)}`,
    },
    moneyTile('billed', 'dashboard.col.billed'),
    moneyTile('apiEquivalent', 'dashboard.col.apiEquivalent'),
  ];
}

/**
 * Main center panel overview for an active project: 30-day & live metrics, sessions in the project,
 * agents used & configured, and linked folders & flows snapshots.
 */
export function ProjectOverviewTab(props: ProjectOverviewTabProps): ReactElement {
  const {
    project,
    sessions,
    agents,
    harnesses,
    projectFlows,
    flows,
    onSelectTab,
    onOpenSession,
    onStartSession,
    usageClient,
  } = props;
  const { locale, t } = useI18n();

  const projectDashboard = useDashboardRead({
    level: 'project',
    project_id: project.id,
    preset: 'last30_days',
  });
  const agentUsageDashboard = useDashboardRead({
    level: 'project',
    project_id: project.id,
    preset: 'last30_days',
    cut: 'agent',
  });
  const flowUsageDashboard = useDashboardRead({
    level: 'project',
    project_id: project.id,
    preset: 'last30_days',
    cut: 'flow',
  });
  const folderUsage = useFolderUsage(project.id);
  const usageTotals = useProjectUsageTotals(project.id, usageClient);

  const projectSessions = useMemo<readonly Session[]>(
    () =>
      sessions.filter(
        (s) =>
          s.project_id === project.id &&
          isTopSession(s) &&
          s.deleted_at_utc_ms == null &&
          s.archived_at_utc_ms == null,
      ),
    [sessions, project.id],
  );

  const { shown: recentSessions, total: totalSessions } = useMemo(
    () => projectRowSessions(sessions, project.id, OVERVIEW_SESSION_LIMIT),
    [sessions, project.id],
  );

  const sessionCounts = useMemo(() => {
    let running = 0;
    let needsYou = 0;
    let completed = 0;
    let failed = 0;
    for (const s of projectSessions) {
      if (s.status === 'Running' || s.status === 'Pausing' || s.status === 'BetweenRounds') {
        running += 1;
      } else if (s.status === 'NeedsYou' || s.status === 'BlockedNeedsYou') {
        needsYou += 1;
      } else if (s.status === 'Completed') {
        completed += 1;
      } else if (s.status === 'Failed' || s.status === 'StoppedAtLimit') {
        failed += 1;
      }
    }
    return { running, needsYou, completed, failed };
  }, [projectSessions]);

  const harnessNames = useMemo(
    () =>
      new Map<string, string>(
        harnesses.map((h) => [h.descriptor.harness_id, h.descriptor.display_name]),
      ),
    [harnesses],
  );

  const mergedAgents = useMemo<readonly MergedProjectAgent[]>(() => {
    const byId = new Map<AgentId, AgentProfile>(agents.map((a) => [a.id, a]));
    const usageRowById = new Map<AgentId, DashboardRow>();
    for (const row of agentUsageDashboard?.rows ?? []) {
      if (row.kind === 'cut' || row.key.length > 0) {
        usageRowById.set(row.key, row);
      }
    }

    const turnExecCounts = new Map<AgentId, { count: number; lastAt: number | null; fallbackName: string | null; fallbackRole: string | null; fallbackModel: string | null }>();
    for (const s of projectSessions) {
      for (const turn of s.turns) {
        const turnTs = turn.ended_at_utc_ms ?? turn.started_at_utc_ms ?? s.updated_at_utc_ms;
        for (const exec of turn.agents) {
          const agentId = exec.agent_id;
          if (agentId == null || agentId.length === 0) continue;
          const prev = turnExecCounts.get(agentId);
          const nextLast = prev?.lastAt != null ? Math.max(prev.lastAt, turnTs) : turnTs;
          turnExecCounts.set(agentId, {
            count: (prev?.count ?? 0) + 1,
            lastAt: nextLast,
            fallbackName: prev?.fallbackName ?? (exec.agent_name.trim().length > 0 ? exec.agent_name : null),
            fallbackRole: prev?.fallbackRole ?? (exec.agent_role.trim().length > 0 ? exec.agent_role : null),
            fallbackModel: prev?.fallbackModel ?? (exec.model_label.trim().length > 0 ? exec.model_label : null),
          });
        }
      }
    }

    const assignedAgentIds = new Set<AgentId>();
    for (const flow of projectFlows) {
      for (const id of Object.values(flow.binding.slot_assignments)) {
        assignedAgentIds.add(id);
      }
      for (const slot of flow.slot_readiness) {
        if (slot.agent_id != null) assignedAgentIds.add(slot.agent_id);
      }
    }

    const candidateIds = new Set<AgentId>([
      ...usageRowById.keys(),
      ...turnExecCounts.keys(),
      ...assignedAgentIds,
    ]);
    for (const agent of agents) {
      if (agent.project_id === project.id && agent.ui_meta?.archived !== true) {
        candidateIds.add(agent.id);
      }
    }

    const list: MergedProjectAgent[] = [];
    for (const id of candidateIds) {
      const profile = byId.get(id);
      const row = usageRowById.get(id);
      const turnExec = turnExecCounts.get(id);
      const runtime = profile !== undefined ? describeAgentRuntime(profile, harnessNames) : null;

      let tokensText: string | null = null;
      let moneyText: string | null = null;
      if (row !== undefined && row.runs > 0) {
        const tokenParts = tokensShownParts(
          row.input_tokens + row.output_tokens,
          row.runs,
          row.tokens_not_reported,
        );
        tokensText =
          tokenParts.kind === 'not_reported'
            ? null
            : figureText(tokenParts, locale, (n) => formatCompactTokens(n, locale));
        const money = moneyFiguresIn(row.money, row.runs, locale);
        moneyText =
          row.money.billed_usd > 0
            ? money.billed
            : row.money.plan_api_equivalent_usd > 0
              ? money.apiEquivalent
              : null;
      }

      const runs = row?.runs ?? 0;
      const turnExecutions = turnExec?.count ?? 0;
      const usedInRuns = runs > 0 || turnExecutions > 0;
      const name =
        profile?.name ??
        (row !== undefined && row.label.trim().length > 0 ? row.label : null) ??
        turnExec?.fallbackName ??
        id;
      const scope: MergedProjectAgent['scope'] =
        profile === undefined
          ? 'historical'
          : profile.project_id === project.id
            ? 'project'
            : 'global';

      list.push({
        id,
        name,
        role: profile?.role ?? turnExec?.fallbackRole ?? null,
        harnessLabel: runtime?.harnessLabel ?? null,
        model: runtime?.model ?? turnExec?.fallbackModel ?? null,
        scope,
        runs,
        sessions: row?.sessions ?? 0,
        turnExecutions,
        tokensText,
        moneyText,
        lastRunAtUtcMs: row?.last_run_at_utc_ms ?? turnExec?.lastAt ?? null,
        usedInRuns,
      });
    }

    return list.sort(
      (a, b) =>
        b.runs - a.runs ||
        b.turnExecutions - a.turnExecutions ||
        (b.lastRunAtUtcMs ?? 0) - (a.lastRunAtUtcMs ?? 0) ||
        a.name.localeCompare(b.name),
    );
  }, [agents, agentUsageDashboard, harnessNames, locale, project.id, projectFlows, projectSessions]);

  const usedFlows = useMemo<readonly UsedProjectFlow[]>(() => {
    const projectFlowById = new Map<string, ProjectFlowView>(
      projectFlows.map((item) => [item.template.id, item]),
    );
    const savedFlowById = new Map<string, FlowGraph>(
      (flows ?? []).map((item) => [item.id, item]),
    );
    const byId = new Map<
      string,
      {
        sessions: number;
        runs: number;
        lastUsedAtUtcMs: number;
        dashboardLabel: string | null;
      }
    >();

    for (const s of projectSessions) {
      const flowId = s.flow_id?.trim() ?? '';
      if (flowId.length === 0) continue;
      const prev = byId.get(flowId);
      byId.set(flowId, {
        sessions: (prev?.sessions ?? 0) + 1,
        runs: prev?.runs ?? 0,
        lastUsedAtUtcMs: Math.max(prev?.lastUsedAtUtcMs ?? 0, s.updated_at_utc_ms),
        dashboardLabel: prev?.dashboardLabel ?? null,
      });
    }

    for (const row of flowUsageDashboard?.rows ?? []) {
      const flowId = row.key.trim();
      if (flowId.length === 0 || (row.runs <= 0 && row.sessions <= 0)) continue;
      const prev = byId.get(flowId);
      const label =
        row.label.trim().length > 0 && row.label.trim() !== 'Not reported'
          ? row.label.trim()
          : null;
      byId.set(flowId, {
        sessions: Math.max(prev?.sessions ?? 0, row.sessions),
        runs: Math.max(prev?.runs ?? 0, row.runs),
        lastUsedAtUtcMs: Math.max(prev?.lastUsedAtUtcMs ?? 0, row.last_run_at_utc_ms ?? 0),
        dashboardLabel: prev?.dashboardLabel ?? label,
      });
    }

    const list: UsedProjectFlow[] = [];
    for (const [id, stats] of byId.entries()) {
      const projectFlow = projectFlowById.get(id);
      const savedFlow = savedFlowById.get(id);
      list.push({
        id,
        name:
          projectFlow?.template.name ??
          savedFlow?.name ??
          stats.dashboardLabel ??
          id,
        summary: projectFlow?.template.summary ?? savedFlow?.description ?? '',
        sessions: stats.sessions,
        runs: stats.runs,
        readyToRun: projectFlow !== undefined ? projectFlow.ready_to_run : null,
        lastUsedAtUtcMs: stats.lastUsedAtUtcMs,
      });
    }

    return list.sort(
      (a, b) =>
        b.runs - a.runs ||
        b.sessions - a.sessions ||
        b.lastUsedAtUtcMs - a.lastUsedAtUtcMs ||
        a.name.localeCompare(b.name),
    );
  }, [flows, flowUsageDashboard, projectFlows, projectSessions]);

  const linkedFolders = project.linked_folders;

  // The metrics in fixed orders, by the quiet-number rule: nothing measured is drawn; a zero only
  // beside a figure that says something; the rest (KPIs, deltas, what the sums leave out) is on the Dashboard.
  const sessionTiles = figuresToDraw<OverviewTile>([
    { key: 'needsYou', label: t('projectsPage.overview.needsYou'), figure: countFigure(sessionCounts.needsYou), value: formatNumber(sessionCounts.needsYou, locale), valueTestId: 'project-stat-needs-you', tone: sessionCounts.needsYou > 0 ? 'warning' : 'neutral' },
    { key: 'running', label: t('projectsPage.overview.running'), figure: countFigure(sessionCounts.running), value: formatNumber(sessionCounts.running, locale), valueTestId: 'project-stat-running', tone: sessionCounts.running > 0 ? 'accent' : 'neutral' },
    { key: 'failed', label: t('projectsPage.overview.failed'), figure: countFigure(sessionCounts.failed), value: formatNumber(sessionCounts.failed, locale), valueTestId: 'project-stat-failed', tone: sessionCounts.failed > 0 ? 'danger' : 'neutral' },
    { key: 'completed', label: t('projectsPage.overview.completed'), figure: countFigure(sessionCounts.completed), value: formatNumber(sessionCounts.completed, locale), valueTestId: 'project-stat-completed', tone: sessionCounts.completed > 0 ? 'success' : 'neutral' },
  ]);
  const usageTiles = figuresToDraw<OverviewTile>(projectUsageTiles(projectDashboard, usageTotals, locale, t));
  const measured = projectDashboard !== null || usageTotals !== null;

  return (
    <section
      data-testid="project-overview-tab"
      className="prometheon-sidebar-scroll min-h-0 flex-1 overflow-y-auto text-foreground"
    >
      <PageContainer width="wide" className="gap-6">
        {/* 1. Metrics & Live Session Health */}
        <section
          data-testid="project-overview-metrics"
          aria-label={t('projectsPage.overview.metrics')}
          className="space-y-3"
        >
          <SectionHeading
            title={t('projectsPage.overview.metrics')}
            hint={t('projectsPage.overview.last30Days')}
            actions={
              <Button
                type="button"
                variant="ghost"
                size="sm"
                testId="project-overview-open-dashboard"
                onClick={(): void => {
                  onSelectTab('dashboard');
                }}
              >
                <span>{t('projectsPage.overview.openDashboard')}</span>
                <Icon name="arrow-right" className="h-3.5 w-3.5" aria-hidden="true" />
              </Button>
            }
          />

          {sessionTiles.length > 0 ? (
            <div
              data-testid="project-overview-session-stats"
              className="grid grid-cols-2 gap-3 sm:grid-cols-4"
            >
              {sessionTiles.map((tile) => (
                <StatTile key={tile.key} label={tile.label} value={tile.value} valueTestId={tile.valueTestId} tone={tile.tone} />
              ))}
            </div>
          ) : null}

          {usageTiles.length > 0 ? (
            <div
              data-testid="project-overview-usage-totals"
              className="grid grid-cols-2 gap-3 sm:grid-cols-4"
            >
              {usageTiles.map((tile) => (
                <StatTile key={tile.key} label={tile.label} value={tile.value} valueTestId={tile.valueTestId} />
              ))}
            </div>
          ) : null}

          {sessionTiles.length === 0 && usageTiles.length === 0 && (projectSessions.length === 0 || measured) ? (
            <p
              data-testid="project-overview-no-metrics"
              className="text-xs text-muted-foreground"
            >
              {t(projectSessions.length === 0 ? 'projectsPage.overview.noMetricsYet' : 'projectsPage.overview.nothingMeasured')}
            </p>
          ) : null}
        </section>

        {/* 2. Main Center Two-Column Grid: Sessions + Agents Used */}
        <div className="grid grid-cols-1 gap-6 xl:grid-cols-2">
          {/* Sessions in this Project */}
          <section
            data-testid="project-overview-sessions"
            aria-label={t('projectsPage.overview.sessions')}
            className="space-y-2.5"
          >
            <SectionHeading
              title={t('projectsPage.overview.sessions')}
              count={totalSessions}
              actions={
                <div className="flex items-center gap-1.5">
                  {totalSessions > recentSessions.length ? (
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      testId="project-overview-view-all-sessions"
                      onClick={(): void => {
                        onSelectTab('sessions');
                      }}
                    >
                      <span>{t('projectsPage.overview.viewAllSessions', { count: totalSessions })}</span>
                    </Button>
                  ) : null}
                  {onStartSession !== undefined ? (
                    <Button
                      type="button"
                      variant="primary"
                      size="sm"
                      testId="project-overview-new-session"
                      onClick={onStartSession}
                    >
                      <Icon name="play" className="h-3.5 w-3.5" aria-hidden="true" />
                      <span>{t('newSession.start')}</span>
                    </Button>
                  ) : null}
                </div>
              }
            />

            {recentSessions.length === 0 ? (
              <Empty
                testId="project-overview-sessions-empty"
                className="border border-border bg-card shadow-card"
              >
                <EmptyHeader>
                  <EmptyMedia variant="icon">
                    <Icon name="message-square" className="size-4" aria-hidden="true" />
                  </EmptyMedia>
                  <EmptyTitle>{t('projectsPage.overview.noSessions')}</EmptyTitle>
                  <EmptyDescription>{t('projectSessions.emptyBody')}</EmptyDescription>
                </EmptyHeader>
              </Empty>
            ) : (
              <ul
                {...part('card')}
                data-testid="project-overview-sessions-list"
                className="divide-y divide-border rounded-lg border border-border bg-card shadow-card"
              >
                {recentSessions.map((session) => {
                  const doneTurns = session.turns.filter(
                    (turn) => turn.status === 'Done' || turn.status === 'Skipped',
                  ).length;
                  const doneCards = session.cards.filter(
                    (card) => card.column === 'Done',
                  ).length;
                  const rounds = describeSessionRounds(session);
                  return (
                    <li
                      key={session.id}
                      data-testid={`project-overview-session-row-${session.id}`}
                      className="flex flex-wrap items-center justify-between gap-2 px-4 py-3"
                    >
                      <div className="flex min-w-0 flex-1 flex-col gap-1">
                        <div className="flex min-w-0 flex-wrap items-center gap-2">
                          <button
                            type="button"
                            {...part('link')}
                            data-testid={`project-overview-session-open-${session.id}`}
                            onClick={(): void => {
                              onOpenSession?.(session.id);
                            }}
                            className="min-w-0 cursor-pointer truncate rounded-sm text-left text-mid font-medium text-card-foreground transition-colors hover:text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                          >
                            {session.title}
                          </button>
                          <Badge tone={getSessionStatusTone(session.status)}>
                            {formatSessionStatusLabel(session.status)}
                          </Badge>
                        </div>
                        <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-2xs tabular-nums text-muted-foreground">
                          <span>{rounds ?? formatSessionStand(session)}</span>
                          <span aria-hidden="true">·</span>
                          <span>
                            {t('projectSessions.turns', {
                              done: doneTurns,
                              total: session.turns.length,
                            })}
                          </span>
                          {session.cards.length > 0 ? (
                            <>
                              <span aria-hidden="true">·</span>
                              <span>
                                {t('shell.sidebar.cardsDone', {
                                  done: doneCards,
                                  total: session.cards.length,
                                })}
                              </span>
                            </>
                          ) : null}
                          <span aria-hidden="true">·</span>
                          <span>{formatUtcTimestamp(session.updated_at_utc_ms)}</span>
                        </div>
                        <SessionFailureLine session={session} testId={`project-overview-session-failure-${session.id}`} />
                      </div>
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        onClick={(): void => {
                          onOpenSession?.(session.id);
                        }}
                      >
                        <span>{t('flows.open')}</span>
                        <Icon name="arrow-right" className="h-3.5 w-3.5" aria-hidden="true" />
                      </Button>
                    </li>
                  );
                })}
              </ul>
            )}
          </section>

          {/* Agents Used & Configured in this Project */}
          <section
            data-testid="project-overview-agents"
            aria-label={t('projectsPage.overview.agentsUsed')}
            className="space-y-2.5"
          >
            <SectionHeading
              title={t('projectsPage.overview.agentsUsed')}
              count={mergedAgents.length}
              actions={
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  testId="project-overview-manage-agents"
                  onClick={(): void => {
                    onSelectTab('agents');
                  }}
                >
                  <span>{t('projectsPage.overview.manageAgents')}</span>
                  <Icon name="arrow-right" className="h-3.5 w-3.5" aria-hidden="true" />
                </Button>
              }
            />

            {mergedAgents.length === 0 ? (
              <Empty
                testId="project-overview-agents-empty"
                className="border border-border bg-card shadow-card"
              >
                <EmptyHeader>
                  <EmptyMedia variant="icon">
                    <Icon name="bot" className="size-4" aria-hidden="true" />
                  </EmptyMedia>
                  <EmptyTitle>{t('projectsPage.overview.noAgents')}</EmptyTitle>
                </EmptyHeader>
              </Empty>
            ) : (
              <ul
                {...part('card')}
                data-testid="project-overview-agents-list"
                className="divide-y divide-border rounded-lg border border-border bg-card shadow-card"
              >
                {mergedAgents.map((agent) => {
                  const runCount = agent.runs > 0 ? agent.runs : agent.turnExecutions;
                  return (
                    <li
                      key={agent.id}
                      data-testid={`project-overview-agent-row-${agent.id}`}
                      className="flex flex-wrap items-center justify-between gap-2 px-4 py-3"
                    >
                      <div className="flex min-w-0 flex-1 flex-col gap-1">
                        <div className="flex min-w-0 flex-wrap items-center gap-2">
                          <Icon
                            name="bot"
                            className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                            aria-hidden="true"
                          />
                          <span
                            data-testid={`project-overview-agent-name-${agent.id}`}
                            className="truncate text-mid font-medium text-card-foreground"
                          >
                            {agent.name}
                          </span>
                          {agent.role !== null && agent.role.trim().length > 0 ? (
                            <span className="truncate text-xs text-muted-foreground">
                              {agent.role}
                            </span>
                          ) : null}
                          <Badge tone={agent.usedInRuns ? 'info' : 'neutral'}>
                            {t(
                              agent.usedInRuns
                                ? 'projectsPage.overview.usedInRuns'
                                : 'projectsPage.overview.configured',
                            )}
                          </Badge>
                        </div>
                        <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-2xs tabular-nums text-muted-foreground">
                          {agent.harnessLabel !== null ? (
                            <span className="font-mono">
                              {agent.model !== null
                                ? `${agent.harnessLabel} · ${agent.model}`
                                : agent.harnessLabel}
                            </span>
                          ) : null}
                          {runCount > 0 ? (
                            <>
                              {agent.harnessLabel !== null ? <span aria-hidden="true">·</span> : null}
                              <span>
                                {t(
                                  runCount === 1
                                    ? 'projectsPage.overview.runsCount.one'
                                    : 'projectsPage.overview.runsCount.other',
                                  { n: formatNumber(runCount, locale) },
                                )}
                              </span>
                            </>
                          ) : null}
                          {agent.tokensText !== null ? (
                            <>
                              <span aria-hidden="true">·</span>
                              <span>{`${agent.tokensText} tok`}</span>
                            </>
                          ) : null}
                          {agent.moneyText !== null ? (
                            <>
                              <span aria-hidden="true">·</span>
                              <span>{agent.moneyText}</span>
                            </>
                          ) : null}
                          {agent.lastRunAtUtcMs !== null ? (
                            <>
                              <span aria-hidden="true">·</span>
                              <span>{formatDate(agent.lastRunAtUtcMs, locale)}</span>
                            </>
                          ) : null}
                        </div>
                      </div>
                      <Badge variant="outline">
                        {agent.scope === 'project'
                          ? t('modelControl.layer.project')
                          : t('projectOverrides.global')}
                      </Badge>
                    </li>
                  );
                })}
              </ul>
            )}
          </section>
        </div>

        {/* 3. Linked Folders & Project Flows Snapshot */}
        <div className="grid grid-cols-1 gap-6 xl:grid-cols-2">
          <section
            data-testid="project-overview-folders"
            aria-label={t('projectsPage.overview.folders')}
            className="space-y-2.5"
          >
            <SectionHeading
              title={t('projectsPage.overview.folders')}
              count={Math.max(linkedFolders.length, 1)}
              actions={
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  testId="project-overview-manage-folders"
                  onClick={(): void => {
                    onSelectTab('folders');
                  }}
                >
                  <span>{t('projectsPage.overview.manageFolders')}</span>
                  <Icon name="arrow-right" className="h-3.5 w-3.5" aria-hidden="true" />
                </Button>
              }
            />

            <ul
              {...part('card')}
              className="divide-y divide-border rounded-lg border border-border bg-card shadow-card"
            >
              {linkedFolders.length > 0 ? (
                linkedFolders.map((folder) => {
                  const accessMeta = getFolderAccessMeta(folder.access);
                  const hasBranch =
                    folder.git_branch != null && folder.git_branch.trim().length > 0;
                  return (
                    <li
                      key={folder.id}
                      data-testid={`project-overview-folder-${folder.id}`}
                      className="flex flex-col gap-1 px-4 py-3"
                    >
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div className="flex min-w-0 items-center gap-2">
                          <Icon
                            name={hasBranch ? 'folder-git-2' : 'folder'}
                            className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                            aria-hidden="true"
                          />
                          <span className="truncate text-mid font-medium text-card-foreground">
                            {folder.label.trim().length > 0 ? folder.label : folder.path}
                          </span>
                          <Badge tone={accessMeta.tone}>{accessMeta.label}</Badge>
                        </div>
                        <span className="inline-flex shrink-0 items-center gap-1 font-mono text-2xs text-muted-foreground">
                          {hasBranch ? (
                            <>
                              <Icon name="git-branch" className="h-3 w-3" aria-hidden="true" />
                              <span>{folder.git_branch}</span>
                            </>
                          ) : (
                            <>
                              <Icon name="hard-drive" className="h-3 w-3" aria-hidden="true" />
                              <span>{t('shell.sidebar.nonGit')}</span>
                            </>
                          )}
                        </span>
                      </div>
                      <p
                        title={folder.path}
                        className="truncate font-mono text-2xs text-muted-foreground"
                      >
                        {folder.path}
                      </p>
                      {folderUsage !== null ? (
                        <FolderUsageLine
                          projectId={project.id}
                          folderId={folder.id}
                          row={folderUsage.get(folder.id)}
                        />
                      ) : null}
                    </li>
                  );
                })
              ) : (
                <li className="flex flex-col gap-1 px-4 py-3">
                  <div className="flex items-center gap-2">
                    <Icon name="folder" className="h-3.5 w-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
                    <span className="truncate font-mono text-xs text-card-foreground">
                      {project.root_path}
                    </span>
                  </div>
                  {project.available === false ? (
                    <FolderUnavailableNote testId="project-overview-root-unavailable" />
                  ) : null}
                </li>
              )}
            </ul>
          </section>

          <section
            data-testid="project-overview-flows"
            aria-label={t('projectsPage.overview.flows')}
            className="space-y-2.5"
          >
            <SectionHeading
              title={t('projectsPage.overview.flows')}
              count={usedFlows.length}
              actions={
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  testId="project-overview-manage-flows"
                  onClick={(): void => {
                    onSelectTab('flows');
                  }}
                >
                  <span>{t('projectsPage.overview.manageFlows')}</span>
                  <Icon name="arrow-right" className="h-3.5 w-3.5" aria-hidden="true" />
                </Button>
              }
            />

            {usedFlows.length === 0 ? (
              <Empty
                testId="project-overview-flows-empty"
                className="border border-border bg-card shadow-card"
              >
                <EmptyHeader>
                  <EmptyMedia variant="icon">
                    <Icon name="workflow" className="size-4" aria-hidden="true" />
                  </EmptyMedia>
                  <EmptyTitle>{t('projectsPage.overview.noFlows')}</EmptyTitle>
                </EmptyHeader>
                <Button
                  type="button"
                  variant="secondary"
                  size="sm"
                  testId="project-overview-open-flows"
                  onClick={(): void => {
                    useNavigationStore.getState().setActivePage('flows');
                  }}
                >
                  <Icon name="git-branch" className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>{t('shell.contextBar.openFlows')}</span>
                </Button>
              </Empty>
            ) : (
              <ul
                {...part('card')}
                className="divide-y divide-border rounded-lg border border-border bg-card shadow-card"
              >
                {usedFlows.map((flow) => (
                  <li
                    key={flow.id}
                    data-testid={`project-overview-flow-${flow.id}`}
                    className="flex flex-wrap items-center justify-between gap-2 px-4 py-3"
                  >
                    <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                      <span className="truncate text-mid font-medium text-card-foreground">
                        {flow.name}
                      </span>
                      {flow.summary.trim().length > 0 ? (
                        <span className="truncate text-xs text-muted-foreground">
                          {flow.summary}
                        </span>
                      ) : null}
                      <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-2xs tabular-nums text-muted-foreground">
                        {flow.sessions > 0 ? (
                          <span>
                            {t(
                              flow.sessions === 1
                                ? 'projectsPage.sessionCount.one'
                                : 'projectsPage.sessionCount.other',
                              { n: formatNumber(flow.sessions, locale) },
                            )}
                          </span>
                        ) : null}
                        {flow.sessions > 0 && flow.runs > 0 ? (
                          <span aria-hidden="true">·</span>
                        ) : null}
                        {flow.runs > 0 ? (
                          <span>
                            {t(
                              flow.runs === 1
                                ? 'projectsPage.overview.runsCount.one'
                                : 'projectsPage.overview.runsCount.other',
                              { n: formatNumber(flow.runs, locale) },
                            )}
                          </span>
                        ) : null}
                      </div>
                    </div>
                    {flow.readyToRun !== null ? (
                      <Badge tone={flow.readyToRun ? 'success' : 'warning'}>
                        {t(flow.readyToRun ? 'flowsTab.ready' : 'flowsTab.needsAgents')}
                      </Badge>
                    ) : null}
                  </li>
                ))}
              </ul>
            )}
          </section>
        </div>
      </PageContainer>
    </section>
  );
}
