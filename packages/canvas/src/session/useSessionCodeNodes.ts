import { createContext, useContext, useEffect, useMemo, useState } from 'react';
import type { Context } from 'react';
import type { DataFieldDef, Session, SessionCodeNodeView } from '@prometheon/contracts';
import { createCodeNodesApiClient, useSessionStore } from '@prometheon/domain';
import type { CodeNodesApiClient } from '@prometheon/domain';
import { resolveApiBaseUrl } from '../origin';

/** How often the views are read again while one of the session's Code nodes runs. */
export const CODE_NODES_POLL_MS = 1_500;

/** The client the session views read Code nodes with; a test provides a fake one. Null: the daemon's. */
export const SessionCodeNodesClientContext: Context<CodeNodesApiClient | null> = createContext<CodeNodesApiClient | null>(null);

/** What a session's views show of its Code nodes: each node's view and the fields its output declares. */
export interface SessionCodeNodes {
  readonly views: readonly SessionCodeNodeView[];
  /** The field names each Code node's output declares, by node id (a `key: value` line of one gives a value). */
  readonly declared: ReadonlyMap<string, readonly string[]>;
}

const NO_VIEWS: readonly SessionCodeNodeView[] = [];

/** The Code nodes of the flow the session launched, by node id, with their declared fields. */
function declaredFields(session: Session): ReadonlyMap<string, readonly string[]> {
  const out = new Map<string, readonly string[]>();
  for (const node of session.launch_snapshot?.flow.code_nodes ?? []) {
    const fields: readonly DataFieldDef[] = node.data_fields ?? [];
    out.set(node.node_id, fields.map((field) => field.name));
  }
  return out;
}

/**
 * The session's Code nodes as `GET /api/sessions/{id}/code-nodes` answers them: read when the
 * session or one of its turns changes, when a Code node's state changes on the session's stream,
 * and every 1.5 s while one runs. A session whose flow has no Code node asks nothing; an error
 * keeps what was read last (no Code rows is the calm failure).
 */
export function useSessionCodeNodes(session: Session): SessionCodeNodes {
  const given = useContext(SessionCodeNodesClientContext);
  const sessionClient = useSessionStore((s) => s.client);
  const stream = useSessionStore((s) => s.eventStreamClient);
  // Without a daemon (a test with no session client) nothing is asked.
  const client = useMemo(() => given ?? (sessionClient != null ? createCodeNodesApiClient(resolveApiBaseUrl()) : null), [given, sessionClient]);
  const declared = useMemo(() => declaredFields(session), [session]);
  const enabled = client !== null && declared.size > 0;
  const [tick, setTick] = useState(0);
  // What was read last, and at which state of the session (what the next read follows).
  const [loaded, setLoaded] = useState<{ readonly sessionId: string; readonly revision: string; readonly views: readonly SessionCodeNodeView[] } | null>(null);
  const views = loaded?.sessionId === session.id ? loaded.views : NO_VIEWS;
  const anyRunning = views.some((view) => view.status === 'Running');
  const revision = `${session.status}:${String(session.current_round)}:${session.turns.map((turn) => turn.status).join(',')}:${String(tick)}`;

  useEffect(() => {
    if (!enabled || stream === null) return undefined;
    const handle = stream.openSessionStream(session.id, {
      onEvent: (frame): void => {
        if (frame.stream === 'run' && frame.eventType === 'NodeStateChanged' && frame.node_id !== null && declared.has(frame.node_id)) setTick((t) => t + 1);
      },
    });
    return (): void => { handle.close(); };
  }, [enabled, stream, session.id, declared]);

  useEffect(() => {
    if (!enabled) return undefined;
    let live = true;
    void client.listSessionCodeNodes(session.id).then(
      (answer) => { if (live) setLoaded({ sessionId: session.id, revision, views: answer.nodes }); },
      () => undefined,
    );
    return (): void => { live = false; };
  }, [enabled, client, session.id, revision]);

  useEffect(() => {
    if (!enabled || !anyRunning) return undefined;
    const timer = setInterval(() => { setTick((t) => t + 1); }, CODE_NODES_POLL_MS);
    return (): void => { clearInterval(timer); };
  }, [enabled, anyRunning]);

  return { views: enabled ? views : NO_VIEWS, declared };
}
