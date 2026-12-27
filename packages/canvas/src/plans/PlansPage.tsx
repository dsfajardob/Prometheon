import { useContext, useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { LoginState, PlanCliFacts, PlanMeterThresholds, PlanWindowState, ProviderLimitEvent } from '@prometheon/contracts';
import { PlanWindowsContext, WINDOW_NOT_REPORTED, liveWindow, windowNotes, windowShare, windowTone } from '@prometheon/contracts';
import type { MeterTone } from '@prometheon/contracts';
import { thresholdsError, usePlanMeterStore, useAgentRosterStore } from '@prometheon/domain';
import type { PlanMeterClient, WorkerApiClient } from '@prometheon/domain';
import { Badge, Button, Input, PageContainer, PageHeader, SectionHeading } from '@prometheon/ui';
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

const LOGIN_TEXT: Readonly<Record<LoginState, string>> = {
  signed_in: 'Signed in',
  signed_out: 'Signed out',
  unknown: 'Sign-in not known',
};

const count = (n: number, one: string): string => `${n.toLocaleString()} ${one}${n === 1 ? '' : 's'}`;
const when = (ms: number): string => new Date(ms).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });

function WindowRow(props: { readonly window: PlanWindowState; readonly nowUtcMs: number }): ReactElement {
  const { window: w, nowUtcMs } = props;
  const share = windowShare(w);
  const tone = windowTone(w);
  const shown = share === null ? WINDOW_NOT_REPORTED : `${String(Math.round(share))}% used`;
  const key = `${w.harness_id}-${w.sample.window_key}`;
  return (
    <li data-testid={`plan-window-${key}`} className="flex flex-col gap-1.5">
      <div className="flex items-baseline justify-between gap-2 text-xs">
        <span className="text-muted-foreground">{w.sample.label}</span>
        <span className={`font-medium tabular-nums ${TONE_TEXT[tone]}`}>{shown}</span>
      </div>
      <div
        role="meter" aria-label={`${w.sample.label} window`} aria-valuemin={0} aria-valuemax={100}
        {...(share === null ? {} : { 'aria-valuenow': share })} aria-valuetext={shown}
        className="h-1.5 w-full overflow-hidden rounded-full bg-muted-foreground/15"
      >
        {share === null ? null : (
          <div className={`h-full rounded-full transition-[width] duration-200 ${TONE_FILL[tone]}`} style={{ width: `${String(share)}%` }} />
        )}
      </div>
      {windowNotes(w, nowUtcMs).map((note) => (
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
  return (
    <section data-testid={`plan-cli-${facts.harness_id}`} aria-label={name} className="flex flex-col gap-3 rounded-lg border border-border bg-card p-4">
      <div className="flex flex-wrap items-center gap-2">
        <h2 className="text-sm font-semibold text-foreground">{name}</h2>
        <Badge tone={facts.login === 'signed_out' ? 'warning' : 'neutral'} variant="outline">{LOGIN_TEXT[facts.login]}</Badge>
        {sessions + agents > 0 ? (
          <span className="text-xs tabular-nums text-muted-foreground">{`In use now: ${count(sessions, 'session')} · ${count(agents, 'agent')}`}</span>
        ) : null}
      </div>
      {windows.length > 0 ? (
        <ul className="flex flex-col gap-3">{windows.map((w) => <WindowRow key={w.sample.window_key} window={w} nowUtcMs={nowUtcMs} />)}</ul>
      ) : (
        <p className="text-xs text-muted-foreground">{`Plan windows: ${WINDOW_NOT_REPORTED} by this CLI.`}</p>
      )}
      {since != null && facts.last_limit_at_utc_ms != null ? (
        <p data-testid={`plan-since-limit-${facts.harness_id}`} className="text-xs tabular-nums text-muted-foreground">
          {`${count(since, 'token')} used since its last limit, ${when(facts.last_limit_at_utc_ms)}.`}
        </p>
      ) : null}
    </section>
  );
}

function LimitTimeline(props: { readonly hits: readonly ProviderLimitEvent[]; readonly total: number | undefined; readonly nameOf: (id: string) => string }): ReactElement {
  const shown = [...props.hits].reverse().slice(0, 20);
  return (
    <section aria-labelledby="plans-limits-heading" className="flex flex-col gap-3">
      <SectionHeading title="Limits reached" count={props.total ?? props.hits.length} testId="plans-limits-heading" />
      {shown.length === 0 ? (
        <p className="text-xs text-muted-foreground">No CLI reported reaching a limit in the last 60 days.</p>
      ) : (
        <ol data-testid="plans-limit-timeline" className="flex flex-col divide-y divide-border rounded-lg border border-border bg-card">
          {shown.map((hit, i) => (
            <li key={`${hit.harness_id}-${String(hit.hit_at_utc_ms)}-${String(i)}`} className="flex flex-wrap items-baseline gap-x-3 gap-y-1 px-4 py-2 text-xs">
              <span className="tabular-nums text-foreground">{when(hit.hit_at_utc_ms)}</span>
              <span className="text-foreground">{props.nameOf(hit.harness_id)}</span>
              {hit.window_key != null ? <span className="text-muted-foreground">{hit.window_key.replaceAll('_', ' ')}</span> : null}
              {hit.resets_at_utc_ms != null ? <span className="tabular-nums text-muted-foreground">{`back ${when(hit.resets_at_utc_ms)}`}</span> : null}
              {hit.tokens_before != null ? <span className="ml-auto tabular-nums text-muted-foreground">{`${count(hit.tokens_before, 'token')} since the one before`}</span> : null}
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
      setError(err instanceof Error ? err.message : 'The thresholds could not be saved.');
    } finally {
      setSaving(false);
    }
  };
  return (
    <section aria-labelledby="plans-thresholds-heading" className="flex flex-col gap-3">
      <SectionHeading title="When a window warns" testId="plans-thresholds-heading" />
      <div className="flex flex-wrap items-center gap-3 text-xs">
        <label className="flex items-center gap-2">
          <span className="text-muted-foreground">Amber at</span>
          <Input type="number" min={1} max={99} step={1} value={amber} ariaLabel="Amber at percent" testId="plans-amber" className="h-8 w-20 text-xs tabular-nums" onChange={(e): void => { setAmber(e.target.value); }} />
          <span className="text-muted-foreground">%</span>
        </label>
        <label className="flex items-center gap-2">
          <span className="text-muted-foreground">Red at</span>
          <Input type="number" min={2} max={100} step={1} value={red} ariaLabel="Red at percent" testId="plans-red" className="h-8 w-20 text-xs tabular-nums" onChange={(e): void => { setRed(e.target.value); }} />
          <span className="text-muted-foreground">%</span>
        </label>
        {dirty ? <Button type="button" size="sm" variant="primary" testId="plans-thresholds-save" disabled={saving} onClick={(): void => { void save(); }}>Save</Button> : null}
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
  return (
    <div data-testid="page-plans" className="flex h-full min-h-0 flex-1 flex-col overflow-y-auto bg-canvas text-foreground">
      <PageContainer>
        <PageHeader title="Plans" description="How full each CLI's plan windows are, as the CLIs print them while they run. Nothing is asked of a CLI to show this." />
        {error !== null ? <p role="alert" className="text-xs text-status-error">{error}</p> : null}
        {overview === null ? (
          <p className="text-xs text-muted-foreground">{client === null ? 'Plan windows are read from the daemon.' : 'Reading plan windows…'}</p>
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
                {`${count(overview.stores_left_out ?? 0, 'project')} could not be read: their plan windows, limits and tokens are not in these figures.`}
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
        <section aria-label="Plans and prices" className="flex flex-col gap-3">
          <SettingsClientsContext.Provider value={{ workerClient, harnesses }}>
            <PlansPricesSection onDirtyChange={(): void => {}} focusedEntryId={null} />
          </SettingsClientsContext.Provider>
        </section>
      </PageContainer>
    </div>
  );
}
