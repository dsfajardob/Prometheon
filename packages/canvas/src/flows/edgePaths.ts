/**
 * Pure geometry helpers for themed graph edges (GRAPH-08):
 * - `cablePath`: sagging cable whose midpoint dips by `sag + perDx * |dx|` for any handle pair.
 * - `sketchPath`: deterministic, edge-id-seeded wobble strictly within `<= wobble` px (convex hull).
 * - `sketchPressurePath`: optional seeded companion graphite stroke for `pressure > 0`.
 * - `resolveDrawnArrowPath`: deterministic open chevron path for `arrow.shape === 'drawn'`.
 *
 * The plain path passed into `sketchPath` (or built by `buildSkinnedEdgePath`) stays the
 * hit-testing path xyflow uses for selection and reconnection.
 */
import { Position } from '@xyflow/react';

export interface EdgePathInput {
  readonly sourceX: number; readonly sourceY: number; readonly sourcePosition: Position;
  readonly targetX: number; readonly targetY: number; readonly targetPosition: Position;
  readonly borderRadius?: number | undefined; readonly offset?: number | undefined;
  readonly stepPosition?: number | undefined; readonly curvature?: number | undefined;
}
export interface CablePathOptions { readonly sag: number; readonly perDx: number }
export interface SketchPathOptions { readonly base: 'step' | 'bezier'; readonly wobble: number; readonly pressure: number }

export const CABLE_DEFAULT_SAG = 70;
export const CABLE_MAX_SAG = 120;
export const CABLE_DEFAULT_PER_DX = 0.2;
export const CABLE_MAX_PER_DX = 0.4;
export const SKETCH_MAX_WOBBLE = 3;
export const SKETCH_MAX_SEGMENTS = 24;

const PRESSURE_SEED_MIX = 0x9e3779b9;
const ARROW_SEED_MIX = 0x85ebca6b;
const SUBDIVIDE_STEP_PX = 24;
const BEZIER_SAMPLES = 10;
const QUAD_SAMPLES = 4;
const RE_PATH_TOKEN = /[MLQC]|[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?/gu;

type Point = readonly [number, number];

const clamp = (v: number, min: number, max: number): number => (Number.isFinite(v) ? Math.min(max, Math.max(min, v)) : min);
export const round2 = (v: number): number => { const r = Math.round(v * 100) / 100; return r === 0 ? 0 : r; };
const trunc2 = (v: number): number => { const t = Math.trunc(v * 100) / 100; return t === 0 ? 0 : t; };
const fmtPt = (p: Point): string => `${String(round2(p[0]))},${String(round2(p[1]))}`;

/** Deterministic 32-bit FNV-1a hash of an edge id (platform-independent unsigned int). */
export function hashEdgeSeed(edgeId: string): number {
  let hash = 0x811c9dc5;
  for (let i = 0; i < edgeId.length; i += 1) {
    hash ^= edgeId.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  return hash >>> 0;
}

/** Deterministic Mulberry32 PRNG producing values in `[0, 1)`. */
export function createEdgeRng(seed: number): () => number {
  let state = seed >>> 0;
  return (): number => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** Total sag in px: `clamp(sag, 0, 120) + clamp(perDx, 0, 0.4) * |dx|`. */
export function cableDrop(dx: number, sag: number, perDx: number): number {
  return clamp(sag, 0, CABLE_MAX_SAG) + clamp(perDx, 0, CABLE_MAX_PER_DX) * Math.abs(dx);
}

function horizontalControlOffset(position: Position, dx: number, drop: number, side: 'source' | 'target'): number {
  const absDx = Math.abs(dx);
  if (position === Position.Bottom) return 0;
  if (position === Position.Top) return side === 'source' ? dx * 0.18 : -dx * 0.18;
  if (absDx === 0 && drop === 0) return 0;
  const reach = Math.min(48, Math.max(absDx * 0.18, drop * 0.3));
  return position === Position.Right ? reach : -reach;
}

/**
 * Sagging cubic Bezier cable and its midpoint label coordinates. Setting vertical control offsets
 * `k = (4 / 3) * drop` satisfies `B(0.5).y = (sourceY + targetY) / 2 + drop` exactly for every
 * handle pair while draping smoothly out of `Left`/`Right`/`Top`/`Bottom` ports.
 */
export function cablePath(input: EdgePathInput, options?: Partial<CablePathOptions>): readonly [string, number, number] {
  const { sourceX, sourceY, sourcePosition, targetX, targetY, targetPosition } = input;
  const dx = targetX - sourceX;
  const drop = cableDrop(dx, options?.sag ?? CABLE_DEFAULT_SAG, options?.perDx ?? CABLE_DEFAULT_PER_DX);
  const k = (4 / 3) * drop;
  const sx = round2(sourceX), sy = round2(sourceY), tx = round2(targetX), ty = round2(targetY);
  const c1x = round2(sourceX + horizontalControlOffset(sourcePosition, dx, drop, 'source'));
  const c2x = round2(targetX + horizontalControlOffset(targetPosition, dx, drop, 'target'));
  const c1y = round2(sourceY + k), c2y = round2(targetY + k);
  const path = `M ${String(sx)},${String(sy)} C ${String(c1x)},${String(c1y)} ${String(c2x)},${String(c2y)} ${String(tx)},${String(ty)}`;
  return [path, round2(0.125 * sx + 0.375 * c1x + 0.375 * c2x + 0.125 * tx), round2(0.125 * sy + 0.375 * c1y + 0.375 * c2y + 0.125 * ty)];
}

const evalQuad = (p0: Point, p1: Point, p2: Point, t: number): Point => {
  const u = 1 - t;
  return [u * u * p0[0] + 2 * u * t * p1[0] + t * t * p2[0], u * u * p0[1] + 2 * u * t * p1[1] + t * t * p2[1]];
};
const evalCubic = (p0: Point, p1: Point, p2: Point, p3: Point, t: number): Point => {
  const u = 1 - t, u2 = u * u, t2 = t * t;
  return [
    u2 * u * p0[0] + 3 * u2 * t * p1[0] + 3 * u * t2 * p2[0] + t2 * t * p3[0],
    u2 * u * p0[1] + 3 * u2 * t * p1[1] + 3 * u * t2 * p2[1] + t2 * t * p3[1],
  ];
};

function pushPoint(points: Point[], next: Point): void {
  const prev = points[points.length - 1];
  if (prev === undefined || Math.hypot(next[0] - prev[0], next[1] - prev[1]) > 0.05) points.push(next);
}

/** Samples an absolute SVG path (`M`, `L`, `Q`, `C`) into a compact polyline preserving both endpoints. */
export function sampleSvgPathPoints(d: string, maxSegments: number = SKETCH_MAX_SEGMENTS): readonly Point[] {
  const tokens = d.match(RE_PATH_TOKEN);
  if (tokens === null) return [];
  const points: Point[] = [];
  let cursor: Point = [0, 0], cmd = '', idx = 0;

  const take = (): number | null => {
    const tok = tokens[idx];
    if (tok === undefined || tok === 'M' || tok === 'L' || tok === 'Q' || tok === 'C') return null;
    idx += 1;
    const n = Number(tok);
    return Number.isFinite(n) ? n : null;
  };
  const takePt = (): Point | null => { const x = take(), y = take(); return x !== null && y !== null ? [x, y] : null; };

  while (idx < tokens.length) {
    const tok = tokens[idx];
    if (tok === 'M' || tok === 'L' || tok === 'Q' || tok === 'C') { cmd = tok; idx += 1; }
    if (cmd === 'M') {
      const p = takePt();
      if (p === null) break;
      cursor = p; pushPoint(points, cursor);
    } else if (cmd === 'L') {
      const p = takePt();
      if (p === null) break;
      const steps = Math.max(1, Math.min(8, Math.ceil(Math.hypot(p[0] - cursor[0], p[1] - cursor[1]) / SUBDIVIDE_STEP_PX)));
      for (let s = 1; s <= steps; s += 1) pushPoint(points, [cursor[0] + ((p[0] - cursor[0]) * s) / steps, cursor[1] + ((p[1] - cursor[1]) * s) / steps]);
      cursor = p;
    } else if (cmd === 'Q') {
      const cp = takePt(), p = takePt();
      if (cp === null || p === null) break;
      for (let s = 1; s <= QUAD_SAMPLES; s += 1) pushPoint(points, evalQuad(cursor, cp, p, s / QUAD_SAMPLES));
      cursor = p;
    } else if (cmd === 'C') {
      const c1 = takePt(), c2 = takePt(), p = takePt();
      if (c1 === null || c2 === null || p === null) break;
      for (let s = 1; s <= BEZIER_SAMPLES; s += 1) pushPoint(points, evalCubic(cursor, c1, c2, p, s / BEZIER_SAMPLES));
      cursor = p;
    } else {
      break;
    }
  }

  const maxPoints = Math.max(2, maxSegments + 1);
  if (points.length <= maxPoints) return points;
  const first = points[0], last = points[points.length - 1];
  if (first === undefined || last === undefined) return points;
  const sampled: Point[] = [first];
  for (let i = 1; i < maxPoints - 1; i += 1) {
    const pt = points[Math.round((i / (maxPoints - 1)) * (points.length - 1))];
    if (pt !== undefined) sampled.push(pt);
  }
  sampled.push(last);
  return sampled;
}

function buildWobbledPath(basePath: string, seed: number, wobble: number): string {
  const clamped = clamp(wobble, 0, SKETCH_MAX_WOBBLE);
  if (clamped === 0) return basePath;
  const basePoints = sampleSvgPathPoints(basePath, SKETCH_MAX_SEGMENTS);
  const start = basePoints[0], end = basePoints[basePoints.length - 1];
  if (basePoints.length < 2 || start === undefined || end === undefined) return basePath;
  if (basePoints.length === 2) return `M ${fmtPt(start)} L ${fmtPt(end)}`;

  const rng = createEdgeRng(seed);
  const perturbed: Point[] = [start];
  for (let i = 1; i < basePoints.length - 1; i += 1) {
    const prev = basePoints[i - 1], curr = basePoints[i], next = basePoints[i + 1];
    if (prev === undefined || curr === undefined || next === undefined) continue;
    const tx = next[0] - prev[0], ty = next[1] - prev[1], len = Math.hypot(tx, ty);
    if (len < 0.001) { perturbed.push(curr); continue; }
    // Truncating toward zero keeps |displacement| <= wobble strictly even after rounding.
    const raw = (rng() * 2 - 1) * clamped;
    perturbed.push([round2(curr[0] + trunc2((-ty / len) * raw)), round2(curr[1] + trunc2((tx / len) * raw))]);
  }
  perturbed.push(end);

  const parts: string[] = [`M ${fmtPt(start)}`];
  for (let i = 1; i < perturbed.length - 2; i += 1) {
    const cp = perturbed[i], next = perturbed[i + 1];
    if (cp !== undefined && next !== undefined) parts.push(`Q ${String(cp[0])},${String(cp[1])} ${fmtPt([(cp[0] + next[0]) * 0.5, (cp[1] + next[1]) * 0.5])}`);
  }
  const lastCp = perturbed[perturbed.length - 2];
  if (lastCp !== undefined) parts.push(`Q ${String(lastCp[0])},${String(lastCp[1])} ${fmtPt(end)}`);
  return parts.join(' ');
}

/** Wobbles a plain `step`/`bezier` path deterministically by `edgeId`, strictly within `<= wobble` px. */
export function sketchPath(basePath: string, edgeId: string, options: SketchPathOptions): string {
  return buildWobbledPath(basePath, hashEdgeSeed(edgeId), options.wobble);
}

/** Companion graphite over-stroke path for `pressure > 0` (returns `undefined` when off or flat). */
export function sketchPressurePath(basePath: string, edgeId: string, options: SketchPathOptions): string | undefined {
  const pressure = clamp(options.pressure, 0, 1), wobble = clamp(options.wobble, 0, SKETCH_MAX_WOBBLE);
  if (pressure <= 0 || wobble <= 0) return undefined;
  return buildWobbledPath(basePath, (hashEdgeSeed(edgeId) ^ PRESSURE_SEED_MIX) >>> 0, Math.min(wobble, Math.max(0.25, wobble * (0.35 + 0.45 * pressure))));
}

/** Deterministic hand-drawn open chevron path inside a `12x12` viewBox pointing right to `(10, 6)`. */
export function resolveDrawnArrowPath(edgeId: string): string {
  const rng = createEdgeRng((hashEdgeSeed(edgeId) ^ ARROW_SEED_MIX) >>> 0);
  const w = (scale = 1): number => (rng() * 2 - 1) * 0.55 * scale;
  const top: Point = [round2(2.2 + w()), round2(2.2 + w())];
  const tip: Point = [round2(10 + w(0.35)), round2(6 + w(0.35))];
  const bot: Point = [round2(2.2 + w()), round2(9.8 + w())];
  const m1: Point = [(top[0] + tip[0]) * 0.5 + w(0.4), (top[1] + tip[1]) * 0.5 + w(0.4)];
  const m2: Point = [(bot[0] + tip[0]) * 0.5 + w(0.4), (bot[1] + tip[1]) * 0.5 + w(0.4)];
  return `M ${fmtPt(top)} Q ${fmtPt(m1)} ${fmtPt(tip)} Q ${fmtPt(m2)} ${fmtPt(bot)}`;
}
