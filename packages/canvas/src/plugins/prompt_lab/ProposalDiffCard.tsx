import { useState } from 'react';
import type { ReactElement } from 'react';
import type { ImpactRecord, ProposalEvidence, ProposalImpact, ProposalStatus, ProposalTarget, ProposalView } from '@prometheon/contracts';
import { ActionMenu, Badge, Button, Card, DropdownMenuItem, Textarea } from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';

/** What a proposal changes, in words, and the ids that name it. */
export function targetWords(t: ProposalTarget): readonly [string, string] {
  switch (t.kind) {
    case 'agent_system_prompt': return ['System prompt', t.agent_id];
    case 'agent_main_prompt': return ['Task prompt', t.agent_id];
    case 'agent_model': return ['Model', t.agent_id];
    case 'agent_effort': return ['Effort', t.agent_id];
    case 'flow_node_task': return ['Step task', `${t.flow_id} / ${t.node_id}`];
    case 'talk_line': return ['Talk line', `${t.flow_id} / ${t.talk_line_id}`];
    case 'limit': {
      const l = t.limit;
      switch (l.kind) {
        case 'agent_timeout_secs': return ['Time limit in seconds', l.agent_id];
        case 'agent_max_turns': return ['Most turns', l.agent_id];
        case 'agent_max_consults': return ['Most consults', l.agent_id];
        case 'loop_max_iterations': return ['Most rounds', `${l.flow_id} / ${l.node_id}`];
        case 'talk_line_max_messages': return ['Most messages on a talk line', `${l.flow_id} / ${l.talk_line_id}`];
        default: return l satisfies never;
      }
    }
    default: return t satisfies never;
  }
}

const SETTLED: Readonly<Record<Exclude<ProposalStatus, 'pending'>, readonly [string, BadgeTone]>> = {
  accepted: ['Accepted', 'success'], accepted_after_edit: ['Accepted after edit', 'success'], refused: ['Refused', 'neutral'], undone: ['Undone', 'neutral'],
};
const lineTone = (line: string): string =>
  line.startsWith('@@') ? 'text-muted-foreground' : line.startsWith('+') ? 'text-status-success' : line.startsWith('-') ? 'text-status-error' : '';

function Evidence(props: { readonly evidence: ProposalEvidence }): ReactElement {
  const e = props.evidence;
  const [words, ids] = e.kind === 'experiment' ? ['Rests on experiment', e.experiment_id]
    : e.run_ids.length === 0 ? ['Rests on the whole session', e.session_id] : [e.run_ids.length === 1 ? 'Rests on run' : 'Rests on runs', e.run_ids.join(', ')];
  return <p className="text-xs text-muted-foreground" data-testid="proposal-evidence">{words} <span className="font-mono">{ids}</span></p>;
}

const COLUMNS: readonly (readonly [string, keyof ImpactRecord])[] = [
  ['Runs', 'runs'], ['Succeeded', 'succeeded'], ['Outputs refused', 'outputs_refused'], ['Stuck', 'stuck'], ['Fallback moves', 'fallback_moves'],
];

/** The record before and after the acceptance as separate counts; a rate only with enough of the setting's own runs on both sides. */
function ImpactTable(props: { readonly impact: ProposalImpact }): ReactElement {
  const { before, after, min_runs_threshold: min, runs_around: around = false } = props.impact;
  const compared = !around && before.runs >= min && after.runs >= min;
  const note = around ? 'These runs are those of the steps around this setting, so no rate is drawn from them.' : `Under ${String(min)} runs on a side the counts are shown and nothing is compared.`;
  const rows: readonly (readonly [string, ImpactRecord])[] = [['Before', before], ['After', after]];
  return (
    <div className="space-y-1">
      <table className="w-full text-xs tabular-nums" data-testid="proposal-impact">
        <thead className="text-muted-foreground">
          <tr>
            <th />
            {COLUMNS.map(([label]) => <th key={label} scope="col" className="text-right font-normal">{label}</th>)}
            {compared ? <th scope="col" className="text-right font-normal">Success rate</th> : null}
          </tr>
        </thead>
        <tbody>
          {rows.map(([label, r]) => (
            <tr key={label}>
              <th scope="row" className="text-left font-normal text-muted-foreground">{label}</th>
              {COLUMNS.map(([name, key]) => <td key={name} className="text-right">{r[key]}</td>)}
              {compared ? <td className="text-right">{`${String(Math.round((100 * r.succeeded) / r.runs))}%`}</td> : null}
            </tr>
          ))}
        </tbody>
      </table>
      {compared ? null : <p className="text-xs text-muted-foreground">{note}</p>}
    </div>
  );
}

export interface ProposalDiffCardProps {
  readonly view: ProposalView;
  readonly busy: boolean;
  /** Why the last action on this proposal was refused. */
  readonly error: string | null;
  /** `edited` is the user's own value, written in place of the proposed one. */
  readonly onAccept: (edited: string | null) => void;
  readonly onRefuse: () => void;
  readonly onUndo: () => void;
}

/** One proposal: its diff, reason and runs; Accept is the one visible action until it is settled. */
export function ProposalDiffCard(props: ProposalDiffCardProps): ReactElement {
  const { view: { proposal: p, impact }, busy, error, onAccept, onRefuse, onUndo } = props;
  const [edit, setEdit] = useState<string | null>(null);
  const [words, ids] = targetWords(p.target);
  const settled = p.status === 'pending' ? null : SETTLED[p.status];
  const id = p.proposal_id;
  return (
    <Card testId={`proposal-${id}`} className="gap-2 p-4">
      <div className="flex items-center gap-2">
        <span className="text-sm font-medium">{words}</span>
        <span className="min-w-0 truncate font-mono text-xs text-muted-foreground">{ids}</span>
        {settled === null ? null : <Badge tone={settled[1]} testId={`proposal-status-${id}`}>{settled[0]}</Badge>}
        <div className="ml-auto flex items-center gap-1">
          {p.status === 'pending' && edit === null ? (
            <>
              <Button variant="secondary" size="sm" disabled={busy} testId={`proposal-accept-${id}`} onClick={(): void => { onAccept(null); }}>Accept</Button>
              <ActionMenu ariaLabel="More actions for this proposal" testId={`proposal-menu-${id}`}>
                <DropdownMenuItem disabled={busy} testId={`proposal-edit-${id}`} onSelect={(): void => { setEdit(p.proposed); }}>Edit</DropdownMenuItem>
                <DropdownMenuItem disabled={busy} testId={`proposal-refuse-${id}`} onSelect={onRefuse}>Refuse</DropdownMenuItem>
              </ActionMenu>
            </>
          ) : null}
          {p.status === 'accepted' || p.status === 'accepted_after_edit'
            ? <Button variant="secondary" size="sm" disabled={busy} testId={`proposal-undo-${id}`} onClick={onUndo}>Undo</Button> : null}
        </div>
      </div>
      <pre className="max-h-64 overflow-auto rounded-md bg-muted/50 p-2 text-xs" data-testid={`proposal-diff-${id}`}>
        {p.diff.split('\n').map((line, i) => <div key={i} className={lineTone(line)}>{line === '' ? ' ' : line}</div>)}
      </pre>
      {edit === null || p.status !== 'pending' ? null : (
        <div className="space-y-2">
          <Textarea ariaLabel="Your value" rows={Math.min(8, edit.split('\n').length + 1)} value={edit} testId={`proposal-edit-value-${id}`}
            onChange={(e): void => { setEdit(e.target.value); }} />
          <div className="flex justify-end gap-2">
            <Button variant="ghost" size="sm" onClick={(): void => { setEdit(null); }}>Cancel</Button>
            <Button variant="secondary" size="sm" disabled={busy || edit.trim() === ''} testId={`proposal-accept-edit-${id}`}
              onClick={(): void => { onAccept(edit); }}>Accept your value</Button>
          </div>
        </div>
      )}
      <p className="text-sm">{p.reason}</p>
      <Evidence evidence={p.evidence} />
      {error === null ? null : <p role="alert" className="text-xs text-status-error" data-testid={`proposal-error-${id}`}>{error}</p>}
      {impact == null ? null : <ImpactTable impact={impact} />}
    </Card>
  );
}
