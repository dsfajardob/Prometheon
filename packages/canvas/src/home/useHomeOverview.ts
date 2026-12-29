import { useMemo, useState } from 'react';
import type { AgentProfile, FlowGraph, FlowSummary, PageMonth, Project, Session, SessionId, UsageTotals } from '@prometheon/contracts';
import {
  buildRunPriceLookup,
  computeContinueSessions,
  computeLast30DaysOverview,
  computeRunningNowStrips,
  sortFlowTemplates,
  useAgentRosterStore,
  useSessionStore,
} from '@prometheon/domain';
import type { GitDeliveryApiClient, HarnessConfigApiClient, Last30DaysOverview } from '@prometheon/domain';
import { groupByMonth } from '@prometheon/ui';
import { useDefinitionUpdates } from '../flows/useDefinitionUpdates';
import type { DefinitionUpdatesView } from '../flows/useDefinitionUpdates';
import { useOfflineBundledFlowTemplates } from '../offlineDefinitions';
import { useRecentUsageTotals } from '../session/RecentMoneyTile';
import { sortProjectsByRecency } from '../workspace/shared';
import { useIdentityOverviews } from './CommitIdentityChip';
import { isTopSession, useSessionsInside } from './SessionsInside';
import type { SessionsInsideOf } from './SessionsInside';

/** What Home is read from: the app's lists and the clients that read the rest. */
export interface HomeOverviewSources {
  readonly sessions: readonly Session[];
  readonly agents: readonly AgentProfile[];
  readonly projects: readonly Project[];
  readonly flows: readonly FlowSummary[];
  /** The starter templates; the built-in ones when left out. */
  readonly templates: readonly FlowGraph[] | undefined;
  readonly identityClient: GitDeliveryApiClient | undefined;
  readonly definitionUpdatesClient: HarnessConfigApiClient | undefined;
}

/** Every session, newest change first, as far as it has been opened (50 more at a time). */
export interface HomeHistory {
  readonly page: readonly Session[];
  readonly total: number;
  readonly months: readonly PageMonth[];
  /** How many are asked for; 0 while the history is closed. */
  readonly shown: number;
}

/** Everything Home shows, worked out once, for any layout of its sections. */
export interface HomeOverview {
  readonly identity: ReturnType<typeof useIdentityOverviews>;
  readonly definitionUpdates: DefinitionUpdatesView;
  /** Why the sessions could not be read; `null` when they were. */
  readonly sessionErrorMessage: string | null;
  readonly starterTemplates: readonly FlowGraph[];
  readonly sessionsInside: ReadonlyMap<SessionId, SessionsInsideOf>;
  /** At most three top sessions to go on with; never one that is stopped or that Running now lists. */
  readonly continueSessions: readonly Session[];
  readonly history: HomeHistory;
  readonly showHistory: () => void;
  readonly showMoreHistory: () => void;
  readonly recentTotals: UsageTotals | null;
  readonly overview: Last30DaysOverview;
  /** The flows used last first, at most five, none archived or deleted. */
  readonly flows: readonly FlowSummary[];
  /** The live projects, most recent first. */
  readonly projects: readonly Project[];
}

export function useHomeOverview(sources: HomeOverviewSources): HomeOverview {
  const { sessions, agents, projects, flows, templates, identityClient, definitionUpdatesClient } = sources;

  const identityProjectIds = useMemo(() => projects.filter((p) => p.available !== false).map((p) => p.id), [projects]);
  const identity = useIdentityOverviews(identityClient, identityProjectIds);
  const definitionUpdates = useDefinitionUpdates(definitionUpdatesClient);

  const sessionErrorMessage = useSessionStore((state) => state.errorMessage);

  const offlineTemplates = useOfflineBundledFlowTemplates(
    definitionUpdatesClient,
    templates === undefined,
  );

  const starterTemplates = useMemo<readonly FlowGraph[]>(
    () => sortFlowTemplates(templates ?? offlineTemplates),
    [offlineTemplates, templates],
  );

  // A session stopped at a gate does not go on, so it is not offered under Continue.
  // A session inside is counted under its top session, never listed on its own.
  // A session that Running now lists is not listed again under Continue.
  const resumableSessions = useMemo<readonly Session[]>(() => {
    const running = new Set(computeRunningNowStrips(sessions, 0).map((strip) => strip.session.id));
    return sessions.filter((session) => session.status !== 'Stopped' && isTopSession(session) && !running.has(session.id));
  }, [sessions]);
  const sessionsInside = useSessionsInside(sessions);

  const suggestedSessions = useMemo<readonly Session[]>(
    () => computeContinueSessions(resumableSessions),
    [resumableSessions],
  );

  // Every session, newest change first, 50 more at a time (SEARCH-05).
  const [historyShown, setHistoryShown] = useState(0);
  const history = useMemo<HomeHistory>(() => {
    const all = [...sessions].sort((a, b) => b.updated_at_utc_ms - a.updated_at_utc_ms);
    const page = all.slice(0, historyShown);
    return { page, total: all.length, months: groupByMonth(page.map((s) => s.updated_at_utc_ms)), shown: historyShown };
  }, [sessions, historyShown]);

  const continueSessions = useMemo<readonly Session[]>(() => {
    if (suggestedSessions.length > 0) {
      return suggestedSessions.slice(0, 3);
    }
    return [...resumableSessions]
      .sort((a, b) => b.updated_at_utc_ms - a.updated_at_utc_ms)
      .slice(0, 3);
  }, [suggestedSessions, resumableSessions]);

  const harnesses = useAgentRosterStore((state) => state.harnesses);
  const recentTotals = useRecentUsageTotals(sessions.length);
  const overview = useMemo(
    () =>
      computeLast30DaysOverview(
        sessions,
        undefined,
        buildRunPriceLookup(harnesses.map((h) => h.descriptor), agents),
      ),
    [sessions, harnesses, agents],
  );

  // The flows used last first, at most five; an archived or deleted one is not offered here.
  const visibleFlows = useMemo<readonly FlowSummary[]>(
    () =>
      flows
        .filter((f) => f.archived_at_utc_ms == null && f.deleted_at_utc_ms == null)
        .sort((a, b) => (b.last_run_at_utc_ms ?? b.updated_at_ms) - (a.last_run_at_utc_ms ?? a.updated_at_ms))
        .slice(0, 5),
    [flows],
  );

  const sortedProjects = useMemo<readonly Project[]>(
    // The store holds archived projects too; Home lists the live ones (the sidebar can show the rest).
    () => sortProjectsByRecency(projects.filter((p) => p.archived_at_utc_ms == null)),
    [projects],
  );

  return {
    identity,
    definitionUpdates,
    sessionErrorMessage,
    starterTemplates,
    sessionsInside,
    continueSessions,
    history,
    showHistory: (): void => { setHistoryShown(50); },
    showMoreHistory: (): void => { setHistoryShown((n) => n + 50); },
    recentTotals,
    overview,
    flows: visibleFlows,
    projects: sortedProjects,
  };
}
