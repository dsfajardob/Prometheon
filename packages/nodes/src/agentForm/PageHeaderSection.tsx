import type { Dispatch, ReactElement, SetStateAction } from 'react';
import { getOutputContractKind } from '@prometheon/contracts';
import type { AgentProfile } from '@prometheon/contracts';
import {
  ActionMenu,
  Badge,
  Button,
  DropdownMenuItem,
  DropdownMenuSeparator,
} from '@prometheon/ui';
import {
  Archive,
  FlaskConical,
  History,
  Sparkles,
  Trash2,
  X,
} from 'lucide-react';
import { joinClassNames } from '../classNames';
import type { AgentFormValues, AgentVersionSnapshot } from './shared';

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
  readonly versions: readonly AgentVersionSnapshot[];
  readonly values: AgentFormValues;
  readonly submitting: boolean;
  readonly isVersionsOpen: boolean;
  readonly isPromptLabOpen: boolean;
  readonly isBuilderOpen: boolean;
  readonly testResult: {
    readonly ok: boolean;
    readonly summary: string;
  } | null;
  readonly setValues: Dispatch<SetStateAction<AgentFormValues>>;
  readonly setIsVersionsOpen: Dispatch<SetStateAction<boolean>>;
  readonly setIsPromptLabOpen: Dispatch<SetStateAction<boolean>>;
  readonly setIsBuilderOpen: Dispatch<SetStateAction<boolean>>;
  readonly setTestResult: Dispatch<
    SetStateAction<{
      readonly ok: boolean;
      readonly summary: string;
    } | null>
  >;
  readonly clearLocalErrors: (fields: readonly string[]) => void;
  readonly onRunDryTest: () => void;
  readonly onCancel: () => void;
  readonly onDelete?: ((agent: AgentProfile) => void) | undefined;
}

export function PageHeaderSection(props: PageHeaderSectionProps): ReactElement {
  const {
    initialAgent,
    existingAgents,
    templateAgents,
    versions,
    values,
    submitting,
    isVersionsOpen,
    isPromptLabOpen,
    isBuilderOpen,
    testResult,
    setValues,
    setIsVersionsOpen,
    setIsPromptLabOpen,
    setIsBuilderOpen,
    setTestResult,
    clearLocalErrors,
    onRunDryTest,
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

  const displayHeading =
    values.name.trim().length > 0
      ? values.name.trim()
      : isEditing
        ? initialAgent.name
        : 'New Agent';

  return (
    <header className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex min-w-0 items-center gap-2.5">
          <h1 className="truncate text-lg font-semibold tracking-tight text-foreground">
            {displayHeading}
          </h1>
          {values.archived ? (
            <Badge tone="neutral" testId="agent-archived-badge">
              Archived
            </Badge>
          ) : null}
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          <Button
            type="button"
            variant="secondary"
            size="sm"
            testId="agent-editor-test-btn"
            onClick={onRunDryTest}
          >
            <FlaskConical
              className="h-3.5 w-3.5 shrink-0"
              aria-hidden="true"
            />
            <span>Test</span>
          </Button>

          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={submitting}
            onClick={onCancel}
            testId="agent-form-cancel"
          >
            Cancel
          </Button>

          <Button
            type="submit"
            variant="primary"
            size="sm"
            disabled={submitting}
            testId="agent-form-submit"
          >
            {submitting ? 'Saving...' : 'Save'}
          </Button>

          <ActionMenu
            ariaLabel="More agent actions"
            testId="agent-editor-more-actions"
          >
            <DropdownMenuItem
              testId="agent-editor-versions-btn"
              onSelect={(): void => {
                setIsVersionsOpen((prev) => !prev);
                setIsBuilderOpen(false);
              }}
            >
              <span>Versions</span>
              <History aria-hidden="true" />
            </DropdownMenuItem>
            <DropdownMenuItem
              testId="agent-editor-prompt-lab-btn"
              onSelect={(): void => {
                setIsPromptLabOpen((prev) => !prev);
              }}
            >
              <span>{isPromptLabOpen ? 'Hide prompt lab' : 'Prompt lab'}</span>
              <FlaskConical aria-hidden="true" />
            </DropdownMenuItem>
            <DropdownMenuItem
              testId="agent-editor-builder-btn"
              onSelect={(): void => {
                setIsBuilderOpen((prev) => !prev);
                setIsVersionsOpen(false);
              }}
            >
              <span>Role templates</span>
              <Sparkles aria-hidden="true" />
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            <DropdownMenuItem
              testId="agent-editor-archive-btn"
              onSelect={(): void => {
                setValues((prev) => ({ ...prev, archived: !prev.archived }));
              }}
            >
              <span>{values.archived ? 'Unarchive agent' : 'Archive agent'}</span>
              <Archive aria-hidden="true" />
            </DropdownMenuItem>
            {isEditing && onDelete !== undefined ? (
              <DropdownMenuItem
                destructive
                testId="agent-editor-delete-btn"
                onSelect={(): void => {
                  onDelete(initialAgent);
                }}
              >
                <span>Delete agent</span>
                <Trash2 aria-hidden="true" />
              </DropdownMenuItem>
            ) : null}
          </ActionMenu>
        </div>
      </div>

      {/* Versions Popover */}
      {isVersionsOpen ? (
        <div
          data-testid="agent-versions-popover"
          className="rounded-md bg-muted/50 p-3 text-xs text-foreground"
        >
          <div className="mb-2 flex items-center justify-between">
            <span className="font-medium text-foreground">
              Profile versions
            </span>
            <button
              type="button"
              onClick={(): void => {
                setIsVersionsOpen(false);
              }}
              className="text-muted-foreground transition-colors hover:text-foreground"
            >
              Close
            </button>
          </div>
          {versions.length > 0 ? (
            <ul className="space-y-1">
              {versions.map((ver) => (
                <li
                  key={ver.version}
                  className="flex items-center justify-between py-1"
                >
                  <span className="font-mono text-foreground">
                    {`v${String(ver.version)}`}
                    {ver.note !== undefined ? ` — ${ver.note}` : ''}
                  </span>
                  <span className="text-[11px] tabular-nums text-muted-foreground">
                    {new Date(ver.updated_at_utc_ms).toLocaleDateString()}
                  </span>
                </li>
              ))}
            </ul>
          ) : (
            <p className="text-muted-foreground">
              {isEditing
                ? `Current version · updated ${new Date(initialAgent.updated_at_utc_ms).toLocaleString()}`
                : 'Unsaved draft — version history starts after first save.'}
            </p>
          )}
        </div>
      ) : null}

      {/* Builder Presets Popover */}
      {isBuilderOpen ? (
        <div
          data-testid="agent-builder-popover"
          className="rounded-md bg-muted/50 p-3 text-foreground"
        >
          <div className="mb-2 flex items-center justify-between">
            <span className="text-xs font-medium text-foreground">
              Role templates
            </span>
            <button
              type="button"
              onClick={(): void => {
                setIsBuilderOpen(false);
              }}
              className="text-xs text-muted-foreground transition-colors hover:text-foreground"
            >
              Close
            </button>
          </div>
          {roleTemplates.length > 0 ? (
            <div className="flex flex-wrap gap-1.5">
              {roleTemplates.map((template) => (
                <button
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
              No agent definitions available.
            </p>
          )}
        </div>
      ) : null}

      {/* Prompt Lab Live Preview */}
      {isPromptLabOpen ? (
        <div
          data-testid="agent-prompt-lab-panel"
          className="space-y-2 rounded-md bg-muted/50 p-3.5 text-xs text-foreground"
        >
          <div className="flex items-center justify-between">
            <span className="font-medium text-foreground">
              Prompt lab · live preview with sample variables
            </span>
            <button
              type="button"
              onClick={(): void => {
                setIsPromptLabOpen(false);
              }}
              className="text-muted-foreground transition-colors hover:text-foreground"
            >
              Close
            </button>
          </div>
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div className="min-w-0">
              <p className="mb-1 text-[11px] font-medium text-muted-foreground">
                System prompt
              </p>
              <pre className="whitespace-pre-wrap font-mono text-[11px] text-foreground">
                {values.systemPrompt.trim().length > 0
                  ? renderSamplePrompt(values.systemPrompt)
                  : '(CLI built-in default)'}
              </pre>
            </div>
            <div className="min-w-0">
              <p className="mb-1 text-[11px] font-medium text-muted-foreground">
                Main prompt
              </p>
              <pre className="whitespace-pre-wrap font-mono text-[11px] text-foreground">
                {values.mainPrompt.trim().length > 0
                  ? renderSamplePrompt(values.mainPrompt)
                  : '(Task brief passed directly to CLI)'}
              </pre>
            </div>
          </div>
        </div>
      ) : null}

      {/* Dry-run Test Banner */}
      {testResult !== null ? (
        <div
          role="status"
          data-testid="agent-editor-test-banner"
          className={joinClassNames(
            'flex items-center justify-between gap-2 rounded-md px-3 py-2 text-xs',
            testResult.ok
              ? 'bg-status-success/10 text-status-success'
              : 'bg-status-warning/10 text-status-warning',
          )}
        >
          <span>{testResult.summary}</span>
          <button
            type="button"
            aria-label="Dismiss test result"
            onClick={(): void => {
              setTestResult(null);
            }}
            className="text-current opacity-70 hover:opacity-100"
          >
            <X className="h-3.5 w-3.5" aria-hidden="true" />
          </button>
        </div>
      ) : null}
    </header>
  );
}
