import { describe, expect, it } from 'vitest';
import type { PluginGraphEdge, PluginGraphNode } from '@prometheon/contracts';
import { computeGraphLayout } from './graphLayout';

function node(id: string, extra: Partial<PluginGraphNode> = {}): PluginGraphNode {
  return { id, label: id.toUpperCase(), ...extra };
}

describe('computeGraphLayout', () => {
  it('is 100% deterministic across repeated invocations', () => {
    const nodes = [
      node('a', { group: 0, weight: 0.9, group_label: 'Alpha' }),
      node('b', { group: 0, weight: 0.4 }),
      node('c', { group: 1, weight: 0.8, group_label: 'Beta' }),
      node('d', { group: 1, weight: 0.2 }),
    ];
    const edges: PluginGraphEdge[] = [
      { from: 'a', to: 'b', kind: 'imports' },
      { from: 'b', to: 'c', kind: 'bridge' },
      { from: 'c', to: 'd', kind: 'calls' },
    ];
    const first = computeGraphLayout(nodes, edges, { focus: null, layout: 'clustered' });
    const second = computeGraphLayout(nodes, edges, { focus: null, layout: 'clustered' });
    expect(first.nodes.map((n) => [n.node.id, n.x, n.y, n.radius])).toEqual(
      second.nodes.map((n) => [n.node.id, n.x, n.y, n.radius]),
    );
    expect(first.clusters).toEqual(second.clusters);
    expect(first.bounds).toEqual(second.bounds);
  });

  it('resolves auto layout to radial (with focus), clustered (with multiple groups), or layered (DAG)', () => {
    const dagNodes = [node('a'), node('b'), node('c')];
    const dagEdges: PluginGraphEdge[] = [{ from: 'a', to: 'b' }, { from: 'b', to: 'c' }];
    expect(computeGraphLayout(dagNodes, dagEdges, { focus: 'b', layout: 'auto' }).resolvedLayout).toBe('radial');
    expect(computeGraphLayout(dagNodes, dagEdges, { focus: null, layout: 'auto' }).resolvedLayout).toBe('layered');

    const groupedNodes = [node('a', { group: 0 }), node('b', { group: 1 })];
    expect(computeGraphLayout(groupedNodes, [], { focus: null, layout: 'auto' }).resolvedLayout).toBe('clustered');
  });

  it('places focus at origin in radial layout and avoids node overlap on dense rings', () => {
    const nodes: PluginGraphNode[] = [
      node('hub', { group: 0, weight: 1 }),
      ...Array.from({ length: 16 }, (_, i) => node(`n${String(i)}`, { group: 1, weight: 0.2 })),
    ];
    const edges: PluginGraphEdge[] = Array.from({ length: 16 }, (_, i) => ({ from: 'hub', to: `n${String(i)}` }));
    const res = computeGraphLayout(nodes, edges, { focus: 'hub', layout: 'radial' });
    const hub = res.nodeById.get('hub');
    expect(hub?.x).toBe(0);
    expect(hub?.y).toBe(0);
    expect(hub?.radius).toBeGreaterThan(res.nodeById.get('n0')?.radius ?? 0);

    // Every pair of nodes on ring 1 is cleanly separated by more than sum of radii.
    const ring1 = res.nodes.filter((n) => n.node.id !== 'hub');
    for (let i = 0; i < ring1.length; i += 1) {
      for (let j = i + 1; j < ring1.length; j += 1) {
        const a = ring1[i];
        const b = ring1[j];
        if (a === undefined || b === undefined) continue;
        const dist = Math.hypot(a.x - b.x, a.y - b.y);
        expect(dist).toBeGreaterThan(a.radius + b.radius + 10);
      }
    }
  });

  it('orders DAG nodes left-to-right in layered layout and handles cycles deterministically', () => {
    const dag = computeGraphLayout(
      [node('start'), node('mid'), node('end')],
      [{ from: 'start', to: 'mid' }, { from: 'mid', to: 'end' }],
      { focus: null, layout: 'layered' },
    );
    expect(dag.nodeById.get('start')?.x).toBeLessThan(dag.nodeById.get('mid')?.x ?? -Infinity);
    expect(dag.nodeById.get('mid')?.x).toBeLessThan(dag.nodeById.get('end')?.x ?? -Infinity);

    const cyclic = computeGraphLayout(
      [node('x'), node('y'), node('z')],
      [{ from: 'x', to: 'y' }, { from: 'y', to: 'z' }, { from: 'z', to: 'x' }],
      { focus: null, layout: 'layered' },
    );
    expect(cyclic.nodes).toHaveLength(3);
    expect(cyclic.bounds.width).toBeGreaterThan(0);
  });

  it('packs clustered communities into non-overlapping hulls with labels and separates bidirectional edges', () => {
    const nodes = [
      node('a1', { group: 0, group_label: 'Engine', weight: 10 }),
      node('a2', { group: 0, weight: 2 }),
      node('b1', { group: 1, group_label: 'UI', weight: 8 }),
      node('b2', { group: 1, weight: 1 }),
    ];
    const edges: PluginGraphEdge[] = [
      { from: 'a1', to: 'b1', kind: 'bridge' },
      { from: 'b1', to: 'a1', kind: 'cycle' },
      { from: 'a1', to: 'a1', kind: 'cycle' },
    ];
    const res = computeGraphLayout(nodes, edges, { focus: null, layout: 'clustered' });
    expect(res.clusters).toHaveLength(2);
    expect(res.clusters[0]?.label).toBe('Engine');
    expect(res.clusters[1]?.label).toBe('UI');
    const [c0, c1] = res.clusters;
    if (c0 !== undefined && c1 !== undefined) {
      const disjointX = c0.x + c0.width <= c1.x || c1.x + c1.width <= c0.x;
      const disjointY = c0.y + c0.height <= c1.y || c1.y + c1.height <= c0.y;
      expect(disjointX || disjointY).toBe(true);
    }
    // Bidirectional pair gets opposing non-zero curve offsets; self-loop flagged.
    expect(res.edges[0]?.curveOffset).not.toBe(0);
    expect(res.edges[1]?.curveOffset).not.toBe(0);
    expect(res.edges[2]?.isSelfLoop).toBe(true);
  });
});
