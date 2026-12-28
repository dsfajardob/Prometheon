import type { Dispatch, ReactElement, SetStateAction } from 'react';
import { getOutputContractKind } from '@prometheon/contracts';
import type { AgentProfile } from '@prometheon/contracts';
import {
  ActionMenu,
  Badge,
  Button,
  DropdownMenuItem,
  DropdownMenuSeparator,
  Icon,
  part,
  useI18n,
} from '@prometheon/ui';
import type { AgentFormValues } from './shared';

const SAMPLE_PROMPT_VARIABLES: Readonly<Record<string, string>> = {
  '{{brief}}': 'Implement user authentication flow with unit tests',
  '{{requirement}}': 'Support local CLI sessions with zero stored credentials',
  '{{card.title}}': 'Auth Middleware',
  '{{card.brief}}': 'Add session verification middleware and integration tests',
  '{{card.acceptance_criteria}}': 'All workspace tests pass with zero warnings',
  '{{project.name}}': 'Prometheon',
  '{{project.root_path}}': '/workspace/prometheon',
  '{{iteration}}': '1',
  '{{max_iterations}}': '5',
  '{{workspace_path}}': '/workspace/prometheon',
};

function renderSamplePrompt(template: string): string {
  let rendered = template;
  for (const [variable, sample] of Object.entries(SAMPLE_PROMPT_VARIABLES)) {
    rendered = rendered.split(variable).join(sample);
  }
  rendered = rendered.replace(/\{\{artifacts\.([^}]+)\}\}/g, 'artifacts/$1');
  return rendered;
}

export interface PageHeaderSectionProps {
  readonly initialAgent?: AgentProfile | null | undefined;
  readonly existingAgents: readonly AgentProfile[];
  readonly templateAgents?: readonly AgentProfile[] | undefined;
  readonly values: AgentFormValues;
  readonly submitting: boolean;
  /** True while a part of the form shows why it cannot be saved yet. */
  readonly saveDisabled?: boolean | undefined;
  readonly isPromptLabOpen: boolean;
  readonly isBuilderOpen: boolean;
  readonly setValues: Dispatch<SetStateAction<AgentFormValues>>;
  readonly setIsPromptLabOpen: Dispatch<SetStateAction<boolean>>;
  readonly setIsBuilderOpen: Dispatch<SetStateAction<boolean>>;
  readonly clearLocalErrors: (fields: readonly string[]) => void;
  readonly onTestAgent?: ((agent: AgentProfile) => void) | undefined;
  readonly onOpenVersions?: ((agent: AgentProfile) => void) | undefined;
  readonly onOpenBuilder?: (() => void) | undefined;
  readonly onCancel: () => void;
  readonly onDelete?: ((agent: AgentProfile) => void) | undefined;
}

export function PageHeaderSection(props: PageHeaderSectionProps): ReactElement {
  const {
    initialAgent,
    existingAgents,
    templateAgents,
    values,
    submitting,
    saveDisabled = false,
    isPromptLabOpen,
    isBuilderOpen,
    setValues,
    setIsPromptLabOpen,
    setIsBuilderOpen,
    clearLocalErrors,
    onTestAgent,
    onOpenVersions,
    onOpenBuilder,
    onCancel,
    onDelete,
  } = props;

  const isEditing = initialAgent !== undefined && initialAgent !== null;
  const roleTemplates: readonly AgentProfile[] =
    templateAgents ?? existingAgents;

  function handleApplyRoleTemplate(template: AgentProfile): void {
    const outputKind = getOutputContractKind(template.output_contract);
    const runtime = template.runtime;
    setValues((prev) => ({
      ...prev,
      name: prev.name.trim().length === 0 ? template.name : prev.name,
      role: template.role,
      category: template.ui_meta?.category ?? 'None',
      iconGlyph: template.ui_meta?.icon_glyph ?? prev.iconGlyph,
      iconColor: template.ui_meta?.icon_color ?? prev.iconColor,
      ...(runtime.runtime_kind === 'cli_harness'
        ? {
            systemPrompt: runtime.system_prompt,
            mainPrompt: runtime.main_prompt,
            tools: {
              ...prev.tools,
              read: runtime.tools.read,
              edit: runtime.tools.edit,
              shell: runtime.tools.shell,
              web: runtime.tools.web,
            },
          }
        : {}),
      outputKind,
    }));
    setIsBuilderOpen(false);
    clearLocalErrors(['name', 'role']);
  }

  const { t } = useI18n();
  const displayHeading =
    values.name.trim().length > 0
      ? values.name.trim()
      : isEditing
        ? initialAgent.name
        : t('agentForm.newAgent');

  return (
    <header className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex min-w-0 items-center gap-2.5">
          <h1 className="truncate text-lg font-semibold tracking-tight text-foreground">
            {displayHeading}
          </h1>
          {values.archived ? (
            <Badge tone="neutral" testId="agent-archived-badge">
              {t('agentForm.archived')}
            </Badge>
          ) : null}
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          {onOpenBuilder !== undefined ? (
            <Button type="button" variant="secondary" size="sm" disabled={submitting} testId="agent-editor-ask-builder-btn" onClick={onOpenBuilder}>
              <Icon name="sparkles" className="size-3.5 shrink-0" aria-hidden="true" />
              <span>{t('agentForm.askBuilder')}</span>
            </Button>
          ) : null}

          {isEditing && onTestAgent !== undefined ? (
            <Button type="button" variant="secondary" size="sm" disabled={submitting} testId="agent-editor-test-btn" onClick={(): void => { onTestAgent(initialAgent); }}>
              <Icon name="flask-conical" className="size-3.5 shrink-0" aria-hidden="true" />
              <span>{t('agentForm.test')}</span>
            </Button>
          ) : null}

          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={submitting}
            onClick={onCancel}
            testId="agent-form-cancel"
          >
            {t('ui.common.cancel')}
          </Button>

          <Button
            type="submit"
            variant="primary"
            size="sm"
            disabled={submitting || saveDisabled}
            testId="agent-form-submit"
          >
            {t(submitting ? 'agentForm.saving' : 'plans.save')}
          </Button>

          <ActionMenu
            ariaLabel={t('agentForm.moreActions')}
            testId="agent-editor-more-actions"
          >
            {isEditing && onOpenVersions !== undefined ? (
              <DropdownMenuItem
                testId="agent-editor-versions-btn"
                onSelect={(): void => {
                  setIsBuilderOpen(false);
                  onOpenVersions(initialAgent);
                }}
              >
                <span>{t('agentForm.versions')}</span>
                <Icon name="history" aria-hidden="true" />
              </DropdownMenuItem>
            ) : null}
            <DropdownMenuItem
              testId="agent-editor-prompt-lab-btn"
              onSelect={(): void => {
                setIsPromptLabOpen((prev) => !prev);
              }}
            >
              <span>{t(isPromptLabOpen ? 'agentForm.hideLab' : 'agentForm.lab')}</span>
              <Icon name="flask-conical" aria-hidden="true" />
            </DropdownMenuItem>
            <DropdownMenuItem
              testId="agent-editor-builder-btn"
              onSelect={(): void => {
                setIsBuilderOpen((prev) => !prev);
              }}
            >
              <span>{t('agentForm.roleTemplates')}</span>
              <Icon name="sparkles" aria-hidden="true" />
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            <DropdownMenuItem
              testId="agent-editor-archive-btn"
              onSelect={(): void => {
                setValues((prev) => ({ ...prev, archived: !prev.archived }));
              }}
            >
              <span>{t(values.archived ? 'agentForm.unarchive' : 'agentForm.archive')}</span>
              <Icon name="archive" aria-hidden="true" />
            </DropdownMenuItem>
            {isEditing && onDelete !== undefined ? (
              <DropdownMenuItem
                destructive
                testId="agent-editor-delete-btn"
                onSelect={(): void => {
                  onDelete(initialAgent);
                }}
              >
                <span>{t('agentForm.delete')}</span>
                <Icon name="trash-2" aria-hidden="true" />
              </DropdownMenuItem>
            ) : null}
          </ActionMenu>
        </div>
      </div>

      {/* Builder Presets Popover */}
      {isBuilderOpen ? (
        <div
          {...part('panel')}
          data-testid="agent-builder-popover"
          className="rounded-md bg-muted/50 p-3 text-foreground"
        >
          <div className="mb-2 flex items-center justify-between">
            <span className="text-xs font-medium text-foreground">
              {t('agentForm.roleTemplates')}
            </span>
            <button
              {...part('button', { variant: 'ghost', size: 'xs' })}
              type="button"
              onClick={(): void => {
                setIsBuilderOpen(false);
              }}
              className="text-xs text-muted-foreground transition-colors hover:text-foreground"
            >
              {t('ui.common.close')}
            </button>
          </div>
          {roleTemplates.length > 0 ? (
            <div className="flex flex-wrap gap-1.5">
              {roleTemplates.map((template) => (
                <button
                  {...part('chip', { tone: 'neutral' })}
                  key={template.id}
                  type="button"
                  data-testid={`agent-builder-preset-${template.id}`}
                  onClick={(): void => {
                    handleApplyRoleTemplate(template);
                  }}
                  className="inline-flex cursor-pointer items-center gap-1.5 rounded-md bg-secondary px-2.5 py-1.5 text-xs text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
                >
                  {template.ui_meta?.icon_glyph !== undefined &&
                  template.ui_meta.icon_glyph !== null &&
                  template.ui_meta.icon_glyph.trim().length > 0 ? (
                    <span className="font-mono">
                      {template.ui_meta.icon_glyph}
                    </span>
                  ) : null}
                  <span>{template.name}</span>
                </button>
              ))}
            </div>
          ) : (
            <p className="text-xs text-muted-foreground">
              {t('agentForm.noTemplates')}
            </p>
          )}
        </div>
      ) : null}

      {/* Prompt Lab Live Preview */}
      {isPromptLabOpen ? (
        <div
          {...part('panel')}
          data-testid="agent-prompt-lab-panel"
          className="space-y-2 rounded-md bg-muted/50 p-3.5 text-xs text-foreground"
        >
          <div className="flex items-center justify-between">
            <span className="font-medium text-foreground">
              {t('agentForm.labTitle')}
            </span>
            <button
              {...part('button', { variant: 'ghost', size: 'xs' })}
              type="button"
              onClick={(): void => {
                setIsPromptLabOpen(false);
              }}
              className="text-muted-foreground transition-colors hover:text-foreground"
            >
              {t('ui.common.close')}
            </button>
          </div>
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div className="min-w-0">
              <p className="mb-1 text-2xs font-medium text-muted-foreground">
                {t('agentForm.systemPrompt')}
              </p>
              <pre className="whitespace-pre-wrap font-mono text-2xs text-foreground">
                {values.systemPrompt.trim().length > 0
                  ? renderSamplePrompt(values.systemPrompt)
                  : t('agentForm.cliDefault')}
              </pre>
            </div>
            <div className="min-w-0">
              <p className="mb-1 text-2xs font-medium text-muted-foreground">
                {t('agentForm.mainPrompt')}
              </p>
              <pre className="whitespace-pre-wrap font-mono text-2xs text-foreground">
                {values.mainPrompt.trim().length > 0
                  ? renderSamplePrompt(values.mainPrompt)
                  : t('agentForm.briefDirect')}
              </pre>
            </div>
          </div>
        </div>
      ) : null}
    </header>
  );
}
