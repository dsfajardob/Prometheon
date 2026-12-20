import { useCallback, useEffect, useMemo, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import type { DashboardPointRecord, SessionDashboardPin, SessionDashboardResponse, SessionId } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import type { Spec003ApiClient, UpdateSessionPinsRequest } from '@prometheon/domain';
import {
  Badge, Button, Card, CardContent, CardHeader, CardTitle, Field, FieldLabel,
  Input, Popover, PopoverContent, PopoverTrigger, SectionHeading,
} from '@prometheon/ui';
import { Pin, PinOff, Plus } from 'lucide-react';
import { formatDateTimeStamp } from './sessionFormatters';

export type RoundDashboardApiClient = Pick<Spec003ApiClient, 'getSessionDashboard' | 'updateSessionPins'>;

export interface RoundDashboardViewProps {
  readonly sessionId: SessionId;
  readonly client?: RoundDashboardApiClient | null | undefined;
  readonly initialDashboard?: SessionDashboardResponse | null | undefined;
}

interface NumericSample { readonly round: number; readonly value: number }

const CHART_W = 280;
const CHART_H = 84;
const PAD = { left: 8, right: 8, top: 10, bottom: 18 } as const;
const RECENT_LIMIT = 5;

function parsePointJson(raw: string): unknown {
  try { return JSON.parse(raw); } catch { return raw; }
}

function formatNum(v: number): string {
  return Number.isInteger(v) ? String(v) : Number(v.toFixed(2)).toString();
}

function formatWithUnit(text: string, unit: string | null | undefined): string {
  const clean = unit?.trim() ?? '';
  return clean.length === 0 ? text : clean === '%' ? `${text}%` : `${text} ${clean}`;
}

function formatPointValue(pt: DashboardPointRecord, unitOverride?: string | null): string {
  const parsed = parsePointJson(pt.value_json);
  const unit = unitOverride ?? pt.unit;
  if (typeof parsed === 'number' && Number.isFinite(parsed)) return formatWithUnit(formatNum(parsed), unit);
  if (typeof parsed === 'string') return formatWithUnit(parsed, unit);
  if (typeof parsed === 'boolean') return parsed ? 'true' : 'false';
  if (Array.isArray(parsed)) {
    const items = parsed.map((v) => (typeof v === 'string' || typeof v === 'number' || typeof v === 'boolean' ? String(v) : JSON.stringify(v)));
    return items.length > 0 ? items.join(', ') : 'Empty list';
  }
  return pt.value_json;
}

function computeLastChangedMs(asc: readonly DashboardPointRecord[]): number | null {
  const first = asc[0];
  if (first === undefined) return null;
  let changed = first.recorded_at_utc_ms;
  let prev = first.value_json;
  for (let i = 1; i < asc.length; i += 1) {
    const pt = asc[i];
    if (pt !== undefined && pt.value_json !== prev) { changed = pt.recorded_at_utc_ms; prev = pt.value_json; }
  }
  return changed;
}

function NumericLineChart(props: { readonly pinName: string; readonly label: string; readonly samples: readonly NumericSample[] }): ReactElement {
  const { pinName, label, samples } = props;
  const plotW = CHART_W - PAD.left - PAD.right;
  const plotH = CHART_H - PAD.top - PAD.bottom;
  const vals = samples.map((s) => s.value);
  const minVal = Math.min(...vals);
  const span = Math.max(...vals) - minVal;
  const coords = samples.map((s, idx) => ({
    x: samples.length === 1 ? PAD.left + plotW / 2 : PAD.left + (idx / (samples.length - 1)) * plotW,
    y: span === 0 ? PAD.top + plotH / 2 : PAD.top + plotH - ((s.value - minVal) / span) * plotH,
    round: s.round,
    value: s.value,
  }));
  const firstRound = samples[0]?.round ?? 1;
  const lastRound = samples[samples.length - 1]?.round ?? firstRound;

  return (
    <svg role="img" aria-label={`${label} round-by-round chart`} data-testid={`pin-chart-${pinName}`} viewBox={`0 0 ${String(CHART_W)} ${String(CHART_H)}`} className="h-24 w-full overflow-visible">
      <line x1={PAD.left} y1={PAD.top + plotH} x2={CHART_W - PAD.right} y2={PAD.top + plotH} stroke="var(--border)" strokeWidth={1} />
      <line x1={PAD.left} y1={PAD.top} x2={CHART_W - PAD.right} y2={PAD.top} stroke="var(--border)" strokeDasharray="3 3" strokeWidth={1} />
      {coords.length > 1 ? (
        <polyline fill="none" stroke="var(--primary)" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round" points={coords.map((c) => `${c.x.toFixed(1)},${c.y.toFixed(1)}`).join(' ')} />
      ) : null}
      {coords.map((pt) => (
        <circle key={`${pinName}-r${String(pt.round)}`} cx={pt.x} cy={pt.y} r={3} fill="var(--primary)" stroke="var(--card)" strokeWidth={1.5}>
          <title>{`Round ${String(pt.round)}: ${formatNum(pt.value)}`}</title>
        </circle>
      ))}
      <text x={PAD.left} y={CHART_H - 3} fill="var(--muted-foreground)" fontSize={10} className="tabular-nums">{`R${String(firstRound)}`}</text>
      {lastRound !== firstRound ? (
        <text x={CHART_W - PAD.right} y={CHART_H - 3} textAnchor="end" fill="var(--muted-foreground)" fontSize={10} className="tabular-nums">{`R${String(lastRound)}`}</text>
      ) : null}
    </svg>
  );
}

function PinCard(props: {
  readonly pin: SessionDashboardPin; readonly points: readonly DashboardPointRecord[];
  readonly busy: boolean; readonly canMutate: boolean; readonly onUnpin: (name: string) => void;
}): ReactElement {
  const { pin, points, busy, canMutate, onUnpin } = props;
  const label = pin.label?.trim() ? pin.label.trim() : pin.pin_name;
  const asc = useMemo(() => [...points].sort((a, b) => (a.round !== b.round ? a.round - b.round : a.recorded_at_utc_ms - b.recorded_at_utc_ms)), [points]);
  const latest = asc[asc.length - 1];
  const lastChangedMs = computeLastChangedMs(asc);
  const numericSamples = useMemo<NumericSample[]>(() => asc.flatMap((pt) => {
    if (pt.value_kind !== 'number') return [];
    const parsed = parsePointJson(pt.value_json);
    return typeof parsed === 'number' && Number.isFinite(parsed) ? [{ round: pt.round, value: parsed }] : [];
  }), [asc]);
  const isNumeric = latest !== undefined && latest.value_kind === 'number' && numericSamples.length > 0;
  const recent = useMemo(() => [...asc].reverse().slice(0, RECENT_LIMIT), [asc]);
  const unit = pin.unit ?? latest?.unit ?? null;

  return (
    <Card testId={`dashboard-pin-card-${pin.pin_name}`} className="flex flex-col justify-between gap-2 bg-card text-card-foreground">
      <CardHeader className="flex flex-row items-start justify-between gap-2 pb-1">
        <div className="min-w-0 space-y-0.5">
          <div className="flex items-center gap-1.5">
            <CardTitle className="truncate text-xs font-medium text-foreground">{label}</CardTitle>
            {pin.is_default ? <Badge tone="neutral">Default</Badge> : null}
          </div>
          <p data-testid={`pin-latest-${pin.pin_name}`} className="text-base font-semibold tracking-tight tabular-nums text-foreground">
            {latest !== undefined ? formatPointValue(latest, unit) : '—'}
          </p>
        </div>
        {canMutate ? (
          <Button variant="ghost" size="icon-sm" disabled={busy} ariaLabel={`Unpin ${label}`} title={`Unpin ${label}`} testId={`dashboard-unpin-${pin.pin_name}`} onClick={(): void => { onUnpin(pin.pin_name); }}>
            <PinOff className="size-3.5" aria-hidden="true" />
          </Button>
        ) : null}
      </CardHeader>
      <CardContent className="space-y-2 pt-0">
        {latest === undefined ? (
          <p className="text-xs text-muted-foreground">No round points recorded yet.</p>
        ) : isNumeric ? (
          <NumericLineChart pinName={pin.pin_name} label={label} samples={numericSamples} />
        ) : (
          <ul data-testid={`pin-list-${pin.pin_name}`} className="space-y-1 text-xs text-secondary-foreground">
            {recent.map((pt) => (
              <li key={`${pin.pin_name}-r${String(pt.round)}-${String(pt.recorded_at_utc_ms)}`} className="flex items-baseline justify-between gap-2 border-t border-border pt-1 first:border-t-0 first:pt-0">
                <span className="shrink-0 font-mono text-[11px] tabular-nums text-muted-foreground">{`R${String(pt.round)}`}</span>
                <span className="min-w-0 flex-1 truncate text-foreground">{formatPointValue(pt, unit)}</span>
              </li>
            ))}
          </ul>
        )}
        <p data-testid={`pin-changed-${pin.pin_name}`} className="text-[11px] tabular-nums text-muted-foreground">
          {lastChangedMs !== null ? `Last changed ${formatDateTimeStamp(lastChangedMs)}` : `Pinned ${formatDateTimeStamp(pin.pinned_at_utc_ms)}`}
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

  const [loadState, setLoadState] = useState<{
    readonly sessionId: SessionId;
    readonly data: SessionDashboardResponse | null;
    readonly error: string | null;
  } | null>(null);
  const [busyPin, setBusyPin] = useState<string | null>(null);
  const [popoverOpen, setPopoverOpen] = useState<boolean>(false);
  const [customName, setCustomName] = useState<string>('');
  const [customLabel, setCustomLabel] = useState<string>('');
  const [customUnit, setCustomUnit] = useState<string>('');

  useEffect(() => {
    const fetchDashboard = resolvedClient?.getSessionDashboard;
    if (fetchDashboard === undefined) return undefined;
    let cancelled = false;
    void fetchDashboard(sessionId)
      .then((res) => { if (!cancelled) setLoadState({ sessionId, data: res, error: null }); })
      .catch((err: unknown) => {
        if (!cancelled) {
          setLoadState({ sessionId, data: null, error: err instanceof Error ? err.message : 'Failed to load round dashboard.' });
        }
      });
    return (): void => { cancelled = true; };
  }, [resolvedClient, sessionId]);

  const currentLoad = loadState?.sessionId === sessionId ? loadState : null;
  const dashboard = currentLoad?.data ?? initialDashboard ?? null;
  const error = currentLoad?.error ?? null;
  const loading = hasLoader && currentLoad === null && dashboard === null;

  const mutatePins = useCallback(async (key: string, body: UpdateSessionPinsRequest): Promise<boolean> => {
    const updater = resolvedClient?.updateSessionPins;
    if (updater === undefined) return false;
    setBusyPin(key);
    try {
      const next = await updater(sessionId, body);
      setLoadState({ sessionId, data: next, error: null });
      return true;
    } catch (err: unknown) {
      setLoadState((prev) => ({
        sessionId,
        data: prev?.sessionId === sessionId ? prev.data : (initialDashboard ?? null),
        error: err instanceof Error ? err.message : 'Could not update pinned metrics.',
      }));
      return false;
    } finally {
      setBusyPin(null);
    }
  }, [initialDashboard, resolvedClient, sessionId]);

  const pointsByPin = useMemo(() => {
    const map = new Map<string, DashboardPointRecord[]>();
    for (const pt of dashboard?.points ?? []) {
      const list = map.get(pt.pin_name);
      if (list !== undefined) list.push(pt);
      else map.set(pt.pin_name, [pt]);
    }
    return map;
  }, [dashboard]);

  if (!hasLoader && initialDashboard === undefined) return null;

  const pins = dashboard?.pins ?? [];
  const pinnedNames = new Set(pins.map((p) => p.pin_name));
  const availableUnpinned = (dashboard?.available_unpinned_kpis ?? []).filter((n) => !pinnedNames.has(n));

  const handleCustomSubmit = (event: FormEvent<HTMLFormElement>): void => {
    event.preventDefault();
    const trimmed = customName.trim();
    if (trimmed.length === 0) return;
    const label = customLabel.trim();
    const unit = customUnit.trim();
    void mutatePins(trimmed, {
      pin_name: trimmed, pinned: true,
      ...(label.length > 0 ? { label } : {}),
      ...(unit.length > 0 ? { unit } : {}),
    }).then((ok) => {
      if (ok) { setCustomName(''); setCustomLabel(''); setCustomUnit(''); setPopoverOpen(false); }
    });
  };

  return (
    <section data-testid="round-dashboard-section" className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <SectionHeading title="Round dashboard" count={pins.length} />
        {canMutate ? (
          <Popover open={popoverOpen} onOpenChange={setPopoverOpen}>
            <PopoverTrigger variant="secondary" testId="dashboard-pin-custom-trigger">
              <Plus className="size-3.5" aria-hidden="true" />
              <span>Pin metric</span>
            </PopoverTrigger>
            <PopoverContent align="end" testId="dashboard-pin-popover" className="w-72 p-3">
              <form onSubmit={handleCustomSubmit} className="space-y-2.5">
                <Field>
                  <FieldLabel htmlFor="dashboard-pin-name">KPI or field name</FieldLabel>
                  <Input id="dashboard-pin-name" testId="dashboard-pin-name-input" value={customName} onChange={(e): void => { setCustomName(e.target.value); }} placeholder="e.g. test_pass_rate" required />
                </Field>
                <div className="grid grid-cols-2 gap-2">
                  <Field>
                    <FieldLabel htmlFor="dashboard-pin-label">Label</FieldLabel>
                    <Input id="dashboard-pin-label" testId="dashboard-pin-label-input" value={customLabel} onChange={(e): void => { setCustomLabel(e.target.value); }} placeholder="Optional" />
                  </Field>
                  <Field>
                    <FieldLabel htmlFor="dashboard-pin-unit">Unit</FieldLabel>
                    <Input id="dashboard-pin-unit" testId="dashboard-pin-unit-input" value={customUnit} onChange={(e): void => { setCustomUnit(e.target.value); }} placeholder="%, ms…" />
                  </Field>
                </div>
                <div className="flex justify-end gap-1.5 pt-1">
                  <Button variant="ghost" size="sm" onClick={(): void => { setPopoverOpen(false); }}>Cancel</Button>
                  <Button type="submit" variant="primary" size="sm" disabled={busyPin !== null || customName.trim().length === 0} testId="dashboard-pin-submit">Pin</Button>
                </div>
              </form>
            </PopoverContent>
          </Popover>
        ) : null}
      </div>
      {error !== null ? <p role="alert" data-testid="round-dashboard-error" className="text-xs text-status-error">{error}</p> : null}
      {loading && dashboard === null ? (
        <p className="text-xs text-muted-foreground">Loading round dashboard…</p>
      ) : pins.length === 0 ? (
        <p data-testid="round-dashboard-empty" className="text-xs text-muted-foreground">No metrics pinned yet. Pin an available KPI below or add a custom metric.</p>
      ) : (
        <div data-testid="round-dashboard-grid" className="grid grid-cols-1 gap-3 md:grid-cols-2">
          {pins.map((pin) => (
            <PinCard
              key={pin.pin_name}
              pin={pin}
              points={pointsByPin.get(pin.pin_name) ?? []}
              busy={busyPin === pin.pin_name}
              canMutate={canMutate}
              onUnpin={(pinName): void => { void mutatePins(pinName, { pin_name: pinName, pinned: false }); }}
            />
          ))}
        </div>
      )}
      {availableUnpinned.length > 0 && canMutate ? (
        <div data-testid="dashboard-available-kpis" className="flex flex-wrap items-center gap-1.5 pt-1">
          <span className="text-xs text-muted-foreground">Available KPIs:</span>
          {availableUnpinned.map((kpi) => (
            <Button key={kpi} variant="secondary" size="sm" disabled={busyPin === kpi} testId={`dashboard-pin-kpi-${kpi}`} onClick={(): void => { void mutatePins(kpi, { pin_name: kpi, pinned: true }); }}>
              <Pin className="size-3" aria-hidden="true" />
              <span>{kpi}</span>
            </Button>
          ))}
        </div>
      ) : null}
    </section>
  );
}

export default RoundDashboardView;
