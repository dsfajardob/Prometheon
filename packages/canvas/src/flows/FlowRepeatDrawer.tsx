import { useId, useMemo, useRef, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import {
  BREAK_RULES_MAX,
  FAILED_ROUNDS_IN_A_ROW_MAX,
  REPEAT_DEFAULT_MAX_ROUNDS,
  nodeContracts,
  repeatProblems,
} from '@prometheon/contracts';
import type {
  AgentId,
  AgentProfile,
  FlowRepeat,
  OnFailedStep,
  RepeatMode,
  RepeatProblem,
  RuleEnds,
  ValidationDiagnostic,
} from '@prometheon/contracts';
import { useFlowGraphStore } from '@prometheon/domain';
import {
  Button,
  DrawerShell,
  Field,
  FieldDescription,
  FieldErrorText,
  FieldLabel,
  Icon,
  Input,
  SectionHeading,
  part,
  Select,
  SelectItem,
  ToggleGroup,
  ToggleGroupItem,
  formatNumber,
  getLocale,
  translate,
  useI18n,
} from '@prometheon/ui';
import { breakRuleDiagnostics, formatRepeatProblem } from '../session/repeatProblemWords';

export interface FlowRepeatDrawerProps {
  /** The agents the flow's nodes name, to check the names a break rule reads. */
  readonly agents: readonly AgentProfile[];
}

type Unit = 'seconds' | 'minutes' | 'hours';
const UNITS: readonly Unit[] = ['seconds', 'minutes', 'hours'];
const UNIT_SECS: Readonly<Record<Unit, number>> = { seconds: 1, minutes: 60, hours: 3_600 };
/** The number "Rounds" starts with. */
const DEFAULT_COUNT = 2;
/** Problems of a rule shown under its reason; every other one is shown under its condition. */
const REASON_CODES: ReadonlySet<string> = new Set(['break_rule_reason_too_long', 'break_rule_reason_name']);

interface RuleDraft {
  readonly key: number;
  readonly when: string;
  readonly ends: RuleEnds;
  readonly reason: string;
}

/** The form as typed: numbers stay text until they are saved. */
interface Draft {
  readonly mode: RepeatMode['kind'];
  readonly count: string;
  readonly maxRounds: string;
  readonly wait: string;
  readonly waitUnit: Unit;
  readonly onFailedStep: OnFailedStep;
  readonly rules: readonly RuleDraft[];
  readonly timeLimit: string;
  readonly timeUnit: Unit;
  readonly tokens: string;
}

/** A number of seconds as an amount in the largest unit that holds it whole. */
function splitSecs(secs: number | null, fallback: Unit): { readonly amount: string; readonly unit: Unit } {
  if (secs === null) return { amount: '', unit: fallback };
  const unit: Unit = secs % 3_600 === 0 ? 'hours' : secs % 60 === 0 ? 'minutes' : 'seconds';
  return { amount: String(secs / UNIT_SECS[unit]), unit };
}

function toDraft(repeat: FlowRepeat | null | undefined): Draft {
  const mode: RepeatMode = repeat?.mode ?? { kind: 'once' };
  const delay = repeat?.delay_secs ?? 0;
  const wait = splitSecs(delay > 0 ? delay : null, 'minutes');
  const time = splitSecs(repeat?.max_duration_ms != null ? repeat.max_duration_ms / 1_000 : null, 'hours');
  return {
    mode: mode.kind,
    count: String(mode.kind === 'rounds' ? mode.count : DEFAULT_COUNT),
    maxRounds: String(mode.kind === 'until_stopped' ? mode.max_rounds : REPEAT_DEFAULT_MAX_ROUNDS),
    wait: wait.amount,
    waitUnit: wait.unit,
    onFailedStep: repeat?.on_failed_step ?? 'wait_for_me',
    rules: (repeat?.rules ?? []).map((rule, key) => ({ key, when: rule.when, ends: rule.ends, reason: rule.reason ?? '' })),
    timeLimit: time.amount,
    timeUnit: time.unit,
    tokens: repeat?.max_tokens != null ? String(repeat.max_tokens) : '',
  };
}

/** A field's number, never below 0; `null` when the field is empty. */
function amountOf(text: string): number | null {
  const value = Number(text.trim());
  return text.trim() === '' || !Number.isFinite(value) ? null : Math.max(0, value);
}

/** A number of rounds: a whole number of at least 1, else `fallback` (the field cannot be emptied). */
function roundsOf(text: string, fallback: number): number {
  const value = amountOf(text);
  return value !== null && value >= 1 ? Math.round(value) : fallback;
}

function fromDraft(draft: Draft): FlowRepeat {
  const repeats = draft.mode !== 'once';
  const mode: RepeatMode =
    draft.mode === 'rounds' ? { kind: 'rounds', count: roundsOf(draft.count, DEFAULT_COUNT) }
      : draft.mode === 'until_stopped' ? { kind: 'until_stopped', max_rounds: roundsOf(draft.maxRounds, REPEAT_DEFAULT_MAX_ROUNDS) }
        : { kind: 'once' };
  const wait = repeats ? amountOf(draft.wait) : null;
  const time = amountOf(draft.timeLimit);
  const tokens = amountOf(draft.tokens);
  const rules = draft.rules.map((rule) => ({
    when: rule.when.trim(),
    ends: rule.ends,
    ...(rule.reason.trim() !== '' ? { reason: rule.reason.trim() } : {}),
  }));
  return {
    mode,
    ...(wait !== null && wait > 0 ? { delay_secs: Math.round(wait * UNIT_SECS[draft.waitUnit]) } : {}),
    ...(repeats && draft.onFailedStep !== 'wait_for_me' ? { on_failed_step: draft.onFailedStep } : {}),
    ...(rules.length > 0 ? { rules } : {}),
    ...(time !== null ? { max_duration_ms: Math.round(time * UNIT_SECS[draft.timeUnit] * 1_000) } : {}),
    ...(tokens !== null ? { max_tokens: Math.round(tokens) } : {}),
  };
}

/** What the Repeat button says beside its name: nothing for a flow that runs once. */
function repeatSummary(repeat: FlowRepeat | null | undefined): string | null {
  const mode = repeat?.mode;
  if (mode === undefined || mode.kind === 'once') return null;
  const locale = getLocale();
  if (mode.kind !== 'rounds') return translate(locale, 'flowRepeat.untilStopped');
  return translate(locale, mode.count === 1 ? 'flowRepeat.summaryRounds.one' : 'flowRepeat.summaryRounds.other', { n: formatNumber(mode.count, locale) });
}

interface AmountFieldProps {
  readonly label: string;
  readonly value: string;
  readonly onChange: (value: string) => void;
  readonly onBlur?: (() => void) | undefined;
  readonly error: string | null;
  readonly placeholder?: string | undefined;
  readonly hint?: string | undefined;
  readonly testId: string;
  /** The unit beside the number. */
  readonly children?: ReactNode;
}

function AmountField(props: AmountFieldProps): ReactElement {
  const id = useId();
  const errorId = `${id}-error`;
  return (
    <Field invalid={props.error !== null}>
      <FieldLabel htmlFor={id}>{props.label}</FieldLabel>
      <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
        <Input
          id={id}
          type="number"
          min={0}
          value={props.value}
          placeholder={props.placeholder}
          testId={props.testId}
          ariaInvalid={props.error !== null}
          ariaDescribedBy={props.error !== null ? errorId : undefined}
          onChange={(event): void => { props.onChange(event.target.value); }}
          onBlur={props.onBlur}
          className="w-28 tabular-nums"
        />
        {props.children}
      </div>
      {props.hint !== undefined ? <FieldDescription>{props.hint}</FieldDescription> : null}
      <FieldErrorText id={errorId} message={props.error} />
    </Field>
  );
}

function UnitSelect(props: { readonly label: string; readonly value: Unit; readonly onChange: (unit: Unit) => void }): ReactElement {
  const { t } = useI18n();
  return (
    <Select
      ariaLabel={props.label}
      value={props.value}
      className="w-28"
      onValueChange={(value): void => {
        const unit = UNITS.find((each) => each === value);
        if (unit !== undefined) props.onChange(unit);
      }}
    >
      {UNITS.map((unit) => <SelectItem key={unit} value={unit}>{t(`flowRepeat.unit.${unit}`)}</SelectItem>)}
    </Select>
  );
}

/** The sentences of one field of a rule: errors in the error color, a warning in the warning color. */
function RuleProblems(props: { readonly found: readonly ValidationDiagnostic[] }): ReactElement | null {
  if (props.found.length === 0) return null;
  return (
    <div className="flex flex-col gap-0.5">
      {props.found.map((problem) => (
        <p
          key={`${problem.code}:${problem.message}`}
          role={problem.severity === 'error' ? 'alert' : undefined}
          className={`text-xs leading-4 ${problem.severity === 'error' ? 'text-destructive' : 'text-status-warning'}`}
        >
          {problem.message}
        </p>
      ))}
    </div>
  );
}

function RepeatForm(props: { readonly agents: readonly AgentProfile[]; readonly onClose: () => void }): ReactElement {
  const flowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);
  const nodes = useFlowGraphStore((state) => state.nodes);
  const failedStepId = useId();
  const [draft, setDraft] = useState<Draft>(() => toDraft(flowUiMeta?.repeat));
  const nextKeyRef = useRef<number>(draft.rules.length);
  const { t } = useI18n();
  const set = (patch: Partial<Draft>): void => { setDraft((prev) => ({ ...prev, ...patch })); };
  const setRule = (key: number, patch: Partial<RuleDraft>): void => {
    setDraft((prev) => ({ ...prev, rules: prev.rules.map((rule) => (rule.key === key ? { ...rule, ...patch } : rule)) }));
  };

  const repeat = useMemo(() => fromDraft(draft), [draft]);
  const problems = useMemo(() => repeatProblems(repeat, false), [repeat]);
  const contracts = useMemo(
    () => nodeContracts(
      { nodes: [...nodes], ui_meta: flowUiMeta },
      new Map<AgentId, AgentProfile>(props.agents.map((agent) => [agent.id, agent])),
      (node) => node.ui_meta?.enabled === false,
    ),
    [flowUiMeta, nodes, props.agents],
  );
  // Worded on each draw, so a change of language shows at once.
  const ruleFound = breakRuleDiagnostics(repeat.rules ?? [], contracts);
  const hasErrors = problems.length > 0 || ruleFound.some((found) => found.severity === 'error');

  const sentence = (match: (problem: RepeatProblem) => boolean): string | null => {
    const found = problems.find(match);
    return found !== undefined ? formatRepeatProblem(found) : null;
  };
  const roundsError = sentence((p) => p.code === 'repeat_rounds_too_many');
  /** The sentences of rule `idx`, for its reason or for its condition. */
  const ruleProblems = (idx: number, ofReason: boolean): ValidationDiagnostic[] =>
    ruleFound.filter((found) => found.rule === idx + 1 && REASON_CODES.has(found.code) === ofReason);

  const save = (): void => {
    useFlowGraphStore.getState().setFlowRepeat(repeat);
    props.onClose();
  };

  return (
    <div className="flex flex-col gap-6">
      <section className="flex flex-col gap-3">
        <ToggleGroup
          ariaLabel={t('flowRepeat.howOften')}
          testId="flow-repeat-mode"
          value={draft.mode}
          onValueChange={(value): void => {
            if (value === 'once' || value === 'rounds' || value === 'until_stopped') set({ mode: value });
          }}
        >
          <ToggleGroupItem value="once">{t('flowRepeat.once')}</ToggleGroupItem>
          <ToggleGroupItem value="rounds">{t('flowRepeat.rounds')}</ToggleGroupItem>
          <ToggleGroupItem value="until_stopped">{t('flowRepeat.untilStopped')}</ToggleGroupItem>
        </ToggleGroup>
        {draft.mode === 'once' ? <FieldDescription>{t('flowRepeat.runOnce')}</FieldDescription> : null}
        {draft.mode === 'rounds' ? (
          <AmountField
            label={t('flowRepeat.rounds')}
            testId="flow-repeat-count"
            value={draft.count}
            error={roundsError}
            onChange={(count): void => { set({ count }); }}
            onBlur={(): void => { set({ count: String(roundsOf(draft.count, DEFAULT_COUNT)) }); }}
          />
        ) : null}
        {draft.mode === 'until_stopped' ? (
          <AmountField
            label={t('flowRepeat.stopAfter')}
            testId="flow-repeat-max-rounds"
            value={draft.maxRounds}
            error={roundsError}
            hint={t('flowRepeat.stopAfterHint')}
            onChange={(maxRounds): void => { set({ maxRounds }); }}
            onBlur={(): void => { set({ maxRounds: String(roundsOf(draft.maxRounds, REPEAT_DEFAULT_MAX_ROUNDS)) }); }}
          >
            {t('flowRepeat.roundsUnit')}
          </AmountField>
        ) : null}
      </section>

      {draft.mode !== 'once' ? (
        <section className="flex flex-col gap-3">
          <SectionHeading title={t('flowRepeat.between')} />
          <AmountField
            label={t('flowRepeat.wait')}
            testId="flow-repeat-wait"
            value={draft.wait}
            placeholder={t('flowRepeat.noWait')}
            error={sentence((p) => p.code === 'repeat_delay_too_long')}
            onChange={(wait): void => { set({ wait }); }}
          >
            <UnitSelect label={t('flowRepeat.waitUnit')} value={draft.waitUnit} onChange={(waitUnit): void => { set({ waitUnit }); }} />
          </AmountField>
          <Field>
            <FieldLabel htmlFor={failedStepId}>{t('flowRepeat.whenFails')}</FieldLabel>
            <Select
              id={failedStepId}
              testId="flow-repeat-on-failed-step"
              value={draft.onFailedStep}
              onValueChange={(value): void => {
                if (value === 'wait_for_me' || value === 'go_on') set({ onFailedStep: value });
              }}
            >
              <SelectItem value="wait_for_me">{t('flowRepeat.waitForMe')}</SelectItem>
              <SelectItem value="go_on">{t('flowRepeat.goOn')}</SelectItem>
            </Select>
            {draft.onFailedStep === 'go_on' ? (
              <FieldDescription>{t('flowRepeat.afterFailed', { n: String(FAILED_ROUNDS_IN_A_ROW_MAX) })}</FieldDescription>
            ) : null}
          </Field>
        </section>
      ) : null}

      <section className="flex flex-col gap-3">
        <SectionHeading
          title={t('flowRepeat.breakRules')}
          hint={t('flowRepeat.breakRulesHint')}
          actions={draft.rules.length < BREAK_RULES_MAX ? (
            <Button
              variant="ghost"
              size="xs"
              testId="flow-repeat-add-rule"
              onClick={(): void => {
                const key = nextKeyRef.current;
                nextKeyRef.current += 1;
                set({ rules: [...draft.rules, { key, when: '', ends: 'round', reason: '' }] });
              }}
            >
              {t('flowRepeat.addRule')}
            </Button>
          ) : undefined}
        />
        <FieldErrorText message={sentence((p) => p.code === 'break_rules_too_many')} />
        {draft.rules.map((rule, idx) => {
          const n = String(idx + 1);
          return (
            <div {...part('well')} key={rule.key} data-testid={`flow-repeat-rule-${n}`} className="flex flex-col gap-1.5 rounded-md bg-muted/50 p-2.5">
              <div className="flex items-center gap-1.5">
                <Input
                  ariaLabel={t('flowRepeat.ruleCondition', { n })}
                  testId={`flow-repeat-rule-when-${n}`}
                  value={rule.when}
                  placeholder='risk.verdict == "fail"'
                  className="font-mono"
                  onChange={(event): void => { setRule(rule.key, { when: event.target.value }); }}
                />
                <Button
                  variant="ghost"
                  size="icon-sm"
                  ariaLabel={t('flowRepeat.removeRule', { n })}
                  onClick={(): void => { set({ rules: draft.rules.filter((each) => each.key !== rule.key) }); }}
                >
                  <Icon name="trash-2" className="size-3.5 text-muted-foreground" aria-hidden="true" />
                </Button>
              </div>
              <RuleProblems found={ruleProblems(idx, false)} />
              <div className="flex items-center gap-1.5">
                <Select
                  ariaLabel={t('flowRepeat.ruleEnds', { n })}
                  value={rule.ends}
                  className="w-40 shrink-0"
                  onValueChange={(value): void => {
                    if (value === 'round' || value === 'session') setRule(rule.key, { ends: value });
                  }}
                >
                  <SelectItem value="round">{t('flowRepeat.endsRound')}</SelectItem>
                  <SelectItem value="session">{t('flowRepeat.endsSession')}</SelectItem>
                </Select>
                <Input
                  ariaLabel={t('flowRepeat.ruleReason', { n })}
                  testId={`flow-repeat-rule-reason-${n}`}
                  value={rule.reason}
                  placeholder={t('flowRepeat.reasonPlaceholder')}
                  onChange={(event): void => { setRule(rule.key, { reason: event.target.value }); }}
                />
              </div>
              <RuleProblems found={ruleProblems(idx, true)} />
            </div>
          );
        })}
      </section>

      <section className="flex flex-col gap-3">
        <SectionHeading title={t('plansPrices.limitsTitle')} hint={t('flowRepeat.limitsHint')} />
        <AmountField
          label={t('flowRepeat.timeLimit')}
          testId="flow-repeat-time-limit"
          value={draft.timeLimit}
          placeholder={t('flowRepeat.noLimit')}
          error={sentence((p) => p.code === 'repeat_limit_zero' && p.field === 'max_duration_ms')}
          onChange={(timeLimit): void => { set({ timeLimit }); }}
        >
          <UnitSelect label={t('flowRepeat.timeUnit')} value={draft.timeUnit} onChange={(timeUnit): void => { set({ timeUnit }); }} />
        </AmountField>
        <AmountField
          label={t('flowRepeat.tokenLimit')}
          testId="flow-repeat-token-limit"
          value={draft.tokens}
          placeholder={t('flowRepeat.noLimit')}
          error={sentence((p) => p.code === 'repeat_limit_zero' && p.field === 'max_tokens')}
          onChange={(tokens): void => { set({ tokens }); }}
        >
          {t('flowRepeat.tokensUnit')}
        </AmountField>
      </section>

      <div className="flex justify-end gap-2">
        <Button variant="ghost" size="sm" onClick={props.onClose}>{t('ui.common.cancel')}</Button>
        <Button variant="primary" size="sm" testId="flow-repeat-save" disabled={hasErrors} onClick={save}>{t('flowGraph.toolbar.save')}</Button>
      </div>
    </div>
  );
}

/** The flow's one "Repeat" control: a toolbar button and the drawer it opens. */
export function FlowRepeatDrawer(props: FlowRepeatDrawerProps): ReactElement {
  const flowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);
  const [isOpen, setIsOpen] = useState<boolean>(false);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const summary = repeatSummary(flowUiMeta?.repeat);
  const perCard = flowUiMeta?.turns.some((turn) => turn.step_mode === 'per_card_loop') === true;
  const { t } = useI18n();
  const close = (): void => {
    setIsOpen(false);
    buttonRef.current?.focus();
  };

  return (
    <>
      <button
        {...part('button', { variant: 'ghost', size: 'sm', state: { open: isOpen } })}
        ref={buttonRef}
        type="button"
        data-testid="flow-repeat-button"
        aria-expanded={isOpen}
        onClick={(): void => { setIsOpen((prev) => !prev); }}
        className={`inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md px-2.5 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 ${
          isOpen ? 'bg-accent text-accent-foreground' : 'text-muted-foreground hover:bg-accent hover:text-accent-foreground'
        }`}
      >
        <Icon name="repeat" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
        <span>{t('flowRepeat.title')}</span>
        {summary !== null ? <span className="tabular-nums text-foreground">{summary}</span> : null}
      </button>
      {isOpen ? (
        <div className="fixed inset-y-0 right-0 z-50 flex">
          <DrawerShell title={t('flowRepeat.title')} testId="flow-repeat-drawer" defaultWidth={400} onClose={close}>
            {perCard ? (
              <p data-testid="flow-repeat-cards" className="text-xs leading-5 text-muted-foreground">
                {formatRepeatProblem({ code: 'repeat_with_cards' })}
              </p>
            ) : (
              <RepeatForm agents={props.agents} onClose={close} />
            )}
          </DrawerShell>
        </div>
      ) : null}
    </>
  );
}
