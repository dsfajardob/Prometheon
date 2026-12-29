import type { ReactElement } from 'react';
import { THEME_PART_KINDS, THEME_PART_VARIANTS } from '@prometheon/contracts';
import type { Value } from '@prometheon/contracts';
import { StatusIndicator, part, useThemeRuntime } from '@prometheon/ui';
import type { SpecimenEntry } from '../specimenContext';

function edgeRecord(edges: Readonly<Record<string, Value>>, kind: string): Readonly<Record<string, Value>> {
  const value = edges[kind];
  return typeof value === 'object' && value !== null && !Array.isArray(value) ? value : {};
}

function edgeDash(entry: Readonly<Record<string, Value>>): string | undefined {
  const dash = entry['dash'];
  if (!Array.isArray(dash) || dash.length === 0) return undefined;
  const nums = dash.filter((v): v is number => typeof v === 'number' && Number.isFinite(v));
  return nums.length > 0 ? nums.join(' ') : undefined;
}

function GraphSpecimen(): ReactElement {
  const { graph } = useThemeRuntime();
  const rawEdges = graph['edges'];
  const edges = typeof rawEdges === 'object' && rawEdges !== null && !Array.isArray(rawEdges) ? rawEdges : {};

  return (
    <div {...part('graph-canvas')} className="flex flex-col gap-3 rounded-lg border border-border bg-canvas p-3 text-canvas-foreground">
      <div {...part('step-frame', { variant: 'plain' })} className="flex flex-col gap-2 rounded-lg border border-border bg-card/40 p-2.5">
        <div {...part('step-title', { status: 'running' })} className="text-xs font-semibold text-foreground">Step 1 · draft</div>
        <div {...part('loop-frame')} className="grid grid-cols-2 gap-2 rounded-md border border-dashed border-border-strong p-2">
          {THEME_PART_VARIANTS['node-card'].map((variant) => (
            <div key={variant} {...part('node-card', { variant, kind: 'agent', status: variant === 'banner' ? 'running' : 'done' })} className="overflow-hidden rounded-lg border border-border bg-card text-card-foreground shadow-card">
              <div {...part('node-header', { variant, kind: 'agent', status: variant === 'banner' ? 'running' : 'done' })} className="flex items-center justify-between gap-1 border-b border-border bg-secondary/50 px-2.5 py-1.5 text-2xs font-medium">
                <span>{variant}</span>
                <StatusIndicator shape={variant === 'banner' ? 'running' : 'done'} />
              </div>
              <div className="px-2.5 py-1.5 text-3xs text-muted-foreground">output · Text</div>
              <div {...part('node-footer')} className="flex items-center justify-between border-t border-border px-2.5 py-1 text-3xs text-muted-foreground">
                <span>{variant === 'banner' ? 'In' : 'Feeds'}</span>
                <div className="flex items-center gap-1">
                  {THEME_PART_VARIANTS.port.map((shape) => (
                    <span key={shape} {...part('port', { variant: shape, kind: shape === 'dot' ? 'input' : 'output' })} className="size-2 rounded-full border border-port-border bg-port-bg" />
                  ))}
                </div>
              </div>
            </div>
          ))}
        </div>
      </div>
      <div className="grid grid-cols-2 gap-1.5">
        {THEME_PART_KINDS['edge-label'].map((kind) => {
          const entry = edgeRecord(edges, kind);
          const color = typeof entry['color'] === 'string' && entry['color'].length > 0 ? entry['color'] : 'var(--edge-default)';
          const width = typeof entry['width'] === 'number' && Number.isFinite(entry['width']) ? entry['width'] : 1.75;
          const opacity = typeof entry['opacity'] === 'number' && Number.isFinite(entry['opacity']) ? entry['opacity'] : 1;
          return (
            <div key={kind} {...part('well')} className="flex items-center gap-2 rounded-sm bg-card/70 px-2 py-1">
              <svg aria-hidden="true" viewBox="0 0 44 10" className="h-2.5 w-11 shrink-0 overflow-visible">
                <line x1={0} y1={5} x2={36} y2={5} stroke={color} strokeWidth={width} strokeDasharray={edgeDash(entry)} opacity={opacity} />
                <polygon points="36,2 43,5 36,8" fill={color} opacity={opacity} />
              </svg>
              <span {...part('edge-label', { kind })} className="truncate font-mono text-3xs text-muted-foreground">{kind}</span>
            </div>
          );
        })}
      </div>
      <div className="flex items-center justify-between gap-2">
        <div {...part('minimap')} className="h-8 w-20 rounded-sm border border-border bg-minimap-mask p-1">
          <div className="h-2 w-6 rounded-xs bg-minimap-node" />
        </div>
        <div {...part('graph-controls')} className="inline-flex items-center gap-1 rounded-md border border-border bg-popover px-2 py-1 font-mono text-2xs text-popover-foreground shadow-card">
          <span>−</span><span>100%</span><span>+</span>
        </div>
      </div>
    </div>
  );
}

export const specimenEntry: SpecimenEntry = {
  id: 'graph',
  title: 'Graph & edges',
  order: 50,
  parts: [
    'graph-canvas', 'node-card', 'node-header', 'node-footer', 'step-frame',
    'step-title', 'loop-frame', 'port', 'edge-label', 'minimap', 'graph-controls',
  ],
  render: (): ReactElement => <GraphSpecimen />,
};
