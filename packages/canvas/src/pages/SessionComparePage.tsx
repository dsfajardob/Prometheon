import { useEffect, useRef, useState } from 'react';
import type { KeyboardEvent, ReactElement } from 'react';
import type { Blake3Hash, CompareTurnSide, ComparedTurn, Session, SessionCompareResponse, SessionId } from '@prometheon/contracts';
import type { AssetCatalogApiClient, Spec003ApiClient } from '@prometheon/domain';
import { NativeSelect, PageHeader, SectionHeading, useI18n } from '@prometheon/ui';
import { AssetComparisonStrip } from '../session/AssetComparisonStrip';
import { formatDurationCompact, formatTokensCompact, formatTurnStatusLabel } from '../session/sessionFormatters';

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

function TurnCell(props: { readonly side: CompareTurnSide | null | undefined; readonly testId: string }): ReactElement {
  const { side } = props;
  const { t } = useI18n();
  if (side == null) {
    return <td data-testid={props.testId} className="px-2 py-1.5 align-top text-muted-foreground">{t('compare.notRun')}</td>;
  }
  return (
    <td data-testid={props.testId} className="px-2 py-1.5 align-top">
      <div className="text-foreground">
        {formatTurnStatusLabel(side.status)} · <span className="tabular-nums">{formatDurationCompact(side.duration_ms)} · {t('compare.tokens', { n: formatTokensCompact(side.tokens) })}</span>
      </div>
      {side.verdicts.map((v) => <div key={`v-${v}`} className="text-muted-foreground">{t('compare.verdict', { verdict: v })}</div>)}
      {side.outputs.map((o) => <div key={`o-${o}`} className="truncate text-muted-foreground">{o}</div>)}
    </td>
  );
}

/** Two sessions of the same flow side by side: what was set differently first, then each turn. */
export function SessionComparePage(props: SessionComparePageProps): ReactElement {
  const { t } = useI18n();
  const withFlow = props.sessions.filter((s) => s.flow_id != null).toSorted((a, b) => b.created_at_utc_ms - a.created_at_utc_ms);
  const [leftId, setLeftId] = useState('');
  const [rightId, setRightId] = useState('');
  const [result, setResult] = useState<SessionCompareResponse | null>(null);
  const [failed, setFailed] = useState(false);
  const rows = useRef(new Map<number, HTMLTableRowElement>());
  const left = withFlow.find((s) => s.id === leftId);
  const load = props.client.compareSessions;

  useEffect(() => {
    if (load === undefined || leftId === '' || rightId === '') return undefined;
    let live = true;
    load(leftId, rightId).then(
      (next) => { if (live) { setResult(next); setFailed(false); } },
      () => { if (live) { setResult(null); setFailed(true); } },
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
      <PageHeader title={t('compare.title')} />
      <div className="grid grid-cols-2 gap-4">
        <NativeSelect id="compare-left" label={t('compare.session')} testId="compare-left" value={leftId} placeholder={t('compare.pickSession')} options={leftOptions} onChange={pickLeft} />
        <NativeSelect id="compare-right" label={t('compare.with')} testId="compare-right" value={rightId} placeholder={t('compare.pickSameFlow')} options={rightOptions}
          disabled={leftId === ''} onChange={setRightId} />
      </div>
      {failed ? <p role="alert" className="text-xs text-status-error">{t('compare.failed')}</p> : null}
      {result !== null ? (
        <>
          <section data-testid="compare-settings" className="space-y-2">
            <SectionHeading title={t('compare.setDifferently')} count={result.setting_differences.length} />
            {result.settings_unknown ? (
              <p className="text-xs text-muted-foreground">{t('compare.settingsUnknown')}</p>
            ) : result.setting_differences.length === 0 ? (
              <p className="text-xs text-muted-foreground">{t('compare.sameSettings')}</p>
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
            <SectionHeading title={t('compare.turns')} count={result.turns.length} />
            <table className="w-full table-fixed text-xs">
              <thead className="text-muted-foreground">
                <tr>
                  <th scope="col" className="w-48 px-2 py-1 text-left font-normal">{t('compare.step')}</th>
                  <th scope="col" className="px-2 py-1 text-left font-normal">{result.left.title}</th>
                  <th scope="col" className="px-2 py-1 text-left font-normal">{result.right.title}</th>
                </tr>
              </thead>
              <tbody>
                <tr data-testid="compare-totals" className="border-t border-border tabular-nums">
                  <th scope="row" className="px-2 py-1.5 text-left font-normal text-muted-foreground">{t('compare.inAll')}</th>
                  {[result.left, result.right].map((s) => (
                    <td key={s.session_id} className="px-2 py-1.5">{formatDurationCompact(s.duration_ms)} · {t('compare.tokens', { n: formatTokensCompact(s.tokens) })} · {t(s.turns === 1 ? 'compare.turnCount.one' : 'compare.turnCount.other', { n: s.turns })} · {t('compare.cardsDone', { n: s.cards_done })}</td>
                  ))}
                </tr>
                {result.turns.map((turn: ComparedTurn, i) => (
                  <tr
                    key={`${turn.key}-${String(turn.round)}-${String(i)}`}
                    ref={(el) => { if (el === null) rows.current.delete(i); else rows.current.set(i, el); }}
                    tabIndex={0}
                    data-testid={`compare-turn-${String(i)}`}
                    data-differs={turn.differs}
                    onKeyDown={(e) => { onRowKey(e, i); }}
                    className={`border-t border-border focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring ${turn.differs ? 'bg-status-warning/10' : ''}`}
                  >
                    <th scope="row" className="px-2 py-1.5 text-left align-top font-normal">{turn.left?.title ?? turn.right?.title ?? turn.key} <span className="text-muted-foreground tabular-nums">· {t('compare.round', { n: turn.round })}</span></th>
                    <TurnCell side={turn.left} testId={`compare-turn-${String(i)}-left`} />
                    <TurnCell side={turn.right} testId={`compare-turn-${String(i)}-right`} />
                  </tr>
                ))}
              </tbody>
            </table>
          </section>
          {props.assetCatalogClient !== undefined && props.blobUrl !== undefined ? (
            <section data-testid="compare-assets" className="space-y-2">
              <SectionHeading title={t('compare.assets')} />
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
