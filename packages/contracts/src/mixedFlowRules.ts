import type { AfterCadence, FlowTurnDef, StepId, StepSegment, ValidationDiagnostic, ValidationSeverity } from './bindings';
import { trimStepText } from './stepRules';

// Steps marked before or after the card rounds: twin of `flow_engine::mixed_flow::mixed_step_problems`
// and of `FlowTurnDef::effective_segment` / `effective_after_cadence`, with the same codes, severities,
// sentences and order. Both sides run `tests/fixtures/mixed-flow-cases.json`.

/** The fields of a step that the before and after rules read. */
export type MixedStepFields = Pick<FlowTurnDef, 'id' | 'order_index' | 'title' | 'output_kind' | 'step_mode' | 'segment' | 'after_cadence' | 'skippable_when'>;

/** Where the step stands against the card rounds (`effective_segment`): no mark means `main`. */
export function stepSegment(step: Pick<FlowTurnDef, 'segment'>): StepSegment {
  return step.segment ?? 'main';
}

/** When an after step runs (`effective_after_cadence`): `null` unless the step is marked after, then `each_round` by default. */
export function stepAfterCadence(step: Pick<FlowTurnDef, 'segment' | 'after_cadence'>): AfterCadence | null {
  return stepSegment(step) === 'after' ? (step.after_cadence ?? 'each_round') : null;
}

/** The step plans the cards (`Cards` output) or works card by card (`per_card_loop`): it stands with the rounds. */
export function isCardWorkStep(step: Pick<FlowTurnDef, 'output_kind' | 'step_mode'>): boolean {
  return step.output_kind === 'Cards' || step.step_mode === 'per_card_loop';
}

/** The flow has a step that works card by card; only then may a step be marked before or after. */
export function flowHasCardSteps(steps: readonly Pick<FlowTurnDef, 'step_mode'>[]): boolean {
  return steps.some((step) => step.step_mode === 'per_card_loop');
}

/** Where the step stands for the order rules: a card step stands with the rounds, whatever its mark says. */
function place(step: MixedStepFields): StepSegment {
  return isCardWorkStep(step) ? 'main' : stepSegment(step);
}

const atSessionEnd = (step: MixedStepFields): boolean => place(step) === 'after' && stepAfterCadence(step) === 'session_end';

/** A problem of where a step stands around the card rounds, as data (`what` picks the sentence). */
export interface MixedStepFinding {
  readonly severity: ValidationSeverity;
  readonly code: string;
  readonly what: 'without_cards' | 'on_card_step' | 'before' | 'after' | 'after_session_end' | 'skippable' | 'cadence';
  readonly name: string;
  readonly turn_id: StepId;
}

/** The English sentence of a mixed step finding (the engine's). */
export function mixedStepFindingText(f: MixedStepFinding): string {
  const name = f.name;
  switch (f.what) {
    case 'without_cards': return `Step '${name}' is marked before or after, but this flow has no step that works card by card.`;
    case 'on_card_step': return `Step '${name}' plans cards or works card by card: it cannot be marked before or after.`;
    case 'before': return `Step '${name}' is marked before: only steps marked before may come ahead of it.`;
    case 'after': return `Step '${name}' is marked after: only steps marked after may follow it.`;
    case 'after_session_end': return `Step '${name}' runs after each round: it must come before every step that runs at session end.`;
    case 'skippable': return `Step '${name}' is marked before or after: it cannot also be left out at launch.`;
    case 'cadence': return `Step '${name}' says when it runs after the rounds, but it is not marked after.`;
    default: return f.what satisfies never;
  }
}

/**
 * Every rule of the before and after marks that the steps break, in step order (`order_index`,
 * then as listed) and, for one step, in the order of the shared cases. Steps must stand
 * `Before* → Main+ → After*`, every after-each-round step ahead of every session-end one; a step
 * gets at most one misplaced problem.
 */
export function mixedStepFindings(steps: readonly MixedStepFields[]): MixedStepFinding[] {
  const order = [...steps].sort((a, b) => a.order_index - b.order_index);
  const cards = flowHasCardSteps(order);
  const found: MixedStepFinding[] = [];
  order.forEach((step, i) => {
    const ahead = order.slice(0, i);
    const behind = order.slice(i + 1);
    const marked = stepSegment(step) !== 'main';
    const name = trimStepText(step.title);
    const report = (severity: ValidationSeverity, code: string, what: MixedStepFinding['what']): void => {
      found.push({ severity, code, what, name, turn_id: step.id });
    };
    if (marked && !cards) {
      report('error', 'segment_without_cards', 'without_cards');
      return;
    }
    if (marked && isCardWorkStep(step)) {
      report('error', 'segment_on_card_step', 'on_card_step');
      return;
    }
    const segment = place(step);
    switch (segment) {
      case 'before':
        if (ahead.some((s) => place(s) !== 'before')) {
          report('error', 'segment_before_misplaced', 'before');
        }
        break;
      case 'after':
        if (behind.some((s) => place(s) !== 'after')) {
          report('error', 'segment_after_misplaced', 'after');
        } else if (!atSessionEnd(step) && ahead.some(atSessionEnd)) {
          report('error', 'segment_after_misplaced', 'after_session_end');
        }
        break;
      case 'main':
        break;
      default:
        segment satisfies never;
    }
    if (marked && step.skippable_when != null) {
      report('error', 'segment_skippable', 'skippable');
    }
    if (step.after_cadence != null && stepSegment(step) !== 'after') {
      report('warning', 'after_cadence_without_after', 'cadence');
    }
  });
  return found;
}

export function mixedStepProblems(steps: readonly MixedStepFields[]): ValidationDiagnostic[] {
  return mixedStepFindings(steps).map((f) => ({ severity: f.severity, code: f.code, message: mixedStepFindingText(f), turn_id: f.turn_id }));
}
