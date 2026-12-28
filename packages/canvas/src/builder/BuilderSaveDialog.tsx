import { useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentProfile,
  BuilderConflictChoice,
  BuilderDraft,
  BuilderSaveConflict,
  BuilderSavePreview,
  BuilderSaveRequest,
  FlowSummary,
} from '@prometheon/contracts';
import {
  Badge,
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  ErrorBanner,
  Icon,
  cn,
  formatNumber,
  getLocale,
  part,
  translate,
  useI18n,
} from '@prometheon/ui';
import type { Locale, MessageKey } from '@prometheon/ui';

export interface BuilderSaveDialogProps {
  readonly open: boolean;
  readonly draft: BuilderDraft | null;
  readonly savePreview: BuilderSavePreview | null;
  readonly loadingPreview?: boolean | undefined;
  readonly saving?: boolean | undefined;
  readonly error?: string | null | undefined;
  readonly existingAgents?: readonly AgentProfile[] | undefined;
  readonly existingFlows?: readonly FlowSummary[] | undefined;
  readonly onConfirmSave: (request: BuilderSaveRequest) => void | Promise<void>;
  readonly onClose: () => void;
}

export interface DraftSaveSummary {
  readonly creations: readonly string[];
  readonly edits: readonly string[];
  readonly collisions: readonly string[];
}

const CONFLICT_CHOICES: readonly {
  readonly value: BuilderConflictChoice;
  readonly label: MessageKey;
}[] = [
  { value: 'overwrite', label: 'builder.saveDialog.overwrite' },
  { value: 'save_as_copy', label: 'builder.saveDialog.saveAsCopy' },
  { value: 'skip', label: 'builder.saveDialog.skip' },
];

export function getConflictResolutionKey(conflict: BuilderSaveConflict): string {
  return `${conflict.target_kind}:${conflict.target_id}`;
}

export function summarizeDraftForSave(
  draft: BuilderDraft | null,
  existingAgents: readonly AgentProfile[],
  existingFlows: readonly FlowSummary[],
  locale: Locale = getLocale(),
): DraftSaveSummary {
  if (draft === null) return { creations: [], edits: [], collisions: [] };
  const creations: string[] = [];
  const edits: string[] = [];
  const collisions: string[] = [];
  for (const agent of draft.current.agents ?? []) {
    const label = translate(locale, 'builder.saveDialog.agentLine', { name: agent.config.name });
    if (agent.is_new) creations.push(label);
    else edits.push(label);
    const norm = agent.config.name.trim().toLowerCase();
    if (norm.length > 0 && existingAgents.some((a) => a.id !== agent.agent_id && a.name.trim().toLowerCase() === norm)) {
      collisions.push(translate(locale, 'builder.saveDialog.agentExists', { name: agent.config.name }));
    }
  }
  for (const flow of draft.current.flows ?? []) {
    const label = translate(locale, 'builder.saveDialog.flowLine', { name: flow.config.name });
    if (flow.is_new) creations.push(label);
    else edits.push(label);
    const norm = flow.config.name.trim().toLowerCase();
    if (norm.length > 0 && existingFlows.some((f) => f.id !== flow.flow_id && f.name.trim().toLowerCase() === norm)) {
      collisions.push(translate(locale, 'builder.saveDialog.flowExists', { name: flow.config.name }));
    }
  }
  return { creations, edits, collisions };
}

export function BuilderSaveDialog(props: BuilderSaveDialogProps): ReactElement | null {
  const {
    open,
    draft,
    savePreview,
    loadingPreview = false,
    saving = false,
    error = null,
    existingAgents = [],
    existingFlows = [],
    onConfirmSave,
    onClose,
  } = props;

  const resetKey = `${open ? '1' : '0'}:${draft?.id ?? ''}:${savePreview?.draft_id ?? ''}`;
  const [lastResetKey, setLastResetKey] = useState<string>(resetKey);
  const [approvedIds, setApprovedIds] = useState<readonly string[]>([]);
  const [conflictChoices, setConflictChoices] = useState<Readonly<Record<string, BuilderConflictChoice>>>({});
  const { locale, t } = useI18n();

  if (lastResetKey !== resetKey) {
    setLastResetKey(resetKey);
    setApprovedIds([]);
    setConflictChoices({});
  }

  if (!open) return null;

  const summary = summarizeDraftForSave(draft, existingAgents, existingFlows, locale);
  const validationErrors = savePreview?.errors ?? [];
  const hasValidationErrors = savePreview === null || !savePreview.valid || validationErrors.length > 0;
  const conflicts = savePreview?.conflicts ?? [];
  const permissions = savePreview?.proposed_permissions ?? [];
  const hasUnresolvedConflicts = conflicts.some((c) => conflictChoices[getConflictResolutionKey(c)] === undefined);
  const canConfirm = !loadingPreview && !saving && draft !== null && !hasValidationErrors && !hasUnresolvedConflicts;

  const togglePermission = (id: string, checked: boolean): void => {
    setApprovedIds((prev) => (checked ? (prev.includes(id) ? prev : [...prev, id]) : prev.filter((item) => item !== id)));
  };

  const handleConfirm = (): void => {
    if (!canConfirm) return;
    const conflict_resolutions: Record<string, BuilderConflictChoice> = {};
    for (const conflict of conflicts) {
      const key = getConflictResolutionKey(conflict);
      const choice = conflictChoices[key];
      if (choice !== undefined) conflict_resolutions[key] = choice;
    }
    void onConfirmSave({
      approved_permission_ids: [...approvedIds],
      ...(Object.keys(conflict_resolutions).length > 0 ? { conflict_resolutions } : {}),
    });
  };

  return (
    <Dialog open={open} onOpenChange={(next): void => { if (!next && !saving) onClose(); }}>
      <DialogContent testId="builder-save-dialog" showCloseButton={!saving} className="max-w-2xl">
        <DialogHeader>
          <DialogTitle>{t('builder.saveDialog.title')}</DialogTitle>
          <DialogDescription>
            {t('builder.saveDialog.description')}
          </DialogDescription>
        </DialogHeader>

        <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-5 py-4 text-xs">
          {error !== null && error.trim().length > 0 ? (
            <ErrorBanner title={t('builder.saveDialog.failed')} messages={[error]} testId="builder-save-error-banner" />
          ) : null}

          {loadingPreview ? (
            <p data-testid="builder-save-loading" className="text-muted-foreground">{t('builder.saveDialog.checking')}</p>
          ) : null}

          {!loadingPreview && hasValidationErrors ? (
            <ErrorBanner
              title={t('builder.saveDialog.invalid')}
              messages={validationErrors.length > 0 ? validationErrors : [t('builder.saveDialog.validationFailed')]}
              testId="builder-save-validation-errors"
            />
          ) : null}

          {(savePreview?.warnings.length ?? 0) > 0 ? (
            <div data-testid="builder-save-warnings" className="space-y-1 rounded-lg border border-status-warning/40 bg-status-warning/10 p-3 text-foreground">
              <div className="flex items-center gap-1.5 font-semibold text-status-warning">
                <Icon name="alert-triangle" className="size-3.5" aria-hidden="true" />
                <span>{t('builder.saveDialog.warnings')}</span>
              </div>
              {savePreview?.warnings.map((w, idx) => <p key={`${String(idx)}:${w}`}>{w}</p>)}
            </div>
          ) : null}

          <section {...part('card')} data-testid="builder-save-summary" className="space-y-2 rounded-lg border border-border bg-card p-3 text-card-foreground">
            <div className="flex flex-wrap items-center gap-2">
              <Badge tone="info" className="tabular-nums">{t('builder.saveDialog.creations', { n: formatNumber(summary.creations.length, locale) })}</Badge>
              <Badge tone="warning" className="tabular-nums">{t('builder.saveDialog.edits', { n: formatNumber(summary.edits.length, locale) })}</Badge>
              <Badge tone={summary.collisions.length > 0 ? 'danger' : 'neutral'} className="tabular-nums">
                {t('builder.saveDialog.collisions', { n: formatNumber(summary.collisions.length, locale) })}
              </Badge>
            </div>
            {(savePreview?.human_summary.length ?? 0) > 0 ? (
              <ul className="space-y-1 text-muted-foreground">
                {savePreview?.human_summary.map((line, i) => <li key={`${String(i)}:${line}`}>{`• ${line}`}</li>)}
              </ul>
            ) : (
              <ul className="space-y-1 text-muted-foreground">
                {[...summary.creations, ...summary.edits].map((line, i) => <li key={`${String(i)}:${line}`}>{`• ${line}`}</li>)}
              </ul>
            )}
            {summary.collisions.length > 0 ? (
              <ul data-testid="builder-save-collisions" className="space-y-1 text-status-warning">
                {summary.collisions.map((c, i) => <li key={`${String(i)}:${c}`}>{t('builder.saveDialog.collision', { what: c })}</li>)}
              </ul>
            ) : null}
          </section>

          {conflicts.length > 0 ? (
            <section data-testid="builder-save-conflicts" className="space-y-2">
              <h3 className="text-2xs font-semibold uppercase tracking-wide text-muted-foreground">
                {t('builder.saveDialog.conflicts')}
              </h3>
              {conflicts.map((conflict) => {
                const key = getConflictResolutionKey(conflict);
                const selected = conflictChoices[key];
                return (
                  <div key={key} {...part('card')} data-testid={`builder-save-conflict-${conflict.target_id}`} className="space-y-2 rounded-lg border border-status-warning/40 bg-card p-3">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex items-center gap-1.5">
                        <Badge variant="outline">{conflict.target_kind}</Badge>
                        <span className="font-semibold text-foreground">{conflict.target_name}</span>
                      </div>
                      {conflict.expected_revision != null && conflict.current_revision != null ? (
                        <span className="font-mono text-2xs tabular-nums text-muted-foreground">
                          {`v${String(conflict.expected_revision)} -> v${String(conflict.current_revision)}`}
                        </span>
                      ) : null}
                    </div>
                    <p className="text-muted-foreground">{conflict.reason}</p>
                    <div role="radiogroup" aria-label={t('builder.saveDialog.conflictFor', { name: conflict.target_name })} className="flex flex-wrap gap-1.5">
                      {CONFLICT_CHOICES.map((opt) => {
                        const isPicked = selected === opt.value;
                        return (
                          <button
                            {...part('chip', { state: { pressed: isPicked } })}
                            key={opt.value}
                            type="button"
                            role="radio"
                            aria-checked={isPicked}
                            data-testid={`builder-conflict-choice-${conflict.target_id}-${opt.value}`}
                            onClick={(): void => {
                              setConflictChoices((prev) => ({ ...prev, [key]: opt.value }));
                            }}
                            className={cn(
                              'cursor-pointer rounded-md border px-2.5 py-1 text-xs font-medium transition-colors',
                              isPicked ? 'border-primary bg-primary/15 text-foreground' : 'border-border bg-muted/40 text-muted-foreground hover:text-foreground',
                            )}
                          >
                            {t(opt.label)}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                );
              })}
            </section>
          ) : null}

          {permissions.length > 0 ? (
            <section data-testid="builder-save-permissions" className="space-y-2">
              <div className="flex items-center gap-1.5 text-2xs font-semibold uppercase tracking-wide text-muted-foreground">
                <Icon name="shield-alert" className="size-3.5 text-status-warning" aria-hidden="true" />
                <span>{t('builder.saveDialog.permissions')}</span>
              </div>
              <div className="space-y-1.5">
                {permissions.map((perm) => {
                  const checked = approvedIds.includes(perm.id);
                  return (
                    <label
                      {...part('row')}
                      key={perm.id}
                      data-testid={`builder-permission-row-${perm.id}`}
                      className="flex cursor-pointer items-start gap-2.5 rounded-lg border border-border bg-card p-2.5 text-card-foreground hover:border-border-strong"
                    >
                      <input
                        {...part('checkbox', { state: { checked } })}
                        type="checkbox"
                        data-testid={`builder-permission-checkbox-${perm.id}`}
                        checked={checked}
                        onChange={(e): void => { togglePermission(perm.id, e.currentTarget.checked); }}
                        className="mt-0.5 h-3.5 w-3.5 rounded-sm border-input accent-primary"
                      />
                      <div className="min-w-0 flex-1 space-y-0.5">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="font-medium text-foreground">{perm.target_name}</span>
                          <Badge tone="warning" variant="outline">{perm.permission}</Badge>
                        </div>
                        <p className="text-2xs text-muted-foreground">{perm.description}</p>
                      </div>
                    </label>
                  );
                })}
              </div>
            </section>
          ) : null}

          {savePreview !== null && savePreview.json_diff.trim().length > 0 ? (
            <details {...part('well')} className="rounded-lg border border-border bg-muted/30 p-2.5">
              <summary {...part('button', { variant: 'ghost' })} className="cursor-pointer text-2xs font-medium text-muted-foreground hover:text-foreground">
                {t('builder.saveDialog.diffPreview')}
              </summary>
              <pre className="mt-2 max-h-40 overflow-auto font-mono text-2xs text-foreground">{savePreview.json_diff}</pre>
            </details>
          ) : null}
        </div>

        <DialogFooter>
          <Button variant="ghost" size="sm" disabled={saving} testId="builder-save-cancel-btn" onClick={onClose}>
            {t('ui.common.cancel')}
          </Button>
          <Button variant="primary" size="sm" disabled={!canConfirm} testId="builder-save-confirm-btn" onClick={handleConfirm}>
            {saving ? t('builder.saveDialog.saving') : t('builder.saveDialog.confirm')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
