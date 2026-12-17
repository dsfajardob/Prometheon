import type {
  CreateSessionRequest,
  FlowInputBindingDef,
  FlowInputMediaKind,
  NodeId,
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
  return `${String(count)} ${word}${count === 1 ? '' : 's'}`;
}

/** Plain sentences that say what a launch will do, in the order a person reads them. */
export function formatLaunchSummary(
  req: CreateSessionRequest,
  report: SessionPreflightReport | null,
  stepTitles: ReadonlyMap<StepId, string>,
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
  lines.push(
    req.max_rounds !== undefined && req.max_rounds !== null
      ? `Stops after ${plural(req.max_rounds, 'round')} and asks you.`
      : "Keeps the flow's round limit.",
  );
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
 * in `node_overrides`, so a node the flow or the project turns off runs in this session.
 */
export function setNodeEnabled(
  req: CreateSessionRequest,
  nodeId: NodeId,
  enabled: boolean,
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
    disabled_node_ids: enabled ? disabled : [...disabled, nodeId],
    node_overrides: overrides,
  };
}
