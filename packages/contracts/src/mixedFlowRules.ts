import type { AfterCadence, FlowTurnDef, StepSegment, ValidationDiagnostic, ValidationSeverity } from './bindings';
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

/**
 * Every rule of the before and after marks that the steps break, in step order (`order_index`,
 * then as listed) and, for one step, in the order of the shared cases. Steps must stand
 * `Before* → Main+ → After*`, every after-each-round step ahead of every session-end one; a step
 * gets at most one misplaced problem.
 */
export function mixedStepProblems(steps: readonly MixedStepFields[]): ValidationDiagnostic[] {
  const order = [...steps].sort((a, b) => a.order_index - b.order_index);
  const cards = flowHasCardSteps(order);
  const found: ValidationDiagnostic[] = [];
  order.forEach((step, i) => {
    const ahead = order.slice(0, i);
    const behind = order.slice(i + 1);
    const marked = stepSegment(step) !== 'main';
    const name = trimStepText(step.title);
    const report = (severity: ValidationSeverity, code: string, message: string): void => {
      found.push({ severity, code, message, turn_id: step.id });
    };
    if (marked && !cards) {
      report('error', 'segment_without_cards', `Step '${name}' is marked before or after, but this flow has no step that works card by card.`);
      return;
    }
    if (marked && isCardWorkStep(step)) {
      report('error', 'segment_on_card_step', `Step '${name}' plans cards or works card by card: it cannot be marked before or after.`);
      return;
    }
    const segment = place(step);
    switch (segment) {
      case 'before':
        if (ahead.some((s) => place(s) !== 'before')) {
          report('error', 'segment_before_misplaced', `Step '${name}' is marked before: only steps marked before may come ahead of it.`);
        }
        break;
      case 'after':
        if (behind.some((s) => place(s) !== 'after')) {
          report('error', 'segment_after_misplaced', `Step '${name}' is marked after: only steps marked after may follow it.`);
        } else if (!atSessionEnd(step) && ahead.some(atSessionEnd)) {
          report('error', 'segment_after_misplaced', `Step '${name}' runs after each round: it must come before every step that runs at session end.`);
        }
        break;
      case 'main':
        break;
      default:
        segment satisfies never;
    }
    if (marked && step.skippable_when != null) {
      report('error', 'segment_skippable', `Step '${name}' is marked before or after: it cannot also be left out at launch.`);
    }
    if (step.after_cadence != null && stepSegment(step) !== 'after') {
      report('warning', 'after_cadence_without_after', `Step '${name}' says when it runs after the rounds, but it is not marked after.`);
    }
  });
  return found;
}
