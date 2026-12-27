import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import { validateEnvNames } from '@prometheon/contracts';
import type {
  AgentProfile, EnvNameRules, EnvStartPreview, FlowNode, HarnessOverview, ProjectEnvPolicy, ProjectEnvironmentResponse, StartupWarning,
} from '@prometheon/contracts';
import { Spec002ApiError, createEnvironmentApiClient, findSecretPatternMatches, useAgentRosterStore } from '@prometheon/domain';
import type { EnvironmentApiClient } from '@prometheon/domain';
import { Button, FIELD_CLASS, FieldErrorText, Input, Panel, cn } from '@prometheon/ui';
import { X } from 'lucide-react';
import { resolveApiBaseUrl } from '../origin';

/** Said in place of whatever was typed or pasted: the text itself is never kept, shown or sent. */
const VALUE_REFUSED = "That looks like a value or a secret. Enter the variable's name only; values are never stored here.";
const SIDES: readonly (readonly ['pass' | 'hold_back', string, string])[] = [['pass', 'Passed on', 'to pass on'], ['hold_back', 'Held back', 'to hold back']];
/** The lists a 422 can name; any other field is said under the panel. */
const LIST_FIELD = /^((agents\.[^.]+|check|preview)\.)?(pass|hold_back)$|^billing_opt_in$/;
const QUIET_CONTROL = 'rounded-xs text-muted-foreground transition-colors hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/45 focus-visible:outline-none';

type RulesAt = { readonly kind: 'project' } | { readonly kind: 'check' } | { readonly kind: 'preview' } | { readonly kind: 'agent'; readonly id: string };
type SaveOutcome = 'saved' | { readonly fields: Readonly<Record<string, string>>; readonly message: string };

const defaultClient = (): EnvironmentApiClient => createEnvironmentApiClient(resolveApiBaseUrl());
const cliName = (harnesses: readonly HarnessOverview[], id: string): string =>
  harnesses.find((h) => h.descriptor.harness_id === id)?.descriptor.display_name ?? id;
const billingRows = (env: ProjectEnvironmentResponse): readonly { readonly harnessId: string; readonly name: string; readonly effect: string }[] =>
  Object.entries(env.harnesses ?? {}).flatMap(([harnessId, facts]) => (facts.billing_env_vars ?? []).map((v) => ({ harnessId, ...v })));
const rowKey = (harnessId: string, name: string): string => `${harnessId}:${name.toUpperCase()}`;
const andList = (names: readonly string[]): string => names.length < 2 ? names.join('') : `${names.slice(0, -1).join(', ')} and ${names[names.length - 1] ?? ''}`;
const isTicked = (policy: ProjectEnvPolicy, name: string): boolean => (policy.billing_opt_in ?? []).some((n) => n.toUpperCase() === name.toUpperCase());

/** Where the daemon's 422 names this group's lists: `hold_back`, `check.pass`, `agents.<id>.hold_back`. */
function fieldPrefix(at: RulesAt): string {
  return at.kind === 'project' ? '' : at.kind === 'agent' ? `agents.${at.id}.` : `${at.kind}.`;
}

function rulesAt(policy: ProjectEnvPolicy, at: RulesAt): EnvNameRules {
  switch (at.kind) {
    case 'project': return { pass: policy.pass ?? [], hold_back: policy.hold_back ?? [] };
    case 'check': return policy.check ?? {};
    case 'preview': return policy.preview ?? {};
    case 'agent': return policy.agents?.[at.id] ?? {};
    default: return at satisfies never;
  }
}

/** The policy with one group's rules replaced; a check, preview or agent group left without a name follows the project again. */
function withRules(policy: ProjectEnvPolicy, at: RulesAt, rules: EnvNameRules): ProjectEnvPolicy {
  const own = (rules.pass ?? []).length + (rules.hold_back ?? []).length > 0 ? rules : null;
  switch (at.kind) {
    case 'project': return { ...policy, pass: rules.pass ?? [], hold_back: rules.hold_back ?? [] };
    case 'check': return { ...policy, check: own };
    case 'preview': return { ...policy, preview: own };
    case 'agent': {
      const { [at.id]: _replaced, ...others } = policy.agents ?? {};
      return { ...policy, agents: own === null ? others : { ...others, [at.id]: own } };
    }
    default: return at satisfies never;
  }
}

/** A name pattern is letters, digits, `_` and `*`; the refusal never repeats the text. */
function patternProblem(pattern: string, listed: readonly string[]): string | null {
  if (Object.keys(validateEnvNames([pattern.replace(/\*/g, '_')])).length > 0) return 'Use letters, digits, _ and * (any run of characters), not starting with a digit.';
  if (/^\*+$/.test(pattern)) return '* alone would match every variable: name the variables instead.';
  return listed.some((n) => n.toUpperCase() === pattern.toUpperCase()) ? 'Already listed.' : null;
}

/** `*` is any run of characters, the whole name, case ignored. */
function nameMatches(pattern: string, name: string): boolean {
  return new RegExp(`^${pattern.split('*').map((part) => part.replace(/[^A-Za-z0-9_]/g, '\\$&')).join('.*')}$`, 'i').test(name);
}

function NameList(props: {
  readonly label: string; readonly addLabel: string; readonly field: string; readonly names: readonly string[];
  readonly error: string | undefined; readonly disabled: boolean; readonly onChange: (next: readonly string[]) => void;
}): ReactElement {
  const { label, addLabel, field, names, error, disabled, onChange } = props;
  const [adding, setAdding] = useState<boolean>(false);
  const [text, setText] = useState<string>('');
  const [problem, setProblem] = useState<string | null>(null);
  const id = `env-list-${field}`;
  const add = (): void => {
    const name = text.trim();
    if (name.length === 0) { setAdding(false); return; }
    const found = patternProblem(name, names);
    setProblem(found);
    if (found !== null) return;
    onChange([...names, name]);
    setText('');
  };
  return (
    <div data-testid={id}>
      <div className="flex min-h-7 flex-wrap items-center gap-1.5">
        <span className="w-20 shrink-0 text-xs text-muted-foreground">{label}</span>
        {names.map((name) => (
          <span key={name} className="inline-flex items-center gap-1 rounded-sm bg-secondary py-0.5 pr-1 pl-1.5 font-mono text-[11px] text-secondary-foreground">
            {name}
            <button type="button" disabled={disabled} aria-label={`Remove ${name} from ${label.toLowerCase()}`} data-testid={`${id}-remove-${name}`} onClick={(): void => { onChange(names.filter((n) => n !== name)); }} className={QUIET_CONTROL}>
              <X className="size-3" aria-hidden="true" />
            </button>
          </span>
        ))}
        {adding ? (
          <Input
            autoFocus value={text} disabled={disabled} placeholder="NAME or NAME_*" ariaLabel={addLabel}
            ariaInvalid={problem !== null || error !== undefined} testId={`${id}-input`} className="h-6 w-56 font-mono text-xs"
            onChange={(e): void => {
              const refused = e.target.value.includes('=') || findSecretPatternMatches(e.target.value).length > 0;
              setText(refused ? '' : e.target.value);
              setProblem(refused ? VALUE_REFUSED : null);
            }}
            onKeyDown={(e): void => { if (e.key === 'Enter') { e.preventDefault(); add(); } else if (e.key === 'Escape') { setAdding(false); setText(''); setProblem(null); } }}
            onBlur={add}
          />
        ) : (
          <Button variant="ghost" size="xs" disabled={disabled} testId={`${id}-add`} ariaLabel={addLabel} onClick={(): void => { setAdding(true); }}>Add</Button>
        )}
      </div>
      <FieldErrorText testId={`${id}-error`} message={problem ?? error} />
    </div>
  );
}

export interface ProjectEnvironmentPanelProps { readonly projectId: string; readonly client?: EnvironmentApiClient | undefined }

/**
 * Which of the user's environment variables this project's processes are given, by name: the
 * strict switch, the names passed on and held back, the variables that change who pays (only one a
 * CLI declares that is set on this machine or already ticked) and, behind one closed disclosure,
 * names for one agent, checks and previews.
 * Save replaces the whole policy; an error keeps every edit. Mount it keyed by project.
 */
export function ProjectEnvironmentPanel(props: ProjectEnvironmentPanelProps): ReactElement | null {
  const { projectId } = props;
  const client = useMemo(() => props.client ?? defaultClient(), [props.client]);
  const harnesses = useAgentRosterStore((s) => s.harnesses);
  const roster = useAgentRosterStore((s) => s.agents);
  const [loaded, setLoaded] = useState<{ readonly projectId: string; readonly env: ProjectEnvironmentResponse | null } | null>(null);
  const [draft, setDraft] = useState<ProjectEnvPolicy | null>(null);
  const [opened, setOpened] = useState<readonly string[]>([]);
  const [more, setMore] = useState<boolean>(false);
  const [saving, setSaving] = useState<boolean>(false);
  const [outcome, setOutcome] = useState<SaveOutcome | null>(null);
  // The keys that bill offered a tick: those ticked when the panel opened, and those set on this
  // machine now (the start preview holds them back from their own CLI for that reason).
  const [offered, setOffered] = useState<{ readonly projectId: string; readonly rows: readonly string[] } | null>(null);

  useEffect(() => {
    let live = true;
    client.getEnvironment(projectId).then((env) => {
      if (!live) return;
      setLoaded({ projectId, env });
      const rows = billingRows(env);
      const ticked = rows.filter((b) => isTicked(env.policy, b.name)).map((b) => rowKey(b.harnessId, b.name));
      setOffered({ projectId, rows: ticked });
      if (rows.length === 0) return;
      client.getStartPreview(projectId, [...new Set(rows.map((b) => b.harnessId))]).then((preview) => {
        const setHere = (preview.cli_read ?? []).filter((c) => c.reason === 'billing').map((c) => rowKey(c.harness_id, c.name));
        if (live) setOffered({ projectId, rows: [...ticked, ...setHere] });
      }, () => undefined);
    }, () => { if (live) setLoaded({ projectId, env: null }); });
    return (): void => { live = false; };
  }, [client, projectId]);

  const env = loaded?.projectId === projectId ? loaded.env : undefined;
  if (env === undefined) return null;
  if (env === null) return <p data-testid="env-panel-unavailable" className="text-xs text-muted-foreground">This project's run environment could not be read.</p>;

  const policy = draft ?? env.policy;
  const dirty = draft !== null && JSON.stringify(draft) !== JSON.stringify(env.policy);
  const fields = typeof outcome === 'object' && outcome !== null ? outcome.fields : {};
  const general = typeof outcome === 'object' && outcome !== null && !Object.keys(fields).some((f) => LIST_FIELD.test(f)) ? outcome.message : null;
  const edit = (next: ProjectEnvPolicy): void => { setDraft(next); setOutcome(null); };
  const save = (): void => {
    setSaving(true);
    client.putEnvironment(projectId, policy).then(
      (next) => { setLoaded({ projectId, env: next }); setDraft(null); setOutcome('saved'); },
      (err: unknown) => {
        const byList: Record<string, string> = {};
        for (const f of err instanceof Spec002ApiError ? err.fields : []) byList[f.field.replace(/\[\d+\]$/, '')] ??= f.message;
        if (Object.keys(byList).some((f) => /^(agents|check|preview)\./.test(f))) setMore(true);
        setOutcome({ fields: byList, message: `Not saved: ${err instanceof Error ? err.message : 'the daemon did not answer'}` });
      },
    ).finally(() => { setSaving(false); });
  };
  const lists = (at: RulesAt, where: string): readonly ReactElement[] => SIDES.map(([side, label, purpose]) => {
    const rules = rulesAt(policy, at), field = `${fieldPrefix(at)}${side}`;
    return (
      <NameList
        key={field} label={label} addLabel={`${where}Add a name ${purpose}`} field={field} names={rules[side] ?? []} error={fields[field]} disabled={saving}
        onChange={(next): void => { edit(withRules(policy, at, side === 'pass' ? { ...rules, pass: [...next] } : { ...rules, hold_back: [...next] })); }}
      />
    );
  });

  const offeredRows = offered?.projectId === projectId ? offered.rows : [];
  const billing = billingRows(env).filter((b) => isTicked(policy, b.name) || offeredRows.includes(rowKey(b.harnessId, b.name)));
  const billingClis = [...new Set(billing.map((b) => cliName(harnesses, b.harnessId)))];
  const onlyCli = billingClis.length === 1 ? billingClis[0] : undefined;
  // A CLI whose file has no list of keys that bill (none at all, not an empty one) is held to all.
  const noList = harnesses.map((h) => h.descriptor).filter((d) => {
    const facts = env.harnesses?.[d.harness_id];
    return facts === undefined || facts.billing_undeclared === true;
  }).map((d) => d.display_name);
  const one = noList.length === 1;
  const ticked = policy.billing_opt_in ?? [];
  // A tick for a name no CLI declares any more: shown, so it can be unticked (the daemon refuses it).
  const stale = ticked.filter((n) => !billingRows(env).some((b) => b.name.toUpperCase() === n.toUpperCase()));
  const agentIds = [...new Set([...Object.keys(policy.agents ?? {}), ...opened])];
  // An archived agent is not offered; one that already has names stays listed above.
  const addable: readonly AgentProfile[] = roster.filter((a) => !agentIds.includes(a.id) && a.ui_meta?.archived !== true);
  const innerCount = [policy.check, policy.preview, ...Object.values(policy.agents ?? {})]
    .reduce((sum, r) => sum + (r?.pass?.length ?? 0) + (r?.hold_back?.length ?? 0), 0);
  const group = (key: string, title: string, at: RulesAt): ReactElement => (
    <div key={key} className="space-y-0.5">
      <h4 className="text-xs font-medium text-foreground">{title}</h4>
      {lists(at, `${title}: `)}
    </div>
  );

  return (
    <Panel
      title="Run environment" testId="env-panel"
      headerRight={(
        <>
          {outcome === 'saved' ? <span role="status" data-testid="env-saved" className="text-xs text-muted-foreground">Saved</span> : null}
          <Button variant="secondary" size="xs" disabled={!dirty || saving} testId="env-save" onClick={save}>{saving ? 'Saving…' : 'Save'}</Button>
        </>
      )}
    >
      <div className="space-y-3">
        <label className="flex cursor-pointer items-start gap-2 text-xs">
          <input
            type="checkbox" checked={policy.strict_mode === true} disabled={saving} data-testid="env-strict" className="mt-0.5 size-3.5 accent-primary"
            onChange={(e): void => { edit({ ...policy, strict_mode: e.target.checked }); }}
          />
          <span>
            <span className="font-medium text-foreground">Strict</span>
            <span className="block text-muted-foreground">Pass on only what a process needs to start, each CLI's own sign-in and the names passed on here.</span>
          </span>
        </label>
        <div>{lists({ kind: 'project' }, '')}</div>
        {billing.length + stale.length > 0 ? (
          <fieldset data-testid="env-billing" className="space-y-1.5">
            <legend className="text-xs font-medium text-foreground">Changes who pays</legend>
            <p data-testid="env-billing-rule" className="text-xs text-muted-foreground">
              {`Held back from ${onlyCli ?? 'the CLI named beside it'} unless you tick it here; agents on another CLI, code steps and checks get it only if their own settings or a tool server name it, or you pass it on above.`}
              {noList.length > 0 ? ` With no list of ${one ? 'its' : 'their'} own, ${andList(noList)} ${one ? 'is' : 'are'} held to every key here unless ticked.` : null}
              {' One tick gives the key to every CLI that is held to it, named here or not. A CLI that an agent starts by itself gets whatever that agent was given.'}
            </p>
            {billing.map((b) => {
              const on = isTicked(policy, b.name);
              const alsoHeld = on && (policy.hold_back ?? []).some((p) => nameMatches(p, b.name));
              return (
                <label key={`${b.harnessId}:${b.name}`} className="flex cursor-pointer items-start gap-2 text-xs">
                  <input
                    type="checkbox" checked={on} disabled={saving} data-testid={`env-billing-${b.name}`} className="mt-0.5 size-3.5 accent-primary"
                    onChange={(e): void => { edit({ ...policy, billing_opt_in: e.target.checked ? [...ticked, b.name] : ticked.filter((n) => n.toUpperCase() !== b.name.toUpperCase()) }); }}
                  />
                  <span>
                    <span className="font-mono text-foreground">{b.name}</span>
                    <span className="text-muted-foreground">{` · ${cliName(harnesses, b.harnessId)}`}</span>
                    <span className="block text-muted-foreground">{b.effect}</span>
                    {alsoHeld ? <span className="block text-status-warning">{`Passed on to ${cliName(harnesses, b.harnessId)} although a held-back name matches it.`}</span> : null}
                  </span>
                </label>
              );
            })}
            {stale.map((name) => (
              <label key={`stale:${name}`} className="flex cursor-pointer items-start gap-2 text-xs">
                <input
                  type="checkbox" checked disabled={saving} data-testid={`env-billing-stale-${name}`} className="mt-0.5 size-3.5 accent-primary"
                  onChange={(): void => { edit({ ...policy, billing_opt_in: ticked.filter((n) => n !== name) }); }}
                />
                <span>
                  <span className="font-mono text-foreground">{name}</span>
                  <span className="block text-status-warning">No CLI declares this name any more: untick it to save.</span>
                </span>
              </label>
            ))}
            <FieldErrorText testId="env-billing-error" message={fields['billing_opt_in']} />
          </fieldset>
        ) : null}
        <button type="button" aria-expanded={more} aria-controls="env-more-names" data-testid="env-more" onClick={(): void => { setMore(!more); }} className={cn(QUIET_CONTROL, 'text-xs')}>
          {more ? 'Hide names for one agent, checks and previews' : 'Names for one agent, checks and previews'}
          {innerCount > 0 ? <span className="tabular-nums">{` · ${String(innerCount)}`}</span> : null}
        </button>
        {more ? (
          <div id="env-more-names" className="space-y-3">
            <p className="text-xs text-muted-foreground">An agent's names come before the project's. Checks and previews use their own names in place of the project's once they have one.</p>
            {group('check', 'Checks', { kind: 'check' })}
            {group('preview', 'Previews', { kind: 'preview' })}
            {agentIds.map((id) => group(id, roster.find((a) => a.id === id)?.name ?? id, { kind: 'agent', id }))}
            {addable.length > 0 ? (
              <select
                aria-label="Give an agent names of its own" value="" data-testid="env-add-agent" className={cn(FIELD_CLASS, 'h-7 w-56')}
                onChange={(e): void => { const id = e.currentTarget.value; if (id.length > 0) setOpened([...opened, id]); }}
              >
                <option value="">Add an agent…</option>
                {addable.map((a) => <option key={a.id} value={a.id}>{a.name}</option>)}
              </select>
            ) : null}
          </div>
        ) : null}
        <FieldErrorText testId="env-error" message={general} />
      </div>
    </Panel>
  );
}

/** The CLIs a session's agents run on: a flow's agent nodes (with their CLI overrides) or the agents named by its turns. */
export function sessionHarnessIds(agents: readonly AgentProfile[], nodes: readonly FlowNode[], agentNames: readonly string[]): readonly string[] {
  const cli = (agent: AgentProfile | undefined): string | null => (agent?.runtime.runtime_kind === 'cli_harness' ? agent.runtime.provider : null);
  const fromNodes = nodes.flatMap((n) => ('Agent' in n.kind
    ? [n.ui_meta?.override_patch?.provider ?? n.kind.Agent.overrides?.provider ?? cli(agents.find((a) => a.id === n.kind.Agent?.agent_id))]
    : []));
  const fromNames = agentNames.map((name) => cli(agents.find((a) => a.name === name)));
  return [...new Set([...fromNodes, ...fromNames].flatMap((id) => (id == null ? [] : [id])))].sort();
}

/**
 * One quiet line of the start dialog: how many of the user's variables a session of these CLIs
 * would not be given, and which of them are a sign-in or billing name of one of those CLIs. Read without holding the dialog;
 * nothing while it is out, when it fails, or when there is nothing to say.
 */
export function EnvironmentStartLine(props: {
  readonly projectId: string | null; readonly harnessIds: readonly string[]; readonly client?: EnvironmentApiClient | undefined;
}): ReactElement | null {
  const { projectId } = props;
  const client = useMemo(() => props.client ?? defaultClient(), [props.client]);
  const harnesses = useAgentRosterStore((s) => s.harnesses);
  const idsKey = props.harnessIds.join(',');
  const key = projectId !== null && idsKey.length > 0 ? `${projectId}\u0000${idsKey}` : null;
  const [read, setRead] = useState<{ readonly key: string; readonly preview: EnvStartPreview | null } | null>(null);
  useEffect(() => {
    if (projectId === null || idsKey.length === 0) return undefined;
    let live = true;
    const readKey = `${projectId}\u0000${idsKey}`;
    client.getStartPreview(projectId, idsKey.split(',')).then((preview) => { if (live) setRead({ key: readKey, preview }); }, () => { if (live) setRead({ key: readKey, preview: null }); });
    return (): void => { live = false; };
  }, [client, projectId, idsKey]);
  const preview = read !== null && read.key === key ? read.preview : null;
  const known = preview?.cli_read ?? [];
  if (preview === null || (preview.held_back_count === 0 && known.length === 0)) return null;
  const byCli = [...new Set(known.map((c) => c.harness_id))].map((id) => ({ id, names: known.filter((c) => c.harness_id === id).map((c) => c.name) }));
  return (
    <p data-testid="new-session-environment" className="text-[11px] text-muted-foreground">
      {preview.strict_mode ? 'Strict: ' : ''}
      <span className="tabular-nums">{preview.held_back_count}</span>
      {' of your variables held back'}
      {byCli.map(({ id, names }) => (
        <span key={id}>{', including '}<span className="font-mono">{names.join(', ')}</span>{` held back from ${cliName(harnesses, id)}`}</span>
      ))}
    </p>
  );
}

/** One dismissible line over every page while the daemon reports a start warning; nothing when it reports none or cannot be read. */
export function StartupWarningStrip(props: {
  readonly apiBaseUrl?: string | undefined; readonly client?: Pick<EnvironmentApiClient, 'getHealth'> | undefined;
}): ReactElement | null {
  const { apiBaseUrl } = props;
  const client = useMemo(() => props.client ?? createEnvironmentApiClient(apiBaseUrl ?? resolveApiBaseUrl()), [props.client, apiBaseUrl]);
  const [warnings, setWarnings] = useState<readonly StartupWarning[]>([]);
  const [dismissed, setDismissed] = useState<boolean>(false);
  useEffect(() => {
    let live = true;
    client.getHealth().then((h) => { if (live) setWarnings(h.startup_warnings ?? []); }, () => undefined);
    return (): void => { live = false; };
  }, [client]);
  if (dismissed || warnings.length === 0) return null;
  return (
    <div role="status" data-testid="startup-warning-strip" className="flex items-center gap-3 border-b border-border bg-muted/40 px-4 py-2 text-xs text-foreground">
      <span className="min-w-0 flex-1 truncate">
        {warnings.map((w) => (
          <span key={`${w.kind}:${w.path ?? ''}`} className="mr-2">
            {w.message}
            {w.path != null ? <span className="ml-1.5 font-mono text-muted-foreground">{w.path}</span> : null}
          </span>
        ))}
      </span>
      <Button variant="ghost" size="sm" testId="startup-warning-dismiss" onClick={(): void => { setDismissed(true); }}>Dismiss</Button>
    </div>
  );
}
