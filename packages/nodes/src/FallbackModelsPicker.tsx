import type { ReactElement } from 'react';
import type {
  FallbackEntry, HarnessId, HarnessModelDef, HarnessOverview, ModelCatalogOverridesFile,
} from '@prometheon/contracts';
import { Badge, Icon, NativeSelect, getLocale, part, translate, useI18n } from '@prometheon/ui';

/** The model id prefix that points an agent at the user's local model server (`local/<id>`). */
export const LOCAL_MODEL_PREFIX = 'local/';
/** At most this many fallbacks (`MAX_FALLBACKS` in the contracts crate). */
export const MAX_FALLBACKS = 3;

/** What the agent's work needs from any harness it moves to (mirrors the engine's fallback check). */
export interface FallbackNeeds {
  readonly shell: boolean;
  readonly mcp: boolean;
}

export type FallbackTier = 'local' | 'free' | 'plan' | 'billed';
const TIER_ORDER: readonly FallbackTier[] = ['local', 'free', 'plan', 'billed'];

export interface FallbackCandidate {
  readonly entry: FallbackEntry;
  readonly label: string;
  readonly tier: FallbackTier;
  /** Why this model cannot take the agent's work, or `null` when it can. */
  readonly refusal: string | null;
}

function tierOf(model: HarnessModelDef): FallbackTier {
  if (model.id.startsWith(LOCAL_MODEL_PREFIX)) return 'local';
  const price = model.price_per_mtok;
  if (price === undefined || price === null) return 'plan';
  return price.input === 0 && price.output === 0 ? 'free' : 'billed';
}

/** A harness's models: the daemon's merged catalog when it has one, plus the descriptor's (local) models. */
export function fallbackModelsFor(harness: HarnessOverview, catalog: ModelCatalogOverridesFile | null): HarnessModelDef[] {
  const merged = (catalog?.merged?.[harness.descriptor.harness_id]?.entries ?? [])
    .filter((e) => e.removed !== true).map((e) => e.model);
  const known = new Set(merged.map((m) => m.id));
  return [...merged, ...harness.descriptor.models.filter((m) => !known.has(m.id))];
}

/** Installed models an agent may fall back to: local, free, plan, then billed, incompatible ones with a reason. */
export function proposeFallbackCandidates(
  harnesses: readonly HarnessOverview[], catalog: ModelCatalogOverridesFile | null, needs: FallbackNeeds,
): FallbackCandidate[] {
  const out: FallbackCandidate[] = [];
  for (const h of harnesses) {
    if (!h.detection.installed) continue;
    const caps = h.descriptor.capabilities;
    const missing = needs.shell && caps.permission_rules !== true ? 'fallback.cannotShell' : needs.mcp && caps.mcp !== true ? 'fallback.cannotMcp' : null;
    for (const model of fallbackModelsFor(h, catalog)) {
      out.push({
        entry: { harness_id: h.descriptor.harness_id, model: model.id, effort: model.default_effort ?? null },
        label: `${model.label} · ${h.descriptor.display_name}`,
        tier: tierOf(model),
        refusal: missing === null ? null : translate(getLocale(), missing, { cli: h.descriptor.display_name }),
      });
    }
  }
  return out.sort((a, b) => TIER_ORDER.indexOf(a.tier) - TIER_ORDER.indexOf(b.tier));
}

const keyOf = (e: FallbackEntry): string => `${e.harness_id}::${e.model}`;

export interface FallbackModelsPickerProps {
  readonly harnesses: readonly HarnessOverview[];
  readonly catalog?: ModelCatalogOverridesFile | null | undefined;
  /** The agent's own harness and model, never proposed as its fallback. */
  readonly primary: { readonly harnessId: HarnessId; readonly model: string } | null;
  readonly needs: FallbackNeeds;
  readonly value: readonly FallbackEntry[];
  readonly whenJudging: boolean;
  readonly disabled?: boolean | undefined;
  readonly onChange: (next: FallbackEntry[]) => void;
  readonly onWhenJudgingChange: (next: boolean) => void;
}

export function FallbackModelsPicker(props: FallbackModelsPickerProps): ReactElement {
  const { harnesses, catalog = null, primary, needs, value, whenJudging, disabled = false, onChange, onWhenJudgingChange } = props;
  const { t } = useI18n();
  // A fallback on the agent's own CLI is never used: a hold stops the whole CLI.
  const candidates = proposeFallbackCandidates(harnesses, catalog, needs).map((c) =>
    primary !== null && c.refusal === null && c.entry.harness_id === primary.harnessId ? { ...c, refusal: t('fallback.sameCli') } : c);
  const byKey = new Map(candidates.map((c) => [keyOf(c.entry), c]));
  const chosen = new Set(value.map(keyOf));
  const primaryKey = primary === null ? '' : `${primary.harnessId}::${primary.model}`;
  const proposals = candidates.filter((c) => !chosen.has(keyOf(c.entry)) && keyOf(c.entry) !== primaryKey);

  function move(index: number): void {
    const next = [...value];
    const [item] = next.splice(index, 1);
    if (item !== undefined) next.splice(index - 1, 0, item);
    onChange(next);
  }

  return (
    <div data-testid="agent-fallback-section" className="space-y-2.5">
      <p className="text-xs font-medium text-foreground">{t('fallback.title')}</p>
      {value.length === 0 ? (
        <p className="text-xs text-muted-foreground">
          {t('fallback.none')}
        </p>
      ) : (
        <ol className="space-y-1">
          {value.map((entry, idx) => {
            const known = byKey.get(keyOf(entry));
            return (
              <li key={keyOf(entry)} data-testid={`agent-fallback-entry-${String(idx)}`} className="flex items-center gap-2 text-xs text-foreground">
                <span className="tabular-nums text-muted-foreground">{idx + 1}</span>
                <span className="min-w-0 truncate">{known?.label ?? `${entry.model} · ${entry.harness_id}`}</span>
                {entry.effort !== undefined && entry.effort !== null ? <span className="text-muted-foreground">{entry.effort}</span> : null}
                {known?.tier === 'billed' ? <Badge tone="warning" className="px-1.5 py-0 text-2xs">{t('fallback.tier.billed')}</Badge> : null}
                {known?.refusal !== undefined && known.refusal !== null ? <span className="text-status-error">{known.refusal}</span> : null}
                <span className="ml-auto flex items-center gap-1">
                  {idx > 0 ? (
                    <button {...part('button', { variant: 'ghost', size: 'icon-sm', state: { disabled } })} type="button" disabled={disabled} aria-label={t('fallback.earlier', { model: entry.model })} onClick={(): void => { move(idx); }} className="text-muted-foreground transition-colors hover:text-foreground">
                      <Icon name="arrow-up" className="h-3 w-3" aria-hidden="true" />
                    </button>
                  ) : null}
                  <button {...part('button', { variant: 'ghost', size: 'icon-sm', state: { disabled } })} type="button" disabled={disabled} aria-label={t('fallback.remove', { model: entry.model })} onClick={(): void => { onChange(value.filter((_, i) => i !== idx)); }} className="text-muted-foreground transition-colors hover:text-foreground">
                    <Icon name="x" className="h-3 w-3" aria-hidden="true" />
                  </button>
                </span>
              </li>
            );
          })}
        </ol>
      )}
      {value.length < MAX_FALLBACKS ? (
        <NativeSelect
          id="agent-fallback-add" label={t('fallback.add')} testId="agent-fallback-add" value="" disabled={disabled}
          placeholder={t('fallback.choose')}
          onChange={(key): void => {
            const picked = byKey.get(key);
            if (picked !== undefined && picked.refusal === null) onChange([...value, picked.entry]);
          }}
          options={proposals.map((c) => ({
            value: keyOf(c.entry),
            label: c.refusal !== null ? `${c.label} — ${c.refusal}` : c.tier === 'plan' ? c.label : `${c.label} · ${t(`fallback.tier.${c.tier}`)}`,
            disabled: c.refusal !== null,
          }))}
        />
      ) : null}
      <label htmlFor="agent-fallback-when-judging" className="flex cursor-pointer items-center gap-2 pt-1 text-xs text-foreground">
        <input
          {...part('checkbox', { state: { checked: whenJudging, disabled } })}
          id="agent-fallback-when-judging" type="checkbox" disabled={disabled} checked={whenJudging}
          onChange={(event): void => { onWhenJudgingChange(event.currentTarget.checked); }}
          className="h-3.5 w-3.5 accent-primary"
        />
        <span>{t('fallback.whenJudging')}</span>
      </label>
      {whenJudging ? (
        <p data-testid="agent-fallback-judging-warning" className="text-xs text-status-warning">
          {t('fallback.judgingWarning')}
        </p>
      ) : (
        <p className="text-xs text-muted-foreground">{t('fallback.judgingWait')}</p>
      )}
    </div>
  );
}
