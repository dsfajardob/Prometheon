import { useId, useState } from 'react';
import type { ReactElement } from 'react';
import { REPEAT_DEFAULT_MAX_ROUNDS, repeatProblems } from '@prometheon/contracts';
import type { CreateSessionRequest, FieldValidationError, FlowGraph, FlowRepeat, RepeatMode, RepeatProblem } from '@prometheon/contracts';
import { FieldErrorText, Input, Select, SelectItem, ToggleGroup, ToggleGroupItem, getLocale, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { WAIT_UNIT_SECS, isRepeatField, launchRepeat, roundCount, waitUnitOf, withLaunchRepeat } from './launchFormHelpers';
import type { WaitUnit } from './launchFormHelpers';
import { formatRepeatProblem } from './repeatProblemWords';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

export interface RepeatLaunchSectionProps {
  /** The flow being started: its own `repeat`, and whether a step runs once per card. */
  readonly flow: Pick<FlowGraph, 'ui_meta'> | undefined;
  /** The launch choices; this section writes `repeat` and `max_rounds` only. */
  readonly choices: CreateSessionRequest;
  readonly onChange: (update: (choices: CreateSessionRequest) => CreateSessionRequest) => void;
  /** The fields of the last refused start; the ones of this section are said at their field. */
  readonly errors: readonly FieldValidationError[];
}

const LABEL_CLASS = 'w-24 shrink-0 text-xs font-medium text-muted-foreground';
const UNITS: readonly WaitUnit[] = ['seconds', 'minutes', 'hours'];
/** The number "Rounds" starts with when the flow runs once. */
const DEFAULT_COUNT = 2;
const ROUNDS_FIELDS: ReadonlySet<string> = new Set(['repeat.mode', 'max_rounds']);
const WAIT_FIELD = 'repeat.delay_secs';

/** A whole number of at least `min` typed in a field, else `null`. */
function wholeOf(text: string, min: number): number | null {
  const value = Number(text);
  return text.trim() !== '' && Number.isInteger(value) && value >= min ? value : null;
}

/**
 * How this start repeats (how often, the number of rounds, the wait), in place of the flow's
 * setting; a flow with a step that runs once per card cannot repeat and keeps its round cap.
 */
export function RepeatLaunchSection(props: RepeatLaunchSectionProps): ReactElement {
  const { flow, choices, onChange, errors } = props;
  useI18n();
  const waitId = useId();
  const [roundsText, setRoundsText] = useState<string | null>(null);
  const [waitText, setWaitText] = useState<string | null>(null);
  const [unitChoice, setUnitChoice] = useState<WaitUnit | null>(null);
  const said = (match: (field: string) => boolean): string | null => errors.find((e) => match(e.field))?.message ?? null;

  if (flow?.ui_meta?.turns.some((t) => t.step_mode === 'per_card_loop') === true) {
    return (
      <div>
        <label className="flex items-center gap-2">
          <span className={LABEL_CLASS}>{tr('repeatLaunch.stopAfter')}</span>
          <Input
            type="number"
            min={1}
            testId="new-session-max-rounds"
            value={choices.max_rounds ?? ''}
            placeholder={tr('repeatLaunch.flowLimit')}
            onChange={(e) => {
              const n = wholeOf(e.target.value, 1);
              onChange((c) => ({ ...c, max_rounds: n }));
            }}
            className="w-24 tabular-nums"
          />
        </label>
        <FieldErrorText message={said((f) => f === 'max_rounds')} testId="new-session-max-rounds-error" />
      </div>
    );
  }

  const flowRepeat = flow?.ui_meta?.repeat ?? null;
  const shown = launchRepeat(choices, flowRepeat);
  const rounds = roundCount(shown.mode);
  const delay = shown.delay_secs ?? 0;
  const unit = unitChoice ?? waitUnitOf(delay);
  const apply = (next: FlowRepeat): void => { onChange((c) => withLaunchRepeat(c, flowRepeat, next)); };
  const setMode = (kind: string): void => {
    const fromOnce = shown.mode.kind === 'once';
    const mode: RepeatMode | null = kind === 'once' ? { kind: 'once' }
      : kind === 'rounds' ? { kind: 'rounds', count: fromOnce ? DEFAULT_COUNT : rounds }
        : kind === 'until_stopped' ? { kind: 'until_stopped', max_rounds: fromOnce ? REPEAT_DEFAULT_MAX_ROUNDS : rounds } : null;
    if (mode !== null) apply({ ...shown, mode });
  };
  const setRounds = (n: number): void => {
    if (shown.mode.kind === 'rounds') apply({ ...shown, mode: { kind: 'rounds', count: n } });
    if (shown.mode.kind === 'until_stopped') apply({ ...shown, mode: { kind: 'until_stopped', max_rounds: n } });
  };
  const setWait = (amount: number, inUnit: WaitUnit): void => {
    const { delay_secs: _delay, ...rest } = shown;
    const secs = Math.round(amount * WAIT_UNIT_SECS[inUnit]);
    apply(secs > 0 ? { ...rest, delay_secs: secs } : rest);
  };

  // A number the form can already refuse is said at once, in the daemon's words.
  const problems = repeatProblems(shown, false);
  const problem = (code: RepeatProblem['code']): string | null => {
    const found = problems.find((p) => p.code === code);
    return found !== undefined ? formatRepeatProblem(found) : null;
  };
  const roundsError = problem('repeat_rounds_too_many') ?? said((f) => ROUNDS_FIELDS.has(f));
  const waitError = problem('repeat_delay_too_long') ?? said((f) => f === WAIT_FIELD);
  const otherError = errors.filter((e) => isRepeatField(e.field) && !ROUNDS_FIELDS.has(e.field) && e.field !== WAIT_FIELD).map((e) => e.message).join(' ');

  return (
    <div data-testid="new-session-repeat" className="space-y-2">
      <div className="flex items-center gap-2">
        <span className={LABEL_CLASS}>{tr('repeatLaunch.repeat')}</span>
        <ToggleGroup size="xs" ariaLabel={tr('repeatLaunch.howOften')} testId="new-session-repeat-mode" value={shown.mode.kind} onValueChange={setMode}>
          <ToggleGroupItem value="once">{tr('repeatLaunch.once')}</ToggleGroupItem>
          <ToggleGroupItem value="rounds">{tr('repeatLaunch.rounds')}</ToggleGroupItem>
          <ToggleGroupItem value="until_stopped">{tr('repeatLaunch.untilStopped')}</ToggleGroupItem>
        </ToggleGroup>
      </div>
      {shown.mode.kind !== 'once' ? (
        <>
          <div>
            <label className="flex items-center gap-2 text-xs text-muted-foreground">
              <span className={LABEL_CLASS}>{shown.mode.kind === 'rounds' ? tr('repeatLaunch.rounds') : tr('repeatLaunch.atMost')}</span>
              <Input
                type="number"
                min={1}
                testId="new-session-repeat-rounds"
                ariaInvalid={roundsError !== null}
                value={roundsText ?? String(rounds)}
                onChange={(e) => {
                  setRoundsText(e.target.value);
                  const n = wholeOf(e.target.value, 1);
                  if (n !== null) setRounds(n);
                }}
                onBlur={() => { setRoundsText(null); }}
                className="w-24 tabular-nums"
              />
              {shown.mode.kind === 'until_stopped' ? tr('repeatLaunch.roundsUnit') : null}
            </label>
            <FieldErrorText message={roundsError} testId="new-session-repeat-rounds-error" />
          </div>
          <div>
            <div className="flex items-center gap-2">
              <label htmlFor={waitId} className={LABEL_CLASS}>{tr('repeatLaunch.waitBetween')}</label>
              <Input
                id={waitId}
                type="number"
                min={0}
                testId="new-session-repeat-wait"
                ariaInvalid={waitError !== null}
                value={waitText ?? (delay > 0 ? String(delay / WAIT_UNIT_SECS[unit]) : '')}
                placeholder={tr('repeatLaunch.noWait')}
                onChange={(e) => {
                  setWaitText(e.target.value);
                  const n = e.target.value.trim() === '' ? 0 : Number(e.target.value);
                  if (Number.isFinite(n) && n >= 0) setWait(n, unit);
                }}
                onBlur={() => { setWaitText(null); }}
                className="w-24 tabular-nums"
              />
              <Select
                ariaLabel={tr('repeatLaunch.waitUnit')}
                value={unit}
                className="w-28"
                onValueChange={(value) => {
                  const next = UNITS.find((u) => u === value);
                  if (next === undefined) return;
                  setUnitChoice(next);
                  setWait(delay / WAIT_UNIT_SECS[unit], next);
                }}
              >
                {UNITS.map((u) => <SelectItem key={u} value={u}>{tr(`repeatLaunch.unit.${u}`)}</SelectItem>)}
              </Select>
            </div>
            <FieldErrorText message={waitError} testId="new-session-repeat-wait-error" />
          </div>
        </>
      ) : null}
      <FieldErrorText message={otherError} testId="new-session-repeat-error" />
    </div>
  );
}
