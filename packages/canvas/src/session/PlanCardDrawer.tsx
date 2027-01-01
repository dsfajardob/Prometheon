import type { ReactElement } from 'react';
import type { SessionCard } from '@prometheon/contracts';
import { Button, DrawerLayer, DrawerShell, useI18n } from '@prometheon/ui';
import { formatBoardColumnLabel } from './sessionFormatters';
import { CardEstimateCompare } from './EstimateRanges';
import type { CardNumbers } from './EstimateRanges';

export interface PlanCardDrawerProps {
  readonly card: SessionCard;
  /** The cards it waits for and the cards that wait for it, directly. */
  readonly waitsFor: readonly string[];
  readonly neededBy: readonly string[];
  /** The codes it waits for that no card has any more; each can be removed. */
  readonly missingCodes: readonly string[];
  readonly onRemoveMissing: (code: string) => void;
  readonly folderLabel: string | null;
  /** Why the card is put off for later, or null while it is in the plan. */
  readonly laterReason: string | null;
  readonly onSetLater: (later: boolean) => void;
  readonly onClose: () => void;
  /** Its forecast, first estimate and actual; `hasForecast` when the session has a forecast at all. */
  readonly numbers: CardNumbers;
  readonly hasForecast: boolean;
  /** Its status in words when more than its column ("Done · lands on main after Integration"). */
  readonly statusWords?: string;
}

/** One card of the plan in full, with what it waits for and what waits for it. */
export function PlanCardDrawer(props: PlanCardDrawerProps): ReactElement {
  const { card, waitsFor, neededBy, missingCodes, onRemoveMissing, folderLabel, laterReason, onSetLater, onClose, numbers, hasForecast, statusWords } = props;
  const { t } = useI18n();
  const row = (label: string, value: string): ReactElement => (
    <div className="flex gap-3"><dt className="w-24 shrink-0 text-muted-foreground">{label}</dt><dd className="min-w-0 text-foreground">{value}</dd></div>
  );
  return (
    <DrawerLayer>
      <DrawerShell title={card.title} subtitle={card.code} onClose={onClose} testId="plan-card-drawer">
        <div className="space-y-4 text-sm">
          {card.brief.trim().length > 0 ? <p className="text-foreground">{card.brief}</p> : null}
          {card.acceptance_criteria != null && card.acceptance_criteria.trim().length > 0 ? (
            <p className="text-muted-foreground">{card.acceptance_criteria}</p>
          ) : null}
          <dl className="space-y-1.5 text-xs">
            {row(t('workspacePages.col.status'), statusWords ?? formatBoardColumnLabel(card.column))}
            {row(t('planCard.waitsFor'), waitsFor.length > 0 ? waitsFor.join(', ') : t('planCard.nothing'))}
            {row(t('planCard.neededBy'), neededBy.length > 0 ? neededBy.join(', ') : t('planCard.nothing'))}
            {folderLabel !== null ? row(t('dashboard.folder'), folderLabel) : null}
            {row(t('planCard.size'), card.size)}
            {row(t('plan.owner'), card.assigned_agent_name ?? t('plan.noOwner'))}
          </dl>
          <CardEstimateCompare card={card} numbers={numbers} hasForecast={hasForecast} />
          {missingCodes.length > 0 ? (
            <div data-testid="plan-card-drawer-missing" className="space-y-1.5 text-xs">
              <p className="text-status-error">{t('planCard.missing')}</p>
              {missingCodes.map((code) => (
                <div key={code} className="flex items-center justify-between gap-2">
                  <span className="font-mono text-muted-foreground">{code}</span>
                  <Button variant="secondary" size="sm" testId={`plan-card-drawer-remove-${code}`} onClick={() => { onRemoveMissing(code); }}>{t('project.remove')}</Button>
                </div>
              ))}
            </div>
          ) : null}
          {laterReason !== null ? <p data-testid="plan-card-drawer-later" className="text-xs text-muted-foreground">{laterReason}</p> : null}
          {card.column === 'Backlog' ? (
            <Button variant="secondary" testId="plan-card-drawer-later-toggle" onClick={() => { onSetLater(card.later !== true); }}>
              {card.later === true ? t('planCard.putBack') : t('planCard.putOff')}
            </Button>
          ) : null}
        </div>
      </DrawerShell>
    </DrawerLayer>
  );
}
