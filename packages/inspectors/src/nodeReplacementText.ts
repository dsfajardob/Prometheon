import type { FlowInputMediaKind, LoopEndConditionSummary, NodeKindTag, NodeReplacementMessage, ValidationError } from '@prometheon/contracts';
import { getLocale, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);
const kindWord = (kind: NodeKindTag): string => tr(`inspector.kind.${kind}`);
const modeWord = (mode: FlowInputMediaKind): string => tr(`nodeReplace.mode.${mode}`);
const outputWord = (output: string | null): string => output ?? tr('nodeReplace.msg.unknown');

/** How a loop ends, in the person's language (the inspectors' twin of the nodes' `loopEndConditionText`). */
export function loopEndText(summary: LoopEndConditionSummary): string {
  const parts: string[] = [];
  if (summary.exitWhen !== null) {
    parts.push(summary.isCheckerApproval ? tr('nodes.loopEnd.checker') : tr('nodes.loopEnd.holds', { condition: summary.exitWhen }));
  }
  if (summary.dataConditionCount > 0) {
    parts.push(tr(summary.dataConditionCount === 1 ? 'nodes.loopEnd.data.one' : 'nodes.loopEnd.data.other', { count: summary.dataConditionCount }));
  }
  return parts.length > 0 ? parts.join(', ') : tr('nodes.loopEnd.none');
}

/** Says a graph error; the canvas passes its own (inspectors cannot import the canvas). */
export type ValidationErrorWords = (error: ValidationError) => string;

/** One replacement message in the person's language; node names and port ids stay as they are. */
export function replacementMessageText(message: NodeReplacementMessage, validationText?: ValidationErrorWords): string {
  switch (message.code) {
    case 'self_loop': return tr('nodeReplace.msg.selfLoop', { edge: message.edge });
    case 'upstream_missing': return tr('nodeReplace.msg.upstreamMissing', { edge: message.edge });
    case 'upstream_no_inputs': return tr('nodeReplace.msg.upstreamNoInputs', { edge: message.edge, source: message.source, label: message.label });
    case 'upstream_loopback_needs_loop': return tr('nodeReplace.msg.loopBackNeedsLoop', { edge: message.edge, source: message.source, kind: kindWord(message.kind) });
    case 'upstream_no_port': return tr('nodeReplace.msg.upstreamNoPort', { source: message.source, dataType: message.dataType, label: message.label });
    case 'downstream_missing': return tr('nodeReplace.msg.downstreamMissing', { edge: message.edge });
    case 'downstream_no_outputs': return tr('nodeReplace.msg.downstreamNoOutputs', { edge: message.edge, target: message.target, label: message.label });
    case 'downstream_no_port': return tr('nodeReplace.msg.downstreamNoPort', { label: message.label, target: message.target, dataType: message.dataType });
    case 'asset_required': return tr('nodeReplace.msg.assetRequired', { label: message.label, output: outputWord(message.output), target: message.target });
    case 'asset_edge': return tr('nodeReplace.msg.assetEdge', { label: message.label, output: outputWord(message.output), port: message.sourcePort, target: message.target });
    case 'loop_data': return tr('nodeReplace.msg.loopData', { label: message.label, output: message.output, edge: message.edge, loop: message.loop });
    case 'loop_answer': return tr('nodeReplace.msg.loopAnswer', { loop: message.loop, label: message.label });
    case 'auto_decision': return tr('nodeReplace.msg.autoDecision', { label: message.label, output: message.output, gate: message.gate });
    case 'validation': return message.error !== undefined && validationText !== undefined ? validationText(message.error) : message.text;
    case 'lost_prompt': return tr('nodeReplace.msg.lostPrompt');
    case 'lost_globs': return tr('nodeReplace.msg.lostGlobs', { globs: message.globs });
    case 'lost_gate_role': return tr('nodeReplace.msg.lostGateRole', { role: message.role });
    case 'lost_loop': return tr(message.maxRounds === 1 ? 'nodeReplace.msg.lostLoop.one' : 'nodeReplace.msg.lostLoop.other', { count: message.maxRounds, end: loopEndText(message.end) });
    case 'lost_input_mode': return message.mode === null ? tr('nodeReplace.msg.lostInputPlain') : tr('nodeReplace.msg.lostInputMode', { mode: modeWord(message.mode) });
    case 'lost_input_kind': return tr('nodeReplace.msg.lostInputKind', { kind: kindWord(message.kind) });
    case 'not_found': return tr('nodeReplace.msg.notFound', { node: message.node });
    case 'boundary': return tr('nodeReplace.msg.boundary');
    case 'input_label': return tr('nodeReplace.inputLabel', { mode: modeWord(message.mode) });
    case 'loop_subtitle': return tr('nodeReplace.loopSubtitle');
    case 'no_compatible_ports': return tr('nodeReplace.msg.noPorts', { source: message.source, target: message.target });
    case 'node_missing': return tr('nodeReplace.msg.nodeMissing', { node: message.node });
    case 'replace_with_boundary': return tr('nodeReplace.msg.withBoundary');
    case 'cannot_replace': return tr('nodeReplace.msg.cannotReplace', { node: message.node });
    case 'candidate_missing': return tr('nodeReplace.msg.candidateMissing', { candidate: message.candidate });
    default: return message satisfies never;
  }
}
