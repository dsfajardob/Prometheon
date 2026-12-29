import type { ReactElement, ReactNode } from 'react';
import type {
  FlowNode,
  NodeId,
  NodeRunStatus,
  NodeRuntimeState,
  PortSpec,
  ThemePartKind,
  ThemePartVariant,
  ThemeSlotValues,
  ThemeStatusName,
} from '@prometheon/contracts';
import {
  BUILTIN_THEME_RUNTIME,
  getLocale,
  translate,
  useThemeRuntime,
  useThemeSlot,
} from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';
import { useStore } from '@xyflow/react';
import { joinClassNames } from './classNames';
import { BannerCardFrame } from './nodeCard/BannerCardFrame';
import { StandardCardFrame } from './nodeCard/StandardCardFrame';
import type { NodeCardFrameProps } from './nodeCard/nodeCardParts';

export type ZoomDetailTier = 'far' | 'middle' | 'near';

export function resolveZoomDetailTier(zoom: number): ZoomDetailTier {
  if (!Number.isFinite(zoom)) return 'near';
  if (zoom < 0.55) return 'far';
  if (zoom < 0.9) return 'middle';
  return 'near';
}

export function useZoomDetailTier(): ZoomDetailTier {
  return useStore((state) => resolveZoomDetailTier(state.transform[2]));
}

export function isNodeCardDisabled(node: FlowNode): boolean {
  if ('Start' in node.kind || 'End' in node.kind) return false;
  if (node.ui_meta?.enabled === false || node.ui_meta?.override_patch?.enabled === false) {
    return true;
  }
  return 'Agent' in node.kind && node.kind.Agent.overrides?.enabled === false;
}

/** Maps a node run status to the theme contract's five-way run status (`data-status`). */
export function resolveNodePartStatus(
  status: NodeRunStatus | undefined,
): ThemeStatusName {
  if (status === undefined) return 'idle';
  switch (status) {
    case 'Pending':
    case 'Skipped':
    case 'Cancelled':
      return 'idle';
    case 'Running':
      return 'running';
    case 'RolledBack':
      return 'blocked';
    case 'Succeeded':
      return 'done';
    case 'Failed':
      return 'failed';
    default:
      return status satisfies never;
  }
}

/** Maps a node (or its display label when `node` is omitted) to the contract's `node-card` kind. */
export function resolveNodePartKind(
  node: FlowNode | undefined,
  kindLabel: string,
): ThemePartKind<'node-card'> | undefined {
  if (node !== undefined) {
    const kind = node.kind;
    if ('Start' in kind) return 'start';
    if ('End' in kind) return 'end';
    if ('Input' in kind) return 'input';
    if ('LoopController' in kind) return 'loop';
    if ('Router' in kind) return 'gate';
    if ('SubFlow' in kind) return 'subflow';
    if ('Code' in kind) return 'agent';
    if ('Agent' in kind || 'Harness' in kind) {
      return node.ui_meta?.gate_role != null ? 'gate' : 'agent';
    }
    return kind satisfies never;
  }
  const normalized = kindLabel.trim().toLowerCase();
  if (normalized.length === 0) return undefined;
  const locale = getLocale();
  if (normalized === 'input' || normalized === translate(locale, 'nodes.slot.input').toLowerCase()) {
    return 'input';
  }
  if (
    normalized === 'agent' ||
    normalized === 'code' ||
    normalized === translate(locale, 'modelControl.layer.agent').toLowerCase() ||
    normalized === translate(locale, 'nodes.code.kind').toLowerCase()
  ) {
    return 'agent';
  }
  if (normalized === 'loop') return 'loop';
  if (
    normalized === 'gate' ||
    normalized === 'router' ||
    normalized === translate(locale, 'nodes.router.kind').toLowerCase()
  ) {
    return 'gate';
  }
  if (normalized === 'start' || normalized === translate(locale, 'nodes.start.kind').toLowerCase()) {
    return 'start';
  }
  if (normalized === 'end' || normalized === translate(locale, 'nodes.end.kind').toLowerCase()) {
    return 'end';
  }
  if (
    normalized === 'subflow' ||
    normalized === 'flow' ||
    normalized === translate(locale, 'glossary.flow.label').toLowerCase()
  ) {
    return 'subflow';
  }
  return undefined;
}

function isPlainRecord(value: unknown): value is Readonly<Record<string, unknown>> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** Validates a theme runtime port shape against the contract's `port` variants. */
export function resolvePortShape(shape: unknown): ThemePartVariant<'port'> {
  switch (shape) {
    case 'dot':
    case 'square':
    case 'ring':
    case 'socket':
      return shape;
    default:
      return 'dot';
  }
}

export function resolveRuntimePortShape(rawPorts: unknown): ThemePartVariant<'port'> {
  return isPlainRecord(rawPorts) ? resolvePortShape(rawPorts['shape']) : 'dot';
}

export const DEFAULT_PORT_SHAPE: ThemePartVariant<'port'> = resolveRuntimePortShape(
  BUILTIN_THEME_RUNTIME.graph?.['ports'],
);

export interface NodeCardShellProps {
  readonly nodeId: NodeId;
  readonly title: string;
  readonly kindLabel: string;
  readonly kindBadgeTone: BadgeTone;
  readonly accentClass: string;
  readonly icon: ReactNode;
  readonly selected: boolean;
  readonly runtime: NodeRuntimeState | undefined;
  readonly inputs: readonly PortSpec[];
  readonly outputs: readonly PortSpec[];
  readonly maxIterations?: number;
  readonly children: ReactNode;
  readonly testId?: string;
  readonly widthClass?: string | undefined;
  readonly minHeightClass?: string | undefined;
  readonly agentId?: string | null | undefined;
  readonly headerRight?: ReactNode | undefined;
  readonly footerSlot?: ReactNode | undefined;
  readonly node?: FlowNode | undefined;
  readonly disabled?: boolean | undefined;
  readonly zoomTier?: ZoomDetailTier | undefined;
  readonly middleSlot?: ReactNode | undefined;
  readonly cardVariant?: ThemePartVariant<'node-card'> | undefined;
  readonly nodeKind?: ThemePartKind<'node-card'> | undefined;
  readonly portShape?: ThemePartVariant<'port'> | undefined;
  readonly portsPlace?: ThemeSlotValues['node.ports'] | undefined;
  readonly dragging?: boolean | undefined;
}

// From this share of a limit the ring warns, and from the second it reads as reached.
const LIMIT_RING_WARNING_RATIO = 0.8;
const LIMIT_RING_ERROR_RATIO = 0.95;

/** A small ring that fills as the tightest limit of a running agent is used. */
export function LimitRing(props: { readonly ratio: number; readonly label: string; readonly testId?: string | undefined }): ReactElement {
  const used = Math.min(1, Math.max(0, props.ratio));
  const tone = used >= LIMIT_RING_ERROR_RATIO ? 'error' : used >= LIMIT_RING_WARNING_RATIO ? 'warning' : 'calm';
  const title = `${props.label}: ${String(Math.round(used * 100))}% used`;
  return (
    <svg
      viewBox="0 0 16 16" role="img" aria-label={title} data-limit-tone={tone}
      {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
      className={joinClassNames('size-2 shrink-0 -rotate-90', tone === 'error' ? 'text-status-error' : tone === 'warning' ? 'text-status-warning' : 'text-muted-foreground')}
    >
      <title>{title}</title>
      <circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" strokeOpacity={0.25} strokeWidth={4} />
      <circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" strokeWidth={4} pathLength={100} strokeDasharray={`${String(used * 100)} 100`} />
    </svg>
  );
}

export function NodeCardShell(props: NodeCardShellProps): ReactElement {
  const {
    nodeId,
    title,
    kindLabel,
    kindBadgeTone,
    accentClass,
    icon,
    selected,
    runtime,
    inputs,
    outputs,
    maxIterations,
    children,
    testId,
    widthClass,
    minHeightClass,
    agentId,
    headerRight,
    footerSlot,
    node,
    disabled,
    zoomTier = 'near',
    middleSlot,
    cardVariant,
    nodeKind,
    portShape,
    portsPlace,
    dragging = false,
  } = props;

  const slotVariant = useThemeSlot('node.card');
  const slotPorts = useThemeSlot('node.ports');
  const themeRuntime = useThemeRuntime();
  const resolvedVariant = cardVariant ?? slotVariant;
  const resolvedPortsPlace = portsPlace ?? slotPorts;
  const resolvedPortShape =
    portShape ?? resolveRuntimePortShape(themeRuntime.graph?.['ports']);
  const isDisabled =
    disabled ?? (node !== undefined ? isNodeCardDisabled(node) : false);
  const partKind = nodeKind ?? resolveNodePartKind(node, kindLabel);
  const partStatus = resolveNodePartStatus(runtime?.status);

  const frame: NodeCardFrameProps = {
    nodeId,
    title,
    kindLabel,
    kindBadgeTone,
    accentClass,
    icon,
    selected,
    isDisabled,
    dragging,
    partKind,
    partStatus,
    portShape: resolvedPortShape,
    portsPlace: resolvedPortsPlace,
    runtime,
    inputs,
    outputs,
    maxIterations,
    children,
    testId,
    widthClass,
    minHeightClass,
    trimmedAgentId: agentId?.trim() ?? '',
    headerRight,
    footerSlot,
    zoomTier,
    middleSlot,
  };

  return resolvedVariant === 'banner' ? (
    <BannerCardFrame {...frame} />
  ) : (
    <StandardCardFrame {...frame} />
  );
}
