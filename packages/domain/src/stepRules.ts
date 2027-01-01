import { isPortCompatible } from '@prometheon/contracts';
import type { FlowNode, FlowTalkLineDef, PortId, TalkDirection, TalkLineStepOverride } from '@prometheon/contracts';

/**
 * The rules a step change follows wherever it is made: the flow editor's store and a session's
 * step panel here, the daemon's `step_edit.rs` there. Each has its twin in Rust, checked against
 * the same cases where they are data (`tests/fixtures/link-ports.json`).
 */

/** The fewest talking turns a conversation takes; fewer is a single pass. */
export const CONVERSATION_TURNS_MIN = 2;
/** The most talking turns a conversation takes. */
export const CONVERSATION_TURNS_MAX = 20;

/**
 * Talking turns as a step keeps them: none (null) below {@link CONVERSATION_TURNS_MIN}, at most
 * {@link CONVERSATION_TURNS_MAX}, whole numbers.
 */
export function clampConversationTurns(turns: number | null | undefined): number | null {
  if (turns === null || turns === undefined || !Number.isFinite(turns)) return null;
  const whole = Math.floor(turns);
  return whole < CONVERSATION_TURNS_MIN ? null : Math.min(CONVERSATION_TURNS_MAX, whole);
}

/**
 * A step's output name as it is kept (`clean_output_name` in Rust): trimmed, each run of spaces
 * one `_`, and only letters, digits, `_`, `.` and `-` kept. Empty when nothing is left.
 */
export function cleanOutputName(raw: string): string {
  return raw.trim().replace(/\s+/g, '_').replace(/[^a-zA-Z0-9_.-]/g, '');
}

function handsWorkspace(node: FlowNode): boolean {
  if (!('Input' in node.kind)) return false;
  const value = node.kind.Input.value;
  return (value !== 'Skip' && 'Workspace' in value) || node.ui_meta?.input_media_kind === 'Workspace';
}

/**
 * The ports a new handoff from `source` to `target` joins (`link_ports` in Rust): the target's
 * inputs by rank, prompt first, then feedback, any other, workspace last (a workspace input's own
 * workspace first); into the first of them that one of the source's outputs fits, from the first
 * such output. Null when none fits.
 */
export function pickLinkPorts(source: FlowNode, target: FlowNode): { readonly sourcePort: PortId; readonly targetPort: PortId } | null {
  const workspace = handsWorkspace(source);
  const rank = (id: string, dataType: string): number => {
    if (workspace) return id === 'workspace' || dataType === 'Workspace' ? 0 : 2;
    if (id === 'prompt' || id === 'in') return 0;
    if (id === 'feedback') return 1;
    if (id === 'workspace') return 3;
    return 2;
  };
  const targets = target.inputs.filter((p) => !p.is_loop_feedback).sort((a, b) => rank(a.id, a.data_type) - rank(b.id, b.data_type));
  for (const input of targets) {
    const output = source.outputs.find((p) => isPortCompatible(p.data_type, input.data_type));
    if (output !== undefined) return { sourcePort: output.id, targetPort: input.id };
  }
  return null;
}

/** Whether `line` lets its two agents talk in `stepId` (`talks_in` in Rust). */
export function talksInStep(line: FlowTalkLineDef, stepId: string): boolean {
  const scoped = line.turn_id === null || line.turn_id === undefined || line.turn_id === stepId;
  const over = line.step_overrides?.find((o) => o.turn_id === stepId);
  return scoped && (over?.enabled ?? line.enabled !== false);
}

/** What changes on a talk line to turn it on or off in one step (a patch of the flow store's `updateTalkLine`). */
export interface TalkLineStepChange {
  readonly enabled?: boolean | null;
  readonly direction?: TalkDirection;
  readonly turn_id?: string | null;
  readonly step_overrides: TalkLineStepOverride[] | null;
}

/**
 * Turns the talk line `line` between two agents on or off in `stepId` only (`set_off_in` and
 * `add_talk_line` in Rust). With no line, a new one of the step. A line turned on here works in
 * every step and is set off in each other step it did not work in, so it stays on where it was
 * on and off where it was off.
 */
export function talkLineInStep(line: FlowTalkLineDef | undefined, stepId: string, on: boolean, otherStepIds: readonly string[]): TalkLineStepChange {
  if (line === undefined) return on ? { turn_id: stepId, direction: 'two_way', step_overrides: null } : { step_overrides: null };
  const overrides = new Map<string, TalkLineStepOverride>((line.step_overrides ?? []).map((o) => [o.turn_id, o]));
  const setOff = (id: string, off: boolean): void => {
    const had = overrides.get(id);
    if (had !== undefined) overrides.set(id, { ...had, enabled: off ? false : null });
    else if (off) overrides.set(id, { turn_id: id, enabled: false, max_messages: null });
  };
  const kept = (): TalkLineStepOverride[] | null => {
    const left = [...overrides.values()].filter((o) => (o.enabled ?? null) !== null || (o.max_messages ?? null) !== null);
    return left.length > 0 ? left : null;
  };
  if (!on) {
    setOff(stepId, true);
    return { step_overrides: kept() };
  }
  if (talksInStep(line, stepId)) return { step_overrides: kept() };
  for (const other of otherStepIds) setOff(other, !talksInStep(line, other));
  setOff(stepId, false);
  return { enabled: null, turn_id: null, step_overrides: kept() };
}
