import { useId, useMemo, useRef, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import {
  BREAK_RULES_MAX,
  FAILED_ROUNDS_IN_A_ROW_MAX,
  REPEAT_DEFAULT_MAX_ROUNDS,
  breakRuleProblems,
  nodeContracts,
  repeatProblemText,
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
  Input,
  SectionHeading,
  Select,
  SelectItem,
  ToggleGroup,
  ToggleGroupItem,
  formatNumber,
  getLocale,
} from '@prometheon/ui';
import { Repeat, Trash2 } from 'lucide-react';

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
  return mode.kind === 'rounds' ? `${formatNumber(mode.count, getLocale())} rounds` : 'Until stopped';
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
      {UNITS.map((unit) => <SelectItem key={unit} value={unit}>{unit}</SelectItem>)}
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
  const ruleFound = useMemo(() => breakRuleProblems(repeat.rules ?? [], contracts), [contracts, repeat]);
  const hasErrors = problems.length > 0 || ruleFound.some((found) => found.severity === 'error');

  const sentence = (match: (problem: RepeatProblem) => boolean): string | null => {
    const found = problems.find(match);
    return found !== undefined ? repeatProblemText(found) : null;
  };
  const roundsError = sentence((p) => p.code === 'repeat_rounds_too_many');
  /** The sentences of rule `idx` (they start with "Rule n"), for its reason or for its condition. */
  const ruleProblems = (idx: number, ofReason: boolean): ValidationDiagnostic[] =>
    ruleFound.filter((found) => /^Rule (\d+)/.exec(found.message)?.[1] === String(idx + 1) && REASON_CODES.has(found.code) === ofReason);

  const save = (): void => {
    useFlowGraphStore.getState().setFlowRepeat(repeat);
    props.onClose();
  };

  return (
    <div className="flex flex-col gap-6">
      <section className="flex flex-col gap-3">
        <ToggleGroup
          ariaLabel="How often the steps run"
          testId="flow-repeat-mode"
          value={draft.mode}
          onValueChange={(value): void => {
            if (value === 'once' || value === 'rounds' || value === 'until_stopped') set({ mode: value });
          }}
        >
          <ToggleGroupItem value="once">Once</ToggleGroupItem>
          <ToggleGroupItem value="rounds">Rounds</ToggleGroupItem>
          <ToggleGroupItem value="until_stopped">Until stopped</ToggleGroupItem>
        </ToggleGroup>
        {draft.mode === 'once' ? <FieldDescription>The steps run once.</FieldDescription> : null}
        {draft.mode === 'rounds' ? (
          <AmountField
            label="Rounds"
            testId="flow-repeat-count"
            value={draft.count}
            error={roundsError}
            onChange={(count): void => { set({ count }); }}
            onBlur={(): void => { set({ count: String(roundsOf(draft.count, DEFAULT_COUNT)) }); }}
          />
        ) : null}
        {draft.mode === 'until_stopped' ? (
          <AmountField
            label="Stop after at most"
            testId="flow-repeat-max-rounds"
            value={draft.maxRounds}
            error={roundsError}
            hint="It repeats until a rule or you stop it, and never past this number."
            onChange={(maxRounds): void => { set({ maxRounds }); }}
            onBlur={(): void => { set({ maxRounds: String(roundsOf(draft.maxRounds, REPEAT_DEFAULT_MAX_ROUNDS)) }); }}
          >
            rounds
          </AmountField>
        ) : null}
      </section>

      {draft.mode !== 'once' ? (
        <section className="flex flex-col gap-3">
          <SectionHeading title="Between rounds" />
          <AmountField
            label="Wait"
            testId="flow-repeat-wait"
            value={draft.wait}
            placeholder="No wait"
            error={sentence((p) => p.code === 'repeat_delay_too_long')}
            onChange={(wait): void => { set({ wait }); }}
          >
            <UnitSelect label="Unit of the wait" value={draft.waitUnit} onChange={(waitUnit): void => { set({ waitUnit }); }} />
          </AmountField>
          <Field>
            <FieldLabel htmlFor={failedStepId}>When a step fails</FieldLabel>
            <Select
              id={failedStepId}
              testId="flow-repeat-on-failed-step"
              value={draft.onFailedStep}
              onValueChange={(value): void => {
                if (value === 'wait_for_me' || value === 'go_on') set({ onFailedStep: value });
              }}
            >
              <SelectItem value="wait_for_me">Wait for me</SelectItem>
              <SelectItem value="go_on">Go on with the next round</SelectItem>
            </Select>
            {draft.onFailedStep === 'go_on' ? (
              <FieldDescription>{`After ${String(FAILED_ROUNDS_IN_A_ROW_MAX)} failed rounds in a row it waits for you.`}</FieldDescription>
            ) : null}
          </Field>
        </section>
      ) : null}

      <section className="flex flex-col gap-3">
        <SectionHeading
          title="Break rules"
          hint="Checked after each step."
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
              + Add rule
            </Button>
          ) : undefined}
        />
        <FieldErrorText message={sentence((p) => p.code === 'break_rules_too_many')} />
        {draft.rules.map((rule, idx) => {
          const n = String(idx + 1);
          return (
            <div key={rule.key} data-testid={`flow-repeat-rule-${n}`} className="flex flex-col gap-1.5 rounded-md bg-muted/50 p-2.5">
              <div className="flex items-center gap-1.5">
                <Input
                  ariaLabel={`Rule ${n} condition`}
                  testId={`flow-repeat-rule-when-${n}`}
                  value={rule.when}
                  placeholder='risk.verdict == "fail"'
                  className="font-mono"
                  onChange={(event): void => { setRule(rule.key, { when: event.target.value }); }}
                />
                <Button
                  variant="ghost"
                  size="icon-sm"
                  ariaLabel={`Remove rule ${n}`}
                  onClick={(): void => { set({ rules: draft.rules.filter((each) => each.key !== rule.key) }); }}
                >
                  <Trash2 className="size-3.5 text-muted-foreground" aria-hidden="true" />
                </Button>
              </div>
              <RuleProblems found={ruleProblems(idx, false)} />
              <div className="flex items-center gap-1.5">
                <Select
                  ariaLabel={`Rule ${n} ends`}
                  value={rule.ends}
                  className="w-40 shrink-0"
                  onValueChange={(value): void => {
                    if (value === 'round' || value === 'session') setRule(rule.key, { ends: value });
                  }}
                >
                  <SelectItem value="round">Ends the round</SelectItem>
                  <SelectItem value="session">Ends the session</SelectItem>
                </Select>
                <Input
                  ariaLabel={`Rule ${n} reason`}
                  testId={`flow-repeat-rule-reason-${n}`}
                  value={rule.reason}
                  placeholder="Reason (optional)"
                  onChange={(event): void => { setRule(rule.key, { reason: event.target.value }); }}
                />
              </div>
              <RuleProblems found={ruleProblems(idx, true)} />
            </div>
          );
        })}
      </section>

      <section className="flex flex-col gap-3">
        <SectionHeading title="Limits" hint="Empty means no limit." />
        <AmountField
          label="Time limit"
          testId="flow-repeat-time-limit"
          value={draft.timeLimit}
          placeholder="No limit"
          error={sentence((p) => p.code === 'repeat_limit_zero' && p.field === 'max_duration_ms')}
          onChange={(timeLimit): void => { set({ timeLimit }); }}
        >
          <UnitSelect label="Unit of the time limit" value={draft.timeUnit} onChange={(timeUnit): void => { set({ timeUnit }); }} />
        </AmountField>
        <AmountField
          label="Token limit"
          testId="flow-repeat-token-limit"
          value={draft.tokens}
          placeholder="No limit"
          error={sentence((p) => p.code === 'repeat_limit_zero' && p.field === 'max_tokens')}
          onChange={(tokens): void => { set({ tokens }); }}
        >
          tokens
        </AmountField>
      </section>

      <div className="flex justify-end gap-2">
        <Button variant="ghost" size="sm" onClick={props.onClose}>Cancel</Button>
        <Button variant="primary" size="sm" testId="flow-repeat-save" disabled={hasErrors} onClick={save}>Save</Button>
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
  const close = (): void => {
    setIsOpen(false);
    buttonRef.current?.focus();
  };

  return (
    <>
      <button
        ref={buttonRef}
        type="button"
        data-testid="flow-repeat-button"
        aria-expanded={isOpen}
        onClick={(): void => { setIsOpen((prev) => !prev); }}
        className={`inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md px-2.5 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 ${
          isOpen ? 'bg-accent text-accent-foreground' : 'text-muted-foreground hover:bg-accent hover:text-accent-foreground'
        }`}
      >
        <Repeat className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
        <span>Repeat</span>
        {summary !== null ? <span className="tabular-nums text-foreground">{summary}</span> : null}
      </button>
      {isOpen ? (
        <div className="fixed inset-y-0 right-0 z-50 flex">
          <DrawerShell title="Repeat" testId="flow-repeat-drawer" defaultWidth={400} onClose={close}>
            {perCard ? (
              <p data-testid="flow-repeat-cards" className="text-xs leading-5 text-muted-foreground">
                {repeatProblemText({ code: 'repeat_with_cards' })}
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
