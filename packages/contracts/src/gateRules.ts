import type { GateKind, OpenGate } from './bindings';

/**
 * Whether the gate can send its work back (the daemon answers 409 otherwise): its kind sends
 * back, and a review node's gate only when a step of the session feeds the review.
 */
export function gateCanSendBack(gate: Pick<OpenGate, 'kind' | 'sends_back'>): boolean {
  return gate.sends_back !== false && kindSendsBack(gate.kind);
}

function kindSendsBack(kind: GateKind): boolean {
  switch (kind) {
    case 'approve_output':
    case 'approve_card':
    case 'approve_fix':
    case 'node_human_review':
      return true;
    case 'select_items':
    case 'confirm_delivery':
    case 'limit_decision':
    case 'pre_turn_wait_for_me':
      return false;
    default:
      return kind satisfies never;
  }
}

/** The label of a gate's go-on action: a wait asks to continue, everything else to approve. */
export function gateGoOnLabel(kind: GateKind): 'Continue' | 'Approve' {
  return kind === 'pre_turn_wait_for_me' || kind === 'limit_decision' ? 'Continue' : 'Approve';
}
