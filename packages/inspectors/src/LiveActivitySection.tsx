import { useLayoutEffect, useRef } from 'react';
import type { ReactElement } from 'react';
import type { LiveToolCall, TokenUsage } from '@prometheon/contracts';
import { Badge, Panel, TokenChip, cn, useI18n } from '@prometheon/ui';

/** What the inspector shows of a running invocation: plain values the host folds from its progress frames. */
export interface LiveActivityView {
  /** The state in words; `null`: not known, nothing is shown. */
  readonly stateLabel: string | null;
  /** The elapsed time, counted on by the host's one shared ticker. */
  readonly elapsedLabel: string;
  /** Tokens counted so far; `null`: not reported, said in words and never shown as 0. */
  readonly tokens: TokenUsage | null;
  readonly lastAction: string | null;
  /** The answer so far and the reasoning so far: the host keeps only their tail, so the screen stays bounded. */
  readonly text: string;
  readonly reasoning: string;
  /** The calls seen so far, oldest first, one per `seq`. */
  readonly toolCalls: readonly LiveToolCall[];
  /** The count of calls the CLI reports; `null`: not reported, no count is shown. */
  readonly toolCallsTotal: number | null;
  /** The run was cut: the counts are what was collected until then. */
  readonly incomplete: boolean;
  /** The running agent's name and the code of its card, for the drawer's title while there is no record. */
  readonly agentName?: string | null | undefined;
  readonly cardCode?: string | null | undefined;
}

// Seven whole lines of 20 px and one 8 px padding: pinned to its newest line, the top padding has
// scrolled away and no half line shows under the label.
const WELL = 'max-h-37 overflow-auto whitespace-pre-wrap break-words rounded-sm bg-muted p-2 font-mono text-[11px] leading-5 text-foreground';

/** Streamed text in a bounded well that stays on its newest line unless the reader scrolled up. */
function StreamWell(props: { readonly label: string; readonly content: string; readonly testId: string }): ReactElement | null {
  const { label, content, testId } = props;
  const ref = useRef<HTMLPreElement>(null);
  const pinned = useRef<boolean>(true);
  useLayoutEffect(() => {
    if (content.length > 0 && ref.current !== null && pinned.current) ref.current.scrollTop = ref.current.scrollHeight;
  }, [content]);
  if (content.length === 0) return null;
  return (
    <div className="space-y-1">
      <h4 className="text-xs font-medium text-muted-foreground">{label}</h4>
      <pre
        ref={ref} data-testid={testId} className={WELL}
        onScroll={(e): void => { const el = e.currentTarget; pinned.current = el.scrollTop + el.clientHeight >= el.scrollHeight - 8; }}
      >
        {content}
      </pre>
    </div>
  );
}

/** Live activity of a running invocation: state, time, tokens, last action, reasoning, answer and tool calls. */
export function LiveActivitySection(props: { readonly live: LiveActivityView }): ReactElement {
  const { live } = props;
  const { t } = useI18n();
  return (
    <Panel title={t('liveActivity.title')} testId="live-activity-section">
      <div className="space-y-3 text-xs">
        <div className="space-y-1">
          <div className="flex flex-wrap items-center gap-2">
            {live.stateLabel !== null ? <span data-testid="live-activity-state" className="font-medium text-foreground">{live.stateLabel}</span> : null}
            <span data-testid="live-activity-elapsed" className="tabular-nums text-muted-foreground">{live.elapsedLabel}</span>
            {live.tokens !== null
              ? <TokenChip inputTokens={live.tokens.input_tokens} outputTokens={live.tokens.output_tokens} testId="live-activity-tokens" />
              : <span data-testid="live-activity-tokens-unreported" className="text-muted-foreground">{t('insideRun.tokensNotReported')}</span>}
            {live.incomplete ? <Badge tone="warning" testId="live-activity-incomplete">{t('liveActivity.incomplete')}</Badge> : null}
          </div>
          {live.lastAction !== null ? (
            <p data-testid="live-activity-last-action" title={live.lastAction} className="truncate font-mono text-[11px] text-muted-foreground">{live.lastAction}</p>
          ) : null}
        </div>
        <StreamWell label={t('liveActivity.reasoning')} content={live.reasoning} testId="live-activity-reasoning" />
        <StreamWell label={t('liveActivity.answerSoFar')} content={live.text} testId="live-activity-text" />
        {live.toolCalls.length > 0 ? (
          <div className="space-y-1">
            <h4 className="text-xs font-medium text-muted-foreground">
              {t('insideTab.toolCallsTitle')}{live.toolCallsTotal !== null ? <span data-testid="live-activity-tool-total" className="ml-1.5 tabular-nums">{String(live.toolCallsTotal)}</span> : null}
            </h4>
            <ol data-testid="live-activity-tool-calls" className="max-h-48 space-y-0.5 overflow-auto">
              {live.toolCalls.map((call) => (
                <li key={call.seq} data-testid={`live-tool-call-${String(call.seq)}`} className="flex min-w-0 items-baseline gap-2">
                  <span className="shrink-0 font-mono tabular-nums text-muted-foreground">{`#${String(call.seq)}`}</span>
                  <span className={cn('shrink-0 font-mono', call.ok === false ? 'text-status-error' : 'text-foreground')}>{call.name}</span>
                  {call.summary != null ? <span title={call.summary} className="min-w-0 truncate text-muted-foreground">{call.summary}</span> : null}
                </li>
              ))}
            </ol>
          </div>
        ) : null}
      </div>
    </Panel>
  );
}
