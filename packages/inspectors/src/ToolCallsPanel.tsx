import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { Blake3Hash, ToolCallRecord } from '@prometheon/contracts';
import { Badge, Panel, cn, part, useI18n } from '@prometheon/ui';

export interface ToolCallsPanelProps {
  readonly invocationId: string | null;
  /** Injected by the canvas; null means nothing is fetched. */
  readonly loadToolCalls: ((invocationId: string) => Promise<readonly ToolCallRecord[]>) | null;
  /** Where the full bytes of a truncated result are served. */
  readonly blobUrl: (hash: Blake3Hash) => string;
}

type LoadState =
  | { readonly kind: 'loading' }
  | { readonly kind: 'ready'; readonly forId: string; readonly calls: readonly ToolCallRecord[] }
  | { readonly kind: 'failed'; readonly forId: string; readonly message: string };

function prettyJson(text: string): string {
  try {
    return JSON.stringify(JSON.parse(text), null, 2);
  } catch {
    return text;
  }
}

/** The calls an invocation made through the tool service, in order. */
export function ToolCallsPanel(props: ToolCallsPanelProps): ReactElement | null {
  const { invocationId, loadToolCalls, blobUrl } = props;
  const [loaded, setLoaded] = useState<LoadState>({ kind: 'loading' });
  const state: LoadState = loaded.kind !== 'loading' && loaded.forId === invocationId ? loaded : { kind: 'loading' };

  useEffect(() => {
    if (invocationId === null || loadToolCalls === null) {
      return undefined;
    }
    let live = true;
    loadToolCalls(invocationId).then(
      (calls) => { if (live) setLoaded({ kind: 'ready', forId: invocationId, calls }); },
      (err: unknown) => {
        if (live) setLoaded({ kind: 'failed', forId: invocationId, message: err instanceof Error ? err.message : String(err) });
      },
    );
    return (): void => { live = false; };
  }, [invocationId, loadToolCalls]);
  const { t } = useI18n();

  if (invocationId === null || loadToolCalls === null) {
    return null;
  }

  return (
    <Panel title={t('toolCalls.title')} testId="inspector-tool-calls-panel">
      {state.kind === 'loading' ? (
        <p className="text-xs text-muted-foreground">{t('toolCalls.loading')}</p>
      ) : state.kind === 'failed' ? (
        <p className="text-xs text-status-error">{state.message}</p>
      ) : state.calls.length === 0 ? (
        <p className="text-xs text-muted-foreground">{t('toolCalls.none')}</p>
      ) : (
        <ol className="space-y-3">
          {state.calls.map((call) => (
            <li
              key={call.id}
              data-testid="tool-call-row"
              data-error={call.is_error ? 'true' : undefined}
              className={cn('space-y-1.5 border-l-2 pl-3 text-xs', call.is_error ? 'border-status-error' : 'border-border')}
            >
              <div className="flex items-center gap-2">
                <span className="font-mono tabular-nums text-muted-foreground">{`#${String(call.seq)}`}</span>
                <span className="font-mono font-medium text-foreground">{call.tool}</span>
                {call.is_error ? <Badge tone="danger" testId="tool-call-error">{t('invocation.errorBadge')}</Badge> : null}
                <span className="ml-auto font-mono tabular-nums text-muted-foreground">{`${String(call.duration_ms)} ms`}</span>
              </div>
              <pre {...part('code')} className="max-h-40 overflow-auto whitespace-pre-wrap break-all rounded-sm bg-muted px-2 py-1.5 font-mono text-2xs text-foreground">
                {prettyJson(call.args_json)}
              </pre>
              <p className={cn('line-clamp-3 whitespace-pre-wrap break-all', call.is_error ? 'text-status-error' : 'text-muted-foreground')}>
                {call.result_preview}
              </p>
              {call.result_blob_hash != null ? (
                <a
                  {...part('link')}
                  href={blobUrl(call.result_blob_hash)}
                  target="_blank"
                  rel="noreferrer"
                  data-testid="tool-call-blob-link"
                  className="text-primary underline-offset-4 hover:underline"
                >
                  {t('toolCalls.truncated')}
                </a>
              ) : null}
            </li>
          ))}
        </ol>
      )}
    </Panel>
  );
}
