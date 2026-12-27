import { useState } from 'react';
import type { ReactElement } from 'react';
import type { ImpactRecord, ProposalEvidence, ProposalImpact, ProposalStatus, ProposalTarget, ProposalView } from '@prometheon/contracts';
import { ActionMenu, Badge, Button, Card, DropdownMenuItem, Textarea, formatNumber, useI18n } from '@prometheon/ui';
import type { BadgeTone, MessageKey } from '@prometheon/ui';

/** What a proposal changes, as a catalog key, and the ids that name it. */
export function targetWords(t: ProposalTarget): readonly [MessageKey, string] {
  switch (t.kind) {
    case 'agent_system_prompt': return ['promptLab.target.system', t.agent_id];
    case 'agent_main_prompt': return ['promptLab.target.task', t.agent_id];
    case 'agent_model': return ['promptLab.target.model', t.agent_id];
    case 'agent_effort': return ['promptLab.target.effort', t.agent_id];
    case 'flow_node_task': return ['promptLab.target.step', `${t.flow_id} / ${t.node_id}`];
    case 'talk_line': return ['promptLab.target.talkLine', `${t.flow_id} / ${t.talk_line_id}`];
    case 'limit': {
      const l = t.limit;
      switch (l.kind) {
        case 'agent_timeout_secs': return ['promptLab.target.timeout', l.agent_id];
        case 'agent_max_turns': return ['promptLab.target.maxTurns', l.agent_id];
        case 'agent_max_consults': return ['promptLab.target.maxConsults', l.agent_id];
        case 'loop_max_iterations': return ['promptLab.target.maxRounds', `${l.flow_id} / ${l.node_id}`];
        case 'talk_line_max_messages': return ['promptLab.target.maxMessages', `${l.flow_id} / ${l.talk_line_id}`];
        default: return l satisfies never;
      }
    }
    default: return t satisfies never;
  }
}

const SETTLED: Readonly<Record<Exclude<ProposalStatus, 'pending'>, readonly [MessageKey, BadgeTone]>> = {
  accepted: ['promptLab.settled.accepted', 'success'], accepted_after_edit: ['promptLab.settled.acceptedAfterEdit', 'success'],
  refused: ['promptLab.settled.refused', 'neutral'], undone: ['promptLab.settled.undone', 'neutral'],
};
const lineTone = (line: string): string =>
  line.startsWith('@@') ? 'text-muted-foreground' : line.startsWith('+') ? 'text-status-success' : line.startsWith('-') ? 'text-status-error' : '';

function Evidence(props: { readonly evidence: ProposalEvidence }): ReactElement {
  const e = props.evidence;
  const { t } = useI18n();
  const [words, ids]: readonly [MessageKey, string] = e.kind === 'experiment' ? ['promptLab.evidence.experiment', e.experiment_id]
    : e.run_ids.length === 0 ? ['promptLab.evidence.session', e.session_id] : [e.run_ids.length === 1 ? 'promptLab.evidence.run' : 'promptLab.evidence.runs', e.run_ids.join(', ')];
  return <p className="text-xs text-muted-foreground" data-testid="proposal-evidence">{t(words)} <span className="font-mono">{ids}</span></p>;
}

const COLUMNS: readonly (readonly [MessageKey, keyof ImpactRecord])[] = [
  ['promptLab.impact.runs', 'runs'], ['promptLab.impact.succeeded', 'succeeded'], ['promptLab.impact.refused', 'outputs_refused'],
  ['promptLab.impact.stuck', 'stuck'], ['promptLab.impact.fallback', 'fallback_moves'],
];

/** The record before and after the acceptance as separate counts; a rate only with enough of the setting's own runs on both sides. */
function ImpactTable(props: { readonly impact: ProposalImpact }): ReactElement {
  const { before, after, min_runs_threshold: min, runs_around: around = false } = props.impact;
  const compared = !around && before.runs >= min && after.runs >= min;
  const { locale, t } = useI18n();
  const note = around ? t('promptLab.impact.around') : t('promptLab.impact.under', { n: formatNumber(min, locale) });
  const rows: readonly (readonly [string, ImpactRecord])[] = [[t('promptLab.impact.before'), before], [t('promptLab.impact.after'), after]];
  return (
    <div className="space-y-1">
      <table className="w-full text-xs tabular-nums" data-testid="proposal-impact">
        <thead className="text-muted-foreground">
          <tr>
            <th />
            {COLUMNS.map(([label]) => <th key={label} scope="col" className="text-right font-normal">{t(label)}</th>)}
            {compared ? <th scope="col" className="text-right font-normal">{t('promptLab.impact.rate')}</th> : null}
          </tr>
        </thead>
        <tbody>
          {rows.map(([label, r]) => (
            <tr key={label}>
              <th scope="row" className="text-left font-normal text-muted-foreground">{label}</th>
              {COLUMNS.map(([name, key]) => <td key={name} className="text-right">{formatNumber(r[key], locale)}</td>)}
              {compared ? <td className="text-right">{formatNumber(r.succeeded / r.runs, locale, { style: 'percent', maximumFractionDigits: 0 })}</td> : null}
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
  const { t } = useI18n();
  const [words, ids] = targetWords(p.target);
  const settled = p.status === 'pending' ? null : SETTLED[p.status];
  const id = p.proposal_id;
  return (
    <Card testId={`proposal-${id}`} className="gap-2 p-4">
      <div className="flex items-center gap-2">
        <span className="text-sm font-medium">{t(words)}</span>
        <span className="min-w-0 truncate font-mono text-xs text-muted-foreground">{ids}</span>
        {settled === null ? null : <Badge tone={settled[1]} testId={`proposal-status-${id}`}>{t(settled[0])}</Badge>}
        <div className="ml-auto flex items-center gap-1">
          {p.status === 'pending' && edit === null ? (
            <>
              <Button variant="secondary" size="sm" disabled={busy} testId={`proposal-accept-${id}`} onClick={(): void => { onAccept(null); }}>{t('promptLab.accept')}</Button>
              <ActionMenu ariaLabel={t('promptLab.proposalActions')} testId={`proposal-menu-${id}`}>
                <DropdownMenuItem disabled={busy} testId={`proposal-edit-${id}`} onSelect={(): void => { setEdit(p.proposed); }}>{t('promptLab.edit')}</DropdownMenuItem>
                <DropdownMenuItem disabled={busy} testId={`proposal-refuse-${id}`} onSelect={onRefuse}>{t('promptLab.refuse')}</DropdownMenuItem>
              </ActionMenu>
            </>
          ) : null}
          {p.status === 'accepted' || p.status === 'accepted_after_edit'
            ? <Button variant="secondary" size="sm" disabled={busy} testId={`proposal-undo-${id}`} onClick={onUndo}>{t('promptLab.undo')}</Button> : null}
        </div>
      </div>
      <pre className="max-h-64 overflow-auto rounded-md bg-muted/50 p-2 text-xs" data-testid={`proposal-diff-${id}`}>
        {p.diff.split('\n').map((line, i) => <div key={i} className={lineTone(line)}>{line === '' ? ' ' : line}</div>)}
      </pre>
      {edit === null || p.status !== 'pending' ? null : (
        <div className="space-y-2">
          <Textarea ariaLabel={t('promptLab.yourValue')} rows={Math.min(8, edit.split('\n').length + 1)} value={edit} testId={`proposal-edit-value-${id}`}
            onChange={(e): void => { setEdit(e.target.value); }} />
          <div className="flex justify-end gap-2">
            <Button variant="ghost" size="sm" onClick={(): void => { setEdit(null); }}>{t('ui.common.cancel')}</Button>
            <Button variant="secondary" size="sm" disabled={busy || edit.trim() === ''} testId={`proposal-accept-edit-${id}`}
              onClick={(): void => { onAccept(edit); }}>{t('promptLab.acceptYours')}</Button>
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
