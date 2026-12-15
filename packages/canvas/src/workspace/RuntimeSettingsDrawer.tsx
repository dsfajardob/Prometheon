import { useEffect, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import type {
  AppSettings,
  BrowseDirectoryResponse,
  CheckDirectoryResponse,
  HarnessOverview,
} from '@prometheon/contracts';
import {
  Spec002ApiError,
  mapApiErrorsToFields,
} from '@prometheon/domain';
import type { WorkerApiClient } from '@prometheon/domain';
import {
  Button,
  DrawerShell,
  ErrorBanner,
  FieldErrorText,
  FolderPickerModal,
  NativeSelect,
} from '@prometheon/ui';
import type { NativeSelectOption } from '@prometheon/ui';
import { FolderOpen } from 'lucide-react';

export interface RuntimeSettingsDrawerProps {
  readonly isOpen: boolean;
  readonly onClose: () => void;
  readonly harnesses: readonly HarnessOverview[];
  readonly workerClient: WorkerApiClient;
  readonly onBrowseDirectory: (
    path?: string,
    includeHidden?: boolean,
  ) => Promise<BrowseDirectoryResponse>;
  readonly onCheckDirectory?:
    | ((path: string) => Promise<CheckDirectoryResponse>)
    | undefined;
  readonly onCreateDirectory?:
    | ((parentPath: string, name: string) => Promise<BrowseDirectoryResponse>)
    | undefined;
  readonly onSaved?: ((settings: AppSettings) => void) | undefined;
}

const KNOWN_SETTINGS_FIELDS: ReadonlySet<string> = new Set([
  'default_orchestrator_harness',
  'workspace_root',
  'default_max_parallel_cards',
]);

const POSITIVE_INT_RE = /^[1-9]\d*$/;

const INPUT_CLASS =
  'h-8 w-full rounded-md border bg-field px-2.5 text-xs text-foreground placeholder:text-muted-foreground transition-colors focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25 disabled:cursor-not-allowed disabled:opacity-50';

type RuntimeSettingsDrawerContentProps = Omit<
  RuntimeSettingsDrawerProps,
  'isOpen'
>;

function RuntimeSettingsDrawerContent(
  props: RuntimeSettingsDrawerContentProps,
): ReactElement {
  const {
    onClose,
    harnesses,
    workerClient,
    onBrowseDirectory,
    onCheckDirectory,
    onCreateDirectory,
    onSaved,
  } = props;

  const [loadedSettings, setLoadedSettings] = useState<AppSettings | null>(
    null,
  );
  const [defaultHarness, setDefaultHarness] = useState<string>('');
  const [workspaceRoot, setWorkspaceRoot] = useState<string>('');
  const [maxParallelText, setMaxParallelText] = useState<string>('');
  const [loading, setLoading] = useState<boolean>(true);
  const [saving, setSaving] = useState<boolean>(false);
  const [savedNotice, setSavedNotice] = useState<boolean>(false);
  const [fieldErrors, setFieldErrors] = useState<Record<string, string>>({});
  const [bannerError, setBannerError] = useState<string | null>(null);
  const [isFolderPickerOpen, setIsFolderPickerOpen] = useState<boolean>(false);

  useEffect((): (() => void) => {
    let cancelled = false;
    void workerClient
      .getSettings()
      .then((settings) => {
        if (cancelled) {
          return;
        }
        setLoadedSettings(settings);
        setDefaultHarness(settings.default_orchestrator_harness ?? '');
        setWorkspaceRoot(settings.workspace_root ?? '');
        setMaxParallelText(
          settings.default_max_parallel_cards !== undefined &&
            settings.default_max_parallel_cards !== null
            ? String(settings.default_max_parallel_cards)
            : '',
        );
      })
      .catch((err: unknown) => {
        if (cancelled) {
          return;
        }
        const message =
          err instanceof Error
            ? err.message
            : 'Failed to load runtime settings.';
        setBannerError(message);
      })
      .finally(() => {
        if (!cancelled) {
          setLoading(false);
        }
      });
    return (): void => {
      cancelled = true;
    };
  }, [workerClient]);

  function clearFieldError(field: string): void {
    setFieldErrors((prev) => {
      if (!(field in prev)) {
        return prev;
      }
      const next = { ...prev };
      delete next[field];
      return next;
    });
    setSavedNotice(false);
  }

  const harnessOptions: NativeSelectOption[] = [
    { value: '', label: 'Auto (first installed)' },
    ...harnesses.map((entry) => ({
      value: entry.descriptor.harness_id,
      label:
        entry.descriptor.display_name.trim().length > 0
          ? entry.descriptor.display_name
          : entry.descriptor.harness_id,
    })),
  ];
  if (
    defaultHarness.length > 0 &&
    !harnessOptions.some((opt) => opt.value === defaultHarness)
  ) {
    harnessOptions.push({ value: defaultHarness, label: defaultHarness });
  }

  async function handleSubmit(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    if (saving || loading) {
      return;
    }

    const trimmedParallel = maxParallelText.trim();
    if (trimmedParallel.length > 0 && !POSITIVE_INT_RE.test(trimmedParallel)) {
      setFieldErrors({
        default_max_parallel_cards:
          'Must be a whole number of at least 1.',
      });
      return;
    }

    setSaving(true);
    setBannerError(null);
    setFieldErrors({});
    setSavedNotice(false);

    const payload: AppSettings = {
      default_orchestrator_harness:
        defaultHarness.trim().length > 0 ? defaultHarness.trim() : null,
      workspace_root:
        workspaceRoot.trim().length > 0 ? workspaceRoot.trim() : null,
      default_max_parallel_cards:
        trimmedParallel.length > 0 ? Number.parseInt(trimmedParallel, 10) : null,
      ...(loadedSettings?.skill_library_path !== undefined
        ? { skill_library_path: loadedSettings.skill_library_path }
        : {}),
      ...(loadedSettings?.legacy_code_check_command !== undefined
        ? { legacy_code_check_command: loadedSettings.legacy_code_check_command }
        : {}),
    };

    try {
      const saved = await workerClient.putSettings(payload);
      setLoadedSettings(saved);
      setDefaultHarness(saved.default_orchestrator_harness ?? '');
      setWorkspaceRoot(saved.workspace_root ?? '');
      setMaxParallelText(
        saved.default_max_parallel_cards !== undefined &&
          saved.default_max_parallel_cards !== null
          ? String(saved.default_max_parallel_cards)
          : '',
      );
      setSavedNotice(true);
      onSaved?.(saved);
    } catch (err: unknown) {
      if (err instanceof Spec002ApiError) {
        const mapped = mapApiErrorsToFields(err.fields);
        setFieldErrors(mapped);
        const hasInline = Object.keys(mapped).some((key) =>
          KNOWN_SETTINGS_FIELDS.has(key),
        );
        if (!hasInline) {
          setBannerError(err.detail);
        }
      } else if (err instanceof Error) {
        setBannerError(err.message);
      } else {
        setBannerError('Failed to save runtime settings.');
      }
    } finally {
      setSaving(false);
    }
  }

  const harnessError = fieldErrors['default_orchestrator_harness'];
  const rootError = fieldErrors['workspace_root'];
  const maxParallelError = fieldErrors['default_max_parallel_cards'];

  return (
    <div
      data-testid="runtime-settings-backdrop"
      className="fixed inset-0 z-40 flex justify-end bg-scrim backdrop-blur-xs"
      onClick={(event): void => {
        if (event.target === event.currentTarget && !saving) {
          onClose();
        }
      }}
    >
      <DrawerShell
        title="Runtime settings"
        subtitle="Host defaults stored in settings.json"
        onClose={onClose}
        testId="runtime-settings-drawer"
      >
        <form
          noValidate
          onSubmit={(event): void => {
            void handleSubmit(event);
          }}
          data-testid="runtime-settings-form"
          className="flex flex-col gap-5"
        >
          {bannerError !== null ? (
            <ErrorBanner
              title="Runtime settings error"
              messages={[bannerError]}
              testId="runtime-settings-error-banner"
            />
          ) : null}

          <NativeSelect
            id="settings-default-orchestrator"
            name="default_orchestrator_harness"
            label="Default orchestrator harness"
            disabled={loading || saving}
            value={defaultHarness}
            options={harnessOptions}
            error={harnessError}
            hint="Used when a flow does not specify an orchestrator."
            onChange={(value): void => {
              setDefaultHarness(value);
              clearFieldError('default_orchestrator_harness');
            }}
          />

          <div className="flex flex-col gap-1">
            <label
              htmlFor="settings-workspace-root"
              className="text-xs font-medium text-foreground"
            >
              Default workspace root
            </label>
            <div className="flex items-center gap-2">
              <input
                id="settings-workspace-root"
                name="workspace_root"
                type="text"
                readOnly
                disabled={loading || saving}
                value={workspaceRoot}
                placeholder="Choose a folder..."
                data-testid="settings-workspace-root-input"
                aria-invalid={rootError !== undefined}
                className={`${INPUT_CLASS} flex-1 font-mono ${
                  rootError !== undefined
                    ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                    : 'border-input hover:border-border-strong'
                }`}
              />
              <Button
                type="button"
                variant="secondary"
                size="sm"
                disabled={loading || saving}
                testId="settings-workspace-root-browse"
                onClick={(): void => {
                  setIsFolderPickerOpen(true);
                }}
              >
                <FolderOpen className="h-3.5 w-3.5" aria-hidden="true" />
                <span>Browse</span>
              </Button>
              {workspaceRoot.length > 0 ? (
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  disabled={loading || saving}
                  testId="settings-workspace-root-clear"
                  onClick={(): void => {
                    setWorkspaceRoot('');
                    clearFieldError('workspace_root');
                  }}
                >
                  Clear
                </Button>
              ) : null}
            </div>
            <p className="text-[11px] leading-4 text-muted-foreground">
              Starting folder offered when opening or creating workspaces.
            </p>
            <FieldErrorText
              id="settings-workspace-root-error"
              message={rootError}
            />
          </div>

          <div className="flex flex-col gap-1">
            <label
              htmlFor="settings-max-parallel-cards"
              className="text-xs font-medium text-foreground"
            >
              Default max parallel cards
            </label>
            <input
              id="settings-max-parallel-cards"
              name="default_max_parallel_cards"
              type="number"
              min={1}
              step={1}
              disabled={loading || saving}
              value={maxParallelText}
              placeholder="Unset"
              data-testid="settings-max-parallel-input"
              aria-invalid={maxParallelError !== undefined}
              onChange={(event): void => {
                setMaxParallelText(event.currentTarget.value);
                clearFieldError('default_max_parallel_cards');
              }}
              className={`${INPUT_CLASS} tabular-nums ${
                maxParallelError !== undefined
                  ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                  : 'border-input hover:border-border-strong'
              }`}
            />
            <p className="text-[11px] leading-4 text-muted-foreground">
              Maximum cards executed concurrently when a flow does not set a
              limit.
            </p>
            <FieldErrorText
              id="settings-max-parallel-error"
              message={maxParallelError}
            />
          </div>

          <div className="flex items-center justify-between gap-2 border-t border-border pt-4">
            <span
              data-testid="runtime-settings-status"
              className="text-xs text-status-success"
            >
              {savedNotice ? 'Settings saved.' : ''}
            </span>
            <div className="flex items-center gap-2">
              <Button
                type="button"
                variant="secondary"
                size="sm"
                disabled={saving}
                testId="runtime-settings-cancel"
                onClick={onClose}
              >
                Cancel
              </Button>
              <Button
                type="submit"
                variant="primary"
                size="sm"
                disabled={loading || saving}
                testId="runtime-settings-save"
              >
                {saving ? 'Saving...' : 'Save settings'}
              </Button>
            </div>
          </div>
        </form>
      </DrawerShell>

      <FolderPickerModal
        isOpen={isFolderPickerOpen}
        title="Select Default Workspace Root"
        initialPath={workspaceRoot.length > 0 ? workspaceRoot : undefined}
        onBrowse={onBrowseDirectory}
        onCheckFolder={onCheckDirectory}
        onCreateFolder={onCreateDirectory}
        onSelect={(selectedPath): void => {
          setWorkspaceRoot(selectedPath);
          clearFieldError('workspace_root');
          setIsFolderPickerOpen(false);
        }}
        onClose={(): void => {
          setIsFolderPickerOpen(false);
        }}
      />
    </div>
  );
}

export function RuntimeSettingsDrawer(
  props: RuntimeSettingsDrawerProps,
): ReactElement | null {
  const { isOpen, ...rest } = props;
  if (!isOpen) {
    return null;
  }
  return <RuntimeSettingsDrawerContent {...rest} />;
}
