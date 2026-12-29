import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { AgentId, AgentProfile, HarnessOverview, LimitHoldSummary, ModelCatalogOverridesFile } from '@prometheon/contracts';
import { useRunTelemetryStore, type LimitsApiClient } from '@prometheon/domain';
import { limitReasonLabel, proposeFallbackCandidates } from '@prometheon/nodes';
import { Button, NativeSelect, Protected, getLocale, part, translate, useI18n } from '@prometheon/ui';

const POLL_MS = 30_000;

export function formatCountdown(ms: number): string {
  const total = Math.max(0, Math.ceil(ms / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = String(total % 60).padStart(2, '0');
  return h > 0 ? `${String(h)}:${String(m).padStart(2, '0')}:${s}` : `${String(m)}:${s}`;
}

export interface LimitHoldStripProps {
  readonly client: LimitsApiClient | null | undefined;
  readonly harnesses: readonly HarnessOverview[];
  readonly agents: readonly AgentProfile[];
  readonly catalog?: ModelCatalogOverridesFile | null | undefined;
}

/** One line per held CLI: when it is tried again, which agents moved or wait, and what the user can do now. */
export function LimitHoldStrip(props: LimitHoldStripProps): ReactElement | null {
  const { client, harnesses, agents, catalog = null } = props;
  const holds = useRunTelemetryStore((s) => s.limitHolds);
  const [now, setNow] = useState<number>(() => Date.now());
  const [error, setError] = useState<string | null>(null);

  useEffect((): (() => void) | undefined => {
    if (client === null || client === undefined) return undefined;
    const load = (): void => {
      client.list().then((list) => { useRunTelemetryStore.getState().setLimitHolds(list); }).catch((): void => {});
    };
    load();
    const timer = setInterval(load, POLL_MS);
    return (): void => { clearInterval(timer); };
  }, [client]);

  useEffect((): (() => void) | undefined => {
    if (holds.length === 0) return undefined;
    const timer = setInterval((): void => { setNow(Date.now()); }, 1000);
    return (): void => { clearInterval(timer); };
  }, [holds.length]);

  if (holds.length === 0) return null;

  const nameOf = (id: AgentId): string => agents.find((a) => a.id === id)?.name ?? id;
  const run = (work: Promise<unknown>): void => {
    setError(null);
    work.catch((err: unknown): void => { setError(err instanceof Error ? err.message : translate(getLocale(), 'limitHold.failed')); });
  };
  const tryNow = (hold: LimitHoldSummary): void => {
    if (client === null || client === undefined) return;
    run(client.tryNow(hold.harness_id).then((list) => { useRunTelemetryStore.getState().setLimitHolds(list); }));
  };
  const switchTo = (hold: LimitHoldSummary, key: string, options: ReturnType<typeof proposeFallbackCandidates>): void => {
    const picked = options.find((c) => `${c.entry.harness_id}::${c.entry.model}` === key);
    if (client === null || client === undefined || picked === undefined) return;
    run(Promise.all(hold.waiting.map((w) => client.switchModel(w.invocation_id, picked.entry)))
      .then(() => client.list()).then((list) => { useRunTelemetryStore.getState().setLimitHolds(list); }));
  };

  return (
    <Protected level="guarded">
    <div {...part('alert', { tone: 'warning' })} data-testid="limit-hold-strip" className="space-y-1.5 border-b border-border bg-muted/40 px-4 py-2 text-xs text-foreground">
      {holds.map((hold) => (
        <LimitHoldRow
          key={`${hold.workspace_root}:${hold.harness_id}`}
          hold={hold} now={now} harnesses={harnesses} catalog={catalog} nameOf={nameOf}
          onTryNow={(): void => { tryNow(hold); }}
          onSwitch={(key, options): void => { switchTo(hold, key, options); }}
        />
      ))}
      {error !== null ? <p role="alert" className="text-status-error">{error}</p> : null}
    </div>
    </Protected>
  );
}

interface LimitHoldRowProps {
  readonly hold: LimitHoldSummary;
  readonly now: number;
  readonly harnesses: readonly HarnessOverview[];
  readonly catalog: ModelCatalogOverridesFile | null;
  readonly nameOf: (id: AgentId) => string;
  readonly onTryNow: () => void;
  readonly onSwitch: (key: string, options: ReturnType<typeof proposeFallbackCandidates>) => void;
}

function LimitHoldRow(props: LimitHoldRowProps): ReactElement {
  const { hold, now, harnesses, catalog, nameOf, onTryNow, onSwitch } = props;
  const [picking, setPicking] = useState<boolean>(false);
  const { t } = useI18n();
  const harnessName = harnesses.find((h) => h.descriptor.harness_id === hold.harness_id)?.descriptor.display_name ?? hold.harness_id;
  const remaining = hold.next_try_at_utc_ms - now;
  const others = harnesses.filter((h) => h.descriptor.harness_id !== hold.harness_id);
  const options = proposeFallbackCandidates(others, catalog, { shell: false, mcp: false });
  return (
    <div data-testid={`limit-hold-${hold.harness_id}`} className="flex flex-wrap items-center gap-x-3 gap-y-1">
      <span className="font-medium">{`${harnessName} · ${limitReasonLabel(hold.why)}`}</span>
      <span data-testid={`limit-hold-countdown-${hold.harness_id}`} className="tabular-nums text-muted-foreground">
        {remaining > 0 ? t('limitHold.nextTry', { time: formatCountdown(remaining) }) : t('limitHold.tryingNow')}
      </span>
      {hold.moved_agents.length > 0 ? (
        <span className="text-muted-foreground">{t('limitHold.moved', { names: hold.moved_agents.map(nameOf).join(', ') })}</span>
      ) : null}
      {hold.waiting.length > 0 ? (
        <span className="text-muted-foreground">{t('limitHold.waiting', { names: hold.waiting.map((w) => nameOf(w.agent_id)).join(', ') })}</span>
      ) : null}
      <span className="ml-auto flex items-center gap-1.5">
        <Button type="button" variant="secondary" size="sm" testId={`limit-hold-try-now-${hold.harness_id}`} onClick={onTryNow}>{t('limitHold.tryNow')}</Button>
        {hold.waiting.length > 0 ? (
          <Button type="button" variant="ghost" size="sm" testId={`limit-hold-switch-${hold.harness_id}`} onClick={(): void => { setPicking((p) => !p); }}>
            {t('limitHold.switch')}
          </Button>
        ) : null}
      </span>
      {picking ? (
        <NativeSelect
          id={`limit-hold-model-${hold.harness_id}`} label={t('limitHold.moveTo')} testId={`limit-hold-model-${hold.harness_id}`}
          value="" placeholder={t('limitHold.chooseModel')} className="w-full"
          onChange={(key): void => { setPicking(false); onSwitch(key, options); }}
          options={options.map((c) => ({
            value: `${c.entry.harness_id}::${c.entry.model}`,
            label: c.tier === 'billed' ? `${c.label} · ${t('limitHold.billed')}` : c.label,
          }))}
        />
      ) : null}
    </div>
  );
}
