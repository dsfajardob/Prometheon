import { useContext, useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { LoginState, PlanCliFacts, PlanMeterThresholds, PlanWindowState, ProviderLimitEvent } from '@prometheon/contracts';
import { PlanWindowsContext, liveWindow, windowNotes, windowShare, windowTone } from '@prometheon/contracts';
import type { MeterTone, PlanText } from '@prometheon/contracts';
import { thresholdsError, usePlanMeterStore, useAgentRosterStore } from '@prometheon/domain';
import type { PlanMeterClient, WorkerApiClient } from '@prometheon/domain';
import { Badge, Button, Input, PageContainer, PageHeader, SectionHeading, formatDateTime, formatNumber, translate, useI18n } from '@prometheon/ui';
import type { Locale } from '@prometheon/ui';
import PlansPricesSection from '../settings/PlansPricesSection';
import { SettingsClientsContext } from '../settings/SettingsPage';

export const TONE_FILL: Readonly<Record<MeterTone, string>> = {
  calm: 'bg-status-success',
  amber: 'bg-status-warning',
  red: 'bg-status-error',
  none: 'bg-muted-foreground/30',
};

const TONE_TEXT: Readonly<Record<MeterTone, string>> = {
  calm: 'text-foreground',
  amber: 'text-status-warning',
  red: 'text-status-error',
  none: 'text-muted-foreground',
};

const LOGIN_KEYS = { signed_in: 'plans.login.signedIn', signed_out: 'plans.login.signedOut', unknown: 'plans.login.unknown' } as const satisfies Record<LoginState, string>;

type Counted = 'session' | 'agent' | 'token' | 'project';
const count = (locale: Locale, n: number, noun: Counted): string =>
  translate(locale, n === 1 ? `plans.count.${noun}.one` : `plans.count.${noun}.other`, { n: formatNumber(n, locale) });
const when = (ms: number, locale: Locale): string => formatDateTime(ms, locale);

function WindowRow(props: { readonly window: PlanWindowState; readonly nowUtcMs: number }): ReactElement {
  const { window: w, nowUtcMs } = props;
  const { t } = useI18n();
  const say: PlanText = (code, params) => t(`plans.text.${code}`, params);
  const share = windowShare(w);
  const tone = windowTone(w);
  const shown = share === null ? say('notReported', {}) : t('plans.used', { percent: Math.round(share) });
  const key = `${w.harness_id}-${w.sample.window_key}`;
  return (
    <li data-testid={`plan-window-${key}`} className="flex flex-col gap-1.5">
      <div className="flex items-baseline justify-between gap-2 text-xs">
        <span className="text-muted-foreground">{w.sample.label}</span>
        <span className={`font-medium tabular-nums ${TONE_TEXT[tone]}`}>{shown}</span>
      </div>
      <div
        role="meter" aria-label={t('plans.window', { label: w.sample.label })} aria-valuemin={0} aria-valuemax={100}
        {...(share === null ? {} : { 'aria-valuenow': share })} aria-valuetext={shown}
        className="h-1.5 w-full overflow-hidden rounded-full bg-muted-foreground/15"
      >
        {share === null ? null : (
          <div className={`h-full rounded-full transition-[width] duration-200 ${TONE_FILL[tone]}`} style={{ width: `${String(share)}%` }} />
        )}
      </div>
      {windowNotes(w, nowUtcMs, say).map((note) => (
        <p key={note} className="text-xs tabular-nums text-muted-foreground">{note}</p>
      ))}
    </li>
  );
}

function CliPlan(props: {
  readonly facts: PlanCliFacts;
  readonly name: string;
  readonly windows: readonly PlanWindowState[];
  readonly nowUtcMs: number;
}): ReactElement {
  const { facts, name, windows, nowUtcMs } = props;
  const sessions = facts.active_sessions.length;
  const agents = facts.active_agents.length;
  const since = facts.tokens_since_last_limit;
  const { t, locale } = useI18n();
  return (
    <section data-testid={`plan-cli-${facts.harness_id}`} aria-label={name} className="flex flex-col gap-3 rounded-lg border border-border bg-card p-4">
      <div className="flex flex-wrap items-center gap-2">
        <h2 className="text-sm font-semibold text-foreground">{name}</h2>
        <Badge tone={facts.login === 'signed_out' ? 'warning' : 'neutral'} variant="outline">{t(LOGIN_KEYS[facts.login])}</Badge>
        {sessions + agents > 0 ? (
          <span className="text-xs tabular-nums text-muted-foreground">{t('plans.inUse', { sessions: count(locale, sessions, 'session'), agents: count(locale, agents, 'agent') })}</span>
        ) : null}
      </div>
      {windows.length > 0 ? (
        <ul className="flex flex-col gap-3">{windows.map((w) => <WindowRow key={w.sample.window_key} window={w} nowUtcMs={nowUtcMs} />)}</ul>
      ) : (
        <p className="text-xs text-muted-foreground">{t('plans.windowsNotReported', { state: t('plans.text.notReported') })}</p>
      )}
      {since != null && facts.last_limit_at_utc_ms != null ? (
        <p data-testid={`plan-since-limit-${facts.harness_id}`} className="text-xs tabular-nums text-muted-foreground">
          {t('plans.sinceLimit', { tokens: count(locale, since, 'token'), when: when(facts.last_limit_at_utc_ms, locale) })}
        </p>
      ) : null}
    </section>
  );
}

function LimitTimeline(props: { readonly hits: readonly ProviderLimitEvent[]; readonly total: number | undefined; readonly nameOf: (id: string) => string }): ReactElement {
  const shown = [...props.hits].reverse().slice(0, 20);
  const { t, locale } = useI18n();
  return (
    <section aria-labelledby="plans-limits-heading" className="flex flex-col gap-3">
      <SectionHeading title={t('plans.limitsReached')} count={props.total ?? props.hits.length} testId="plans-limits-heading" />
      {shown.length === 0 ? (
        <p className="text-xs text-muted-foreground">{t('plans.noLimits')}</p>
      ) : (
        <ol data-testid="plans-limit-timeline" className="flex flex-col divide-y divide-border rounded-lg border border-border bg-card">
          {shown.map((hit, i) => (
            <li key={`${hit.harness_id}-${String(hit.hit_at_utc_ms)}-${String(i)}`} className="flex flex-wrap items-baseline gap-x-3 gap-y-1 px-4 py-2 text-xs">
              <span className="tabular-nums text-foreground">{when(hit.hit_at_utc_ms, locale)}</span>
              <span className="text-foreground">{props.nameOf(hit.harness_id)}</span>
              {hit.window_key != null ? <span className="text-muted-foreground">{hit.window_key.replaceAll('_', ' ')}</span> : null}
              {hit.resets_at_utc_ms != null ? <span className="tabular-nums text-muted-foreground">{t('plans.back', { when: when(hit.resets_at_utc_ms, locale) })}</span> : null}
              {hit.tokens_before != null ? <span className="ml-auto tabular-nums text-muted-foreground">{t('plans.sinceBefore', { tokens: count(locale, hit.tokens_before, 'token') })}</span> : null}
            </li>
          ))}
        </ol>
      )}
    </section>
  );
}

function ThresholdsEditor(props: { readonly client: PlanMeterClient; readonly saved: PlanMeterThresholds; readonly onSaved: () => void }): ReactElement {
  const [amber, setAmber] = useState<string>(String(props.saved.warn_percent));
  const [red, setRed] = useState<string>(String(props.saved.critical_percent));
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState<boolean>(false);
  const { t } = useI18n();
  const next: PlanMeterThresholds = { warn_percent: Number(amber), critical_percent: Number(red) };
  const dirty = next.warn_percent !== props.saved.warn_percent || next.critical_percent !== props.saved.critical_percent;
  const save = async (): Promise<void> => {
    const refused = thresholdsError(next);
    if (refused !== null) { setError(refused); return; }
    setSaving(true);
    try {
      usePlanMeterStore.getState().setThresholds(await props.client.savePlanThresholds(next));
      setError(null);
      props.onSaved();
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : t('plans.saveFailed'));
    } finally {
      setSaving(false);
    }
  };
  return (
    <section aria-labelledby="plans-thresholds-heading" className="flex flex-col gap-3">
      <SectionHeading title={t('plans.whenWarns')} testId="plans-thresholds-heading" />
      <div className="flex flex-wrap items-center gap-3 text-xs">
        <label className="flex items-center gap-2">
          <span className="text-muted-foreground">{t('plans.amberAt')}</span>
          <Input type="number" min={1} max={99} step={1} value={amber} ariaLabel={t('plans.amberAtPercent')} testId="plans-amber" className="h-8 w-20 text-xs tabular-nums" onChange={(e): void => { setAmber(e.target.value); }} />
          <span className="text-muted-foreground">%</span>
        </label>
        <label className="flex items-center gap-2">
          <span className="text-muted-foreground">{t('plans.redAt')}</span>
          <Input type="number" min={2} max={100} step={1} value={red} ariaLabel={t('plans.redAtPercent')} testId="plans-red" className="h-8 w-20 text-xs tabular-nums" onChange={(e): void => { setRed(e.target.value); }} />
          <span className="text-muted-foreground">%</span>
        </label>
        {dirty ? <Button type="button" size="sm" variant="primary" testId="plans-thresholds-save" disabled={saving} onClick={(): void => { void save(); }}>{t('plans.save')}</Button> : null}
      </div>
      {error !== null ? <p role="alert" className="text-xs text-status-error">{error}</p> : null}
    </section>
  );
}

export interface PlansPageProps {
  readonly client: PlanMeterClient | null;
  /** The daemon's worker client, for the plan and model prices below. */
  readonly workerClient?: WorkerApiClient | null | undefined;
  /** The clock the countdowns read; the page's own when not given. */
  readonly nowUtcMs?: number | undefined;
}

/** Plans: how full each CLI's plan windows are as the CLIs printed them, their limit hits, the
 *  warning thresholds and the plan and model prices. Nothing here asks a CLI anything. */
export function PlansPage(props: PlansPageProps): ReactElement {
  const { client, workerClient } = props;
  const overview = usePlanMeterStore((s) => s.overview);
  const error = usePlanMeterStore((s) => s.error);
  const harnesses = useAgentRosterStore((s) => s.harnesses);
  const [ownNow] = useState<number>(() => Date.now());
  // The app's one minute clock moves the countdowns; nothing is read for it.
  const clock = useContext(PlanWindowsContext)?.nowUtcMs;
  const nowUtcMs = props.nowUtcMs ?? clock ?? ownNow;
  useEffect((): void => { if (client !== null) void usePlanMeterStore.getState().load(client); }, [client]);
  const nameOf = (id: string): string => harnesses.find((h) => h.descriptor.harness_id === id)?.descriptor.display_name ?? id;
  const clis = overview?.clis ?? [];
  const { t, locale } = useI18n();
  return (
    <div data-testid="page-plans" className="flex h-full min-h-0 flex-1 flex-col overflow-y-auto bg-canvas text-foreground">
      <PageContainer>
        <PageHeader title={t('shell.page.plans')} description={t('plans.description')} />
        {error !== null ? <p role="alert" className="text-xs text-status-error">{error}</p> : null}
        {overview === null ? (
          <p className="text-xs text-muted-foreground">{t(client === null ? 'plans.fromDaemon' : 'plans.reading')}</p>
        ) : (
          <>
            <div className="grid grid-cols-1 gap-4 lg:grid-cols-2">
              {clis.map((facts) => (
                <CliPlan
                  key={facts.harness_id} facts={facts} name={nameOf(facts.harness_id)} nowUtcMs={nowUtcMs}
                  windows={overview.windows.filter((w) => w.harness_id === facts.harness_id).map((w) => liveWindow(w, overview.thresholds, nowUtcMs))}
                />
              ))}
            </div>
            {(overview.stores_left_out ?? 0) > 0 ? (
              <p data-testid="plans-stores-left-out" className="text-xs text-muted-foreground">
                {t('plans.storesLeftOut', { projects: count(locale, overview.stores_left_out ?? 0, 'project') })}
              </p>
            ) : null}
            <LimitTimeline hits={overview.limit_events} total={overview.limit_events_total ?? undefined} nameOf={nameOf} />
            {client !== null ? (
              <ThresholdsEditor
                key={`${String(overview.thresholds.warn_percent)}-${String(overview.thresholds.critical_percent)}`}
                client={client} saved={overview.thresholds}
                onSaved={(): void => { void usePlanMeterStore.getState().load(client); }}
              />
            ) : null}
          </>
        )}
        <section aria-label={t('settings.section.plans')} className="flex flex-col gap-3">
          <SettingsClientsContext.Provider value={{ workerClient, harnesses }}>
            <PlansPricesSection onDirtyChange={(): void => {}} focusedEntryId={null} />
          </SettingsClientsContext.Provider>
        </section>
      </PageContainer>
    </div>
  );
}
