import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import type { DashboardPointRecord, SessionDashboardPin, SessionDashboardResponse, SessionId } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import type { Spec003ApiClient, UpdateSessionPinsRequest } from '@prometheon/domain';
import {
  Badge,
  Button,
  Card,
  CardContent,
  CardHeader,
  CardTitle,
  Field,
  FieldLabel,
  Icon,
  Input,
  Popover,
  PopoverContent,
  PopoverTrigger,
  SectionHeading,
  formatNumber,
  getLocale,
  translate,
  useI18n,
} from '@prometheon/ui';
import { formatDateTimeStamp } from './sessionFormatters';

export type RoundDashboardApiClient = Pick<Spec003ApiClient, 'getSessionDashboard' | 'updateSessionPins'>;
export interface RoundDashboardViewProps {
  readonly sessionId: SessionId;
  readonly client?: RoundDashboardApiClient | null | undefined;
  readonly initialDashboard?: SessionDashboardResponse | null | undefined;
}

const CHART_W = 280;
const CHART_H = 84;
const PAD = { l: 8, r: 8, t: 10, b: 18 } as const;

const parseJson = (raw: string): unknown => { try { return JSON.parse(raw); } catch { return raw; } };
const fmtNum = (v: number): string => formatNumber(v, getLocale(), { maximumFractionDigits: 2 });
const withUnit = (text: string, unit: string | null | undefined): string => {
  const u = unit?.trim() ?? '';
  return u.length === 0 ? text : u === '%' ? `${text}%` : `${text} ${u}`;
};

function formatPoint(pt: DashboardPointRecord, unitOverride?: string | null): string {
  const v = parseJson(pt.value_json);
  const unit = unitOverride ?? pt.unit;
  if (typeof v === 'number' && Number.isFinite(v)) return withUnit(fmtNum(v), unit);
  if (typeof v === 'string') return withUnit(v, unit);
  if (typeof v === 'boolean') return translate(getLocale(), v ? 'roundDash.true' : 'roundDash.false');
  if (Array.isArray(v)) {
    const items = v.map((x) => (typeof x === 'string' || typeof x === 'number' || typeof x === 'boolean' ? String(x) : JSON.stringify(x)));
    return items.length > 0 ? items.join(', ') : translate(getLocale(), 'roundDash.emptyList');
  }
  return pt.value_json;
}

function lastChangedTimestamp(asc: readonly DashboardPointRecord[]): number | null {
  const first = asc[0];
  if (first === undefined) return null;
  let ts = first.recorded_at_utc_ms;
  let prev = first.value_json;
  for (let i = 1; i < asc.length; i += 1) {
    const pt = asc[i];
    if (pt !== undefined && pt.value_json !== prev) { ts = pt.recorded_at_utc_ms; prev = pt.value_json; }
  }
  return ts;
}

function NumericLineChart(props: { readonly pinName: string; readonly label: string; readonly samples: readonly { readonly round: number; readonly value: number }[] }): ReactElement {
  const { pinName, label, samples } = props;
  const plotW = CHART_W - PAD.l - PAD.r;
  const plotH = CHART_H - PAD.t - PAD.b;
  const vals = samples.map((s) => s.value);
  const minVal = Math.min(...vals);
  const span = Math.max(...vals) - minVal;
  const pts = samples.map((s, idx) => ({
    x: samples.length === 1 ? PAD.l + plotW / 2 : PAD.l + (idx / (samples.length - 1)) * plotW,
    y: span === 0 ? PAD.t + plotH / 2 : PAD.t + plotH - ((s.value - minVal) / span) * plotH,
    round: s.round, value: s.value,
  }));
  const firstR = samples[0]?.round ?? 1;
  const lastR = samples[samples.length - 1]?.round ?? firstR;
  const { t } = useI18n();

  return (
    <svg role="img" aria-label={t('roundDash.chart', { label })} data-testid={`pin-chart-${pinName}`} viewBox={`0 0 ${String(CHART_W)} ${String(CHART_H)}`} className="h-24 w-full overflow-visible">
      <line x1={PAD.l} y1={PAD.t + plotH} x2={CHART_W - PAD.r} y2={PAD.t + plotH} stroke="var(--border)" strokeWidth={1} />
      <line x1={PAD.l} y1={PAD.t} x2={CHART_W - PAD.r} y2={PAD.t} stroke="var(--border)" strokeDasharray="3 3" strokeWidth={1} />
      {pts.length > 1 ? <polyline fill="none" stroke="var(--primary)" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round" points={pts.map((c) => `${c.x.toFixed(1)},${c.y.toFixed(1)}`).join(' ')} /> : null}
      {pts.map((pt) => (
        <circle key={`${pinName}-r${String(pt.round)}`} cx={pt.x} cy={pt.y} r={3} fill="var(--primary)" stroke="var(--card)" strokeWidth={1.5}>
          <title>{t('roundDash.point', { round: pt.round, value: fmtNum(pt.value) })}</title>
        </circle>
      ))}
      <text x={PAD.l} y={CHART_H - 3} fill="var(--muted-foreground)" fontSize={10} className="tabular-nums">{`R${String(firstR)}`}</text>
      {lastR !== firstR ? <text x={CHART_W - PAD.r} y={CHART_H - 3} textAnchor="end" fill="var(--muted-foreground)" fontSize={10} className="tabular-nums">{`R${String(lastR)}`}</text> : null}
    </svg>
  );
}

function PinCard(props: { readonly pin: SessionDashboardPin; readonly points: readonly DashboardPointRecord[]; readonly busy: boolean; readonly canMutate: boolean; readonly onUnpin: (name: string) => void }): ReactElement {
  const { pin, points, busy, canMutate, onUnpin } = props;
  const label = pin.label?.trim() || pin.pin_name;
  const asc = useMemo(() => [...points].sort((a, b) => (a.round !== b.round ? a.round - b.round : a.recorded_at_utc_ms - b.recorded_at_utc_ms)), [points]);
  const latest = asc[asc.length - 1];
  const changedMs = lastChangedTimestamp(asc);
  const numeric = useMemo(() => asc.flatMap((pt) => {
    if (pt.value_kind !== 'number') return [];
    const parsed = parseJson(pt.value_json);
    return typeof parsed === 'number' && Number.isFinite(parsed) ? [{ round: pt.round, value: parsed }] : [];
  }), [asc]);
  const isNumeric = latest !== undefined && latest.value_kind === 'number' && numeric.length > 0;
  const recent = useMemo(() => [...asc].reverse().slice(0, 5), [asc]);
  const unit = pin.unit ?? latest?.unit ?? null;
  const { t } = useI18n();

  return (
    <Card testId={`dashboard-pin-card-${pin.pin_name}`} className="flex flex-col justify-between gap-2 bg-card text-card-foreground">
      <CardHeader className="flex flex-row items-start justify-between gap-2 pb-1">
        <div className="min-w-0 space-y-0.5">
          <div className="flex items-center gap-1.5">
            <CardTitle className="truncate text-xs font-medium text-foreground">{label}</CardTitle>
            {pin.is_default ? <Badge tone="neutral">{t('roundDash.default')}</Badge> : null}
          </div>
          <p data-testid={`pin-latest-${pin.pin_name}`} className="text-base font-semibold tracking-tight tabular-nums text-foreground">
            {latest !== undefined ? formatPoint(latest, unit) : '—'}
          </p>
        </div>
        {canMutate ? (
          <Button variant="ghost" size="icon-sm" disabled={busy} ariaLabel={t('roundDash.unpin', { label })} title={t('roundDash.unpin', { label })} testId={`dashboard-unpin-${pin.pin_name}`} onClick={(): void => { onUnpin(pin.pin_name); }}>
            <Icon name="pin-off" className="size-3.5" aria-hidden="true" />
          </Button>
        ) : null}
      </CardHeader>
      <CardContent className="space-y-2 pt-0">
        {latest === undefined ? (
          <p className="text-xs text-muted-foreground">{t('roundDash.noPoints')}</p>
        ) : isNumeric ? (
          <NumericLineChart pinName={pin.pin_name} label={label} samples={numeric} />
        ) : (
          <ul data-testid={`pin-list-${pin.pin_name}`} className="space-y-1 text-xs text-secondary-foreground">
            {recent.map((pt) => (
              <li key={`${pin.pin_name}-r${String(pt.round)}-${String(pt.recorded_at_utc_ms)}`} className="flex items-baseline justify-between gap-2 border-t border-border pt-1 first:border-t-0 first:pt-0">
                <span className="shrink-0 font-mono text-2xs tabular-nums text-muted-foreground">{`R${String(pt.round)}`}</span>
                <span className="min-w-0 flex-1 truncate text-foreground">{formatPoint(pt, unit)}</span>
              </li>
            ))}
          </ul>
        )}
        <p data-testid={`pin-changed-${pin.pin_name}`} className="text-2xs tabular-nums text-muted-foreground">
          {changedMs !== null ? t('roundDash.changed', { when: formatDateTimeStamp(changedMs) }) : t('roundDash.pinned', { when: formatDateTimeStamp(pin.pinned_at_utc_ms) })}
        </p>
      </CardContent>
    </Card>
  );
}

export function RoundDashboardView(props: RoundDashboardViewProps): ReactElement | null {
  const { sessionId, client, initialDashboard } = props;
  const storeClient = useSessionStore((state) => state.client);
  const resolvedClient = client !== undefined ? client : storeClient;
  const hasLoader = resolvedClient?.getSessionDashboard !== undefined;
  const canMutate = resolvedClient?.updateSessionPins !== undefined;
  const { t } = useI18n();

  const [loadState, setLoadState] = useState<{ readonly sessionId: SessionId; readonly data: SessionDashboardResponse | null; readonly error: string | null } | null>(null);
  const [busyState, setBusyState] = useState<{ readonly sessionId: SessionId; readonly pin: string; readonly reqSeq: number } | null>(null);
  const [popoverOpen, setPopoverOpen] = useState<boolean>(false);
  const [custom, setCustom] = useState<{ readonly name: string; readonly label: string; readonly unit: string }>({ name: '', label: '', unit: '' });
  const activeSessionRef = useRef<SessionId>(sessionId);
  const reqSeqRef = useRef<number>(0);

  useEffect(() => {
    activeSessionRef.current = sessionId;
    reqSeqRef.current += 1;
  }, [sessionId]);

  useEffect(() => {
    const fetchDashboard = resolvedClient?.getSessionDashboard;
    if (fetchDashboard === undefined) return undefined;
    let cancelled = false;
    reqSeqRef.current += 1;
    const reqSeq = reqSeqRef.current;
    void fetchDashboard(sessionId)
      .then((res) => {
        if (!cancelled && activeSessionRef.current === sessionId && reqSeqRef.current === reqSeq) {
          setLoadState({ sessionId, data: res, error: null });
        }
      })
      .catch((err: unknown) => {
        if (!cancelled && activeSessionRef.current === sessionId && reqSeqRef.current === reqSeq) {
          setLoadState({ sessionId, data: null, error: err instanceof Error ? err.message : translate(getLocale(), 'roundDash.loadFailed') });
        }
      });
    return (): void => { cancelled = true; };
  }, [resolvedClient, sessionId]);

  const currentLoad = loadState?.sessionId === sessionId ? loadState : null;
  const dashboard = currentLoad?.data ?? initialDashboard ?? null;
  const error = currentLoad?.error ?? null;
  const loading = hasLoader && currentLoad === null && dashboard === null;
  const busyPin = busyState?.sessionId === sessionId ? busyState.pin : null;

  const mutatePins = useCallback(async (key: string, body: UpdateSessionPinsRequest): Promise<boolean> => {
    const updater = resolvedClient?.updateSessionPins;
    if (updater === undefined) return false;
    reqSeqRef.current += 1;
    const reqSeq = reqSeqRef.current;
    setBusyState({ sessionId, pin: key, reqSeq });
    try {
      const updated = await updater(sessionId, body);
      if (activeSessionRef.current !== sessionId || reqSeqRef.current !== reqSeq) return false;
      setLoadState({ sessionId, data: updated, error: null });
      return true;
    } catch (err: unknown) {
      if (activeSessionRef.current === sessionId && reqSeqRef.current === reqSeq) {
        setLoadState((prev) => ({ sessionId, data: prev?.sessionId === sessionId ? prev.data : (initialDashboard ?? null), error: err instanceof Error ? err.message : translate(getLocale(), 'roundDash.updateFailed') }));
      }
      return false;
    } finally {
      setBusyState((prev) => (prev?.reqSeq === reqSeq ? null : prev));
    }
  }, [initialDashboard, resolvedClient, sessionId]);

  const pointsByPin = useMemo(() => {
    const map = new Map<string, DashboardPointRecord[]>();
    for (const pt of dashboard?.points ?? []) { const list = map.get(pt.pin_name); if (list !== undefined) list.push(pt); else map.set(pt.pin_name, [pt]); }
    return map;
  }, [dashboard]);

  if (!hasLoader && initialDashboard === undefined) return null;
  const pins = dashboard?.pins ?? [];
  const pinnedNames = new Set(pins.map((p) => p.pin_name));
  const availableUnpinned = (dashboard?.available_unpinned_kpis ?? []).filter((n) => !pinnedNames.has(n));

  const handleCustomSubmit = (event: FormEvent<HTMLFormElement>): void => {
    event.preventDefault();
    const name = custom.name.trim();
    if (name.length === 0) return;
    const label = custom.label.trim();
    const unit = custom.unit.trim();
    void mutatePins(name, { pin_name: name, pinned: true, ...(label ? { label } : {}), ...(unit ? { unit } : {}) }).then((ok) => {
      if (ok) { setCustom({ name: '', label: '', unit: '' }); setPopoverOpen(false); }
    });
  };

  return (
    <section data-testid="round-dashboard-section" className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <SectionHeading title={t('roundDash.title')} count={pins.length} />
        {canMutate ? (
          <Popover open={popoverOpen} onOpenChange={setPopoverOpen}>
            <PopoverTrigger variant="secondary" testId="dashboard-pin-custom-trigger">
              <Icon name="plus" className="size-3.5" aria-hidden="true" /><span>{t('roundDash.pinMetric')}</span>
            </PopoverTrigger>
            <PopoverContent align="end" testId="dashboard-pin-popover" className="w-72 p-3">
              <form onSubmit={handleCustomSubmit} className="space-y-2.5">
                <Field><FieldLabel htmlFor="dashboard-pin-name">{t('roundDash.name')}</FieldLabel><Input id="dashboard-pin-name" testId="dashboard-pin-name-input" value={custom.name} onChange={(e): void => { setCustom((c) => ({ ...c, name: e.target.value })); }} placeholder={t('roundDash.namePlaceholder')} required /></Field>
                <div className="grid grid-cols-2 gap-2">
                  <Field><FieldLabel htmlFor="dashboard-pin-label">{t('roundDash.label')}</FieldLabel><Input id="dashboard-pin-label" testId="dashboard-pin-label-input" value={custom.label} onChange={(e): void => { setCustom((c) => ({ ...c, label: e.target.value })); }} placeholder={t('roundDash.optional')} /></Field>
                  <Field><FieldLabel htmlFor="dashboard-pin-unit">{t('roundDash.unit')}</FieldLabel><Input id="dashboard-pin-unit" testId="dashboard-pin-unit-input" value={custom.unit} onChange={(e): void => { setCustom((c) => ({ ...c, unit: e.target.value })); }} placeholder="%, ms…" /></Field>
                </div>
                <div className="flex justify-end gap-1.5 pt-1">
                  <Button variant="ghost" size="sm" onClick={(): void => { setPopoverOpen(false); }}>{t('ui.common.cancel')}</Button>
                  <Button type="submit" variant="primary" size="sm" disabled={busyPin !== null || custom.name.trim().length === 0} testId="dashboard-pin-submit">{t('roundDash.pin')}</Button>
                </div>
              </form>
            </PopoverContent>
          </Popover>
        ) : null}
      </div>
      {error !== null ? <p role="alert" data-testid="round-dashboard-error" className="text-xs text-status-error">{error}</p> : null}
      {loading ? (
        <p className="text-xs text-muted-foreground">{t('roundDash.loading')}</p>
      ) : pins.length === 0 ? (
        <p data-testid="round-dashboard-empty" className="text-xs text-muted-foreground">{t('roundDash.empty')}</p>
      ) : (
        <div data-testid="round-dashboard-grid" className="grid grid-cols-1 gap-3 md:grid-cols-2">
          {pins.map((pin) => (
            <PinCard key={pin.pin_name} pin={pin} points={pointsByPin.get(pin.pin_name) ?? []} busy={busyPin === pin.pin_name} canMutate={canMutate} onUnpin={(n): void => { void mutatePins(n, { pin_name: n, pinned: false }); }} />
          ))}
        </div>
      )}
      {availableUnpinned.length > 0 && canMutate ? (
        <div data-testid="dashboard-available-kpis" className="flex flex-wrap items-center gap-1.5 pt-1">
          <span className="text-xs text-muted-foreground">{t('roundDash.available')}</span>
          {availableUnpinned.map((kpi) => (
            <Button key={kpi} variant="secondary" size="sm" disabled={busyPin === kpi} testId={`dashboard-pin-kpi-${kpi}`} onClick={(): void => { void mutatePins(kpi, { pin_name: kpi, pinned: true }); }}>
              <Icon name="pin" className="size-3" aria-hidden="true" /><span>{kpi}</span>
            </Button>
          ))}
        </div>
      ) : null}
    </section>
  );
}

export default RoundDashboardView;
