import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { DefinitionUpdate, FlowGraph, FlowId, FlowTemplateListEntry } from '@prometheon/contracts';
import { getFlowTemplatePrerequisites, shouldConfirm, sortFlowTemplates, turnRoundFlowEngine, useAppSettingsStore, usePluginsStore } from '@prometheon/domain';
import { ActionMenu, Badge, Button, DropdownMenuItem, DropdownMenuSeparator, formatNumber, useI18n } from '@prometheon/ui';
import type { Locale, MessageKey, MessageParams } from '@prometheon/ui';
import { Copy, Download, FileCode2, Trash2 } from 'lucide-react';
import { FlowConfirmModal } from './FlowConfirmModal';
import type { FlowConfirmAction } from './FlowConfirmModal';
import { MiniFlowGraphPreview } from './MiniFlowGraphPreview';
import { pluginDisplayName, pluginIsListedOff } from './paletteHelpers';

export interface FlowTemplateGalleryProps {
  /** A template a plugin contributes carries `source_plugin_id`; a user file with the same id does not. */
  readonly templates: readonly FlowTemplateListEntry[];
  readonly onUseTemplate: (template: FlowGraph) => void | Promise<void>;
  readonly onDuplicateTemplate?: ((template: FlowGraph) => void | Promise<void>) | undefined;
  readonly onExportTemplate?: ((template: FlowGraph) => void) | undefined;
  readonly onDeleteTemplate?: ((templateId: FlowId) => void | Promise<void>) | undefined;
  readonly pendingTemplateId?: FlowId | null | undefined;
  readonly emptyText?: string | undefined;
  readonly compact?: boolean | undefined;
  readonly cardTestIdPrefix?: string | undefined;
  readonly useButtonTestIdPrefix?: string | undefined;
  readonly gridClassName?: string | undefined;
  /** Shipped templates newer than the user's copy: each gets a quiet badge and one menu item. */
  readonly updates?: readonly DefinitionUpdate[] | undefined;
  readonly onInstallUpdate?: ((template: FlowGraph, offer: DefinitionUpdate) => Promise<void>) | undefined;
}

type PendingTemplateConfirm =
  | { readonly open: false }
  | { readonly open: true; readonly action: FlowConfirmAction; readonly template: FlowGraph };

const CARD_CLASS =
  'flex flex-col gap-3 rounded-lg border border-border bg-card p-4 text-card-foreground shadow-card transition-[border-color,box-shadow] hover:border-border-strong hover:shadow-raised';

function formatTemplateMeta(graph: FlowGraph, t: (key: MessageKey, params?: MessageParams) => string, locale: Locale): string {
  const count = (n: number, noun: 'steps' | 'rounds' | 'nodes'): string => t(`flows.${noun}.${n === 1 ? 'one' : 'other'}`, { count: formatNumber(n, locale) });
  const steps = graph.ui_meta?.turns.length ?? 0;
  const rounds = graph.ui_meta?.rounds?.length ?? 0;
  const parts: string[] = [];
  if (steps > 0) parts.push(count(steps, 'steps'));
  if (rounds > 0) parts.push(count(rounds, 'rounds'));
  parts.push(count(graph.nodes.length, 'nodes'));
  return parts.join(' · ');
}

export function FlowTemplateGallery(props: FlowTemplateGalleryProps): ReactElement {
  const {
    templates,
    onUseTemplate,
    onDuplicateTemplate,
    onExportTemplate,
    onDeleteTemplate,
    pendingTemplateId = null,
    emptyText,
    compact = false,
    cardTestIdPrefix = 'flow-template-card',
    useButtonTestIdPrefix,
    gridClassName,
    updates,
    onInstallUpdate,
  } = props;
  const { locale, t } = useI18n();
  const [confirmState, setConfirmState] = useState<PendingTemplateConfirm>({ open: false });
  const updateLabel = (offer: DefinitionUpdate): string => t('flows.gallery.updateLabel', { available: formatNumber(offer.available_version, locale), installed: formatNumber(offer.installed_version, locale) });
  const [isConfirmPending, setIsConfirmPending] = useState<boolean>(false);
  const settings = useAppSettingsStore((s) => s.settings);
  const installedPlugins = usePluginsStore((s) => s.installed);
  const sortedTemplates = useMemo<readonly FlowTemplateListEntry[]>(
    () => sortFlowTemplates(templates).filter((tpl) => tpl.source_plugin_id == null || !pluginIsListedOff(tpl.source_plugin_id, installedPlugins)),
    [templates, installedPlugins],
  );

  const offerFor = (id: FlowId): DefinitionUpdate | undefined =>
    onInstallUpdate !== undefined ? updates?.find((u) => u.id === id) : undefined;
  const confirmOffer = confirmState.open ? offerFor(confirmState.template.id) : undefined;

  const handleConfirmAccept = async (): Promise<void> => {
    if (!confirmState.open) return;
    setIsConfirmPending(true);
    try {
      if (confirmState.action === 'duplicate' && onDuplicateTemplate !== undefined) {
        await onDuplicateTemplate(confirmState.template);
      } else if (confirmState.action === 'delete' && onDeleteTemplate !== undefined) {
        await onDeleteTemplate(confirmState.template.id);
      } else if (confirmState.action === 'install_update' && confirmOffer !== undefined && onInstallUpdate !== undefined) {
        await onInstallUpdate(confirmState.template, confirmOffer);
      }
      setConfirmState({ open: false });
    } finally {
      setIsConfirmPending(false);
    }
  };

  if (sortedTemplates.length === 0) {
    return <p className="text-[13px] text-muted-foreground">{emptyText ?? t('flows.gallery.empty')}</p>;
  }

  return (
    <>
      <div
        data-testid="flow-template-gallery"
        className={gridClassName ?? (compact ? 'grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-3' : 'grid grid-cols-1 gap-4 sm:grid-cols-2 xl:grid-cols-3')}
      >
        {sortedTemplates.map((tpl) => {
          const prerequisites = getFlowTemplatePrerequisites(tpl);
          const isBusy = pendingTemplateId === tpl.id;
          const configPath = `flow-templates/${tpl.id}.json → ${tpl.ui_meta?.engine_class ?? turnRoundFlowEngine.className}`;
          // A plugin's template is read-only: it can be copied, never deleted.
          const fromPlugin = tpl.source_plugin_id != null ? pluginDisplayName(tpl.source_plugin_id, installedPlugins) : undefined;
          const deleteTemplate = fromPlugin === undefined ? onDeleteTemplate : undefined;
          const offer = offerFor(tpl.id);
          const hasActions = offer !== undefined || onDuplicateTemplate !== undefined || onExportTemplate !== undefined || deleteTemplate !== undefined;
          const buttonTestId = useButtonTestIdPrefix !== undefined ? `${useButtonTestIdPrefix}-${tpl.id}` : `use-flow-template-${tpl.id}`;
          return (
            <article key={tpl.id} data-testid={`${cardTestIdPrefix}-${tpl.id}`} className={CARD_CLASS}>
              <div className="flex items-start justify-between gap-2">
                <div className="min-w-0 space-y-0.5">
                  <div className="flex min-w-0 items-center gap-2">
                    <h3 className="truncate text-sm font-semibold tracking-tight text-card-foreground">{tpl.name}</h3>
                    {offer !== undefined ? (
                      <Badge variant="secondary" className="h-5 shrink-0" title={updateLabel(offer)} testId={`flow-template-update-${tpl.id}`}>
                        <span aria-hidden="true">{t('flows.gallery.update')}</span><span className="sr-only tabular-nums">{updateLabel(offer)}</span>
                      </Badge>
                    ) : null}
                  </div>
                  <p title={tpl.description} className="line-clamp-2 min-h-8 text-xs leading-4 text-muted-foreground">{tpl.description}</p>
                </div>
                {hasActions ? (
                  <ActionMenu ariaLabel={t('flows.moreActions', { name: tpl.name })} testId={`flow-template-menu-${tpl.id}`}>
                    {offer !== undefined ? (
                      <DropdownMenuItem testId={`install-flow-template-update-${tpl.id}`} onSelect={(): void => { setConfirmState({ open: true, action: 'install_update', template: tpl }); }}>
                        <span className="inline-flex items-center gap-2"><Download aria-hidden="true" /><span>{t('flows.gallery.install')}</span></span>
                      </DropdownMenuItem>
                    ) : null}
                    {onDuplicateTemplate !== undefined ? (
                      <DropdownMenuItem testId={`duplicate-flow-template-${tpl.id}`} onSelect={(): void => {
                        // A copy can be deleted again, so its confirmation may be off; a deleted template is not kept and always asks.
                        if (shouldConfirm('duplicate_flow', settings)) setConfirmState({ open: true, action: 'duplicate', template: tpl });
                        else void onDuplicateTemplate(tpl);
                      }}>
                        <span className="inline-flex items-center gap-2"><Copy aria-hidden="true" /><span>{t('flows.duplicate')}</span></span>
                      </DropdownMenuItem>
                    ) : null}
                    {onExportTemplate !== undefined ? (
                      <DropdownMenuItem testId={`export-flow-template-${tpl.id}`} onSelect={(): void => { onExportTemplate(tpl); }}>
                        <span className="inline-flex items-center gap-2"><FileCode2 aria-hidden="true" /><span>{t('flows.exportJson')}</span></span>
                      </DropdownMenuItem>
                    ) : null}
                    {deleteTemplate !== undefined ? (
                      <>
                        {onDuplicateTemplate !== undefined || onExportTemplate !== undefined ? <DropdownMenuSeparator /> : null}
                        <DropdownMenuItem destructive testId={`delete-flow-template-${tpl.id}`} onSelect={(): void => { setConfirmState({ open: true, action: 'delete', template: tpl }); }}>
                          <span className="inline-flex items-center gap-2"><Trash2 aria-hidden="true" /><span>{t('flows.delete')}</span></span>
                        </DropdownMenuItem>
                      </>
                    ) : null}
                  </ActionMenu>
                ) : null}
              </div>
              <MiniFlowGraphPreview flowId={tpl.id} graph={tpl} fallbackNodeCount={tpl.nodes.length} />
              {prerequisites.length > 0 ? (
                <div data-testid={`template-prerequisites-${tpl.id}`} className="flex flex-wrap items-center gap-1.5">
                  {prerequisites.map((prereq) => <Badge key={prereq} variant="outline">{prereq}</Badge>)}
                </div>
              ) : null}
              <div className="flex items-center justify-between gap-2">
                <p title={configPath} className="min-w-0 truncate text-[11px] tabular-nums text-muted-foreground">
                  {formatTemplateMeta(tpl, t, locale)}
                  {fromPlugin !== undefined ? <span data-testid={`flow-template-source-${tpl.id}`}> · {t('flows.gallery.fromPlugin', { name: fromPlugin })}</span> : null}
                </p>
                <Button variant="secondary" size="sm" disabled={isBusy} onClick={(): void => { void onUseTemplate(tpl); }} testId={buttonTestId}>
                  <span {...(useButtonTestIdPrefix === undefined ? { 'data-testid': `template-use-${tpl.id}` } : {})}>{isBusy ? t('flows.gallery.creating') : t('flows.gallery.use')}</span>
                </Button>
              </div>
            </article>
          );
        })}
      </div>
      <FlowConfirmModal
        isOpen={confirmState.open}
        action={confirmState.open ? confirmState.action : 'duplicate'}
        targetKind="template"
        targetName={confirmState.open ? confirmState.template.name : ''}
        targetId={confirmState.open ? confirmState.template.id : ''}
        isPending={isConfirmPending}
        installVersion={confirmOffer?.available_version}
        onCancel={(): void => { if (!isConfirmPending) setConfirmState({ open: false }); }}
        onConfirm={(): void => { void handleConfirmAccept(); }}
      />
    </>
  );
}
