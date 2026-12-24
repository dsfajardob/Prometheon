import type { ProcessCommandLineRequest, ProcessCommandLineResponse } from '@prometheon/contracts';
import { Spec002ApiError, expectBoolean, expectNumber, expectRecord, expectStringArray, fetchJson, normalizeBaseUrl } from './wireHelpers';

// The full command of one running process, read by the daemon at the moment it is asked for
// (`POST /api/invocations/{id}/processes/command`). Nothing here keeps it: no store, no cache, no
// log. The caller shows it and drops it.

/** What one read gave: the command, or one calm sentence saying why it is not shown. */
export type ProcessCommandRead =
  | { readonly status: 'shown'; readonly command: ProcessCommandLineResponse }
  | { readonly status: 'refused'; readonly sentence: string };

export interface InsideApiClient {
  /** Asks the daemon for the command of one kept process of the run; it never throws. */
  readonly readProcessCommand: (invocationId: string, request: ProcessCommandLineRequest) => Promise<ProcessCommandRead>;
}

/** One sentence per answer of the route; any other failure reads as {@link PROCESS_COMMAND_UNREAD}. */
const REFUSALS: Readonly<Partial<Record<number, string>>> = {
  404: 'This process is no longer running, or can no longer be told apart, so its command is not read.',
  403: 'The command of this process is never shown.',
  422: 'The command of this process cannot be read on this system.',
  429: 'The command of this process is being read already.',
  503: 'The command of this process could not be read in time.',
};
export const PROCESS_COMMAND_UNREAD = 'The command of this process could not be read.';

export function processCommandRefusal(status: number): string {
  return REFUSALS[status] ?? PROCESS_COMMAND_UNREAD;
}

export function parseProcessCommandLine(raw: unknown, f: string = 'ProcessCommandLineResponse'): ProcessCommandLineResponse {
  const r = expectRecord(raw, f);
  return {
    arguments: expectStringArray(r['arguments'], `${f}.arguments`),
    cut: expectBoolean(r['cut'], `${f}.cut`),
    more: expectNumber(r['more'], `${f}.more`),
  };
}

export function createInsideApiClient(baseUrl: string): InsideApiClient {
  const root = `${normalizeBaseUrl(baseUrl)}/api`;
  return {
    readProcessCommand: async (invocationId, request) => {
      const url = `${root}/invocations/${encodeURIComponent(invocationId)}/processes/command`;
      const init: RequestInit = {
        method: 'POST', cache: 'no-store', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ pid: request.pid, first_seen_utc_ms: request.first_seen_utc_ms }),
      };
      try {
        return { status: 'shown', command: await fetchJson(url, init, parseProcessCommandLine) };
      } catch (err: unknown) {
        // A parse failure answers with the HTTP status of a success; it is a failed read all the same.
        return { status: 'refused', sentence: processCommandRefusal(err instanceof Spec002ApiError ? err.status : 0) };
      }
    },
  };
}
