import type {
  FlowInterfaceFinding, SubflowNodeFinding, SubflowReadFinding, SubflowTreeFinding,
} from '@prometheon/contracts';
import { formatNumber, getLocale, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { formatContextRefProblem } from '../session/repeatProblemWords';
import { dataFieldText } from './dataFieldWords';

// The flow-step and flow-interface problems of `@prometheon/contracts` in the language in force:
// the contracts keep the codes and the engine's English sentences, the canvas says them here.

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);
const count = (n: number): string => formatNumber(n, getLocale());

/** Why a flow step cannot read a name. */
function readText(f: SubflowReadFinding): string {
  return f.why === 'name' ? formatContextRefProblem(f.problem, f.text) : tr('subflowRule.laterStep', { node: f.node, step: f.step });
}

/** A problem of the tree of flows below a top flow. */
export function formatSubflowTreeFinding(f: SubflowTreeFinding): string {
  switch (f.code) {
    case 'subflow_self_cycle': return tr('subflowRule.selfCycle');
    case 'subflow_cycle': return tr('subflowRule.cycle', { outer: f.outer, inner: f.inner });
    case 'subflow_target_missing': return tr('subflowRule.targetMissing', { flow: f.flow, step: f.step });
    case 'subflow_output_mismatch': return tr('subflowRule.outputMismatch', { flow: f.flow, kind: f.kind });
    case 'subflow_missing_required_given': return tr('subflowRule.missingGiven', { step: f.step, name: f.name, flow: f.flow });
    case 'subflow_broken_return_ref': return tr('subflowRule.brokenReturn', { step: f.step, name: f.name, flow: f.flow });
    case 'subflow_tree_too_large': return tr('subflowRule.treeTooLarge', { max: count(f.max) });
    case 'subflow_max_depth': return tr('subflowRule.maxDepth', { levels: count(f.levels), max: count(f.max) });
    default: return f satisfies never;
  }
}

/** A problem of a flow step inside its own graph. */
export function formatSubflowNodeFinding(f: SubflowNodeFinding): string {
  switch (f.code) {
    case 'step_disallows_subflow': return tr('subflowRule.stepDisallows', { step: f.step });
    case 'subflow_input_too_long': return tr('subflowRule.inputTooLong', { name: f.name, max: count(f.max) });
    case 'subflow_input_ref_invalid': return tr('subflowRule.inputRef', { name: f.name, text: `{${f.text}}`, problem: readText(f.read) });
    case 'subflow_given_invalid': {
      const g = f.given;
      switch (g.what) {
        case 'too_many': return tr('subflowRule.given.tooMany', { name: f.name, n: count(g.count), max: count(g.max) });
        case 'bad_name': return tr('subflowRule.given.badName', { name: f.name, given: g.given });
        case 'twice': return tr('subflowRule.given.twice', { name: f.name, given: g.given });
        case 'too_long': return tr('subflowRule.given.tooLong', { name: f.name, given: g.given, max: count(g.max) });
        case 'read': return tr('subflowRule.given.read', { name: f.name, given: g.given, problem: readText(g.read) });
        default: return g satisfies never;
      }
    }
    default: return f satisfies never;
  }
}

/** A problem of what a flow takes and returns. */
export function formatFlowInterfaceFinding(f: FlowInterfaceFinding): string {
  switch (f.code) {
    case 'flow_takes_invalid': return tr('flowInterface.takes', { why: f.field !== undefined ? dataFieldText(f.field) : f.why });
    case 'flow_returns_too_many': return tr('flowInterface.tooMany', { max: count(f.max) });
    case 'flow_return_name_invalid': return tr('flowInterface.nameInvalid', { name: f.name });
    case 'flow_return_name_reserved': return tr('flowInterface.nameReserved', { name: f.name });
    case 'flow_return_duplicate': return tr('flowInterface.duplicate', { name: f.name });
    case 'flow_return_source_invalid': return tr('flowInterface.source', { name: f.name, problem: formatContextRefProblem(f.problem, f.text) });
    default: return f satisfies never;
  }
}
