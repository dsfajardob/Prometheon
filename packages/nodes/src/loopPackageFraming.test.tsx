import { cleanup, render, screen } from '@testing-library/react';
import { ReactFlowProvider } from '@xyflow/react';
import { afterEach, describe, expect, it } from 'vitest';
import type { NodeRunStatus, NodeRuntimeState } from '@prometheon/contracts';
import { LoopPackageContainer, loopControllerNodePlugin } from './index';

afterEach(cleanup);

const runtime = (status: NodeRunStatus, iteration: number): NodeRuntimeState => ({
  nodeId: 'loop_flows', status, iteration, tokenUsage: { input_tokens: 0, output_tokens: 0 },
  quotaStatus: 'Healthy', breakReason: null, outputs: {}, logAsset: null, error: null,
});

describe('LoopPackageContainer frames flow steps (1440x900)', () => {
  it.each([
    [2, 'Running', 2, 'pass 2 / 5', '2 flows', '5 passes', true],
    [2, 'Running', 1, 'pass 1 / 5', '2 flows', '5 passes', false],
    [undefined, 'Running', 2, 'round 2 / 5', null, '5 rounds', false],
    [2, 'Succeeded', 3, 'pass 3 / 5', '2 flows', '5 passes', false],
  ] as const)('flows %s, %s at %s reads %s', (flows, status, iteration, readout, flowLabel, guard, lit) => {
    expect(window.innerWidth).toBe(1440);
    const node = loopControllerNodePlugin.createDefaultNode('loop_flows', { x: 0, y: 0 });
    render(
      <ReactFlowProvider>
        <LoopPackageContainer node={node} selected={false} runtime={runtime(status, iteration)} subflowMemberCount={flows} />
      </ReactFlowProvider>,
    );
    const pass = screen.getByTestId('node-iteration-loop_flows');
    expect(pass.textContent).toBe(readout);
    expect(pass.className).toContain('tabular-nums');
    expect(screen.queryByTestId('loop-flow-count-loop_flows')?.textContent ?? null).toBe(flowLabel);
    expect(screen.getByTestId('loop-guards-summary-loop_flows').textContent).toContain(guard);
    expect(screen.getByTestId('node-card-loop_flows').getAttribute('data-feedback-active')).toBe(lit ? 'true' : null);
    expect(screen.getByTestId('port-row-in-feedback').getAttribute('data-feedback-active')).toBe(lit ? 'true' : null);
  });
});
