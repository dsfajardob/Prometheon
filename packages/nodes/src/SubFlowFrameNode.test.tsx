import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { FlowNode, NodeCardProps } from '@prometheon/contracts';
import type { NodeProps } from '@xyflow/react';
import { SubFlowInnerFlowNodeView } from './SubFlowFrameNode';
import type { SubFlowInnerFlowNode } from './SubFlowFrameNode';

afterEach(() => {
  cleanup();
});

const SAMPLE_NODE: FlowNode = {
  id: 'n_inner',
  kind: { Agent: { output_globs: [] } },
  label: 'Reviewer',
  position: { x: 0, y: 0 },
  inputs: [],
  outputs: [],
};

function StubCard(props: NodeCardProps): ReactElement {
  return (
    <div>
      <span>{props.node.label}</span>
      <button type="button" data-testid="nested-card-btn">
        Nested
      </button>
    </div>
  );
}

function makeNodeProps(onOpenFlow: () => void): NodeProps<SubFlowInnerFlowNode> {
  return {
    id: 'inner_1',
    type: 'prometheon-subflow-inner',
    data: {
      node: SAMPLE_NODE,
      Card: StubCard,
      onOpenFlow,
    },
    selected: false,
    dragging: false,
    draggable: false,
    selectable: false,
    deletable: false,
    isConnectable: false,
    zIndex: 0,
    positionAbsoluteX: 0,
    positionAbsoluteY: 0,
  };
}

describe('SubFlowInnerFlowNodeView keyboard accessibility', () => {
  it('exposes button role, tabIndex, aria-label and opens flow on Enter, Space, or double-click without hijacking nested buttons', () => {
    const onOpenFlow = vi.fn();
    render(<SubFlowInnerFlowNodeView {...makeNodeProps(onOpenFlow)} />);

    const host = screen.getByTestId('subflow-inner-n_inner');
    expect(host.getAttribute('role')).toBe('button');
    expect(host.getAttribute('tabindex')).toBe('0');
    expect(host.getAttribute('aria-label')).toBeTruthy();

    fireEvent.keyDown(host, { key: 'Enter' });
    fireEvent.keyDown(host, { key: ' ' });
    fireEvent.doubleClick(host);
    expect(onOpenFlow).toHaveBeenCalledTimes(3);

    // Key presses originating on a nested button must not be hijacked by the outer container.
    fireEvent.keyDown(screen.getByTestId('nested-card-btn'), { key: 'Enter' });
    expect(onOpenFlow).toHaveBeenCalledTimes(3);
  });
});
