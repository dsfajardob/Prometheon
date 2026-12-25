import { describe, expect, it } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type { FlowEdge, FlowGraph, FlowNode, FlowReturnDef, NodeKind } from '@prometheon/contracts';
import { parseAndValidateFlowTreeBundleJson } from './definitionRegistry';
import { composeExpandedPipeline, EXPANDED_FRAME_HEADER_HEIGHT } from './expandedPipeline';
import type { ExpandedPipeline } from './expandedPipeline';
import { useFlowGraphStore } from './flowGraphStore';
import { projectPipelineLayout } from './pipelineLayout';

const agent: NodeKind = { Agent: { agent_id: 'agt_worker', overrides: null, output_globs: [], required_output: null } };
const runs = (flowId: string): NodeKind => ({ SubFlow: { flow_id: flowId, output_kind: 'Asset' } });

/** A node in the steps named, the first its own; `x`/`y` are where its flow saved it. */
function node(id: string, kind: NodeKind, steps: readonly string[] = [], x = 0, y = 0): FlowNode {
  const ports = createDefaultPortsForKind(kind);
  const [first, ...more] = steps;
  const meta = first === undefined ? {} : { ui_meta: { turn_id: first, turn_tasks: more.map((turn_id) => ({ turn_id })) } };
  return { id, label: id, position: { x, y }, kind, inputs: ports.inputs, outputs: ports.outputs, ...meta };
}

function flow(id: string, steps: readonly string[], members: readonly FlowNode[], more: Partial<NonNullable<FlowGraph['ui_meta']>> = {}): FlowGraph {
  const turns = steps.map((step, i) => ({ id: step, order_index: i, title: `Step ${step}`, description: '' }));
  return { id, name: id, description: '', nodes: [node('start', { Start: {} }), ...members, node('end', { End: {} })], edges: [], ui_meta: { turns, is_template: false, ...more } };
}

const edge = (id: string, from: string, to: string): FlowEdge => ({ id, source_node: from, source_port: 'out', target_node: to, target_port: 'in', kind: 'Forward' });

function compose(top: FlowGraph, flows: readonly FlowGraph[], openFrames?: Readonly<Record<string, boolean>>): ExpandedPipeline {
  const byId = new Map(flows.map((f) => [f.id, f]));
  return composeExpandedPipeline(top, { loadFlow: (id) => byId.get(id), openFrames });
}

const nodeOf = (pipeline: ExpandedPipeline, id: string) => pipeline.nodes.find((n) => n.id === id);

describe('composeExpandedPipeline', () => {
  it('opens three levels of flows on one canvas with frame-prefixed ids, ten higher per level, and leaves a fourth folded', () => {
    const top = flow('top', ['s1'], [node('studio', runs('dev'), ['s1'])]);
    const dev = flow('dev', ['d1'], [node('art', runs('art'), ['d1'])]);
    const art = flow('art', ['a1'], [node('sketch', runs('ink'), ['a1'])]);
    const ink = flow('ink', ['i1'], [node('painter', agent, ['i1']), node('again', runs('more'), ['i1'], 300)]);
    const pipeline = compose(top, [dev, art, ink, flow('more', [], [])]);
    const deep = 'top/studio>>dev/art>>art/sketch';
    expect([['studio'], ['top/studio>>dev/art'], [deep], [`${deep}>>ink/painter`], [`${deep}>>ink/again`]].map(([id]) => {
      const found = id === undefined ? undefined : nodeOf(pipeline, id);
      return [found?.kind, found?.zIndex, found?.frameId];
    })).toEqual([
      ['frame', 0, null], ['frame', 10, 'studio'], ['frame', 20, 'top/studio>>dev/art'], ['node', 30, deep], ['folded_frame', 30, deep],
    ]);
    expect(pipeline.levels.map((l) => [l.framePath, l.depth, l.zIndex])).toEqual([
      [null, 0, 0], ['top/studio', 1, 10], ['top/studio>>dev/art', 2, 20], [deep, 3, 30],
    ]);
    expect(pipeline.frameIds).toEqual(['studio', 'top/studio>>dev/art', deep]);
  });

  it('pushes right columns and lower rows away by what an open frame gained and keeps the inner flow as it saved itself', () => {
    const top = flow('top', ['s1', 's2'], [node('studio', runs('dev'), ['s1']), node('critic', agent, ['s2']), node('loose', agent)]);
    const dev = flow('dev', ['d1'], [node('x', agent, ['d1']), node('y', agent, ['d1'], 400, 120)]);
    const [plain, pipeline] = [projectPipelineLayout(top), compose(top, [dev])];
    const [card, frame] = [plain.instancesById.get('studio'), nodeOf(pipeline, 'studio')];
    if (card === undefined || frame === undefined) throw new Error('studio is drawn');
    const [dx, dy] = [frame.width - card.width, frame.height - card.height];
    expect(dx > 0 && dy > 0).toBe(true);
    const moved = (id: string): readonly number[] => {
      const [before, after] = [plain.instancesById.get(id), nodeOf(pipeline, id)];
      return before === undefined || after === undefined ? [] : [after.position.x - before.position.x, after.position.y - before.position.y];
    };
    expect([moved('critic'), moved('end'), moved('loose'), moved('start')]).toEqual([[dx, 0], [dx, 0], [0, dy], [0, 0]]);
    const [box, grown] = [plain.turnBoxes[0], pipeline.levels[0]?.turnBoxes[0]];
    expect([(grown?.width ?? 0) - (box?.width ?? 0), (grown?.height ?? 0) - (box?.height ?? 0)]).toEqual([dx, dy]);
    for (const inner of projectPipelineLayout(dev).instances) {
      expect(nodeOf(pipeline, `top/studio>>dev/${inner.instanceId}`)?.position).toEqual({
        x: frame.position.x + inner.position.x, y: frame.position.y + EXPANDED_FRAME_HEADER_HEIGHT + inner.position.y,
      });
    }
  });

  it('ends arrows at the frame Start, leaves from its End saying what is handed over, routes talk lines out and folds repeats', () => {
    const studio = node('studio', runs('dev'), ['s1', 's2']);
    const top = { ...flow('top', ['s1', 's2'], [node('brief', agent, ['s1']), studio, node('critic', agent, ['s2'])], {
      talk_lines: [{ id: 't1', from_node: 'studio', to_node: 'critic' }],
    }), edges: [edge('e1', 'brief', 'studio'), edge('e2', 'studio', 'critic')] };
    const returns: FlowReturnDef[] = ['assets', 'style'].map((name) => ({ name, source: `x.${name}`, field_type: 'text' }));
    const dev = { ...flow('dev', ['d1'], [node('x', agent, ['d1'])], { interface: { returns } }), edges: [edge('e1', 'start', 'x')] };
    const pipeline = compose(top, [dev]);
    expect(pipeline.edges.map((e) => [e.id, e.source, e.target, e.kind === 'flow' ? e.label : e.leavesFrame])).toEqual([
      ['e1', 'brief', 'top/studio>>dev/start', null],
      ['e2', 'top/studio>>dev/end', 'critic', 'assets, style, the handover'],
      ['talk:t1', 'studio', 'critic', true],
      ['top/studio>>dev/e1', 'top/studio>>dev/start', 'top/studio>>dev/x', null],
    ]);
    const repeat = 'studio::turn::s2';
    expect([nodeOf(pipeline, repeat)?.kind, nodeOf(pipeline, repeat)?.alsoIn]).toEqual(['folded_frame', 'also in Step s1']);
    const opened = compose(top, [dev], { [repeat]: true, studio: false });
    expect([nodeOf(opened, repeat)?.kind, nodeOf(opened, `top/${repeat}>>dev/x`)?.frameId, opened.edges[1]?.source]).toEqual(['frame', repeat, 'studio']);
  });

  it('folds the deepest frames, the last first, once the canvas passes 200 nodes, and says so', () => {
    const top = flow('top', ['s1'], [node('studio', runs('dev'), ['s1'])]);
    const dev = flow('dev', ['d1'], [node('left', runs('big'), ['d1']), node('right', runs('big'), ['d1'], 300)]);
    const big = flow('big', ['b1'], Array.from({ length: 110 }, (_, i) => node(`a${String(i)}`, agent, ['b1'], i * 260)));
    const right = 'top/studio>>dev/right';
    expect([{}, { [right]: false }].map((openFrames) => {
      const pipeline = compose(top, [dev, big], openFrames);
      return [pipeline.nodes.length, pipeline.autoFoldedFrameIds, nodeOf(pipeline, right)?.kind, pipeline.notice];
    })).toEqual([
      [119, [right], 'folded_frame', 'This canvas passed 200 nodes, so it folded its deepest flow.'],
      [119, [], 'folded_frame', null],
    ]);
  });

  it('keeps what was folded per flow across loads, and a load clears the focus', () => {
    const top = flow('top', ['s1'], [node('studio', runs('dev'), ['s1'])]);
    const store = useFlowGraphStore.getState;
    store().loadFlow(top);
    store().setFramesOpen(['studio'], false);
    store().focusFrame('studio');
    store().loadFlow(flow('other', [], []));
    store().loadFlow(top);
    expect([store().frameFoldsByFlowId['top'], store().focusedFrameId]).toEqual([{ studio: false }, null]);
    expect(nodeOf(compose(top, [flow('dev', [], [])], store().frameFoldsByFlowId['top']), 'studio')?.kind).toBe('folded_frame');
  });
});

describe('parseAndValidateFlowTreeBundleJson', () => {
  const config = (id: string, children: readonly string[] = [], more: object = {}): object => ({
    schema_version: 1, flow_id: id, name: id, description: '', is_template: false, engine_class: 'TurnRoundFlowEngine',
    start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } }, end_node: { node_id: 'end', label: 'End', position: { x: 900, y: 0 } },
    turns: [{ id: 'make', order_index: 1, title: 'Make', description: '' }], agents: [], connections: [], inputs: [], loops: [],
    subflow_nodes: children.map((flow_id, i) => ({ node_id: `step_${String(i)}`, label: flow_id, flow_id, output_kind: 'Any', turn_id: 'make', position: { x: 300, y: 0 } })),
    ...more,
  });
  const bundle = (flows: readonly object[], root: string, version = 1): string => JSON.stringify({ schema_version: version, root_flow_id: root, flows });
  const chain = ['f0', 'f1', 'f2', 'f3', 'f4'].map((id, i, all) => config(id, i === 0 ? [] : [all[i - 1] ?? '']));

  it.each([
    ['a flow before the flow that runs it, the root last', bundle([config('art'), config('studio', ['art'])], 'studio'), null],
    ['another schema version', bundle([config('art')], 'art', 2), /schema_version 2/],
    ['a flow after the flow that runs it', bundle([config('studio', ['art']), config('art')], 'art'), /runs "art", which must come before it/],
    ['the root not last', bundle([config('art'), config('studio', ['art'])], 'art'), /must be the last flow/],
    ['a flow twice', bundle([config('art'), config('art')], 'art'), /twice/],
    ['more than 32 flows', bundle(Array.from({ length: 33 }, (_, i) => config(`f${String(i)}`)), 'f32'), /1 to 32 flows, got 33/],
    ['more than three levels', bundle(chain, 'f4'), /flows\[4\]: "f4" nests 4 levels/],
    ['a flow its own check refuses', bundle([config('art', [], { engine_class: 'Other' })], 'art'), /flows\[0\]: Unsupported engine_class/],
  ])('%s', (_case, rawJson, refused) => {
    const result = parseAndValidateFlowTreeBundleJson(rawJson);
    if (refused === null) {
      expect(result.ok && [result.bundle.root_flow_id, result.graphs.map((g) => g.id)]).toEqual(['studio', ['art', 'studio']]);
    } else {
      expect(result.ok ? [] : result.errors).toEqual(expect.arrayContaining([expect.stringMatching(refused)]));
    }
  });
});
