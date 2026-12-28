/**
 * The graph skin: every stroke, dash, arrowhead, corner radius, label chip, background and toolbar
 * value the graph canvases paint with (the flow editor, the session graph, a project's flow and
 * the flow previews), in one place. `BASE_GRAPH_SKIN` is today's look; `useGraphSkin()` answers
 * it, and is the one place a theme will change it (GRAPH-02). The builders stay pure: they take a
 * skin and turn its paint into the props xyflow and SVG take, through the helpers below.
 * Colors are tokens (`var(--…)`), never values.
 */
import { BackgroundVariant, MarkerType } from '@xyflow/react';
import type { CSSProperties } from 'react';
import type { Edge, EdgeMarker, PanelPosition, SmoothStepPathOptions } from '@xyflow/react';

export type GraphToken =
  | 'edge-default' | 'edge-internal' | 'edge-active'
  | 'status-accent' | 'status-warning' | 'status-success'
  | 'border-strong' | 'foreground' | 'muted-foreground'
  | 'popover' | 'card' | 'canvas' | 'canvas-dots' | 'xy-minimap-mask-background-color';

export type GraphColor = `var(--${GraphToken})` | 'transparent' | 'currentColor';

/** One line: its color, width in px, and optionally its opacity and dash pattern. */
export interface GraphStroke {
  readonly color: GraphColor;
  readonly width: number;
  readonly opacity?: number;
  readonly dash?: string;
}

/** A closed triangle arrowhead `size` px square, in `color` or else the stroke's color. */
export interface GraphArrow {
  readonly size: number;
  readonly color?: GraphColor;
}

export interface GraphEdgePaint {
  readonly stroke: GraphStroke;
  readonly arrow: GraphArrow;
}

/** The paint of one kind of edge at rest, and when the person has picked it. */
export interface GraphEdgeStates {
  readonly idle: GraphEdgePaint;
  readonly selected: GraphEdgePaint;
}

/** The text of an edge label and the chip behind it. */
export interface GraphEdgeLabel {
  readonly color: GraphColor;
  readonly size: number;
  readonly weight?: number;
  readonly font?: 'var(--font-mono)';
  readonly fill: GraphColor;
  readonly fillOpacity: number;
  readonly border?: { readonly color: GraphColor; readonly width: number };
  readonly padding?: readonly [number, number];
  readonly radius?: number;
}

/** Where the canvas toolbar (zoom buttons) sits: the slots `hud.position` and `hud.align`. */
export interface GraphToolbar {
  readonly position: 'bottom' | 'top';
  readonly align: 'start' | 'center' | 'end';
}

export interface GraphSkin {
  /** The flow editor's edges by kind. */
  readonly edges: {
    /** An output handed on; `inLoop` is the idle paint inside a loop. */
    readonly handoff: GraphEdgeStates & { readonly inLoop: GraphEdgePaint };
    /** A talk line (agents of a step that may talk). */
    readonly talk: GraphEdgeStates;
    /** From the last step of a round to the first step of the next one. */
    readonly nextRound: GraphEdgeStates;
    /** A loop's way back. */
    readonly loop: GraphEdgeStates;
    /** Through a loop's Router in the readable view: on into the loop, and back to the Router. */
    readonly routerOn: GraphEdgeStates;
    readonly routerBack: GraphEdgeStates;
    /** The step order line (Start, Inputs, each step), and its arrow into End. */
    readonly spine: GraphEdgePaint;
    readonly spineEnd: GraphEdgePaint;
    /** Start and End tied to the first and last step when every data wire is shown. */
    readonly anchor: GraphEdgePaint;
    readonly anchorEnd: GraphEdgePaint;
    /** Edges the flow draws itself (a branch with a condition, a talk line): width by state, color and dash by kind. */
    readonly drawn: {
      readonly width: { readonly idle: number; readonly selected: number };
      /** `warn`: a loop's way back, or the branch taken when no condition holds. */
      readonly color: { readonly idle: GraphColor; readonly selected: GraphColor; readonly talk: GraphColor; readonly warn: GraphColor };
      readonly dash: { readonly talk: string; readonly conditional: string };
      /** The second line under a fan-out edge. */
      readonly echo: { readonly width: number; readonly opacity: number };
    };
  };
  /** Label chips on the flow editor's edges. */
  readonly labels: {
    readonly talk: GraphEdgeLabel;
    readonly nextRound: { readonly idle: GraphEdgeLabel; readonly selected: GraphEdgeLabel };
    readonly loop: GraphEdgeLabel;
    readonly spine: GraphEdgeLabel;
  };
  /** Corner radii and step path options. `step` is xyflow's own default, which its step edges take. */
  readonly corners: { readonly step: number; readonly loopRail: number; readonly spine: SmoothStepPathOptions; readonly spineWrap: SmoothStepPathOptions };
  readonly background: { readonly variant: BackgroundVariant; readonly gap: number; readonly size: number; readonly color: GraphColor };
  readonly toolbar: GraphToolbar;
  readonly minimap: { readonly nodeStrokeWidth: number; readonly maskColor: GraphColor };
  /** The session graph: its order line and End arrow are `edges.spine` and `edges.spineEnd`. */
  readonly session: {
    readonly talk: { readonly idle: GraphStroke; readonly active: GraphStroke };
    readonly nextRound: GraphEdgePaint;
    readonly nextRoundLabel: GraphEdgeLabel;
    /** The edges into and out of the picked step. */
    readonly slice: GraphStroke;
    /** The dotted links between the stages of a loop card. */
    readonly stageLink: GraphStroke;
  };
  /** A project's flow (the Flows tab of a project). */
  readonly project: {
    readonly handoff: GraphEdgePaint;
    readonly loop: GraphEdgePaint;
    readonly loopLabel: GraphEdgeLabel;
  };
  /** The small flow pictures of the Flows page. */
  readonly preview: {
    /** Start and End. */
    readonly anchor: GraphStroke;
    readonly step: GraphStroke;
    readonly loopStep: GraphStroke;
    /** The dashed box inside a step that holds a loop. */
    readonly loop: GraphStroke;
    readonly link: GraphStroke;
    readonly talk: GraphStroke;
    readonly talkOpacity: number;
  };
}

const V = {
  edge: 'var(--edge-default)',
  internal: 'var(--edge-internal)',
  active: 'var(--edge-active)',
  accent: 'var(--status-accent)',
  warning: 'var(--status-warning)',
  success: 'var(--status-success)',
  strong: 'var(--border-strong)',
  fg: 'var(--foreground)',
  muted: 'var(--muted-foreground)',
  popover: 'var(--popover)',
} as const satisfies Record<string, GraphColor>;

/** A label chip as the flow editor draws them: mono 10 px semibold on the popover color. */
function chip(color: GraphColor, border: GraphColor): GraphEdgeLabel {
  return { color, size: 10, weight: 600, font: 'var(--font-mono)', fill: V.popover, fillOpacity: 0.94, border: { color: border, width: 1 }, padding: [6, 3], radius: 4 };
}

/** Today's look. */
export const BASE_GRAPH_SKIN: GraphSkin = {
  edges: {
    handoff: {
      idle: { stroke: { color: V.edge, width: 1.75 }, arrow: { size: 15 } },
      selected: { stroke: { color: V.active, width: 2.25 }, arrow: { size: 15 } },
      inLoop: { stroke: { color: V.internal, width: 1.75 }, arrow: { size: 15 } },
    },
    talk: {
      idle: { stroke: { color: V.accent, opacity: 0.72, width: 1.5, dash: '3 4' }, arrow: { size: 13 } },
      selected: { stroke: { color: V.accent, opacity: 1, width: 2, dash: '3 4' }, arrow: { size: 13 } },
    },
    nextRound: {
      idle: { stroke: { color: V.internal, width: 1.6, dash: '6 4' }, arrow: { size: 14 } },
      selected: { stroke: { color: V.active, width: 2, dash: '6 4' }, arrow: { size: 14 } },
    },
    loop: {
      idle: { stroke: { color: V.warning, opacity: 0.72, width: 1.75, dash: '5 4' }, arrow: { size: 15 } },
      selected: { stroke: { color: V.warning, opacity: 1, width: 2.25, dash: '5 4' }, arrow: { size: 15 } },
    },
    routerOn: {
      idle: { stroke: { color: V.internal, width: 1.5, dash: '4 3' }, arrow: { size: 13 } },
      selected: { stroke: { color: V.active, width: 2.2, dash: '4 3' }, arrow: { size: 13 } },
    },
    routerBack: {
      idle: { stroke: { color: V.warning, opacity: 0.5, width: 1.5, dash: '4 4' }, arrow: { size: 13 } },
      selected: { stroke: { color: V.warning, opacity: 1, width: 2.2, dash: '4 4' }, arrow: { size: 13 } },
    },
    spine: { stroke: { color: V.edge, width: 1.75 }, arrow: { size: 14, color: V.internal } },
    spineEnd: { stroke: { color: V.edge, width: 1.75 }, arrow: { size: 14, color: V.success } },
    anchor: { stroke: { color: V.edge, width: 1.75, dash: '5 4' }, arrow: { size: 14, color: V.internal } },
    anchorEnd: { stroke: { color: V.edge, width: 1.75, dash: '5 4' }, arrow: { size: 14, color: V.success } },
    drawn: {
      width: { idle: 1.75, selected: 2.25 },
      color: { idle: V.edge, selected: V.active, talk: V.accent, warn: V.warning },
      dash: { talk: '3 4', conditional: '6 4' },
      echo: { width: 1.25, opacity: 0.45 },
    },
  },
  labels: {
    talk: chip(V.accent, V.accent),
    nextRound: { idle: chip(V.muted, V.strong), selected: chip(V.fg, V.active) },
    loop: chip(V.warning, V.warning),
    spine: {
      color: V.muted, size: 9.5, weight: 500, font: 'var(--font-mono)',
      fill: 'var(--canvas)', fillOpacity: 0.92, border: { color: 'transparent', width: 0 }, padding: [4, 1.5], radius: 3,
    },
  },
  corners: { step: 5, loopRail: 8, spine: { borderRadius: 8, offset: 20 }, spineWrap: { borderRadius: 12, offset: 28 } },
  background: { variant: BackgroundVariant.Dots, gap: 20, size: 1.2, color: 'var(--canvas-dots)' },
  toolbar: { position: 'bottom', align: 'start' },
  minimap: { nodeStrokeWidth: 2, maskColor: 'var(--xy-minimap-mask-background-color)' },
  session: {
    talk: {
      idle: { color: V.accent, opacity: 0.55, width: 1.4, dash: '4 4' },
      active: { color: V.accent, opacity: 0.95, width: 2.2, dash: '5 4' },
    },
    nextRound: { stroke: { color: V.internal, width: 1.5, dash: '5 5' }, arrow: { size: 14 } },
    nextRoundLabel: { color: V.muted, size: 10, fill: V.popover, fillOpacity: 0.92 },
    slice: { color: V.active, width: 2.25 },
    stageLink: { color: 'currentColor', width: 1.25, dash: '2.5 2.5' },
  },
  project: {
    handoff: { stroke: { color: V.edge, width: 2 }, arrow: { size: 16 } },
    loop: { stroke: { color: V.warning, width: 2, dash: '6 4' }, arrow: { size: 16 } },
    loopLabel: { ...chip(V.fg, V.warning), fill: 'var(--card)' },
  },
  preview: {
    anchor: { color: V.strong, width: 1 },
    step: { color: V.strong, opacity: 1, width: 1 },
    loopStep: { color: V.warning, opacity: 0.55, width: 1 },
    loop: { color: V.warning, width: 1, dash: '3 2' },
    link: { color: V.edge, width: 1.2 },
    talk: { color: V.accent, width: 1, dash: '2 3' },
    talkOpacity: 0.6,
  },
};

/** The skin the graph canvases paint with. */
export function useGraphSkin(): GraphSkin {
  return BASE_GRAPH_SKIN;
}

/** A stroke as SVG attributes or a style object (`stroke`, `strokeOpacity`, `strokeWidth`, `strokeDasharray`). */
export interface GraphStrokeProps {
  readonly stroke: string;
  readonly strokeOpacity?: number;
  readonly strokeWidth: number;
  readonly strokeDasharray?: string;
}

export function strokeProps(stroke: GraphStroke): GraphStrokeProps {
  return {
    stroke: stroke.color,
    ...(stroke.opacity !== undefined ? { strokeOpacity: stroke.opacity } : {}),
    strokeWidth: stroke.width,
    ...(stroke.dash !== undefined ? { strokeDasharray: stroke.dash } : {}),
  };
}

export function arrowMarker(paint: GraphEdgePaint): EdgeMarker {
  const { size } = paint.arrow;
  return { type: MarkerType.ArrowClosed, color: paint.arrow.color ?? paint.stroke.color, width: size, height: size };
}

/** The `style` and `markerEnd` of an xyflow edge. */
export function edgePaint(paint: GraphEdgePaint): { readonly style: CSSProperties; readonly markerEnd: EdgeMarker } {
  return { style: strokeProps(paint.stroke), markerEnd: arrowMarker(paint) };
}

export type GraphEdgeLabelProps = Pick<Edge, 'labelStyle' | 'labelBgStyle' | 'labelBgPadding' | 'labelBgBorderRadius'>;

/** The label props of an xyflow edge; the edge's `label` text is the caller's. */
export function edgeLabelProps(label: GraphEdgeLabel): GraphEdgeLabelProps {
  return {
    labelStyle: {
      fill: label.color,
      fontSize: label.size,
      ...(label.weight !== undefined ? { fontWeight: label.weight } : {}),
      ...(label.font !== undefined ? { fontFamily: label.font } : {}),
    },
    labelBgStyle: {
      fill: label.fill,
      fillOpacity: label.fillOpacity,
      ...(label.border !== undefined ? { stroke: label.border.color, strokeWidth: label.border.width } : {}),
    },
    ...(label.padding !== undefined ? { labelBgPadding: [label.padding[0], label.padding[1]] } : {}),
    ...(label.radius !== undefined ? { labelBgBorderRadius: label.radius } : {}),
  };
}

const PANEL_ALIGN = { start: 'left', center: 'center', end: 'right' } as const satisfies Record<GraphToolbar['align'], string>;

/** The xyflow panel position of the toolbar. */
export function toolbarPanelPosition(toolbar: GraphToolbar): PanelPosition {
  return `${toolbar.position}-${PANEL_ALIGN[toolbar.align]}`;
}
