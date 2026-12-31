import { useEffect, useRef, useState } from 'react';
import type { InvocationDetailResponse } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';

/** How many runs are read at once: a step of many cards reads its runs a few at a time. */
const AT_ONCE = 2;

export type LoadClosingWords = (invocationId: string) => Promise<Pick<InvocationDetailResponse, 'output_text'>>;

/**
 * What each of these ended runs said last: the `output_text` of its stored record
 * (`GET /api/invocations/{id}`, secrets already replaced by the daemon's mark), read once per run
 * while the view is open, two at a time. A stored run never changes, so nothing is read again. A
 * failed read, or no client to read with, gives `null`; a run not read yet is not in the map.
 */
export function useClosingWords(runIds: readonly string[], load?: LoadClosingWords): ReadonlyMap<string, string | null> {
  const storeLoad = useSessionStore((state) => state.client?.getInvocationDetail);
  const read = load ?? storeLoad;
  const [words, setWords] = useState<ReadonlyMap<string, string | null>>(() => new Map());
  const asked = useRef(new Set<string>());
  const queue = useRef<string[]>([]);
  const active = useRef(0);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return (): void => { mounted.current = false; };
  }, []);
  const key = runIds.join('\n');
  useEffect(() => {
    const todo = key.length === 0 ? [] : key.split('\n').filter((id) => !asked.current.has(id));
    if (todo.length === 0) return;
    for (const id of todo) asked.current.add(id);
    const put = (entries: readonly (readonly [string, string | null])[]): void => {
      if (!mounted.current) return;
      setWords((prev) => {
        const next = new Map(prev);
        for (const [id, text] of entries) next.set(id, text);
        return next;
      });
    };
    if (read === undefined) {
      put(todo.map((id) => [id, null] as const));
      return;
    }
    queue.current.push(...todo);
    const pump = (): void => {
      while (active.current < AT_ONCE) {
        const id = queue.current.shift();
        if (id === undefined) return;
        active.current += 1;
        read(id)
          .then((detail) => { put([[id, detail.output_text ?? null]]); }, () => { put([[id, null]]); })
          .finally(() => { active.current -= 1; pump(); });
      }
    };
    pump();
  }, [key, read]);
  return words;
}
