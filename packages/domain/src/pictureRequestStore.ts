import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type { CardId, PictureRequest, PictureRequestId, SessionId } from '@prometheon/contracts';
import type { DurableEventFrame } from './eventStreamClient';
import type { PictureRequestApiClient } from './pictureRequestApiClient';
import { parsePictureRequest } from './pictureRequestApiClient';
import { Spec002ApiError } from './wireHelpers';

/** The picture requests of one session, oldest first. */
export interface SessionPictureRequests {
  readonly requests: readonly PictureRequest[];
  readonly status: 'loading' | 'ready' | 'error';
  readonly error: string | null;
}

export interface PictureRequestStoreData {
  readonly bySession: Readonly<Record<SessionId, SessionPictureRequests>>;
}

export interface PictureRequestStoreState extends PictureRequestStoreData {
  /** Reads the session's requests. A request that a frame changed after the read started keeps the frame's version. */
  readonly load: (client: PictureRequestApiClient, sessionId: SessionId) => Promise<void>;
  /** Takes a `picture_requested` or `picture_fulfilled` frame; any other frame is ignored. */
  readonly applyFrame: (frame: DurableEventFrame) => void;
  /** Takes a request the daemon answered (an upload or a pick) as fresh as a frame. */
  readonly receive: (request: PictureRequest) => void;
}

const EMPTY: SessionPictureRequests = { requests: [], status: 'loading', error: null };

const byAskedTime = (a: PictureRequest, b: PictureRequest): number =>
  a.asked_at_utc_ms - b.asked_at_utc_ms || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);

/** A request only moves from pending to fulfilled: a pending copy never replaces a fulfilled one. */
const fresher = (known: PictureRequest | undefined, incoming: PictureRequest): PictureRequest =>
  known?.state.state === 'fulfilled' && incoming.state.state === 'pending' ? known : incoming;

/** How many requests of the session are still pending; with `cardId`, only those of that card. */
export function pendingPictureCount(data: PictureRequestStoreData, sessionId: SessionId, cardId?: CardId): number {
  const requests = data.bySession[sessionId]?.requests ?? [];
  return requests.filter((r) => r.state.state === 'pending' && (cardId === undefined || r.card_id === cardId)).length;
}

export function createPictureRequestStore(): UseBoundStore<StoreApi<PictureRequestStoreState>> {
  return create<PictureRequestStoreState>((set, get) => {
    // A clock of what the store has heard: frames stamp the request they carry, reads remember when they started.
    let clock = 0;
    const heardAt = new Map<PictureRequestId, number>();
    const latestRead = new Map<SessionId, number>();

    const patch = (sessionId: SessionId, next: (cur: SessionPictureRequests) => SessionPictureRequests): void =>
      set((s) => ({ bySession: { ...s.bySession, [sessionId]: next(s.bySession[sessionId] ?? EMPTY) } }));

    return {
      bySession: {},

      async load(client, sessionId) {
        clock += 1;
        const startedAt = clock;
        latestRead.set(sessionId, startedAt);
        patch(sessionId, (cur) => ({ ...cur, status: cur.status === 'ready' ? 'ready' : 'loading' }));
        try {
          const answer = await client.listPictureRequests(sessionId);
          if (latestRead.get(sessionId) !== startedAt) return;
          patch(sessionId, (cur) => {
            const known = new Map(cur.requests.map((r) => [r.id, r]));
            const merged = new Map(answer.map((r) => [r.id, fresher(known.get(r.id), r)]));
            for (const r of cur.requests) {
              if ((heardAt.get(r.id) ?? 0) > startedAt) merged.set(r.id, fresher(merged.get(r.id), r));
            }
            return { requests: [...merged.values()].sort(byAskedTime), status: 'ready', error: null };
          });
        } catch (err: unknown) {
          if (latestRead.get(sessionId) !== startedAt) return;
          const error = err instanceof Spec002ApiError ? err.detail : err instanceof Error ? err.message : 'Could not read the picture requests.';
          patch(sessionId, (cur) => ({ ...cur, status: 'error', error }));
        }
      },

      applyFrame(frame) {
        if (frame.stream !== 'session' || (frame.eventType !== 'picture_requested' && frame.eventType !== 'picture_fulfilled')) return;
        let request: PictureRequest;
        try {
          request = parsePictureRequest(frame.event['request'], `${frame.eventType}.request`);
        } catch {
          return;
        }
        get().receive(request);
      },

      receive(request) {
        clock += 1;
        heardAt.set(request.id, clock);
        patch(request.session_id, (cur) => {
          const known = cur.requests.find((r) => r.id === request.id);
          const others = cur.requests.filter((r) => r.id !== request.id);
          return { ...cur, requests: [...others, fresher(known, request)].sort(byAskedTime) };
        });
      },
    };
  });
}

export const usePictureRequestStore: UseBoundStore<StoreApi<PictureRequestStoreState>> = createPictureRequestStore();
