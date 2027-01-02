import type { GateKind, Session, YoloConfig } from '@prometheon/contracts';

/** Any switch shown in the YOLO popover: one of the automated gate stops, or automatic answers to agents' questions. */
export type YoloSwitchKind = GateKind | 'auto_answer_questions';

/** One switch turned on or off by the person, not yet confirmed by the daemon. */
export interface YoloFlip {
  readonly kind: YoloSwitchKind;
  readonly on: boolean;
}

/** Whether YOLO ever decides a gate of `kind`: delivery, limits and Wait for me always wait for the user (the engine's rule). */
export function yoloCanDecide(kind: GateKind): boolean {
  switch (kind) {
    case 'approve_output':
    case 'select_items':
    case 'approve_card':
    case 'approve_fix':
    case 'node_human_review':
      return true;
    case 'confirm_delivery':
    case 'limit_decision':
    case 'pre_turn_wait_for_me':
      return false;
    default:
      return kind satisfies never;
  }
}

/** YOLO decides a gate of `kind` by itself: its switch is on and YOLO decides that kind at all. */
export function isAutoGate(kind: GateKind | null | undefined, yolo: YoloConfig | null | undefined): boolean {
  if (kind === null || kind === undefined || !yoloCanDecide(kind)) return false;
  return (yolo?.auto_resolve_gates ?? []).includes(kind);
}

/** YOLO is on exactly while one of its switches is. */
export function isYoloOn(value: YoloConfig): boolean {
  return (value.auto_resolve_gates ?? []).length > 0 || value.auto_answer_questions === true;
}

/** `value` with one switch turned on or off; the other switches and settings stay. */
export function withYoloSwitch(value: YoloConfig, kind: YoloSwitchKind, on: boolean): YoloConfig {
  if (kind === 'auto_answer_questions') {
    return { ...value, auto_answer_questions: on };
  }
  const rest = (value.auto_resolve_gates ?? []).filter((k) => k !== kind);
  return { ...value, auto_resolve_gates: on ? [...rest, kind] : rest };
}

/** `value` with the flips applied in click order. */
export function withYoloFlips(value: YoloConfig, flips: readonly YoloFlip[]): YoloConfig {
  return flips.reduce((v, f) => withYoloSwitch(v, f.kind, f.on), value);
}

/** The switches in force for a session: kept with it, else as launched; none while YOLO is off. */
export function sessionYoloSwitches(session: Session): YoloConfig {
  if (!session.yolo_enabled) return {};
  return session.yolo ?? session.launch_snapshot?.yolo ?? {};
}
