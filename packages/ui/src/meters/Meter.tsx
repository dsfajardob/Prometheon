import type { CSSProperties, ReactElement } from 'react';
import type { ThemePartVariant } from '@prometheon/contracts';
import { cn } from '../classNames';
import { useI18n } from '../i18n';
import { part, useThemeSlot } from '../theming';

export type MeterVariant = ThemePartVariant<'meter'>;
export type MeterTone = 'neutral' | 'good' | 'warning' | 'critical';
export type MeterDirection = 'remaining' | 'used';

export interface MeterPercentChunk {
  readonly kind: 'numeral' | 'unit' | 'literal';
  readonly text: string;
}

export interface MeterProps {
  /** Current value within `[min, max]`, or `null` when unreported (e.g. after a window reset). */
  readonly value: number | null;
  readonly min?: number | undefined;
  readonly max?: number | undefined;
  readonly label: string;
  readonly ariaLabel?: string | undefined;
  readonly valueText?: string | undefined;
  readonly unitLabel?: string | undefined;
  readonly note?: string | readonly string[] | undefined;
  /** `'remaining'` (default): higher = more headroom; `'used'`: higher = more consumed. */
  readonly direction?: MeterDirection | undefined;
  readonly tone?: MeterTone | undefined;
  readonly variant?: MeterVariant | undefined;
  readonly lowZone?: number | undefined;
  readonly criticalZone?: number | undefined;
  readonly goodZone?: number | undefined;
  readonly first?: boolean | undefined;
  readonly last?: boolean | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly fillTestId?: string | undefined;
}

const TONE_STYLE: Readonly<Record<MeterTone, { readonly fill: string; readonly text: string; readonly needle: string }>> = {
  good: { fill: 'bg-status-success', text: 'text-foreground', needle: 'bg-foreground' },
  neutral: { fill: 'bg-status-running', text: 'text-foreground', needle: 'bg-foreground' },
  warning: { fill: 'bg-status-warning', text: 'text-status-warning', needle: 'bg-status-warning' },
  critical: { fill: 'bg-status-error', text: 'text-status-error', needle: 'bg-status-error' },
};
const ZONE_CLASS: Readonly<Record<'low' | 'critical' | 'good', string>> = {
  critical: 'bg-status-error',
  low: 'bg-status-warning',
  good: 'bg-status-success',
};

const RING_TRACK_MASK = 'radial-gradient(farthest-side, transparent calc(100% - 9px), currentColor calc(100% - 8.5px))';
const GAUGE_ZONE_MASK = 'radial-gradient(farthest-side, transparent calc(100% - 8px), currentColor calc(100% - 7.5px))';
const GAUGE_FILL_MASK =
  'radial-gradient(farthest-side, transparent calc(100% - 15px), currentColor calc(100% - 14.5px), currentColor calc(100% - 9.5px), transparent calc(100% - 9px))';

const clamp01 = (v: number): number => (Number.isFinite(v) ? Math.max(0, Math.min(1, v)) : 0);
const roundDeg = (deg: number): string => `${String(Math.round(deg * 100) / 100)}deg`;
const escapeRegex = (s: string): string => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

function maskLayerStyle(annulusMask: string, conicMask: string): CSSProperties {
  const combined = `${annulusMask}, ${conicMask}`;
  return { maskImage: combined, WebkitMaskImage: combined, maskComposite: 'intersect', WebkitMaskComposite: 'source-in' };
}

function conicSlice(fromDeg: number, startDeg: number, endDeg: number): string {
  const s = Math.max(0, Math.min(360, startDeg));
  const e = Math.max(s, Math.min(360, endDeg));
  if (e <= s) return `conic-gradient(from ${String(fromDeg)}deg, transparent 0deg 360deg)`;
  if (s === 0 && e === 360) return `conic-gradient(from ${String(fromDeg)}deg, currentColor 0deg 360deg)`;
  return `conic-gradient(from ${String(fromDeg)}deg, transparent 0deg ${roundDeg(s)}, currentColor ${roundDeg(s)} ${roundDeg(e)}, transparent ${roundDeg(e)} 360deg)`;
}

/** Splits a locale-formatted percentage so `meter-numeral` and `meter-unit` follow the language's `%` side. */
export function splitPercentParts(ratio: number, locale: string): readonly MeterPercentChunk[] {
  const clamped = clamp01(ratio);
  try {
    const parts = new Intl.NumberFormat(locale, { style: 'percent', maximumFractionDigits: 0 }).formatToParts(clamped);
    const chunks: MeterPercentChunk[] = [];
    let numeral = '';
    const flush = (): void => { if (numeral.length > 0) { chunks.push({ kind: 'numeral', text: numeral }); numeral = ''; } };
    for (const item of parts) {
      if (item.type === 'percentSign') { flush(); chunks.push({ kind: 'unit', text: item.value }); }
      else if (item.type === 'integer' || item.type === 'group' || item.type === 'decimal' || item.type === 'fraction' || item.type === 'minusSign') numeral += item.value;
      else if (item.type === 'literal' && item.value.trim().length > 0) { flush(); chunks.push({ kind: 'literal', text: item.value }); }
    }
    flush();
    if (chunks.length > 0) return chunks;
  } catch {
    // Fall back to standard percent formatting when Intl rejects a locale tag.
  }
  return [{ kind: 'numeral', text: String(Math.round(clamped * 100)) }, { kind: 'unit', text: '%' }];
}

function extractCaption(valueText: string | undefined, unitLabel: string | undefined, ratio: number | null, locale: string): string | null {
  if (unitLabel !== undefined) { const t = unitLabel.trim(); return t.length > 0 ? t : null; }
  const trimmed = valueText?.trim() ?? '';
  if (trimmed.length === 0) return null;
  if (ratio === null) return trimmed;
  const chunks = splitPercentParts(ratio, locale);
  const num = escapeRegex(chunks.find((c) => c.kind === 'numeral')?.text ?? String(Math.round(clamp01(ratio) * 100)));
  const unit = escapeRegex(chunks.find((c) => c.kind === 'unit')?.text ?? '%');
  const rest = trimmed.replace(new RegExp(`(?:${unit}\\s*${num}|${num}\\s*${unit})`, 'u'), '').trim();
  return rest.length > 0 ? rest : null;
}

const normalizeNotes = (note: string | readonly string[] | undefined): readonly string[] =>
  note === undefined ? [] : (typeof note === 'string' ? [note] : note).map((l) => l.trim()).filter((l) => l.length > 0);

/** Distinct geometric marker so low and critical zones are told by shape as well as color. */
function ZoneShapeMarker(props: { readonly critical: boolean }): ReactElement {
  return (
    <svg aria-hidden="true" data-meter-zone-shape={props.critical ? 'critical' : 'low'} viewBox="0 0 12 12" className={cn('size-3 shrink-0', props.critical ? 'text-status-error-glyph' : 'text-status-warning-glyph')} fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round">
      <polygon points={props.critical ? '4,1 8,1 11,4 11,8 8,11 4,11 1,8 1,4' : '6,1.25 11,10.25 1,10.25'} />
      <line x1="6" y1={props.critical ? '3.5' : '4.75'} x2="6" y2={props.critical ? '6.5' : '7.25'} />
      <circle cx="6" cy={props.critical ? '8.5' : '8.8'} r="0.6" fill="currentColor" stroke="none" />
    </svg>
  );
}

const polarPoint = (cx: number, cy: number, r: number, rad: number): { readonly x: number; readonly y: number } => ({
  x: Math.round((cx + r * Math.cos(rad)) * 100) / 100,
  y: Math.round((cy - r * Math.sin(rad)) * 100) / 100,
});

function gaugeRadialLine(f: number, r1: number, r2: number, strokeWidth: number, key: string): ReactElement {
  const rad = Math.PI * (1 - f);
  const a = polarPoint(100, 100, r1, rad);
  const b = polarPoint(100, 100, r2, rad);
  return <line key={key} x1={a.x} y1={a.y} x2={b.x} y2={b.y} stroke="currentColor" strokeWidth={strokeWidth} />;
}

interface ZoneSpan {
  readonly kind: 'critical' | 'low' | 'good';
  readonly start: number;
  readonly end: number;
}

function computeGaugeZones(direction: MeterDirection, lowZone: number, criticalZone: number, goodZone: number): readonly ZoneSpan[] {
  const spans: ZoneSpan[] = [];
  if (direction === 'remaining') {
    if (criticalZone > 0) spans.push({ kind: 'critical', start: 0, end: criticalZone });
    if (lowZone > criticalZone) spans.push({ kind: 'low', start: criticalZone, end: lowZone });
    if (goodZone < 1) spans.push({ kind: 'good', start: goodZone, end: 1 });
  } else {
    if (goodZone < 1) spans.push({ kind: 'good', start: 0, end: 1 - goodZone });
    if (lowZone > criticalZone) spans.push({ kind: 'low', start: 1 - lowZone, end: 1 - criticalZone });
    if (criticalZone > 0) spans.push({ kind: 'critical', start: 1 - criticalZone, end: 1 });
  }
  return spans;
}

function MeterNumeralReadout(props: {
  readonly ratio: number | null;
  readonly locale: string;
  readonly attention: boolean;
  readonly critical: boolean;
  readonly textClass: string;
  readonly numeralClassName: string;
  readonly unitClassName: string;
}): ReactElement {
  const { ratio, locale, attention, critical, textClass, numeralClassName, unitClassName } = props;
  const state = { attention, critical } as const;
  if (ratio === null) {
    return <span {...part('meter-numeral', { state })} className={cn('tabular-nums text-muted-foreground', numeralClassName)}>—</span>;
  }
  return (
    <span className={cn('inline-flex items-baseline gap-0.5 tabular-nums', textClass)}>
      {splitPercentParts(ratio, locale).map((chunk, idx) =>
        chunk.kind === 'unit' ? (
          <span key={`u-${String(idx)}`} {...part('meter-unit', { state })} className={cn('tabular-nums', unitClassName)}>{chunk.text}</span>
        ) : chunk.kind === 'numeral' ? (
          <span key={`n-${String(idx)}`} {...part('meter-numeral', { state })} className={cn('tabular-nums', numeralClassName)}>{chunk.text}</span>
        ) : (
          <span key={`l-${String(idx)}`} className="tabular-nums">{chunk.text}</span>
        ),
      )}
    </span>
  );
}

/** Quota and capacity meter switching across `bar`, `gauge`, `ring`, and `numeral` via `meter.quota`. */
export function Meter(props: MeterProps): ReactElement {
  const {
    value, min = 0, max = 100, label, ariaLabel, valueText, unitLabel, note,
    direction = 'remaining', tone: toneProp, variant: variantProp,
    lowZone: lowZoneProp, criticalZone: criticalZoneProp, goodZone: goodZoneProp,
    first, last, className, testId, fillTestId,
  } = props;

  const { locale } = useI18n();
  const slotVariant = useThemeSlot('meter.quota');
  const slotLowZone = useThemeSlot('meter.low-zone');
  const slotCriticalZone = useThemeSlot('meter.critical-zone');
  const slotGoodZone = useThemeSlot('meter.good-zone');
  const variant: MeterVariant = variantProp ?? slotVariant;
  const effectiveLow = clamp01(lowZoneProp ?? slotLowZone);
  const effectiveCritical = Math.min(effectiveLow, clamp01(criticalZoneProp ?? slotCriticalZone));
  const effectiveGood = Math.max(effectiveLow, clamp01(goodZoneProp ?? slotGoodZone));

  const span = max - min > 0 ? max - min : 100;
  const hasValue = value !== null && Number.isFinite(value);
  const clamped = hasValue ? Math.max(min, Math.min(max, value)) : null;
  const ratio = clamped !== null ? clamp01((clamped - min) / span) : null;
  const shareLeft = ratio !== null ? (direction === 'used' ? 1 - ratio : ratio) : null;

  const inCriticalZone = hasValue && ((effectiveCritical > 0 && shareLeft !== null && shareLeft <= effectiveCritical) || toneProp === 'critical');
  const inLowZone = hasValue && (inCriticalZone || (shareLeft !== null && shareLeft < effectiveLow) || toneProp === 'warning');
  const resolvedTone: MeterTone = !hasValue ? 'neutral' : toneProp ?? (inCriticalZone ? 'critical' : inLowZone ? 'warning' : 'good');

  const toneStyle = TONE_STYLE[resolvedTone];
  const textClass = hasValue ? toneStyle.text : 'text-muted-foreground';
  const resolvedValueText = valueText ?? (ratio !== null ? splitPercentParts(ratio, locale).map((c) => c.text).join('') : '—');
  const caption = extractCaption(valueText, unitLabel, ratio, locale);
  const notes = normalizeNotes(note);
  const percent = ratio !== null ? Math.round(ratio * 1000) / 10 : 0;
  const lowBoundaryPercent = direction === 'used' ? Math.round((1 - effectiveLow) * 1000) / 10 : Math.round(effectiveLow * 1000) / 10;

  const rootProps = {
    ...part('meter', { variant, state: { first: first === true, last: last === true, attention: inLowZone, critical: inCriticalZone } }),
    role: 'meter' as const,
    'aria-label': ariaLabel ?? label,
    'aria-valuemin': min,
    'aria-valuemax': max,
    ...(clamped !== null ? { 'aria-valuenow': clamped } : {}),
    'aria-valuetext': resolvedValueText,
    ...(testId !== undefined ? { 'data-testid': testId } : {}),
  };
  const fillPart = part('meter-fill', { variant, state: { attention: inLowZone, critical: inCriticalZone } });
  const renderNotes = (): readonly ReactElement[] =>
    notes.map((line) => (
      <p key={line} {...part('meter-note')} className="text-xs tabular-nums text-muted-foreground">{line}</p>
    ));

  if (variant === 'ring') {
    const lowStart = direction === 'used' ? 1 - effectiveLow : 0;
    const lowEnd = direction === 'used' ? 1 : effectiveLow;
    const tickRad = Math.PI / 2 - (direction === 'used' ? 1 - effectiveLow : effectiveLow) * Math.PI * 2;
    const tickIn = polarPoint(58, 58, 45, tickRad);
    const tickOut = polarPoint(58, 58, 57, tickRad);
    const arcR = 53.5;
    const delta = Math.max(0, lowEnd - lowStart);
    const aStart = polarPoint(58, 58, arcR, Math.PI / 2 - lowStart * Math.PI * 2);
    const aEnd = polarPoint(58, 58, arcR, Math.PI / 2 - lowEnd * Math.PI * 2);
    const lowArcPath = delta > 0 && delta < 1
      ? `M ${String(aStart.x)} ${String(aStart.y)} A ${String(arcR)} ${String(arcR)} 0 ${delta > 0.5 ? '1' : '0'} 1 ${String(aEnd.x)} ${String(aEnd.y)}`
      : null;

    return (
      <div {...rootProps} className={cn('flex flex-col items-center gap-2 text-center', className)}>
        <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
          <span>{label}</span>
          {inLowZone ? <ZoneShapeMarker critical={inCriticalZone} /> : null}
        </div>
        <div className="relative size-[116px] shrink-0">
          <div aria-hidden="true" className="absolute inset-0 rounded-full bg-muted-foreground/15" style={{ maskImage: RING_TRACK_MASK, WebkitMaskImage: RING_TRACK_MASK }} />
          {hasValue ? (
            <div {...fillPart} {...(fillTestId !== undefined ? { 'data-testid': fillTestId } : {})} className={cn('absolute inset-0 rounded-full transition-opacity duration-200', toneStyle.fill)} style={maskLayerStyle(RING_TRACK_MASK, conicSlice(0, 0, (ratio ?? 0) * 360))} />
          ) : null}
          {effectiveLow > 0 ? (
            <svg aria-hidden="true" data-meter-zone-arc="low" viewBox="0 0 116 116" className="pointer-events-none absolute inset-0 size-full text-muted-foreground/60" fill="none">
              {lowArcPath !== null ? <path d={lowArcPath} stroke="currentColor" strokeWidth="2" strokeDasharray="2 3" className={inCriticalZone ? 'text-status-error-glyph' : inLowZone ? 'text-status-warning-glyph' : 'text-muted-foreground/50'} /> : null}
              <line x1={tickIn.x} y1={tickIn.y} x2={tickOut.x} y2={tickOut.y} stroke="currentColor" strokeWidth="2" strokeLinecap="round" className={inCriticalZone ? 'text-status-error-glyph' : 'text-status-warning-glyph'} />
            </svg>
          ) : null}
          <div className="absolute inset-0 flex flex-col items-center justify-center px-3">
            <MeterNumeralReadout ratio={ratio} locale={locale} attention={inLowZone} critical={inCriticalZone} textClass={textClass} numeralClassName="text-2xl font-semibold leading-none tracking-tight" unitClassName="text-sm font-medium leading-none" />
            {caption !== null ? <span className="mt-1 max-w-full truncate text-3xs text-muted-foreground">{caption}</span> : null}
          </div>
        </div>
        {notes.length > 0 ? <div className="flex flex-col gap-0.5">{renderNotes()}</div> : null}
      </div>
    );
  }

  if (variant === 'gauge') {
    const zones = computeGaugeZones(direction, effectiveLow, effectiveCritical, effectiveGood);
    const needleDeg = ratio !== null ? -90 + ratio * 180 : -90;
    const needlePart = part('meter-needle', { state: { attention: inLowZone, critical: inCriticalZone } });
    const bRad = Math.PI * (1 - (direction === 'used' ? 1 - effectiveLow : effectiveLow));
    const bTip = polarPoint(100, 100, 74, bRad);
    const bA = polarPoint(100, 100, 82, bRad - 0.045);
    const bB = polarPoint(100, 100, 82, bRad + 0.045);
    const hatches: number[] = [];
    for (let f = (direction === 'used' ? 1 - effectiveLow : 0) + 0.025; f < (direction === 'used' ? 1 : effectiveLow); f += 0.04) hatches.push(f);

    return (
      <div {...rootProps} className={cn('flex flex-col gap-2', className)}>
        <div className="flex items-baseline justify-between gap-2 text-xs">
          <span className="text-muted-foreground">{label}</span>
          <span className="inline-flex items-center gap-1">
            {inLowZone ? <ZoneShapeMarker critical={inCriticalZone} /> : null}
            <MeterNumeralReadout ratio={ratio} locale={locale} attention={inLowZone} critical={inCriticalZone} textClass={textClass} numeralClassName="text-base font-semibold leading-none" unitClassName="text-xs font-medium leading-none" />
            {caption !== null ? <span className="text-2xs text-muted-foreground">{caption}</span> : null}
          </span>
        </div>
        <div className="relative mx-auto h-[112px] w-[200px] shrink-0 overflow-hidden">
          <div className="absolute top-2 left-2 size-[184px]">
            <div aria-hidden="true" className="absolute inset-0 rounded-full bg-muted-foreground/15" style={maskLayerStyle(GAUGE_ZONE_MASK, conicSlice(-90, 0, 180))} />
            {zones.map((z) => (
              <div key={z.kind} {...part('meter-zone', { kind: z.kind })} aria-hidden="true" className={cn('absolute inset-0 rounded-full', ZONE_CLASS[z.kind])} style={maskLayerStyle(GAUGE_ZONE_MASK, conicSlice(-90, z.start * 180, z.end * 180))} />
            ))}
            {hasValue ? (
              <div {...fillPart} {...(fillTestId !== undefined ? { 'data-testid': fillTestId } : {})} aria-hidden="true" className={cn('absolute inset-0 rounded-full', toneStyle.fill)} style={maskLayerStyle(GAUGE_FILL_MASK, conicSlice(-90, 0, (ratio ?? 0) * 180))} />
            ) : null}
          </div>
          <svg {...part('meter-scale')} aria-hidden="true" viewBox="0 0 200 112" className="pointer-events-none absolute inset-0 size-full text-muted-foreground" fill="none">
            {[0.1, 0.2, 0.3, 0.4, 0.6, 0.7, 0.8, 0.9].map((f) => gaugeRadialLine(f, 70, 75, 1, `m-${String(f)}`))}
            {[0, 0.25, 0.5, 0.75, 1].map((f) => gaugeRadialLine(f, 66, 75, 1.75, `M-${String(f)}`))}
            {hatches.map((f, idx) => gaugeRadialLine(f, 84, 92, 1.25, `h-${String(idx)}`))}
            {effectiveLow > 0 ? <polygon data-meter-zone-notch="low" points={`${String(bTip.x)},${String(bTip.y)} ${String(bA.x)},${String(bA.y)} ${String(bB.x)},${String(bB.y)}`} fill="currentColor" /> : null}
            <text x="48" y="102" textAnchor="middle" fontSize="10" fill="currentColor" className="tabular-nums">{String(min)}</text>
            <text x="100" y="48" textAnchor="middle" fontSize="10" fill="currentColor" className="tabular-nums">{String(Math.round((min + max) / 2))}</text>
            <text x="150" y="102" textAnchor="middle" fontSize="10" fill="currentColor" className="tabular-nums">{String(max)}</text>
          </svg>
          <span {...needlePart} aria-hidden="true" className={cn('pointer-events-none absolute left-[100px] bottom-[12px] h-[72px] w-[3px] origin-bottom rounded-t-full transition-transform duration-300', toneStyle.needle, !hasValue && 'opacity-35')} style={{ transform: `translateX(-50%) rotate(${roundDeg(needleDeg)})` }} />
          <span {...needlePart} aria-hidden="true" className={cn('pointer-events-none absolute left-[100px] top-[100px] size-3 -translate-x-1/2 -translate-y-1/2 rounded-full', toneStyle.needle)} />
        </div>
        {notes.length > 0 ? <div className="flex flex-col gap-0.5">{renderNotes()}</div> : null}
      </div>
    );
  }

  const showTrackNotch = (variant === 'numeral' || inLowZone) && effectiveLow > 0 && effectiveLow < 1;
  const barTrack = (
    <div className="relative h-1.5 w-full overflow-hidden rounded-full bg-muted-foreground/15">
      {hasValue ? <div {...fillPart} {...(fillTestId !== undefined ? { 'data-testid': fillTestId } : {})} className={cn('h-full rounded-full transition-[width] duration-200', toneStyle.fill)} style={{ width: `${String(percent)}%` }} /> : null}
      {showTrackNotch ? <span aria-hidden="true" data-meter-zone-notch="low" className="pointer-events-none absolute inset-y-0 w-0.5 bg-foreground/45" style={{ left: `${String(lowBoundaryPercent)}%` }} /> : null}
    </div>
  );

  if (variant === 'numeral') {
    return (
      <div {...rootProps} className={cn('flex flex-col gap-1.5', className)}>
        <div className="flex items-center justify-between gap-2 text-xs text-muted-foreground">
          <span>{label}</span>
          {inLowZone ? <ZoneShapeMarker critical={inCriticalZone} /> : null}
        </div>
        <div className="flex flex-wrap items-baseline gap-2">
          <MeterNumeralReadout ratio={ratio} locale={locale} attention={inLowZone} critical={inCriticalZone} textClass={textClass} numeralClassName="text-3xl font-semibold leading-none tracking-tight" unitClassName="text-lg font-medium leading-none" />
          {caption !== null ? <span className="text-xs text-muted-foreground">{caption}</span> : null}
        </div>
        {barTrack}
        {renderNotes()}
      </div>
    );
  }

  return (
    <div {...rootProps} className={cn('flex flex-col gap-1.5', className)}>
      <div className="flex flex-wrap items-baseline justify-between gap-2 text-xs">
        <span className="text-muted-foreground">{label}</span>
        <span className="inline-flex items-center gap-1">
          {inLowZone ? <ZoneShapeMarker critical={inCriticalZone} /> : null}
          <span className={cn('font-medium tabular-nums', textClass)}>{resolvedValueText}</span>
        </span>
      </div>
      {barTrack}
      {renderNotes()}
    </div>
  );
}
