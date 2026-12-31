import { useEffect, useMemo, useState } from 'react';
import type { FlowGraph, FlowId, FlowSummary } from '@prometheon/contracts';

export interface CreatedFlowReader {
  getFlow(id: FlowId): Promise<FlowGraph>;
}

interface CachedGraph {
  readonly stamp: number;
  readonly graph: FlowGraph;
}

// One cache per client, so a reopened form shows the read graphs at once.
const graphCaches = new WeakMap<CreatedFlowReader, Map<FlowId, CachedGraph>>();

function cacheFor(client: CreatedFlowReader): Map<FlowId, CachedGraph> {
  const found = graphCaches.get(client);
  if (found !== undefined) return found;
  const made = new Map<FlowId, CachedGraph>();
  graphCaches.set(client, made);
  return made;
}

/** The listed flow as a graph with no nodes yet: its name shows while its graph is read. */
function summaryGraph(summary: FlowSummary): FlowGraph {
  return { id: summary.id, name: summary.name, description: summary.description, nodes: [], edges: [], ui_meta: null };
}

/**
 * The person's own flows (`GET /api/flows`) as graphs for the New session form: the archived and
 * deleted ones left out, each shown by its name at once and filled in when its graph is read.
 */
export function useCreatedFlowGraphs(
  summaries: readonly FlowSummary[],
  client: CreatedFlowReader | undefined,
): readonly FlowGraph[] {
  const live = useMemo(
    () => summaries.filter((s) => s.archived_at_utc_ms == null && s.deleted_at_utc_ms == null),
    [summaries],
  );
  // A copy of the client's cache, taken again after each read.
  const [read, setRead] = useState<ReadonlyMap<FlowId, CachedGraph>>(
    () => new Map(client !== undefined ? cacheFor(client) : []),
  );
  useEffect(() => {
    if (client === undefined) return undefined;
    const cache = cacheFor(client);
    const missing = live.filter((s) => cache.get(s.id)?.stamp !== s.updated_at_ms);
    if (missing.length === 0) return undefined;
    let cancelled = false;
    for (const summary of missing) {
      void client.getFlow(summary.id).then(
        (graph) => {
          cache.set(summary.id, { stamp: summary.updated_at_ms, graph });
          if (!cancelled) setRead(new Map(cache));
        },
        () => undefined,
      );
    }
    return (): void => {
      cancelled = true;
    };
  }, [live, client]);
  return useMemo(() => live.map((s) => read.get(s.id)?.graph ?? summaryGraph(s)), [live, read]);
}
