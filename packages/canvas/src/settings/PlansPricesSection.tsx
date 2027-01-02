import { useContext, useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  CostCeilingSettings, HarnessOverview, ModelPrice, PlanPriceEntry, PlanWorthOmitted, PlanWorthResponse, SettingsSectionProps,
} from '@prometheon/contracts';
import {
  Spec002ApiError, createPlansApiClient, pastWholeMonths, useAgentRosterStore,
} from '@prometheon/domain';
import type { PlansApiClient, WorkerApiClient } from '@prometheon/domain';
import { Badge, Button, Input, NativeSelect, formatNumber, getLocale, translate, useI18n } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';
import { SettingsClientsContext } from './settingsClientsContext';
import { dollarsIn } from '../dashboard/consumptionWords';

/** The daemon's artifact limit when the settings do not set one (200 MB). */
export const DEFAULT_ARTIFACT_LIMIT_MB = 200;
const MB = 1024 * 1024;

const omittedKey = (why: PlanWorthOmitted): MessageKey => `plansPrices.omitted.${why}`;

const errorText = (err: unknown, fallback: string): string =>
  err instanceof Spec002ApiError ? (err.fields[0]?.message ?? err.detail) : fallback;

function Heading(props: { readonly id: string; readonly title: string; readonly text: string }): ReactElement {
  return (
    <div className="flex flex-col gap-1">
      <h2 id={`settings-section-${props.id}-heading`} className="text-sm font-semibold tracking-tight text-foreground">{props.title}</h2>
      <p className="text-xs leading-relaxed text-muted-foreground">{props.text}</p>
    </div>
  );
}

interface PlanDraft {
  readonly harnessId: string;
  readonly planName: string;
  readonly monthlyUsd: string;
  /** `YYYY-MM`: the plan price holds from the first of that month. */
  readonly fromMonth: string;
}

const toDraft = (p: PlanPriceEntry): PlanDraft => ({
  harnessId: p.harness_id, planName: p.plan_name, monthlyUsd: String(p.monthly_usd), fromMonth: p.effective_from.slice(0, 7),
});

/** The monthly price of each CLI's plan, which only the user knows; optional. */
export function PlanPricesEditor(props: { readonly client: Pick<PlansApiClient, 'planPrices' | 'savePlanPrices'>; readonly harnesses: readonly HarnessOverview[]; readonly onSaved?: (() => void) | undefined }): ReactElement {
  const { client, harnesses, onSaved } = props;
  const [saved, setSaved] = useState<readonly PlanDraft[]>([]);
  const [rows, setRows] = useState<readonly PlanDraft[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState<boolean>(false);
  const { t } = useI18n();
  useEffect((): (() => void) => {
    let live = true;
    client.planPrices().then((found) => {
      if (!live) return;
      setSaved(found.map(toDraft));
      setRows(found.map(toDraft));
    }, (): void => { if (live) setError(translate(getLocale(), 'plansPrices.readFailed')); });
    return (): void => { live = false; };
  }, [client]);
  const dirty = JSON.stringify(rows) !== JSON.stringify(saved);
  const options = harnesses.map((h) => ({ value: h.descriptor.harness_id, label: h.descriptor.display_name }));
  const change = (i: number, patch: Partial<PlanDraft>): void => {
    setRows((prev) => prev.map((row, j) => (j === i ? { ...row, ...patch } : row)));
    setError(null);
  };
  const save = async (): Promise<void> => {
    const entries: PlanPriceEntry[] = [];
    for (const row of rows) {
      const usd = Number(row.monthlyUsd.trim());
      if (!Number.isFinite(usd) || usd < 0 || row.monthlyUsd.trim() === '') { setError(t('plansPrices.badMonthly')); return; }
      if (!/^\d{4}-\d{2}$/.test(row.fromMonth)) { setError(t('plansPrices.badMonth')); return; }
      if (row.planName.trim() === '') { setError(t('plansPrices.nameEach')); return; }
      entries.push({ harness_id: row.harnessId, plan_name: row.planName.trim(), monthly_usd: usd, effective_from: `${row.fromMonth}-01` });
    }
    setSaving(true);
    try {
      const stored = await client.savePlanPrices(entries);
      setSaved(stored.map(toDraft));
      setRows(stored.map(toDraft));
      onSaved?.();
    } catch (err: unknown) {
      setError(errorText(err, t('plansPrices.saveFailed')));
    } finally {
      setSaving(false);
    }
  };
  return (
    <div className="flex flex-col gap-3" data-testid="plan-prices-editor">
      <Heading id="plan-prices" title={t('plansPrices.title')} text={t('plansPrices.text')} />
      {rows.length === 0 ? <p className="text-xs text-muted-foreground">{t('plansPrices.none')}</p> : null}
      {rows.map((row, i) => (
        <div key={`plan-${String(i)}`} className="flex flex-wrap items-end gap-2">
          <NativeSelect id={`plan-cli-${String(i)}`} label={t('plansPrices.cli')} value={row.harnessId} options={options} onChange={(value): void => { change(i, { harnessId: value }); }} className="w-40" />
          <label className="flex flex-col gap-1 text-xs text-foreground">
            <span>{t('plansPrices.plan')}</span>
            <Input value={row.planName} ariaLabel={t('plansPrices.planName')} testId={`plan-name-${String(i)}`} className="h-8 w-36 text-xs" onChange={(e): void => { change(i, { planName: e.target.value }); }} />
          </label>
          <label className="flex flex-col gap-1 text-xs text-foreground">
            <span>{t('plansPrices.perMonth')}</span>
            <Input type="number" min={0} step={1} value={row.monthlyUsd} ariaLabel={t('plansPrices.perMonthLabel')} testId={`plan-usd-${String(i)}`} className="h-8 w-24 text-xs tabular-nums" onChange={(e): void => { change(i, { monthlyUsd: e.target.value }); }} />
          </label>
          <label className="flex flex-col gap-1 text-xs text-foreground">
            <span>{t('plansPrices.from')}</span>
            <Input value={row.fromMonth} ariaLabel={t('plansPrices.fromLabel')} testId={`plan-from-${String(i)}`} className="h-8 w-24 text-xs tabular-nums" onChange={(e): void => { change(i, { fromMonth: e.target.value }); }} />
          </label>
          <Button type="button" size="sm" variant="ghost" testId={`plan-remove-${String(i)}`} onClick={(): void => { setRows((prev) => prev.filter((_, j) => j !== i)); }}>{t('plansPrices.remove')}</Button>
        </div>
      ))}
      <div className="flex gap-2">
        <Button
          type="button" size="sm" variant="ghost" testId="plan-add" disabled={options.length === 0}
          onClick={(): void => {
            const thisMonth = new Date().toISOString().slice(0, 7);
            setRows((prev) => [...prev, { harnessId: options[0]?.value ?? '', planName: '', monthlyUsd: '', fromMonth: thisMonth }]);
          }}
        >
          {t('plansPrices.add')}
        </Button>
        {dirty ? <Button type="button" size="sm" variant="primary" testId="plan-prices-save" disabled={saving} onClick={(): void => { void save(); }}>{t('plans.save')}</Button> : null}
      </div>
      {error !== null ? <p role="alert" className="text-xs text-status-error">{error}</p> : null}
    </div>
  );
}

/** What each plan was worth in a whole past month, or why it is not shown. */
export function PlanWorthView(props: { readonly client: Pick<PlansApiClient, 'planWorth'>; readonly harnesses: readonly HarnessOverview[]; readonly nowUtcMs: number }): ReactElement {
  const { client, harnesses, nowUtcMs } = props;
  const { locale, t } = useI18n();
  const months = useMemo(() => pastWholeMonths(nowUtcMs, 3), [nowUtcMs]);
  const monthLabel = (fromUtcMs: number): string => new Intl.DateTimeFormat(locale, { month: 'long', year: 'numeric', timeZone: 'UTC' }).format(fromUtcMs);
  const [monthIndex, setMonthIndex] = useState<number>(0);
  const month = months[monthIndex] ?? months[0];
  const [worth, setWorth] = useState<PlanWorthResponse | null>(null);
  useEffect((): (() => void) | undefined => {
    if (month === undefined) return undefined;
    let live = true;
    const none: PlanWorthResponse = { rows: [], workspaces_left_out: 0 };
    client.planWorth(month.fromUtcMs, month.toUtcMs).then((found) => { if (live) setWorth(found); }, (): void => { if (live) setWorth(none); });
    return (): void => { live = false; };
  }, [client, month]);
  const rows = worth?.rows ?? null;
  const leftOut = worth?.workspaces_left_out ?? 0;
  const name = (id: string): string => harnesses.find((h) => h.descriptor.harness_id === id)?.descriptor.display_name ?? id;
  return (
    <div className="flex flex-col gap-3" data-testid="plan-worth-view">
      <Heading id="plan-worth" title={t('plansPrices.worthTitle')} text={t('plansPrices.worthText')} />
      <NativeSelect
        id="plan-worth-month" label={t('plansPrices.month')} value={String(monthIndex)} className="w-48"
        options={months.map((m, i) => ({ value: String(i), label: monthLabel(m.fromUtcMs) }))}
        onChange={(value): void => { setMonthIndex(Number(value)); }}
      />
      {rows === null ? null : rows.length === 0 ? (
        <p className="text-xs text-muted-foreground">{t('plansPrices.worthEmpty')}</p>
      ) : (
        <ul className="flex flex-col gap-1.5 text-xs">
          {rows.map((row) => (
            <li key={row.harness_id} data-testid={`plan-worth-${row.harness_id}`} className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
              <span className="w-32 font-medium text-foreground">{name(row.harness_id)}</span>
              {row.summary != null ? (
                <>
                  <span className="tabular-nums text-foreground">{t('plansPrices.paid', { value: row.summary.plan_usd == null ? t('plansPrices.noPlanPrice') : dollarsIn(row.summary.plan_usd, locale) })}</span>
                  <span className="tabular-nums text-foreground">{t(row.summary.unpriced_runs > 0 ? 'plansPrices.onApiAtLeast' : 'plansPrices.onApi', { value: dollarsIn(row.summary.api_equivalent_usd, locale) })}</span>
                  {row.summary.multiplier != null ? <Badge tone="accent"><span className="tabular-nums">{`${formatNumber(row.summary.multiplier, locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 })}×`}</span></Badge> : null}
                  {row.summary.unpriced_runs > 0 ? <span className="tabular-nums text-muted-foreground">{t(row.summary.unpriced_runs === 1 ? 'plansPrices.runsNotPriced.one' : 'plansPrices.runsNotPriced.other', { n: formatNumber(row.summary.unpriced_runs, locale) })}</span> : null}
                </>
              ) : (
                <span className="text-muted-foreground">{row.omitted == null ? '' : t(omittedKey(row.omitted))}</span>
              )}
            </li>
          ))}
        </ul>
      )}
      {leftOut > 0 ? (
        <p data-testid="plan-worth-left-out" className="text-xs tabular-nums text-muted-foreground">
          {t(leftOut === 1 ? 'plansPrices.leftOut.one' : 'plansPrices.leftOut.other', { n: formatNumber(leftOut, locale) })}
        </p>
      ) : null}
    </div>
  );
}

interface RateDraft { readonly input: string; readonly output: string; readonly cached: string }

const rateDraft = (p: ModelPrice | null | undefined): RateDraft => ({
  input: p == null ? '' : String(p.input), output: p == null ? '' : String(p.output), cached: p?.cached_input == null ? '' : String(p.cached_input),
});

/** Told of each saved model price, so the CLI list the app holds shows it from now on. */
type ModelPriceSaved = (harnessId: string, modelId: string, price: ModelPrice) => void;

/** The CLI list with `price` set on one model; every other entry is kept as it is. */
export function withModelPrice(harnesses: readonly HarnessOverview[], harnessId: string, modelId: string, price: ModelPrice): readonly HarnessOverview[] {
  return harnesses.map((h) => (h.descriptor.harness_id !== harnessId ? h : {
    ...h,
    descriptor: { ...h.descriptor, models: h.descriptor.models.map((m) => (m.id === modelId ? { ...m, price_per_mtok: price } : m)) },
  }));
}

/** One model's API price per million tokens: as shipped, or the user's own. */
function ModelPriceRow(props: { readonly harnessId: string; readonly modelId: string; readonly label: string; readonly price: ModelPrice | null | undefined; readonly client: Pick<PlansApiClient, 'saveModelPrice'>; readonly onSaved: ModelPriceSaved | undefined }): ReactElement {
  const { harnessId, modelId, label, client, onSaved } = props;
  const [price, setPrice] = useState<ModelPrice | null | undefined>(props.price);
  const [draft, setDraft] = useState<RateDraft>(() => rateDraft(props.price));
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState<boolean>(false);
  const dirty = JSON.stringify(draft) !== JSON.stringify(rateDraft(price));
  const { t } = useI18n();
  const save = async (): Promise<void> => {
    const input = Number(draft.input.trim());
    const output = Number(draft.output.trim());
    const cached = draft.cached.trim() === '' ? null : Number(draft.cached.trim());
    const bad = (n: number | null): boolean => n !== null && (!Number.isFinite(n) || n < 0);
    if (draft.input.trim() === '' || draft.output.trim() === '' || bad(input) || bad(output) || bad(cached)) {
      setError(t('plansPrices.badRate'));
      return;
    }
    setSaving(true);
    setError(null);
    try {
      const stored = await client.saveModelPrice(harnessId, modelId, { input, output, cached_input: cached });
      setPrice(stored);
      setDraft(rateDraft(stored));
      onSaved?.(harnessId, modelId, stored);
    } catch (err: unknown) {
      setError(errorText(err, t('plansPrices.priceSaveFailed')));
    } finally {
      setSaving(false);
    }
  };
  const rate = (key: keyof RateDraft, aria: string): ReactElement => (
    <Input
      type="number" min={0} step={0.01} value={draft[key]} ariaLabel={`${label} ${aria}`} ariaInvalid={error !== null}
      testId={`model-price-${modelId}-${key}`} className="h-7 w-20 text-xs tabular-nums" placeholder="—"
      onChange={(e): void => { const text = e.target.value; setDraft((prev) => ({ ...prev, [key]: text })); setError(null); }}
    />
  );
  return (
    <li data-testid={`model-price-${harnessId}-${modelId}`} className="flex flex-wrap items-center gap-2 text-xs">
      <span className="w-44 truncate text-foreground" title={modelId}>{label}</span>
      {rate('input', t('plansPrices.rate.input'))}
      {rate('output', t('plansPrices.rate.output'))}
      {rate('cached', t('plansPrices.rate.cached'))}
      {price == null ? (
        <span className="text-muted-foreground">{t('consumption.notPriced')}</span>
      ) : (
        <Badge tone={price.source === 'user' ? 'accent' : 'neutral'}>
          <span className="tabular-nums">{`${t(price.source === 'user' ? 'plansPrices.yours' : 'plansPrices.providerList')}${price.effective_date == null ? '' : ` · ${price.effective_date}`}`}</span>
        </Badge>
      )}
      {dirty ? <Button type="button" size="sm" variant="secondary" testId={`model-price-${modelId}-save`} disabled={saving} onClick={(): void => { void save(); }}>{t('plans.save')}</Button> : null}
      {error !== null ? <span role="alert" className="text-status-error">{error}</span> : null}
    </li>
  );
}

/** Each CLI's model prices per million tokens (input, output, cached input). */
export function ModelPriceCatalogEditor(props: { readonly harnesses: readonly HarnessOverview[]; readonly client: Pick<PlansApiClient, 'saveModelPrice'>; readonly onSaved?: ModelPriceSaved | undefined }): ReactElement {
  const { harnesses, client, onSaved } = props;
  const withModels = harnesses.filter((h) => h.descriptor.models.length > 0);
  const { t } = useI18n();
  return (
    <div className="flex flex-col gap-3" data-testid="model-price-editor">
      <Heading id="model-prices" title={t('plansPrices.modelTitle')} text={t('plansPrices.modelText')} />
      {withModels.map((h) => (
        <div key={h.descriptor.harness_id} className="flex flex-col gap-1.5">
          <p className="text-xs font-medium text-muted-foreground">{h.descriptor.display_name}</p>
          <ul className="flex flex-col gap-1.5">
            {h.descriptor.models.map((m) => (
              m.local === true ? (
                <li key={m.id} data-testid={`model-price-${h.descriptor.harness_id}-${m.id}`} className="flex flex-wrap items-center gap-2 text-xs">
                  <span className="w-44 truncate text-foreground" title={m.id}>{m.label}</span>
                  <span className="text-muted-foreground">{t('plansPrices.local')}</span>
                </li>
              ) : (
                <ModelPriceRow key={m.id} harnessId={h.descriptor.harness_id} modelId={m.id} label={m.label} price={m.price_per_mtok} client={client} onSaved={onSaved} />
              )
            ))}
          </ul>
        </div>
      ))}
    </div>
  );
}

interface LimitDraft { readonly sessionUsd: string; readonly artifactMb: string }

const limitDraft = (c: CostCeilingSettings | null | undefined): LimitDraft => ({
  sessionUsd: c?.max_session_billed_usd == null ? '' : String(c.max_session_billed_usd),
  artifactMb: String(c?.artifact_limit_bytes == null ? DEFAULT_ARTIFACT_LIMIT_MB : Math.round(c.artifact_limit_bytes / MB)),
});

/** The billed money a session may spend before it pauses, and the largest artifact a run may keep. */
export function CostLimitsEditor(props: { readonly workerClient: Pick<WorkerApiClient, 'getSettings' | 'patchSettings'> }): ReactElement {
  const { workerClient } = props;
  const [stored, setStored] = useState<CostCeilingSettings | null>(null);
  const [draft, setDraft] = useState<LimitDraft>(() => limitDraft(null));
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState<boolean>(false);
  const { t } = useI18n();
  useEffect((): (() => void) => {
    let live = true;
    workerClient.getSettings().then((s) => {
      if (!live) return;
      setStored(s.cost_limits ?? null);
      setDraft(limitDraft(s.cost_limits));
    }, (): void => { if (live) setError(translate(getLocale(), 'plansPrices.settingsReadFailed')); });
    return (): void => { live = false; };
  }, [workerClient]);
  const dirty = JSON.stringify(draft) !== JSON.stringify(limitDraft(stored));
  const save = async (): Promise<void> => {
    const usd = draft.sessionUsd.trim() === '' ? null : Number(draft.sessionUsd.trim());
    const mb = Number(draft.artifactMb.trim());
    if (usd !== null && (!Number.isFinite(usd) || usd <= 0)) { setError(t('plansPrices.badSessionLimit')); return; }
    if (!Number.isInteger(mb) || mb < 1) { setError(t('plansPrices.badArtifactLimit')); return; }
    setSaving(true);
    setError(null);
    try {
      const next = await workerClient.patchSettings({ cost_limits: { ...stored, max_session_billed_usd: usd, artifact_limit_bytes: mb * MB } });
      setStored(next.cost_limits ?? null);
      setDraft(limitDraft(next.cost_limits));
    } catch (err: unknown) {
      setError(errorText(err, t('plansPrices.limitsSaveFailed')));
    } finally {
      setSaving(false);
    }
  };
  return (
    <div className="flex flex-col gap-3" data-testid="cost-limits-editor">
      <Heading id="cost-limits" title={t('plansPrices.limitsTitle')} text={t('plansPrices.limitsText')} />
      <label className="flex items-center gap-2 text-xs text-foreground">
        <span className="w-40">{t('plansPrices.sessionLimit')}</span>
        <Input type="number" min={0} step={1} value={draft.sessionUsd} placeholder={t('plansPrices.noneLimit')} ariaLabel={t('plansPrices.sessionLimitLabel')} ariaInvalid={error !== null} testId="cost-limit-session-usd" className="h-8 w-24 text-xs tabular-nums" onChange={(e): void => { const text = e.target.value; setDraft((p) => ({ ...p, sessionUsd: text })); setError(null); }} />
        <span className="text-muted-foreground">{t('plansPrices.dollarsBilled')}</span>
      </label>
      <label className="flex items-center gap-2 text-xs text-foreground">
        <span className="w-40">{t('plansPrices.artifactLimit')}</span>
        <Input type="number" min={1} step={1} value={draft.artifactMb} ariaLabel={t('plansPrices.artifactLimitLabel')} ariaInvalid={error !== null} testId="cost-limit-artifact-mb" className="h-8 w-24 text-xs tabular-nums" onChange={(e): void => { const text = e.target.value; setDraft((p) => ({ ...p, artifactMb: text })); setError(null); }} />
        <span className="text-muted-foreground">{t('plansPrices.mbPerFile')}</span>
      </label>
      {dirty ? <div><Button type="button" size="sm" variant="secondary" testId="cost-limits-save" disabled={saving} onClick={(): void => { void save(); }}>{t('plans.save')}</Button></div> : null}
      {error !== null ? <p role="alert" className="text-xs text-status-error">{error}</p> : null}
    </div>
  );
}

/** Plans and prices, shown on the Plans page (Settings links to it). */
export default function PlansPricesSection(props: SettingsSectionProps): ReactElement {
  const { onDirtyChange } = props;
  const { harnesses, workerClient, plansClient } = useContext(SettingsClientsContext);
  const storeHarnesses = useAgentRosterStore((s) => s.harnesses);
  const resolvedHarnesses = harnesses ?? storeHarnesses;
  const client = useMemo(
    () => plansClient ?? (workerClient == null ? null : createPlansApiClient(resolveApiBaseUrl())),
    [plansClient, workerClient],
  );
  const [revision, setRevision] = useState<number>(0);
  const [nowUtcMs] = useState<number>(() => Date.now());
  const { t } = useI18n();
  // Each editor saves on its own; nothing here is held back from a section switch.
  useEffect((): void => { onDirtyChange(false); }, [onDirtyChange]);
  if (client === null) return <p className="text-xs text-muted-foreground">{t('plansPrices.fromDaemon')}</p>;
  return (
    <div className="flex flex-col gap-10">
      <section data-testid="settings-section-plan-prices" aria-labelledby="settings-section-plan-prices-heading">
        <PlanPricesEditor client={client} harnesses={resolvedHarnesses} onSaved={(): void => { setRevision((r) => r + 1); }} />
      </section>
      <section data-testid="settings-section-plan-worth" aria-labelledby="settings-section-plan-worth-heading">
        {/* Read again from scratch after the plan prices are saved. */}
        <PlanWorthView key={revision} client={client} harnesses={resolvedHarnesses} nowUtcMs={nowUtcMs} />
      </section>
      <section data-testid="settings-section-model-prices" aria-labelledby="settings-section-model-prices-heading">
        <ModelPriceCatalogEditor
          harnesses={resolvedHarnesses} client={client}
          onSaved={(h, m, price): void => { useAgentRosterStore.setState((s) => ({ harnesses: withModelPrice(s.harnesses, h, m, price) })); }}
        />
      </section>
      {workerClient != null ? (
        <section data-testid="settings-section-cost-limits" aria-labelledby="settings-section-cost-limits-heading">
          <CostLimitsEditor workerClient={workerClient} />
        </section>
      ) : null}
    </div>
  );
}
