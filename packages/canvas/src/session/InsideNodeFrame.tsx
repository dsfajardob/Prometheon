import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import type { CSSProperties, ReactElement, RefObject, SyntheticEvent } from 'react';
import { createPortal } from 'react-dom';
import type { SessionId } from '@prometheon/contracts';
import type { RecordedSubAgents } from '@prometheon/domain';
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
const FRAME_STYLE: CSSProperties = { width: FRAME_WIDTH, top: 8, left: 8 };
/** Room under the badge below which the frame opens above it. */
const FRAME_ROOM_BELOW = 280;

// The canvas's own handlers (the agent row, the node) never see what happens in the frame.
const keepInside = (event: SyntheticEvent): void => { event.stopPropagation(); };

/** Puts the frame under the badge and inside the window; above it when the room below is short. */
function placeFrame(frame: HTMLElement | null, anchor: HTMLElement | null): void {
  if (frame === null || anchor === null) return;
  const rect = anchor.getBoundingClientRect();
  const below = window.innerHeight - rect.bottom >= FRAME_ROOM_BELOW;
  frame.style.left = `${String(Math.max(8, Math.min(rect.left, window.innerWidth - FRAME_WIDTH - 8)))}px`;
  frame.style.top = below ? `${String(rect.bottom + 6)}px` : '';
  frame.style.bottom = below ? '' : `${String(window.innerHeight - rect.top + 6)}px`;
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
  useLayoutEffect(() => {
    placeFrame(frame.current, anchor.current);
    return flow.subscribe((state, prev) => { if (state.transform !== prev.transform) placeFrame(frame.current, anchor.current); });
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
      className="fixed z-50 max-h-96 overflow-y-auto rounded-xl border border-border bg-popover/90 p-3 text-popover-foreground shadow-pop outline-none backdrop-blur-md"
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
  const counts = useSubagentCounts(invocationId, recorded);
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
