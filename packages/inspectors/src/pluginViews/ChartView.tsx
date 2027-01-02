import { useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { PluginChartPoint, PluginChartSeries, PluginTone, PluginViewData } from '@prometheon/contracts';
import { Badge, Button, Icon, cn, formatNumber, part, useI18n } from '@prometheon/ui';
import type { Locale } from '@prometheon/ui';
import { downloadThemedSvg } from './svgExport';
import { InlineSlot, usePluginViewActions } from './viewParts';

type ChartData = Extract<PluginViewData, { kind: 'chart' }>;

const CHART_WIDTH = 640;
const CHART_HEIGHT = 280;
const SPARKLINE_HEIGHT = 128;

const SERIES_TOKENS = [
  'var(--avatar-0)',
  'var(--avatar-1)',
  'var(--avatar-2)',
  'var(--avatar-3)',
  'var(--avatar-4)',
  'var(--avatar-5)',
  'var(--avatar-6)',
  'var(--avatar-7)',
  'var(--avatar-8)',
  'var(--avatar-9)',
] as const;

const TONE_COLOR: Readonly<Record<PluginTone, string>> = {
  neutral: 'var(--status-idle)',
  info: 'var(--status-running)',
  success: 'var(--status-success)',
  warning: 'var(--status-warning)',
  danger: 'var(--status-error)',
};

function seriesColor(series: PluginChartSeries, index: number): string {
  if (series.tone != null) return TONE_COLOR[series.tone];
  return SERIES_TOKENS[index % SERIES_TOKENS.length] ?? 'var(--primary)';
}

function pointColor(point: PluginChartPoint, series: PluginChartSeries, index: number): string {
  if (point.tone != null) return TONE_COLOR[point.tone];
  return seriesColor(series, index);
}

/** Semantic OKLCH area fill derived strictly from CSS custom properties (no hardcoded colors). */
export function sparklineAreaFill(colorToken: string): string {
  return `color-mix(in oklab, ${colorToken} 16%, transparent)`;
}

function round1(value: number): number {
  return Math.round(value * 10) / 10;
}

function truncateText(text: string, maxChars: number): string {
  if (text.length <= maxChars) return text;
  return `${text.slice(0, Math.max(1, maxChars - 1))}…`;
}

function formatTick(value: number, locale: Locale): string {
  const abs = Math.abs(value);
  if (abs >= 1_000_000) return `${formatNumber(Math.round(value / 100_000) / 10, locale)}M`;
  if (abs >= 10_000) return `${formatNumber(Math.round(value / 100) / 10, locale)}k`;
  if (abs > 0 && abs < 1) return formatNumber(value, locale, { maximumFractionDigits: 2 });
  return formatNumber(value, locale, { maximumFractionDigits: 1 });
}

function computeLinearDomain(values: readonly number[], includeZero: boolean): { readonly min: number; readonly max: number; readonly ticks: readonly number[] } {
  let min = includeZero ? 0 : Number.POSITIVE_INFINITY;
  let max = includeZero ? 0 : Number.NEGATIVE_INFINITY;
  for (const v of values) {
    if (!Number.isFinite(v)) continue;
    if (v < min) min = v;
    if (v > max) max = v;
  }
  if (!Number.isFinite(min) || !Number.isFinite(max)) {
    return { min: 0, max: 1, ticks: [0, 0.5, 1] };
  }
  if (Math.abs(max - min) < 1e-9) {
    const pad = Math.abs(min) > 0 ? Math.abs(min) * 0.2 : 1;
    min = includeZero ? Math.min(0, min) : min - pad;
    max = max + pad;
  } else {
    const span = max - min;
    const pad = span * 0.08;
    min = includeZero && min >= 0 ? 0 : min - pad;
    max = max + pad;
  }
  const tickCount = 4;
  const step = (max - min) / tickCount;
  const ticks: number[] = [];
  for (let i = 0; i <= tickCount; i += 1) ticks.push(min + step * i);
  return { min, max, ticks };
}

function computeLogDomain(values: readonly number[]): {
  readonly isLog: boolean;
  readonly min: number;
  readonly max: number;
  readonly ticks: readonly number[];
} {
  const positives = values.filter((v) => Number.isFinite(v) && v > 0);
  if (positives.length === 0 || positives.length !== values.length) {
    return { isLog: false, ...computeLinearDomain(values, false) };
  }
  let minVal = positives[0] ?? 1;
  let maxVal = positives[0] ?? 1;
  for (const v of positives) {
    if (v < minVal) minVal = v;
    if (v > maxVal) maxVal = v;
  }
  const minExp = Math.floor(Math.log10(minVal));
  const maxExp = Math.ceil(Math.log10(maxVal));
  const loExp = minExp === maxExp ? minExp - 1 : minExp;
  const hiExp = minExp === maxExp ? maxExp + 1 : maxExp;
  const ticks: number[] = [];
  const step = Math.max(1, Math.ceil((hiExp - loExp) / 5));
  for (let e = loExp; e <= hiExp; e += step) {
    ticks.push(10 ** e);
  }
  if (ticks[ticks.length - 1] !== 10 ** hiExp) ticks.push(10 ** hiExp);
  return { isLog: true, min: loExp, max: hiExp, ticks };
}

interface HoveredItem {
  readonly series: PluginChartSeries;
  readonly point: PluginChartPoint;
  readonly color: string;
}

/**
 * Pure SVG, theme-tokenized chart renderer for `kind: "chart"` plugin views (D-094).
 * Supports `scatter` (with stepped frontier polyline, linear/log X scale & hover crosshairs),
 * `grouped_bar`, `stacked_bar`, and `sparkline` (with semantic `color-mix` area fill).
 */
export function ChartView(props: { readonly data: ChartData; readonly place: string }): ReactElement {
  const { data, place } = props;
  const { locale, t } = useI18n();
  const ctx = usePluginViewActions();
  const [hiddenSeries, setHiddenSeries] = useState<readonly string[]>([]);
  const [hovered, setHovered] = useState<HoveredItem | null>(null);
  const svgRef = useRef<SVGSVGElement | null>(null);

  const validHidden = useMemo(() => {
    const known = new Set(data.series.map((s) => s.id));
    return hiddenSeries.filter((id) => known.has(id));
  }, [data.series, hiddenSeries]);

  const visibleSeries = useMemo(() => {
    const hiddenSet = new Set(validHidden);
    return data.series
      .map((series, index) => ({ series, index }))
      .filter(({ series }) => !hiddenSet.has(series.id));
  }, [data.series, validHidden]);

  const totalPoints = useMemo(
    () => data.series.reduce((sum, s) => sum + s.points.length, 0),
    [data.series],
  );

  const pointPlaces = useMemo(() => {
    const out: string[] = [];
    for (const s of data.series) {
      for (let i = 0; i < s.points.length; i += 1) {
        const pt = s.points[i];
        if (pt !== undefined) out.push(`${place}/chart:${s.id}/${pt.id ?? String(i)}`);
      }
    }
    return out;
  }, [data.series, place]);

  if (data.series.length === 0 || totalPoints === 0) {
    return (
      <p className="text-sm text-muted-foreground" data-testid="plugin-view-chart">
        {data.empty_text ?? t('pluginView.chart.empty')}
      </p>
    );
  }

  const activeHovered = hovered !== null && !validHidden.includes(hovered.series.id) ? hovered : null;

  const toggleSeries = (id: string): void => {
    const known = new Set(data.series.map((s) => s.id));
    setHiddenSeries((prev) => {
      const current = prev.filter((item) => known.has(item));
      return current.includes(id)
        ? current.filter((item) => item !== id)
        : current.length + 1 < data.series.length
          ? [...current, id]
          : current;
    });
  };

  const triggerOpen = (seriesId: string, pt: PluginChartPoint, idx: number): void => {
    if (pt.open == null || ctx === null || ctx.busy) return;
    void ctx.run(pt.open, `${place}/chart:${seriesId}/${pt.id ?? String(idx)}`);
  };

  const handleExportSvg = (): void => {
    downloadThemedSvg(svgRef.current, data.title ?? data.chart_type, 'chart', {
      backgroundToken: '--card',
      title: data.title ?? data.chart_type,
    });
  };

  const isSparkline = data.chart_type === 'sparkline';
  const height = isSparkline ? SPARKLINE_HEIGHT : CHART_HEIGHT;
  const pad = isSparkline
    ? { top: 16, right: 20, bottom: 24, left: 48 }
    : { top: 18, right: 22, bottom: data.x_label != null ? 48 : 34, left: data.y_label != null ? 64 : 52 };
  const plotW = CHART_WIDTH - pad.left - pad.right;
  const plotH = height - pad.top - pad.bottom;

  const renderPlot = (): ReactElement => {
    switch (data.chart_type) {
      case 'scatter': {
        const allPoints = visibleSeries.flatMap(({ series }) => series.points);
        const xDomain = data.x_scale === 'log'
          ? computeLogDomain(allPoints.map((p) => p.x))
          : { isLog: false, ...computeLinearDomain(allPoints.map((p) => p.x), false) };
        const yDomain = computeLinearDomain(allPoints.map((p) => p.y), false);

        const mapX = (x: number): number => {
          const val = xDomain.isLog ? Math.log10(Math.max(1e-9, x)) : x;
          const tNorm = (val - xDomain.min) / Math.max(1e-9, xDomain.max - xDomain.min);
          return round1(pad.left + tNorm * plotW);
        };
        const mapY = (y: number): number => {
          const tNorm = (y - yDomain.min) / Math.max(1e-9, yDomain.max - yDomain.min);
          return round1(pad.top + (1 - tNorm) * plotH);
        };

        let maxSize = 0;
        for (const p of allPoints) {
          if (typeof p.size === 'number' && Number.isFinite(p.size) && p.size > maxSize) maxSize = p.size;
        }
        const radiusOf = (p: PluginChartPoint): number => {
          if (typeof p.size !== 'number' || !Number.isFinite(p.size) || maxSize <= 0) return 6;
          const norm = maxSize > 1 ? p.size / maxSize : p.size;
          return round1(4.5 + Math.max(0, Math.min(1, norm)) * 7.5);
        };
        const showPointLabels = allPoints.length <= 14;
        const hoverX = activeHovered !== null ? mapX(activeHovered.point.x) : null;
        const hoverY = activeHovered !== null ? mapY(activeHovered.point.y) : null;
        const clampedXPillX = hoverX !== null ? round1(Math.max(pad.left, Math.min(pad.left + plotW - 48, hoverX - 24))) : 0;
        const clampedYPillX = round1(Math.max(2, pad.left - 46));

        return (
          <>
            {yDomain.ticks.map((tick, i) => {
              const y = mapY(tick);
              return (
                <g key={`y-${String(i)}`}>
                  <line
                    x1={pad.left}
                    y1={y}
                    x2={pad.left + plotW}
                    y2={y}
                    stroke="var(--border)"
                    strokeDasharray="3 3"
                    strokeOpacity={0.75}
                    strokeWidth={1}
                  />
                  <text x={pad.left - 8} y={y + 3.5} textAnchor="end" fontSize={10} fill="var(--muted-foreground)">
                    {formatTick(tick, locale)}
                  </text>
                </g>
              );
            })}
            {xDomain.ticks.map((tick, i) => {
              const x = mapX(tick);
              return (
                <g key={`x-${String(i)}`}>
                  <line
                    x1={x}
                    y1={pad.top}
                    x2={x}
                    y2={pad.top + plotH}
                    stroke="var(--border)"
                    strokeDasharray="3 3"
                    strokeOpacity={0.55}
                    strokeWidth={1}
                  />
                  <text x={x} y={pad.top + plotH + 15} textAnchor="middle" fontSize={10} fill="var(--muted-foreground)">
                    {formatTick(tick, locale)}
                  </text>
                </g>
              );
            })}

            {activeHovered !== null && hoverX !== null && hoverY !== null ? (
              <g data-testid="plugin-chart-crosshair" className="pointer-events-none">
                <line
                  x1={hoverX}
                  y1={pad.top}
                  x2={hoverX}
                  y2={pad.top + plotH}
                  stroke="var(--primary)"
                  strokeWidth={1}
                  strokeDasharray="3 3"
                  strokeOpacity={0.55}
                />
                <line
                  x1={pad.left}
                  y1={hoverY}
                  x2={pad.left + plotW}
                  y2={hoverY}
                  stroke="var(--primary)"
                  strokeWidth={1}
                  strokeDasharray="3 3"
                  strokeOpacity={0.55}
                />
                <rect
                  x={clampedXPillX}
                  y={round1(pad.top + plotH + 3)}
                  width={48}
                  height={16}
                  rx={4}
                  fill="var(--popover)"
                  stroke="var(--border)"
                />
                <text
                  x={round1(clampedXPillX + 24)}
                  y={round1(pad.top + plotH + 14)}
                  textAnchor="middle"
                  fontSize={9.5}
                  fontWeight={600}
                  fill="var(--popover-foreground)"
                >
                  {formatTick(activeHovered.point.x, locale)}
                </text>
                <rect
                  x={clampedYPillX}
                  y={round1(hoverY - 8)}
                  width={42}
                  height={16}
                  rx={4}
                  fill="var(--popover)"
                  stroke="var(--border)"
                />
                <text
                  x={round1(clampedYPillX + 21)}
                  y={round1(hoverY + 3)}
                  textAnchor="middle"
                  fontSize={9.5}
                  fontWeight={600}
                  fill="var(--popover-foreground)"
                >
                  {formatTick(activeHovered.point.y, locale)}
                </text>
              </g>
            ) : null}

            {visibleSeries.map(({ series, index }) => {
              if (!series.frontier || series.points.length < 2) return null;
              const ordered = [...series.points].sort((a, b) => a.x - b.x || b.y - a.y);
              const segments: string[] = [];
              for (let i = 0; i < ordered.length; i += 1) {
                const pt = ordered[i];
                if (pt === undefined) continue;
                const px = mapX(pt.x);
                const py = mapY(pt.y);
                if (i === 0) {
                  segments.push(`M ${String(px)} ${String(py)}`);
                } else {
                  const prev = ordered[i - 1];
                  const prevY = prev !== undefined ? mapY(prev.y) : py;
                  segments.push(`L ${String(px)} ${String(prevY)} L ${String(px)} ${String(py)}`);
                }
              }
              return (
                <path
                  key={`frontier-${series.id}`}
                  data-testid={`plugin-chart-frontier-${series.id}`}
                  d={segments.join(' ')}
                  fill="none"
                  stroke={seriesColor(series, index)}
                  strokeWidth={1.75}
                  strokeDasharray="5 3"
                  strokeOpacity={0.85}
                />
              );
            })}

            {visibleSeries.map(({ series, index }) =>
              series.points.map((pt, ptIdx) => {
                const cx = mapX(pt.x);
                const cy = mapY(pt.y);
                const r = radiusOf(pt);
                const color = pointColor(pt, series, index);
                const isHovered = activeHovered?.point === pt && activeHovered.series.id === series.id;
                const clickable = pt.open != null && ctx !== null && !ctx.busy;
                return (
                  <g
                    key={`${series.id}-${pt.id ?? String(ptIdx)}`}
                    data-testid={`plugin-chart-point-${series.id}-${pt.id ?? String(ptIdx)}`}
                    role={pt.open != null ? 'button' : 'graphics-symbol'}
                    tabIndex={0}
                    aria-label={`${pt.label}: ${formatTick(pt.x, locale)}, ${formatTick(pt.y, locale)}`}
                    onMouseEnter={(): void => { setHovered({ series, point: pt, color }); }}
                    onMouseLeave={(): void => { setHovered((cur) => (cur?.point === pt ? null : cur)); }}
                    onFocus={(): void => { setHovered({ series, point: pt, color }); }}
                    onBlur={(): void => { setHovered((cur) => (cur?.point === pt ? null : cur)); }}
                    onClick={(): void => { triggerOpen(series.id, pt, ptIdx); }}
                    onKeyDown={(e): void => {
                      if (e.key === 'Enter' || e.key === ' ') {
                        e.preventDefault();
                        triggerOpen(series.id, pt, ptIdx);
                      }
                    }}
                    className={cn('focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring', clickable ? 'cursor-pointer' : 'cursor-default')}
                  >
                    <circle cx={cx} cy={cy} r={Math.max(12, r + 4)} fill="transparent" />
                    {isHovered ? <circle cx={cx} cy={cy} r={r + 4} fill="none" stroke="var(--primary)" strokeWidth={1.75} /> : null}
                    <circle cx={cx} cy={cy} r={r} fill={color} fillOpacity={0.88} stroke="var(--card)" strokeWidth={1.5} />
                    {showPointLabels ? (
                      <text x={cx} y={cy - r - 5} textAnchor="middle" fontSize={9.5} fill="var(--foreground)">
                        {truncateText(pt.label, 16)}
                      </text>
                    ) : null}
                  </g>
                );
              }),
            )}
          </>
        );
      }
      case 'grouped_bar':
      case 'stacked_bar': {
        const stacked = data.chart_type === 'stacked_bar';
        const categories: string[] = [];
        const seenCat = new Set<string>();
        for (const { series } of visibleSeries) {
          for (const pt of series.points) {
            const cat = pt.group ?? pt.label;
            if (!seenCat.has(cat)) {
              seenCat.add(cat);
              categories.push(cat);
            }
          }
        }

        const bySeriesAndCat = new Map<string, Map<string, { readonly point: PluginChartPoint; readonly idx: number }>>();
        for (const { series } of visibleSeries) {
          const catMap = new Map<string, { readonly point: PluginChartPoint; readonly idx: number }>();
          for (let i = 0; i < series.points.length; i += 1) {
            const pt = series.points[i];
            if (pt === undefined) continue;
            catMap.set(pt.group ?? pt.label, { point: pt, idx: i });
          }
          bySeriesAndCat.set(series.id, catMap);
        }

        const yValues: number[] = [0];
        if (stacked) {
          for (const cat of categories) {
            let posSum = 0;
            let negSum = 0;
            for (const { series } of visibleSeries) {
              const v = bySeriesAndCat.get(series.id)?.get(cat)?.point.y ?? 0;
              if (v >= 0) posSum += v;
              else negSum += v;
            }
            yValues.push(posSum, negSum);
          }
        } else {
          for (const { series } of visibleSeries) {
            for (const pt of series.points) yValues.push(pt.y);
          }
        }

        const yDomain = computeLinearDomain(yValues, true);
        const mapY = (y: number): number => {
          const tNorm = (y - yDomain.min) / Math.max(1e-9, yDomain.max - yDomain.min);
          return round1(pad.top + (1 - tNorm) * plotH);
        };
        const zeroY = mapY(0);
        const slotW = plotW / Math.max(1, categories.length);
        const groupPad = Math.min(18, slotW * 0.18);
        const usableW = Math.max(8, slotW - groupPad * 2);

        return (
          <>
            {yDomain.ticks.map((tick, i) => {
              const y = mapY(tick);
              return (
                <g key={`y-${String(i)}`}>
                  <line
                    x1={pad.left}
                    y1={y}
                    x2={pad.left + plotW}
                    y2={y}
                    stroke="var(--border)"
                    strokeDasharray="3 3"
                    strokeOpacity={0.75}
                    strokeWidth={1}
                  />
                  <text x={pad.left - 8} y={y + 3.5} textAnchor="end" fontSize={10} fill="var(--muted-foreground)">
                    {formatTick(tick, locale)}
                  </text>
                </g>
              );
            })}
            <line x1={pad.left} y1={zeroY} x2={pad.left + plotW} y2={zeroY} stroke="var(--border-strong)" strokeWidth={1} />

            {categories.map((cat, catIdx) => {
              const slotX = pad.left + catIdx * slotW;
              let posCursor = 0;
              let negCursor = 0;
              const barW = stacked
                ? Math.min(44, usableW)
                : Math.max(4, Math.min(34, (usableW - Math.max(0, visibleSeries.length - 1) * 3) / Math.max(1, visibleSeries.length)));
              const totalGroupW = stacked
                ? barW
                : barW * visibleSeries.length + Math.max(0, visibleSeries.length - 1) * 3;
              const startX = slotX + (slotW - totalGroupW) / 2;

              return (
                <g key={cat}>
                  {visibleSeries.map(({ series, index }, visIdx) => {
                    const hit = bySeriesAndCat.get(series.id)?.get(cat);
                    if (hit === undefined) return null;
                    const { point: pt, idx: ptIdx } = hit;
                    const color = pointColor(pt, series, index);
                    let topY: number;
                    let botY: number;
                    if (stacked) {
                      if (pt.y >= 0) {
                        botY = mapY(posCursor);
                        posCursor += pt.y;
                        topY = mapY(posCursor);
                      } else {
                        topY = mapY(negCursor);
                        negCursor += pt.y;
                        botY = mapY(negCursor);
                      }
                    } else {
                      topY = pt.y >= 0 ? mapY(pt.y) : zeroY;
                      botY = pt.y >= 0 ? zeroY : mapY(pt.y);
                    }
                    const bx = round1(stacked ? startX : startX + visIdx * (barW + 3));
                    const by = round1(Math.min(topY, botY));
                    const bh = round1(Math.max(2, Math.abs(botY - topY)));
                    const isHovered = activeHovered?.point === pt && activeHovered.series.id === series.id;
                    const clickable = pt.open != null && ctx !== null && !ctx.busy;
                    return (
                      <g
                        key={`${series.id}-${cat}`}
                        data-testid={`plugin-chart-point-${series.id}-${pt.id ?? String(ptIdx)}`}
                        role={pt.open != null ? 'button' : 'graphics-symbol'}
                        tabIndex={0}
                        aria-label={`${series.label} · ${cat}: ${formatTick(pt.y, locale)}`}
                        onMouseEnter={(): void => { setHovered({ series, point: pt, color }); }}
                        onMouseLeave={(): void => { setHovered((cur) => (cur?.point === pt ? null : cur)); }}
                        onFocus={(): void => { setHovered({ series, point: pt, color }); }}
                        onBlur={(): void => { setHovered((cur) => (cur?.point === pt ? null : cur)); }}
                        onClick={(): void => { triggerOpen(series.id, pt, ptIdx); }}
                        onKeyDown={(e): void => {
                          if (e.key === 'Enter' || e.key === ' ') {
                            e.preventDefault();
                            triggerOpen(series.id, pt, ptIdx);
                          }
                        }}
                        className={cn('focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring', clickable ? 'cursor-pointer' : 'cursor-default')}
                      >
                        <rect
                          x={bx}
                          y={by}
                          width={round1(barW)}
                          height={bh}
                          rx={3}
                          ry={3}
                          fill={color}
                          fillOpacity={isHovered ? 1 : 0.85}
                          stroke={isHovered ? 'var(--primary)' : 'none'}
                          strokeWidth={isHovered ? 1.5 : 0}
                        />
                      </g>
                    );
                  })}
                  <text
                    x={round1(slotX + slotW / 2)}
                    y={pad.top + plotH + 15}
                    textAnchor="middle"
                    fontSize={10}
                    fill="var(--muted-foreground)"
                  >
                    {truncateText(cat, Math.max(8, Math.floor(slotW / 6.5)))}
                  </text>
                </g>
              );
            })}
          </>
        );
      }
      case 'sparkline': {
        const allPoints = visibleSeries.flatMap(({ series }) => series.points);
        const xDomain = computeLinearDomain(allPoints.map((p) => p.x), false);
        const yDomain = computeLinearDomain(allPoints.map((p) => p.y), false);
        const singleX = allPoints.length <= 1;
        const mapX = (x: number): number => {
          if (singleX) return round1(pad.left + plotW / 2);
          const tNorm = (x - xDomain.min) / Math.max(1e-9, xDomain.max - xDomain.min);
          return round1(pad.left + tNorm * plotW);
        };
        const mapY = (y: number): number => {
          const tNorm = (y - yDomain.min) / Math.max(1e-9, yDomain.max - yDomain.min);
          return round1(pad.top + (1 - tNorm) * plotH);
        };
        const baseY = round1(pad.top + plotH);

        return (
          <>
            {[yDomain.ticks[0], yDomain.ticks[yDomain.ticks.length - 1]].map((tick, i) => {
              if (tick === undefined) return null;
              const y = mapY(tick);
              return (
                <g key={`sy-${String(i)}`}>
                  <line
                    x1={pad.left}
                    y1={y}
                    x2={pad.left + plotW}
                    y2={y}
                    stroke="var(--border)"
                    strokeDasharray="3 3"
                    strokeOpacity={0.75}
                    strokeWidth={1}
                  />
                  <text x={pad.left - 8} y={y + 3.5} textAnchor="end" fontSize={10} fill="var(--muted-foreground)">
                    {formatTick(tick, locale)}
                  </text>
                </g>
              );
            })}
            {visibleSeries.map(({ series, index }) => {
              const ordered = series.points.map((point, idx) => ({ point, idx })).sort((a, b) => a.point.x - b.point.x);
              const color = seriesColor(series, index);
              const lineCoords = ordered.map(({ point }) => `${String(mapX(point.x))} ${String(mapY(point.y))}`);
              const lineD = lineCoords.length >= 2 ? `M ${lineCoords.join(' L ')}` : '';
              const first = ordered[0];
              const last = ordered[ordered.length - 1];
              const areaD = first !== undefined && last !== undefined && lineCoords.length >= 2
                ? `${lineD} L ${String(mapX(last.point.x))} ${String(baseY)} L ${String(mapX(first.point.x))} ${String(baseY)} Z`
                : '';
              return (
                <g key={series.id}>
                  {areaD !== '' ? (
                    <path
                      data-testid={`plugin-chart-sparkline-area-${series.id}`}
                      d={areaD}
                      fill={sparklineAreaFill(color)}
                    />
                  ) : null}
                  {lineD !== '' ? (
                    <path d={lineD} fill="none" stroke={color} strokeWidth={2} strokeLinecap="round" strokeLinejoin="round" />
                  ) : first !== undefined ? (
                    <line
                      x1={pad.left}
                      y1={mapY(first.point.y)}
                      x2={pad.left + plotW}
                      y2={mapY(first.point.y)}
                      stroke={color}
                      strokeOpacity={0.35}
                      strokeDasharray="4 3"
                      strokeWidth={1.5}
                    />
                  ) : null}
                  {ordered.map(({ point: pt, idx: ptIdx }, pos) => {
                    const cx = mapX(pt.x);
                    const cy = mapY(pt.y);
                    const isLast = pos === ordered.length - 1;
                    const isHovered = activeHovered?.point === pt && activeHovered.series.id === series.id;
                    const clickable = pt.open != null && ctx !== null && !ctx.busy;
                    return (
                      <g
                        key={`${series.id}-${pt.id ?? String(ptIdx)}`}
                        data-testid={`plugin-chart-point-${series.id}-${pt.id ?? String(ptIdx)}`}
                        role={pt.open != null ? 'button' : 'graphics-symbol'}
                        tabIndex={0}
                        aria-label={`${pt.label}: ${formatTick(pt.y, locale)}`}
                        onMouseEnter={(): void => { setHovered({ series, point: pt, color: pointColor(pt, series, index) }); }}
                        onMouseLeave={(): void => { setHovered((cur) => (cur?.point === pt ? null : cur)); }}
                        onFocus={(): void => { setHovered({ series, point: pt, color: pointColor(pt, series, index) }); }}
                        onBlur={(): void => { setHovered((cur) => (cur?.point === pt ? null : cur)); }}
                        onClick={(): void => { triggerOpen(series.id, pt, ptIdx); }}
                        onKeyDown={(e): void => {
                          if (e.key === 'Enter' || e.key === ' ') {
                            e.preventDefault();
                            triggerOpen(series.id, pt, ptIdx);
                          }
                        }}
                        className={cn('focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring', clickable ? 'cursor-pointer' : 'cursor-default')}
                      >
                        <circle cx={cx} cy={cy} r={12} fill="transparent" />
                        {isHovered ? <circle cx={cx} cy={cy} r={8} fill="none" stroke="var(--primary)" strokeWidth={1.5} /> : null}
                        <circle
                          cx={cx}
                          cy={cy}
                          r={isHovered ? 5 : isLast ? 4 : 3}
                          fill={pointColor(pt, series, index)}
                          stroke="var(--card)"
                          strokeWidth={1.5}
                        />
                      </g>
                    );
                  })}
                </g>
              );
            })}
          </>
        );
      }
      default:
        return data.chart_type satisfies never;
    }
  };

  const svgBody = renderPlot();

  return (
    <div className="min-w-0 space-y-2.5" data-testid="plugin-view-chart" data-chart-type={data.chart_type}>
      <div className="flex flex-wrap items-start justify-between gap-2">
        {data.title != null || data.subtitle != null ? (
          <div className="min-w-0 space-y-0.5">
            {data.title != null ? <p className="text-sm font-medium text-foreground">{data.title}</p> : null}
            {data.subtitle != null ? <p className="text-xs text-muted-foreground">{data.subtitle}</p> : null}
          </div>
        ) : <span />}
        <Button
          variant="ghost"
          size="xs"
          ariaLabel={t('pluginView.chart.exportSvg')}
          title={t('pluginView.chart.exportSvg')}
          testId="plugin-chart-export-svg"
          onClick={handleExportSvg}
        >
          <Icon name="download" className="size-3.5" aria-hidden="true" />
          {t('pluginView.chart.exportSvg')}
        </Button>
      </div>

      {data.series.length > 1 || data.series.some((s) => s.frontier === true) ? (
        <div
          role="group"
          aria-label={t('pluginView.chart.legend')}
          className="flex flex-wrap items-center gap-1.5"
          data-testid="plugin-chart-legend"
        >
          {data.series.map((series, index) => {
            const visible = !validHidden.includes(series.id);
            const color = seriesColor(series, index);
            return (
              <button
                key={series.id}
                type="button"
                {...part('chip', { state: { pressed: visible } })}
                aria-pressed={visible}
                data-testid={`plugin-chart-series-${series.id}`}
                onClick={(): void => { toggleSeries(series.id); }}
                className={cn(
                  'inline-flex min-h-6 items-center gap-1.5 rounded-pill px-2.5 py-1 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
                  visible
                    ? 'bg-secondary text-secondary-foreground'
                    : 'text-muted-foreground opacity-55 hover:opacity-100',
                )}
              >
                <span aria-hidden="true" className="inline-block size-2 shrink-0 rounded-full" style={{ backgroundColor: color }} />
                <span>{series.label}</span>
                {series.frontier === true ? (
                  <span className="text-2xs text-muted-foreground">({t('pluginView.chart.frontier')})</span>
                ) : null}
              </button>
            );
          })}
        </div>
      ) : null}

      <div {...part('card')} className="relative w-full overflow-hidden rounded-lg border border-border bg-card p-2">
        <svg
          ref={svgRef}
          role="img"
          aria-label={data.title ?? data.chart_type}
          data-testid="plugin-chart-svg"
          viewBox={`0 0 ${String(CHART_WIDTH)} ${String(height)}`}
          className="h-auto w-full tabular-nums"
        >
          {svgBody}
          {!isSparkline && data.x_label != null ? (
            <text
              x={round1(pad.left + plotW / 2)}
              y={height - 8}
              textAnchor="middle"
              fontSize={10.5}
              fill="var(--muted-foreground)"
            >
              {data.x_label}
            </text>
          ) : null}
          {!isSparkline && data.y_label != null ? (
            <text
              x={14}
              y={round1(pad.top + plotH / 2)}
              textAnchor="middle"
              fontSize={10.5}
              fill="var(--muted-foreground)"
              transform={`rotate(-90 14 ${String(round1(pad.top + plotH / 2))})`}
            >
              {data.y_label}
            </text>
          ) : null}
        </svg>

        {activeHovered !== null ? (
          <div
            {...part('tooltip')}
            data-testid="plugin-chart-tooltip"
            className="pointer-events-none absolute top-3 right-3 z-10 max-w-64 space-y-1.5 rounded-md border border-border bg-popover px-3 py-2 text-xs text-popover-foreground shadow-pop"
          >
            <div className="flex flex-wrap items-center gap-1.5">
              <span aria-hidden="true" className="inline-block size-2 shrink-0 rounded-full" style={{ backgroundColor: activeHovered.color }} />
              <span className="font-medium break-words text-popover-foreground">{activeHovered.point.label}</span>
              {activeHovered.point.badge != null ? (
                <Badge tone={activeHovered.point.tone ?? activeHovered.series.tone ?? 'neutral'}>{activeHovered.point.badge}</Badge>
              ) : null}
            </div>
            <p className="text-2xs text-muted-foreground">{activeHovered.series.label}</p>
            <div className="flex flex-wrap items-center gap-1" data-testid="plugin-chart-tooltip-values">
              {data.chart_type === 'grouped_bar' || data.chart_type === 'stacked_bar' ? (
                activeHovered.point.group != null ? (
                  <Badge tone="neutral">{activeHovered.point.group}</Badge>
                ) : null
              ) : (
                <Badge tone="neutral" className="font-mono tabular-nums">
                  {`${data.x_label ?? 'x'}: ${formatTick(activeHovered.point.x, locale)}`}
                </Badge>
              )}
              <Badge tone="neutral" className="font-mono tabular-nums">
                {`${data.y_label ?? 'y'}: ${formatTick(activeHovered.point.y, locale)}`}
              </Badge>
            </div>
            {activeHovered.point.detail != null ? (
              <p className="break-words text-2xs text-muted-foreground">{activeHovered.point.detail}</p>
            ) : null}
            {activeHovered.point.open != null ? (
              <p className="text-2xs text-primary">{t('pluginView.chart.openHint')}</p>
            ) : null}
          </div>
        ) : null}
      </div>

      <InlineSlot places={pointPlaces} />
    </div>
  );
}
