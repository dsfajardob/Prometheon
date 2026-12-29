import type { ReactElement } from 'react';
import type {
  DisabledImpactSeverity,
  DisabledNodeEffect,
} from '@prometheon/contracts';
import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Badge,
  Button,
  Icon,
  formatNumber,
  getLocale,
  part,
  translate,
  useI18n,
} from '@prometheon/ui';
import type { BadgeTone, MessageKey } from '@prometheon/ui';

const say = (key: MessageKey, params?: Record<string, string>): string => translate(getLocale(), key, params);

export type DisableImpactConfirmModalMode = 'disable_node' | 'start_run';

export interface DisableImpactConfirmModalProps {
  readonly open: boolean;
  readonly mode?: DisableImpactConfirmModalMode | undefined;
  readonly targetLabel?: string | undefined;
  readonly effects: readonly DisabledNodeEffect[];
  readonly loading?: boolean | undefined;
  readonly onConfirm: () => void;
  readonly onCancel: () => void;
}

interface SeverityDisplayMeta {
  readonly tone: BadgeTone;
  readonly label: string;
}

function getSeverityMeta(severity: DisabledImpactSeverity): SeverityDisplayMeta {
  switch (severity) {
    case 'no_effect':
      return { tone: 'neutral', label: say('disableImpact.noEffect') };
    case 'changes_flow':
      return { tone: 'warning', label: say('disableImpact.changes') };
    case 'breaks_flow':
      return { tone: 'danger', label: say('disableImpact.breaks') };
    default:
      return severity satisfies never;
  }
}

function getModalCopy(
  mode: DisableImpactConfirmModalMode,
  targetLabel?: string,
): {
  readonly heading: string;
  readonly subtitle: string;
  readonly confirmLabel: string;
  readonly cancelLabel: string;
} {
  switch (mode) {
    case 'disable_node':
      return {
        heading:
          targetLabel !== undefined && targetLabel.length > 0
            ? say('disableImpact.disableHeading', { label: targetLabel })
            : say('disableImpact.disableNode'),
        subtitle: say('disableImpact.disableSubtitle'),
        confirmLabel: say('disableImpact.disableAnyway'),
        cancelLabel: say('ui.common.cancel'),
      };
    case 'start_run':
      return {
        heading:
          targetLabel !== undefined && targetLabel.length > 0
            ? say('disableImpact.startHeading', { label: targetLabel })
            : say('disableImpact.startRun'),
        subtitle: say('disableImpact.startSubtitle'),
        confirmLabel: say('disableImpact.startAnyway'),
        cancelLabel: say('disableImpact.goBack'),
      };
    default:
      return mode satisfies never;
  }
}

export function DisableImpactConfirmModal(
  props: DisableImpactConfirmModalProps,
): ReactElement | null {
  const {
    open,
    mode = 'disable_node',
    targetLabel,
    effects,
    loading = false,
    onConfirm,
    onCancel,
  } = props;
  const { locale, t } = useI18n();

  if (!open) {
    return null;
  }

  const copy = getModalCopy(mode, targetLabel);
  const hasBreakingEffect = effects.some(
    (effect) => effect.severity === 'breaks_flow',
  );

  return (
    <AlertDialog
      open={open}
      onOpenChange={(nextOpen): void => {
        if (!nextOpen) {
          onCancel();
        }
      }}
    >
      <AlertDialogContent
        testId="disable-impact-confirm-modal"
        className="max-w-lg"
      >
        <AlertDialogHeader className="flex-row items-start justify-between gap-3 pr-5">
          <div className="flex min-w-0 items-start gap-2.5">
            <Icon name="alert-triangle"
              className={
                hasBreakingEffect
                  ? 'mt-0.5 h-4 w-4 shrink-0 text-status-error'
                  : 'mt-0.5 h-4 w-4 shrink-0 text-status-warning'
              }
              aria-hidden="true"
            />
            <div className="min-w-0 space-y-0.5">
              <AlertDialogTitle className="text-popover-foreground">
                {copy.heading}
              </AlertDialogTitle>
              <AlertDialogDescription>
                {copy.subtitle}
              </AlertDialogDescription>
            </div>
          </div>

          <Button
            variant="ghost"
            size="icon-sm"
            ariaLabel={t('disableImpact.close')}
            onClick={onCancel}
            className="shrink-0"
          >
            <Icon name="x" className="h-4 w-4" aria-hidden="true" />
          </Button>
        </AlertDialogHeader>

        <div className="min-h-0 max-h-72 flex-1 space-y-2.5 overflow-y-auto px-5 py-4">
          {loading && effects.length === 0 ? (
            <p {...part('well')} className="rounded-lg border border-border bg-muted/50 px-3 py-2.5 text-xs text-muted-foreground">
              {t('disableImpact.checking')}
            </p>
          ) : effects.length === 0 ? (
            <p {...part('well')} className="rounded-lg border border-border bg-muted/50 px-3 py-2.5 text-xs text-muted-foreground">
              {t('disableImpact.noDetails')}
            </p>
          ) : (
            effects.map((effect) => {
              const severityMeta = getSeverityMeta(effect.severity);
              return (
                <div
                  {...part('card')}
                  key={effect.node_id}
                  data-testid={`disable-impact-effect-${effect.node_id}`}
                  className="space-y-2 rounded-lg border border-border bg-card p-3 text-xs"
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="truncate font-mono text-2xs font-medium text-foreground">
                      {effect.node_id}
                    </span>
                    <Badge
                      tone={severityMeta.tone}
                      testId={`disable-impact-severity-${effect.node_id}`}
                    >
                      {severityMeta.label}
                    </Badge>
                  </div>

                  <p className="text-mid leading-snug text-foreground">
                    {effect.summary}
                  </p>

                  {effect.affected_downstream.length > 0 ? (
                    <div className="flex flex-wrap items-center gap-1.5 text-2xs text-muted-foreground">
                      <span className="font-medium tabular-nums">
                        {t('disableImpact.downstream', { n: formatNumber(effect.affected_downstream.length, locale) })}
                      </span>
                      {effect.affected_downstream.map((downstreamId) => (
                        <span
                          {...part('chip', { tone: 'neutral' })}
                          key={downstreamId}
                          className="rounded-sm border border-border bg-muted px-1.5 py-0.5 font-mono text-2xs text-foreground"
                        >
                          {downstreamId}
                        </span>
                      ))}
                    </div>
                  ) : null}

                  {effect.validation_errors.length > 0 ? (
                    <ul className="space-y-1 rounded-md border border-status-error/30 bg-status-error/8 px-2.5 py-2 text-2xs text-status-error">
                      {effect.validation_errors.map((errMsg, index) => (
                        <li key={`${effect.node_id}-err-${String(index)}`}>
                          {errMsg}
                        </li>
                      ))}
                    </ul>
                  ) : null}
                </div>
              );
            })
          )}
        </div>

        <AlertDialogFooter>
          <Button
            variant="secondary"
            size="md"
            onClick={onCancel}
            testId="disable-impact-cancel-button"
          >
            <span>{copy.cancelLabel}</span>
          </Button>
          <Button
            variant={hasBreakingEffect ? 'danger' : 'primary'}
            size="md"
            onClick={onConfirm}
            disabled={loading}
            ariaBusy={loading}
            testId="disable-impact-confirm-button"
          >
            <span>{loading ? t('flowGraph.validation.checking') : copy.confirmLabel}</span>
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
