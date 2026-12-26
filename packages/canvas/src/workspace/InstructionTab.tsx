import { useMemo, useState } from 'react';
import type { FormEvent, ReactElement, ReactNode } from 'react';
import { DEFAULT_CORE_INSTRUCTION } from '@prometheon/contracts';
import type { ComposedPromptPart, ComposedSystemPrompt, Project, ProjectId } from '@prometheon/contracts';
import {
  CORE_INSTRUCTION_WARN_CHARS,
  estimateTokenCount,
  isEffectivelyEmptyInstruction,
} from '@prometheon/domain';
import {
  Badge,
  Button,
  ErrorBanner,
  PageContainer,
  Panel,
  PromptTextarea,
  SectionHeading,
} from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';
import {
  CheckCircle2,
  Layers,
  RotateCcw,
  Save,
} from 'lucide-react';
import { ContextFilesSection } from './ContextFilesSection';
import type { ContextFilesSectionProps } from './ContextFilesSection';
import { extractSubmissionError, mergeFieldErrors } from './shared';

export interface InstructionPreviewSkill {
  readonly source: string;
  readonly content: string;
}

export interface InstructionTabProps {
  readonly project: Project;
  readonly saving?: boolean | undefined;
  readonly errorMessage?: string | null | undefined;
  readonly fieldErrors?: Readonly<Record<string, string>> | undefined;
  readonly previewSkills?: readonly InstructionPreviewSkill[] | undefined;
  readonly onSaveInstruction: (
    coreInstruction: string,
  ) => Promise<Project | null | void>;
  readonly onClearErrors?: (() => void) | undefined;
  /** The project's context files; the section shows only with a daemon client. */
  readonly contextFilesClient?: ContextFilesSectionProps['client'] | undefined;
  readonly spec002Client?: ContextFilesSectionProps['spec002Client'] | undefined;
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

interface PromptPreviewLayer {
  readonly index: number;
  readonly title: string;
  readonly code: string;
  readonly statusTone: BadgeTone;
  readonly statusText: string;
  readonly sources: readonly string[];
  readonly dimmed: boolean;
  readonly body: ReactNode;
}

function buildComposedPreview(
  project: Project,
  draft: string,
  isEffectivelyEmpty: boolean,
  estimatedTokens: number,
  previewSkills: readonly InstructionPreviewSkill[],
): { readonly composed: ComposedSystemPrompt; readonly layers: readonly PromptPreviewLayer[] } {
  const projectSource = project.name.trim().length > 0 ? project.name.trim() : null;
  const linkedCount = project.linked_folders.length;
  const foldersSource = `${String(linkedCount)} linked folder${linkedCount === 1 ? '' : 's'}`;
  const parts: ComposedPromptPart[] = [
    { origin: 'AgentSystem', source: 'Agent profile', content: 'Agent profile system_prompt and output contract rules.' },
    ...(isEffectivelyEmpty ? [] : [{ origin: 'ProjectInstruction' as const, source: projectSource, content: draft.trim() }]),
    { origin: 'ProjectFolders', source: foldersSource, content: `Root ${project.root_path}, output ${project.asset_output_subdir}` },
    ...previewSkills.flatMap((s) => {
      const body = s.content.trim();
      if (body.length === 0) return [];
      const src = s.source.trim();
      return [{ origin: 'SkillsAndRules' as const, source: src.length > 0 ? src : null, content: body }];
    }),
  ];
  const skillSources = parts.filter((p) => p.origin === 'SkillsAndRules').map((p) => p.source).filter((s): s is string => Boolean(s));
  return {
    composed: { parts, rendered: parts.map((part) => part.content).join('\n\n') },
    layers: [
      {
        index: 1, title: 'Agent system', code: '1. agent_system', statusTone: 'info', statusText: 'Always active',
        sources: ['Agent profile'], dimmed: false,
        body: <>The assigned Agent Profile&apos;s own <code className="font-mono text-foreground">system_prompt</code> establishes role identity and output contract rules first.</>,
      },
      {
        index: 2, title: 'Project instruction', code: '2. project_instruction',
        statusTone: isEffectivelyEmpty ? 'neutral' : 'success',
        statusText: isEffectivelyEmpty ? 'Omitted (0 tokens)' : `Included (~${String(estimatedTokens)} tokens)`,
        sources: !isEffectivelyEmpty && projectSource !== null ? [projectSource] : [], dimmed: isEffectivelyEmpty,
        body: isEffectivelyEmpty
          ? 'Empty or default headings only — omitted at runtime so runs pay zero extra prompt tokens.'
          : 'Your project-wide rules and architecture guidance are injected verbatim after the agent system prompt.',
      },
      {
        index: 3, title: 'Project folders', code: '3. project_folders', statusTone: 'accent', statusText: 'Auto-generated',
        sources: [foldersSource], dimmed: false,
        body: <>Summary of <code className="font-mono text-foreground">{project.root_path}</code>, output sink <code className="font-mono text-foreground">{project.asset_output_subdir}</code>, and {foldersSource}.</>,
      },
      {
        index: 4, title: 'Skills & rules', code: '4. skills_and_rules',
        statusTone: skillSources.length > 0 ? 'info' : 'neutral',
        statusText: skillSources.length > 0 ? `${String(skillSources.length)} active` : 'Per-agent',
        sources: skillSources.length > 0 ? skillSources : ['Library skills'], dimmed: false,
        body: <>Non-empty library skills and rules attached to the agent run after project folders, each labeled with its <code className="font-mono text-foreground">source</code>.</>,
      },
    ],
  };
}

export function InstructionTab(props: InstructionTabProps): ReactElement {
  const {
    project,
    saving = false,
    errorMessage,
    fieldErrors,
    previewSkills = [],
    onSaveInstruction,
    onClearErrors,
    contextFilesClient,
    spec002Client = null,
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
  const { composed: composedPreview, layers: previewLayers } = useMemo(
    () => buildComposedPreview(project, draft, isEffectivelyEmpty, estimatedTokens, previewSkills),
    [project, draft, isEffectivelyEmpty, estimatedTokens, previewSkills],
  );
  const hasSkills = composedPreview.parts.some((p) => p.origin === 'SkillsAndRules');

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
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto text-foreground"
    >
      <PageContainer width="wide" className="gap-6 [&>*]:max-w-5xl">
        <div className="flex min-w-0 flex-col gap-1">
          <SectionHeading
            title="Project instruction"
            hint={
              isDirty ? (
                <Badge tone="warning" testId="instruction-dirty-badge">
                  Unsaved changes
                </Badge>
              ) : savedFeedback ? (
                <Badge tone="success" testId="instruction-saved-badge">
                  <CheckCircle2 className="h-3 w-3" aria-hidden="true" />
                  <span>Saved</span>
                </Badge>
              ) : undefined
            }
            actions={
              <span
                data-testid="instruction-status-pill"
                className="inline-flex items-center gap-1.5 text-xs text-muted-foreground"
              >
                <span
                  aria-hidden="true"
                  className={
                    isEffectivelyEmpty
                      ? 'size-1.5 shrink-0 rounded-full bg-status-idle'
                      : 'size-1.5 shrink-0 rounded-full bg-status-success'
                  }
                />
                <span>
                  {isEffectivelyEmpty
                    ? 'Empty default headings — omitted at runtime (0 tokens)'
                    : 'Active — injected as Layer 2 in worker system prompts'}
                </span>
              </span>
            }
          />
          <p className="max-w-2xl text-xs leading-relaxed text-muted-foreground">
            Shared rules and architecture guidance added to every worker run in{' '}
            <span className="text-foreground">{project.name}</span>. Headings
            left empty are dropped, so they cost nothing.
          </p>
        </div>

        <ErrorBanner
          title="Instruction Save Error"
          messages={errorBannerMessages}
          onDismiss={handleDismissError}
          testId="instruction-error-banner"
        />

        <div data-testid="instruction-editor-panel">
          <form
            onSubmit={handleFormSubmit}
            noValidate
            className="space-y-4"
            data-testid="instruction-form"
          >
            <PromptTextarea
              id="project-core-instruction"
              label="Core system instruction"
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

            <div className="flex flex-wrap items-center justify-between gap-3">
              <Button
                type="button"
                variant="ghost"
                size="sm"
                disabled={isBusy || draft === DEFAULT_CORE_INSTRUCTION}
                onClick={handleResetToDefault}
                testId="reset-instruction-button"
              >
                <RotateCcw className="h-3.5 w-3.5" aria-hidden="true" />
                <span>Reset to default headings</span>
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
                  <span>{isBusy ? 'Saving...' : 'Save instruction'}</span>
                </Button>
              </div>
            </div>
          </form>
        </div>

        {contextFilesClient !== undefined ? (
          <ContextFilesSection project={project} client={contextFilesClient} spec002Client={spec002Client} />
        ) : null}

        <Panel
          title="How each run's prompt is built"
          testId="prompt-composition-preview"
        >
          <div className="space-y-4">
            <div className="grid grid-cols-1 gap-5 md:grid-cols-2 xl:grid-cols-4">
              {previewLayers.map((layer) => (
                <div key={layer.code} data-testid={`composition-layer-${String(layer.index)}`} className={layer.dimmed ? 'space-y-2 opacity-70' : 'space-y-2'}>
                  <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1">
                    <span className="inline-flex items-center gap-1.5 text-xs font-semibold text-foreground"><Layers className="h-3.5 w-3.5" aria-hidden="true" /><span>{layer.title}</span></span>
                    <Badge tone={layer.statusTone} className="tabular-nums">{layer.statusText}</Badge>
                  </div>
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="font-mono text-[11px] text-muted-foreground">{layer.code}</span>
                    {layer.sources.map((src, idx) => (
                      <Badge key={`${src}-${String(idx)}`} tone={layer.index === 4 && hasSkills ? 'accent' : 'neutral'} className="tabular-nums" testId={layer.index === 4 && hasSkills ? `composition-layer-4-source-${String(idx)}` : `composition-layer-${String(layer.index)}-source`}>{src}</Badge>
                    ))}
                  </div>
                  <p className="text-[11px] leading-relaxed text-muted-foreground">{layer.body}</p>
                </div>
              ))}
            </div>
            <div data-testid="instruction-composition-summary" className="flex flex-wrap items-center justify-between gap-2 border-t border-border pt-3 text-[11px] tabular-nums text-muted-foreground">
              <span>{`Assembled preview layers: ${String(composedPreview.parts.length)}`}</span>
              <span>{isEffectivelyEmpty ? 'Layer 2 omitted (0 tokens)' : `Layer 2 included (~${String(estimatedTokens)} tokens)`}</span>
            </div>

            <div
              data-testid="instruction-context-files-note"
              className="flex flex-wrap items-center justify-between gap-2 border-t border-border pt-3 text-[11px] text-muted-foreground"
            >
              <span>
                Context files &amp; documents folder:{' '}
                <code className="font-mono text-foreground">
                  {project.settings?.documents_folder ?? 'docs'}
                </code>
              </span>
              <span>
                {project.settings?.documents_folder !== undefined &&
                project.settings?.documents_folder !== null
                  ? 'Configured in Settings'
                  : 'Default relative path (configure in Settings)'}
              </span>
            </div>
          </div>
        </Panel>
      </PageContainer>
    </section>
  );
}
