import { Suspense, lazy, useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  ChildHandoverStatus,
  HandoverRecord,
  Session,
  SessionId,
  SessionTreeRow,
  TurnId,
} from '@prometheon/contracts';
import { CHILD_SESSION_EVENT_TYPES, createHandoversApiClient, useSessionStore } from '@prometheon/domain';
import type { HandoversApiClient } from '@prometheon/domain';
import { loadHandoverDrawer } from '@prometheon/inspectors';
import { getLocale, toast, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

// What the flow steps of a session (its child sessions) handed back: read from the daemon
// (`GET /api/sessions/{id}/handovers`, and `/tree` for status and cards), again whenever the
// session's stream says a child started, ended or handed back. Nothing is read for a session
// whose flow has no flow step.

const HandoverDrawer = lazy(loadHandoverDrawer);

const REFRESH_EVENT_TYPES: ReadonlySet<string> = new Set<string>(['handover_made', ...CHILD_SESSION_EVENT_TYPES]);
const NO_ROWS: readonly SessionTreeRow[] = [];
const NO_HANDOVERS: ReadonlyMap<SessionId, HandoverRecord> = new Map();

export interface SessionHandovers {
  /** The session's tree (top first), when it was asked for. */
  readonly rows: readonly SessionTreeRow[];
  /** What each child session handed back, by child. */
  readonly byChild: ReadonlyMap<SessionId, HandoverRecord>;
  readonly error: string | null;
  readonly client: HandoversApiClient;
  /** Puts a record the daemon answered in place (after "Write it as text"). */
  readonly put: (record: HandoverRecord) => void;
}

interface Loaded {
  readonly sessionId: SessionId;
  readonly revision: string;
  readonly rows: readonly SessionTreeRow[];
  readonly byChild: ReadonlyMap<SessionId, HandoverRecord>;
  readonly error: string | null;
}

function hasFlowSteps(session: Session): boolean {
  return (session.launch_snapshot?.flow.subflow_nodes ?? []).length > 0;
}

export function useSessionHandovers(session: Session, withTree: boolean): SessionHandovers {
  const sessionClient = useSessionStore((s) => s.client);
  const stream = useSessionStore((s) => s.eventStreamClient);
  const client = useMemo(() => createHandoversApiClient(resolveApiBaseUrl()), []);
  const enabled = hasFlowSteps(session);
  const [tick, setTick] = useState(0);
  const [loaded, setLoaded] = useState<Loaded | null>(null);

  useEffect(() => {
    if (!enabled || stream === null) return undefined;
    const handle = stream.openSessionStream(session.id, {
      onEvent: (frame): void => { if (frame.stream === 'session' && REFRESH_EVENT_TYPES.has(frame.eventType)) setTick((t) => t + 1); },
    });
    return (): void => { handle.close(); };
  }, [enabled, stream, session.id]);

  const refreshRevision = `${session.status}:${String(tick)}`;

  useEffect(() => {
    if (!enabled) return undefined;
    let live = true;
    const tree = withTree && sessionClient != null ? sessionClient.getSessionTree(session.id) : Promise.resolve(null);
    void Promise.all([client.listHandovers(session.id), tree]).then(
      ([records, answer]) => {
        if (live) {
          setLoaded({
            sessionId: session.id,
            revision: refreshRevision,
            rows: answer?.rows ?? NO_ROWS,
            byChild: new Map(records.map((r) => [r.child_session_id, r])),
            error: null,
          });
        }
      },
      (err: unknown) => {
        const error = err instanceof Error ? err.message : tr('childHandovers.unread');
        if (live) {
          setLoaded((prev) => (prev?.sessionId === session.id
            ? { ...prev, revision: refreshRevision, error }
            : { sessionId: session.id, revision: refreshRevision, rows: NO_ROWS, byChild: NO_HANDOVERS, error }));
        }
      },
    );
    return (): void => { live = false; };
  }, [enabled, withTree, sessionClient, client, session.id, refreshRevision]);

  const current = loaded?.sessionId === session.id ? loaded : null;
  return {
    rows: current?.rows ?? NO_ROWS,
    byChild: current?.byChild ?? NO_HANDOVERS,
    error: current?.error ?? null,
    client,
    put: (record) => {
      setLoaded((prev) => (prev === null ? prev : { ...prev, byChild: new Map(prev.byChild).set(record.child_session_id, record) }));
    },
  };
}

export interface HandoverChip {
  readonly childSessionId: SessionId;
  readonly label: string;
  readonly status: ChildHandoverStatus;
}

/** The newest handover of each flow step, by the turn it ran in (its step, and its round when known). */
export function handoverChipsByTurn(session: Session, byChild: ReadonlyMap<SessionId, HandoverRecord>): ReadonlyMap<TurnId, readonly HandoverChip[]> {
  const steps = session.launch_snapshot?.flow.subflow_nodes ?? [];
  const newest = new Map<string, readonly [TurnId, HandoverChip]>();
  for (const record of [...byChild.values()].sort((a, b) => a.created_at_utc_ms - b.created_at_utc_ms)) {
    // A handover from deeper in the tree (opened from a frame) is not one of this session's steps.
    if (record.parent_session_id !== session.id) continue;
    const step = steps.find((s) => s.node_id === record.parent_node_id);
    const turns = step === undefined ? [] : session.turns.filter((t) => t.step_id != null && t.step_id === step.turn_id);
    const turn = turns.find((t) => t.round === record.parent_round) ?? turns.at(-1);
    if (step === undefined || turn === undefined) continue;
    newest.set(`${turn.id}\u0000${step.node_id}`, [turn.id, { childSessionId: record.child_session_id, label: step.label, status: record.status }]);
  }
  const out = new Map<TurnId, HandoverChip[]>();
  for (const [turnId, chip] of newest.values()) out.set(turnId, [...(out.get(turnId) ?? []), chip]);
  return out;
}

/** The child's own cards and those of every session below it. */
export function cardsInside(rows: readonly SessionTreeRow[], childId: SessionId): number {
  const parentOf = new Map(rows.map((r) => [r.session_id, r.parent_session_id ?? null]));
  const below = (id: SessionId): boolean => {
    let at: SessionId | null = id;
    for (let hops = 0; at !== null && hops <= rows.length; hops += 1) {
      if (at === childId) return true;
      at = parentOf.get(at) ?? null;
    }
    return false;
  };
  return rows.reduce((sum, r) => (below(r.session_id) ? sum + r.cards_count : sum), 0);
}

/** The name of the flow a handover's child ran, as the top session froze it at its start. */
export function handoverFlowName(session: Session, record: HandoverRecord): string | undefined {
  return (session.launch_snapshot?.tree_flows ?? []).find((t) => t.flow_id === record.flow_id)?.flow.name;
}

/** The handover drawer of one child, loaded when first opened; "Write it as text" asks the daemon for prose. */
export function HandoverDrawerHost(props: {
  readonly session: Session;
  readonly handovers: SessionHandovers;
  readonly childId: SessionId;
  /** Shown until `handovers` holds the child's record: a handover from deeper in the tree. */
  readonly record?: HandoverRecord | undefined;
  readonly onClose: () => void;
}): ReactElement | null {
  const { session, handovers, childId, onClose } = props;
  const [writing, setWriting] = useState(false);
  const record = handovers.byChild.get(childId) ?? props.record;
  if (record === undefined) return null;
  // Only this session's own flow has the loop of a direct child's step.
  const loop = record.parent_session_id !== session.id ? undefined : (session.launch_snapshot?.flow.loops ?? []).find((l) => l.member_node_ids.includes(record.parent_node_id));
  const write = (): void => {
    setWriting(true);
    void handovers.client.writeHandoverText(childId).then(
      (saved) => { handovers.put(saved); },
      (err: unknown) => { toast.error(err instanceof Error ? err.message : tr('childHandovers.notWritten')); },
    ).finally(() => { setWriting(false); });
  };
  return (
    <div className="fixed inset-y-0 right-0 z-40 flex">
      <Suspense fallback={null}>
        <HandoverDrawer
          handover={record}
          flowName={handoverFlowName(session, record)}
          apiBaseUrl={resolveApiBaseUrl()}
          loopPassLimit={loop?.policy.max_iterations}
          onWriteAsText={write}
          writingText={writing}
          onClose={onClose}
        />
      </Suspense>
    </div>
  );
}
