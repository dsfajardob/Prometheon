import { useCallback, useEffect, useState } from 'react';
import type { ChangeEvent, ReactElement } from 'react';
import type { FlowConfigFile, FlowGraph, FlowId, FlowSummary } from '@prometheon/contracts';
import { FlowApiError, Spec002ApiError, instantiateTemplateWithFallback } from '@prometheon/domain';
import type { HarnessConfigApiClient, InstantiateTemplateResponse } from '@prometheon/domain';
import { Button, ErrorBanner, Icon, Input, part, useI18n } from '@prometheon/ui';
import { FlowTemplateGallery } from './FlowTemplateGallery';
import { FromFlowsWizardModal } from './FromFlowsWizardModal';

export interface NewFlowModalProps {
  readonly isOpen: boolean;
  readonly templates: readonly FlowGraph[];
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly onClose: () => void;
  readonly onCreateBlankFlow: (customName?: string) => void | Promise<void>;
  readonly onTemplateInstantiated: (result: InstantiateTemplateResponse) => void | Promise<void>;
  /** The saved flows "From flows" offers. */
  readonly flows?: readonly FlowSummary[] | undefined;
  /** Opens a flow made of chosen flows, one step each; without it there is no "From flows". */
  readonly onCreateFromFlows?: ((graph: FlowGraph) => void | Promise<void>) | undefined;
}

function extractErrorMessages(err: unknown, fallback: string): readonly string[] {
  if (err instanceof Spec002ApiError) {
    const fieldMsgs = err.fields.map((f) => `${f.field}: ${f.message}`);
    if (fieldMsgs.length > 0) return err.detail.trim().length > 0 ? [err.detail, ...fieldMsgs] : fieldMsgs;
    return [err.detail.trim().length > 0 ? err.detail : fallback];
  }
  if (err instanceof FlowApiError) return [err.message.trim().length > 0 ? err.message : fallback];
  if (err instanceof Error && err.message.trim().length > 0) return [err.message];
  return [fallback];
}

export function NewFlowModal(props: NewFlowModalProps): ReactElement | null {
  const { isOpen, templates, harnessClient, onClose, onCreateBlankFlow, onTemplateInstantiated, flows = [], onCreateFromFlows } = props;
  const [flowName, setFlowName] = useState<string>('');
  const [pendingTemplateId, setPendingTemplateId] = useState<FlowId | null>(null);
  const [isCreatingBlank, setIsCreatingBlank] = useState<boolean>(false);
  const [errors, setErrors] = useState<readonly string[]>([]);
  const [isFromFlowsOpen, setIsFromFlowsOpen] = useState<boolean>(false);
  const isBusy = pendingTemplateId !== null || isCreatingBlank;
  const { t } = useI18n();

  const handleClose = useCallback((): void => {
    if (isBusy) return;
    setFlowName('');
    setErrors([]);
    onClose();
  }, [isBusy, onClose]);

  useEffect(() => {
    // The From flows dialog takes Escape back to here itself.
    if (!isOpen || isFromFlowsOpen) return undefined;
    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        handleClose();
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return (): void => { window.removeEventListener('keydown', onKeyDown, true); };
  }, [isOpen, isFromFlowsOpen, handleClose]);

  if (!isOpen) return null;

  if (isFromFlowsOpen && onCreateFromFlows !== undefined) {
    return (
      <FromFlowsWizardModal
        flows={flows}
        flowName={flowName.trim()}
        loadConfig={async (flowId): Promise<FlowConfigFile | undefined> => (await harnessClient?.getFlowConfigFile?.(flowId))?.config}
        onBack={(): void => { setIsFromFlowsOpen(false); }}
        onCreate={async (graph): Promise<void> => {
          await onCreateFromFlows(graph);
          setFlowName('');
          setIsFromFlowsOpen(false);
          onClose();
        }}
      />
    );
  }

  const handleStartBlank = async (): Promise<void> => {
    if (isBusy) return;
    setErrors([]);
    setIsCreatingBlank(true);
    try {
      const trimmed = flowName.trim();
      await onCreateBlankFlow(trimmed.length > 0 ? trimmed : undefined);
      setFlowName('');
      onClose();
    } catch (err: unknown) {
      setErrors(extractErrorMessages(err, t('flows.newModal.failed')));
    } finally {
      setIsCreatingBlank(false);
    }
  };

  const handleUseTemplate = async (template: FlowGraph): Promise<void> => {
    if (isBusy) return;
    setErrors([]);
    setPendingTemplateId(template.id);
    try {
      const result = await instantiateTemplateWithFallback(template, harnessClient, flowName);
      await onTemplateInstantiated(result);
      setFlowName('');
      onClose();
    } catch (err: unknown) {
      setErrors(extractErrorMessages(err, t('flows.newModal.failed')));
    } finally {
      setPendingTemplateId(null);
    }
  };

  return (
    <div data-testid="new-flow-modal" role="dialog" aria-modal="true" aria-labelledby="new-flow-modal-title" className="fixed inset-0 z-50 flex items-center justify-center bg-scrim p-4 backdrop-blur-xs">
      <div {...part('dialog', { state: 'open' })} className="flex max-h-[85vh] w-full max-w-3xl flex-col gap-4 rounded-xl border border-border bg-popover p-5 text-popover-foreground shadow-pop">
        <div className="flex items-start justify-between gap-3">
          <div className="min-w-0 space-y-0.5">
            <h2 id="new-flow-modal-title" className="text-sm font-semibold tracking-tight text-popover-foreground">{t('flows.newModal.title')}</h2>
            <p className="text-xs text-muted-foreground">{t('flows.newModal.description')}</p>
          </div>
          <button
            {...part('button', { variant: 'ghost', size: 'icon-sm', state: { disabled: isBusy } })}
            type="button"
            aria-label={t('flows.newModal.close')}
            disabled={isBusy}
            onClick={handleClose}
            className="inline-flex size-7 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-50"
          >
            <Icon name="x" className="h-4 w-4" aria-hidden="true" />
          </button>
        </div>

        <div className="space-y-1.5">
          <label htmlFor="new-flow-name-input" className="block text-xs font-medium text-foreground">
            {t('flowGraph.toolbar.name')} <span className="text-muted-foreground">{t('flows.newModal.optional')}</span>
          </label>
          <Input
            id="new-flow-name-input"
            testId="new-flow-name-input"
            value={flowName}
            disabled={isBusy}
            placeholder={t('flows.newModal.namePlaceholder')}
            onChange={(event: ChangeEvent<HTMLInputElement>): void => { setFlowName(event.target.value); }}
          />
        </div>

        {errors.length > 0 ? (
          <ErrorBanner title={t('flows.newModal.errorTitle')} messages={errors} onDismiss={(): void => { setErrors([]); }} testId="new-flow-modal-error" />
        ) : null}

        <div className="prometheon-sidebar-scroll min-h-0 flex-1 space-y-4 overflow-y-auto pr-1">
          <section {...part('card')} data-testid="new-flow-blank-section" className="flex flex-col justify-between gap-3 rounded-lg border border-border bg-card p-4 text-card-foreground sm:flex-row sm:items-center">
            <div className="min-w-0 space-y-0.5">
              <h3 className="text-sm font-semibold tracking-tight text-card-foreground">{t('flows.blank')}</h3>
              <p className="text-xs text-muted-foreground">{t('flows.newModal.blankDescription')}</p>
            </div>
            <Button variant="primary" size="sm" disabled={isBusy} onClick={(): void => { void handleStartBlank(); }} testId="new-flow-start-blank">
              <Icon name="plus" aria-hidden="true" />
              <span>{isCreatingBlank ? t('flows.gallery.creating') : t('flows.newModal.startBlank')}</span>
            </Button>
          </section>

          {onCreateFromFlows !== undefined ? (
            <section {...part('card')} data-testid="new-flow-from-flows-section" className="flex flex-col justify-between gap-3 rounded-lg border border-border bg-card p-4 text-card-foreground sm:flex-row sm:items-center">
              <div className="min-w-0 space-y-0.5">
                <h3 className="text-sm font-semibold tracking-tight text-card-foreground">{t('flows.newModal.fromFlows')}</h3>
                <p className="text-xs text-muted-foreground">{t('flows.newModal.fromFlowsDescription')}</p>
              </div>
              <Button variant="secondary" size="sm" disabled={isBusy || flows.length === 0} onClick={(): void => { setIsFromFlowsOpen(true); }} testId="new-flow-from-flows">
                <Icon name="workflow" aria-hidden="true" />
                <span>{t('flows.newModal.chooseFlows')}</span>
              </Button>
            </section>
          ) : null}

          <section data-testid="new-flow-templates-section" aria-label={t('flows.newModal.starterTemplates')} className="space-y-2.5">
            <div className="flex items-center justify-between gap-2">
              <h3 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t('flows.newModal.starterTemplates')}</h3>
              <span className="text-2xs tabular-nums text-muted-foreground">{String(templates.length)}</span>
            </div>
            <FlowTemplateGallery
              templates={templates}
              compact
              pendingTemplateId={pendingTemplateId}
              emptyText={t('flows.newModal.noStarterTemplates')}
              cardTestIdPrefix="new-flow-template-card"
              useButtonTestIdPrefix="new-flow-template-use"
              gridClassName="grid grid-cols-1 gap-3 sm:grid-cols-2"
              onUseTemplate={handleUseTemplate}
            />
          </section>
        </div>
      </div>
    </div>
  );
}
