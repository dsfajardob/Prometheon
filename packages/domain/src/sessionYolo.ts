import type { GateKind, Session, YoloConfig } from '@prometheon/contracts';

/** One switch turned on or off by the person, not yet confirmed by the daemon. */
export interface YoloFlip {
  readonly kind: GateKind;
  readonly on: boolean;
}

/** YOLO is on exactly while one of its switches is. */
export function isYoloOn(value: YoloConfig): boolean {
  return (value.auto_resolve_gates ?? []).length > 0 || value.auto_answer_questions === true;
}

/** `value` with one switch turned on or off; the other switches and settings stay. */
export function withYoloSwitch(value: YoloConfig, kind: GateKind, on: boolean): YoloConfig {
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
