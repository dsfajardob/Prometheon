import type { BreakReason, QuotaStatus } from '@prometheon/contracts';
import type { BadgeTone, UiQuotaKind } from '@prometheon/ui';

export interface QuotaUiProps {
  readonly kind: UiQuotaKind;
  readonly detail?: string;
}

export function extractQuotaUiProps(quota: QuotaStatus): QuotaUiProps {
  if (quota === 'Healthy') {
    return { kind: 'Healthy' };
  }

  if ('Warning' in quota) {
    const message = quota.Warning.message.trim();
    return message.length > 0
      ? { kind: 'Warning', detail: message }
      : { kind: 'Warning' };
  }

  if ('Exhausted' in quota) {
    const provider = quota.Exhausted.provider.trim();
    const resetMs = quota.Exhausted.reset_unix_ms;
    const resetLabel =
      typeof resetMs === 'number' && Number.isFinite(resetMs)
        ? `reset ${new Date(resetMs).toISOString()}`
        : undefined;

    if (provider.length > 0 && resetLabel !== undefined) {
      return {
        kind: 'Exhausted',
        detail: `${provider} (${resetLabel})`,
      };
    }
    if (provider.length > 0) {
      return {
        kind: 'Exhausted',
        detail: provider,
      };
    }
    if (resetLabel !== undefined) {
      return {
        kind: 'Exhausted',
        detail: resetLabel,
      };
    }
    return { kind: 'Exhausted' };
  }

  return quota satisfies never;
}

export function formatBreakReason(reason: BreakReason): string {
  if (typeof reason === 'string') {
    switch (reason) {
      case 'MaxIterationsReached':
        return 'Max iterations reached';
      case 'TimeoutReached':
        return 'Timeout reached';
      case 'LoopTokenBudgetReached':
        return 'Loop token budget reached';
      case 'RunTokenBudgetReached':
        return 'Run token budget reached';
      default:
        return reason satisfies never;
    }
  }

  if ('DataConditionMet' in reason) {
    return `Data condition #${String(reason.DataConditionMet.predicate_index + 1)} met`;
  }

  if ('QuotaTriggered' in reason) {
    const quotaUi = extractQuotaUiProps(reason.QuotaTriggered.status);
    return quotaUi.detail !== undefined
      ? `Quota triggered (${quotaUi.kind}: ${quotaUi.detail})`
      : `Quota triggered (${quotaUi.kind})`;
  }

  return reason satisfies never;
}

export function getBreakReasonTone(reason: BreakReason): BadgeTone {
  if (typeof reason === 'string') {
    switch (reason) {
      case 'MaxIterationsReached':
      case 'TimeoutReached':
      case 'LoopTokenBudgetReached':
      case 'RunTokenBudgetReached':
        return 'warning';
      default:
        return reason satisfies never;
    }
  }

  if ('DataConditionMet' in reason) {
    return 'success';
  }

  if ('QuotaTriggered' in reason) {
    const quotaUi = extractQuotaUiProps(reason.QuotaTriggered.status);
    return quotaUi.kind === 'Exhausted' ? 'danger' : 'warning';
  }

  return reason satisfies never;
}

export function formatDurationMs(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) {
    return '0ms';
  }
  if (ms < 1000) {
    return `${String(Math.round(ms))}ms`;
  }
  if (ms < 60_000) {
    const seconds = Math.round(ms / 1000);
    return `${String(seconds)}s`;
  }
  const totalSeconds = Math.round(ms / 1000);
  const minutes = Math.floor(totalSeconds / 60);
  const remainderSeconds = totalSeconds % 60;
  return remainderSeconds === 0
    ? `${String(minutes)}m`
    : `${String(minutes)}m ${String(remainderSeconds)}s`;
}
