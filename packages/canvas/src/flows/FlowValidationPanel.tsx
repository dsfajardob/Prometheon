import type { ReactElement } from 'react';
import type { FlowNode, FlowTurnDef, ValidationDiagnostic } from '@prometheon/contracts';
import type { ValidationFinding } from '@prometheon/domain';
import { Badge, Icon, formatNumber, part, useI18n } from '@prometheon/ui';
import { diagnosticText } from './validationWords';

export interface FlowValidationPanelProps {
  readonly diagnostics: readonly ValidationDiagnostic[];
  /** The latest local check, which says each diagnostic in the person's language. */
  readonly findings?: readonly ValidationFinding[] | undefined;
  readonly nodes: readonly FlowNode[];
  readonly turns: readonly FlowTurnDef[];
  readonly isValidating?: boolean | undefined;
  readonly onSelectDiagnostic: (diagnostic: ValidationDiagnostic) => void;
  readonly onClose: () => void;
}

function targetLabelFor(d: ValidationDiagnostic, nodes: readonly FlowNode[], turns: readonly FlowTurnDef[]): string | null {
  const nid = d.node_id ?? d.loop_id ?? null;
  if (nid !== null) {
    const node = nodes.find((n) => n.id === nid);
    return node !== undefined ? (node.label.trim() || node.id) : nid;
  }
  return d.turn_id != null ? (turns.find((t) => t.id === d.turn_id)?.title ?? d.turn_id) : (d.edge_id ?? null);
}

export function FlowValidationPanel(props: FlowValidationPanelProps): ReactElement {
  const { diagnostics, findings, nodes, turns, isValidating = false, onSelectDiagnostic, onClose } = props;
  const errors = diagnostics.filter((d) => d.severity === 'error');
  const warnings = diagnostics.filter((d) => d.severity === 'warning');
  const ordered = [...errors, ...warnings];
  const { locale, t } = useI18n();
  const count = (n: number, noun: 'errors' | 'warnings'): string => t(`flowGraph.validation.${noun}.${n === 1 ? 'one' : 'other'}`, { count: formatNumber(n, locale) });

  return (
    <aside {...part('panel')} data-testid="flow-validation-panel" aria-label={t('flowGraph.validation.label')} className="flex max-h-[420px] w-96 max-w-[calc(100%-1.5rem)] flex-col overflow-hidden rounded-xl border border-border bg-popover/95 text-popover-foreground shadow-pop backdrop-blur-md">
      <div className="flex items-center justify-between gap-2 border-b border-border px-3 py-2">
        <div className="flex min-w-0 items-center gap-2">
          <span className="text-xs font-semibold text-foreground">{t('flowGraph.validation.title')}</span>
          <Badge tone={errors.length > 0 ? 'danger' : 'neutral'} testId="validation-panel-error-count" className="tabular-nums">{count(errors.length, 'errors')}</Badge>
          <Badge tone={warnings.length > 0 ? 'warning' : 'neutral'} testId="validation-panel-warning-count" className="tabular-nums">{count(warnings.length, 'warnings')}</Badge>
          {isValidating ? <span className="text-3xs text-muted-foreground">{t('flowGraph.validation.checking')}</span> : null}
        </div>
        <button {...part('button', { variant: 'ghost', size: 'icon-sm' })} type="button" data-testid="flow-validation-panel-close" aria-label={t('flowGraph.validation.close')} onClick={onClose} className="inline-flex h-6 w-6 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
          <Icon name="x" className="h-3.5 w-3.5" aria-hidden="true" />
        </button>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto p-2">
        {ordered.length === 0 ? (
          <div data-testid="flow-validation-empty" className="flex items-center gap-2 rounded-lg bg-status-success/10 px-3 py-2.5 text-xs text-status-success">
            <Icon name="check-circle-2" className="h-4 w-4 shrink-0" aria-hidden="true" />
            <span>{t('flowGraph.validation.empty')}</span>
          </div>
        ) : (
          <ul className="flex flex-col gap-1.5">
            {ordered.map((d, idx) => {
              const isErr = d.severity === 'error';
              const target = targetLabelFor(d, nodes, turns);
              const clickable = d.node_id != null || d.loop_id != null || d.edge_id != null || d.turn_id != null;
              return (
                <li key={`${d.code}-${d.node_id ?? d.edge_id ?? d.turn_id ?? d.loop_id ?? String(idx)}-${String(idx)}`}>
                  <button
                    {...part('row', { state: { disabled: !clickable } })}
                    type="button" data-testid={`validation-diagnostic-${String(idx)}`} data-severity={d.severity} data-code={d.code}
                    disabled={!clickable} onClick={(): void => { onSelectDiagnostic(d); }}
                    className={`flex w-full items-start gap-2 rounded-lg border px-2.5 py-2 text-left transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 ${isErr ? 'border-status-error/35 bg-status-error/8 hover:bg-status-error/14' : 'border-status-warning/35 bg-status-warning/8 hover:bg-status-warning/14'} ${clickable ? 'cursor-pointer' : 'cursor-default'}`}
                  >
                    {isErr ? <Icon name="alert-circle" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-status-error" aria-hidden="true" /> : <Icon name="alert-triangle" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-status-warning" aria-hidden="true" />}
                    <div className="flex min-w-0 flex-1 flex-col gap-1">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <Badge tone={isErr ? 'danger' : 'warning'}>{t(isErr ? 'flowGraph.validation.error' : 'flowGraph.validation.warning')}</Badge>
                        {target !== null ? <span className="truncate font-medium text-2xs text-foreground">{target}</span> : null}
                        <span className="font-mono text-3xs text-muted-foreground">{d.code}</span>
                      </div>
                      <span className="text-2xs leading-4 text-foreground">{diagnosticText(d, findings, { nodes })}</span>
                    </div>
                  </button>
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </aside>
  );
}
