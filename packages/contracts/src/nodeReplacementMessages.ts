import type { FlowInputMediaKind, ValidationError } from './bindings';
import type { LoopEndConditionSummary } from './loopPolicyRules';
import type { NodeKindTag } from './plugins';

/**
 * Why a node replacement is refused, lost or named, as data: the screen says it in the person's language.
 * Names (`label`, `source`, `loop`…) are the nodes' own names; `output` is an output kind or a node kind.
 */
export type NodeReplacementMessage =
  | { readonly code: 'self_loop'; readonly edge: string }
  | { readonly code: 'upstream_missing'; readonly edge: string }
  | { readonly code: 'upstream_no_inputs'; readonly edge: string; readonly source: string; readonly label: string }
  | { readonly code: 'upstream_loopback_needs_loop'; readonly edge: string; readonly source: string; readonly kind: NodeKindTag }
  | { readonly code: 'upstream_no_port'; readonly source: string; readonly dataType: string; readonly label: string }
  | { readonly code: 'downstream_missing'; readonly edge: string }
  | { readonly code: 'downstream_no_outputs'; readonly edge: string; readonly target: string; readonly label: string }
  | { readonly code: 'downstream_no_port'; readonly label: string; readonly target: string; readonly dataType: string }
  | { readonly code: 'asset_required'; readonly label: string; readonly output: string | null; readonly target: string }
  | { readonly code: 'asset_edge'; readonly label: string; readonly output: string | null; readonly sourcePort: string; readonly target: string }
  | { readonly code: 'loop_data'; readonly label: string; readonly output: string; readonly edge: string; readonly loop: string }
  | { readonly code: 'loop_answer'; readonly loop: string; readonly label: string }
  | { readonly code: 'auto_decision'; readonly label: string; readonly output: string; readonly gate: string }
  | { readonly code: 'validation'; readonly text: string; readonly error?: ValidationError }
  | { readonly code: 'lost_prompt' }
  | { readonly code: 'lost_globs'; readonly globs: string }
  | { readonly code: 'lost_gate_role'; readonly role: string }
  | { readonly code: 'lost_loop'; readonly maxRounds: number; readonly end: LoopEndConditionSummary }
  | { readonly code: 'lost_input_mode'; readonly mode: FlowInputMediaKind | null }
  | { readonly code: 'lost_input_kind'; readonly kind: NodeKindTag }
  | { readonly code: 'not_found'; readonly node: string }
  | { readonly code: 'boundary' }
  | { readonly code: 'input_label'; readonly mode: FlowInputMediaKind }
  | { readonly code: 'loop_subtitle' }
  | { readonly code: 'no_compatible_ports'; readonly source: string; readonly target: string }
  | { readonly code: 'node_missing'; readonly node: string }
  | { readonly code: 'replace_with_boundary' }
  | { readonly code: 'cannot_replace'; readonly node: string }
  | { readonly code: 'candidate_missing'; readonly candidate: string };
