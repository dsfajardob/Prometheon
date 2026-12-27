import { useEffect, useRef, useState } from 'react';
import type { KeyboardEvent, ReactElement } from 'react';
import type { Blake3Hash, CompareTurnSide, ComparedTurn, Session, SessionCompareResponse, SessionId } from '@prometheon/contracts';
import type { AssetCatalogApiClient, Spec003ApiClient } from '@prometheon/domain';
import { NativeSelect, PageHeader, SectionHeading } from '@prometheon/ui';
import { AssetComparisonStrip } from '../session/AssetComparisonStrip';

export type SessionCompareClient = Pick<Spec003ApiClient, 'compareSessions' | 'getInvocationDetail'>;

export interface SessionComparePageProps {
  readonly client: SessionCompareClient;
  /** The sessions to pick from; only those that ran a flow can be compared. */
  readonly sessions: readonly Session[];
  readonly onOpenSession?: ((sessionId: SessionId) => void) | undefined;
  /** With it, the assets both sessions kept are compared below the turns. */
  readonly assetCatalogClient?: AssetCatalogApiClient | undefined;
  /** Where a kept blob is served (the preview of a file that cannot be shown itself). */
  readonly blobUrl?: ((hash: Blake3Hash) => string) | undefined;
}

function seconds(ms: number): string {
  if (ms < 60_000) return `${String(Math.round(ms / 1000))} s`;
  const minutes = Math.floor(ms / 60_000);
  return `${String(minutes)} min ${String(Math.round((ms % 60_000) / 1000))} s`;
}

function compact(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}k`;
  return String(n);
}

function TurnCell(props: { readonly side: CompareTurnSide | null | undefined; readonly testId: string }): ReactElement {
  const { side } = props;
  if (side == null) {
    return <td data-testid={props.testId} className="px-2 py-1.5 align-top text-muted-foreground">Not run</td>;
  }
  return (
    <td data-testid={props.testId} className="px-2 py-1.5 align-top">
      <div className="text-foreground">{side.status} · <span className="tabular-nums">{seconds(side.duration_ms)} · {compact(side.tokens)} tokens</span></div>
      {side.verdicts.map((v) => <div key={`v-${v}`} className="text-muted-foreground">Verdict: {v}</div>)}
      {side.outputs.map((o) => <div key={`o-${o}`} className="truncate text-muted-foreground">{o}</div>)}
    </td>
  );
}

/** Two sessions of the same flow side by side: what was set differently first, then each turn. */
export function SessionComparePage(props: SessionComparePageProps): ReactElement {
  const withFlow = props.sessions.filter((s) => s.flow_id != null).toSorted((a, b) => b.created_at_utc_ms - a.created_at_utc_ms);
  const [leftId, setLeftId] = useState('');
  const [rightId, setRightId] = useState('');
  const [result, setResult] = useState<SessionCompareResponse | null>(null);
  const [error, setError] = useState<string | null>(null);
  const rows = useRef(new Map<number, HTMLTableRowElement>());
  const left = withFlow.find((s) => s.id === leftId);
  const load = props.client.compareSessions;

  useEffect(() => {
    if (load === undefined || leftId === '' || rightId === '') return undefined;
    let live = true;
    load(leftId, rightId).then(
      (next) => { if (live) { setResult(next); setError(null); } },
      () => { if (live) { setResult(null); setError('These two sessions could not be compared.'); } },
    );
    return (): void => { live = false; };
  }, [load, leftId, rightId]);

  const label = (s: Session): string => `${s.title} · ${s.project_name}`;
  const leftOptions = withFlow.map((s) => ({ value: s.id, label: label(s) }));
  // Another flow's sessions stay listed but cannot be picked.
  const rightOptions = withFlow
    .filter((s) => s.id !== leftId)
    .map((s) => ({ value: s.id, label: label(s), disabled: left !== undefined && s.flow_id !== left.flow_id }));
  const pickLeft = (id: string): void => {
    setLeftId(id);
    const next = withFlow.find((s) => s.id === id);
    const right = withFlow.find((s) => s.id === rightId);
    if (right === undefined || next === undefined || right.flow_id !== next.flow_id || right.id === next.id) {
      setRightId('');
      setResult(null);
    }
  };
  const onRowKey = (event: KeyboardEvent<HTMLTableRowElement>, index: number): void => {
    const by = event.key === 'ArrowDown' ? 1 : event.key === 'ArrowUp' ? -1 : 0;
    if (by === 0) return;
    event.preventDefault();
    rows.current.get(index + by)?.focus();
  };

  return (
    <div data-testid="page-compare" className="flex min-h-0 flex-1 flex-col gap-4 overflow-auto p-6 text-foreground">
      <PageHeader title="Compare sessions" />
      <div className="grid grid-cols-2 gap-4">
        <NativeSelect id="compare-left" label="Session" testId="compare-left" value={leftId} placeholder="Pick a session" options={leftOptions} onChange={pickLeft} />
        <NativeSelect id="compare-right" label="With" testId="compare-right" value={rightId} placeholder="Pick one of the same flow" options={rightOptions}
          disabled={leftId === ''} onChange={setRightId} />
      </div>
      {error !== null ? <p role="alert" className="text-xs text-status-error">{error}</p> : null}
      {result !== null ? (
        <>
          <section data-testid="compare-settings" className="space-y-2">
            <SectionHeading title="Set differently" count={result.setting_differences.length} />
            {result.settings_unknown ? (
              <p className="text-xs text-muted-foreground">A session started before settings were kept, so its settings cannot be compared.</p>
            ) : result.setting_differences.length === 0 ? (
              <p className="text-xs text-muted-foreground">Both sessions ran with the same settings.</p>
            ) : (
              <table className="w-full table-fixed text-xs">
                <tbody>
                  {result.setting_differences.map((d) => (
                    <tr key={d.key} data-testid={`compare-setting-${d.key}`} className="border-t border-border">
                      <th scope="row" className="w-48 px-2 py-1.5 text-left align-top font-normal text-muted-foreground">{d.label}</th>
                      <td className="whitespace-pre-wrap px-2 py-1.5 align-top">{d.left ?? '—'}</td>
                      <td className="whitespace-pre-wrap px-2 py-1.5 align-top">{d.right ?? '—'}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </section>
          <section data-testid="compare-turns" className="space-y-2">
            <SectionHeading title="Turns" count={result.turns.length} />
            <table className="w-full table-fixed text-xs">
              <thead className="text-muted-foreground">
                <tr>
                  <th scope="col" className="w-48 px-2 py-1 text-left font-normal">Step</th>
                  <th scope="col" className="px-2 py-1 text-left font-normal">{result.left.title}</th>
                  <th scope="col" className="px-2 py-1 text-left font-normal">{result.right.title}</th>
                </tr>
              </thead>
              <tbody>
                <tr data-testid="compare-totals" className="border-t border-border tabular-nums">
                  <th scope="row" className="px-2 py-1.5 text-left font-normal text-muted-foreground">In all</th>
                  {[result.left, result.right].map((s) => (
                    <td key={s.session_id} className="px-2 py-1.5">{seconds(s.duration_ms)} · {compact(s.tokens)} tokens · {`${String(s.turns)} ${s.turns === 1 ? 'turn' : 'turns'}`} · {String(s.cards_done)} cards done</td>
                  ))}
                </tr>
                {result.turns.map((t: ComparedTurn, i) => (
                  <tr
                    key={`${t.key}-${String(t.round)}-${String(i)}`}
                    ref={(el) => { if (el === null) rows.current.delete(i); else rows.current.set(i, el); }}
                    tabIndex={0}
                    data-testid={`compare-turn-${String(i)}`}
                    data-differs={t.differs}
                    onKeyDown={(e) => { onRowKey(e, i); }}
                    className={`border-t border-border focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring ${t.differs ? 'bg-status-warning/10' : ''}`}
                  >
                    <th scope="row" className="px-2 py-1.5 text-left align-top font-normal">{t.left?.title ?? t.right?.title ?? t.key} <span className="text-muted-foreground tabular-nums">· round {String(t.round)}</span></th>
                    <TurnCell side={t.left} testId={`compare-turn-${String(i)}-left`} />
                    <TurnCell side={t.right} testId={`compare-turn-${String(i)}-right`} />
                  </tr>
                ))}
              </tbody>
            </table>
          </section>
          {props.assetCatalogClient !== undefined && props.blobUrl !== undefined ? (
            <section data-testid="compare-assets" className="space-y-2">
              <SectionHeading title="Assets" />
              <AssetComparisonStrip
                left={{ id: result.left.session_id, title: result.left.title }}
                right={{ id: result.right.session_id, title: result.right.title }}
                client={props.assetCatalogClient}
                loadInvocation={props.client.getInvocationDetail}
                blobUrl={props.blobUrl}
              />
            </section>
          ) : null}
        </>
      ) : null}
    </div>
  );
}
