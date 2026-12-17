import { useEffect, useState } from 'react';
import type { InvocationRecord, NodeRunStatus } from '@prometheon/contracts';

type LoadInvocation = (invocationId: string) => Promise<InvocationRecord>;

/** Reads in flight or done, per loader and per invocation and status: one GET per status change. */
const reads = new WeakMap<LoadInvocation, Map<string, Promise<InvocationRecord>>>();
const KEPT_READS = 32;

function readOnce(load: LoadInvocation, invocationId: string, status: string): Promise<InvocationRecord> {
  const byKey = reads.get(load) ?? new Map<string, Promise<InvocationRecord>>();
  reads.set(load, byKey);
  const key = `${invocationId}\u0000${status}`;
  const known = byKey.get(key);
  if (known !== undefined) return known;
  const read = load(invocationId);
  byKey.set(key, read);
  // A failed read is not kept: the next view of the node tries again.
  read.then(undefined, () => { byKey.delete(key); });
  for (const old of byKey.keys()) {
    if (byKey.size <= KEPT_READS) break;
    byKey.delete(old);
  }
  return read;
}

/**
 * The stored record of `invocationId`, read through the injected loader. It is stored when the
 * invocation ends, so nothing is read while the node is pending or running, and each later
 * status reads it once, shared by every view of the node; a failed read shows none.
 */
export function useInvocationRecord(
  invocationId: string | null,
  load: LoadInvocation | null,
  status: NodeRunStatus | null | undefined,
): InvocationRecord | null {
  const [record, setRecord] = useState<InvocationRecord | null>(null);
  const running = status === 'Pending' || status === 'Running';
  useEffect(() => {
    if (invocationId === null || load === null || running) return undefined;
    let live = true;
    readOnce(load, invocationId, status ?? '').then(
      (next) => { if (live) setRecord(next); },
      () => { if (live) setRecord(null); },
    );
    return (): void => { live = false; };
  }, [invocationId, load, running, status]);
  return record !== null && record.id === invocationId ? record : null;
}
