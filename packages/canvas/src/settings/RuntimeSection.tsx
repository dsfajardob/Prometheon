import { useCallback, useEffect, useRef, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import type {
  AppSettings, BrowseDirectoryResponse, CheckDirectoryResponse, HarnessOverview,
} from '@prometheon/contracts';
import { Spec002ApiError, mapApiErrorsToFields } from '@prometheon/domain';
import type { WorkerApiClient } from '@prometheon/domain';
import { Button, FieldErrorText, FolderPickerModal, NativeSelect } from '@prometheon/ui';
import type { NativeSelectOption } from '@prometheon/ui';
import { FolderOpen } from 'lucide-react';

export interface RuntimeSectionProps {
  readonly harnesses: readonly HarnessOverview[];
  readonly workerClient: WorkerApiClient;
  readonly onBrowseDirectory?: ((path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>) | undefined;
  readonly onCheckDirectory?: ((path: string) => Promise<CheckDirectoryResponse>) | undefined;
  readonly onCreateDirectory?: ((parentPath: string, name: string) => Promise<BrowseDirectoryResponse>) | undefined;
  readonly onDirtyChange?: ((dirty: boolean) => void) | undefined;
}

const KNOWN_FIELDS: ReadonlySet<string> = new Set([
  'default_orchestrator_harness', 'workspace_root', 'default_max_parallel_cards',
]);
const POSITIVE_INT_RE = /^[1-9]\d*$/;
const INPUT_CLASS =
  'h-8 rounded-md border bg-field px-2.5 text-xs text-foreground placeholder:text-muted-foreground transition-colors focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25 disabled:cursor-not-allowed disabled:opacity-50';

function toDraft(s: AppSettings): { readonly harness: string; readonly root: string; readonly max: string } {
  return {
    harness: s.default_orchestrator_harness ?? '',
    root: s.workspace_root ?? '',
    max: s.default_max_parallel_cards != null ? String(s.default_max_parallel_cards) : '',
  };
}

export function RuntimeSection(props: RuntimeSectionProps): ReactElement {
  const { harnesses, workerClient, onBrowseDirectory, onCheckDirectory, onCreateDirectory, onDirtyChange } = props;
  const [loaded, setLoaded] = useState<AppSettings | null>(null);
  const [defaultHarness, setDefaultHarness] = useState<string>('');
  const [workspaceRoot, setWorkspaceRoot] = useState<string>('');
  const [maxParallelText, setMaxParallelText] = useState<string>('');
  const [loading, setLoading] = useState<boolean>(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [saving, setSaving] = useState<boolean>(false);
  const [savedNotice, setSavedNotice] = useState<boolean>(false);
  const [fieldErrors, setFieldErrors] = useState<Record<string, string>>({});
  const [saveError, setSaveError] = useState<string | null>(null);
  const [isPickerOpen, setIsPickerOpen] = useState<boolean>(false);
  const focusedFirstRef = useRef<boolean>(false);
  const fetchSeqRef = useRef<number>(0);

  const loadSettings = useCallback((): void => {
    const seq = fetchSeqRef.current + 1;
    fetchSeqRef.current = seq;
    void workerClient.getSettings()
      .then((s) => {
        if (fetchSeqRef.current !== seq) return;
        const d = toDraft(s);
        setLoaded(s);
        setDefaultHarness(d.harness);
        setWorkspaceRoot(d.root);
        setMaxParallelText(d.max);
      })
      .catch((err: unknown) => {
        if (fetchSeqRef.current === seq) {
          setLoadError(err instanceof Error ? err.message : 'Could not load runtime settings.');
        }
      })
      .finally(() => { if (fetchSeqRef.current === seq) setLoading(false); });
  }, [workerClient]);

  useEffect((): (() => void) => {
    loadSettings();
    return (): void => { fetchSeqRef.current += 1; };
  }, [loadSettings]);

  useEffect((): void => {
    if (!loading && loaded !== null && !focusedFirstRef.current) {
      focusedFirstRef.current = true;
      const first = document.getElementById('settings-default-orchestrator');
      if (first instanceof HTMLElement) first.focus();
    }
  }, [loading, loaded]);

  const savedDraft = loaded !== null ? toDraft(loaded) : null;
  const isDirty = savedDraft !== null && (
    defaultHarness !== savedDraft.harness ||
    workspaceRoot !== savedDraft.root ||
    maxParallelText !== savedDraft.max
  );

  useEffect((): (() => void) => {
    onDirtyChange?.(isDirty);
    return (): void => { onDirtyChange?.(false); };
  }, [isDirty, onDirtyChange]);

  function clearFieldError(field: string): void {
    setFieldErrors((prev) => {
      if (!(field in prev)) return prev;
      const next = { ...prev };
      delete next[field];
      return next;
    });
    setSavedNotice(false);
    setSaveError(null);
  }

  function handleDiscard(): void {
    if (savedDraft === null) return;
    setDefaultHarness(savedDraft.harness);
    setWorkspaceRoot(savedDraft.root);
    setMaxParallelText(savedDraft.max);
    setFieldErrors({});
    setSaveError(null);
    setSavedNotice(false);
  }

  const harnessOptions: NativeSelectOption[] = [
    { value: '', label: 'Auto (first installed)' },
    ...harnesses.map((entry) => ({
      value: entry.descriptor.harness_id,
      label: entry.descriptor.display_name.trim() || entry.descriptor.harness_id,
    })),
  ];
  if (defaultHarness.length > 0 && !harnessOptions.some((o) => o.value === defaultHarness)) {
    harnessOptions.push({ value: defaultHarness, label: defaultHarness });
  }

  const controlsDisabled = loading || saving || loaded === null;

  async function handleSubmit(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    if (controlsDisabled) return;
    const trimmedMax = maxParallelText.trim();
    if (trimmedMax.length > 0 && !POSITIVE_INT_RE.test(trimmedMax)) {
      setFieldErrors({ default_max_parallel_cards: 'Must be a whole number of at least 1.' });
      return;
    }
    setSaving(true);
    setSaveError(null);
    setFieldErrors({});
    setSavedNotice(false);
    const payload: AppSettings = {
      default_orchestrator_harness: defaultHarness.trim() || null,
      workspace_root: workspaceRoot.trim() || null,
      default_max_parallel_cards: trimmedMax.length > 0 ? Number.parseInt(trimmedMax, 10) : null,
      ...(loaded.skill_library_path !== undefined ? { skill_library_path: loaded.skill_library_path } : {}),
      ...(loaded.legacy_code_check_command !== undefined ? { legacy_code_check_command: loaded.legacy_code_check_command } : {}),
    };
    try {
      const saved = await workerClient.putSettings(payload);
      const d = toDraft(saved);
      setLoaded(saved);
      setDefaultHarness(d.harness);
      setWorkspaceRoot(d.root);
      setMaxParallelText(d.max);
      setSavedNotice(true);
    } catch (err: unknown) {
      if (err instanceof Spec002ApiError) {
        const mapped = mapApiErrorsToFields(err.fields);
        setFieldErrors(mapped);
        if (!Object.keys(mapped).some((k) => KNOWN_FIELDS.has(k))) setSaveError(err.detail);
      } else {
        setSaveError(err instanceof Error ? err.message : 'Failed to save runtime settings.');
      }
    } finally {
      setSaving(false);
    }
  }

  const rootError = fieldErrors['workspace_root'];
  const maxErr = fieldErrors['default_max_parallel_cards'];
  const errBorder = 'border-status-error/70 focus:border-status-error focus:ring-status-error/25';
  const okBorder = 'border-input hover:border-border-strong';

  return (
    <div className="max-w-xl space-y-5">
      <div className="space-y-1">
        <h2 id="settings-section-runtime-heading" className="text-sm font-semibold tracking-tight text-foreground">Runtime</h2>
        <p className="text-xs leading-relaxed text-muted-foreground">Defaults used when a flow or a project does not set its own.</p>
      </div>

      {loadError !== null ? (
        <div role="alert" data-testid="runtime-settings-load-error" className="flex items-center gap-3 text-xs text-status-error">
          <span>{loadError}</span>
          <Button type="button" variant="secondary" size="xs" testId="runtime-settings-retry" onClick={(): void => { setLoading(true); setLoadError(null); loadSettings(); }}>
            Try again
          </Button>
        </div>
      ) : null}

      <form noValidate onSubmit={(e): void => { void handleSubmit(e); }} data-testid="runtime-settings-form" className="flex flex-col gap-5">
        {saveError !== null ? <p role="alert" data-testid="runtime-settings-error-banner" className="text-xs text-status-error">{saveError}</p> : null}

        <NativeSelect
          id="settings-default-orchestrator" name="default_orchestrator_harness" label="Default orchestrator harness"
          disabled={controlsDisabled} value={defaultHarness} options={harnessOptions}
          error={fieldErrors['default_orchestrator_harness']}
          hint="Used when a flow does not specify an orchestrator."
          onChange={(v): void => { setDefaultHarness(v); clearFieldError('default_orchestrator_harness'); }}
        />

        <div className="flex flex-col gap-1">
          <label htmlFor="settings-workspace-root" className="text-xs font-medium text-foreground">Default workspace root</label>
          <div className="flex items-center gap-2">
            <input
              id="settings-workspace-root" name="workspace_root" type="text" readOnly disabled={controlsDisabled}
              value={workspaceRoot} placeholder="Choose a folder..." data-testid="settings-workspace-root-input"
              aria-invalid={rootError !== undefined}
              className={`${INPUT_CLASS} w-full flex-1 font-mono ${rootError !== undefined ? errBorder : okBorder}`}
            />
            {onBrowseDirectory !== undefined ? (
              <Button type="button" variant="secondary" size="sm" disabled={controlsDisabled} testId="settings-workspace-root-browse" onClick={(): void => { setIsPickerOpen(true); }}>
                <FolderOpen className="h-3.5 w-3.5" aria-hidden="true" />
                <span>Browse</span>
              </Button>
            ) : null}
            {workspaceRoot.length > 0 ? (
              <Button type="button" variant="ghost" size="sm" disabled={controlsDisabled} testId="settings-workspace-root-clear" onClick={(): void => { setWorkspaceRoot(''); clearFieldError('workspace_root'); }}>
                Clear
              </Button>
            ) : null}
          </div>
          <FieldErrorText id="settings-workspace-root-error" message={rootError} />
        </div>

        <div className="flex flex-col gap-1">
          <label htmlFor="settings-max-parallel-cards" className="text-xs font-medium text-foreground">Default max parallel cards</label>
          <input
            id="settings-max-parallel-cards" name="default_max_parallel_cards" type="number" min={1} step={1}
            disabled={controlsDisabled} value={maxParallelText} placeholder="Unset"
            data-testid="settings-max-parallel-input" aria-invalid={maxErr !== undefined}
            onChange={(e): void => { setMaxParallelText(e.currentTarget.value); clearFieldError('default_max_parallel_cards'); }}
            className={`${INPUT_CLASS} w-24 tabular-nums ${maxErr !== undefined ? errBorder : okBorder}`}
          />
          <FieldErrorText id="settings-max-parallel-error" message={maxErr} />
        </div>

        <div className="flex items-center gap-3 pt-1">
          <Button type="submit" variant="primary" size="sm" disabled={controlsDisabled} testId="runtime-settings-save">
            {saving ? 'Saving...' : 'Save'}
          </Button>
          {isDirty ? (
            <Button type="button" variant="ghost" size="sm" disabled={saving} testId="runtime-settings-discard" onClick={handleDiscard}>
              Discard changes
            </Button>
          ) : null}
          <span data-testid="runtime-settings-status" className="text-xs text-status-success">{savedNotice ? 'Settings saved.' : ''}</span>
        </div>
      </form>

      {onBrowseDirectory !== undefined ? (
        <FolderPickerModal
          isOpen={isPickerOpen} title="Select Default Workspace Root"
          initialPath={workspaceRoot.length > 0 ? workspaceRoot : undefined}
          onBrowse={onBrowseDirectory} onCheckFolder={onCheckDirectory} onCreateFolder={onCreateDirectory}
          onSelect={(p): void => { setWorkspaceRoot(p); clearFieldError('workspace_root'); setIsPickerOpen(false); }}
          onClose={(): void => { setIsPickerOpen(false); }}
        />
      ) : null}
    </div>
  );
}
