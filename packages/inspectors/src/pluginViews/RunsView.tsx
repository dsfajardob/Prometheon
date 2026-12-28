import { useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import { readPluginHostRefusal } from '@prometheon/contracts';
import type {
  LimitHoldReason,
  PluginHostRunsApi,
  PluginRunBatchStatus,
  PluginRunBatchView,
  PluginRunLimitKind,
  PluginRunState,
  PluginRunStopReason,
  PluginRunView,
  PluginViewData,
} from '@prometheon/contracts';
import {
  Alert,
  AlertDescription,
  Badge,
  Button,
  Card,
  CardContent,
  CardFooter,
  CardHeader,
  CardTitle,
  Protected,
  formatCurrency,
  formatDurationShort,
  formatNumber,
  useI18n,
} from '@prometheon/ui';
import type { BadgeTone, Locale, MessageKey } from '@prometheon/ui';
import { usePluginViewActions } from './viewParts';

type RunsData = Extract<PluginViewData, { kind: 'runs' }>;

const isOpenBatch = (status: PluginRunBatchStatus['state']): boolean =>
  status === 'awaiting_confirmation' || status === 'running' || status === 'paused';

const BATCH_STATUS_META: Readonly<Record<PluginRunBatchStatus['state'], readonly [MessageKey, BadgeTone]>> = {
  awaiting_confirmation: ['pluginHost.runs.status.awaiting_confirmation', 'warning'],
  running: ['pluginHost.runs.status.running', 'info'],
  paused: ['pluginHost.runs.status.paused', 'warning'],
  finished: ['pluginHost.runs.status.finished', 'success'],
  stopped: ['pluginHost.runs.status.stopped', 'danger'],
  declined: ['pluginHost.runs.status.declined', 'neutral'],
};

const RUN_STATE_META: Readonly<Record<PluginRunState['state'], readonly [MessageKey, BadgeTone]>> = {
  queued: ['pluginHost.runs.runState.queued', 'neutral'],
  running: ['pluginHost.runs.runState.running', 'info'],
  succeeded: ['pluginHost.runs.runState.succeeded', 'success'],
  failed: ['pluginHost.runs.runState.failed', 'danger'],
  timed_out: ['pluginHost.runs.runState.timed_out', 'danger'],
  skipped: ['pluginHost.runs.runState.skipped', 'neutral'],
};

const LIMIT_KIND_KEY: Readonly<Record<PluginRunLimitKind, MessageKey>> = {
  runs: 'pluginHost.runs.limit.runs',
  tokens: 'pluginHost.runs.limit.tokens',
  cost: 'pluginHost.runs.limit.cost',
};

const PAUSED_KEY: Readonly<Record<LimitHoldReason, MessageKey>> = {
  quota: 'pluginHost.runs.paused.quota',
  outage: 'pluginHost.runs.paused.outage',
  login_gone: 'pluginHost.runs.paused.login_gone',
};

function stopReasonText(reason: PluginRunStopReason, t: ReturnType<typeof useI18n>['t']): string {
  switch (reason.kind) {
    case 'limit': return t('pluginHost.runs.stopReason.limit', { limit: t(LIMIT_KIND_KEY[reason.limit]) });
    case 'user_stopped': return t('pluginHost.runs.stopReason.user_stopped');
    case 'plugin_off': return t('pluginHost.runs.stopReason.plugin_off');
    case 'plugin_cancelled': return t('pluginHost.runs.stopReason.plugin_cancelled');
    case 'app_stopped': return t('pluginHost.runs.stopReason.app_stopped');
    default: return reason satisfies never;
  }
}

function formatLimitsSummary(batch: PluginRunBatchView, locale: Locale, t: ReturnType<typeof useI18n>['t']): string {
  const parts: string[] = [t('pluginHost.runs.limitsLine', { runs: formatNumber(batch.limits.max_runs, locale) })];
  if (batch.limits.max_tokens != null) {
    parts.push(t('pluginHost.runs.limitsTokens', { tokens: formatNumber(batch.limits.max_tokens, locale) }));
  }
  if (batch.limits.max_cost_usd != null) {
    parts.push(t('pluginHost.runs.limitsCost', { amount: formatCurrency(batch.limits.max_cost_usd, locale) }));
  }
  if (batch.limits.run_timeout_secs != null) {
    parts.push(t('pluginHost.runs.limitsTimeout', { seconds: formatNumber(batch.limits.run_timeout_secs, locale) }));
  }
  return parts.join(' · ');
}

function RunRow(props: { readonly run: PluginRunView; readonly batchId: string }): ReactElement {
  const { run, batchId } = props;
  const { locale, t } = useI18n();
  const [labelKey, tone] = RUN_STATE_META[run.state];
  const tokens = run.usage != null ? run.usage.input_tokens + run.usage.output_tokens : null;
  const detail = run.state === 'failed'
    ? run.reason ?? null
    : run.state === 'skipped'
      ? stopReasonText(run.reason, t)
      : null;
  return (
    <li
      className="flex flex-wrap items-center justify-between gap-2 border-t border-border py-1.5 text-xs first:border-t-0"
      data-testid={`plugin-run-row-${batchId}-${run.key}`}
    >
      <div className="min-w-0 flex-1 space-y-0.5">
        <div className="flex flex-wrap items-center gap-2">
          <Badge tone={tone} testId={`plugin-run-state-${batchId}-${run.key}`}>{t(labelKey)}</Badge>
          <span className="font-medium text-foreground">{run.label ?? run.key}</span>
          <span className="font-mono text-muted-foreground">
            {run.agent_id}
            {run.harness_id != null ? ` · ${run.harness_id}` : ''}
            {run.model != null ? `/${run.model}` : ''}
          </span>
        </div>
        {detail !== null ? <p className="text-muted-foreground">{detail}</p> : null}
      </div>
      <div className="flex shrink-0 items-center gap-2 text-muted-foreground tabular-nums">
        {run.duration_ms != null ? <span>{formatDurationShort(run.duration_ms, locale)}</span> : null}
        {tokens !== null ? <span>{t('pluginView.tokens', { n: formatNumber(tokens, locale) })}</span> : null}
      </div>
    </li>
  );
}

export interface RunBatchCardProps {
  readonly batch: PluginRunBatchView;
  readonly api: Pick<PluginHostRunsApi, 'getBatch' | 'confirmBatch' | 'declineBatch' | 'cancelBatch' | 'subscribeBatch'>;
  /** Called whenever a confirmation, decline, cancel or live event updates the batch. */
  readonly onUpdated?: ((next: PluginRunBatchView) => void) | undefined;
  /** Called when the batch stream reports that the plugin's data files changed. */
  readonly onDataChanged?: (() => void) | undefined;
}

/**
 * The host's own card for one plugin run batch (D-093, `docs/PLUGINS.md` §7.4).
 * Locked trust surface: every button and figure uses the host's words only, never the plugin's.
 */
export function RunBatchCard(props: RunBatchCardProps): ReactElement {
  const { api, onUpdated, onDataChanged } = props;
  const { locale, t } = useI18n();
  const [override, setOverride] = useState<{ readonly forProp: PluginRunBatchView; readonly value: PluginRunBatchView } | null>(null);
  const [busy, setBusy] = useState<'confirm' | 'decline' | 'cancel' | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const busyRef = useRef(false);
  const batch = override?.forProp === props.batch ? override.value : props.batch;

  // Follow live changes while the batch is open.
  const open = isOpenBatch(batch.state);
  const subscribe = api.subscribeBatch;
  const batchId = batch.batch_id;
  const propBatch = props.batch;
  useEffect(() => {
    if (!open || subscribe === undefined) return undefined;
    return subscribe(batchId, (event) => {
      if (event.kind === 'changed') {
        setOverride({ forProp: propBatch, value: event.batch });
        onUpdated?.(event.batch);
      } else if (event.kind === 'data_changed') {
        onDataChanged?.();
      }
    });
  }, [open, subscribe, batchId, propBatch, onUpdated, onDataChanged]);

  const applyUpdate = (next: PluginRunBatchView): void => {
    setOverride({ forProp: props.batch, value: next });
    onUpdated?.(next);
  };

  const handleConfirm = async (): Promise<void> => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy('confirm');
    setError(null);
    setNotice(null);
    try {
      const next = await api.confirmBatch(batch.batch_id, batch.preflight.preflight_hash);
      applyUpdate(next);
    } catch (err: unknown) {
      const refusal = readPluginHostRefusal(err);
      if (refusal?.code === 'preflight_changed') {
        try {
          const fresh = await api.getBatch(batch.batch_id);
          applyUpdate(fresh);
          setNotice(t('pluginHost.runs.preflightChanged'));
        } catch (reloadErr: unknown) {
          setError(reloadErr instanceof Error ? reloadErr.message : String(reloadErr));
        }
      } else {
        setError(err instanceof Error ? err.message : String(err));
      }
    } finally {
      busyRef.current = false;
      setBusy(null);
    }
  };

  const handleDecline = async (): Promise<void> => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy('decline');
    setError(null);
    setNotice(null);
    try {
      applyUpdate(await api.declineBatch(batch.batch_id));
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      busyRef.current = false;
      setBusy(null);
    }
  };

  const handleCancel = async (): Promise<void> => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy('cancel');
    setError(null);
    setNotice(null);
    try {
      applyUpdate(await api.cancelBatch(batch.batch_id));
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      busyRef.current = false;
      setBusy(null);
    }
  };

  const [statusKey, statusTone] = BATCH_STATUS_META[batch.state];
  const { preflight } = batch;
  const totalPlanned = preflight.runs + preflight.follow_up_runs;
  const estimatedTokensTotal = preflight.estimated_tokens.input_tokens + preflight.estimated_tokens.output_tokens;
  const exceededLabels = preflight.exceeded_limits.map((k) => t(LIMIT_KIND_KEY[k]));
  const canConfirm = preflight.exceeded_limits.length === 0 && busy === null;
  const doneCount = batch.runs.filter((r) => r.state !== 'queued' && r.state !== 'running').length;
  const spentTokens = batch.spent_tokens.input_tokens + batch.spent_tokens.output_tokens;
  const followUpsRemaining = (batch.follow_ups_left ?? []).reduce((sum, r) => sum + r.runs, 0);

  return (
    <Card testId={`plugin-run-batch-${batch.batch_id}`} className="gap-3 p-4">
      <Protected level="locked">
        <div className="space-y-3">
        <CardHeader className="p-0">
          <div className="flex flex-wrap items-start justify-between gap-2">
            <div className="min-w-0 space-y-0.5">
              <CardTitle className="text-sm">{batch.title}</CardTitle>
              <p className="font-mono text-xs text-muted-foreground">{batch.plugin_id}</p>
            </div>
            <Badge tone={statusTone} testId={`plugin-run-batch-status-${batch.batch_id}`}>{t(statusKey)}</Badge>
          </div>
        </CardHeader>

        <CardContent className="space-y-3 p-0 text-xs">
          {batch.state === 'awaiting_confirmation' ? (
            <div className="space-y-2" data-testid={`plugin-run-preflight-${batch.batch_id}`}>
              <dl className="grid grid-cols-[minmax(0,11rem)_1fr] gap-x-4 gap-y-1.5">
                <dt className="text-muted-foreground">{t('pluginHost.runs.runCount')}</dt>
                <dd className="font-medium text-foreground tabular-nums" data-testid={`plugin-run-count-${batch.batch_id}`}>
                  {formatNumber(totalPlanned, locale)}
                  {preflight.follow_up_runs > 0 ? (
                    <span className="ml-2 font-normal text-muted-foreground">
                      ({t('pluginHost.runs.followUps', {
                        listed: formatNumber(preflight.runs, locale),
                        reserved: formatNumber(preflight.follow_up_runs, locale),
                      })})
                    </span>
                  ) : null}
                </dd>

                {preflight.runs_per_plan.length > 0 ? (
                  <>
                    <dt className="text-muted-foreground">{t('pluginHost.runs.runsPerPlan')}</dt>
                    <dd className="text-foreground tabular-nums" data-testid={`plugin-run-plans-${batch.batch_id}`}>
                      <ul className="space-y-0.5">
                        {preflight.runs_per_plan.map((p, i) => (
                          <li key={i}>
                            {p.plan_label != null && p.plan_label.length > 0
                              ? t('pluginHost.runs.planLine', { harness: p.harness_id, plan: p.plan_label, count: formatNumber(p.runs, locale) })
                              : t('pluginHost.runs.planLineNoPlan', { harness: p.harness_id, count: formatNumber(p.runs, locale) })}
                          </li>
                        ))}
                      </ul>
                    </dd>
                  </>
                ) : null}

                <dt className="text-muted-foreground">{t('pluginHost.runs.estimatedTokens')}</dt>
                <dd className="text-foreground tabular-nums" data-testid={`plugin-run-tokens-${batch.batch_id}`}>
                  {t('pluginView.tokens', { n: formatNumber(estimatedTokensTotal, locale) })}
                  <span className="ml-2 text-muted-foreground">
                    {preflight.estimated_from_past_runs != null && preflight.estimated_from_past_runs > 0
                      ? t('pluginHost.runs.estimateFromPast', { n: formatNumber(preflight.estimated_from_past_runs, locale) })
                      : t('pluginHost.runs.estimateFromText')}
                  </span>
                </dd>

                <dt className="text-muted-foreground">{t('pluginHost.runs.estimatedCost')}</dt>
                <dd className="text-foreground tabular-nums" data-testid={`plugin-run-cost-${batch.batch_id}`}>
                  {preflight.estimated_cost_usd != null
                    ? t('pluginView.estimate', { amount: formatCurrency(preflight.estimated_cost_usd, locale) })
                    : t('pluginHost.runs.costUnknown')}
                </dd>
              </dl>

              <p className="text-muted-foreground tabular-nums">{formatLimitsSummary(batch, locale, t)}</p>

              {preflight.runs_with_write_tools > 0 ? (
                <p className="text-status-warning tabular-nums" data-testid={`plugin-run-write-tools-${batch.batch_id}`}>
                  {preflight.runs_with_write_tools === 1
                    ? t('pluginHost.runs.writeToolsOne')
                    : t('pluginHost.runs.writeTools', { n: formatNumber(preflight.runs_with_write_tools, locale) })}
                </p>
              ) : null}

              {preflight.runs_reading_records > 0 ? (
                <p className="text-status-warning tabular-nums" data-testid={`plugin-run-reading-records-${batch.batch_id}`}>
                  {preflight.runs_reading_records === 1
                    ? t('pluginHost.runs.readingRecordsOne')
                    : t('pluginHost.runs.readingRecords', { n: formatNumber(preflight.runs_reading_records, locale) })}
                </p>
              ) : null}

              {(preflight.file_access ?? []).length > 0 ? (
                <div className="space-y-0.5 text-muted-foreground" data-testid={`plugin-run-file-access-${batch.batch_id}`}>
                  <p className="font-medium text-foreground">{t('pluginHost.runs.fileAccessHeading')}</p>
                  <ul className="list-disc pl-4">
                    {(preflight.file_access ?? []).map((line, i) => <li key={i}>{line}</li>)}
                  </ul>
                </div>
              ) : null}

              {exceededLabels.length > 0 ? (
                <Alert variant="warning" testId={`plugin-run-exceeded-${batch.batch_id}`}>
                  <AlertDescription>
                    {t('pluginHost.runs.exceededLimits', { limits: exceededLabels.join(', ') })}
                  </AlertDescription>
                </Alert>
              ) : null}
            </div>
          ) : (
            <div className="space-y-2">
              <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-muted-foreground tabular-nums" data-testid={`plugin-run-progress-${batch.batch_id}`}>
                <span>
                  {t('pluginHost.runs.progress', {
                    done: formatNumber(doneCount, locale),
                    total: formatNumber(batch.runs.length, locale),
                    starts: formatNumber(batch.starts, locale),
                  })}
                </span>
                <span>{t('pluginHost.runs.spent', { tokens: formatNumber(spentTokens, locale) })}</span>
                {batch.spent_cost_usd != null ? (
                  <span>{t('pluginView.estimate', { amount: formatCurrency(batch.spent_cost_usd, locale) })}</span>
                ) : null}
                {followUpsRemaining > 0 ? (
                  <span>{t('pluginHost.runs.followUpsLeft', { n: formatNumber(followUpsRemaining, locale) })}</span>
                ) : null}
              </div>

              {batch.state === 'paused' ? (
                <p className="text-status-warning" data-testid={`plugin-run-paused-${batch.batch_id}`}>
                  {t(PAUSED_KEY[batch.reason])}
                </p>
              ) : null}

              {batch.state === 'stopped' ? (
                <p className="text-status-error" data-testid={`plugin-run-stopped-${batch.batch_id}`}>
                  {stopReasonText(batch.reason, t)}
                </p>
              ) : null}

              {batch.runs.length > 0 ? (
                <ul className="rounded-md border border-border px-3" data-testid={`plugin-run-list-${batch.batch_id}`}>
                  {batch.runs.map((run) => <RunRow key={run.key} run={run} batchId={batch.batch_id} />)}
                </ul>
              ) : null}
            </div>
          )}

          {(batch.notes ?? []).length > 0 ? (
            <ul className="space-y-0.5 text-muted-foreground" data-testid={`plugin-run-notes-${batch.batch_id}`}>
              {(batch.notes ?? []).map((n, i) => <li key={i}>{n}</li>)}
            </ul>
          ) : null}

          {notice !== null ? (
            <Alert variant="warning" testId={`plugin-run-notice-${batch.batch_id}`}>
              <AlertDescription>{notice}</AlertDescription>
            </Alert>
          ) : null}

          {error !== null ? (
            <p role="alert" className="text-status-error" data-testid={`plugin-run-error-${batch.batch_id}`}>{error}</p>
          ) : null}
        </CardContent>

        {batch.state === 'awaiting_confirmation' ? (
          <CardFooter className="flex flex-wrap items-center justify-end gap-2 p-0">
            <Button
              variant="ghost"
              size="sm"
              disabled={busy !== null}
              testId={`plugin-run-decline-${batch.batch_id}`}
              onClick={(): void => { void handleDecline(); }}
            >
              {t('pluginHost.runs.decline')}
            </Button>
            <Button
              variant="primary"
              size="sm"
              disabled={!canConfirm}
              testId={`plugin-run-confirm-${batch.batch_id}`}
              onClick={(): void => { void handleConfirm(); }}
            >
              {busy === 'confirm'
                ? t('pluginHost.runs.confirming')
                : totalPlanned === 1
                  ? t('pluginHost.runs.confirmOne')
                  : t('pluginHost.runs.confirm', { count: formatNumber(totalPlanned, locale) })}
            </Button>
          </CardFooter>
        ) : batch.state === 'running' || batch.state === 'paused' ? (
          <CardFooter className="flex items-center justify-end p-0">
            <Button
              variant="danger"
              size="sm"
              disabled={busy !== null}
              testId={`plugin-run-cancel-${batch.batch_id}`}
              onClick={(): void => { void handleCancel(); }}
            >
              {busy === 'cancel' ? t('pluginHost.runs.cancelling') : t('pluginHost.runs.cancel')}
            </Button>
          </CardFooter>
        ) : null}
        </div>
      </Protected>
    </Card>
  );
}

/** The declared `runs` view: drawn by the host from its own batch records (`docs/PLUGINS.md` §7.4, §8.2). */
export function RunsView(props: { readonly data: RunsData; readonly place: string }): ReactElement {
  const { data } = props;
  const ctx = usePluginViewActions();
  const runsApi = ctx?.runs;
  const onDataChanged = ctx?.onDataChanged;
  const { t } = useI18n();
  const [state, setState] = useState<{
    readonly api: unknown;
    readonly group: string | null;
    readonly batches: readonly PluginRunBatchView[] | null;
    readonly error: string | null;
  } | null>(null);
  const group = data.group ?? null;

  useEffect(() => {
    if (runsApi === undefined) return undefined;
    let live = true;
    runsApi.listBatches({ group }).then(
      (batches) => { if (live) setState({ api: runsApi, group, batches, error: null }); },
      (err: unknown) => {
        if (live) setState({ api: runsApi, group, batches: null, error: err instanceof Error ? err.message : String(err) });
      },
    );
    return (): void => { live = false; };
  }, [runsApi, group]);

  if (runsApi === undefined) {
    return <p className="text-sm text-muted-foreground" data-testid="plugin-view-runs">{t('pluginHost.runs.unavailable')}</p>;
  }
  const current = state !== null && state.api === runsApi && state.group === group ? state : null;
  if (current === null) {
    return <p className="text-sm text-muted-foreground" data-testid="plugin-view-runs">{t('ui.common.loading')}</p>;
  }
  if (current.error !== null) {
    return <p role="alert" className="text-sm text-status-error" data-testid="plugin-view-runs">{current.error}</p>;
  }
  const batches = current.batches ?? [];
  if (batches.length === 0) {
    return <p className="text-sm text-muted-foreground" data-testid="plugin-view-runs">{data.empty_text ?? t('pluginHost.runs.empty')}</p>;
  }

  const replaceBatch = (next: PluginRunBatchView): void => {
    setState((prev) => (prev === null || prev.batches === null ? prev : {
      ...prev,
      batches: prev.batches.map((b) => (b.batch_id === next.batch_id ? next : b)),
    }));
  };

  return (
    <div className="space-y-3" data-testid="plugin-view-runs">
      {batches.map((batch) => (
        <RunBatchCard
          key={batch.batch_id}
          batch={batch}
          api={runsApi}
          onUpdated={replaceBatch}
          onDataChanged={onDataChanged}
        />
      ))}
    </div>
  );
}
