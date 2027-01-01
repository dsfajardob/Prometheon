import { useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type { TalkDirection } from '@prometheon/contracts';
import {
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  FieldErrorText,
  Icon,
  NativeSelect,
  ToggleGroup,
  ToggleGroupItem,
  part,
  useI18n,
} from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { checkLinkAdd, checkTalkAdd } from './stepRelations';
import type { ShownHandoffMode, StepLinkRow, StepRelations, StepTalkRow, StepWorld, StepWorldNode } from './stepRelations';

/** How the place that shows the step changes it; each answers null once done, else why not in words. */
export interface StepRelationEditor {
  readonly addLink: (from: string, to: string) => Promise<string | null>;
  readonly removeLink: (row: StepLinkRow) => Promise<string | null>;
  /** Only for a handoff that hands over a brief or the whole output; others keep their way. */
  readonly setWhole: (row: StepLinkRow, whole: boolean) => Promise<string | null>;
  readonly addTalk: (a: string, b: string) => Promise<string | null>;
  readonly removeTalk: (row: StepTalkRow) => Promise<string | null>;
  /** A line written as a name on the agent may not be removable here (a session). */
  readonly canRemoveTalk: (row: StepTalkRow) => boolean;
}

export interface StepRelationsSectionProps {
  readonly world: StepWorld;
  readonly relations: StepRelations;
  /** Null: read-only (a step that started, or nothing can change it). */
  readonly editor: StepRelationEditor | null;
  /** In a session, the steps that started: no new handoff goes to them. */
  readonly startedStepIds?: ReadonlySet<string> | undefined;
  /** The name of what the session was given, for a handoff from the start. */
  readonly entryLabel: string;
  /** Why nothing here changes, said in the editor when `editor` is null. */
  readonly readOnlyReason?: string | undefined;
  readonly testId: string;
}

const MODE_KEYS: Readonly<Record<ShownHandoffMode, MessageKey>> = {
  brief: 'stepRelations.mode.brief',
  pass_through: 'stepRelations.mode.whole',
  summary: 'stepRelations.mode.summary',
  workspace_only: 'stepRelations.mode.workspace_only',
};

/** What a pill adds after the step's name; a brief, the usual, adds nothing. */
const PILL_KEYS: Readonly<Record<ShownHandoffMode, MessageKey | null>> = {
  brief: null,
  pass_through: 'stepRelations.whole',
  summary: 'stepRelations.summary',
  workspace_only: 'stepRelations.workspaceOnly',
};

const TALK_KEYS: Readonly<Record<TalkDirection, MessageKey>> = {
  two_way: 'stepRelations.talk.two_way',
  one_way: 'stepRelations.talk.one_way',
  reverse: 'stepRelations.talk.reverse',
};

function otherName(row: StepLinkRow, side: 'in' | 'out', entryLabel: string): string {
  const node = side === 'in' ? row.from : row.to;
  if (row.otherStep !== null) return row.otherStep.title;
  return node.isStart ? entryLabel : node.label;
}

function Pill(props: { readonly children: ReactNode; readonly testId?: string | undefined; readonly tone?: 'neutral' | 'accent' }): ReactElement {
  const accent = props.tone === 'accent';
  return (
    <span
      {...part('chip', { tone: accent ? 'accent' : 'neutral' })}
      {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
      className={`inline-flex max-w-full items-center gap-1 truncate rounded-sm px-1.5 py-0.5 text-2xs ${accent ? 'bg-status-accent/14 text-status-accent' : 'bg-secondary text-secondary-foreground'}`}
    >
      {props.children}
    </span>
  );
}

/**
 * A step's relationships at a glance: the steps it takes from (and how: a brief or the whole
 * output), the steps it feeds, and the talk lines between its agents; Expand opens the editor of
 * its neighbourhood.
 */
export function StepRelationsSection(props: StepRelationsSectionProps): ReactElement {
  const { relations, entryLabel, testId } = props;
  const { t } = useI18n();
  const [open, setOpen] = useState<boolean>(false);
  const none = <span className="text-2xs text-muted-foreground">{t('stepRelations.none')}</span>;
  const linkPills = (rows: readonly StepLinkRow[], side: 'in' | 'out'): ReactNode => {
    if (rows.length === 0) return none;
    // One pill per step, with each way its handoffs hand over other than a brief.
    const seen = new Map<string, Set<ShownHandoffMode>>();
    for (const row of rows) {
      const name = otherName(row, side, entryLabel);
      seen.set(name, (seen.get(name) ?? new Set<ShownHandoffMode>()).add(row.mode));
    }
    return [...seen].map(([name, modes]) => {
      const ways = [...modes].flatMap((m) => { const key = PILL_KEYS[m]; return key === null ? [] : [t(key)]; });
      return <Pill key={name}>{[name, ...ways].join(' · ')}</Pill>;
    });
  };
  const row = (label: MessageKey, content: ReactNode, id: string): ReactElement => (
    <div className="flex min-w-0 items-baseline gap-2">
      <dt className="w-20 shrink-0 text-2xs text-muted-foreground">{t(label)}</dt>
      <dd data-testid={`${testId}-${id}`} className="flex min-w-0 flex-wrap gap-1">{content}</dd>
    </div>
  );
  return (
    <section data-testid={testId} className="space-y-1.5">
      <div className="flex items-center justify-between gap-2">
        <h4 className="text-xs font-medium text-muted-foreground">{t('stepRelations.title')}</h4>
        <Button variant="ghost" size="xs" testId={`${testId}-expand`} onClick={(): void => { setOpen(true); }}>
          <Icon name="maximize-2" className="size-3" aria-hidden="true" />
          {t('stepRelations.expand')}
        </Button>
      </div>
      <dl className="space-y-1">
        {row('stepRelations.takesFrom', linkPills(relations.incoming, 'in'), 'takes')}
        {row('stepRelations.feeds', linkPills(relations.outgoing, 'out'), 'feeds')}
        {row('stepRelations.talkLines', relations.talks.length === 0 ? none : relations.talks.map((talk) => (
          <Pill key={talk.id} tone="accent">{t(TALK_KEYS[talk.direction], { a: talk.a.label, b: talk.b.label })}</Pill>
        )), 'talk')}
      </dl>
      {open ? <StepNeighbourhoodDialog {...props} onClose={(): void => { setOpen(false); }} /> : null}
    </section>
  );
}

interface DialogProps extends StepRelationsSectionProps {
  readonly onClose: () => void;
}

const nodeOption = (node: StepWorldNode, world: StepWorld, entryLabel: string): { readonly value: string; readonly label: string } => {
  const step = world.steps.find((s) => node.stepIds.includes(s.id));
  const name = node.isStart ? entryLabel : node.label;
  return { value: node.id, label: step === undefined ? name : `${name} · ${step.title}` };
};

/** The near-full-screen editor of a step's neighbourhood: what feeds it, who talks inside it, what it feeds. */
function StepNeighbourhoodDialog(props: DialogProps): ReactElement {
  const { world, relations, editor, startedStepIds, entryLabel, readOnlyReason, testId, onClose } = props;
  const { t } = useI18n();
  const [refusal, setRefusal] = useState<string | null>(null);
  const [busy, setBusy] = useState<boolean>(false);
  const members = relations.members.filter((m) => m.takesHandoff);
  const agents = relations.members.filter((m) => m.isAgent);
  const onlyMember = members.length === 1 ? (members[0]?.id ?? '') : '';
  const [inFrom, setInFrom] = useState<string>('');
  const [inTo, setInTo] = useState<string>(onlyMember);
  const [outFrom, setOutFrom] = useState<string>(onlyMember);
  const [outTo, setOutTo] = useState<string>('');
  const [talkA, setTalkA] = useState<string>('');
  const [talkB, setTalkB] = useState<string>('');
  const dialogId = `${testId}-dialog`;

  const run = (job: () => Promise<string | null>): void => {
    setBusy(true);
    setRefusal(null);
    void job().then((why) => {
      setBusy(false);
      setRefusal(why);
    });
  };
  const addLink = (from: string, to: string, reset: () => void): void => {
    if (editor === null) return;
    const why = checkLinkAdd(relations, world, from, to, startedStepIds);
    if (why !== null) { setRefusal(t(`stepRelations.refused.${why}`)); return; }
    run(async () => {
      const answer = await editor.addLink(from, to);
      if (answer === null) reset();
      return answer;
    });
  };
  const addTalk = (): void => {
    if (editor === null) return;
    const why = checkTalkAdd(relations, talkA, talkB);
    if (why !== null) { setRefusal(t(why === 'duplicate' ? 'stepRelations.refused.talk_duplicate' : 'stepRelations.refused.not_two_agents')); return; }
    run(async () => {
      const answer = await editor.addTalk(talkA, talkB);
      if (answer === null) { setTalkA(''); setTalkB(''); }
      return answer;
    });
  };

  const choose = { value: '', label: t('stepRelations.choose') };
  const memberOptions = [choose, ...members.map((m) => nodeOption(m, world, entryLabel))];
  const linkList = (rows: readonly StepLinkRow[], side: 'in' | 'out'): ReactElement => (
    rows.length === 0 ? <p className="text-2xs text-muted-foreground">{t('stepRelations.nothingYet')}</p> : (
      <ul className="space-y-1.5">
        {rows.map((row) => {
          const far = side === 'in' ? row.from : row.to;
          const name = far.isStart ? entryLabel : `${far.label} · ${otherName(row, side, entryLabel)}`;
          const inside = side === 'in' ? row.to.label : row.from.label;
          return (
            <li key={row.id} {...part('row')} data-testid={`${testId}-link-${row.id}`} className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-muted/50 px-2.5 py-1.5">
              <span className="min-w-0 text-xs">
                <span className="font-medium text-foreground">{name}</span>
                <span className="text-muted-foreground">{side === 'in' ? ` → ${inside}` : ` ← ${inside}`}</span>
              </span>
              {editor === null ? (
                <span className="text-2xs text-muted-foreground" data-testid={`${testId}-mode-${row.id}`}>{t(MODE_KEYS[row.mode])}</span>
              ) : (
                <span className="flex items-center gap-1">
                  {row.mode === 'brief' || row.mode === 'pass_through' ? (
                    <ToggleGroup
                      size="xs"
                      value={row.mode === 'pass_through' ? 'whole' : 'brief'}
                      ariaLabel={t('stepRelations.handoffMode', { name })}
                      testId={`${testId}-mode-${row.id}`}
                      onValueChange={(next): void => { if (!busy) run(() => editor.setWhole(row, next === 'whole')); }}
                    >
                      <ToggleGroupItem value="brief" disabled={busy}>{t('stepRelations.mode.brief')}</ToggleGroupItem>
                      <ToggleGroupItem value="whole" disabled={busy}>{t('stepRelations.mode.whole')}</ToggleGroupItem>
                    </ToggleGroup>
                  ) : (
                    // A handoff that hands over a summary or only the workspace keeps its way: changing it is the flow's.
                    <span className="text-2xs text-muted-foreground" data-testid={`${testId}-mode-${row.id}`}>{t(MODE_KEYS[row.mode])}</span>
                  )}
                  <Button variant="ghost" size="icon-sm" ariaLabel={t('stepRelations.remove', { name })} testId={`${testId}-remove-${row.id}`} disabled={busy} onClick={(): void => { run(() => editor.removeLink(row)); }}>
                    <Icon name="x" className="size-3.5" aria-hidden="true" />
                  </Button>
                </span>
              )}
            </li>
          );
        })}
      </ul>
    )
  );

  return (
    <Dialog open onOpenChange={(next): void => { if (!next) onClose(); }}>
      <DialogContent testId={dialogId} className="h-[calc(100dvh-4rem)] max-w-[min(96vw,1400px)]">
        <DialogHeader>
          <DialogTitle>{t('stepRelations.dialogTitle', { step: relations.step.title })}</DialogTitle>
          <DialogDescription>{t('stepRelations.dialogIntro')}</DialogDescription>
          {editor === null && readOnlyReason !== undefined ? (
            <p data-testid={`${dialogId}-locked`} className="flex items-center gap-1.5 text-2xs text-muted-foreground">
              <Icon name="lock" className="size-3 shrink-0" aria-hidden="true" />
              {readOnlyReason}
            </p>
          ) : null}
        </DialogHeader>
        <div className="grid min-h-0 flex-1 grid-cols-1 gap-4 overflow-y-auto p-5 lg:grid-cols-3">
          <section className="space-y-3" data-testid={`${dialogId}-in`}>
            <h3 className="text-sm font-semibold tracking-tight text-foreground">{t('stepRelations.intoStep')}</h3>
            {linkList(relations.incoming, 'in')}
            {editor !== null && relations.candidatesIn.length > 0 && members.length > 0 ? (
              <div className="space-y-2">
                <NativeSelect id={`${dialogId}-in-from`} label={t('stepRelations.from')} value={inFrom} onChange={setInFrom} testId={`${dialogId}-in-from`}
                  options={[choose, ...relations.candidatesIn.map((n) => nodeOption(n, world, entryLabel))]} />
                {members.length > 1 ? (
                  <NativeSelect id={`${dialogId}-in-to`} label={t('stepRelations.to')} value={inTo} onChange={setInTo} testId={`${dialogId}-in-to`} options={memberOptions} />
                ) : null}
                <Button variant="secondary" size="sm" testId={`${dialogId}-in-add`} disabled={busy || inFrom === '' || inTo === ''}
                  onClick={(): void => { addLink(inFrom, inTo, () => { setInFrom(''); }); }}>{t('stepRelations.add')}</Button>
              </div>
            ) : null}
          </section>
          <section className="space-y-3" data-testid={`${dialogId}-inside`}>
            <h3 className="text-sm font-semibold tracking-tight text-foreground">{t('stepRelations.insideStep')}</h3>
            <ul className="flex flex-wrap gap-1.5">
              {relations.members.map((m) => <li key={m.id}><Pill>{m.label}</Pill></li>)}
            </ul>
            <h4 className="text-xs font-medium text-muted-foreground">{t('stepRelations.talkLines')}</h4>
            {relations.talks.length === 0 ? <p className="text-2xs text-muted-foreground">{t('stepRelations.nothingYet')}</p> : (
              <ul className="space-y-1.5">
                {relations.talks.map((talk) => {
                  const name = t(TALK_KEYS[talk.direction], { a: talk.a.label, b: talk.b.label });
                  return (
                    <li key={talk.id} {...part('row')} data-testid={`${testId}-talk-${talk.id}`} className="flex items-center justify-between gap-2 rounded-md bg-muted/50 px-2.5 py-1.5 text-xs">
                      <span className="text-foreground">
                        {name}
                        {talk.named ? <span className="text-muted-foreground">{` · ${t('stepRelations.named')}`}</span> : null}
                      </span>
                      {editor !== null && editor.canRemoveTalk(talk) ? (
                        <Button variant="ghost" size="icon-sm" ariaLabel={t('stepRelations.remove', { name })} testId={`${testId}-remove-talk-${talk.id}`} disabled={busy} onClick={(): void => { run(() => editor.removeTalk(talk)); }}>
                          <Icon name="x" className="size-3.5" aria-hidden="true" />
                        </Button>
                      ) : null}
                    </li>
                  );
                })}
              </ul>
            )}
            {editor !== null && agents.length >= 2 ? (
              <div className="space-y-2">
                <NativeSelect id={`${dialogId}-talk-a`} label={t('stepRelations.from')} value={talkA} onChange={setTalkA} testId={`${dialogId}-talk-a`}
                  options={[choose, ...agents.map((m) => ({ value: m.id, label: m.label }))]} />
                <NativeSelect id={`${dialogId}-talk-b`} label={t('stepRelations.to')} value={talkB} onChange={setTalkB} testId={`${dialogId}-talk-b`}
                  options={[choose, ...agents.filter((m) => m.id !== talkA).map((m) => ({ value: m.id, label: m.label }))]} />
                <Button variant="secondary" size="sm" testId={`${dialogId}-talk-add`} disabled={busy || talkA === '' || talkB === ''} onClick={addTalk}>{t('stepRelations.add')}</Button>
              </div>
            ) : null}
          </section>
          <section className="space-y-3" data-testid={`${dialogId}-out`}>
            <h3 className="text-sm font-semibold tracking-tight text-foreground">{t('stepRelations.outOfStep')}</h3>
            {linkList(relations.outgoing, 'out')}
            {editor !== null && relations.candidatesOut.length > 0 && members.length > 0 ? (
              <div className="space-y-2">
                {members.length > 1 ? (
                  <NativeSelect id={`${dialogId}-out-from`} label={t('stepRelations.from')} value={outFrom} onChange={setOutFrom} testId={`${dialogId}-out-from`} options={memberOptions} />
                ) : null}
                <NativeSelect id={`${dialogId}-out-to`} label={t('stepRelations.to')} value={outTo} onChange={setOutTo} testId={`${dialogId}-out-to`}
                  options={[choose, ...relations.candidatesOut.map((n) => nodeOption(n, world, entryLabel))]} />
                <Button variant="secondary" size="sm" testId={`${dialogId}-out-add`} disabled={busy || outFrom === '' || outTo === ''}
                  onClick={(): void => { addLink(outFrom, outTo, () => { setOutTo(''); }); }}>{t('stepRelations.add')}</Button>
              </div>
            ) : null}
          </section>
        </div>
        {refusal !== null ? <div className="px-5 pb-4"><FieldErrorText id={`${dialogId}-refusal`} message={refusal} /></div> : null}
      </DialogContent>
    </Dialog>
  );
}
