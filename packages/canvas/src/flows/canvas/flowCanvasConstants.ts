import type {
  AgentProfile,
  NodePosition,
  NodeRuntimeState,
} from '@prometheon/contracts';
import { formatNumber, getLocale, translate } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import type { FlowCanvasHeatMode } from '../flowCanvasTypes';
import { resolveAgentIconColorToken } from '../paletteHelpers';
import type { FlowPaletteNodeKind } from '../paletteHelpers';

export const say = (
  key: MessageKey,
  params?: Record<string, string>,
): string => translate(getLocale(), key, params);

export const num = (n: number): string => formatNumber(n, getLocale());

export interface QuickAddState {
  readonly left: number;
  readonly top: number;
  readonly flowPosition: NodePosition;
  readonly openNonce: number;
}

export type QuickAddItem =
  | {
      readonly kind: 'node';
      readonly id: string;
      readonly nodeKind: FlowPaletteNodeKind;
      readonly label: string;
      readonly subtitle: string;
      readonly testId: string;
    }
  | {
      readonly kind: 'agent';
      readonly id: string;
      readonly agent: AgentProfile;
      readonly label: string;
      readonly subtitle: string;
      readonly testId: string;
    };

export const PRO_OPTIONS = { hideAttribution: false } as const;
export const SNAP_GRID: [number, number] = [20, 20];
export const MULTI_SELECTION_KEYS: string[] = ['Shift', 'Meta', 'Control'];
export const TURN_BG_PREFIX = 'turn-bg-';
export const VISUAL_PREFIX = '__visual_';
/** How long the several-nodes delete toast and its Undo stay. */
export const MULTI_DELETE_TOAST_MS = 4500;
export const VISUAL_INPUTS_GROUP_ID = '__visual_inputs_group__';
export const VISUAL_LOOP_ROUTER_PREFIX = '__visual_loop_router__';
export const VISUAL_SPINE_PREFIX = '__visual_spine__';
export const VISUAL_END_EDGE_ID = '__visual_turn_to_end__';
export const VISUAL_ROUTER_WIDTH = 104;
export const VISUAL_ROUTER_HEIGHT = 34;

export const VISUAL_ROUTER_WRAPPER_STYLE: {
  readonly background: 'transparent';
  readonly border: 'none';
  readonly padding: 0;
  readonly boxShadow: 'none';
  readonly width: number;
  readonly height: number;
} = {
  background: 'transparent',
  border: 'none',
  padding: 0,
  boxShadow: 'none',
  width: VISUAL_ROUTER_WIDTH,
  height: VISUAL_ROUTER_HEIGHT,
};

export const FALLBACK_CONSULT_DOT_COLORS: readonly string[] = [
  'var(--status-accent)',
  'var(--status-running)',
  'var(--status-warning)',
  'var(--status-success)',
  'var(--primary)',
];

export function resolveAgentDotColor(
  iconColor: string | null | undefined,
  fallbackIndex: number,
): string {
  const len = FALLBACK_CONSULT_DOT_COLORS.length;
  const idx = ((fallbackIndex % len) + len) % len;
  return resolveAgentIconColorToken(
    iconColor,
    FALLBACK_CONSULT_DOT_COLORS[idx] ?? 'var(--muted-foreground)',
  );
}

export function slugifyConsultPartner(name: string): string {
  const slug = name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '');
  return slug.length > 0 ? slug : 'partner';
}

/** Labels and subtitles are catalog keys, put into words when the quick add list is built. */
export const QUICK_ADD_NODE_OPTIONS: readonly (QuickAddItem & {
  readonly label: MessageKey;
  readonly subtitle: MessageKey;
})[] = [
  {
    kind: 'node',
    id: 'quick-node-input',
    nodeKind: 'Input',
    label: 'flowGraph.toolbar.input',
    subtitle: 'flowCanvas.quick.inputHint',
    testId: 'quick-add-node-input',
  },
  {
    kind: 'node',
    id: 'quick-node-agent',
    nodeKind: 'Agent',
    label: 'flowGraph.toolbar.agent',
    subtitle: 'flowCanvas.quick.agentHint',
    testId: 'quick-add-node-agent',
  },
  {
    kind: 'node',
    id: 'quick-node-loop',
    nodeKind: 'LoopController',
    label: 'flowCanvas.quick.loop',
    subtitle: 'flowCanvas.quick.loopHint',
    testId: 'quick-add-node-loop',
  },
  {
    kind: 'node',
    id: 'quick-node-gate',
    nodeKind: 'AutoGate',
    label: 'flowCanvas.quick.gate',
    subtitle: 'flowCanvas.quick.gateHint',
    testId: 'quick-add-node-gate',
  },
];

export const HUD_BUTTON_CLASS =
  'inline-flex h-6 cursor-pointer items-center gap-1 rounded-md px-2 text-2xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-40';

export const HUD_ICON_BUTTON_CLASS =
  'inline-flex size-6 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-40 disabled:hover:bg-transparent';

export const HUD_SEGMENT_CLASS =
  'inline-flex h-5 cursor-pointer items-center gap-1 rounded-sm px-1.5 text-2xs font-medium text-muted-foreground transition-colors hover:text-foreground';

export const HUD_SEGMENT_ACTIVE_CLASS =
  'inline-flex h-5 cursor-pointer items-center gap-1 rounded-sm bg-card px-1.5 text-2xs font-medium text-foreground shadow-card';

export function isFlowCanvasHeatMode(
  value: string,
): value is FlowCanvasHeatMode {
  return value === 'none' || value === 'tokens' || value === 'iterations';
}

export function resolveHeatRingClass(
  heatMode: FlowCanvasHeatMode,
  runtime: NodeRuntimeState | undefined,
): string {
  switch (heatMode) {
    case 'none':
      return '';
    case 'tokens': {
      const totalTokens =
        runtime !== undefined
          ? runtime.tokenUsage.input_tokens + runtime.tokenUsage.output_tokens
          : 0;
      if (totalTokens >= 10_000) {
        return 'rounded-xl ring-2 ring-status-warning/75';
      }
      if (totalTokens > 0) {
        return 'rounded-xl ring-1 ring-status-running/60';
      }
      return '';
    }
    case 'iterations': {
      const iteration = runtime?.iteration ?? 0;
      if (iteration >= 3) {
        return 'rounded-xl ring-2 ring-status-warning/75';
      }
      if (iteration >= 1) {
        return 'rounded-xl ring-1 ring-status-running/60';
      }
      return '';
    }
    default:
      return heatMode satisfies never;
  }
}
