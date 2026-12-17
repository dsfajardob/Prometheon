import { useEffect, useState } from 'react';
import type { InvocationRecord } from '@prometheon/contracts';

/**
 * The stored record of `invocationId`, read through the injected loader. It is stored when the
 * invocation ends, so `refreshKey` (the node's status) reads it again; a failed read shows none.
 */
export function useInvocationRecord(
  invocationId: string | null,
  load: ((invocationId: string) => Promise<InvocationRecord>) | null,
  refreshKey: string,
): InvocationRecord | null {
  const [record, setRecord] = useState<InvocationRecord | null>(null);
  useEffect(() => {
    if (invocationId === null || load === null) return undefined;
    let live = true;
    load(invocationId).then(
      (next) => { if (live) setRecord(next); },
      () => { if (live) setRecord(null); },
    );
    return (): void => { live = false; };
  }, [invocationId, load, refreshKey]);
  return record !== null && record.id === invocationId ? record : null;
}
