import { useEffect, useMemo, useRef, useState } from 'react';
import type { AgentProfile, ProjectId } from '@prometheon/contracts';
import type { Spec002ApiClient } from '@prometheon/domain';

export type ProjectAgentsClient = Pick<Spec002ApiClient, 'listAgents'>;

/**
 * `agents` with the agents of each project in `projectIds` added (read once per project), so a
 * project agent's uploaded picture is found as a global agent's is. `agents` win by id.
 */
const EMPTY_PROJECT_AGENTS: ReadonlyMap<ProjectId, readonly AgentProfile[]> = new Map();

export function useWithProjectAgents(
  agents: readonly AgentProfile[],
  projectIds: readonly ProjectId[],
  client: ProjectAgentsClient | undefined,
): readonly AgentProfile[] {
  const listAgents = client?.listAgents;
  const [byProjectState, setByProjectState] = useState<{
    readonly loader: ProjectAgentsClient['listAgents'] | undefined;
    readonly entries: ReadonlyMap<ProjectId, readonly AgentProfile[]>;
  }>(() => ({ loader: listAgents, entries: EMPTY_PROJECT_AGENTS }));
  const mountedRef = useRef<boolean>(true);
  useEffect(() => {
    mountedRef.current = true;
    return (): void => {
      mountedRef.current = false;
    };
  }, []);

  const askedRef = useRef<{
    loader: ProjectAgentsClient['listAgents'] | undefined;
    ids: Set<ProjectId>;
  }>({ loader: listAgents, ids: new Set() });

  const projectIdsKey = useMemo<string>(
    () => [...new Set(projectIds)].sort().join('\0'),
    [projectIds],
  );
  const activeProjectIdSet = useMemo<ReadonlySet<ProjectId>>(
    () => new Set<ProjectId>(projectIdsKey.length === 0 ? [] : projectIdsKey.split('\0')),
    [projectIdsKey],
  );

  useEffect(() => {
    if (askedRef.current.loader !== listAgents) {
      askedRef.current = { loader: listAgents, ids: new Set() };
    } else {
      for (const id of [...askedRef.current.ids]) {
        if (!activeProjectIdSet.has(id)) askedRef.current.ids.delete(id);
      }
    }
    if (listAgents === undefined || activeProjectIdSet.size === 0) return;
    for (const id of activeProjectIdSet) {
      if (askedRef.current.ids.has(id)) continue;
      askedRef.current.ids.add(id);
      const keep = (list: readonly AgentProfile[]): void => {
        if (
          !mountedRef.current ||
          askedRef.current.loader !== listAgents ||
          !askedRef.current.ids.has(id)
        ) {
          return;
        }
        const liveIds = askedRef.current.ids;
        setByProjectState((prev) => {
          const next = new Map<ProjectId, readonly AgentProfile[]>();
          if (prev.loader === listAgents) {
            for (const [prevId, prevList] of prev.entries) {
              if (liveIds.has(prevId)) next.set(prevId, prevList);
            }
          }
          next.set(id, list);
          return { loader: listAgents, entries: next };
        });
      };
      listAgents(id).then(keep, () => {
        keep([]);
      });
    }
  }, [listAgents, activeProjectIdSet]);

  const byProject =
    byProjectState.loader === listAgents ? byProjectState.entries : EMPTY_PROJECT_AGENTS;

  return useMemo(() => {
    const known = new Set(agents.map((a) => a.id));
    const added: AgentProfile[] = [];
    for (const [projectId, list] of byProject) {
      if (!activeProjectIdSet.has(projectId)) continue;
      for (const agent of list) {
        if (known.has(agent.id)) continue;
        known.add(agent.id);
        added.push(agent);
      }
    }
    return added.length === 0 ? agents : [...agents, ...added];
  }, [agents, byProject, activeProjectIdSet]);
}
