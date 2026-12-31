import type { KeyboardEvent, MouseEvent, ReactElement } from 'react';
import type { SubAgentCounts } from '@prometheon/domain';
import { Icon, cn, part, useI18n } from '@prometheon/ui';
import { COUNT_PART_TEXT, SUBAGENT_DOT, countsTone, subagentCountParts } from './useSubagents';

export interface SubagentBadgeProps {
  readonly counts: SubAgentCounts;
  readonly testId: string;
  /** Whose sub-agents, in the button's name ("Show the sub-agents of Coder"). */
  readonly name: string;
  /** Given: the badge is a button that shows or hides them; without it, plain text in a pill. */
  readonly onToggle?: (() => void) | undefined;
  readonly expanded?: boolean | undefined;
  /** `xs`: on a graph node, where the text is smaller; `sm` elsewhere. */
  readonly size?: 'xs' | 'sm' | undefined;
  /** Plain text with its dot, no pill: a count among other facts of a line (a Watch wall tile). */
  readonly bare?: boolean | undefined;
  readonly className?: string | undefined;
}

const PART_TONE = { running: 'info', failed: 'danger', done: 'neutral', other: 'neutral' } as const;

/**
 * "3 sub-agents · 2 running · 1 failed" in a borderless pill, its dot pulsing only while one is at
 * work. As a button it keeps its clicks and keys to itself, so a row or a graph node around it
 * does not open too.
 */
export function SubagentBadge(props: SubagentBadgeProps): ReactElement {
  const { counts, testId, name, onToggle, expanded = false, size = 'sm', bare = false, className } = props;
  const { locale, t } = useI18n();
  const tone = countsTone(counts);
  const parts = subagentCountParts(locale, counts);
  // A pressed chip wears the theme's own fill: its text keeps the chip's colour, never a tone over it.
  const inherit = expanded && onToggle !== undefined;
  const quiet = inherit ? 'opacity-60' : 'text-muted-foreground';
  const body = (
    <>
      <span aria-hidden="true" data-testid={`${testId}-dot`} data-tone={tone} className={`size-1.5 shrink-0 rounded-full ${SUBAGENT_DOT[tone]}`} />
      <span data-testid={`${testId}-count`} className="min-w-0 truncate tabular-nums">
        {parts.map((piece, i) => (
          <span key={piece.tone} className={inherit ? undefined : COUNT_PART_TEXT[piece.tone]}>
            {i > 0 ? <span aria-hidden="true" className={quiet}>{' · '}</span> : null}{piece.text}
          </span>
        ))}
      </span>
    </>
  );
  const pill = `inline-flex min-w-0 max-w-full items-center rounded-pill bg-secondary font-medium text-secondary-foreground ${size === 'xs' ? 'gap-1 px-1.5 py-px text-3xs leading-4' : 'gap-1.5 px-2 py-0.5 text-2xs leading-4'}`;
  if (onToggle === undefined) {
    if (bare) return <span data-testid={testId} className={cn('inline-flex min-w-0 max-w-full items-center gap-1.5', className)}>{body}</span>;
    return <span {...part('pill', { tone: PART_TONE[tone] })} data-testid={testId} className={cn(pill, className)}>{body}</span>;
  }
  const stop = (event: MouseEvent | KeyboardEvent): void => { event.stopPropagation(); };
  return (
    <button
      {...part('chip', { tone: PART_TONE[tone], state: { pressed: expanded } })}
      type="button"
      data-testid={testId}
      aria-expanded={expanded}
      aria-label={`${t(expanded ? 'subagents.hide' : 'subagents.show', { name })}: ${parts.map((piece) => piece.text).join(', ')}`}
      onClick={(event): void => { stop(event); onToggle(); }}
      onDoubleClick={stop}
      onKeyDown={stop}
      className={cn(pill, 'nodrag cursor-pointer transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45', className)}
    >
      {body}
      <Icon name="chevron-down" aria-hidden="true" className={`size-3 shrink-0 transition-transform ${quiet} ${expanded ? 'rotate-180' : ''}`} />
    </button>
  );
}
