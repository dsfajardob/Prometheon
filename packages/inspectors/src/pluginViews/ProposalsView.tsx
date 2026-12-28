import { useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import { readPluginHostRefusal } from '@prometheon/contracts';
import type {
  PluginDefinitionTarget,
  PluginHostProposalsApi,
  PluginImpactRecord,
  PluginProposalEvidence,
  PluginProposalImpact,
  PluginProposalStatus,
  PluginProposalView,
  PluginViewData,
} from '@prometheon/contracts';
import {
  ActionMenu,
  Alert,
  AlertDescription,
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Badge,
  Button,
  Card,
  DropdownMenuItem,
  Protected,
  Textarea,
  formatNumber,
  part,
  useI18n,
} from '@prometheon/ui';
import type { BadgeTone, MessageKey } from '@prometheon/ui';
import { usePluginViewActions } from './viewParts';

type ProposalsData = Extract<PluginViewData, { kind: 'proposals' }>;

function targetWords(target: PluginDefinitionTarget): readonly [MessageKey, string] {
  switch (target.kind) {
    case 'agent_system_prompt': return ['pluginHost.proposals.target.agentSystemPrompt', target.agent_id];
    case 'agent_main_prompt': return ['pluginHost.proposals.target.agentMainPrompt', target.agent_id];
    case 'agent_model': return ['pluginHost.proposals.target.agentModel', target.agent_id];
    case 'agent_effort': return ['pluginHost.proposals.target.agentEffort', target.agent_id];
    case 'flow_node_task': return ['pluginHost.proposals.target.flowNodeTask', `${target.flow_id} / ${target.node_id}`];
    case 'talk_line': return ['pluginHost.proposals.target.talkLine', `${target.flow_id} / ${target.talk_line_id}`];
    case 'limit': {
      const l = target.limit;
      switch (l.kind) {
        case 'agent_timeout_secs': return ['pluginHost.proposals.target.agentTimeoutSecs', l.agent_id];
        case 'agent_max_turns': return ['pluginHost.proposals.target.agentMaxTurns', l.agent_id];
        case 'agent_max_consults': return ['pluginHost.proposals.target.agentMaxConsults', l.agent_id];
        case 'loop_max_iterations': return ['pluginHost.proposals.target.loopMaxIterations', `${l.flow_id} / ${l.node_id}`];
        case 'talk_line_max_messages': return ['pluginHost.proposals.target.talkLineMaxMessages', `${l.flow_id} / ${l.talk_line_id}`];
        default: return l satisfies never;
      }
    }
    default: return target satisfies never;
  }
}

const STATUS_META: Readonly<Record<PluginProposalStatus, readonly [MessageKey, BadgeTone]>> = {
  pending: ['pluginHost.proposals.status.pending', 'warning'],
  accepted: ['pluginHost.proposals.status.accepted', 'success'],
  accepted_after_edit: ['pluginHost.proposals.status.acceptedAfterEdit', 'success'],
  refused: ['pluginHost.proposals.status.refused', 'neutral'],
  undone: ['pluginHost.proposals.status.undone', 'neutral'],
};

const diffLineClass = (line: string): string =>
  line.startsWith('@@') ? 'text-muted-foreground'
    : line.startsWith('+') ? 'text-status-success'
      : line.startsWith('-') ? 'text-status-error'
        : 'text-foreground';

const IMPACT_COLS: readonly (readonly [MessageKey, keyof PluginImpactRecord])[] = [
  ['pluginHost.proposals.impact.runs', 'runs'],
  ['pluginHost.proposals.impact.succeeded', 'succeeded'],
  ['pluginHost.proposals.impact.refused', 'outputs_refused'],
  ['pluginHost.proposals.impact.stuck', 'stuck'],
  ['pluginHost.proposals.impact.fallback', 'fallback_moves'],
];

function ImpactTable(props: { readonly impact: PluginProposalImpact; readonly proposalId: string }): ReactElement {
  const { before, after, min_runs_threshold: min, runs_around: around = false } = props.impact;
  const { locale, t } = useI18n();
  const compared = !around && before.runs >= min && after.runs >= min;
  const rows: readonly (readonly [string, PluginImpactRecord])[] = [
    [t('pluginHost.proposals.impact.before'), before],
    [t('pluginHost.proposals.impact.after'), after],
  ];
  return (
    <div className="space-y-1">
      <table className="w-full text-xs tabular-nums" data-testid={`plugin-proposal-impact-${props.proposalId}`}>
        <thead className="text-muted-foreground">
          <tr>
            <th />
            {IMPACT_COLS.map(([key]) => <th key={key} scope="col" className="text-right font-normal">{t(key)}</th>)}
            {compared ? <th scope="col" className="text-right font-normal">{t('pluginHost.proposals.impact.rate')}</th> : null}
          </tr>
        </thead>
        <tbody>
          {rows.map(([label, record]) => (
            <tr key={label}>
              <th scope="row" className="text-left font-normal text-muted-foreground">{label}</th>
              {IMPACT_COLS.map(([key, col]) => <td key={key} className="text-right">{formatNumber(record[col], locale)}</td>)}
              {compared ? (
                <td className="text-right">
                  {formatNumber(record.succeeded / record.runs, locale, { style: 'percent', maximumFractionDigits: 0 })}
                </td>
              ) : null}
            </tr>
          ))}
        </tbody>
      </table>
      {compared ? null : (
        <p className="text-xs text-muted-foreground">
          {around ? t('pluginHost.proposals.impact.around') : t('pluginHost.proposals.impact.underMin', { n: formatNumber(min, locale) })}
        </p>
      )}
    </div>
  );
}

function EvidenceBlock(props: { readonly evidence: PluginProposalEvidence; readonly proposalId: string }): ReactElement | null {
  const { evidence, proposalId } = props;
  const { t } = useI18n();
  const lines: string[] = [];
  if (evidence.session_id != null) lines.push(t('pluginHost.proposals.evidenceSession', { id: evidence.session_id }));
  if ((evidence.run_ids ?? []).length > 0) lines.push(t('pluginHost.proposals.evidenceRuns', { ids: (evidence.run_ids ?? []).join(', ') }));
  if (evidence.note != null && evidence.note.length > 0) lines.push(t('pluginHost.proposals.evidenceNote', { note: evidence.note }));
  if (lines.length === 0) return null;
  return (
    <div className="space-y-0.5 text-xs text-muted-foreground" data-testid={`plugin-proposal-evidence-${proposalId}`}>
      {lines.map((line, i) => <p key={i}>{line}</p>)}
    </div>
  );
}

export interface ProposalCardProps {
  readonly view: PluginProposalView;
  readonly api: Pick<PluginHostProposalsApi, 'acceptProposal' | 'refuseProposal' | 'undoProposal'>;
  readonly onUpdated?: ((next: PluginProposalView) => void) | undefined;
}

/**
 * The host's own card for one plugin proposal (D-093, `docs/PLUGINS.md` §7.6).
 * Locked trust surface: host-computed diff and host-worded accept, edit, refuse and undo buttons.
 */
export function ProposalCard(props: ProposalCardProps): ReactElement {
  const { api, onUpdated } = props;
  const { t } = useI18n();
  const [override, setOverride] = useState<{ readonly forProp: PluginProposalView; readonly value: PluginProposalView } | null>(null);
  const [editing, setEditing] = useState<string | null>(null);
  const [refusing, setRefusing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const busyRef = useRef(false);
  const view = override?.forProp === props.view ? override.value : props.view;

  const { proposal: p, impact } = view;
  const id = p.proposal_id;
  const [targetKey, targetIds] = targetWords(p.target);
  const [statusKey, statusTone] = STATUS_META[p.status];

  const runMove = async (
    work: () => Promise<PluginProposalView>,
    targetChangedKey: MessageKey,
    onOk?: () => void,
  ): Promise<void> => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setError(null);
    try {
      const next = await work();
      setOverride({ forProp: props.view, value: next });
      onOk?.();
      onUpdated?.(next);
    } catch (err: unknown) {
      const refusal = readPluginHostRefusal(err);
      if (refusal?.code === 'target_changed') {
        setError(t(targetChangedKey));
      } else if (refusal?.code === 'secret_found') {
        setError(t('pluginHost.proposals.secretFound', { pattern: refusal.pattern_id }));
      } else {
        setError(err instanceof Error ? err.message : String(err));
      }
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  };

  return (
    <Card testId={`plugin-proposal-${id}`} className="gap-2 p-4">
      <Protected level="locked">
        <div className="space-y-2.5">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-sm font-medium text-foreground">{t(targetKey)}</span>
          <span className="min-w-0 truncate font-mono text-xs text-muted-foreground">{targetIds}</span>
          <Badge tone={statusTone} testId={`plugin-proposal-status-${id}`}>{t(statusKey)}</Badge>
          <div className="ml-auto flex items-center gap-1">
            {p.status === 'pending' && editing === null ? (
              <>
                <Button
                  variant="primary"
                  size="sm"
                  disabled={busy}
                  testId={`plugin-proposal-accept-${id}`}
                  onClick={(): void => {
                    void runMove(() => api.acceptProposal(id, null), 'pluginHost.proposals.changedSinceProposed');
                  }}
                >
                  {t('pluginHost.proposals.accept')}
                </Button>
                <ActionMenu ariaLabel={t('pluginHost.proposals.actions')} testId={`plugin-proposal-menu-${id}`}>
                  <DropdownMenuItem
                    disabled={busy}
                    testId={`plugin-proposal-edit-${id}`}
                    onSelect={(): void => { setEditing(p.proposed); setError(null); }}
                  >
                    {t('pluginHost.proposals.edit')}
                  </DropdownMenuItem>
                  <DropdownMenuItem
                    destructive
                    disabled={busy}
                    testId={`plugin-proposal-refuse-${id}`}
                    onSelect={(): void => { setRefusing(true); }}
                  >
                    {t('pluginHost.proposals.refuse')}
                  </DropdownMenuItem>
                </ActionMenu>
              </>
            ) : null}
            {p.status === 'accepted' || p.status === 'accepted_after_edit' ? (
              <Button
                variant="secondary"
                size="sm"
                disabled={busy}
                testId={`plugin-proposal-undo-${id}`}
                onClick={(): void => {
                  void runMove(() => api.undoProposal(id), 'pluginHost.proposals.changedSinceAccepted');
                }}
              >
                {t('pluginHost.proposals.undo')}
              </Button>
            ) : null}
          </div>
        </div>

        {p.app_wide === true ? (
          <Alert variant="warning" testId={`plugin-proposal-app-wide-${id}`}>
            <AlertDescription>{t('pluginHost.proposals.appWide')}</AlertDescription>
          </Alert>
        ) : null}

        <pre
          {...part('code')}
          className="max-h-64 overflow-auto rounded-md bg-muted/50 p-2 font-mono text-xs"
          data-testid={`plugin-proposal-diff-${id}`}
        >
          {p.diff.split('\n').map((line, i) => (
            <div key={i} className={diffLineClass(line)}>{line === '' ? ' ' : line}</div>
          ))}
        </pre>

        {editing !== null && p.status === 'pending' ? (
          <div className="space-y-2" data-testid={`plugin-proposal-editor-${id}`}>
            <Textarea
              ariaLabel={t('pluginHost.proposals.editLabel')}
              rows={Math.min(10, Math.max(3, editing.split('\n').length + 1))}
              value={editing}
              testId={`plugin-proposal-edit-input-${id}`}
              onChange={(e): void => { setEditing(e.currentTarget.value); }}
            />
            <div className="flex justify-end gap-2">
              <Button variant="ghost" size="sm" disabled={busy} onClick={(): void => { setEditing(null); }}>
                {t('ui.common.cancel')}
              </Button>
              <Button
                variant="primary"
                size="sm"
                disabled={busy || editing.trim() === ''}
                testId={`plugin-proposal-accept-edited-${id}`}
                onClick={(): void => {
                  void runMove(
                    () => api.acceptProposal(id, editing),
                    'pluginHost.proposals.changedSinceProposed',
                    () => { setEditing(null); },
                  );
                }}
              >
                {t('pluginHost.proposals.acceptEdited')}
              </Button>
            </div>
          </div>
        ) : null}

        <p className="text-sm text-foreground">{p.reason}</p>
        {p.author_agent_id != null ? (
          <p className="text-xs text-muted-foreground">{t('pluginHost.proposals.authorAgent', { agent: p.author_agent_id })}</p>
        ) : null}
        {p.evidence != null ? <EvidenceBlock evidence={p.evidence} proposalId={id} /> : null}
        {error !== null ? (
          <p role="alert" className="text-xs text-status-error" data-testid={`plugin-proposal-error-${id}`}>{error}</p>
        ) : null}
        {impact != null ? <ImpactTable impact={impact} proposalId={id} /> : null}

        <AlertDialog open={refusing} onOpenChange={(open): void => { if (!open) setRefusing(false); }}>
          <AlertDialogContent testId={`plugin-proposal-refuse-dialog-${id}`}>
            <AlertDialogHeader>
              <AlertDialogTitle>{t('pluginHost.proposals.refuseTitle')}</AlertDialogTitle>
              <AlertDialogDescription>{t('pluginHost.proposals.refuseBody')}</AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <Button variant="ghost" size="sm" autoFocus onClick={(): void => { setRefusing(false); }}>
                {t('ui.common.cancel')}
              </Button>
              <Button
                variant="danger"
                size="sm"
                disabled={busy}
                testId={`plugin-proposal-refuse-confirm-${id}`}
                onClick={(): void => {
                  setRefusing(false);
                  void runMove(() => api.refuseProposal(id), 'pluginHost.proposals.changedSinceProposed');
                }}
              >
                {t('pluginHost.proposals.refuse')}
              </Button>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
        </div>
      </Protected>
    </Card>
  );
}

/** The declared `proposals` view: drawn by the host from its own proposal records (`docs/PLUGINS.md` §7.6, §8.2). */
export function ProposalsView(props: { readonly data: ProposalsData; readonly place: string }): ReactElement {
  const { data } = props;
  const ctx = usePluginViewActions();
  const proposalsApi = ctx?.proposals;
  const { t } = useI18n();
  const group = data.group ?? null;
  const statuses = data.statuses ?? null;
  const statusesKey = statuses === null ? '' : statuses.join(',');
  // `GET .../proposals?status=` takes at most one state; multiple states are filtered here.
  const singleStatus = statuses !== null && statuses.length === 1 ? (statuses[0] ?? null) : null;

  const [state, setState] = useState<{
    readonly api: unknown;
    readonly group: string | null;
    readonly statusesKey: string;
    readonly proposals: readonly PluginProposalView[] | null;
    readonly error: string | null;
  } | null>(null);

  useEffect(() => {
    if (proposalsApi === undefined) return undefined;
    let live = true;
    proposalsApi.listProposals({ group, status: singleStatus }).then(
      (proposals) => { if (live) setState({ api: proposalsApi, group, statusesKey, proposals, error: null }); },
      (err: unknown) => {
        if (live) setState({ api: proposalsApi, group, statusesKey, proposals: null, error: err instanceof Error ? err.message : String(err) });
      },
    );
    return (): void => { live = false; };
  }, [proposalsApi, group, singleStatus, statusesKey]);

  if (proposalsApi === undefined) {
    return <p className="text-sm text-muted-foreground" data-testid="plugin-view-proposals">{t('pluginHost.proposals.unavailable')}</p>;
  }
  const current = state !== null && state.api === proposalsApi && state.group === group && state.statusesKey === statusesKey ? state : null;
  if (current === null) {
    return <p className="text-sm text-muted-foreground" data-testid="plugin-view-proposals">{t('ui.common.loading')}</p>;
  }
  if (current.error !== null) {
    return <p role="alert" className="text-sm text-status-error" data-testid="plugin-view-proposals">{current.error}</p>;
  }
  const all = current.proposals ?? [];
  const shown = statuses !== null && statuses.length > 0
    ? all.filter((v) => statuses.includes(v.proposal.status))
    : all;
  if (shown.length === 0) {
    return <p className="text-sm text-muted-foreground" data-testid="plugin-view-proposals">{data.empty_text ?? t('pluginHost.proposals.empty')}</p>;
  }

  const replaceProposal = (next: PluginProposalView): void => {
    setState((prev) => (prev === null || prev.proposals === null ? prev : {
      ...prev,
      proposals: prev.proposals.map((p) => (p.proposal.proposal_id === next.proposal.proposal_id ? next : p)),
    }));
  };

  return (
    <div className="space-y-3" data-testid="plugin-view-proposals">
      {shown.map((view) => (
        <ProposalCard key={view.proposal.proposal_id} view={view} api={proposalsApi} onUpdated={replaceProposal} />
      ))}
    </div>
  );
}
