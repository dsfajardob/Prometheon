import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import type { CSSProperties, ReactElement, RefObject, SyntheticEvent } from 'react';
import { createPortal } from 'react-dom';
import type { SessionId } from '@prometheon/contracts';
import type { RecordedSubAgents, SubAgentCounts } from '@prometheon/domain';
import { isEditableElementFocused, part, useI18n } from '@prometheon/ui';
import { useStoreApi } from '@xyflow/react';
import { SubagentBadge } from './subagents/SubagentBadge';
import { SubagentPanel } from './subagents/SubagentPanel';
import { useSubagentCounts } from './subagents/useSubagents';

// The sub-agents of one run on an agent of the session Graph (FTR-INSIDE, UIFIX-SUBAGENTS): a
// badge under the agent's row ("3 sub-agents · 1 running") and a read-only frame of their lanes
// drawn over the canvas. The badge reads only what the store already holds (the live frames of a
// followed run, a read another view keeps, or the counts a finished run's record carries), so a
// Graph of many nodes starts no read; the frame reads while it is open, and its watch ends when it
// closes. A run with no sub-agent known shows nothing.

const FRAME_WIDTH = 380;
/** The frame's tallest; less where the window has less room on the side it opens to. */
const FRAME_MAX_HEIGHT = 420;
const FRAME_STYLE: CSSProperties = { width: FRAME_WIDTH, top: 8, left: 8, maxHeight: FRAME_MAX_HEIGHT };
/** Space kept between the frame and the badge, and between the frame and the window's edge. */
const FRAME_GAP = 6, FRAME_EDGE = 8;

// The canvas's own handlers (the agent row, the node) never see what happens in the frame.
const keepInside = (event: SyntheticEvent): void => { event.stopPropagation(); };

/**
 * Puts the frame beside the card the badge is on, so it never covers that card: on its right,
 * else on its left, its top level with the badge and inside the window. Where neither side has
 * room (or the badge is on no card), under the badge, or above it when what it holds does not fit
 * below and there is more room above. It is never taller than the room it has (it scrolls inside
 * instead).
 */
function placeFrame(frame: HTMLElement | null, anchor: HTMLElement | null): void {
  if (frame === null || anchor === null) return;
  const rect = anchor.getBoundingClientRect();
  const card = anchor.closest<HTMLElement>('.react-flow__node')?.getBoundingClientRect();
  const sideLeft = card === undefined ? null
    : card.right + FRAME_GAP + FRAME_WIDTH + FRAME_EDGE <= window.innerWidth ? card.right + FRAME_GAP
    : card.left - FRAME_GAP - FRAME_WIDTH >= FRAME_EDGE ? card.left - FRAME_GAP - FRAME_WIDTH : null;
  if (sideLeft !== null) {
    const room = window.innerHeight - 2 * FRAME_EDGE;
    const height = Math.min(FRAME_MAX_HEIGHT, frame.scrollHeight, room);
    frame.style.left = `${String(sideLeft)}px`;
    frame.style.top = `${String(Math.max(FRAME_EDGE, Math.min(rect.top, window.innerHeight - FRAME_EDGE - height)))}px`;
    frame.style.bottom = '';
    frame.style.maxHeight = `${String(Math.max(120, Math.min(FRAME_MAX_HEIGHT, room)))}px`;
    return;
  }
  const roomBelow = window.innerHeight - rect.bottom - FRAME_GAP - FRAME_EDGE, roomAbove = rect.top - FRAME_GAP - FRAME_EDGE;
  const below = roomBelow >= Math.min(FRAME_MAX_HEIGHT, frame.scrollHeight) || roomBelow >= roomAbove;
  frame.style.left = `${String(Math.max(FRAME_EDGE, Math.min(rect.left, window.innerWidth - FRAME_WIDTH - FRAME_EDGE)))}px`;
  frame.style.top = below ? `${String(rect.bottom + FRAME_GAP)}px` : '';
  frame.style.bottom = below ? '' : `${String(window.innerHeight - rect.top + FRAME_GAP)}px`;
  frame.style.maxHeight = `${String(Math.max(120, Math.min(FRAME_MAX_HEIGHT, below ? roomBelow : roomAbove)))}px`;
}

interface InsideNodeFrameProps {
  readonly sessionId: SessionId;
  readonly invocationId: string;
  readonly nodeLabel: string;
  readonly running: boolean;
  readonly anchor: RefObject<HTMLElement | null>;
  readonly testId: string;
  /** `true`: closed from the keyboard, focus goes back to the badge. */
  readonly onClose: (returnFocus: boolean) => void;
}

/** Read-only and drawn over the canvas (a portal): it has no port, takes no drop and moves no node. */
function InsideNodeFrame(props: InsideNodeFrameProps): ReactElement {
  const { sessionId, invocationId, nodeLabel, running, anchor, testId, onClose } = props;
  const { t } = useI18n();
  const frame = useRef<HTMLDivElement>(null);
  const flow = useStoreApi();
  // It follows the badge when the canvas pans or zooms, without a render of its own.
  // And again when what it holds grows or shrinks (the lanes arrive, one opens).
  useLayoutEffect(() => {
    const place = (): void => { placeFrame(frame.current, anchor.current); };
    place();
    const content = frame.current?.firstElementChild ?? null;
    const resized = typeof ResizeObserver === 'undefined' || content === null ? null : new ResizeObserver(place);
    if (resized !== null && content !== null) resized.observe(content);
    const unsubscribe = flow.subscribe((state, prev) => { if (state.transform !== prev.transform) place(); });
    return (): void => { unsubscribe(); resized?.disconnect(); };
  }, [anchor, flow]);
  useEffect(() => { frame.current?.focus(); }, []);
  useEffect(() => {
    const onKey = (event: KeyboardEvent): void => {
      if (event.key !== 'Escape' || isEditableElementFocused(event.target)) return;
      event.preventDefault();
      event.stopPropagation();
      onClose(true);
    };
    const onPointer = (event: PointerEvent): void => {
      const target = event.target;
      if (target instanceof Node && (frame.current?.contains(target) === true || anchor.current?.contains(target) === true)) return;
      onClose(false);
    };
    window.addEventListener('keydown', onKey, true);
    window.addEventListener('pointerdown', onPointer, true);
    return (): void => {
      window.removeEventListener('keydown', onKey, true);
      window.removeEventListener('pointerdown', onPointer, true);
    };
  }, [anchor, onClose]);
  return createPortal(
    <div
      {...part('popover', { state: 'open' })}
      ref={frame}
      role="dialog"
      aria-label={t('subagents.of', { name: nodeLabel })}
      tabIndex={-1}
      data-testid={`${testId}-frame`}
      style={FRAME_STYLE}
      onClick={keepInside}
      onDoubleClick={keepInside}
      onKeyDown={keepInside}
      onContextMenu={keepInside}
      className="fixed z-50 overflow-y-auto rounded-xl border border-border bg-popover/90 p-3 text-popover-foreground shadow-pop outline-none backdrop-blur-md"
    >
      <SubagentPanel sessionId={sessionId} invocationId={invocationId} agentName={nodeLabel} running={running} testId={testId} />
    </div>,
    document.body,
  );
}

export interface InsideNodeMarkProps {
  readonly sessionId: SessionId;
  readonly invocationId: string;
  /** Which node, in the badge's name and the frame's title ("Architect in 1 Build"). */
  readonly nodeLabel: string;
  readonly testId: string;
  /** The counts its finished run's record holds; `null`: not recorded, or the run still goes. */
  readonly recorded?: RecordedSubAgents | null | undefined;
  /** The run goes now: the open frame follows its live frames. */
  readonly running?: boolean | undefined;
}

/** The badge of a run's sub-agents, on its own line under the agent's row, and the frame it opens. */
export function InsideNodeMark(props: InsideNodeMarkProps): ReactElement | null {
  const { sessionId, invocationId, nodeLabel, testId, recorded, running = false } = props;
  const live = useSubagentCounts(invocationId, recorded);
  // Right after the run ends the store drops its live count before a record counts them: the last
  // count stays, none at work, so the badge does not blink out and back.
  const [last, setLast] = useState<SubAgentCounts | null>(null);
  if (live !== null && (last === null || live.total !== last.total || live.running !== last.running || live.failed !== last.failed)) setLast(live);
  const counts = live ?? (running || last === null ? null : { ...last, running: 0 });
  const [open, setOpen] = useState(false);
  const holder = useRef<HTMLDivElement>(null);
  const close = useCallback((returnFocus: boolean): void => {
    setOpen(false);
    if (returnFocus) holder.current?.querySelector('button')?.focus();
  }, []);
  if (counts === null && !open) return null;
  return (
    <div ref={holder} data-testid={`${testId}-mark`} className="mt-1 flex min-w-0">
      {counts !== null ? (
        <SubagentBadge counts={counts} name={nodeLabel} testId={`${testId}-open`} expanded={open} onToggle={(): void => { setOpen((was) => !was); }} size="xs" />
      ) : null}
      {open ? <InsideNodeFrame sessionId={sessionId} invocationId={invocationId} nodeLabel={nodeLabel} running={running} anchor={holder} testId={testId} onClose={close} /> : null}
    </div>
  );
}
