import { describe, expect, it } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type { FlowNode } from '@prometheon/contracts';
import {
  buildFlowCanvasTopology as reexportedBuildTopology,
  formatMacroSpinePayloadLabel as reexportedFormatPayload,
  handleCanvasConnection as reexportedHandleConnection,
  isHandleCompatibleWithDragSource as reexportedIsHandleCompatible,
  resolveConnectionEdgeKind as reexportedResolveEdgeKind,
  toReactFlowEdge as reexportedToReactFlowEdge,
} from '../../FlowCanvas';
import {
  isFlowCanvasHeatMode,
  resolveAgentDotColor,
  resolveHeatRingClass,
  slugifyConsultPartner,
} from './flowCanvasConstants';
import {
  formatMacroSpinePayloadLabel,
  isWorkspaceInputNode,
  resolveNodeDataPayloadKind,
} from './flowCanvasConsultAndWireless';
import {
  allocateLoopStepNodeId,
  handleCanvasConnection,
  isHandleCompatibleWithDragSource,
  isInternalVisualHandleId,
  resolveConnectionEdgeKind,
  toReactFlowEdge,
} from './flowCanvasEdges';
import {
  buildFlowCanvasTopology,
  buildInstanceDisplayNode,
  getActiveTurnIdsForNode,
  parseProjectedInstanceIdentity,
} from './flowCanvasTopology';

function makeAgentNode(id: string, turnId?: string): FlowNode {
  const ports = createDefaultPortsForKind({
    Agent: { agent_id: 'ag_1', overrides: null, output_globs: [] },
  });
  return {
    id,
    label: 'Agent',
    position: { x: 100, y: 100 },
    kind: { Agent: { agent_id: 'ag_1', overrides: null, output_globs: [] } },
    inputs: ports.inputs,
    outputs: ports.outputs,
    ...(turnId !== undefined ? { ui_meta: { turn_id: turnId } } : {}),
  };
}

describe('FlowCanvas extracted leaf modules', () => {
  it('re-exports every public FlowCanvas helper with identical references', () => {
    expect(reexportedBuildTopology).toBe(buildFlowCanvasTopology);
    expect(reexportedFormatPayload).toBe(formatMacroSpinePayloadLabel);
    expect(reexportedHandleConnection).toBe(handleCanvasConnection);
    expect(reexportedIsHandleCompatible).toBe(isHandleCompatibleWithDragSource);
    expect(reexportedResolveEdgeKind).toBe(resolveConnectionEdgeKind);
    expect(reexportedToReactFlowEdge).toBe(toReactFlowEdge);
  });

  it('validates heat modes, slugifies consult names, and resolves heat rings cleanly', () => {
    expect(isFlowCanvasHeatMode('none')).toBe(true);
    expect(isFlowCanvasHeatMode('tokens')).toBe(true);
    expect(isFlowCanvasHeatMode('iterations')).toBe(true);
    expect(isFlowCanvasHeatMode('unknown')).toBe(false);

    expect(slugifyConsultPartner('  Lead Architect! ')).toBe('lead-architect');
    expect(slugifyConsultPartner('---')).toBe('partner');
    expect(resolveAgentDotColor(null, 0)).toBe('var(--status-accent)');

    expect(
      resolveHeatRingClass('tokens', {
        nodeId: 'n1',
        status: 'Running',
        iteration: 1,
        tokenUsage: { input_tokens: 7_000, output_tokens: 4_000 },
        quotaStatus: 'Healthy',
        breakReason: null,
        outputs: {},
        logAsset: null,
        error: null,
      }),
    ).toContain('ring-status-warning');
    expect(
      resolveHeatRingClass('iterations', {
        nodeId: 'n1',
        status: 'Running',
        iteration: 3,
        tokenUsage: { input_tokens: 0, output_tokens: 0 },
        quotaStatus: 'Healthy',
        breakReason: null,
        outputs: {},
        logAsset: null,
        error: null,
      }),
    ).toContain('ring-status-warning');
  });

  it('allocates unique loop step IDs and detects internal visual handles', () => {
    const existing = [
      makeAgentNode('harness-step-1'),
      makeAgentNode('harness-step-2'),
      makeAgentNode('harness-step-4'),
    ];
    expect(allocateLoopStepNodeId(existing)).toBe('harness-step-5');
    expect(isInternalVisualHandleId('turn-entry')).toBe(true);
    expect(isInternalVisualHandleId('router-out')).toBe(true);
    expect(isInternalVisualHandleId('consult-in')).toBe(true);
    expect(isInternalVisualHandleId('out_result')).toBe(false);
  });

  it('parses projected instance identities and active turns cleanly', () => {
    expect(parseProjectedInstanceIdentity('agent_1::turn::turn_2')).toEqual({
      logicalNodeId: 'agent_1',
      turnId: 'turn_2',
    });
    expect(parseProjectedInstanceIdentity('agent_1')).toEqual({
      logicalNodeId: 'agent_1',
      turnId: null,
    });

    const multiTurnNode: FlowNode = {
      ...makeAgentNode('agent_1', 't1'),
      ui_meta: {
        turn_id: 't1',
        turn_tasks: [
          { turn_id: 't2', task_prompt: 'Review diff' },
          { turn_id: 'missing', task_prompt: 'Ignored' },
        ],
      },
    };
    expect(
      getActiveTurnIdsForNode(multiTurnNode, new Set(['t1', 't2'])),
    ).toEqual(['t1', 't2']);

    const overridden = buildInstanceDisplayNode(
      multiTurnNode,
      't2',
      false,
      'Review diff',
    );
    expect(overridden.ui_meta?.turn_id).toBe('t2');
    expect(
      'Agent' in overridden.kind ? overridden.kind.Agent.overrides?.main_prompt : null,
    ).toBe('Review diff');
  });

  it('classifies workspace inputs and formats macro-spine payload labels', () => {
    const snapshot = {
      repo_root: '/repo',
      commit_sha: '0123456789abcdef',
      hidden_ref: 'refs/prometheon/snap',
    };
    const ports = createDefaultPortsForKind({
      Input: { value: { Workspace: snapshot } },
    });
    const workspaceInput: FlowNode = {
      id: 'in_ws',
      label: 'Workspace',
      position: { x: 0, y: 0 },
      kind: { Input: { value: { Workspace: snapshot } } },
      inputs: ports.inputs,
      outputs: ports.outputs,
    };
    expect(isWorkspaceInputNode(workspaceInput)).toBe(true);
    expect(
      resolveNodeDataPayloadKind(
        workspaceInput,
        new Map([[workspaceInput.id, workspaceInput]]),
        new Map(),
        [],
      ),
    ).toBe('Workspace');
    expect(formatMacroSpinePayloadLabel(['Spec', 'Code'])).toContain('Spec');
  });
});
