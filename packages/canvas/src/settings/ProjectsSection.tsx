import { useContext, useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { Project, ProjectId, SettingsSectionProps } from '@prometheon/contracts';
import { useAppSettingsStore, useNavigationStore, useProjectStore } from '@prometheon/domain';
import type { Spec002ApiClient } from '@prometheon/domain';
import { Button, FIELD_CLASS, FolderPickerModal, Icon, SectionHeading, SettingRow, getLocale, part, translate, useI18n } from '@prometheon/ui';
import { isNativeFolderPickerAvailable, pickNativeFolder } from '../projects/nativeFolderPicker';
import { SettingsClientsContext } from './settingsClientsContext';

/** How many of the three defaults a project sets itself: default CLI, auto-decide and cards at once (D-066). */
export function projectOverrideCount(project: Project): number {
  const s = project.settings;
  const autoDecide = s?.yolo != null || s?.yolo_defaults === true;
  return [s?.preferences?.default_cli != null, autoDecide, s?.preferences?.default_max_parallel_cards != null].filter(Boolean).length;
}

function overridesText(count: number): string {
  return translate(getLocale(), count === 0 ? 'settings.projects.noOverrides' : count === 1 ? 'settings.projects.override.one' : 'settings.projects.override.other', { n: count });
}

/** Opens the project's own Settings tab, where its overrides are changed. */
function openProjectSettings(client: Spec002ApiClient, id: ProjectId): void {
  useNavigationStore.getState().closeSession();
  useNavigationStore.getState().setActivePage('home');
  useProjectStore.getState().setActiveTab('settings');
  void useProjectStore.getState().selectProject(client, id).catch((): void => undefined);
}

/** Projects: the folder new projects are proposed in, and every known project with what it overrides. */
export default function ProjectsSection(props: SettingsSectionProps): ReactElement {
  const { focusedEntryId } = props;
  const { workerClient, spec002Client, onBrowseDirectory, onCheckDirectory, onCreateDirectory } = useContext(SettingsClientsContext);
  const root = useAppSettingsStore((s) => s.settings.workspace_root ?? null);
  const fieldErrors = useAppSettingsStore((s) => s.fieldErrors);
  const projects = useProjectStore((s) => s.projects);
  const [pickerOpen, setPickerOpen] = useState<boolean>(false);
  const { t } = useI18n();
  const listRef = useRef<HTMLDivElement>(null);
  const mountedRef = useRef<boolean>(true);
  const pickingRef = useRef<boolean>(false);

  useEffect((): (() => void) => {
    mountedRef.current = true;
    return (): void => { mountedRef.current = false; };
  }, []);
  useEffect((): void => {
    if (workerClient != null) void useAppSettingsStore.getState().load(workerClient).catch((): void => undefined);
  }, [workerClient]);
  useEffect((): void => {
    if (focusedEntryId === 'known-projects') listRef.current?.focus();
  }, [focusedEntryId]);

  const disabled = workerClient == null;
  const canBrowse = onBrowseDirectory !== undefined || isNativeFolderPickerAvailable();
  const saveRoot = (value: string | null): void => {
    if (workerClient != null) void useAppSettingsStore.getState().patch(workerClient, { workspace_root: value });
  };
  const handleBrowseRoot = (): void => {
    if (isNativeFolderPickerAvailable()) {
      if (pickingRef.current) return;
      pickingRef.current = true;
      void pickNativeFolder({ initialPath: root ?? undefined, title: t('settings.projects.pickTitle') })
        .then((result): void => {
          if (!mountedRef.current) return;
          if (result.kind === 'picked') { saveRoot(result.path); return; }
          if (result.kind === 'fallback' && onBrowseDirectory !== undefined) setPickerOpen(true);
        })
        .finally((): void => { pickingRef.current = false; });
      return;
    }
    if (onBrowseDirectory !== undefined) setPickerOpen(true);
  };

  return (
    <div className="flex max-w-2xl flex-col gap-8" data-testid="settings-section-projects">
      <div className="flex flex-col">
        <SettingRow
          label={t('settings.entry.workspace-root')} description={t('settings.projects.rootHint')}
          source={root !== null ? 'user' : 'app_default'} error={fieldErrors['workspace_root']}
          testId="settings-workspace-root" focused={focusedEntryId === 'workspace-root'}
        >
          {(control) => (
            <div className="flex items-center gap-2">
              <input
                {...control} {...part('field', { size: 'sm', state: { invalid: fieldErrors['workspace_root'] !== undefined } })} type="text" readOnly disabled={disabled} value={root ?? ''} placeholder={t('settings.projects.choose')}
                data-testid="settings-workspace-root-input" aria-invalid={fieldErrors['workspace_root'] !== undefined}
                className={`${FIELD_CLASS} w-64 font-mono`}
              />
              {canBrowse ? (
                <Button type="button" variant="secondary" size="sm" disabled={disabled} testId="settings-workspace-root-browse" onClick={handleBrowseRoot}>
                  <Icon name="folder-open" className="h-3.5 w-3.5" aria-hidden="true" /><span>{t('settings.storage.browse')}</span>
                </Button>
              ) : null}
              {root !== null ? (
                <Button type="button" variant="ghost" size="sm" disabled={disabled} testId="settings-workspace-root-clear" onClick={(): void => { saveRoot(null); }}>{t('settings.projects.clear')}</Button>
              ) : null}
            </div>
          )}
        </SettingRow>
      </div>
      <div ref={listRef} tabIndex={-1} className="flex flex-col rounded-md outline-none focus-visible:ring-2 focus-visible:ring-ring">
        <SectionHeading title={t('settings.section.projects')} hint={t('settings.projects.listHint')} />
        {projects.length === 0 ? (
          <p className="py-3 text-xs text-muted-foreground" data-testid="settings-projects-empty">{t('settings.projects.empty')}</p>
        ) : (
          <ul className="flex flex-col divide-y divide-border" data-testid="settings-projects-list">
            {projects.map((project) => {
              const count = projectOverrideCount(project);
              // Without the app's project client (tests) a row lists the project but does not open it.
              return (
                <li key={project.id}>
                  <button
                    {...part('row')}
                    type="button" data-testid={`settings-project-${project.id}`} disabled={spec002Client === undefined}
                    onClick={(): void => { if (spec002Client !== undefined) openProjectSettings(spec002Client, project.id); }}
                    className="flex w-full items-center justify-between gap-6 rounded-md py-3 text-left transition-colors outline-none enabled:hover:bg-muted/50 focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-default"
                  >
                    <span className="min-w-0 flex-1">
                      <span className="block truncate text-sm font-medium text-foreground">{project.name}</span>
                      <span className="block truncate font-mono text-xs text-muted-foreground">{project.root_path}</span>
                    </span>
                    {project.available === false ? (
                      <span className="shrink-0 text-xs text-status-warning" data-testid={`settings-project-${project.id}-missing`}>{t('settings.projects.missing')}</span>
                    ) : null}
                    <span className="shrink-0 text-xs text-muted-foreground tabular-nums" data-testid={`settings-project-${project.id}-overrides`}>
                      {overridesText(count)}
                    </span>
                  </button>
                </li>
              );
            })}
          </ul>
        )}
      </div>
      {onBrowseDirectory !== undefined ? (
        <FolderPickerModal
          isOpen={pickerOpen} title={t('settings.projects.pickTitle')} initialPath={root ?? undefined}
          onBrowse={onBrowseDirectory} onCheckFolder={onCheckDirectory} onCreateFolder={onCreateDirectory}
          onSelect={(p): void => { setPickerOpen(false); saveRoot(p); }}
          onClose={(): void => { setPickerOpen(false); }}
        />
      ) : null}
    </div>
  );
}
