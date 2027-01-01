import { createContext, useContext, useEffect, useMemo, useSyncExternalStore } from 'react';
import type { Context } from 'react';
import type { DataFieldDef, Session, SessionCodeNodeView, SessionLaunchSnapshot } from '@prometheon/contracts';
import { createCodeNodesApiClient, useSessionStore } from '@prometheon/domain';
import type { CodeNodesApiClient } from '@prometheon/domain';
import { resolveApiBaseUrl } from '../origin';

/** How long after an answer the views are read again while one of the session's Code nodes runs. */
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
const NO_FIELDS: ReadonlyMap<string, readonly string[]> = new Map();

/** The Code nodes of the flow the session launched with their declared fields, as `[node id, fields]`. */
function declaredEntries(snapshot: SessionLaunchSnapshot | null | undefined): [string, readonly string[]][] {
  return (snapshot?.flow.code_nodes ?? []).map((node) => {
    const fields: readonly DataFieldDef[] = node.data_fields ?? [];
    return [node.node_id, fields.map((field) => field.name)];
  });
}

function isDeclaredEntries(value: unknown): value is [string, string[]][] {
  return Array.isArray(value) && value.every((entry) => Array.isArray(entry) && typeof entry[0] === 'string' && Array.isArray(entry[1]) && entry[1].every((f: unknown) => typeof f === 'string'));
}

/**
 * One reader of a session's Code nodes, shared by every view that shows them. It reads when the
 * session's state changes (`refreshFor`) or a Code node's state changes (`refresh`), and while a
 * node runs once more `CODE_NODES_POLL_MS` after each answer or error, so one request at a time is
 * in flight and a slow answer is still applied. An answer older than the one applied is left out;
 * one equal to the views keeps the same array.
 */
class CodeNodesReader {
  views: readonly SessionCodeNodeView[] = NO_VIEWS;
  private readonly listeners = new Set<() => void>();
  private sent = 0;
  private applied = 0;
  private inFlight = false;
  private again = false;
  private timer: ReturnType<typeof setTimeout> | null = null;
  /** The session state the last read followed; empty once no view watches (the next one reads again). */
  private revision = '';

  private readonly client: CodeNodesApiClient;
  private readonly sessionId: string;

  constructor(client: CodeNodesApiClient, sessionId: string) {
    this.client = client;
    this.sessionId = sessionId;
  }

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return (): void => {
      this.listeners.delete(listener);
      if (this.listeners.size === 0) this.stop();
    };
  }

  /** Reads when the session's state moved on since the last read. */
  refreshFor(revision: string): void {
    if (revision === this.revision) return;
    this.revision = revision;
    this.refresh();
  }

  /** Reads now, or right after the answer in flight. */
  refresh(): void {
    if (this.listeners.size === 0) return;
    if (this.inFlight) { this.again = true; return; }
    this.clearTimer();
    this.inFlight = true;
    const seq = (this.sent += 1);
    const settle = (): void => {
      this.inFlight = false;
      if (this.listeners.size === 0) return;
      if (this.again) { this.again = false; this.refresh(); return; }
      if (this.views.some((view) => view.status === 'Running')) this.timer = setTimeout(() => { this.timer = null; this.refresh(); }, CODE_NODES_POLL_MS);
    };
    void this.client.listSessionCodeNodes(this.sessionId).then(
      (answer) => {
        if (seq > this.applied) {
          this.applied = seq;
          if (JSON.stringify(answer.nodes) !== JSON.stringify(this.views)) {
            this.views = answer.nodes;
            for (const listener of this.listeners) listener();
          }
        }
        settle();
      },
      // An error keeps what was read last (no Code rows is the calm failure).
      () => { settle(); },
    );
  }

  private stop(): void {
    this.clearTimer();
    this.again = false;
    this.revision = '';
  }

  private clearTimer(): void {
    if (this.timer !== null) { clearTimeout(this.timer); this.timer = null; }
  }
}

const readers = new WeakMap<CodeNodesApiClient, Map<string, CodeNodesReader>>();

function readerFor(client: CodeNodesApiClient, sessionId: string): CodeNodesReader {
  const bySession = readers.get(client) ?? new Map<string, CodeNodesReader>();
  readers.set(client, bySession);
  const found = bySession.get(sessionId);
  if (found !== undefined) return found;
  const made = new CodeNodesReader(client, sessionId);
  bySession.set(sessionId, made);
  return made;
}

const NO_SUBSCRIBE = (): (() => void) => (): void => undefined;
const NO_READ = (): readonly SessionCodeNodeView[] => NO_VIEWS;

/** The one client the views share when no test gives one (one per base URL). */
let daemonClient: { readonly baseUrl: string; readonly client: CodeNodesApiClient } | null = null;
function sharedDaemonClient(): CodeNodesApiClient {
  const baseUrl = resolveApiBaseUrl();
  if (daemonClient?.baseUrl !== baseUrl) daemonClient = { baseUrl, client: createCodeNodesApiClient(baseUrl) };
  return daemonClient.client;
}

/**
 * The session's Code nodes as `GET /api/sessions/{id}/code-nodes` answers them, through the one
 * reader of the session: read again when the session or one of its turns changes and when a Code
 * node's state changes on the session's stream. A session whose flow has no Code node asks nothing.
 */
export function useSessionCodeNodes(session: Session): SessionCodeNodes {
  const given = useContext(SessionCodeNodesClientContext);
  const sessionClient = useSessionStore((s) => s.client);
  const stream = useSessionStore((s) => s.eventStreamClient);
  // Keyed on what the snapshot says, not on its object: an update of the session keeps the listener.
  const declaredKey = JSON.stringify(declaredEntries(session.launch_snapshot));
  const declared = useMemo((): ReadonlyMap<string, readonly string[]> => {
    const entries: unknown = JSON.parse(declaredKey);
    return isDeclaredEntries(entries) && entries.length > 0 ? new Map(entries) : NO_FIELDS;
  }, [declaredKey]);
  // Without a daemon (a test with no session client) nothing is asked.
  const client = given ?? (sessionClient != null ? sharedDaemonClient() : null);
  const hasCode = declared.size > 0;
  const reader = useMemo(() => (client !== null && hasCode ? readerFor(client, session.id) : null), [client, hasCode, session.id]);
  const subscribe = useMemo(() => (reader === null ? NO_SUBSCRIBE : (listener: () => void): (() => void) => reader.subscribe(listener)), [reader]);
  const read = useMemo(() => (reader === null ? NO_READ : (): readonly SessionCodeNodeView[] => reader.views), [reader]);
  const views = useSyncExternalStore(subscribe, read);
  const revision = `${session.status}:${String(session.current_round)}:${session.turns.map((turn) => turn.status).join(',')}`;

  useEffect(() => { reader?.refreshFor(revision); }, [reader, revision]);

  useEffect(() => {
    if (reader === null || stream === null) return undefined;
    const handle = stream.openSessionStream(session.id, {
      onEvent: (frame): void => {
        if (frame.stream === 'run' && frame.eventType === 'NodeStateChanged' && frame.node_id !== null && declared.has(frame.node_id)) reader.refresh();
      },
    });
    return (): void => { handle.close(); };
  }, [reader, stream, session.id, declared]);

  return { views, declared };
}
