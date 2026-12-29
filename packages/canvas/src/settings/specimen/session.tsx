import type { ReactElement } from 'react';
import { THEME_PART_KINDS } from '@prometheon/contracts';
import { part, useI18n } from '@prometheon/ui';
import type { SpecimenEntry } from '../specimenContext';

function SessionSpecimen(): ReactElement {
  const { t } = useI18n();
  const heading = t('themes.specimen.heading');
  const body = t('themes.specimen.body');

  return (
    <div className="flex flex-col gap-3">
      <div {...part('step-rail')} className="flex items-center gap-2 rounded-md border border-border bg-card p-2">
        <span {...part('step-rail-node', { variant: 'plain', state: 'ran', status: 'done' })} className="rounded-sm border border-border bg-secondary px-2 py-0.5 text-2xs text-secondary-foreground">
          Step 1
        </span>
        <span {...part('step-rail-node', { variant: 'tinted', state: 'current', status: 'running' })} className="rounded-sm border border-primary bg-primary/10 px-2 py-0.5 text-2xs font-medium text-foreground">
          Step 2
        </span>
      </div>

      <div {...part('turn-line')} className="flex items-center gap-2 rounded-md border border-border bg-muted/40 p-2">
        <span {...part('turn-node', { state: 'ran', status: 'done' })} className="rounded-md border border-border bg-card px-2 py-1 text-2xs tabular-nums text-foreground">
          T1
        </span>
        <span {...part('turn-node', { state: 'selected', status: 'running' })} className="rounded-md border border-primary bg-card px-2 py-1 text-2xs font-medium tabular-nums text-foreground">
          T2
        </span>
      </div>

      <div className="grid grid-cols-2 gap-2">
        <div {...part('board-column', { state: 'first' })} className="flex flex-col gap-1.5 rounded-lg bg-muted/40 p-2">
          <span {...part('board-column-title', { tone: 'neutral' })} className="text-xs font-medium text-foreground">
            Backlog
          </span>
          <div {...part('board-card')} className="rounded-md border border-border bg-card p-2 text-2xs text-card-foreground shadow-card">
            {heading}
          </div>
        </div>
        <div {...part('board-column', { state: 'last' })} className="flex flex-col gap-1.5 rounded-lg bg-muted/40 p-2">
          <span {...part('board-column-title', { tone: 'success' })} className="text-xs font-medium text-foreground">
            Done
          </span>
          <div {...part('board-card', { state: 'selected' })} className="rounded-md border border-primary bg-card p-2 text-2xs text-card-foreground shadow-card">
            {t('themes.specimen.item', { n: 1 })}
          </div>
        </div>
      </div>

      <div {...part('timeline-item', { state: 'current', status: 'running' })} className="rounded-md border border-border bg-card px-2.5 py-1.5 text-xs text-card-foreground">
        {body}
      </div>

      <div className="flex flex-col gap-1">
        {THEME_PART_KINDS['chat-bubble'].map((kind) => (
          <div key={kind} {...part('chat-bubble', { kind })} className="rounded-md border border-border bg-card px-2.5 py-1.5 text-2xs text-card-foreground">
            {kind}: {body}
          </div>
        ))}
      </div>

      <pre {...part('code')} className="overflow-x-auto rounded-md border border-border bg-muted px-2.5 py-1.5 font-mono text-2xs leading-5">
        <div {...part('diff-line', { kind: 'context' })} className="text-card-foreground">  const count = 1;</div>
        <div {...part('diff-line', { kind: 'removed' })} className="bg-status-error/12 text-status-error">- const old = true;</div>
        <div {...part('diff-line', { kind: 'added' })} className="bg-status-success/12 text-status-success">+ const next = true;</div>
      </pre>

      <div {...part('card')} className="flex flex-col gap-1.5 rounded-lg border border-border bg-card p-2.5">
        <div {...part('question-title')} className="text-sm font-semibold text-foreground">
          {heading}
        </div>
        <div className="grid grid-cols-2 gap-1.5">
          <div {...part('answer-key', { state: 'selected' })} className="rounded-md border border-primary bg-accent px-2.5 py-1.5 text-xs text-accent-foreground">
            {t('themes.specimen.item', { n: 1 })}
          </div>
          <div {...part('answer-key')} className="rounded-md border border-border bg-secondary px-2.5 py-1.5 text-xs text-secondary-foreground">
            {t('themes.specimen.item', { n: 2 })}
          </div>
        </div>
      </div>
    </div>
  );
}

export const specimenEntry: SpecimenEntry = {
  id: 'session',
  title: 'Session & question',
  order: 55,
  parts: [
    'step-rail', 'step-rail-node', 'turn-line', 'turn-node',
    'board-column', 'board-column-title', 'board-card', 'timeline-item',
    'chat-bubble', 'diff-line', 'question-title', 'answer-key',
  ],
  render: (): ReactElement => <SessionSpecimen />,
};
