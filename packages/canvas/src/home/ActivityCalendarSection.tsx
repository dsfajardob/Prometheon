import { useEffect, useRef, useState } from 'react';
import type { KeyboardEvent, ReactElement } from 'react';
import type { ActivityCalendarResponse, ActivityDay, ActivityDayDetail, ActivityMetric, SessionId } from '@prometheon/contracts';
import type { Spec003ApiClient } from '@prometheon/domain';
import { Button, SectionHeading } from '@prometheon/ui';

export type ActivityCalendarClient = Pick<Spec003ApiClient, 'getActivityCalendar' | 'getActivityDay'>;

export interface ActivityCalendarSectionProps {
  readonly client: ActivityCalendarClient;
  readonly months?: number | undefined;
  /** Minutes east of UTC of the days shown; the browser's own by default. */
  readonly offsetMinutes?: number | undefined;
  readonly onOpenSession?: ((sessionId: SessionId) => void) | undefined;
}

const METRICS: readonly { readonly id: ActivityMetric; readonly label: string }[] = [
  { id: 'sessions', label: 'Sessions' },
  { id: 'delivered_cards', label: 'Delivered cards' },
  { id: 'tokens', label: 'Tokens' },
  { id: 'plan_share', label: 'Plan share' },
];

/** Shading by level: the theme's primary at rising strength, nothing at 0. */
const LEVEL_CLASS: readonly string[] = ['bg-muted', 'bg-primary/20', 'bg-primary/45', 'bg-primary/70', 'bg-primary'];
const WEEKDAYS: readonly string[] = ['Mon', '', 'Wed', '', 'Fri', '', ''];
const MONTHS: readonly string[] = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

function level(day: ActivityDay, metric: ActivityMetric): number {
  switch (metric) {
    case 'sessions':
      return day.levels.sessions;
    case 'delivered_cards':
      return day.levels.delivered_cards;
    case 'tokens':
      return day.levels.tokens;
    case 'plan_share':
      return day.levels.plan_share;
    default:
      return metric satisfies never;
  }
}

function compact(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}k`;
  return String(n);
}

function share(day: ActivityDay): string {
  return day.plan_share_used == null ? 'not reported' : `${String(Math.round(day.plan_share_used * 100))}%`;
}

/** What a day's square says for a metric, as words. */
export function describeDay(day: ActivityDay, metric: ActivityMetric): string {
  switch (metric) {
    case 'sessions':
      return `${day.day_iso}: ${String(day.sessions)} ${day.sessions === 1 ? 'session' : 'sessions'}`;
    case 'delivered_cards':
      return `${day.day_iso}: ${String(day.delivered_cards)} delivered ${day.delivered_cards === 1 ? 'card' : 'cards'}`;
    case 'tokens':
      return `${day.day_iso}: ${compact(day.tokens)} tokens`;
    case 'plan_share':
      return `${day.day_iso}: plan share ${share(day)}`;
    default:
      return metric satisfies never;
  }
}

function monthLabel(iso: string): string {
  return MONTHS[Number(iso.slice(5, 7)) - 1] ?? '';
}

function useCalendar(client: ActivityCalendarClient, months: number, offset: number): ActivityCalendarResponse | null {
  const load = client.getActivityCalendar;
  const [calendar, setCalendar] = useState<ActivityCalendarResponse | null>(null);
  useEffect(() => {
    if (load === undefined) return undefined;
    let live = true;
    load(months, offset).then((next) => { if (live) setCalendar(next); }, () => { /* No calendar rather than a wrong one. */ });
    return (): void => { live = false; };
  }, [load, months, offset]);
  return calendar;
}

/** Home's activity calendar: one square per day of the last months, shaded by the metric chosen. */
export function ActivityCalendarSection(props: ActivityCalendarSectionProps): ReactElement | null {
  const months = props.months ?? 6;
  const [localOffset] = useState(() => -new Date().getTimezoneOffset());
  const offset = props.offsetMinutes ?? localOffset;
  const calendar = useCalendar(props.client, months, offset);
  const [metric, setMetric] = useState<ActivityMetric>('sessions');
  const [focus, setFocus] = useState<number | null>(null);
  const [selected, setSelected] = useState<ActivityDayDetail | null>(null);
  const [showTable, setShowTable] = useState(false);
  const cells = useRef(new Map<number, HTMLButtonElement>());
  const days = calendar?.days ?? [];
  const lastInRange = days.findLastIndex((d) => d.in_range);
  const current = focus ?? lastInRange;
  const loadDay = props.client.getActivityDay;

  if (calendar === null) return null;

  const open = (index: number): void => {
    const day = days[index];
    if (day === undefined || !day.in_range || loadDay === undefined) return;
    setFocus(index);
    loadDay(day.day_iso, offset).then(setSelected, () => { setSelected(null); });
  };
  const move = (index: number): void => {
    if (days[index]?.in_range !== true) return;
    setFocus(index);
    cells.current.get(index)?.focus();
  };
  const onKey = (event: KeyboardEvent<HTMLButtonElement>, index: number): void => {
    const step: Record<string, number> = { ArrowUp: -1, ArrowDown: 1, ArrowLeft: -7, ArrowRight: 7 };
    const by = step[event.key];
    if (by !== undefined) {
      event.preventDefault();
      move(index + by);
    } else if (event.key === 'Enter' || event.key === ' ') {
      event.preventDefault();
      open(index);
    }
  };
  const weeks = Math.ceil(days.length / 7);
  const busyDays = days.filter((d) => d.in_range && (d.sessions > 0 || d.delivered_cards > 0 || d.tokens > 0 || d.plan_share_used != null));

  return (
    <section data-testid="activity-calendar" className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <SectionHeading title="Activity" />
        <div role="group" aria-label="Shade days by" className="flex gap-1">
          {METRICS.map((m) => (
            <Button key={m.id} type="button" variant="ghost" size="sm" testId={`activity-metric-${m.id}`} ariaPressed={metric === m.id} onClick={() => { setMetric(m.id); }}>
              {m.label}
            </Button>
          ))}
        </div>
      </div>
      <div className="overflow-x-auto">
        <div className="inline-grid gap-[3px]" style={{ gridTemplateColumns: `2rem repeat(${String(weeks)}, 0.75rem)`, gridTemplateRows: `1rem repeat(7, 0.75rem)` }}>
          <span />
          {Array.from({ length: weeks }, (_, w) => {
            const first = days.slice(w * 7, w * 7 + 7).find((d) => d.in_range && d.day_iso.endsWith('-01'));
            return <span key={`m${String(w)}`} className="text-[10px] leading-none text-muted-foreground">{first === undefined ? '' : monthLabel(first.day_iso)}</span>;
          })}
          {WEEKDAYS.map((label, row) => (
            <span key={`w${String(row)}`} className="text-[10px] leading-3 text-muted-foreground" style={{ gridColumn: 1, gridRow: row + 2 }}>{label}</span>
          ))}
          {days.map((day, i) => (
            <button
              key={day.day_iso}
              type="button"
              ref={(el) => { if (el === null) cells.current.delete(i); else cells.current.set(i, el); }}
              data-testid={`activity-day-${day.day_iso}`}
              data-level={level(day, metric)}
              aria-label={describeDay(day, metric)}
              aria-pressed={selected?.day.day_iso === day.day_iso}
              disabled={!day.in_range}
              tabIndex={i === current ? 0 : -1}
              onClick={() => { open(i); }}
              onKeyDown={(e) => { onKey(e, i); }}
              style={{ gridColumn: Math.floor(i / 7) + 2, gridRow: (i % 7) + 2 }}
              className={`size-3 rounded-[3px] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring ${day.in_range ? LEVEL_CLASS[level(day, metric)] ?? 'bg-muted' : 'invisible'}`}
            />
          ))}
        </div>
      </div>
      {selected !== null ? (
        <div data-testid="activity-day-list" className="rounded-lg border border-border bg-card p-3">
          <p className="text-xs font-medium text-foreground tabular-nums">{describeDay(selected.day, metric)}</p>
          {selected.sessions.length === 0 ? (
            <p className="mt-1 text-xs text-muted-foreground">Nothing happened that day.</p>
          ) : (
            <ul className="mt-2 space-y-1">
              {selected.sessions.map((s) => (
                <li key={s.session_id} data-testid={`activity-day-session-${s.session_id}`} className="flex items-center justify-between gap-3 text-xs">
                  <button type="button" className="truncate text-left text-foreground hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring" onClick={() => { props.onOpenSession?.(s.session_id); }}>
                    {s.title} <span className="text-muted-foreground">· {s.project_name}</span>
                  </button>
                  <span className="shrink-0 text-muted-foreground tabular-nums">
                    {s.started ? 'started' : 'continued'} · {String(s.delivered_cards)} delivered · {compact(s.tokens)} tokens
                  </span>
                </li>
              ))}
            </ul>
          )}
        </div>
      ) : null}
      <Button type="button" variant="ghost" size="sm" testId="activity-table-toggle" onClick={() => { setShowTable((v) => !v); }}>
        {showTable ? 'Hide the table' : 'Show as a table'}
      </Button>
      {showTable ? (
        <table data-testid="activity-table" className="w-full text-xs tabular-nums">
          <thead className="text-muted-foreground">
            <tr>
              <th scope="col" className="py-1 text-left font-normal">Day</th>
              <th scope="col" className="py-1 text-right font-normal">Sessions</th>
              <th scope="col" className="py-1 text-right font-normal">Delivered cards</th>
              <th scope="col" className="py-1 text-right font-normal">Tokens</th>
              <th scope="col" className="py-1 text-right font-normal">Plan share</th>
            </tr>
          </thead>
          <tbody>
            {busyDays.length === 0 ? (
              <tr><td colSpan={5} className="py-1 text-muted-foreground">No activity in these months.</td></tr>
            ) : busyDays.map((d) => (
              <tr key={d.day_iso} data-testid={`activity-row-${d.day_iso}`} className="border-t border-border">
                <th scope="row" className="py-1 text-left font-normal text-foreground">{d.day_iso}</th>
                <td className="py-1 text-right">{String(d.sessions)}</td>
                <td className="py-1 text-right">{String(d.delivered_cards)}</td>
                <td className="py-1 text-right">{String(d.tokens)}</td>
                <td className="py-1 text-right">{share(d)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
    </section>
  );
}
