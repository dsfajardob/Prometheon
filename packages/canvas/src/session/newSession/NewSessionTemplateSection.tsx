import { useState } from 'react';
import type { ReactElement } from 'react';
import type { AgentProfile, FlowTemplateListEntry, SessionTemplateDocument } from '@prometheon/contracts';
import { parseAndValidateSessionTemplateJson } from '@prometheon/domain';
import type { Spec003ApiClient } from '@prometheon/domain';
import { Button, FIELD_CLASS, Icon, SectionHeading, part, useI18n } from '@prometheon/ui';
import { CUSTOM_PRESET_ID, enrichTemplateDocument } from './newSessionHelpers';

export interface NewSessionTemplateSectionProps {
  readonly templates: readonly SessionTemplateDocument[];
  readonly selectedTemplateId: string;
  readonly selectedTemplateDoc: SessionTemplateDocument | null;
  readonly templateFromPlugin: string | null;
  readonly templatesLoadError: string | null;
  readonly agents: readonly AgentProfile[];
  readonly resolvedFlows: readonly FlowTemplateListEntry[];
  readonly spec003Client?: Spec003ApiClient | undefined;
  readonly onSelectTemplate: (doc: SessionTemplateDocument) => void;
  readonly onSelectCustom: () => void;
  readonly onTemplateImported: (rawDoc: SessionTemplateDocument, enrichedDoc: SessionTemplateDocument) => void;
}

export function NewSessionTemplateSection(props: NewSessionTemplateSectionProps): ReactElement {
  const {
    templates,
    selectedTemplateId,
    selectedTemplateDoc,
    templateFromPlugin,
    templatesLoadError,
    agents,
    resolvedFlows,
    spec003Client,
    onSelectTemplate,
    onSelectCustom,
    onTemplateImported,
  } = props;
  const { t: tr } = useI18n();
  const [showImportTemplate, setShowImportTemplate] = useState<boolean>(false);
  const [importTemplateJson, setImportTemplateJson] = useState<string>('');
  const [importTemplateError, setImportTemplateError] = useState<string | null>(null);
  const [importingTemplate, setImportingTemplate] = useState<boolean>(false);

  const handleImportTemplate = async (): Promise<void> => {
    if (importingTemplate) return;
    const result = parseAndValidateSessionTemplateJson(importTemplateJson, agents, resolvedFlows);
    if (!result.ok) {
      setImportTemplateError(result.errors.join(' '));
      return;
    }
    setImportTemplateError(null);

    let importedDoc = result.document;
    if (spec003Client !== undefined) {
      setImportingTemplate(true);
      try {
        importedDoc = await spec003Client.importSessionTemplate(result.document.config);
      } catch (err: unknown) {
        setImportTemplateError(
          err instanceof Error && err.message.trim().length > 0
            ? err.message
            : tr('newSession.importFailed'),
        );
        return;
      } finally {
        setImportingTemplate(false);
      }
    }

    const enriched = enrichTemplateDocument(importedDoc, agents, resolvedFlows);
    onTemplateImported(importedDoc, enriched);
    setImportTemplateJson('');
    setShowImportTemplate(false);
  };

  return (
    <section className="space-y-2">
      <SectionHeading
        title={tr('newSession.template')}
        actions={
          <Button
            variant="ghost"
            size="sm"
            testId="new-session-import-template-toggle"
            ariaPressed={showImportTemplate}
            onClick={() => {
              setShowImportTemplate((prev) => !prev);
              setImportTemplateError(null);
            }}
          >
            <Icon name="file-up" />
            {tr('newSession.importTemplateJson')}
          </Button>
        }
      />
      <div className="flex flex-wrap items-center gap-2">
        <select
          {...part('field')}
          aria-label={tr('newSession.sessionTemplate')}
          data-testid="new-session-template-select"
          value={selectedTemplateId}
          onChange={(event): void => {
            const nextId = event.target.value;
            if (nextId === CUSTOM_PRESET_ID) {
              onSelectCustom();
              return;
            }
            const matched = templates.find((doc) => doc.template_id === nextId);
            if (matched !== undefined) onSelectTemplate(matched);
          }}
          className={`${FIELD_CLASS} min-w-0 flex-1 sm:min-w-[240px]`}
        >
          {templates.map((doc) => (
            <option key={doc.template_id} value={doc.template_id}>
              {doc.config.name}
            </option>
          ))}
          <option value={CUSTOM_PRESET_ID}>{tr('newSession.custom')}</option>
        </select>
        {templateFromPlugin !== null ? (
          <span data-testid="new-session-template-source" className="text-2xs text-muted-foreground">{tr('newSession.fromPlugin', { name: templateFromPlugin })}</span>
        ) : null}
        {selectedTemplateDoc !== null && selectedTemplateDoc.has_cards_contract ? (
          <span
            data-testid={`new-session-template-kanban-${selectedTemplateDoc.template_id}`}
            className="inline-flex h-7 shrink-0 items-center gap-1 rounded-md bg-status-running/14 px-2 text-2xs font-medium text-status-running"
          >
            <Icon name="kanban" className="size-3" aria-hidden="true" />
            <span>{tr('newSession.kanban')}</span>
          </span>
        ) : null}
      </div>

      {templatesLoadError !== null ? (
        <div
          data-testid="new-session-templates-error"
          className="flex items-center gap-1.5 text-2xs text-status-error"
        >
          <Icon name="alert-triangle" className="size-3.5 shrink-0" />
          <span>{templatesLoadError}</span>
        </div>
      ) : null}

      {showImportTemplate ? (
        <div className="space-y-2 pt-1">
          <textarea
            {...part('field')}
            rows={4}
            data-testid="new-session-import-template-input"
            aria-label={tr('newSession.templateJson')}
            value={importTemplateJson}
            onChange={(e) => { setImportTemplateJson(e.target.value); }}
            placeholder='Paste SessionTemplateConfigFile JSON ({"schema_version":1,"template_id":"tpl_custom","name":"...",...})'
            className={`${FIELD_CLASS} h-auto w-full py-2 font-mono text-2xs`}
          />
          <div className="flex items-center justify-between gap-3">
            <div className="min-w-0">
              {importTemplateError !== null ? (
                <div
                  data-testid="new-session-import-template-error"
                  className="flex items-center gap-1.5 text-2xs text-status-error"
                >
                  <Icon name="alert-triangle" className="size-3.5 shrink-0" />
                  <span>{importTemplateError}</span>
                </div>
              ) : null}
            </div>
            <Button
              variant="secondary"
              size="sm"
              disabled={importingTemplate}
              testId="new-session-import-template-submit"
              onClick={(): void => { void handleImportTemplate(); }}
            >
              {tr('newSession.importTemplate')}
            </Button>
          </div>
        </div>
      ) : null}
    </section>
  );
}
