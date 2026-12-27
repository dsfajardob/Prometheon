import { useEffect, useMemo, useRef, useState } from 'react';
import type { AgentProfile, ProjectId } from '@prometheon/contracts';
import type { Spec002ApiClient } from '@prometheon/domain';

export type ProjectAgentsClient = Pick<Spec002ApiClient, 'listAgents'>;

/**
 * `agents` with the agents of each project in `projectIds` added (read once per project), so a
 * project agent's uploaded picture is found as a global agent's is. `agents` win by id.
 */
export function useWithProjectAgents(
  agents: readonly AgentProfile[],
  projectIds: readonly ProjectId[],
  client: ProjectAgentsClient | undefined,
): readonly AgentProfile[] {
  const [byProject, setByProject] = useState<ReadonlyMap<ProjectId, readonly AgentProfile[]>>(new Map());
  const asked = useRef(new Set<ProjectId>());
  useEffect(() => {
    if (client === undefined) return;
    for (const id of projectIds) {
      if (asked.current.has(id)) continue;
      asked.current.add(id);
      const keep = (list: readonly AgentProfile[]): void => { setByProject((prev) => new Map(prev).set(id, list)); };
      client.listAgents(id).then(keep, () => { keep([]); });
    }
  }, [client, projectIds]);
  return useMemo(() => {
    const known = new Set(agents.map((a) => a.id));
    const added: AgentProfile[] = [];
    for (const agent of [...byProject.values()].flat()) {
      if (known.has(agent.id)) continue;
      known.add(agent.id);
      added.push(agent);
    }
    return added.length === 0 ? agents : [...agents, ...added];
  }, [agents, byProject]);
}
