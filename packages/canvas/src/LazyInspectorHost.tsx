import { Suspense, createElement, lazy, useState } from 'react';
import type { ComponentType, LazyExoticComponent, ReactElement } from 'react';
import { getNodeKindTag } from '@prometheon/contracts';
import type {
  FlowNode,
  InspectorPanelProps,
  InspectorPlugin,
  NodeId,
  PluginRegistry,
} from '@prometheon/contracts';
import {
  selectNodeLogs,
  selectNodeRuntime,
  useRunTelemetryStore,
} from '@prometheon/domain';
import { Button, DrawerShell } from '@prometheon/ui';
import { SlidersHorizontal, Terminal, Trash2 } from 'lucide-react';

export interface LazyInspectorHostProps {
  readonly node: FlowNode;
  readonly registry: PluginRegistry;
  readonly apiBaseUrl: string;
  readonly onClose: () => void;
  readonly onUpdateNode: (updated: FlowNode) => void;
  readonly onDeleteNode?: (nodeId: NodeId) => void;
}

type InspectorHostMode = 'inspect' | 'config';

type LazyInspectorComponent = LazyExoticComponent<
  ComponentType<InspectorPanelProps>
>;

// Module-level cache keyed by InspectorPlugin.id so React.lazy wrappers are
// created once per plugin and never remounted across re-renders.
const lazyInspectorCache = new Map<string, LazyInspectorComponent>();

function getLazyInspectorComponent(
  plugin: InspectorPlugin,
): LazyInspectorComponent {
  const cached = lazyInspectorCache.get(plugin.id);
  if (cached !== undefined) {
    return cached;
  }
  const next = lazy(() => plugin.loadComponent());
  lazyInspectorCache.set(plugin.id, next);
  return next;
}

function InspectorSuspenseFallback(props: {
  readonly label: string;
  readonly onClose: () => void;
}): ReactElement {
  return (
    <DrawerShell
      title={props.label}
      subtitle="Loading inspector..."
      onClose={props.onClose}
      testId="inspector-loading-fallback"
    >
      <div className="flex h-40 items-center justify-center">
        <p className="font-mono text-xs text-slate-400">
          Loading inspector bundle...
        </p>
      </div>
    </DrawerShell>
  );
}

export function LazyInspectorHost(props: LazyInspectorHostProps): ReactElement {
  const { node, registry, apiBaseUrl, onClose, onUpdateNode, onDeleteNode } =
    props;

  // Subscribes exclusively to the selected node's runtime snapshot and logs.
  const runtime = useRunTelemetryStore(selectNodeRuntime(node.id));
  const logs = useRunTelemetryStore(selectNodeLogs(node.id));

  const [mode, setMode] = useState<InspectorHostMode>('inspect');
  const [selectedInspectorId, setSelectedInspectorId] = useState<string | null>(
    null,
  );

  const nodePlugin = registry.getNodePlugin(node.kind);
  const ConfigEditor = nodePlugin.ConfigEditorComponent;
  const matchingInspectors = registry.getInspectorsForNode(node);

  const activeInspector: InspectorPlugin | undefined =
    (selectedInspectorId !== null
      ? matchingInspectors.find((plugin) => plugin.id === selectedInspectorId)
      : undefined) ?? matchingInspectors[0];

  const effectiveMode: InspectorHostMode =
    mode === 'config' && ConfigEditor !== undefined ? 'config' : 'inspect';

  const nodeKindTag = getNodeKindTag(node.kind);

  return (
    <div
      data-testid="lazy-inspector-host"
      data-node-id={node.id}
      className="flex h-full w-[480px] max-w-[45vw] shrink-0 flex-col bg-slate-950"
    >
      <div
        data-testid="inspector-host-mode-bar"
        className="flex items-center justify-between gap-2 border-b border-l border-slate-800 bg-slate-900/90 px-3 py-1.5"
      >
        <div
          role="tablist"
          aria-label="Node drawer mode"
          className="inline-flex items-center gap-1 rounded-md border border-slate-800 bg-slate-950 p-0.5"
        >
          <button
            type="button"
            role="tab"
            aria-selected={effectiveMode === 'inspect'}
            data-testid="inspector-host-tab-inspect"
            onClick={(): void => {
              setMode('inspect');
            }}
            className={
              effectiveMode === 'inspect'
                ? 'inline-flex items-center gap-1.5 rounded bg-slate-800 px-2.5 py-1 text-xs font-semibold text-cyan-200 transition-colors'
                : 'inline-flex items-center gap-1.5 rounded px-2.5 py-1 text-xs font-medium text-slate-400 transition-colors hover:text-slate-200'
            }
          >
            <Terminal className="h-3.5 w-3.5" aria-hidden="true" />
            <span>Inspect</span>
          </button>

          {ConfigEditor !== undefined ? (
            <button
              type="button"
              role="tab"
              aria-selected={effectiveMode === 'config'}
              data-testid="inspector-host-tab-config"
              onClick={(): void => {
                setMode('config');
              }}
              className={
                effectiveMode === 'config'
                  ? 'inline-flex items-center gap-1.5 rounded bg-slate-800 px-2.5 py-1 text-xs font-semibold text-cyan-200 transition-colors'
                  : 'inline-flex items-center gap-1.5 rounded px-2.5 py-1 text-xs font-medium text-slate-400 transition-colors hover:text-slate-200'
              }
            >
              <SlidersHorizontal className="h-3.5 w-3.5" aria-hidden="true" />
              <span>Configure</span>
            </button>
          ) : null}
        </div>

        <div className="flex items-center gap-1.5">
          {effectiveMode === 'inspect' && matchingInspectors.length > 1 ? (
            <select
              aria-label="Inspector plugin"
              data-testid="inspector-plugin-select"
              value={activeInspector?.id ?? ''}
              onChange={(event): void => {
                setSelectedInspectorId(event.target.value);
              }}
              className="h-7 rounded border border-slate-700 bg-slate-950 px-2 text-xs text-slate-200 focus:border-cyan-400 focus:outline-none"
            >
              {matchingInspectors.map((plugin) => (
                <option key={plugin.id} value={plugin.id}>
                  {plugin.label}
                </option>
              ))}
            </select>
          ) : null}

          {onDeleteNode !== undefined ? (
            <Button
              variant="danger"
              size="sm"
              onClick={(): void => {
                onDeleteNode(node.id);
              }}
              ariaLabel="Delete node"
              title="Remove node from flow"
              testId="inspector-delete-node"
            >
              <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
              <span>Delete</span>
            </Button>
          ) : null}
        </div>
      </div>

      <div className="min-h-0 flex-1 overflow-hidden">
        {effectiveMode === 'config' && ConfigEditor !== undefined ? (
          <DrawerShell
            title={`Configure · ${node.label}`}
            subtitle={`${nodeKindTag} · ${node.id}`}
            onClose={onClose}
            testId="node-config-drawer"
          >
            <ConfigEditor node={node} onChange={onUpdateNode} />
          </DrawerShell>
        ) : activeInspector !== undefined ? (
          <Suspense
            fallback={
              <InspectorSuspenseFallback
                label={node.label}
                onClose={onClose}
              />
            }
          >
            {createElement(getLazyInspectorComponent(activeInspector), {
              node,
              runtime,
              logs,
              apiBaseUrl,
              onClose,
              onUpdateNode,
            })}
          </Suspense>
        ) : (
          <DrawerShell
            title={node.label}
            subtitle={`${nodeKindTag} · ${node.id}`}
            onClose={onClose}
            testId="node-inspector-empty"
          >
            <p className="text-xs text-slate-400">
              No inspector plugin is registered for this node type.
            </p>
          </DrawerShell>
        )}
      </div>
    </div>
  );
}
