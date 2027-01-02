import { useContext, useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import {
  PlanWindowsContext,
  keepShareReadings,
  paceNote,
  planMeterView,
  tightestWindow,
  windowNotes,
  windowShare,
  windowTone,
} from '@prometheon/contracts';
import type { MeterTone, PlanText, PlanWindowState, ShareReading } from '@prometheon/contracts';
import {
  useAgentRosterStore,
  useNavigationStore,
  usePlanMeterStore,
  useSessionStore,
} from '@prometheon/domain';
import type { PlanMeterClient } from '@prometheon/domain';
import {
  Button,
  Icon,
  Popover,
  PopoverContent,
  PopoverTrigger,
  useI18n,
} from '@prometheon/ui';
import { TONE_FILL } from '../../plans/planToneFill';

interface QuotaPillSpec {
  readonly harnessId: string;
  readonly slug: 'claude' | 'antigravity' | 'codex';
  readonly label: string;
}

const QUOTA_PILLS: readonly QuotaPillSpec[] = [
  { harnessId: 'ClaudeCode', slug: 'claude', label: 'Claude' },
  { harnessId: 'Antigravity', slug: 'antigravity', label: 'Antigravity' },
  { harnessId: 'Codex', slug: 'codex', label: 'Codex' },
];

const DOT_TONE: Readonly<Record<MeterTone, string>> = {
  calm: 'bg-status-success',
  amber: 'bg-status-warning',
  red: 'bg-status-error',
  none: 'bg-status-idle',
};

export interface ContextBarQuotaStripProps {
  readonly client: PlanMeterClient | null;
}

/**
 * Informative upper-bar quota strip for Claude, Antigravity, and Codex.
 * Reads live windows from `usePlanMeterStore` (updated via `GET /api/plans` and WS `PlansChanged`)
 * and opens a portaled detail popover with reset times, Refresh (`POST /api/plans/refresh`), and Open Plans.
 * The popover also says when a window would be full at the last hour's pace, from the readings
 * this strip saw in that hour (kept in memory only).
 */
export function ContextBarQuotaStrip(props: ContextBarQuotaStripProps): ReactElement {
  const { client } = props;
  const { t } = useI18n();
  const stream = useSessionStore((s) => s.eventStreamClient);
  const overview = usePlanMeterStore((s) => s.overview);
  const refreshing = usePlanMeterStore((s) => s.refreshing);
  const provided = useContext(PlanWindowsContext);
  const harnesses = useAgentRosterStore((s) => s.harnesses);
  const [drawnAt] = useState<number>(() => Date.now());
  const [openSlug, setOpenSlug] = useState<QuotaPillSpec['slug'] | null>(null);
  // The last hour's readings, in memory only, for the pace line: the overview holds only the latest.
  const [kept, setKept] = useState<readonly ShareReading[]>(
    () => keepShareReadings([], usePlanMeterStore.getState().overview?.windows ?? [], Date.now()),
  );
  useEffect(() => usePlanMeterStore.subscribe((state, previous) => {
    const next = state.overview;
    if (next === null || next === previous.overview) return;
    setKept((prev) => keepShareReadings(prev, next.windows, Date.now()));
  }), []);

  useEffect(
    () => (client === null ? undefined : usePlanMeterStore.getState().watch(client, stream)),
    [client, stream],
  );

  const view = provided ?? (overview === null ? null : planMeterView(overview, drawnAt));
  const say: PlanText = (code, params) => t(`plans.text.${code}`, params);

  const handleRefresh = (): void => {
    if (client === null || refreshing) return;
    void usePlanMeterStore.getState().refreshPlans(client);
  };

  const handleOpenPlans = (): void => {
    setOpenSlug(null);
    useNavigationStore.getState().setActivePage('plans');
  };

  return (
    <div
      data-testid="context-bar-quota-strip"
      role="group"
      aria-label={t('plans.quotaStrip.label')}
      className="flex shrink-0 items-center gap-1"
    >
      {QUOTA_PILLS.map((pill) => {
        const harnessOverview = harnesses.find((h) => h.descriptor.harness_id === pill.harnessId);
        const displayName = harnessOverview?.descriptor.display_name.trim() || pill.label;
        const harnessWindows: readonly PlanWindowState[] =
          view?.windows.filter((w) => w.harness_id === pill.harnessId) ?? [];
        const tightest =
          view === null ? null : tightestWindow(view.windows, pill.harnessId);
        const rawShare = tightest === null ? null : windowShare(tightest);
        const atLimit = view?.atLimit.includes(pill.harnessId) ?? false;
        const percent = rawShare !== null ? Math.round(rawShare) : atLimit ? 100 : null;
        const remaining = percent !== null ? Math.max(0, 100 - percent) : null;
        const tone: MeterTone = atLimit
          ? 'red'
          : tightest !== null
            ? windowTone(tightest)
            : 'none';
        const notInstalled =
          harnessOverview !== undefined &&
          !harnessOverview.detection.installed &&
          harnessWindows.length === 0;

        const ariaDetail =
          percent !== null && remaining !== null
            ? `${pill.label}: ${t('plans.used', { percent })} (${t('plans.quotaStrip.remaining', { percent: remaining })})`
            : notInstalled
              ? `${pill.label}: ${t('harnessScreen.notInstalled')}`
              : `${pill.label}: ${t('plans.quotaStrip.noReading')}`;

        return (
          <Popover
            key={pill.slug}
            open={openSlug === pill.slug}
            onOpenChange={(next): void => {
              setOpenSlug(next ? pill.slug : null);
            }}
            className="shrink-0"
          >
            <PopoverTrigger
              variant="ghost"
              testId={`quota-pill-${pill.slug}`}
              ariaLabel={ariaDetail}
              title={ariaDetail}
              className="h-7 shrink-0 gap-1.5 px-2 text-2xs font-medium text-sidebar-foreground"
            >
              <span
                aria-hidden="true"
                data-tone={tone}
                className={`size-1.5 shrink-0 rounded-full ${DOT_TONE[tone]}`}
              />
              <span className="truncate">{pill.label}</span>
              <span
                data-testid={`quota-pill-value-${pill.slug}`}
                className={
                  percent !== null
                    ? 'font-mono tabular-nums text-foreground'
                    : 'font-mono tabular-nums text-muted-foreground'
                }
              >
                {percent !== null ? `${String(percent)}%` : '—'}
              </span>
            </PopoverTrigger>
            <PopoverContent
              align="end"
              testId={`quota-popover-${pill.slug}`}
              className="w-72 space-y-3 p-3"
            >
              <div className="flex items-center justify-between gap-2">
                <div className="flex min-w-0 items-center gap-2">
                  <span
                    aria-hidden="true"
                    className={`size-2 shrink-0 rounded-full ${DOT_TONE[tone]}`}
                  />
                  <span className="truncate text-xs font-semibold text-popover-foreground">
                    {displayName}
                  </span>
                </div>
                {client !== null ? (
                  <Button
                    type="button"
                    variant="ghost"
                    size="xs"
                    disabled={refreshing}
                    testId="quota-popover-refresh"
                    onClick={handleRefresh}
                  >
                    <Icon
                      name="refresh-cw"
                      className={refreshing ? 'size-3 animate-spin' : 'size-3'}
                      aria-hidden="true"
                    />
                    <span>
                      {t(refreshing ? 'plans.quotaStrip.refreshing' : 'plans.quotaStrip.refresh')}
                    </span>
                  </Button>
                ) : null}
              </div>

              {harnessWindows.length > 0 && view !== null ? (
                <ul className="space-y-2.5">
                  {harnessWindows.map((w) => {
                    const share = windowShare(w);
                    const pct = share !== null ? Math.round(share) : null;
                    const left = pct !== null ? Math.max(0, 100 - pct) : null;
                    const wTone = windowTone(w);
                    const notes = windowNotes(w, view.nowUtcMs, say);
                    const pace = paceNote(kept, w, view.nowUtcMs, say);
                    return (
                      <li key={w.sample.window_key} className="space-y-1">
                        <div className="flex items-baseline justify-between gap-2 text-2xs">
                          <span className="truncate font-medium text-popover-foreground">
                            {w.sample.label}
                          </span>
                          <span className="shrink-0 font-mono tabular-nums text-muted-foreground">
                            {pct !== null && left !== null
                              ? `${t('plans.used', { percent: pct })} · ${t('plans.quotaStrip.remaining', { percent: left })}`
                              : t('plans.text.notReported')}
                          </span>
                        </div>
                        <span className="block h-1.5 w-full overflow-hidden rounded-full bg-muted-foreground/15">
                          <span
                            className={`block h-full rounded-full ${TONE_FILL[wTone]}`}
                            style={{ width: `${String(pct ?? 0)}%` }}
                          />
                        </span>
                        {notes.length > 0 ? (
                          <p className="text-3xs text-muted-foreground">{notes.join(' · ')}</p>
                        ) : null}
                        {pace !== null ? (
                          <p
                            data-testid={`quota-pace-${pill.slug}-${w.sample.window_key}`}
                            className="text-3xs tabular-nums text-muted-foreground"
                          >
                            {pace}
                          </p>
                        ) : null}
                      </li>
                    );
                  })}
                </ul>
              ) : (
                <p className="text-xs text-muted-foreground">
                  {t(notInstalled ? 'harnessScreen.notInstalled' : 'plans.quotaStrip.noReading')}
                </p>
              )}

              <div className="border-t border-border pt-2">
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  testId="quota-popover-open-plans"
                  className="w-full justify-between"
                  onClick={handleOpenPlans}
                >
                  <span>{t('plans.quotaStrip.openPlans')}</span>
                  <Icon name="arrow-right" className="size-3.5" aria-hidden="true" />
                </Button>
              </div>
            </PopoverContent>
          </Popover>
        );
      })}
    </div>
  );
}
