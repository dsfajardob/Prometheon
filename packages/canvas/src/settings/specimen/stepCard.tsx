import { useState } from 'react';
import type { ReactElement } from 'react';
import { FlipCard, StatusIndicator, part } from '@prometheon/ui';
import { STEP_CARD_MIN_HEIGHT, StepCardBack } from '../../session/graph/StepCardBack';
import type { StepCardBackProps } from '../../session/graph/StepCardBack';
import type { SpecimenEntry } from '../specimenContext';

// A step card of the session Graph and its back (UIFIX-CARDSB): one at rest and one turned, so a
// pack author sees both faces in each mode. The surface is the Graph card's own.

const SURFACE = 'prometheon-node-card rounded-xl border border-border bg-card p-3 text-left text-card-foreground shadow-card';

const BACK: StepCardBackProps = {
  sessionId: 'ses_specimen',
  turnId: 'specimen',
  title: 'Write the spec',
  status: 'Done',
  agents: [
    { key: 'coder', agentId: 'specimen-coder', name: 'Coder', cli: 'Claude Code', model: 'opus', effort: 'high', status: 'Done', tokensIn: 48_000, tokensOut: 3_200, durationMs: 192_000, tries: 2 },
    { key: 'reviewer', agentId: 'specimen-reviewer', name: 'Reviewer', cli: 'Codex', model: 'gpt-5', status: 'Done', tokensIn: 9_000, tokensOut: 800, durationMs: 31_000 },
  ],
  outputs: [{ id: 'spec', name: 'spec', kind: 'Text', state: 'Ready', summary: 'A one-page spec of the level editor.' }],
  talk: [
    { id: 'q', speaker: { agentId: 'specimen-coder', name: 'Coder' }, text: 'Is the public API part of it?' },
    { id: 'a', speaker: { agentId: 'specimen-reviewer', name: 'Reviewer' }, text: 'Yes, and the command line too.' },
  ],
};

function StepCardFront(): ReactElement {
  return (
    <>
      <div className="flex items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-1.5">
          <StatusIndicator shape="done" />
          <span className="truncate text-xs font-semibold">{BACK.title}</span>
        </div>
        <span className="shrink-0 text-3xs text-muted-foreground">Done</span>
      </div>
      <div className="mt-1 truncate text-3xs tabular-nums text-muted-foreground">2/2 · 3 min 43 s · 61k tok</div>
      <div className="mt-2.5 space-y-1.5">
        {BACK.agents.map((agent) => (
          <div key={agent.key} {...part('row')} className="rounded-lg bg-secondary/70 px-2.5 py-1.5 text-3xs">
            <div className="flex items-center justify-between gap-2">
              <span className="truncate font-medium">{agent.name}</span>
              <StatusIndicator shape="done" />
            </div>
            <div className="mt-0.5 truncate text-4xs text-muted-foreground">{agent.model}</div>
          </div>
        ))}
      </div>
    </>
  );
}

function SpecimenFlipCard(props: { readonly initiallyTurned: boolean; readonly testId: string }): ReactElement {
  const [turned, setTurned] = useState(props.initiallyTurned);
  return (
    <FlipCard
      turned={turned}
      onTurnedChange={setTurned}
      label={BACK.title}
      faceClassName={SURFACE}
      minHeight={STEP_CARD_MIN_HEIGHT}
      testId={props.testId}
      className="w-[336px] max-w-full"
      front={<StepCardFront />}
      renderBack={(): ReactElement => <StepCardBack {...BACK} testId={`${props.testId}-content`} />}
    />
  );
}

function StepCardSpecimen(): ReactElement {
  return (
    <div {...part('graph-canvas')} className="flex flex-wrap items-start gap-3 rounded-lg border border-border bg-canvas p-3 text-canvas-foreground">
      <SpecimenFlipCard initiallyTurned={false} testId="specimen-step-card-front" />
      <SpecimenFlipCard initiallyTurned testId="specimen-step-card-back" />
    </div>
  );
}

export const specimenEntry: SpecimenEntry = {
  id: 'step-card',
  title: 'Step card, front and back',
  order: 51,
  parts: ['graph-canvas', 'row', 'button'],
  render: (): ReactElement => <StepCardSpecimen />,
};
