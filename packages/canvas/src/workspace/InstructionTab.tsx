import { useMemo, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import { DEFAULT_CORE_INSTRUCTION } from '@prometheon/contracts';
import type { Project, ProjectId } from '@prometheon/contracts';
import {
  CORE_INSTRUCTION_WARN_CHARS,
  estimateTokenCount,
  isEffectivelyEmptyInstruction,
} from '@prometheon/domain';
import {
  Badge,
  Button,
  ErrorBanner,
  Panel,
  PromptTextarea,
} from '@prometheon/ui';
import {
  ArrowRight,
  CheckCircle2,
  Layers,
  RotateCcw,
  Save,
  Sparkles,
} from 'lucide-react';
import { extractSubmissionError, mergeFieldErrors } from './shared';

export interface InstructionTabProps {
  readonly project: Project;
  readonly saving?: boolean | undefined;
  readonly errorMessage?: string | null | undefined;
  readonly fieldErrors?: Readonly<Record<string, string>> | undefined;
  readonly onSaveInstruction: (
    coreInstruction: string,
  ) => Promise<Project | null | void>;
  readonly onClearErrors?: (() => void) | undefined;
}

interface InstructionDraftOverride {
  readonly sourceKey: string;
  readonly value: string;
}

interface LocalErrorState {
  readonly projectId: ProjectId;
  readonly message: string | null;
  readonly fields: Record<string, string>;
}

const INSTRUCTION_WARN_MESSAGE: string =
  'Instruction exceeds 8,000 characters — consider trimming to keep per-run prompt tokens lean.';

export function InstructionTab(props: InstructionTabProps): ReactElement {
  const {
    project,
    saving = false,
    errorMessage,
    fieldErrors,
    onSaveInstruction,
    onClearErrors,
  } = props;

  const sourceKey = `${project.id}\u0000${project.core_instruction}`;

  const [draftOverride, setDraftOverride] =
    useState<InstructionDraftOverride | null>(null);
  const [submitting, setSubmitting] = useState<boolean>(false);
  const [savedProjectId, setSavedProjectId] = useState<ProjectId | null>(null);
  const [localError, setLocalError] = useState<LocalErrorState | null>(null);

  const draft =
    draftOverride !== null && draftOverride.sourceKey === sourceKey
      ? draftOverride.value
      : project.core_instruction;

  const savedFeedback = savedProjectId === project.id;
  const activeLocalError =
    localError !== null && localError.projectId === project.id
      ? localError
      : null;

  const isBusy = saving || submitting;
  const isDirty = draft !== project.core_instruction;
  const isEffectivelyEmpty = isEffectivelyEmptyInstruction(draft);
  const estimatedTokens = estimateTokenCount(draft);

  const mergedFieldErrors = useMemo<Record<string, string>>(
    () => mergeFieldErrors(fieldErrors, activeLocalError?.fields ?? {}),
    [fieldErrors, activeLocalError],
  );

  const resolvedErrorMessage =
    activeLocalError?.message ??
    (errorMessage !== undefined &&
    errorMessage !== null &&
    errorMessage.trim().length > 0
      ? errorMessage
      : null);

  const errorBannerMessages =
    resolvedErrorMessage !== null ? [resolvedErrorMessage] : [];

  function handleDraftChange(nextValue: string): void {
    setDraftOverride({ sourceKey, value: nextValue });
    setSavedProjectId(null);
    setLocalError(null);
  }

  function handleResetToDefault(): void {
    setDraftOverride({ sourceKey, value: DEFAULT_CORE_INSTRUCTION });
    setSavedProjectId(null);
    setLocalError(null);
  }

  function handleDismissError(): void {
    setLocalError(null);
    onClearErrors?.();
  }

  async function submitSave(): Promise<void> {
    setLocalError(null);
    setSavedProjectId(null);
    onClearErrors?.();
    setSubmitting(true);

    try {
      const updated = await onSaveInstruction(draft);
      if (updated !== null) {
        setSavedProjectId(project.id);
      }
    } catch (err: unknown) {
      const extracted = extractSubmissionError(err);
      setLocalError({
        projectId: project.id,
        message: extracted.errorMessage,
        fields: extracted.fieldErrors,
      });
    } finally {
      setSubmitting(false);
    }
  }

  function handleFormSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    void submitSave();
  }

  return (
    <section
      data-testid="instruction-tab"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto bg-background p-6 text-foreground"
    >
      <div className="mx-auto max-w-5xl space-y-5">
        <header className="flex flex-wrap items-start justify-between gap-4 border-b border-border pb-4">
          <div className="space-y-1.5">
            <div className="flex flex-wrap items-center gap-2">
              <span
                aria-hidden="true"
                className="flex h-7 w-7 items-center justify-center rounded-lg border border-border bg-card text-secondary-foreground shadow-2xs"
              >
                <Sparkles className="h-4 w-4" />
              </span>
              <h2 className="text-lg font-semibold tracking-tight text-foreground">
                Core System Instruction
              </h2>
              {isDirty ? (
                <Badge tone="warning" testId="instruction-dirty-badge">
                  Unsaved changes
                </Badge>
              ) : savedFeedback ? (
                <Badge tone="success" testId="instruction-saved-badge">
                  <CheckCircle2 className="h-3 w-3" aria-hidden="true" />
                  <span>Saved</span>
                </Badge>
              ) : null}
            </div>
            <p className="max-w-2xl text-xs text-muted-foreground">
              Shared project rules and architecture guidance injected into every
              worker run in{' '}
              <strong className="text-foreground">{project.name}</strong>.
              Default template headings alone are automatically stripped to keep
              runs at zero overhead.
            </p>
          </div>

          {isEffectivelyEmpty ? (
            <Badge tone="info" testId="instruction-status-pill">
              Empty default headings — omitted at runtime (0 tokens)
            </Badge>
          ) : (
            <Badge tone="success" testId="instruction-status-pill">
              Active — injected as Layer 2 in worker system prompts
            </Badge>
          )}
        </header>

        <ErrorBanner
          title="Instruction Save Error"
          messages={errorBannerMessages}
          onDismiss={handleDismissError}
          testId="instruction-error-banner"
        />

        <Panel
          title="Project Instruction Markdown"
          testId="instruction-editor-panel"
        >
          <form
            onSubmit={handleFormSubmit}
            noValidate
            className="space-y-4"
            data-testid="instruction-form"
          >
            <PromptTextarea
              id="project-core-instruction"
              label="Core System Instruction"
              value={draft}
              onChange={handleDraftChange}
              rows={14}
              disabled={isBusy}
              showMetrics
              warnCharThreshold={CORE_INSTRUCTION_WARN_CHARS}
              warningMessage={INSTRUCTION_WARN_MESSAGE}
              error={mergedFieldErrors['core_instruction']}
              hint="Write concise rules, coding standards, or folder usage notes. Leave headings empty to omit Layer 2."
              testId="instruction-textarea"
            />

            <div className="flex flex-wrap items-center justify-between gap-3 border-t border-border pt-3">
              <Button
                type="button"
                variant="secondary"
                size="sm"
                disabled={isBusy || draft === DEFAULT_CORE_INSTRUCTION}
                onClick={handleResetToDefault}
                testId="reset-instruction-button"
              >
                <RotateCcw className="h-3.5 w-3.5" aria-hidden="true" />
                <span>Reset to Default Headings</span>
              </Button>

              <div className="flex items-center gap-2.5">
                {savedFeedback && !isDirty ? (
                  <span
                    role="status"
                    data-testid="instruction-saved-feedback"
                    className="inline-flex items-center gap-1.5 text-xs text-status-success"
                  >
                    <CheckCircle2 className="h-3.5 w-3.5" aria-hidden="true" />
                    <span>Instruction saved</span>
                  </span>
                ) : null}

                <Button
                  type="submit"
                  variant="primary"
                  size="sm"
                  disabled={isBusy || !isDirty}
                  testId="save-instruction-button"
                >
                  <Save className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>{isBusy ? 'Saving...' : 'Save Instruction'}</span>
                </Button>
              </div>
            </div>
          </form>
        </Panel>

        <Panel
          title="Deterministic 3-Layer Prompt Composition"
          testId="prompt-composition-preview"
        >
          <div className="space-y-4">
            <div className="flex flex-wrap items-center gap-2 font-mono text-xs">
              <Badge tone="info">1. agent_system</Badge>
              <ArrowRight
                className="h-3.5 w-3.5 text-muted-foreground"
                aria-hidden="true"
              />
              <Badge tone={isEffectivelyEmpty ? 'neutral' : 'success'}>
                2. project_instruction
              </Badge>
              <ArrowRight
                className="h-3.5 w-3.5 text-muted-foreground"
                aria-hidden="true"
              />
              <Badge tone="accent">3. project_folders</Badge>
            </div>

            <div className="grid grid-cols-1 gap-3 md:grid-cols-3">
              <div
                data-testid="composition-layer-1"
                className="space-y-2 rounded-lg border border-border bg-muted/60 p-3"
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="inline-flex items-center gap-1.5 font-mono text-xs font-semibold text-foreground">
                    <Layers className="h-3.5 w-3.5" aria-hidden="true" />
                    <span>1. agent_system</span>
                  </span>
                  <Badge tone="info">Always active</Badge>
                </div>
                <p className="text-[11px] leading-relaxed text-muted-foreground">
                  The assigned Agent Profile&apos;s own{' '}
                  <code className="font-mono text-foreground">
                    system_prompt
                  </code>{' '}
                  establishes role identity and output contract rules first.
                </p>
              </div>

              <div
                data-testid="composition-layer-2"
                className={
                  isEffectivelyEmpty
                    ? 'space-y-2 rounded-lg border border-dashed border-border bg-muted/40 p-3'
                    : 'space-y-2 rounded-lg border border-status-success/35 bg-status-success/10 p-3'
                }
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="inline-flex items-center gap-1.5 font-mono text-xs font-semibold text-status-success">
                    <Layers className="h-3.5 w-3.5" aria-hidden="true" />
                    <span>2. project_instruction</span>
                  </span>
                  {isEffectivelyEmpty ? (
                    <Badge tone="neutral">Omitted (0 tokens)</Badge>
                  ) : (
                    <Badge tone="success" className="tabular-nums">
                      {`Included (~${String(estimatedTokens)} tokens)`}
                    </Badge>
                  )}
                </div>
                <p className="text-[11px] leading-relaxed text-muted-foreground">
                  {isEffectivelyEmpty
                    ? 'Only default headings detected — this layer is omitted at runtime so runs pay zero extra prompt tokens.'
                    : 'Your project-wide rules and architecture guidance are injected verbatim after the agent system prompt.'}
                </p>
              </div>

              <div
                data-testid="composition-layer-3"
                className="space-y-2 rounded-lg border border-border bg-muted/60 p-3"
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="inline-flex items-center gap-1.5 font-mono text-xs font-semibold text-status-accent">
                    <Layers className="h-3.5 w-3.5" aria-hidden="true" />
                    <span>3. project_folders</span>
                  </span>
                  <Badge tone="accent">Auto-generated</Badge>
                </div>
                <p className="text-[11px] leading-relaxed text-muted-foreground">
                  Summary of{' '}
                  <code className="font-mono text-foreground">
                    {project.root_path}
                  </code>
                  , output sink{' '}
                  <code className="font-mono text-foreground">
                    {project.asset_output_subdir}
                  </code>
                  , and {String(project.linked_folders.length)} linked folder
                  {project.linked_folders.length === 1 ? '' : 's'}.
                </p>
              </div>
            </div>
          </div>
        </Panel>
      </div>
    </section>
  );
}
