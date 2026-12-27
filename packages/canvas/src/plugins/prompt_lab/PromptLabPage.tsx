import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentId, EntityVersionSummary, LabAdoptResponse, LabLimitKind, LimitHoldReason, LabCancelResponse, LabCase, LabExperiment, LabExperimentId, LabExperimentSummary, LabExperimentView, LabJudgeRequest, LabLimits, LabMark, LabPreflight, LabRubric, LabRunEvent, LabStartRequest, LabStartResponse, LabVariantId, PluginSurfaceProps, PromptTarget, PromptVariant, RunId, VariantScore,
} from '@prometheon/contracts';
import {
  Button, Card, CardContent, CardFooter, CardHeader, CardTitle, ErrorBanner, Input, NativeSelect, PageHeader,
  SectionHeading, Textarea, ToggleGroup, ToggleGroupItem, formatNumber, getLocale, toast, translate, useI18n,
} from '@prometheon/ui';
import type { Locale, MessageKey } from '@prometheon/ui';
import { labDollars } from './labMoney';
import { labLabelShown } from './labLabels';
import { ExperimentMatrix, sameRef } from './ExperimentMatrix';
import { RubricEditor } from './RubricEditor';
import { ScoreSummary } from './ScoreSummary';
import { PromptHistoryPanel } from './PromptHistoryPanel';
import { ExperimentReviewSection, ProposalsPanel, proposalsOf } from './ProposalsPanel';
import type { ProposalsClient } from './ProposalsPanel';

/** One prompt the lab may vary, with its current saved text. */
export interface PromptLabTarget {
  readonly key: string;
  readonly label: string;
  readonly agentId: AgentId;
  readonly agentName: string;
  readonly target: PromptTarget;
  readonly current: string;
  readonly defaultReviewer?: boolean | undefined;
}

/** What the workbench asks of the daemon; injected through `pluginUiRegistry.ts` (PLUGUI-04). With the proposal routes, the page shows the inbox. */
export interface PromptLabClient extends Partial<ProposalsClient> {
  readonly listTargets: () => Promise<readonly PromptLabTarget[]>;
  readonly listExperiments: () => Promise<readonly LabExperimentSummary[]>;
  readonly createExperiment: (exp: LabExperiment) => Promise<LabExperiment>;
  readonly getExperiment: (id: LabExperimentId) => Promise<LabExperimentView>;
  readonly putCase: (id: LabExperimentId, c: LabCase) => Promise<LabExperiment>;
  readonly deleteCase: (id: LabExperimentId, caseId: string) => Promise<LabExperiment>;
  readonly putVariant: (id: LabExperimentId, v: PromptVariant) => Promise<LabExperiment>;
  readonly deleteVariant: (id: LabExperimentId, variantId: string) => Promise<LabExperiment>;
  readonly preflight: (id: LabExperimentId) => Promise<LabPreflight>;
  readonly start: (id: LabExperimentId, req: LabStartRequest) => Promise<LabStartResponse>;
  readonly judgePreflight: (id: LabExperimentId, judgeAgentId: AgentId) => Promise<LabPreflight>;
  readonly startJudge: (id: LabExperimentId, req: LabJudgeRequest) => Promise<LabStartResponse>;
  readonly cancel: (id: LabExperimentId) => Promise<LabCancelResponse>;
  readonly putMark: (id: LabExperimentId, mark: LabMark) => Promise<LabMark>;
  readonly putRubric: (id: LabExperimentId, rubric: LabRubric | null) => Promise<LabExperiment>;
  readonly putLimits?: (id: LabExperimentId, limits: LabLimits) => Promise<LabExperiment>;
  readonly scores: (id: LabExperimentId) => Promise<readonly VariantScore[]>;
  readonly readOutput: (runId: RunId) => Promise<string>;
  readonly follow: (id: LabExperimentId, onEvent: (ev: LabRunEvent) => void, onClose: () => void) => () => void;
  readonly promptHistory: (target: PromptTarget) => Promise<readonly EntityVersionSummary[]>;
  /** With `ifMatch`, refused (409) when the definition was saved since that revision. */
  readonly restoreVersion: (target: PromptTarget, revision: number, ifMatch?: number) => Promise<void>;
  /** Writes the variant's stored text into the experiment's target prompt, as a version from the experiment. */
  readonly adoptVariant: (target: PromptTarget, experimentId: LabExperimentId, variantId: LabVariantId, shown: string) => Promise<LabAdoptResponse>;
}

export interface PromptLabPageProps extends PluginSurfaceProps {
  readonly client: PromptLabClient;
  /** Opened from an agent: its system prompt is chosen for a new experiment. */
  readonly agentId?: AgentId | undefined;
}

type DiffLine = { readonly op: ' ' | '-' | '+'; readonly text: string };

/** The lines `b` removes from and adds to `a`, by longest common subsequence. */
export function lineDiff(a: string, b: string): DiffLine[] {
  const x = a.split('\n');
  const y = b.split('\n');
  const w = y.length + 1;
  const t = new Array<number>((x.length + 1) * w).fill(0);
  const at = (i: number, j: number): number => t[i * w + j] ?? 0;
  for (let i = x.length - 1; i >= 0; i--) {
    for (let j = y.length - 1; j >= 0; j--) t[i * w + j] = x[i] === y[j] ? at(i + 1, j + 1) + 1 : Math.max(at(i + 1, j), at(i, j + 1));
  }
  const out: DiffLine[] = [];
  let i = 0;
  let j = 0;
  while (i < x.length || j < y.length) {
    if (i < x.length && j < y.length && x[i] === y[j]) { out.push({ op: ' ', text: x[i] ?? '' }); i++; j++; }
    else if (i < x.length && (j === y.length || at(i + 1, j) >= at(i, j + 1))) { out.push({ op: '-', text: x[i] ?? '' }); i++; }
    else { out.push({ op: '+', text: y[j] ?? '' }); j++; }
  }
  return out;
}

const message = (e: unknown): string => (e instanceof Error ? e.message : translate(getLocale(), 'promptLab.requestFailed'));
const say = (key: MessageKey, params?: Record<string, string>): string => translate(getLocale(), key, params);
const holdKey = (reason: LimitHoldReason): MessageKey => `agentForm.limit.${reason}`;
const limitKey = (kind: LabLimitKind): MessageKey => `promptLab.limit.${kind}`;
const runsIn = (n: number, locale: Locale): string =>
  translate(locale, n === 1 ? 'promptLab.runs.one' : 'promptLab.runs.other', { n: formatNumber(n, locale) });
const isList = (v: unknown): v is readonly unknown[] => Array.isArray(v);
/** Whether the daemon refused a start because the figures changed since the preflight shown (409 `preflight_changed`). */
const preflightChanged = (e: unknown): boolean => {
  if (typeof e !== 'object' || e === null || !('fields' in e)) return false;
  const { fields } = e;
  return isList(fields) && fields.some((f) => typeof f === 'object' && f !== null && 'code' in f && f.code === 'preflight_changed');
};
/** Whether the daemon refused because the definition changed since (409). */
const changedSince = (e: unknown): boolean => typeof e === 'object' && e !== null && 'status' in e && e.status === 409;
/** A preflight waiting for the user's confirmation; `changed` when it replaced one whose figures went stale. */
type Pending = { readonly judge: AgentId | null; readonly preflight: LabPreflight; readonly changed: boolean };
const newId = (prefix: string): string => `${prefix}_${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
const sameTarget = (a: PromptTarget, b: PromptTarget): boolean => JSON.stringify(a) === JSON.stringify(b);
const NEW = '';

export function PromptLabPage(props: PromptLabPageProps): ReactElement {
  const { client, host, agentId } = props;
  const [loaded, setLoaded] = useState<{
    readonly host: PluginSurfaceProps['host']; readonly experiments: readonly LabExperimentSummary[]; readonly targets: readonly PromptLabTarget[];
  } | null>(null);
  const [view, setView] = useState<LabExperimentView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [form, setForm] = useState({ name: '', target: '', maxRuns: '12', maxTokens: '400000' });
  const [draft, setDraft] = useState<PromptVariant>({ variant_id: NEW, label: '', text: '' });
  const [caseForm, setCaseForm] = useState({ kind: 'written', label: '', value: '' });
  const [judge, setJudge] = useState('');
  const [pending, setPending] = useState<Pending | null>(null);
  const [live, setLive] = useState(false);
  const [progress, setProgress] = useState({ done: 0, total: 0, paused: '' });
  const [scoresState, setScoresState] = useState<{
    readonly id: LabExperimentId; readonly status: 'loading' | 'ready' | 'error'; readonly rows: readonly VariantScore[]; readonly error: string | null;
  } | null>(null);
  const [limitsDraft, setLimitsDraft] = useState({ maxRuns: '12', maxTokens: '400000' });
  const scoreSeqRef = useRef(0);
  const [historyKey, setHistoryKey] = useState(0);
  const [inboxTick, setInboxTick] = useState(0);
  const bumpInbox = useCallback((): void => { setInboxTick((n) => n + 1); }, []);
  const proposals = useMemo(() => proposalsOf(client), [client]);
  const { locale, t } = useI18n();

  const attempt = (work: () => Promise<void>): void => {
    setError(null);
    work().catch((e: unknown) => { setError(message(e)); });
  };
  // Scores are read again after each change that moves them; newest response wins.
  const loadScores = useCallback((expId: LabExperimentId): void => {
    const seq = ++scoreSeqRef.current;
    setScoresState((prev) => ({ id: expId, status: 'loading', rows: prev?.id === expId ? prev.rows : [], error: null }));
    client.scores(expId).then(
      (rows) => { if (seq === scoreSeqRef.current) setScoresState({ id: expId, status: 'ready', rows, error: null }); },
      (e: unknown) => { if (seq === scoreSeqRef.current) setScoresState({ id: expId, status: 'error', rows: [], error: message(e) }); },
    );
  }, [client]);
  const refresh = async (expId: LabExperimentId): Promise<void> => {
    const next = await client.getExperiment(expId);
    setView(next);
    setLimitsDraft({
      maxRuns: String(next.experiment.limits.max_runs),
      maxTokens: next.experiment.limits.max_estimated_tokens == null ? '' : String(next.experiment.limits.max_estimated_tokens),
    });
    loadScores(expId);
  };

  // A new host means another open project: read its experiments again.
  useEffect(() => {
    let on = true;
    Promise.all([client.listExperiments(), client.listTargets()]).then(
      ([experiments, targets]) => {
        if (!on) return;
        setLoaded({ host, experiments, targets });
        setView(null);
        const mine = targets.find((x) => x.agentId === agentId && x.target.kind === 'agent_system_prompt');
        if (mine !== undefined) setForm((f) => ({ ...f, target: mine.key }));
      },
      (e: unknown) => { if (on) setError(message(e)); },
    );
    return (): void => { on = false; };
  }, [client, host, agentId]);
  /** Reads the current texts again after a version was written, and the history with them. */
  const reread = (): void => attempt(async () => {
    const fresh = await client.listTargets();
    setLoaded((l) => l && { ...l, targets: fresh });
    setHistoryKey((k) => k + 1);
  });

  const id = view?.experiment.experiment_id ?? null;
  const running = live || view?.running === true;
  useEffect(() => {
    if (id === null || !running) return undefined;
    const done = new Set<string>();
    const reScore = (): void => { loadScores(id); };
    return client.follow(id, (ev) => {
      if (ev.kind === 'paused') {
        setProgress((p) => ({ ...p, paused: say('promptLab.pausedHeld', { reason: say(holdKey(ev.reason)) }) }));
      } else if (ev.kind === 'finished') {
        setLive(false);
        reScore();
      } else {
        if (ev.kind === 'verdict_recorded') {
          done.add(ev.verdict.judge_run_id);
          setView((v) => v && { ...v, verdicts: [...v.verdicts.filter((x) => x.judge_run_id !== ev.verdict.judge_run_id), ev.verdict] });
        } else {
          const c = ev.cell;
          if (c.status.kind !== 'queued' && c.status.kind !== 'running') done.add(`${c.cell.case_id}/${JSON.stringify(c.cell.arm)}`);
          setView((v) => v && { ...v, cells: [...v.cells.filter((x) => !sameRef(x.cell, c.cell)), c] });
        }
        setProgress((p) => ({ ...p, done: done.size, paused: '' }));
      }
    }, () => {
      // The daemon closes the feed once the experiment ended: read what it kept.
      setLive(false);
      client.getExperiment(id).then(setView, (e: unknown) => { setError(message(e)); });
      reScore();
    });
  }, [client, id, running, loadScores]);

  const experiments = loaded?.host === host ? loaded.experiments : [];
  const targets = loaded?.host === host ? loaded.targets : [];
  const exp = view?.experiment ?? null;
  const current = exp === null ? undefined : targets.find((x) => sameTarget(x.target, exp.target));
  const judges = targets.filter((x) => x.target.kind === 'agent_system_prompt');
  const busy = running || pending !== null;
  const experimentFinished = !running && (view?.cells.some((c) => c.status.kind === 'succeeded' || c.status.kind === 'failed') ?? false);

  const create = (): void => attempt(async () => {
    const target = targets.find((x) => x.key === form.target);
    if (target === undefined) throw new Error(say('promptLab.pickTarget'));
    const made = await client.createExperiment({
      experiment_id: newId('exp'), name: form.name.trim() || target.label, target: target.target, variants: [], cases: [],
      scoring: { kind: 'checks_only' }, limits: { max_runs: Number(form.maxRuns), max_estimated_tokens: Number(form.maxTokens) },
      created_at_utc_ms: Date.now(),
    });
    const listed = await client.listExperiments();
    setLoaded((l) => l && { ...l, experiments: listed });
    await refresh(made.experiment_id);
  });
  const edit = (work: (id: LabExperimentId) => Promise<LabExperiment>): void => attempt(async () => {
    if (id === null) return;
    // An edit can drop stored outputs, marks and verdicts on the server: read them all again.
    await work(id);
    await refresh(id);
  });
  const adopt = (variantId: string): void => attempt(async () => {
    const variant = exp?.variants.find((v) => v.variant_id === variantId);
    if (exp === null || variant === undefined) return;
    const target = exp.target;
    if (current === undefined) throw new Error(say('promptLab.targetGone'));
    let adopted: LabAdoptResponse;
    try { adopted = await client.adoptVariant(target, exp.experiment_id, variant.variant_id, current.current); } catch (e: unknown) {
      if (!changedSince(e)) throw e;
      reread();
      throw new Error(say('promptLab.changedSinceLoad'), { cause: e });
    }
    const { before, after, changed } = adopted;
    if (!changed) { toast.info(say('promptLab.alreadyCurrent')); return; }
    reread();
    // Undo restores the version before only while nothing was saved after this one.
    const undo = (back: number): void => attempt(async () => {
      try { await client.restoreVersion(target, back, after); } catch (e: unknown) {
        if (!changedSince(e)) throw e;
        throw new Error(say('promptLab.changedSinceUse'), { cause: e });
      }
      reread();
    });
    toast.success(say('promptLab.nowCurrent', { label: labLabelShown(variant.label, getLocale()) }), before == null ? {} : {
      action: { label: say('promptLab.undo'), onClick: (): void => { undo(before); } },
    });
  });
  const confirm = (p: Pending): void => attempt(async () => {
    if (id === null) return;
    const hash = p.preflight.preflight_hash;
    try {
      if (p.judge === null) await client.start(id, { confirmed_preflight_hash: hash });
      else await client.startJudge(id, { judge_agent_id: p.judge, confirmed_preflight_hash: hash });
    } catch (e: unknown) {
      if (!preflightChanged(e)) throw e;
      // The figures changed since they were shown: show the new ones, never the stale card.
      const fresh = p.judge === null ? await client.preflight(id) : await client.judgePreflight(id, p.judge);
      setPending({ judge: p.judge, preflight: fresh, changed: true });
      return;
    }
    setProgress({ done: 0, total: p.preflight.runs.length + p.preflight.judge_runs, paused: '' });
    setPending(null);
    setLive(true);
  });

  return (
    <div className="space-y-6" data-testid="prompt-lab">
      <PageHeader title={t('promptLab.title')} description={t('promptLab.description')} />
      <ErrorBanner messages={error === null ? [] : [error]} onDismiss={(): void => { setError(null); }} testId="lab-error" />
      {proposals === null ? null : <ProposalsPanel {...props} client={proposals} reloadKey={inboxTick} onSettled={reread} />}
      <div className="grid grid-cols-[1fr_auto] items-end gap-3">
        <NativeSelect id="lab-experiment" label={t('promptLab.experiment')} value={id ?? NEW} placeholder={t('promptLab.chooseExperiment')} testId="lab-experiment" disabled={running}
          options={experiments.map((e) => ({ value: e.experiment_id, label: e.running ? t('promptLab.experimentRunningLabel', { name: e.name }) : e.name }))}
          onChange={(v): void => { setPending(null); attempt(() => refresh(v)); }} />
      </div>
      <div className="grid grid-cols-[2fr_3fr_1fr_1fr_auto] items-end gap-3">
        <Input ariaLabel={t('promptLab.experimentName')} placeholder={t('promptLab.newExperimentName')} value={form.name} disabled={running} onChange={(e): void => { setForm({ ...form, name: e.target.value }); }} />
        <NativeSelect id="lab-target" label={t('promptLab.promptToVary')} value={form.target} placeholder={t('promptLab.promptToVaryPlaceholder')} testId="lab-target" disabled={running}
          options={targets.map((x) => ({ value: x.key, label: x.label }))} onChange={(v): void => { setForm({ ...form, target: v }); }} />
        <Input type="number" ariaLabel={t('promptLab.mostRuns')} min={1} value={form.maxRuns} className="tabular-nums" disabled={running} onChange={(e): void => { setForm({ ...form, maxRuns: e.target.value }); }} />
        <Input type="number" ariaLabel={t('promptLab.mostTokens')} min={1000} value={form.maxTokens} className="tabular-nums" disabled={running} onChange={(e): void => { setForm({ ...form, maxTokens: e.target.value }); }} />
        <Button variant="secondary" testId="lab-create" disabled={running} onClick={create}>{t('promptLab.newExperiment')}</Button>
      </div>

      {exp !== null ? (
        <>
          <section className="space-y-3">
            <SectionHeading title={t('promptLab.variants')} count={exp.variants.length} />
            <NativeSelect id="lab-variant" label={t('promptLab.variant')} value={draft.variant_id} disabled={busy} testId="lab-variant"
              options={[{ value: NEW, label: t('promptLab.newVariant') }, ...exp.variants.map((v) => ({ value: v.variant_id, label: labLabelShown(v.label, locale) }))]}
              onChange={(v): void => { setDraft(exp.variants.find((x) => x.variant_id === v) ?? { variant_id: NEW, label: '', text: current?.current ?? '' }); }} />
            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1">
                <p className="text-xs text-muted-foreground">{t('promptLab.currentVersion')}</p>
                <pre className="h-48 overflow-auto whitespace-pre-wrap rounded-md bg-muted/50 p-2 text-xs" data-testid="lab-current">{current?.current ?? t('promptLab.currentUnreadable')}</pre>
              </div>
              <div className="space-y-1">
                <Input ariaLabel={t('promptLab.variantLabel')} placeholder={t('promptLab.variantLabel')} value={draft.label} disabled={busy} onChange={(e): void => { setDraft({ ...draft, label: e.target.value }); }} />
                <Textarea ariaLabel={t('promptLab.variantText')} rows={7} value={draft.text} disabled={busy} testId="lab-draft" onChange={(e): void => { setDraft({ ...draft, text: e.target.value }); }} />
              </div>
            </div>
            <pre className="max-h-40 overflow-auto rounded-md bg-muted/50 p-2 text-xs" data-testid="lab-diff">
              {lineDiff(current?.current ?? '', draft.text).filter((l) => l.op !== ' ').map((l, i) => (
                <div key={i} className={l.op === '+' ? 'text-status-success' : 'text-status-error'}>{`${l.op} ${l.text}`}</div>
              ))}
            </pre>
            <div className="flex gap-2">
              <Button variant="secondary" disabled={busy || draft.text.trim() === ''} testId="lab-save-variant" onClick={(): void => {
                const v = { ...draft, variant_id: draft.variant_id || newId('var'), label: draft.label.trim() || `Variant ${String(exp.variants.length + 1)}` };
                edit((eid) => client.putVariant(eid, v));
                setDraft(v);
              }}>{t('promptLab.saveVariant')}</Button>
              {draft.variant_id !== NEW ? <Button variant="ghost" disabled={busy} onClick={(): void => {
                edit((eid) => client.deleteVariant(eid, draft.variant_id));
                setDraft({ variant_id: NEW, label: '', text: '' });
              }}>{t('promptLab.removeVariant')}</Button> : null}
            </div>
          </section>

          <section className="space-y-3">
            <SectionHeading title={t('promptLab.history')} />
            <PromptHistoryPanel client={client} targets={[exp.target]} reloadKey={historyKey} onRestored={reread} />
          </section>

          <section className="space-y-3">
            <SectionHeading title={t('promptLab.cases')} count={exp.cases.length} />
            {exp.cases.map((c) => (
              <div key={c.case_id} className="flex items-center gap-2 text-sm">
                <span className="font-medium">{labLabelShown(c.label, locale)}</span>
                <span className="truncate text-muted-foreground">{c.input.kind === 'written' ? c.input.text : t('promptLab.recordedRunId', { id: c.input.invocation_id })}</span>
                <Button size="xs" variant="ghost" disabled={busy} className="ml-auto" onClick={(): void => { edit((eid) => client.deleteCase(eid, c.case_id)); }}>{t('plansPrices.remove')}</Button>
              </div>
            ))}
            <div className="grid grid-cols-[auto_1fr_2fr_auto] items-start gap-2">
              <ToggleGroup value={caseForm.kind} ariaLabel={t('promptLab.caseKind')} onValueChange={(k): void => { setCaseForm({ ...caseForm, kind: k }); }}>
                <ToggleGroupItem value="written">{t('promptLab.write')}</ToggleGroupItem>
                <ToggleGroupItem value="recorded" testId="lab-case-recorded">{t('promptLab.recordedRun')}</ToggleGroupItem>
              </ToggleGroup>
              <Input ariaLabel={t('promptLab.caseLabel')} placeholder={t('promptLab.caseLabel')} value={caseForm.label} disabled={busy} onChange={(e): void => { setCaseForm({ ...caseForm, label: e.target.value }); }} />
              {caseForm.kind === 'written'
                ? <Textarea ariaLabel={t('promptLab.caseText')} rows={2} value={caseForm.value} disabled={busy} onChange={(e): void => { setCaseForm({ ...caseForm, value: e.target.value }); }} />
                : <Input ariaLabel={t('promptLab.recordedId')} placeholder={t('promptLab.recordedIdPlaceholder')} value={caseForm.value} disabled={busy} onChange={(e): void => { setCaseForm({ ...caseForm, value: e.target.value }); }} />}
              <Button variant="secondary" disabled={busy || caseForm.value.trim() === ''} testId="lab-add-case" onClick={(): void => {
                const value = caseForm.value.trim();
                const input: LabCase['input'] = caseForm.kind === 'written' ? { kind: 'written', text: value } : { kind: 'recorded_invocation', invocation_id: value };
                edit((eid) => client.putCase(eid, { case_id: newId('case'), label: caseForm.label.trim() || `Case ${String(exp.cases.length + 1)}`, input }));
                setCaseForm({ ...caseForm, label: '', value: '' });
              }}>{t('promptLab.addCase')}</Button>
            </div>
          </section>

          {pending !== null ? (
            <Preflight value={pending} limits={exp.limits} onBack={(): void => { setPending(null); }} onConfirm={(): void => { confirm(pending); }} />
          ) : running ? (
            <div className="flex items-center gap-3 text-sm" role="status" data-testid="lab-progress">
              <span className="tabular-nums">{t('promptLab.progress', { done: formatNumber(progress.done, locale), total: formatNumber(progress.total || exp.cases.length * (exp.variants.length + 1), locale) })}</span>
              {progress.paused !== '' ? <span className="text-status-warning">{progress.paused}</span> : null}
              <Button variant="outline" testId="lab-cancel" onClick={(): void => { attempt(async () => { if (id !== null) await client.cancel(id); }); }}>{t('ui.common.cancel')}</Button>
            </div>
          ) : (
            <div className="flex items-end gap-3">
              <Button variant="primary" testId="lab-run" onClick={(): void => { attempt(async () => { if (id !== null) setPending({ judge: null, preflight: await client.preflight(id), changed: false }); }); }}>{t('promptLab.runExperiment')}</Button>
              <NativeSelect id="lab-judge" label={t('promptLab.judge')} value={judge} placeholder={t('promptLab.chooseJudge')} testId="lab-judge-agent"
                options={judges.map((x) => ({ value: x.agentId, label: x.agentName }))} onChange={setJudge} />
              <Button variant="secondary" disabled={judge === ''} testId="lab-judge" onClick={(): void => {
                attempt(async () => { if (id !== null) setPending({ judge, preflight: await client.judgePreflight(id, judge), changed: false }); });
              }}>{t('promptLab.askJudge')}</Button>
            </div>
          )}
          {client.putLimits !== undefined ? (
            <section className="space-y-3" data-testid="lab-limits-editor">
              <SectionHeading title={t('plansPrices.limitsTitle')} />
              <div className="grid grid-cols-[1fr_1fr_auto] items-end gap-3">
                <Input type="number" ariaLabel={t('promptLab.editMostRuns')} min={1} value={limitsDraft.maxRuns} className="tabular-nums" disabled={busy}
                  testId="lab-limits-max-runs" onChange={(e): void => { setLimitsDraft({ ...limitsDraft, maxRuns: e.target.value }); }} />
                <Input type="number" ariaLabel={t('promptLab.editMostTokens')} min={1} placeholder={t('promptLab.noTokenCap')} value={limitsDraft.maxTokens} className="tabular-nums" disabled={busy}
                  testId="lab-limits-max-tokens" onChange={(e): void => { setLimitsDraft({ ...limitsDraft, maxTokens: e.target.value }); }} />
                <Button variant="secondary" testId="lab-save-limits"
                  disabled={busy || !Number.isInteger(Number(limitsDraft.maxRuns)) || Number(limitsDraft.maxRuns) < 1 || (limitsDraft.maxTokens.trim() !== '' && (!Number.isInteger(Number(limitsDraft.maxTokens)) || Number(limitsDraft.maxTokens) < 1))}
                  onClick={(): void => {
                    const putLimits = client.putLimits;
                    if (putLimits === undefined) return;
                    const maxTokens = limitsDraft.maxTokens.trim();
                    edit((eid) => putLimits(eid, {
                      ...exp.limits,
                      max_runs: Number(limitsDraft.maxRuns),
                      ...(maxTokens === '' ? { max_estimated_tokens: null } : { max_estimated_tokens: Number(maxTokens) }),
                    }));
                  }}>{t('promptLab.saveLimits')}</Button>
              </div>
            </section>
          ) : null}
          <RubricEditor key={id} rubric={exp.rubric ?? null} disabled={busy} hasVerdicts={(view?.verdicts.length ?? 0) > 0} onSave={(r): void => { edit((eid) => client.putRubric(eid, r)); }} />
          <ScoreSummary
            scores={scoresState?.id === id ? scoresState.rows : []}
            variants={exp.variants}
            rubric={exp.rubric ?? null}
            loading={scoresState?.id === id && scoresState.status === 'loading'}
            error={scoresState?.id === id && scoresState.status === 'error' ? scoresState.error : null}
          />
                    <ExperimentMatrix view={view ?? { experiment: exp, cells: [], marks: [], verdicts: [], running }} disabled={running} readOutput={client.readOutput} onAdopt={adopt}
            agentName={(who): string => targets.find((x) => x.agentId === who)?.agentName ?? who}
            onMark={(cell, mark): void => attempt(async () => {
              if (id === null) return;
              const saved = await client.putMark(id, { cell, mark, note: null, marked_at_utc_ms: Date.now() });
              setView((v) => v && { ...v, marks: [...v.marks.filter((m) => !sameRef(m.cell, cell)), saved] });
              loadScores(id);
            })} />
          {proposals !== null && experimentFinished ? (
            <ExperimentReviewSection
              key={`review:${exp.experiment_id}`}
              client={proposals}
              experimentId={exp.experiment_id}
              reviewers={judges}
              disabled={busy}
              refreshTick={host.refreshTick}
              onReviewFinished={bumpInbox}
            />
          ) : null}
        </>
      ) : null}
    </div>
  );
}

function Preflight(props: {
  readonly value: Pending;
  readonly limits: LabExperiment['limits'];
  readonly onBack: () => void;
  readonly onConfirm: () => void;
}): ReactElement {
  const { preflight: p, judge, changed } = props.value;
  const { limits } = props;
  const total = p.runs.length + p.judge_runs;
  const past = p.estimated_from_past_runs ?? 0;
  const { locale, t } = useI18n();
  const n = (v: number): string => formatNumber(v, locale);
  const cap = [
    runsIn(limits.max_runs, locale),
    limits.max_estimated_tokens == null ? null : t('promptLab.tokens', { n: n(limits.max_estimated_tokens) }),
    limits.max_estimated_cost_usd == null ? null : labDollars(limits.max_estimated_cost_usd, locale, 2),
    limits.run_timeout_secs == null ? null : t('promptLab.secsPerRun', { n: n(limits.run_timeout_secs) }),
  ].filter((x) => x !== null).join(', ');
  return (
    <Card testId="lab-preflight">
      <CardHeader><CardTitle>{t(judge === null ? 'promptLab.beforeExperiment' : 'promptLab.beforeJudge')}</CardTitle></CardHeader>
      <CardContent className="space-y-1.5 text-sm">
        {changed ? <p role="status" className="text-status-warning" data-testid="lab-preflight-changed">{t('promptLab.figuresChangedCheck')}</p> : null}
        {judge !== null ? <p className="tabular-nums" data-testid="lab-preflight-judge">{t('promptLab.judgeAdds', { runs: runsIn(p.judge_runs, locale) })}</p> : null}
        <p className="tabular-nums" data-testid="lab-preflight-runs">{t('promptLab.runSplit', { runs: runsIn(total, locale), prompt: n(p.runs.length), judge: n(p.judge_runs) })}</p>
        {p.runs_per_plan.map((r) => (
          <p key={`${r.harness_id}-${r.plan_label ?? ''}`} className="tabular-nums">
            <span className="font-mono">{r.harness_id}</span>{r.plan_label == null ? '' : ` · ${r.plan_label}`} · {runsIn(r.runs, locale)}
          </p>
        ))}
        <p className="tabular-nums">{t(past > 0 ? 'promptLab.estTokensPast' : 'promptLab.estTokensTexts', { input: n(p.estimated_tokens.input_tokens), output: n(p.estimated_tokens.output_tokens), past: n(past) })}</p>
        <p className="tabular-nums">{p.estimated_cost_usd == null ? t('promptLab.estCostUnknownSome') : t('promptLab.estCost', { value: labDollars(p.estimated_cost_usd, locale, 4) })}</p>
        <p className="tabular-nums">{t('promptLab.limitsAtMost', { cap })}</p>
        {p.exceeded_limits.length > 0 ? (
          <p role="alert" className="text-status-error">{t('promptLab.overLimits', { limits: p.exceeded_limits.map((k) => t(limitKey(k))).join(', ') })}</p>
        ) : null}
        <p className="text-muted-foreground">{t('promptLab.labRunsCount')}</p>
      </CardContent>
      <CardFooter className="justify-end gap-2">
        <Button variant="ghost" onClick={props.onBack}>{t('promptLab.back')}</Button>
        <Button variant="primary" disabled={p.exceeded_limits.length > 0} testId="lab-confirm" onClick={props.onConfirm}>{t('promptLab.start', { runs: runsIn(total, locale) })}</Button>
      </CardFooter>
    </Card>
  );
}
