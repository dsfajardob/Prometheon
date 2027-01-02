import { useEffect, useRef, useState } from 'react';
import type { InvocationDetailResponse } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';

/** How many runs are read at once: a step of many cards reads its runs a few at a time. */
const AT_ONCE = 2;
/** How many sessions keep their runs' words between mounts, the latest opened first kept. */
const KEPT_SESSIONS = 8;
/** How many runs' words a session keeps, the latest read first kept. */
const KEPT_RUNS = 300;

export type LoadClosingWords = (invocationId: string, options: { readonly signal: AbortSignal }) => Promise<Pick<InvocationDetailResponse, 'output_text'>>;

/**
 * The words of the runs read so far, per session, kept while the app is open: a stored run never
 * changes, so stepping back to a step shows its words without reading them again.
 */
const kept = new Map<string, Map<string, string | null>>();

function keep(sessionId: string, runId: string, text: string | null): void {
  const runs = kept.get(sessionId) ?? new Map<string, string | null>();
  kept.delete(sessionId);
  kept.set(sessionId, runs);
  runs.delete(runId);
  runs.set(runId, text);
  for (const old of kept.keys()) {
    if (kept.size <= KEPT_SESSIONS) break;
    kept.delete(old);
  }
  for (const old of runs.keys()) {
    if (runs.size <= KEPT_RUNS) break;
    runs.delete(old);
  }
}

function keptWords(sessionId: string, runIds: readonly string[]): Map<string, string | null> {
  const runs = kept.get(sessionId);
  const words = new Map<string, string | null>();
  if (runs === undefined) return words;
  for (const id of runIds) {
    const text = runs.get(id);
    if (text !== undefined) words.set(id, text);
  }
  return words;
}

/** Forgets every kept word (for tests). */
export function forgetClosingWords(): void {
  kept.clear();
}

/** One mount's reading: what it asked for, what waits, what is in flight, and how to stop it all. */
interface Reading {
  readonly asked: Set<string>;
  readonly queue: string[];
  active: number;
  readonly stop: AbortController;
}

/**
 * What each of these ended runs of `sessionId` said last: the `output_text` of its stored record
 * (`GET /api/invocations/{id}`, secrets already replaced by the daemon's mark), read once per run,
 * two at a time, and kept for the session across mounts (a stored run never changes). Leaving the
 * view stops its reading: what waits is dropped and the reads in flight are cancelled. A failed
 * read, or no client to read with, gives `null` and is not kept; a run not read yet is not in the
 * map.
 */
export function useClosingWords(sessionId: string, runIds: readonly string[], load?: LoadClosingWords): ReadonlyMap<string, string | null> {
  const storeLoad = useSessionStore((state) => state.client?.getInvocationDetail);
  const read = load ?? storeLoad;
  const [words, setWords] = useState<ReadonlyMap<string, string | null>>(() => keptWords(sessionId, runIds));
  const reading = useRef<Reading | null>(null);
  useEffect(() => {
    const own: Reading = { asked: new Set(), queue: [], active: 0, stop: new AbortController() };
    reading.current = own;
    return (): void => {
      own.queue.length = 0;
      own.stop.abort();
      if (reading.current === own) reading.current = null;
    };
  }, []);
  const key = runIds.join('\n');
  useEffect(() => {
    const own = reading.current;
    if (own === null) return;
    const put = (entries: readonly (readonly [string, string | null])[]): void => {
      if (own.stop.signal.aborted || entries.length === 0) return;
      setWords((prev) => {
        let next: Map<string, string | null> | null = null;
        for (const [id, text] of entries) {
          if (prev.has(id) && prev.get(id) === text) continue;
          next ??= new Map(prev);
          next.set(id, text);
        }
        return next ?? prev;
      });
    };
    const ids = key.length === 0 ? [] : key.split('\n');
    const known = keptWords(sessionId, ids);
    put([...known]);
    const todo = ids.filter((id) => !known.has(id) && !own.asked.has(id));
    if (todo.length === 0) return;
    // No client yet: nothing to read, so each run says it ended; a client that comes reads them.
    if (read === undefined) {
      put(todo.map((id) => [id, null] as const));
      return;
    }
    for (const id of todo) own.asked.add(id);
    own.queue.push(...todo);
    const pump = (): void => {
      while (own.active < AT_ONCE && !own.stop.signal.aborted) {
        const id = own.queue.shift();
        if (id === undefined) return;
        own.active += 1;
        read(id, { signal: own.stop.signal })
          .then(
            (detail) => {
              if (own.stop.signal.aborted) return;
              const text = detail.output_text ?? null;
              keep(sessionId, id, text);
              put([[id, text]]);
            },
            () => { put([[id, null]]); },
          )
          .finally(() => { own.active -= 1; pump(); });
      }
    };
    pump();
  }, [sessionId, key, read]);
  return words;
}
