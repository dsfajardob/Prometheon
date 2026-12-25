import { useMemo } from 'react';
import type { ReactElement } from 'react';
import { collectNestedFlowPreview } from '@prometheon/contracts';
import type { FlowGraph, FlowId, SubflowRulesFlow } from '@prometheon/contracts';
import { SectionHeading } from '@prometheon/ui';

/** A flow graph as the flow-step rules read it: its name and its flow steps. */
function rulesFlow(graph: FlowGraph): SubflowRulesFlow {
  return {
    flow_id: graph.id,
    name: graph.name,
    turns: [],
    agents: [],
    subflow_nodes: graph.nodes.flatMap((node) => ('SubFlow' in node.kind ? [{
      node_id: node.id,
      label: node.label,
      flow_id: node.kind.SubFlow.flow_id,
      pinned_version: node.kind.SubFlow.pinned_version ?? null,
      output_kind: node.kind.SubFlow.output_kind,
      turn_id: node.ui_meta?.turn_id ?? null,
      enabled: node.ui_meta?.enabled ?? null,
    }] : [])),
  };
}

const DEPTH_INDENT = ['', 'pl-4', 'pl-8'] as const;

/**
 * The flows a session of `flow` runs inside, each under the step that runs it, with the version it
 * runs. The daemon fixes every version when the top session starts; a flow pinned to an older
 * version is shown by its current name.
 */
export function SubFlowLaunchPreview(props: {
  readonly flow: FlowGraph;
  readonly flows: readonly FlowGraph[];
}): ReactElement | null {
  const { flow, flows } = props;
  const rows = useMemo(() => {
    const byId = new Map<FlowId, FlowGraph>(flows.map((f) => [f.id, f]));
    return collectNestedFlowPreview(rulesFlow(flow), (id) => {
      const found = byId.get(id);
      return found === undefined ? undefined : rulesFlow(found);
    });
  }, [flow, flows]);
  if (rows.length === 0) return null;
  return (
    <section data-testid="new-session-nested-flows" className="space-y-1.5">
      <SectionHeading title="Flows inside" count={rows.length} hint="Each version is fixed when the session starts" />
      <ul className="space-y-1 text-xs">
        {rows.map((row, index) => (
          <li
            key={`${String(index)}:${row.node_id}`}
            data-testid="new-session-nested-flow"
            className={`flex min-w-0 items-baseline gap-1.5 ${DEPTH_INDENT[row.depth - 1] ?? 'pl-8'}`}
          >
            <span className="shrink-0 text-muted-foreground">{row.step_label}</span>
            <span aria-hidden="true" className="text-muted-foreground">›</span>
            {row.flow_name === null ? (
              <span className="truncate text-status-error">{`The flow '${row.flow_id}' was not found`}</span>
            ) : (
              <span className="truncate font-medium text-foreground">{row.flow_name}</span>
            )}
            <span className="shrink-0 tabular-nums text-muted-foreground">
              {row.pinned_version === null ? 'latest version' : `v${String(row.pinned_version)}`}
            </span>
          </li>
        ))}
      </ul>
    </section>
  );
}
