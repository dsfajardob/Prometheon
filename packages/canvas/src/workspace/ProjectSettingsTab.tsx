import { useEffect, useMemo, useState } from 'react';
import type { ChangeEvent, FormEvent, KeyboardEvent, ReactElement, ReactNode } from 'react';
import { validateEnvNames } from '@prometheon/contracts';
import type {
  AppSettings,
  CommitAuthorMode,
  DefaultCli,
  EffectivePreferences,
  PluginEnablementScope,
  PluginSurfaceScope,
  Project,
  ProjectId,
  ProjectSettings,
  SettingSource,
  UpdateProjectRequest,
} from '@prometheon/contracts';
import { createWorkerApiClient, defaultCliOptions, useAgentRosterStore, useAppSettingsStore, usePluginsStore } from '@prometheon/domain';
import type { PluginsApiClient, WorkerApiClient } from '@prometheon/domain';
import {
  Badge,
  Button,
  ErrorBanner,
  FIELD_CLASS,
  FieldErrorText,
  Icon,
  Input,
  PageContainer,
  Panel,
  SectionHeading,
  SettingRow,
  Textarea,
  ToggleGroup,
  ToggleGroupItem,
  getLocale,
  part,
  translate,
  useI18n,
} from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';
import { PluginScopeRow, ScopedPluginSlot, defaultPluginsClient, pluginFields, pluginRows, usePluginScopes } from '../plugins/AgentPluginsSection';
import { extractSubmissionError, mergeFieldErrors } from './shared';
import { ProjectEnvironmentPanel } from './ProjectEnvironmentPanel';
import { defaultCliOptionsIn } from '../settings/defaultCliWords';

type PreferencesClient = Pick<WorkerApiClient, 'getSettings' | 'patchSettings' | 'getEffectivePreferences'>;
type OverriddenKey = 'default_cli' | 'default_max_parallel_cards';

export interface ProjectSettingsTabProps {
  readonly project: Project;
  readonly saving?: boolean | undefined;
  readonly errorMessage?: string | null | undefined;
  readonly fieldErrors?: Readonly<Record<string, string>> | undefined;
  readonly onUpdateProject: (
    req: UpdateProjectRequest,
  ) => Promise<Project | null | void>;
  readonly onClearErrors?: (() => void) | undefined;
  /** Reads the preferences in force for this project; the app's worker client when missing. */
  readonly settingsClient?: PreferencesClient | undefined;
}

interface SettingsDraft {
  readonly sourceKey: string;
  readonly name: string;
  readonly description: string;
  readonly yoloDefaults: boolean;
  readonly commitAuthorMode: CommitAuthorMode;
  readonly cardCommits: boolean;
  readonly cleanCodePatternsText: string;
  readonly noteLimitText: string;
  readonly documentsFolder: string;
  readonly envNames: readonly string[];
  /** The project's own default CLI; null inherits the user's. */
  readonly cli: DefaultCli | null;
  /** The project's own cards at once as typed; null inherits the user's. */
  readonly cardsText: string | null;
}

interface LocalErrorState {
  readonly projectId: ProjectId;
  readonly message: string | null;
  readonly fields: Record<string, string>;
}

function parseCommitAuthorModeValue(raw: string): CommitAuthorMode | null {
  return raw === 'KeepAgentName' || raw === 'UseGitConfig' ? raw : null;
}

function buildSourceKey(project: Project): string {
  return `${project.id}\u0000${String(project.updated_at_utc_ms)}\u0000${project.name}\u0000${JSON.stringify(project.settings ?? null)}`;
}

function createDraftFromProject(project: Project, sourceKey: string): SettingsDraft {
  const s = project.settings;
  return {
    sourceKey,
    name: project.name,
    description: project.description,
    yoloDefaults: s?.yolo_defaults ?? false,
    commitAuthorMode: s?.commit_author_mode ?? 'KeepAgentName',
    cardCommits: s?.card_commits ?? false,
    cleanCodePatternsText: (s?.clean_code_patterns ?? []).join('\n'),
    noteLimitText: s?.note_limit !== undefined && s.note_limit !== null ? String(s.note_limit) : '',
    documentsFolder: s?.documents_folder ?? '',
    envNames: s?.env_names ? [...s.env_names] : [],
    cli: s?.preferences?.default_cli ?? null,
    cardsText: s?.preferences?.default_max_parallel_cards != null ? String(s.preferences.default_max_parallel_cards) : null,
  };
}

/** The value a project inherits and its layer: the project's effective one unless the project sets it, else the user's. */
function inherited<K extends OverriddenKey>(
  key: K, projectEff: EffectivePreferences | undefined, userEff: EffectivePreferences | null,
): { readonly value: AppSettings[K] | null; readonly source: SettingSource } {
  const layer = projectEff !== undefined && projectEff.sources[key] !== 'project' ? projectEff : userEff;
  return { value: layer?.settings[key] ?? null, source: layer?.sources[key] ?? 'app_default' };
}

function parseCards(text: string | null): { readonly value: number | null; readonly error: string | null } {
  const trimmed = text?.trim() ?? '';
  if (trimmed.length === 0) return { value: null, error: null };
  return /^[1-9]\d*$/.test(trimmed) ? { value: Number.parseInt(trimmed, 10), error: null } : { value: null, error: translate(getLocale(), 'projectSettings.wholeNumber') };
}

function validateDocumentsFolder(raw: string): string | null {
  const trimmed = raw.trim();
  if (trimmed.length === 0) return null;
  return trimmed.includes('..') ? translate(getLocale(), 'projectSettings.docsTraversal') : null;
}

function parseNoteLimit(raw: string): { readonly value: number | null; readonly error: string | null } {
  const trimmed = raw.trim();
  if (trimmed.length === 0) return { value: null, error: null };
  if (!/^\d+$/.test(trimmed)) {
    return { value: null, error: translate(getLocale(), 'projectSettings.noteLimitInvalid') };
  }
  const parsed = Number.parseInt(trimmed, 10);
  return Number.isSafeInteger(parsed) && parsed >= 0
    ? { value: parsed, error: null }
    : { value: null, error: translate(getLocale(), 'projectSettings.noteLimitInvalid') };
}

function normalizePatterns(text: string): string[] {
  return text.split(/\r?\n/).map((line) => line.trim()).filter((line) => line.length > 0);
}

/** An empty field keeps the built-in list (`null`), unless the project already turned the check off with an empty list. */
function cleanCodePatternsToSave(text: string, stored: readonly string[] | null | undefined): string[] | null {
  const patterns = normalizePatterns(text);
  if (patterns.length > 0) return patterns;
  return stored !== null && stored !== undefined && stored.length === 0 ? [] : null;
}

function nullableTrimmed(value: string): string | null {
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function SettingsField(props: {
  readonly htmlFor: string;
  readonly label: string;
  readonly error?: string | undefined;
  readonly spanTwo?: boolean | undefined;
  readonly children: ReactNode;
}): ReactElement {
  return (
    <div className={props.spanTwo ? 'space-y-1.5 md:col-span-2' : 'space-y-1.5'}>
      <label htmlFor={props.htmlFor} className="text-xs font-medium text-foreground">
        {props.label}
      </label>
      {props.children}
      <FieldErrorText id={`${props.htmlFor}-error`} testId={`${props.htmlFor}-error`} message={props.error} />
    </div>
  );
}

function SettingsCheckbox(props: {
  readonly label: string;
  readonly checked: boolean;
  readonly disabled: boolean;
  readonly testId: string;
  readonly onChange: (checked: boolean) => void;
}): ReactElement {
  return (
    <label className="flex cursor-pointer items-center gap-2 text-xs text-foreground">
      <input
        {...part('checkbox')}
        type="checkbox"
        checked={props.checked}
        disabled={props.disabled}
        data-testid={props.testId}
        onChange={(e): void => {
          props.onChange(e.target.checked);
        }}
        className="size-3.5 accent-primary"
      />
      <span>{props.label}</span>
    </label>
  );
}

/**
 * The project's plugins, shown only when a plugin that can be turned on is installed: one choice
 * per plugin for this project and its project settings, each with the layer its value comes from,
 * then the sections plugins that are on here add.
 */
export function ProjectPluginsBlock(props: { readonly project: Project; readonly client?: PluginsApiClient | undefined }): ReactElement | null {
  const { project } = props;
  const client = useMemo(() => props.client ?? defaultPluginsClient(), [props.client]);
  const installed = usePluginsStore((s) => s.installed);
  const { entries, reload } = usePluginScopes(client, project.id);
  const slotScope = useMemo<PluginSurfaceScope>(() => ({ kind: 'project', workspace: project.root_path }), [project.root_path]);
  const rows = pluginRows(installed, entries);
  const { t } = useI18n();
  if (rows.length === 0) return null;
  const where: PluginEnablementScope = { kind: 'project', workspace: project.root_path };
  return (
    <>
      <Panel title={t('pluginScope.title')} testId="project-settings-plugins">
        <div className="space-y-3">
          {rows.map(({ entry, scope }) => {
            const id = entry.manifest.plugin_id;
            const own = scope.project?.enabled;
            return (
              <PluginScopeRow
                key={id} entry={entry} scope={scope} testId={`project-plugin-${id}`}
                options={[{ value: 'inherit', label: t(scope.app?.enabled === true ? 'pluginScope.asAppOn' : 'pluginScope.asAppOff') }, { value: 'on', label: t('pluginScope.on') }, { value: 'off', label: t('pluginScope.off') }]}
                choice={own == null ? 'inherit' : own ? 'on' : 'off'}
                onChoose={(v) => client.setEnablement(id, { scope: where, enabled: v === 'inherit' ? null : v === 'on' })}
                fields={pluginFields(entry, 'project')} ownSettings={scope.project?.settings ?? {}}
                onSaveSettings={(settings) => client.setSettings(id, { scope: where, settings })}
                onDone={reload}
              />
            );
          })}
        </div>
      </Panel>
      <ScopedPluginSlot slot="project_section" scope={slotScope} projectId={project.id} entries={entries} />
    </>
  );
}

export function ProjectSettingsTab(props: ProjectSettingsTabProps): ReactElement {
  const { project, saving = false, errorMessage, fieldErrors, onUpdateProject, onClearErrors, settingsClient } = props;
  const sourceKey = buildSourceKey(project);
  const prefsClient = useMemo<PreferencesClient>(() => settingsClient ?? createWorkerApiClient(resolveApiBaseUrl()), [settingsClient]);
  const harnesses = useAgentRosterStore((s) => s.harnesses);
  const { locale, t } = useI18n();
  const projectEff = useAppSettingsStore((s) => s.projectEffective[project.id]);
  const userEff = useAppSettingsStore((s) => s.effective);
  const loadEffective = (): void => {
    void useAppSettingsStore.getState().loadForProject(prefsClient, project.id).catch((): void => undefined);
  };
  useEffect((): void => {
    void useAppSettingsStore.getState().loadForProject(prefsClient, project.id).catch((): void => undefined);
  }, [prefsClient, project.id]);
  const baseDraft = useMemo(() => createDraftFromProject(project, sourceKey), [project, sourceKey]);

  const [draftOverride, setDraftOverride] = useState<SettingsDraft | null>(null);
  const [envInput, setEnvInput] = useState<string>('');
  const [envInputError, setEnvInputError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState<boolean>(false);
  const [savedProjectId, setSavedProjectId] = useState<ProjectId | null>(null);
  const [localError, setLocalError] = useState<LocalErrorState | null>(null);

  const draft = draftOverride !== null && draftOverride.sourceKey === sourceKey ? draftOverride : baseDraft;

  const isDirty = useMemo(
    () =>
      draft.name !== baseDraft.name ||
      draft.description !== baseDraft.description ||
      draft.yoloDefaults !== baseDraft.yoloDefaults ||
      draft.commitAuthorMode !== baseDraft.commitAuthorMode ||
      draft.cardCommits !== baseDraft.cardCommits ||
      draft.cleanCodePatternsText !== baseDraft.cleanCodePatternsText ||
      draft.noteLimitText !== baseDraft.noteLimitText ||
      draft.documentsFolder !== baseDraft.documentsFolder ||
      draft.envNames.join('\u0000') !== baseDraft.envNames.join('\u0000') ||
      JSON.stringify(draft.cli) !== JSON.stringify(baseDraft.cli) ||
      draft.cardsText !== baseDraft.cardsText,
    [draft, baseDraft],
  );

  const activeLocalError = localError !== null && localError.projectId === project.id ? localError : null;
  const mergedFieldErrors = useMemo<Record<string, string>>(
    () => mergeFieldErrors(fieldErrors, activeLocalError?.fields ?? {}),
    [fieldErrors, activeLocalError],
  );
  const documentsFolderInlineError = validateDocumentsFolder(draft.documentsFolder);
  const noteLimitParsed = parseNoteLimit(draft.noteLimitText);
  const cardsParsed = parseCards(draft.cardsText);
  const resolvedErrorMessage =
    activeLocalError?.message ??
    (errorMessage !== undefined && errorMessage !== null && errorMessage.trim().length > 0 ? errorMessage : null);
  const isBusy = saving || submitting;
  const savedFeedback = savedProjectId === project.id && !isDirty;

  function updateDraft(patch: Partial<SettingsDraft>): void {
    setDraftOverride({ ...draft, ...patch, sourceKey });
    setSavedProjectId(null);
    setLocalError(null);
  }

  function handleEnvInputChange(event: ChangeEvent<HTMLInputElement>): void {
    const next = event.target.value;
    setEnvInput(next);
    const trimmed = next.trim();
    if (trimmed.length === 0) {
      setEnvInputError(null);
      return;
    }
    if (trimmed.includes('=')) {
      setEnvInputError(t('projectSettings.envNameOnly'));
      return;
    }
    setEnvInputError(validateEnvNames([trimmed])['env_names[0]'] ?? null);
  }

  function handleAddEnvName(): void {
    const trimmed = envInput.trim();
    if (trimmed.length === 0) return;
    const nextList = [...draft.envNames, trimmed];
    const entryError = validateEnvNames(nextList)[`env_names[${String(nextList.length - 1)}]`];
    if (entryError !== undefined) {
      setEnvInputError(entryError);
      return;
    }
    setEnvInput('');
    setEnvInputError(null);
    updateDraft({ envNames: nextList });
  }

  function handleEnvKeyDown(event: KeyboardEvent<HTMLInputElement>): void {
    if (event.key === 'Enter') {
      event.preventDefault();
      handleAddEnvName();
    }
  }

  function handleDiscard(): void {
    setDraftOverride(null);
    setEnvInput('');
    setEnvInputError(null);
    setLocalError(null);
    setSavedProjectId(null);
    onClearErrors?.();
  }

  async function handleSubmit(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    setLocalError(null);
    setSavedProjectId(null);
    onClearErrors?.();

    const validationErrors: Record<string, string> = {};
    const trimmedName = draft.name.trim();
    if (trimmedName.length === 0) validationErrors['name'] = t('home.newProject.nameRequired');
    if (documentsFolderInlineError !== null) validationErrors['documents_folder'] = documentsFolderInlineError;
    if (noteLimitParsed.error !== null) validationErrors['note_limit'] = noteLimitParsed.error;
    if (cardsParsed.error !== null) validationErrors['default_max_parallel_cards'] = cardsParsed.error;
    for (const [key, msg] of Object.entries(validateEnvNames(draft.envNames))) {
      validationErrors[key] = msg;
    }
    if (envInput.trim().length > 0 && envInputError !== null) {
      validationErrors['env_names_input'] = envInputError;
    }
    if (Object.keys(validationErrors).length > 0) {
      setLocalError({
        projectId: project.id,
        message: t('projectSettings.fixFields'),
        fields: validationErrors,
      });
      return;
    }

    // The fields this tab does not edit (YOLO switches, off nodes, delivery timing and tidy-up,
    // which live in the Folders tab, ...) go back unchanged:
    // the daemon replaces the settings whole.
    // `git_name`/`git_email` are dropped: commits use the repository's own Git identity (D-069).
    const { git_name: _ignoredName, git_email: _ignoredEmail, ...kept } = project.settings ?? {};
    const nextSettings: ProjectSettings = {
      ...kept,
      yolo_defaults: draft.yoloDefaults,
      commit_author_mode: draft.commitAuthorMode,
      card_commits: draft.cardCommits,
      clean_code_patterns: cleanCodePatternsToSave(draft.cleanCodePatternsText, project.settings?.clean_code_patterns),
      note_limit: noteLimitParsed.value,
      documents_folder: nullableTrimmed(draft.documentsFolder),
      env_names: [...draft.envNames],
      // A project that never set a preference keeps none.
      ...(project.settings?.preferences != null || draft.cli !== null || cardsParsed.value !== null
        ? { preferences: { ...project.settings?.preferences, default_cli: draft.cli, default_max_parallel_cards: cardsParsed.value } }
        : {}),
    };

    setSubmitting(true);
    try {
      const updated = await onUpdateProject({
        name: trimmedName,
        description: draft.description.trim(),
        settings: nextSettings,
      });
      if (updated !== null) {
        setDraftOverride(null);
        setSavedProjectId(project.id);
        // Read again so the rows show what is in force now.
        loadEffective();
      }
    } catch (err: unknown) {
      const extracted = extractSubmissionError(err);
      setLocalError({ projectId: project.id, message: extracted.errorMessage, fields: extracted.fieldErrors });
    } finally {
      setSubmitting(false);
    }
  }

  const docsError =
    documentsFolderInlineError ?? mergedFieldErrors['documents_folder'] ?? mergedFieldErrors['settings.documents_folder'];
  const noteError =
    noteLimitParsed.error ?? mergedFieldErrors['note_limit'] ?? mergedFieldErrors['settings.note_limit'];
  const nameError = mergedFieldErrors['name'];
  const cliError = mergedFieldErrors['settings.preferences.default_cli'];
  const cardsError =
    cardsParsed.error ?? mergedFieldErrors['default_max_parallel_cards'] ?? mergedFieldErrors['settings.preferences.default_max_parallel_cards'];
  const userCli = inherited('default_cli', projectEff, userEff);
  const userCards = inherited('default_max_parallel_cards', projectEff, userEff);
  const shownCli = draft.cli ?? userCli.value;
  const effectiveEnvError =
    envInputError ?? mergedFieldErrors['env_names_input'] ?? mergedFieldErrors['env_names'] ?? mergedFieldErrors['settings.env_names'];

  return (
    <section data-testid="project-settings-tab" className="prometheon-sidebar-scroll min-h-0 flex-1 overflow-y-auto text-foreground">
      <PageContainer width="wide" className="gap-6 [&>*]:max-w-5xl">
        <SectionHeading
          title={t('projectSettings.title')}
          hint={
            isDirty ? (
              <Badge tone="warning" testId="project-settings-dirty-badge">{t('projectSettings.unsaved')}</Badge>
            ) : savedFeedback ? (
              <Badge tone="success" testId="project-settings-saved-badge">
                <Icon name="check-circle-2" className="h-3 w-3" aria-hidden="true" />
                <span>{t('projectSettings.saved')}</span>
              </Badge>
            ) : undefined
          }
        />

        <ErrorBanner
          title={t('projectSettings.errorTitle')}
          messages={resolvedErrorMessage !== null ? [resolvedErrorMessage] : []}
          onDismiss={(): void => { setLocalError(null); onClearErrors?.(); }}
          testId="project-settings-error-banner"
        />

        <form onSubmit={(event): void => { void handleSubmit(event); }} noValidate data-testid="project-settings-form" className="space-y-5">
          <Panel title={t('projectSettings.identity')} testId="project-settings-identity">
            <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
              <SettingsField htmlFor="project-settings-name" label={t('home.newProject.name')} error={nameError}>
                <Input
                  id="project-settings-name"
                  type="text"
                  value={draft.name}
                  disabled={isBusy}
                  ariaInvalid={nameError !== undefined}
                  testId="project-settings-name"
                  onChange={(e): void => { updateDraft({ name: e.target.value }); }}
                />
              </SettingsField>

              <SettingsField htmlFor="project-settings-documents-folder" label={t('projectSettings.docsFolder')} error={docsError}>
                <Input
                  id="project-settings-documents-folder"
                  type="text"
                  placeholder="docs"
                  value={draft.documentsFolder}
                  disabled={isBusy}
                  ariaInvalid={docsError !== undefined}
                  testId="project-settings-documents-folder"
                  onChange={(e): void => { updateDraft({ documentsFolder: e.target.value }); }}
                />
              </SettingsField>

              <SettingsField htmlFor="project-settings-description" label={t('home.newProject.description')} spanTwo>
                <Textarea
                  id="project-settings-description"
                  rows={2}
                  value={draft.description}
                  disabled={isBusy}
                  testId="project-settings-description"
                  onChange={(e): void => { updateDraft({ description: e.target.value }); }}
                />
              </SettingsField>
            </div>
          </Panel>

          <Panel title={t('projectSettings.defaults')} testId="project-settings-defaults">
            <SettingRow
              label={t('settings.entry.default-cli')} description={t('projectSettings.defaultCliHint')}
              inProject source={draft.cli !== null ? 'project' : userCli.source}
              onReset={(): void => { updateDraft({ cli: null }); }} error={cliError} testId="project-settings-default-cli"
            >
              {(control) => (
                <select
                  {...control} {...part('field')} data-testid="project-settings-default-cli-select" disabled={isBusy}
                  value={shownCli?.harness_id ?? ''}
                  onChange={(e): void => { const id = e.currentTarget.value; updateDraft({ cli: id.length > 0 ? { harness_id: id } : null }); }}
                  className={`${FIELD_CLASS} max-w-48`}
                >
                  {defaultCliOptionsIn(defaultCliOptions(harnesses, shownCli?.harness_id ?? null), locale)
                    // Automatic means "use your settings" here, so it is offered only when you have no default CLI.
                    .filter((o) => o.value !== '' || userCli.value === null).map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
                </select>
              )}
            </SettingRow>
            <SettingRow
              label={t('settings.entry.cards-at-once')} description={t('projectSettings.cardsHint')}
              inProject source={draft.cardsText !== null ? 'project' : userCards.source}
              onReset={(): void => { updateDraft({ cardsText: null }); }} error={cardsError} testId="project-settings-cards-at-once"
            >
              {(control) => (
                <input
                  {...control} {...part('field')} type="number" min={1} step={1} placeholder={t('projectSettings.auto')} data-testid="project-settings-cards-input" disabled={isBusy}
                  value={draft.cardsText ?? (userCards.value !== null ? String(userCards.value) : '')} aria-invalid={cardsError !== undefined}
                  onChange={(e): void => { updateDraft({ cardsText: e.currentTarget.value }); }}
                  className={`${FIELD_CLASS} w-20 tabular-nums`}
                />
              )}
            </SettingRow>
            <div className="py-3">
              <SettingsCheckbox
                label={t('projectSettings.yoloDefault')}
                checked={draft.yoloDefaults}
                disabled={isBusy}
                testId="project-settings-yolo-defaults"
                onChange={(checked): void => { updateDraft({ yoloDefaults: checked }); }}
              />
            </div>
          </Panel>

          <Panel title={t('projectSettings.gitSession')} testId="project-settings-git-session">
            <p className="mb-3 text-2xs text-muted-foreground">{t('projectSettings.deliveryElsewhere')}</p>
            <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
              <div className="flex flex-col gap-1.5">
                <span className="text-xs font-medium text-foreground">{t('projectSettings.commits')}</span>
                <ToggleGroup
                  value={draft.commitAuthorMode}
                  ariaLabel={t('session.commitAuthor')}
                  testId="project-settings-commit-author-mode"
                  onValueChange={(raw): void => {
                    const parsed = parseCommitAuthorModeValue(raw);
                    if (parsed !== null) updateDraft({ commitAuthorMode: parsed });
                  }}
                >
                  <ToggleGroupItem value="KeepAgentName" disabled={isBusy} testId="project-settings-commit-author-KeepAgentName">{t('projectSettings.keepAgentName')}</ToggleGroupItem>
                  <ToggleGroupItem value="UseGitConfig" disabled={isBusy} testId="project-settings-commit-author-UseGitConfig">{t('projectSettings.squashMine')}</ToggleGroupItem>
                </ToggleGroup>
                <p className="text-2xs text-muted-foreground">{t('projectSettings.yourName')}</p>
              </div>

              <SettingsField htmlFor="project-settings-note-limit" label={t('projectSettings.noteLimit')} error={noteError}>
                <Input
                  id="project-settings-note-limit"
                  type="number"
                  min={0}
                  step={1}
                  placeholder={t('projectSettings.unset')}
                  value={draft.noteLimitText}
                  disabled={isBusy}
                  ariaInvalid={noteError !== undefined}
                  className="tabular-nums"
                  testId="project-settings-note-limit"
                  onChange={(e): void => { updateDraft({ noteLimitText: e.target.value }); }}
                />
              </SettingsField>

              <div className="flex flex-col justify-center gap-2.5 pt-2">
                <SettingsCheckbox
                  label={t('projectSettings.cardCommits')}
                  checked={draft.cardCommits}
                  disabled={isBusy}
                  testId="project-settings-card-commits"
                  onChange={(checked): void => { updateDraft({ cardCommits: checked }); }}
                />
              </div>
            </div>
          </Panel>

          <Panel title={t('projectSettings.cleanupEnv')} testId="project-settings-env-cleanup">
            <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
              <SettingsField htmlFor="project-settings-clean-code-patterns" label={t('projectSettings.refusedFiles')}>
                <Textarea
                  id="project-settings-clean-code-patterns"
                  rows={4}
                  placeholder={'*.tmp\ndist/'}
                  value={draft.cleanCodePatternsText}
                  disabled={isBusy}
                  className="font-mono text-xs"
                  testId="project-settings-clean-code-patterns"
                  onChange={(e): void => { updateDraft({ cleanCodePatternsText: e.target.value }); }}
                />
                <p className="text-2xs text-muted-foreground">{t('projectSettings.patternHint')}</p>
                {normalizePatterns(draft.cleanCodePatternsText).length === 0 ? (
                  <p className="text-2xs text-muted-foreground" data-testid="project-settings-clean-code-default">
                    {t(project.settings?.clean_code_patterns?.length === 0 ? 'projectSettings.patternsOff' : 'projectSettings.patternsBuiltIn')}
                  </p>
                ) : null}
              </SettingsField>

              <div className="space-y-2">
                <label htmlFor="project-settings-env-input" className="text-xs font-medium text-foreground">
                  {t('projectSettings.envLabel')}
                </label>
                <div className="flex items-center gap-2">
                  <Input
                    id="project-settings-env-input"
                    type="text"
                    placeholder={t('projectSettings.envPlaceholder')}
                    value={envInput}
                    disabled={isBusy}
                    ariaInvalid={effectiveEnvError !== undefined}
                    className="font-mono text-xs"
                    testId="project-settings-env-input"
                    onChange={handleEnvInputChange}
                    onKeyDown={handleEnvKeyDown}
                  />
                  <Button
                    type="button"
                    variant="secondary"
                    size="sm"
                    disabled={isBusy || envInput.trim().length === 0 || envInputError !== null}
                    testId="project-settings-env-add"
                    onClick={handleAddEnvName}
                  >
                    <Icon name="plus" className="h-3.5 w-3.5" aria-hidden="true" />
                    <span>{t('projectSettings.add')}</span>
                  </Button>
                </div>
                <FieldErrorText id="project-settings-env-error" testId="project-settings-env-error" message={effectiveEnvError} />
                <p className="text-2xs text-muted-foreground">
                  {t('projectSettings.envHint')}
                </p>

                {draft.envNames.length > 0 ? (
                  <div data-testid="project-settings-env-list" className="flex flex-wrap gap-1.5 pt-1">
                    {draft.envNames.map((envName) => (
                      <Badge key={envName} variant="outline" testId={`project-settings-env-chip-${envName}`} className="gap-1 font-mono">
                        <span>{envName}</span>
                        <button
                          {...part('button', { variant: 'ghost', size: 'icon-sm' })}
                          type="button"
                          aria-label={t('ui.attachment.remove', { name: envName })}
                          data-testid={`project-settings-env-remove-${envName}`}
                          disabled={isBusy}
                          onClick={(): void => { updateDraft({ envNames: draft.envNames.filter((item) => item !== envName) }); }}
                          className="inline-flex size-3.5 cursor-pointer items-center justify-center rounded-xs text-muted-foreground transition-colors hover:text-foreground"
                        >
                          <Icon name="x" className="size-2.5" aria-hidden="true" />
                        </button>
                      </Badge>
                    ))}
                  </div>
                ) : null}
              </div>
            </div>
          </Panel>

          <div className="flex flex-wrap items-center justify-between gap-3">
            <Button type="button" variant="ghost" size="sm" disabled={isBusy || !isDirty} testId="project-settings-discard" onClick={handleDiscard}>
              <Icon name="rotate-ccw" className="h-3.5 w-3.5" aria-hidden="true" />
              <span>{t('projectSettings.discard')}</span>
            </Button>
            <div className="flex items-center gap-2.5">
              {savedFeedback ? (
                <span role="status" data-testid="project-settings-saved-feedback" className="inline-flex items-center gap-1.5 text-xs text-status-success">
                  <Icon name="check-circle-2" className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>{t('projectSettings.settingsSaved')}</span>
                </span>
              ) : null}
              <Button type="submit" variant="primary" size="sm" disabled={isBusy || !isDirty} testId="project-settings-save">
                <Icon name="save" className="h-3.5 w-3.5" aria-hidden="true" />
                <span>{t(isBusy ? 'agentForm.saving' : 'pluginScope.saveSettings')}</span>
              </Button>
            </div>
          </div>
        </form>

        <ProjectEnvironmentPanel key={project.id} projectId={project.id} />

        <ProjectPluginsBlock project={project} />
      </PageContainer>
    </section>
  );
}
