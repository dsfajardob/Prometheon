import { repeatProblems, resolveRepeat } from '@prometheon/contracts';
import type {
  CreateSessionRequest,
  FlowInputBindingDef,
  FlowInputMediaKind,
  FlowRepeat,
  NodeId,
  RepeatMode,
  SessionNodeOverride,
  SessionPreflightReport,
  StepId,
} from '@prometheon/contracts';

/** One entry input of the flow, as a field of the launch form. */
export interface LaunchInputField {
  readonly nodeId: NodeId;
  /** The input's name, as the flow labels it. Its value is keyed by `nodeId` in `named_inputs`. */
  readonly name: string;
  readonly mediaKind: FlowInputMediaKind;
  readonly value: string;
}

/** The flow's declared entry inputs as form fields; a value given before wins over the flow's own text. */
export function extractInputFields(
  inputs: readonly FlowInputBindingDef[],
  namedInputs: CreateSessionRequest['named_inputs'],
): readonly LaunchInputField[] {
  return inputs.map((input) => {
    const declared =
      typeof input.value === 'object' && input.value.Text !== undefined ? input.value.Text : '';
    return {
      nodeId: input.node_id,
      name: input.label,
      mediaKind: input.media_kind,
      value: namedInputs?.[input.node_id] ?? declared,
    };
  });
}

function plural(count: number, word: string): string {
  return `${count.toLocaleString('en-US')} ${word}${count === 1 ? '' : 's'}`;
}

/** A unit of the wait between two rounds, and its seconds. */
export type WaitUnit = 'seconds' | 'minutes' | 'hours';
export const WAIT_UNIT_SECS: Readonly<Record<WaitUnit, number>> = { seconds: 1, minutes: 60, hours: 3_600 };
const WAIT_UNIT_SHORT: Readonly<Record<WaitUnit, string>> = { seconds: 's', minutes: 'min', hours: 'h' };

/** The largest unit that holds a wait whole; seconds for no wait. */
export function waitUnitOf(secs: number): WaitUnit {
  if (secs > 0 && secs % 3_600 === 0) return 'hours';
  return secs > 0 && secs % 60 === 0 ? 'minutes' : 'seconds';
}

/** The most rounds a mode runs. */
export function roundCount(mode: RepeatMode): number {
  switch (mode.kind) {
    case 'once':
      return 1;
    case 'rounds':
      return mode.count;
    case 'until_stopped':
      return mode.max_rounds;
    default:
      return mode satisfies never;
  }
}

const ONCE: FlowRepeat = { mode: { kind: 'once' } };

/** How this start repeats: its own choice, else the flow's, else once. */
export function launchRepeat(req: CreateSessionRequest, flowRepeat: FlowRepeat | null): FlowRepeat {
  return resolveRepeat(flowRepeat, req.repeat) ?? ONCE;
}

/**
 * The choices with `next` as this start's repeat. The request carries `repeat` only when it
 * differs from the flow's in what the form changes (how often and the wait), and never
 * `max_rounds`: a flow that repeats takes its number of rounds from `repeat`.
 */
export function withLaunchRepeat(req: CreateSessionRequest, flowRepeat: FlowRepeat | null, next: FlowRepeat): CreateSessionRequest {
  const { repeat: _repeat, max_rounds: _maxRounds, ...rest } = req;
  const base = flowRepeat ?? ONCE;
  const same = next.mode.kind === base.mode.kind && roundCount(next.mode) === roundCount(base.mode) &&
    (next.delay_secs ?? 0) === (base.delay_secs ?? 0);
  return same ? rest : { ...rest, repeat: next };
}

/** Whether a field a refused start names belongs to the repeat part of the form. */
export function isRepeatField(field: string): boolean {
  return field === 'max_rounds' || field === 'repeat' || field.startsWith('repeat.');
}

/** What the session does about rounds: the start's or the flow's repeat, else the round cap. */
function roundsLine(repeat: FlowRepeat | null, maxRounds: number | null | undefined): string {
  if (repeat === null) return maxRounds != null ? `Runs ${plural(maxRounds, 'round')} at most.` : "Keeps the flow's round limit.";
  const delay = repeat.delay_secs ?? 0;
  const unit = waitUnitOf(delay);
  const apart = delay > 0 ? `, ${(delay / WAIT_UNIT_SECS[unit]).toLocaleString('en-US')} ${WAIT_UNIT_SHORT[unit]} apart` : '';
  switch (repeat.mode.kind) {
    case 'once':
      return 'Runs once.';
    case 'rounds':
      return `Runs ${plural(repeat.mode.count, 'round')}${apart}.`;
    case 'until_stopped':
      return `Runs ${plural(repeat.mode.max_rounds, 'round')} at most${apart}.`;
    default:
      return repeat.mode satisfies never;
  }
}

/** Plain sentences that say what a launch will do, in the order a person reads them. */
export function formatLaunchSummary(
  req: CreateSessionRequest,
  report: SessionPreflightReport | null,
  stepTitles: ReadonlyMap<StepId, string>,
  flowRepeat: FlowRepeat | null = null,
): readonly string[] {
  const lines: string[] = [];
  const failed = report?.checks.filter((c) => c.status === 'Fail').length ?? 0;
  const warned = report?.checks.filter((c) => c.status === 'Warn').length ?? 0;
  if (failed > 0) {
    lines.push(`${plural(failed, 'check')} failed, so the session cannot start yet.`);
  } else if (warned > 0) {
    lines.push(`${plural(warned, 'warning')} to read; the session can still start.`);
  }
  const skipped = report?.skipped_step_ids ?? [];
  if (skipped.length > 0) {
    const titles = skipped.map((id) => stepTitles.get(id) ?? id).join(', ');
    lines.push(`Skips ${plural(skipped.length, 'step')}: ${titles}.`);
  }
  if (req.input_is_spec === true) {
    lines.push('Starts from your brief as a finished spec.');
  }
  if (req.cards_by === 'user') {
    lines.push('You write the cards.');
  } else if (req.cards_by === 'agents') {
    lines.push('Agents write the cards.');
  }
  // A repeat that is refused is said at its field; the summary never repeats its number.
  const repeat = resolveRepeat(flowRepeat, req.repeat);
  if (repeat === null || repeatProblems(repeat, false).length === 0) lines.push(roundsLine(repeat, req.max_rounds));
  lines.push(req.yolo_enabled ? 'Goes on without waiting for your approvals.' : 'Waits for you at each approval.');
  const disabled = req.disabled_node_ids?.length ?? 0;
  if (disabled > 0) {
    lines.push(`Leaves out ${plural(disabled, 'node')} for this session.`);
  }
  const files = req.attachments?.length ?? 0;
  if (files > 0) {
    lines.push(`Hands the agents ${plural(files, 'file')}.`);
  }
  return lines;
}

/**
 * Turns one node on or off for this launch. A node turned back on is recorded as enabled
 * in `node_overrides`, so a node the flow or the project turns off runs in this session. A
 * node turned off that is off in its flow file (`offInFile`) is back at its default: named
 * nowhere, so the launch counts it as untouched.
 */
export function setNodeEnabled(
  req: CreateSessionRequest,
  nodeId: NodeId,
  enabled: boolean,
  offInFile = false,
): CreateSessionRequest {
  const disabled = (req.disabled_node_ids ?? []).filter((id) => id !== nodeId);
  const others: SessionNodeOverride[] = [];
  let changes: SessionNodeOverride['changes'] = {};
  for (const override of req.node_overrides ?? []) {
    if (override.node_id === nodeId) {
      changes = override.changes;
    } else {
      others.push(override);
    }
  }
  const { enabled: _previous, ...rest } = changes;
  const next = enabled ? { ...rest, enabled: true } : rest;
  const overrides = Object.keys(next).length > 0 ? [...others, { node_id: nodeId, changes: next }] : others;
  return {
    ...req,
    disabled_node_ids: enabled || offInFile ? disabled : [...disabled, nodeId],
    node_overrides: overrides,
  };
}
