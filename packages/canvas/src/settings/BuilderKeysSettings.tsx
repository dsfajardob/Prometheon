import { useContext, useEffect, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type { HarnessEnvFacts, HarnessOverview } from '@prometheon/contracts';
import { useAppSettingsStore } from '@prometheon/domain';
import { FieldErrorText, SectionHeading, cn } from '@prometheon/ui';
import { SettingsClientsContext } from './SettingsPage';

/** The setting, and the prefix of the fields a refused write names (`builder_billing_opt_in[0]`). */
const FIELD = 'builder_billing_opt_in';
const QUIET_CONTROL = 'rounded-xs text-xs text-muted-foreground transition-colors hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/45 focus-visible:outline-none';
const same = (a: string, b: string): boolean => a.toUpperCase() === b.toUpperCase();

export interface BuilderKeyRow { readonly name: string; readonly clis: readonly string[] }

/** One row per billing name any CLI declares, with the CLIs that declare it; a CLI with no list of its own adds none. */
export function builderKeyRows(facts: Readonly<Record<string, HarnessEnvFacts>>, harnesses: readonly HarnessOverview[]): readonly BuilderKeyRow[] {
  const rows = new Map<string, { readonly name: string; readonly clis: string[] }>();
  for (const [id, declared] of Object.entries(facts)) {
    const cli = harnesses.find((h) => h.descriptor.harness_id === id)?.descriptor.display_name ?? id;
    for (const { name } of declared.billing_env_vars ?? []) {
      const row = rows.get(name.toUpperCase()) ?? { name, clis: [] };
      if (!row.clis.includes(cli)) row.clis.push(cli);
      rows.set(name.toUpperCase(), row);
    }
  }
  return [...rows.values()].sort((a, b) => a.name.localeCompare(b.name));
}

/**
 * Keys the Builder may use: a tick per billing variable any CLI declares, off by default, that
 * stores the variable's NAME in the app's settings (there is no place for a value). Until the
 * list is opened only the ticked keys show; a tick no CLI declares any more shows with a note.
 */
export function BuilderKeysSettings(props: { readonly harnesses: readonly HarnessOverview[] }): ReactElement | null {
  const { harnesses } = props;
  const { workerClient, environmentClient } = useContext(SettingsClientsContext);
  const saved = useAppSettingsStore((s) => s.settings.builder_billing_opt_in);
  const error = useAppSettingsStore((s) => Object.entries(s.fieldErrors).find(([field]) => field.startsWith(FIELD))?.[1]);
  const [facts, setFacts] = useState<Readonly<Record<string, HarnessEnvFacts>> | null | undefined>(undefined);
  const [open, setOpen] = useState<boolean>(false);
  useEffect(() => {
    if (environmentClient === undefined) return undefined;
    let live = true;
    environmentClient.getHarnessFacts().then((read) => { if (live) setFacts(read); }, () => { if (live) setFacts(null); });
    return (): void => { live = false; };
  }, [environmentClient]);
  if (facts === undefined) return null;

  const ticked = saved ?? [];
  const rows = facts === null ? [] : builderKeyRows(facts, harnesses);
  const isOn = (name: string): boolean => ticked.some((n) => same(n, name));
  const stale = ticked.filter((n) => !rows.some((r) => same(r.name, n)));
  const tick = (name: string, on: boolean): void => {
    const next = on ? [...ticked, name] : ticked.filter((n) => !same(n, name));
    if (workerClient != null) void useAppSettingsStore.getState().patch(workerClient, { builder_billing_opt_in: next.length > 0 ? next : null });
  };
  const row = (key: string, name: string, detail: ReactNode): ReactElement => (
    <label key={key} className="flex cursor-pointer items-start gap-2 text-xs">
      <input
        type="checkbox" checked={isOn(name)} disabled={workerClient == null} data-testid={`settings-builder-key-${name}`} className="mt-0.5 size-3.5 accent-primary"
        onChange={(e): void => { tick(name, e.target.checked); }}
      />
      <span className="min-w-0"><span className="font-mono text-foreground">{name}</span>{detail}</span>
    </label>
  );

  return (
    <div className="flex flex-col gap-2" data-testid="settings-builder-keys">
      <SectionHeading title="Keys the Builder may use" count={ticked.length > 0 ? ticked.length : undefined} />
      <p data-testid="settings-builder-keys-rule" className="text-xs text-muted-foreground">
        A ticked key is billed by whoever issued it, not by your plan. One tick gives the key to the Builder on every CLI that is held to it: the CLIs named beside it, and any CLI with no list of its own.
      </p>
      {facts === null ? <p className="text-xs text-muted-foreground">The keys the CLIs declare could not be read.</p> : null}
      <div className="grid grid-cols-2 gap-x-6 gap-y-1.5">
        {(open ? rows : rows.filter((r) => isOn(r.name))).map((r) => row(r.name, r.name, <span className="text-muted-foreground">{` · ${r.clis.join(', ')}`}</span>))}
        {stale.map((name) => row(`stale:${name}`, name, <span className="block text-status-warning">No CLI declares this name any more: it is dropped at the next save.</span>))}
      </div>
      {rows.length > 0 ? (
        <button type="button" aria-expanded={open} data-testid="settings-builder-keys-more" onClick={(): void => { setOpen(!open); }} className={cn(QUIET_CONTROL, 'self-start')}>
          {open ? 'Show only the ticked keys' : 'Choose keys'}
          <span className="tabular-nums">{` · ${String(rows.length)}`}</span>
        </button>
      ) : null}
      <FieldErrorText testId="settings-builder-keys-error" message={error} />
    </div>
  );
}
