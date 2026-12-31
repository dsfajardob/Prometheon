import { createContext, useEffect, useRef, useState } from 'react';
import type { Context } from 'react';
import type { InvocationRecord, RunId, SessionId } from '@prometheon/contracts';
import { Spec002ApiError, createInvocationsApiClient } from '@prometheon/domain';

export interface SessionInvocationContextValue {
  readonly onInspectInvocation: (invocationId: string) => void;
  readonly invocations: readonly InvocationRecord[];
  /** The invocation the inspector shows now, so the control that opened it reads as pressed. */
  readonly inspectedInvocationId?: string | null | undefined;
}

export const SessionInvocationContext: Context<SessionInvocationContextValue | null> =
  createContext<SessionInvocationContextValue | null>(null);

const EMPTY_RUN_INVOCATIONS: readonly InvocationRecord[] = [];

function isAbortError(err: unknown): boolean {
  return err instanceof Error && err.name === 'AbortError';
}

/** Loads historical invocations for a session (`GET /api/sessions/{id}/invocations`) or fallback run (`GET /api/runs/{id}/invocations`). */
export function useRunInvocations(params: {
  readonly sessionId?: SessionId | null | undefined;
  readonly runId: RunId | null;
  readonly propInvocations?: readonly InvocationRecord[] | undefined;
  readonly loadSessionInvocations?: ((sessionId: SessionId) => Promise<readonly InvocationRecord[]>) | undefined;
  readonly loadRunInvocations?: ((runId: RunId) => Promise<readonly InvocationRecord[]>) | undefined;
  readonly apiBaseUrl: string;
  readonly enabled: boolean;
  readonly refreshKey?: number | undefined;
  readonly onError?: ((error: Error) => void) | undefined;
}): readonly InvocationRecord[] {
  const { sessionId = null, runId, propInvocations, loadSessionInvocations, loadRunInvocations, apiBaseUrl, enabled, refreshKey, onError } = params;
  const scopeKey = `${sessionId ?? ''}\0${runId ?? ''}`;
  const [loaded, setLoaded] = useState<{ readonly scopeKey: string; readonly refreshKey: number; readonly items: readonly InvocationRecord[] } | null>(null);
  const onErrorRef = useRef<((error: Error) => void) | undefined>(onError);
  useEffect(() => { onErrorRef.current = onError; }, [onError]);

  useEffect(() => {
    if (propInvocations !== undefined || (sessionId === null && runId === null) || (!enabled && loadRunInvocations === undefined)) return undefined;
    let live = true;
    const controller = new AbortController();
    const { signal } = controller;
    const invocationsClient = createInvocationsApiClient(apiBaseUrl);

    const load = async (): Promise<readonly InvocationRecord[]> => {
      if (runId !== null && loadRunInvocations !== undefined) return loadRunInvocations(runId);
      if (sessionId !== null) {
        let bySession: readonly InvocationRecord[];
        if (loadSessionInvocations !== undefined) {
          bySession = await loadSessionInvocations(sessionId);
        } else if (invocationsClient.listSessionInvocations !== undefined) {
          try {
            bySession = await invocationsClient.listSessionInvocations(sessionId, { signal });
          } catch (err: unknown) {
            if (runId !== null && err instanceof Spec002ApiError && err.status === 404) {
              bySession = EMPTY_RUN_INVOCATIONS;
            } else {
              throw err;
            }
          }
        } else {
          bySession = EMPTY_RUN_INVOCATIONS;
        }
        if (bySession.length > 0 || runId === null) return bySession;
      }
      if (runId !== null && invocationsClient.listRunInvocations !== undefined) {
        return invocationsClient.listRunInvocations(runId, { signal });
      }
      return EMPTY_RUN_INVOCATIONS;
    };

    void load().then(
      (items) => {
        if (live && !signal.aborted) setLoaded({ scopeKey, refreshKey: refreshKey ?? 0, items });
      },
      (err: unknown) => {
        if (!live || signal.aborted || isAbortError(err)) return;
        const normalized = err instanceof Error ? err : new Error(String(err));
        onErrorRef.current?.(normalized);
      },
    );
    return (): void => {
      live = false;
      controller.abort();
    };
  }, [propInvocations, sessionId, runId, scopeKey, loadSessionInvocations, loadRunInvocations, apiBaseUrl, enabled, refreshKey]);
  return propInvocations ?? (loaded?.scopeKey === scopeKey ? loaded.items : EMPTY_RUN_INVOCATIONS);
}
