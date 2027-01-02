import type { ReactElement } from 'react';
import type { NodeRunStatus, SessionCodeNodeView, SessionLaunchSnapshot } from '@prometheon/contracts';
import { CodeRunOutput } from '@prometheon/inspectors';
import { StatusIndicator, codeLatencyText, part, useI18n, useLiveClock } from '@prometheon/ui';
import type { CodeLatencyFacts, StatusShape } from '@prometheon/ui';

const CODE_GLYPH = '</>';

function nodeStatusShape(status: NodeRunStatus): StatusShape {
  switch (status) {
    case 'Running': return 'running';
    case 'Succeeded': return 'done';
    case 'Failed': return 'failed';
    case 'Skipped': return 'skipped';
    case 'Cancelled':
    case 'RolledBack': return 'stuck';
    case 'Pending': return 'idle';
    default: return status satisfies never;
  }
}

/** When each Code node of the flow a session launched is stopped, in seconds, by node id. */
export function codeTimeouts(snapshot: SessionLaunchSnapshot | null | undefined): ReadonlyMap<string, number> {
  return new Map((snapshot?.flow.code_nodes ?? []).map((node) => [node.node_id, node.timeout_secs ?? 300]));
}

/** A session view of a Code node, read as the time line's facts (the project's history was asked). */
export function codeViewFacts(view: SessionCodeNodeView, nowMs: number, timeoutSecs: number): CodeLatencyFacts {
  return {
    status: view.status,
    startedAtMs: view.started_at_utc_ms ?? null,
    nowMs,
    round: Math.max(1, view.round),
    maxRounds: view.max_rounds ?? null,
    lastMs: view.last_ms ?? null,
    typicalMs: view.typical_ms ?? null,
    timeoutSecs,
  };
}

function CodeViewLatency(props: { readonly view: SessionCodeNodeView; readonly timeoutSecs: number; readonly testId: string; readonly className: string }): ReactElement {
  const { view, timeoutSecs, testId, className } = props;
  const { locale } = useI18n();
  const nowMs = useLiveClock(view.status === 'Running');
  return <span data-testid={testId} className={`truncate tabular-nums ${className}`}>{codeLatencyText(codeViewFacts(view, nowMs, timeoutSecs), { locale })}</span>;
}

/** A Code node's row in a step card of the session Graph: `</>`, its name, its state and its time line. */
export function SessionGraphCodeRow(props: {
  readonly view: SessionCodeNodeView;
  readonly turnId: string;
  readonly timeoutSecs: number;
  readonly compact: boolean;
}): ReactElement {
  const { view, turnId, timeoutSecs, compact } = props;
  return (
    <div
      {...part('row')}
      data-testid={`graph-turn-code-${turnId}-${view.node_id}`}
      className={`w-full min-w-0 text-left text-3xs text-card-foreground ${compact ? 'rounded-md bg-card px-2 py-1.5' : 'rounded-lg bg-secondary/70 px-2.5 py-1.5'}`}
    >
      <div className={`flex items-center ${compact ? 'gap-1' : 'gap-1.5'}`}>
        <span aria-hidden="true" className="shrink-0 font-mono text-4xs font-semibold text-status-accent">{CODE_GLYPH}</span>
        <span className="min-w-0 flex-1 truncate font-medium">{view.label}</span>
        <StatusIndicator shape={nodeStatusShape(view.status)} />
      </div>
      <CodeViewLatency view={view} timeoutSecs={timeoutSecs} testId={`graph-code-latency-${turnId}-${view.node_id}`} className="mt-0.5 block text-4xs text-current/70" />
    </div>
  );
}

/**
 * A Code node's block in the Turn view: its name and time line, what it printed (a line that gives
 * values by weight), the values read from it as key and value, and why it failed.
 */
export function TurnCodeBlock(props: {
  readonly view: SessionCodeNodeView;
  readonly timeoutSecs: number;
  readonly declared: readonly string[];
}): ReactElement {
  const { view, timeoutSecs, declared } = props;
  const { t } = useI18n();
  // What it wrote and did not keep is said once, as a plain line, not among what it printed.
  const notKept = view.not_kept ?? null;
  const lines = notKept === null ? view.log : view.log.filter((line) => !(line.stream === 'System' && line.text === notKept));
  return (
    <section {...part('well')} data-testid={`turn-code-${view.node_id}`} aria-label={t('turnCode.aria', { name: view.label })} className="space-y-2 rounded-md border border-border bg-card px-3 py-2.5">
      <header className="flex min-w-0 items-center gap-2 text-xs">
        <span aria-hidden="true" className="shrink-0 font-mono text-2xs font-semibold text-status-accent">{CODE_GLYPH}</span>
        <span className="min-w-0 truncate font-medium text-foreground">{view.label}</span>
        <StatusIndicator shape={nodeStatusShape(view.status)} />
        <CodeViewLatency view={view} timeoutSecs={timeoutSecs} testId={`turn-code-latency-${view.node_id}`} className="ml-auto text-2xs text-muted-foreground" />
      </header>
      <CodeRunOutput
        lines={lines}
        result={view.result ?? null}
        error={view.error ?? null}
        declared={declared}
        testId={`turn-code-output-${view.node_id}`}
      />
      {notKept !== null ? (
        <p data-testid={`turn-code-not-kept-${view.node_id}`} className="text-2xs text-muted-foreground">{notKept}</p>
      ) : null}
      {view.log.length === 0 && (view.result ?? null) === null && (view.error ?? null) === null ? (
        <p className="text-2xs text-muted-foreground">{t(view.status === 'Running' ? 'turnCode.nothingYet' : 'turnCode.notRun')}</p>
      ) : null}
    </section>
  );
}
