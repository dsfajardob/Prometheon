import { useContext, useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentNotRunnableReason, AgentProfile, CoordinatorCommandKind, CoordinatorForbiddenAction, CoordinatorSettings,
  CoordinatorSettingsResponse, CoordinatorUnavailable, FallbackEntry, HarnessId, HarnessOverview, SettingsSectionProps,
} from '@prometheon/contracts';
import {
  cliDisplayName, compactCoordinatorSettings, coordinatorFieldErrors, defaultCliEffortOptions, defaultCliModelOptions,
  defaultCliOptions, getModelsForProvider, useAgentRosterStore,
} from '@prometheon/domain';
import type { CoordinatorFieldErrors, CoordinatorSettingsField } from '@prometheon/domain';
import { MAX_FALLBACKS, proposeFallbackCandidates } from '@prometheon/nodes';
import { FIELD_CLASS, SectionHeading, SettingRow, cn, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams, SettingRowControlProps } from '@prometheon/ui';
import { defaultCliOptionsIn } from './defaultCliWords';
import { SettingsClientsContext } from './settingsClientsContext';

/** What the orchestrator may do, one line per command (the compiler refuses a missing one). */
const COMMAND_TEXT: Record<CoordinatorCommandKind, MessageKey> = {
  session_state: 'settings.orch.command.session_state',
  read_artifact: 'settings.orch.command.read_artifact',
  pause_session: 'settings.orch.command.pause_session',
  resume_session: 'settings.orch.command.resume_session',
  create_card: 'settings.orch.command.create_card',
  return_card_to_backlog: 'settings.orch.command.return_card_to_backlog',
  request_cards_step: 'settings.orch.command.request_cards_step',
};

/** What it may never do, each with where in the app you do it. */
const NEVER_TEXT: Record<CoordinatorForbiddenAction, MessageKey> = {
  approve: 'settings.orch.never.approve',
  merge: 'settings.orch.never.merge',
  select_cards: 'settings.orch.never.select_cards',
  cancel: 'settings.orch.never.cancel',
};

interface Option { readonly value: string; readonly label: string }
/** Helpers outside the component read the language when called; the component re-renders on a change. */
const L = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);
const defaultOption = (): Option => ({ value: '', label: L('settings.orch.default') });
const keyOf = (e: FallbackEntry): string => `${e.harness_id}::${e.model}`;
const orNull = (value: string): string | null => (value.length > 0 ? value : null);
const notSet = (value: string | null | undefined): string => (value == null ? L('settings.orch.notSet') : L('settings.orch.notSetValue', { value }));

/** Default first, then the offered values; a saved value no longer offered stays, marked. */
function choices(options: readonly Option[], value: string, label: string): readonly Option[] {
  const named = [defaultOption(), ...options.filter((o) => o.value !== '')];
  return value === '' || named.some((o) => o.value === value) ? named : [...named, { value, label: L('settings.orch.gone', { label }) }];
}

function harnessOf(reason: AgentNotRunnableReason): HarnessId | null {
  return typeof reason === 'string' ? null : reason.HarnessNotInstalled?.harness_id ?? reason.UnknownHarness?.harness_id ?? null;
}

/** Why nobody answers now, in one sentence per kind. */
function unavailableText(u: CoordinatorUnavailable, harnesses: readonly HarnessOverview[]): string {
  switch (u.kind) {
    case 'no_agent': return L('settings.orch.noAgent');
    case 'unknown_agent': return L('settings.orch.unknownAgent');
    case 'not_runnable': {
      const id = harnessOf(u.reason);
      return L('settings.orch.notRunnable', { cli: id !== null ? cliDisplayName(harnesses, id) : L('settings.orch.itsCli') });
    }
    case 'no_tool_server': {
      // The chat still answers on such a CLI, in words only, when it holds a reply to reading only.
      const cli = cliDisplayName(harnesses, u.harness_id);
      const holds = harnesses.some((h) => h.descriptor.harness_id === u.harness_id && h.descriptor.capabilities.holds_tool_limits === true);
      return L(holds ? 'settings.orch.wordsOnly' : 'settings.orch.noToolServer', { cli });
    }
    default: return u satisfies never;
  }
}

function Select(props: {
  readonly value: string; readonly options: readonly Option[]; readonly onChange: (value: string) => void; readonly disabled: boolean;
  readonly testId: string; readonly control?: SettingRowControlProps | undefined; readonly ariaLabel?: string | undefined;
}): ReactElement {
  const { value, options, onChange, disabled, testId, control, ariaLabel } = props;
  return (
    <select
      {...control} {...part('field', { size: 'sm' })} aria-label={ariaLabel} data-testid={testId} disabled={disabled || options.length < 2} value={value}
      onChange={(e): void => { onChange(e.currentTarget.value); }} className={`${FIELD_CLASS} w-48`}
    >
      {options.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
    </select>
  );
}

/** Orchestrator: who answers a session's plain chat messages, on which CLI and model, and what it may do. */
export default function OrchestratorSection(props: SettingsSectionProps): ReactElement {
  const { focusedEntryId } = props;
  const { harnesses: ctxHarnesses, settingsApiClient: client } = useContext(SettingsClientsContext);
  const storeHarnesses = useAgentRosterStore((s) => s.harnesses);
  const harnesses = ctxHarnesses ?? storeHarnesses;
  const agents = useAgentRosterStore((s) => s.agents);
  const { t } = useI18n();
  const [response, setResponse] = useState<CoordinatorSettingsResponse | null>(null);
  const [form, setForm] = useState<CoordinatorSettings>({});
  const [errors, setErrors] = useState<CoordinatorFieldErrors>({});
  const [loadFailed, setLoadFailed] = useState<boolean>(false);
  /** Only the answer to the newest save is applied. */
  const latest = useRef<number>(0);

  useEffect((): (() => void) => {
    let live = true;
    if (client !== undefined) {
      void client.getCoordinatorSettings().then(
        (res): void => { if (live) { setResponse(res); setForm(res.settings); } },
        (): void => { if (live) setLoadFailed(true); },
      );
    }
    return (): void => { live = false; };
  }, [client]);

  // Editing waits for the stored settings: the PATCH replaces them whole.
  const disabled = client === undefined || response === null;
  const save = (changes: CoordinatorSettings, changed: CoordinatorSettingsField): void => {
    const next = compactCoordinatorSettings({ ...form, ...changes });
    setForm(next);
    if (client === undefined) return;
    latest.current += 1;
    const ticket = latest.current;
    void client.updateCoordinatorSettings(next).then(
      (res): void => { if (ticket === latest.current) { setResponse(res); setForm(res.settings); setErrors({}); } },
      (err: unknown): void => { if (ticket === latest.current) setErrors(coordinatorFieldErrors(err, changed)); },
    );
  };

  const resolved = response?.resolved ?? null;
  const offered = agents.filter((a) => (a.project_id ?? null) === null && a.ui_meta?.archived !== true && (a.ui_meta?.coordinator_commands?.length ?? 0) > 0);
  const firstById = offered.reduce<AgentProfile | undefined>((low, a) => (low === undefined || a.id < low.id ? a : low), undefined);
  const agentById = (id: string | null | undefined): AgentProfile | undefined => agents.find((a) => a.id === id);
  // The answer's commands once it is for the agent in the form; the roster's while a change is on its way.
  const commands = response !== null && response.settings.agent_id === form.agent_id
    ? response.commands
    : agentById(form.agent_id ?? firstById?.id)?.ui_meta?.coordinator_commands ?? [];

  const harnessId = form.default_harness_id ?? resolved?.harness_id ?? null;
  const effectiveHarnessId =
    harnessId ?? (response?.unavailable?.kind === 'no_tool_server' ? response.unavailable.harness_id : null);
  const isCodex = effectiveHarnessId === 'Codex';
  const modelForEffort = form.model_override ?? (resolved?.harness_id === harnessId ? resolved?.model_id : null) ?? null;
  const modelLabel = (h: HarnessId, id: string | null | undefined): string =>
    id == null ? t('settings.orch.cliDefaultModel') : getModelsForProvider(harnesses, h).find((m) => m.id === id)?.label ?? id;
  const entryLabel = (e: FallbackEntry): string => `${modelLabel(e.harness_id, e.model)} · ${cliDisplayName(harnesses, e.harness_id)}`;

  const fallbacks = form.fallback_models ?? null;
  // A fallback on the orchestrator's own CLI is never used: a hold stops the whole CLI.
  const candidates = proposeFallbackCandidates(harnesses, null, { shell: false, mcp: true })
    .filter((c) => c.refusal === null && c.entry.harness_id !== harnessId);
  const slots = fallbacks === null ? 1 : Math.min(fallbacks.length + 1, MAX_FALLBACKS);
  const slotValue = (i: number): string => {
    const entry = fallbacks?.[i];
    return fallbacks === null ? '' : fallbacks.length === 0 ? 'none' : entry !== undefined ? keyOf(entry) : '';
  };
  const slotOptions = (i: number): readonly Option[] => {
    const own = fallbacks?.[i];
    const taken = new Set((fallbacks ?? []).filter((_, j) => j !== i).map(keyOf));
    const head = i === 0 ? [defaultOption(), { value: 'none', label: t('settings.orch.none') }] : [{ value: '', label: t('settings.orch.none') }];
    const listed = candidates.filter((c) => !taken.has(keyOf(c.entry))).map((c) => ({ value: keyOf(c.entry), label: entryLabel(c.entry) }));
    const kept = own !== undefined && !listed.some((o) => o.value === keyOf(own)) ? [{ value: keyOf(own), label: t('settings.orch.gone', { label: entryLabel(own) }) }] : [];
    return [...head, ...listed, ...kept];
  };
  const pickFallback = (i: number, value: string): void => {
    if (i === 0 && value === '') { save({ fallback_models: null }, 'fallback_models'); return; }
    const next = value === 'none' ? [] : [...(fallbacks ?? [])];
    const picked = candidates.find((c) => keyOf(c.entry) === value)?.entry;
    if (value !== 'none') {
      const added = picked === undefined ? [] : [{ harness_id: picked.harness_id, model: picked.model, ...(picked.effort != null ? { effort: picked.effort } : {}) }];
      next.splice(i, 1, ...added);
    }
    save({ fallback_models: next }, 'fallback_models');
  };
  const ownFallbacks = agentById(resolved?.agent_id)?.ui_meta?.fallbacks ?? [];

  const row = (
    field: CoordinatorSettingsField, entry: string, label: string, hint: string, unset: string,
    control: (c: SettingRowControlProps) => ReactElement,
  ): ReactElement => (
    <SettingRow
      label={label} description={form[field] != null ? hint : unset} source={form[field] != null ? 'user' : 'app_default'}
      error={errors[field]} testId={`settings-orchestrator-${entry}`} focused={focusedEntryId === `orchestrator-${entry}`}
    >
      {control}
    </SettingRow>
  );
  const status = loadFailed ? t('settings.orch.loadFailed') : response?.unavailable != null ? unavailableText(response.unavailable, harnesses) : '';
  const shown = Object.entries(COMMAND_TEXT).filter(([kind]) => commands.some((c) => c === kind)).map(([kind, key]) => [kind, t(key)] as const);

  return (
    <div className="flex max-w-2xl flex-col gap-8" data-testid="settings-section-orchestrator">
      <div className="flex flex-col">
        <SectionHeading title={t('settings.orch.who')} />
        <p className="text-xs text-muted-foreground">
          {t('settings.orch.intro')}
        </p>
        {row('agent_id', 'agent', t('settings.entry.orchestrator-agent'), t('settings.orch.agentHint'), notSet(resolved?.agent_name), (control) => (
          <Select
            control={control} testId="settings-orchestrator-agent-select" disabled={disabled} value={form.agent_id ?? ''}
            options={choices(offered.map((a) => ({ value: a.id, label: a.name })), form.agent_id ?? '', form.agent_id ?? '')}
            onChange={(v): void => { save({ agent_id: orNull(v) }, 'agent_id'); }}
          />
        ))}
        {row('default_harness_id', 'cli', 'CLI', t('settings.defaults.cliRowHint'), notSet(resolved?.harness_display_name), (control) => (
          <Select
            control={control} testId="settings-orchestrator-cli-select" disabled={disabled} value={form.default_harness_id ?? ''}
            options={choices(defaultCliOptionsIn(defaultCliOptions(harnesses, form.default_harness_id ?? null), getLocale()), form.default_harness_id ?? '', form.default_harness_id ?? '')}
            onChange={(v): void => { save({ default_harness_id: orNull(v), model_override: null, effort_override: null }, 'default_harness_id'); }}
          />
        ))}
        {row('model_override', 'model', t('settings.entry.orchestrator-model'), t('settings.orch.modelHint'), notSet(resolved !== null ? modelLabel(resolved.harness_id, resolved.model_id) : null), (control) => (
          <Select
            control={control} testId="settings-orchestrator-model-select" disabled={disabled} value={form.model_override ?? ''}
            options={harnessId === null ? [defaultOption()] : choices(defaultCliOptionsIn(defaultCliModelOptions(harnesses, { harness_id: harnessId, model: form.model_override ?? null }), getLocale()), form.model_override ?? '', form.model_override ?? '')}
            onChange={(v): void => { save({ model_override: orNull(v), effort_override: null }, 'model_override'); }}
          />
        ))}
        {row('effort_override', 'effort', t('settings.entry.orchestrator-effort'), t('settings.orch.effortHint'), notSet(resolved !== null ? response?.resolved_effort ?? t('settings.orch.modelDefault') : null), (control) => (
          <Select
            control={control} testId="settings-orchestrator-effort-select" disabled={disabled} value={form.effort_override ?? ''}
            options={harnessId === null ? [defaultOption()] : choices(defaultCliOptionsIn(defaultCliEffortOptions(harnesses, { harness_id: harnessId, model: modelForEffort }), getLocale()), form.effort_override ?? '', form.effort_override ?? '')}
            onChange={(v): void => { save({ effort_override: orNull(v) }, 'effort_override'); }}
          />
        ))}
        {row('fallback_models', 'fallbacks', t('settings.entry.orchestrator-fallbacks'), t('settings.orch.fallbacksHint'),
          notSet(resolved === null ? null : ownFallbacks.length === 0 ? t('settings.orch.agentHasNone') : t('settings.orch.agentOwn', { list: ownFallbacks.map(entryLabel).join(', ') })), (control) => (
            <div className="flex flex-col items-end gap-2">
              {Array.from({ length: slots }, (_, i) => (
                <Select
                  key={`fallback-${String(i)}`} control={i === 0 ? control : undefined} ariaLabel={i === 0 ? undefined : t('settings.orch.fallbackN', { n: i + 1 })}
                  testId={`settings-orchestrator-fallback-${String(i)}`} disabled={disabled} value={slotValue(i)} options={slotOptions(i)}
                  onChange={(v): void => { pickFallback(i, v); }}
                />
              ))}
            </div>
          ))}
        <p role="status" data-testid="settings-orchestrator-status" className={cn('min-h-4 text-xs', loadFailed ? 'text-status-error' : 'text-status-warning')}>
          {status}
        </p>
        {isCodex ? (
          <p data-testid="settings-orchestrator-codex-note" className="mt-1 text-xs text-muted-foreground">
            {t('settings.orch.codexNote')}
          </p>
        ) : null}
      </div>
      <div className="flex flex-col gap-2">
        <SectionHeading title={t('settings.orch.mayDo')} />
        <ul className="flex flex-col gap-1 text-sm text-foreground" data-testid="settings-orchestrator-commands">
          {shown.length === 0
            ? <li className="text-muted-foreground">{t('settings.orch.nothing')}</li>
            : shown.map(([kind, text]) => <li key={kind} data-testid={`settings-orchestrator-command-${kind}`}>{text}</li>)}
        </ul>
      </div>
      <div className="flex flex-col gap-2">
        <SectionHeading title={t('settings.orch.mayNever')} />
        <ul className="flex flex-col gap-1 text-sm text-foreground" data-testid="settings-orchestrator-never">
          {Object.entries(NEVER_TEXT).map(([action, key]) => <li key={action} data-testid={`settings-orchestrator-never-${action}`}>{t(key)}</li>)}
        </ul>
      </div>
    </div>
  );
}
