import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import type { CSSProperties, ReactElement, RefObject, SyntheticEvent } from 'react';
import { createPortal } from 'react-dom';
import type { InsideChangedEvent, SessionId, SubRunState } from '@prometheon/contracts';
import {
  buildSubRunTree, insideNotices, isActiveSubRunState, selectInvocationInside, selectLiveInside, subRunStatus,
  subRunTokensTotal, useRunTelemetryStore,
} from '@prometheon/domain';
import type { InsideReadState, SubRunTreeNode } from '@prometheon/domain';
import { Button, Icon, getLocale, isEditableElementFocused, part, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { useStoreApi } from '@xyflow/react';
import { formatDurationCompact, formatInsideNotice, formatSubRunStatus, formatSubRunTitle, formatTokensCompact } from './sessionFormatters';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

// The sub-agents of one run on an agent of the session Graph (FTR-INSIDE): a count beside the live
// badge and a read-only frame drawn over the canvas. The count reads only what the store already
// holds (the live frames of a followed run, a read another view keeps, or the count a finished
// run's record carries), so a Graph of many nodes starts no read; the tree is read while the frame is open, and its watch ends when it closes.

/** Dots shown before the count is written as a number. */
const MAX_DOTS = 5;
/** Levels the frame nests (a sub-agent and its own); deeper ones are counted. */
const FRAME_LEVELS = 2;
const FRAME_WIDTH = 288;
const FRAME_STYLE: CSSProperties = { width: FRAME_WIDTH, top: 8, left: 8 };
/** Room under the chevron below which the frame opens above it. */
const FRAME_ROOM_BELOW = 240;

type SubAgentTone = 'working' | 'done' | 'failed' | 'other';

const TONE_CLASS: Readonly<Record<SubAgentTone, string>> = {
  working: 'bg-status-running motion-safe:animate-pulse', done: 'bg-status-success', failed: 'bg-status-error', other: 'bg-status-idle',
};

function toneOf(state: SubRunState | null): SubAgentTone {
  if (state === null) return 'other';
  switch (state) {
    case 'starting': case 'working': return 'working';
    case 'done': return 'done';
    case 'failed': return 'failed';
    case 'stopped_with_run': case 'end_not_reported': return 'other';
    default: return state satisfies never;
  }
}

/**
 * One tone per sub-agent known now: each one of a read the store holds, else those at work in the
 * live frames, else the count a finished run's record holds (their states are read with the frame).
 */
function subAgentTones(read: InsideReadState | undefined, live: InsideChangedEvent | undefined, recorded: number | null): readonly SubAgentTone[] {
  if (read?.status === 'ready') return (read.inside.sub_runs ?? []).map((r) => toneOf(r.state));
  if (live === undefined && recorded !== null) return Array.from({ length: recorded }, (): SubAgentTone => 'other');
  return Array.from({ length: live?.active_subagents ?? 0 }, (): SubAgentTone => 'working');
}

function subAgentWords(count: number): string {
  if (count === 0) return 'sub-agents';
  return count === 1 ? '1 sub-agent' : `${String(count)} sub-agents`;
}

// The canvas's own handlers (the agent row, the node) never see what happens in the frame.
const keepInside = (event: SyntheticEvent): void => { event.stopPropagation(); };

/** Puts the frame under the chevron and inside the window; above it when the room below is short. */
function placeFrame(frame: HTMLElement | null, anchor: HTMLElement | null): void {
  if (frame === null || anchor === null) return;
  const rect = anchor.getBoundingClientRect();
  const below = window.innerHeight - rect.bottom >= FRAME_ROOM_BELOW;
  frame.style.left = `${String(Math.max(8, Math.min(rect.right - FRAME_WIDTH, window.innerWidth - FRAME_WIDTH - 8)))}px`;
  frame.style.top = below ? `${String(rect.bottom + 6)}px` : '';
  frame.style.bottom = below ? '' : `${String(window.innerHeight - rect.top + 6)}px`;
}

function SubAgentRow(props: { readonly node: SubRunTreeNode; readonly testId: string }): ReactElement {
  const { node, testId } = props;
  const subRun = node.subRun;
  const words = formatSubRunStatus(subRunStatus(subRun, node.live));
  const active = node.live !== null || (subRun.state !== null && isActiveSubRunState(subRun.state));
  const tone: SubAgentTone = active ? 'working' : toneOf(subRun.state);
  const ended = subRun.ended_at_utc_ms;
  const total = subRunTokensTotal(subRun.tokens);
  // While it works its tokens are not in yet; once it ended, a missing figure is said in words, never as 0.
  const tokens = active ? null : total === null ? tr('insideRun.tokensNotReported') : tr('ui.tokens.total', { count: formatTokensCompact(total) });
  const meta = [words.state, words.doing, typeof ended === 'number' ? formatDurationCompact(ended - subRun.started_at_utc_ms) : null, tokens]
    .filter((piece): piece is string => piece !== null);
  const action = node.live?.last_action ?? subRun.task ?? null;
  return (
    <li data-testid={`${testId}-row-${subRun.id}`} className="min-w-0">
      <div className="flex min-w-0 items-center gap-1.5 text-xs">
        <span aria-hidden="true" data-tone={tone} className={`size-1.5 shrink-0 rounded-full ${TONE_CLASS[tone]}`} />
        <span className="min-w-0 truncate font-medium">{formatSubRunTitle(subRun)}</span>
      </div>
      {meta.length > 0 ? <div data-testid={`${testId}-meta-${subRun.id}`} className="truncate pl-3 text-2xs tabular-nums text-muted-foreground">{meta.join(' · ')}</div> : null}
      {action !== null ? <div className="truncate pl-3 text-2xs text-muted-foreground">{action}</div> : null}
      {node.children.length > 0 ? (
        <ul className="mt-1 space-y-1.5 pl-3">{node.children.map((child) => <SubAgentRow key={child.subRun.id} node={child} testId={testId} />)}</ul>
      ) : null}
      {node.hiddenBelow > 0 ? (
        <div data-testid={`${testId}-more-${subRun.id}`} className="pl-3 text-2xs tabular-nums text-muted-foreground">{tr('insideRun.andMore', { n: node.hiddenBelow })}</div>
      ) : null}
    </li>
  );
}

function FrameBody(props: { readonly read: InsideReadState | undefined; readonly live: InsideChangedEvent | undefined; readonly testId: string; readonly onRetry: () => void }): ReactElement {
  const { read, live, testId, onRetry } = props;
  if (read === undefined || read.status === 'loading') return <p className="text-xs text-muted-foreground">{tr('timeline.subReading')}</p>;
  if (read.status === 'failed') {
    return (
      <div className="flex items-center justify-between gap-2">
        <p data-testid={`${testId}-failed`} className="text-xs text-muted-foreground">{tr('timeline.subFailed')}</p>
        <Button variant="secondary" size="xs" testId={`${testId}-retry`} onClick={onRetry}>{tr('insideRun.tryAgain')}</Button>
      </div>
    );
  }
  const tree = buildSubRunTree(read.inside.sub_runs ?? [], live?.working ?? [], FRAME_LEVELS);
  const notices = insideNotices(read.inside).map(formatInsideNotice);
  // Never an empty frame: a run that started none says so.
  const sentences = notices.length === 0 && tree.length === 0 ? [tr('timeline.subNone')] : notices;
  return (
    <div className="space-y-2">
      {sentences.map((sentence) => <p key={sentence} data-testid={`${testId}-notice`} className="text-xs text-muted-foreground">{sentence}</p>)}
      {tree.length > 0 ? <ul className="space-y-1.5">{tree.map((node) => <SubAgentRow key={node.subRun.id} node={node} testId={testId} />)}</ul> : null}
    </div>
  );
}

interface InsideNodeFrameProps {
  readonly sessionId: SessionId;
  readonly invocationId: string;
  readonly nodeLabel: string;
  readonly anchor: RefObject<HTMLButtonElement | null>;
  readonly testId: string;
  /** `true`: closed from the keyboard, focus goes back to the chevron. */
  readonly onClose: (returnFocus: boolean) => void;
}

/** Read-only and drawn over the canvas (a portal): it has no port, takes no drop and moves no node. */
function InsideNodeFrame(props: InsideNodeFrameProps): ReactElement {
  const { sessionId, invocationId, nodeLabel, anchor, testId, onClose } = props;
  // The watch lives as long as the frame: closing it or unmounting the node ends it; trying again watches anew.
  const release = useRef<(() => void) | null>(null);
  useEffect(() => {
    release.current = useRunTelemetryStore.getState().watchInvocationInside(sessionId, invocationId);
    return (): void => { release.current?.(); release.current = null; };
  }, [sessionId, invocationId]);
  const retry = useCallback((): void => {
    release.current?.();
    release.current = useRunTelemetryStore.getState().watchInvocationInside(sessionId, invocationId);
  }, [sessionId, invocationId]);
  const read = useRunTelemetryStore(selectInvocationInside(invocationId));
  const live = useRunTelemetryStore(selectLiveInside(invocationId));
  const frame = useRef<HTMLDivElement>(null);
  const flow = useStoreApi();
  // It follows the chevron when the canvas pans or zooms, without a render of its own.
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
      aria-label={`Sub-agents of ${nodeLabel}`}
      tabIndex={-1}
      data-testid={`${testId}-frame`}
      style={FRAME_STYLE}
      onClick={keepInside}
      onDoubleClick={keepInside}
      onKeyDown={keepInside}
      onContextMenu={keepInside}
      className="fixed z-50 max-h-80 overflow-y-auto rounded-xl border border-border bg-popover/90 p-3 text-popover-foreground shadow-pop outline-none backdrop-blur-md"
    >
      <p className="mb-2 truncate text-xs font-medium">{`Sub-agents of ${nodeLabel}`}</p>
      <FrameBody read={read} live={live} testId={testId} onRetry={retry} />
    </div>,
    document.body,
  );
}

export interface InsideNodeMarkProps {
  readonly sessionId: SessionId;
  readonly invocationId: string;
  /** Which node, in the chevron's name and the frame's title ("Architect in 1 Build"). */
  readonly nodeLabel: string;
  readonly testId: string;
  /** The count its finished run's record holds; `null`: not recorded, or the run still goes. */
  readonly recordedCount?: number | null | undefined;
}

/** The count of a run's sub-agents (hidden at 0; dots up to 5, then a number) and the chevron that opens its frame. */
export function InsideNodeMark(props: InsideNodeMarkProps): ReactElement {
  const { sessionId, invocationId, nodeLabel, testId, recordedCount } = props;
  const read = useRunTelemetryStore(selectInvocationInside(invocationId));
  const live = useRunTelemetryStore(selectLiveInside(invocationId));
  const tones = subAgentTones(read, live, recordedCount ?? null);
  const [open, setOpen] = useState(false);
  const chevron = useRef<HTMLButtonElement>(null);
  const close = useCallback((returnFocus: boolean): void => {
    setOpen(false);
    if (returnFocus) chevron.current?.focus();
  }, []);
  const counted = subAgentWords(tones.length);
  const working = tones.filter((tone) => tone === 'working').length;
  return (
    <>
      <button
        {...part('button', { variant: 'ghost', size: 'xs' })}
        ref={chevron}
        type="button"
        data-testid={`${testId}-open`}
        aria-expanded={open}
        aria-haspopup="dialog"
        aria-label={`Show the ${counted} of ${nodeLabel}`}
        title={tones.length === 0 ? undefined : working > 0 ? `${counted}, ${String(working)} working` : counted}
        onClick={(event): void => { event.stopPropagation(); setOpen((was) => !was); }}
        onKeyDown={keepInside}
        className="nodrag inline-flex shrink-0 cursor-pointer items-center gap-1 rounded-sm px-0.5 text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45"
      >
        {tones.length > 0 ? (
          <span data-testid={`${testId}-count`} className="inline-flex items-center gap-0.5 tabular-nums">
            {tones.length > MAX_DOTS
              ? <span data-testid={`${testId}-number`}>{String(tones.length)}</span>
              : tones.map((tone, index) => (
                <span key={`${tone}-${String(index)}`} data-testid={`${testId}-dot`} data-tone={tone} aria-hidden="true" className={`size-1.5 rounded-full ${TONE_CLASS[tone]}`} />
              ))}
          </span>
        ) : null}
        <Icon name="chevron-down" aria-hidden="true" className={`h-2.5 w-2.5 transition-transform ${open ? 'rotate-180' : ''}`} />
      </button>
      {open ? <InsideNodeFrame sessionId={sessionId} invocationId={invocationId} nodeLabel={nodeLabel} anchor={chevron} testId={testId} onClose={close} /> : null}
    </>
  );
}
