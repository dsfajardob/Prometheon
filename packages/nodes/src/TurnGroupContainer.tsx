import { useLayoutEffect, useRef, useState } from 'react';
import type { CSSProperties, ReactElement, ReactNode, RefObject } from 'react';
import type {
  FlowTurnDef,
  ThemePartStatus,
  ThemePartVariant,
} from '@prometheon/contracts';
import { Icon, part, useI18n, useThemeSlot,
  joinClassNames,
} from '@prometheon/ui';

export type TurnGroupTone = 'slate' | 'violet';

export interface TurnGroupContainerProps {
  readonly turn: FlowTurnDef;
  readonly tone: TurnGroupTone;
  readonly width: number;
  readonly height: number;
  readonly memberCount: number;
  readonly completedCount?: number | undefined;
  readonly subtitle?: string | undefined;
  readonly outputBadgeLabel?: string | undefined;
  readonly conversationBadgeLabel?: string | undefined;
  readonly outputSlot?: ReactNode | undefined;
  readonly consultAgentNames?: readonly string[] | undefined;
  readonly active?: boolean | undefined;
  /** Lit while the matching step is pointed at in the Step DAG timeline. */
  readonly highlighted?: boolean | undefined;
  /** Lit while dragging a node or palette item over this step container. */
  readonly isDropTarget?: boolean | undefined;
  readonly onSelectTurn?: ((turnId: string) => void) | undefined;
  readonly onAddAgentToTurn?: ((turnId: string) => void) | undefined;
  readonly addAgentDisabled?: boolean | undefined;
  /** Renames the step and hands back the store's refusal, or `null` once the store keeps the name. */
  readonly onRenameTurn?: ((turnId: string, nextTitle: string) => string | null) | undefined;
  /** Run status for the step frame and title (`data-status`); defaults to `done` when all members completed, else `idle`. */
  readonly status?: ThemePartStatus<'step-frame'> | undefined;
}

interface ToneStyles {
  readonly surfaceClass: string;
  readonly checkClass: string;
  readonly dotClass: string;
}

const CONSULT_DOT_CLASSES: readonly string[] = [
  'bg-status-accent',
  'bg-status-running',
  'bg-status-warning',
  'bg-status-success',
  'bg-primary',
];

function getToneStyles(tone: TurnGroupTone): ToneStyles {
  switch (tone) {
    case 'slate':
      return {
        surfaceClass: 'bg-secondary/45 border-border',
        checkClass: 'text-status-success',
        dotClass: 'text-muted-foreground',
      };
    case 'violet':
      return {
        surfaceClass: 'bg-card/55 border-border',
        checkClass: 'text-status-success',
        dotClass: 'text-muted-foreground',
      };
    default:
      return tone satisfies never;
  }
}

function getContainerSurfaceClass(
  toneStyles: ToneStyles,
  isCompleted: boolean,
  active: boolean,
  highlighted: boolean,
  isDropTarget: boolean,
): string {
  if (isDropTarget) {
    return joinClassNames(
      toneStyles.surfaceClass,
      'border-primary bg-primary/8 ring-2 ring-primary/70',
    );
  }
  if (highlighted) {
    return joinClassNames(toneStyles.surfaceClass, 'ring-2 ring-primary/55');
  }
  if (active) {
    return joinClassNames(
      toneStyles.surfaceClass,
      'ring-1 ring-primary/35',
    );
  }
  if (isCompleted) {
    return joinClassNames(
      toneStyles.surfaceClass,
      'ring-1 ring-status-success/20',
    );
  }
  return toneStyles.surfaceClass;
}

interface TurnHeaderParts {
  readonly numberLabel: string;
  readonly cleanTitle: string;
}

const LEADING_TURN_NUMBER_PATTERN: RegExp = /^(\d+)\s+(.+)$/;

function extractTurnHeaderParts(turn: FlowTurnDef): TurnHeaderParts {
  const trimmedTitle = turn.title.trim();
  const match = LEADING_TURN_NUMBER_PATTERN.exec(trimmedTitle);
  if (match !== null && match[1] !== undefined && match[2] !== undefined) {
    return {
      numberLabel: match[1],
      cleanTitle: match[2].trim(),
    };
  }
  const fallbackNumber = turn.order_index > 0 ? turn.order_index : 1;
  return {
    numberLabel: String(fallbackNumber),
    cleanTitle: trimmedTitle,
  };
}

function getConsultDotClass(index: number): string {
  const paletteLength = CONSULT_DOT_CLASSES.length;
  const normalizedIndex =
    ((index % paletteLength) + paletteLength) % paletteLength;
  return CONSULT_DOT_CLASSES[normalizedIndex] ?? 'bg-status-idle';
}

/**
 * How far a legend header may reach into its frame: half of a 40px display title (the steps'
 * first cards start below it). A taller title rises above the border by what it has more.
 */
const LEGEND_INSIDE_PX = 24;
// It caps the `-translate-y-1/2` the header's class sets (a renamed variable falls back to the centred legend).
const LEGEND_HEADER_STYLE: CSSProperties & { readonly '--tw-translate-y': string } = {
  '--tw-translate-y': `min(-50%, calc(${String(LEGEND_INSIDE_PX)}px - 100%))`,
};

/** The header row's height at the app's own type (the add button's 20px); a taller title is the rise. */
const HEADER_ROW_PX = 20;

/**
 * How much taller than its usual row the step header is (a theme's display-size title, up to
 * 54px): the frame grows up by that much, so the header keeps its place above the step's first
 * card, which the canvas lays out at a fixed offset. `0` while off or before layout.
 */
function useHeaderRise(header: RefObject<HTMLDivElement | null>, on: boolean): number {
  const [rise, setRise] = useState(0);
  useLayoutEffect(() => {
    const el = header.current;
    if (!on || el === null) return undefined;
    const measure = (): void => {
      const next = Math.max(0, Math.ceil(el.offsetHeight - HEADER_ROW_PX));
      setRise((prev) => (prev === next ? prev : next));
    };
    measure();
    if (typeof ResizeObserver === 'undefined') return undefined;
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return (): void => { observer.disconnect(); };
  }, [header, on]);
  return on ? rise : 0;
}

export function TurnGroupContainer(
  props: TurnGroupContainerProps,
): ReactElement {
  const {
    turn,
    tone,
    width,
    height,
    memberCount,
    completedCount,
    subtitle,
    outputBadgeLabel,
    conversationBadgeLabel,
    outputSlot,
    consultAgentNames,
    active,
    highlighted,
    isDropTarget,
    onSelectTurn,
    onAddAgentToTurn,
    addAgentDisabled = false,
    onRenameTurn,
    status,
  } = props;
  const { t } = useI18n();
  const isLegend = useThemeSlot('group.header') === 'legend';
  const headerRef = useRef<HTMLDivElement>(null);
  // A legend sits on the border and rises above it by itself (LEGEND_HEADER_STYLE).
  const headerRise = useHeaderRise(headerRef, !isLegend);

  const [isEditing, setIsEditing] = useState<boolean>(false);
  const [titleDraft, setTitleDraft] = useState<string>(turn.title);
  const [renameError, setRenameError] = useState<string | null>(null);
  const skipNextBlurCommitRef = useRef<boolean>(false);

  const toneStyles = getToneStyles(tone);
  const { numberLabel, cleanTitle } = extractTurnHeaderParts(turn);
  const isCompleted =
    completedCount !== undefined &&
    completedCount >= memberCount &&
    memberCount > 0;
  const frameVariant: ThemePartVariant<'step-frame'> =
    tone === 'violet' ? 'tinted' : 'plain';
  const frameStatus: ThemePartStatus<'step-frame'> =
    status ?? (isCompleted ? 'done' : 'idle');
  const secondaryLine =
    subtitle ??
    t(memberCount === 1 ? 'nodes.step.nodes.one' : 'nodes.step.nodes.other', { count: memberCount });
  const fallbackOutputBadge =
    outputBadgeLabel ??
    (turn.output_name !== undefined &&
    turn.output_name !== null &&
    turn.output_name.trim().length > 0
      ? `${turn.output_name.trim()} · ${turn.output_kind ?? 'Text'}`
      : turn.output_kind !== undefined && turn.output_kind !== null
        ? turn.output_kind
        : undefined);
  const resolvedConversationBadge =
    conversationBadgeLabel ??
    (turn.conversation_turns !== undefined &&
    turn.conversation_turns !== null &&
    turn.conversation_turns >= 1
      ? t(turn.conversation_turns === 1 ? 'nodes.step.conversation.one' : 'nodes.step.conversation.other', { count: turn.conversation_turns })
      : undefined);
  const hasConsultAgents =
    consultAgentNames !== undefined && consultAgentNames.length > 0;
  const isInteractive =
    onSelectTurn !== undefined ||
    onAddAgentToTurn !== undefined ||
    onRenameTurn !== undefined;
  const addAgentButton =
    onAddAgentToTurn !== undefined ? (
      <button
        {...part('button', { variant: 'ghost', size: 'icon-sm', state: { disabled: addAgentDisabled } })}
        type="button"
        data-testid={`turn-group-add-agent-${turn.id}`}
        disabled={addAgentDisabled}
        aria-label={
          addAgentDisabled
            ? t('nodes.step.defineAgent')
            : t('nodes.step.addAgent', { title: turn.title })
        }
        title={
          addAgentDisabled
            ? t('nodes.step.defineAgent')
            : t('nodes.step.addAgent', { title: turn.title })
        }
        onMouseDown={(event) => {
          event.stopPropagation();
        }}
        onClick={(event) => {
          event.stopPropagation();
          onAddAgentToTurn(turn.id);
        }}
        className="nodrag nopan inline-flex h-5 w-5 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-card hover:text-foreground disabled:cursor-not-allowed disabled:opacity-45"
      >
        <Icon name="plus" className="h-3 w-3 shrink-0" aria-hidden="true" />
      </button>
    ) : null;

  function beginEditing(): void {
    if (onRenameTurn === undefined) {
      return;
    }
    skipNextBlurCommitRef.current = false;
    setTitleDraft(turn.title);
    setRenameError(null);
    setIsEditing(true);
  }

  /** Enter keeps the field and shows the refusal; leaving it gives back the old name. */
  function commitRename(keepOnRefusal: boolean): void {
    if (skipNextBlurCommitRef.current) {
      skipNextBlurCommitRef.current = false;
      return;
    }
    const refusal = onRenameTurn?.(turn.id, titleDraft) ?? null;
    if (refusal !== null && keepOnRefusal) {
      setRenameError(refusal);
      return;
    }
    // After Enter the field closes: its blur must not commit a second time.
    skipNextBlurCommitRef.current = keepOnRefusal;
    setRenameError(null);
    setIsEditing(false);
  }

  function cancelRename(): void {
    skipNextBlurCommitRef.current = true;
    setTitleDraft(turn.title);
    setRenameError(null);
    setIsEditing(false);
  }

  return (
    <div
      {...part('step-frame', {
        variant: frameVariant,
        state: {
          selected: active === true,
          'drop-target': isDropTarget === true,
        },
        status: frameStatus,
      })}
      data-testid={`turn-group-container-${turn.id}`}
      {...(isLegend ? { 'data-group-header': 'legend' } : {})}
      data-turn-tone={tone}
      data-turn-active={active === true ? 'true' : 'false'}
      data-turn-highlighted={highlighted === true ? 'true' : 'false'}
      data-drop-target={isDropTarget === true ? 'true' : 'false'}
      style={{
        width: `${String(width)}px`,
        height: `${String(height + headerRise)}px`,
        // Grown up, not down: the node's own box (and what the canvas measures) keeps its size.
        ...(headerRise > 0 ? { marginTop: `${String(-headerRise)}px` } : {}),
      }}
      className={joinClassNames(
        'pointer-events-none select-none flex flex-col justify-between rounded-2xl border px-3.5 pb-2 backdrop-blur-xs transition-[border-color,box-shadow,background-color]',
        isLegend ? 'relative pt-4' : 'pt-2.5',
        getContainerSurfaceClass(
          toneStyles,
          isCompleted,
          active === true,
          highlighted === true,
          isDropTarget === true,
        ),
      )}
    >
      {/* Top Step Header — single clean typographic row (or set into top border when group.header is legend) */}
      <div
        ref={headerRef}
        onClick={(event) => {
          event.stopPropagation();
          if (!isEditing) {
            onSelectTurn?.(turn.id);
          }
        }}
        {...(isLegend ? { 'data-group-header': 'legend' } : {})}
        // Set on the top border, its middle on the line; a title at a theme's largest display size
        // grows up out of the frame instead of down into the step's first card.
        style={isLegend ? LEGEND_HEADER_STYLE : undefined}
        className={joinClassNames(
          'turn-group-drag-handle group/turn pointer-events-auto flex items-center justify-between gap-2',
          isLegend ? 'absolute inset-x-3 top-0 -translate-y-1/2 overflow-hidden' : '',
          isInteractive ? 'cursor-pointer active:cursor-grabbing' : '',
        )}
      >
        <div
          {...(isLegend ? part('legend') : undefined)}
          className={joinClassNames(
            'flex min-w-0 items-center gap-1.5 text-xs font-semibold leading-4 text-foreground',
            isLegend ? 'max-w-full bg-card px-1.5' : 'flex-1',
          )}
        >
          <span
            data-testid={`turn-group-indicator-${turn.id}`}
            className={joinClassNames(
              'shrink-0 font-mono text-2xs leading-4 tabular-nums',
              isCompleted ? toneStyles.checkClass : 'text-muted-foreground',
            )}
          >
            {isCompleted ? '✓' : numberLabel}
          </span>

          {isEditing ? (
            <input
              {...part('field', { size: 'sm', state: { invalid: renameError !== null } })}
              type="text"
              autoFocus
              data-testid={`turn-group-rename-input-${turn.id}`}
              aria-label={t('nodes.step.nameFor', { title: turn.title })}
              aria-invalid={renameError !== null}
              aria-describedby={renameError !== null ? `turn-group-rename-error-${turn.id}` : undefined}
              value={titleDraft}
              onChange={(event) => {
                setTitleDraft(event.target.value);
                setRenameError(null);
              }}
              onMouseDown={(event) => {
                event.stopPropagation();
              }}
              onClick={(event) => {
                event.stopPropagation();
              }}
              onBlur={() => {
                commitRename(false);
              }}
              onKeyDown={(event) => {
                event.stopPropagation();
                if (event.key === 'Enter') {
                  event.preventDefault();
                  commitRename(true);
                } else if (event.key === 'Escape') {
                  event.preventDefault();
                  cancelRename();
                }
              }}
              className="nodrag nopan min-w-0 flex-1 rounded-sm border border-border-strong bg-card px-1.5 py-0.5 text-xs font-semibold text-card-foreground focus:border-primary focus:outline-none focus:ring-1 focus:ring-ring"
            />
          ) : (
            <>
              <span
                {...part('step-title', { status: frameStatus })}
                onDoubleClick={(event) => {
                  if (onRenameTurn !== undefined) {
                    event.stopPropagation();
                    beginEditing();
                  }
                }}
                // The font's own line height, so a theme's display size (up to the contract's 54px)
                // is not cut to the row's 16px line; the legend grows with it.
                className="truncate leading-[normal]"
              >
                {cleanTitle}
              </span>
              <span
                aria-hidden="true"
                className="shrink-0 text-3xs font-normal text-muted-foreground/60"
              >
                ·
              </span>
              <span
                data-testid={`turn-group-subtitle-${turn.id}`}
                title={secondaryLine}
                className="shrink-0 truncate text-2xs font-normal leading-4 tabular-nums text-muted-foreground"
              >
                {secondaryLine}
              </span>
              {turn.conversation_turns !== undefined &&
              turn.conversation_turns !== null &&
              turn.conversation_turns >= 2 ? (
                <span className="shrink-0 truncate text-2xs font-normal leading-4 tabular-nums text-status-accent">
                  {`· ${String(turn.conversation_turns)} turns`}
                </span>
              ) : null}
              {resolvedConversationBadge !== undefined ? (
                <span
                  data-testid={`step-conversation-badge-${turn.id}`}
                  className="sr-only"
                >
                  {resolvedConversationBadge}
                </span>
              ) : null}
              {onRenameTurn !== undefined ? (
                <button
                  {...part('button', { variant: 'ghost', size: 'icon-sm' })}
                  type="button"
                  data-testid={`turn-group-rename-btn-${turn.id}`}
                  aria-label={t('nodes.step.rename', { title: turn.title })}
                  onMouseDown={(event) => {
                    event.stopPropagation();
                  }}
                  onClick={(event) => {
                    event.stopPropagation();
                    beginEditing();
                  }}
                  className="nodrag nopan inline-flex h-4 w-4 shrink-0 items-center justify-center rounded-sm text-muted-foreground opacity-60 transition-opacity hover:bg-accent hover:text-accent-foreground hover:opacity-100"
                >
                  <Icon name="pencil" className="h-2.5 w-2.5" aria-hidden="true" />
                </button>
              ) : null}
            </>
          )}
        </div>

        {addAgentButton !== null ? (
          isLegend ? <span className="shrink-0 bg-card px-0.5">{addAgentButton}</span> : addAgentButton
        ) : null}
      </div>
      {isEditing && renameError !== null ? (
        <p id={`turn-group-rename-error-${turn.id}`} role="alert" data-testid={`turn-group-rename-error-${turn.id}`} className="pointer-events-none mt-1 text-2xs leading-4 text-status-error">
          {renameError}
        </p>
      ) : null}

      {/* Empty-Turn Body */}
      {memberCount === 0 ? (
        <div
          data-testid={`turn-group-empty-${turn.id}`}
          className="flex flex-1 items-center justify-center py-3"
        >
          <div {...part('empty')} className="rounded-xl border border-dashed border-border bg-card/65 px-3.5 py-2.5 text-center text-2xs leading-4 text-muted-foreground">
            {t('nodes.step.empty')}
          </div>
        </div>
      ) : null}

      {/* Bottom Output Dock & Optional Consultation Footer */}
      {outputSlot !== undefined ||
      fallbackOutputBadge !== undefined ||
      hasConsultAgents ? (
        <div className="mt-auto flex items-center justify-between gap-2 pt-1">
          {hasConsultAgents ? (
            <div
              data-testid={`turn-group-consults-${turn.id}`}
              className="pointer-events-auto flex flex-wrap items-center gap-1.5"
            >
              <span className="sr-only">{t('nodes.step.consults')}</span>
              {consultAgentNames.map((agentName, index) => (
                <span
                  {...part('chip', { tone: 'neutral' })}
                  key={`${turn.id}-consult-${agentName}`}
                  className="inline-flex items-center gap-1.5 rounded-md border border-border bg-card/90 px-2 py-0.5 text-2xs leading-4 text-card-foreground"
                >
                  <span
                    aria-hidden="true"
                    className={joinClassNames(
                      'h-1.5 w-1.5 shrink-0 rounded-full',
                      getConsultDotClass(index),
                    )}
                  />
                  <span className="truncate">{agentName}</span>
                </span>
              ))}
            </div>
          ) : (
            <span />
          )}

          {outputSlot !== undefined ? (
            outputSlot
          ) : fallbackOutputBadge !== undefined ? (
            <span
              data-testid={`step-output-badge-${turn.id}`}
              title={t('nodes.step.outputTitle', { output: fallbackOutputBadge })}
              className="inline-flex shrink-0 items-center gap-1.5 font-mono text-3xs leading-4 text-foreground/80"
            >
              <span className="font-sans text-3xs text-muted-foreground">
                {t('nodes.step.out')}
              </span>
              <span>{fallbackOutputBadge}</span>
              <span aria-hidden="true" className="text-muted-foreground">
                →
              </span>
            </span>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
