import type { ReactElement } from 'react';
import type { LogLineEntry } from '@prometheon/contracts';
import { part, useI18n } from '@prometheon/ui';

export interface UnknownEventsSummary {
  readonly count: number;
  readonly kinds: readonly (readonly [string, number])[];
  readonly samples: readonly string[];
}

/** The line the daemon's harness runner writes after an invocation whose CLI emitted unknown events. */
const REPORT_LINE = /^\[harness\] (\d+) unknown stream event\(s\): (.*)$/;
const SAMPLES_SEPARATOR = '; samples: ';
const MAX_SAMPLES = 5;

/**
 * Adds up the unknown-event reports of every invocation in this node's log. Only the runner's own
 * System lines count, so agent output cannot fake a report. A report's samples stay one block:
 * the runner joins them with " | ", which real CLI lines can also contain.
 */
export function summarizeUnknownEvents(
  logs: readonly LogLineEntry[],
): UnknownEventsSummary | null {
  let count = 0;
  const kinds = new Map<string, number>();
  const samples: string[] = [];
  for (const line of logs) {
    if (line.stream !== 'System') continue;
    const match = REPORT_LINE.exec(line.text.trim());
    if (match === null) continue;
    count += Number(match[1] ?? '0');
    const rest = match[2] ?? '';
    const cut = rest.indexOf(SAMPLES_SEPARATOR);
    const breakdown = cut === -1 ? rest : rest.slice(0, cut);
    for (const pair of breakdown.split(', ')) {
      const eq = pair.lastIndexOf('=');
      if (eq <= 0) continue;
      const kind = pair.slice(0, eq);
      kinds.set(kind, (kinds.get(kind) ?? 0) + Number(pair.slice(eq + 1)));
    }
    const reportSamples = cut === -1 ? '' : rest.slice(cut + SAMPLES_SEPARATOR.length);
    if (samples.length < MAX_SAMPLES && reportSamples.length > 0) samples.push(reportSamples);
  }
  return count > 0 ? { count, kinds: [...kinds.entries()], samples } : null;
}

export function UnknownEventsNotice(props: {
  readonly logs: readonly LogLineEntry[];
}): ReactElement | null {
  const summary = summarizeUnknownEvents(props.logs);
  const { t } = useI18n();
  if (summary === null) {
    return null;
  }
  return (
    <details
      data-testid="inspector-unknown-events"
      className="rounded-md border border-status-warning/40 bg-status-warning/12 px-3 py-2 text-xs text-status-warning"
    >
      <summary {...part('row')} className="cursor-pointer select-none">
        <span className="tabular-nums">{t(summary.count === 1 ? 'unknownEvents.said.one' : 'unknownEvents.said.other', { count: summary.count })}</span>
      </summary>
      <div className="mt-2 space-y-2 text-foreground">
        <ul className="space-y-0.5">
          {summary.kinds.map(([kind, kindCount]) => (
            <li key={kind} className="flex justify-between gap-3 font-mono">
              <span className="truncate">{kind}</span>
              <span className="tabular-nums text-muted-foreground">
                {String(kindCount)}
              </span>
            </li>
          ))}
        </ul>
        {summary.samples.length > 0 ? (
          <pre {...part('code')} className="max-h-40 overflow-auto whitespace-pre-wrap break-all rounded-sm bg-muted px-2 py-1.5 font-mono text-muted-foreground">
            {summary.samples.join('\n')}
          </pre>
        ) : null}
      </div>
    </details>
  );
}
