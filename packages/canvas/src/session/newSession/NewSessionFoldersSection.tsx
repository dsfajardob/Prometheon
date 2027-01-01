import { useState } from 'react';
import type { ReactElement } from 'react';
import type { DeliveryPolicy, IdentityOverview, Project } from '@prometheon/contracts';
import { formatGitIdentity } from '@prometheon/domain';
import { Icon, SectionHeading, TermHint, part, useI18n } from '@prometheon/ui';
import { DeliveryTimingSelect, TargetBranchPicker, deliveryTimingLabel, folderHasGit } from '../../workspace/TargetBranchPicker';
import type { NewBranchDraft } from '../../workspace/newBranchName';
import { isUsableTargetBranch } from './newSessionHelpers';

/** Where a launch's delivery timing comes from when the person did not choose it here. */
export type DeliveryTimingSource = 'project' | 'template' | null;

export interface NewSessionFoldersSectionProps {
  readonly chosenProject: Project | undefined;
  readonly selectedFlowProducesCode: boolean;
  readonly checkedFolderIds: ReadonlySet<string>;
  readonly folderIdentityOverview: IdentityOverview | null;
  readonly folderScopeError: string | null;
  readonly shownTiming: DeliveryPolicy;
  readonly timingSource: DeliveryTimingSource;
  readonly targetBranchByFolderId: Readonly<Record<string, string>>;
  readonly localBranchesByFolderId: Readonly<Record<string, readonly string[]>>;
  readonly storeFolderBranches: Readonly<Record<string, readonly string[]>>;
  readonly branchErrorByFolderId: Readonly<Record<string, string>>;
  /** Branches to make when the session starts, by folder id. */
  readonly newBranchByFolderId: Readonly<Record<string, NewBranchDraft>>;
  /** Why the daemon refused a folder's new branch at the last start, while its draft is unchanged. */
  readonly newBranchRefusalByFolderId: Readonly<Record<string, string>>;
  /** A new branch cannot be made as typed: keeps "Where the work goes" open so its reason shows. */
  readonly newBranchBlocked: boolean;
  readonly onChangeNewBranch: (folderId: string, draft: NewBranchDraft | null) => void;
  readonly onToggleFolder: (folderId: string, checked: boolean) => void;
  readonly onChangeTiming: (policy: DeliveryPolicy) => void;
  readonly onChangeTargetBranch: (folderId: string, branch: string) => void;
  readonly onRetryFolderBranches: (folderId: string) => void;
}

export function NewSessionFoldersSection(props: NewSessionFoldersSectionProps): ReactElement {
  const {
    chosenProject,
    selectedFlowProducesCode,
    checkedFolderIds,
    folderIdentityOverview,
    folderScopeError,
    shownTiming,
    timingSource,
    targetBranchByFolderId,
    localBranchesByFolderId,
    storeFolderBranches,
    branchErrorByFolderId,
    newBranchByFolderId,
    newBranchRefusalByFolderId,
    newBranchBlocked,
    onChangeNewBranch,
    onToggleFolder,
    onChangeTiming,
    onChangeTargetBranch,
    onRetryFolderBranches,
  } = props;
  const { t: tr } = useI18n();
  const [workOpen, setWorkOpen] = useState<boolean>(false);
  const workShown = workOpen || newBranchBlocked;

  const deliveryFolders = (chosenProject?.linked_folders ?? []).filter(
    (f) => checkedFolderIds.has(f.id) && folderHasGit(f),
  );

  return (
    <>
      <section className="space-y-2" data-testid="new-session-folder-scope">
        <SectionHeading
          title={tr(selectedFlowProducesCode ? 'newSession.linkedFolders' : 'newSession.readFolders')}
          count={chosenProject?.linked_folders.length ?? 0}
        />
        {chosenProject === undefined ? (
          <p className="text-2xs text-muted-foreground">
            {tr(selectedFlowProducesCode ? 'newSession.chooseProjectBranches' : 'newSession.chooseProjectFolders')}
          </p>
        ) : chosenProject.linked_folders.length === 0 ? (
          <p data-testid="new-session-folders-empty" className="text-2xs text-muted-foreground">{tr('newSession.noFolders')}</p>
        ) : (
          <div className="space-y-1.5">
            {chosenProject.linked_folders.map((folder) => {
              const checked = checkedFolderIds.has(folder.id);
              const isGit = folder.is_git_repo !== false && folder.link_status !== 'NonGit';
              const reading = isGit && checked && folder.access === 'ReadWrite'
                ? (folderIdentityOverview?.folders.find((f) => f.folder_id === folder.id)?.reading ?? null)
                : null;
              return (
                <div {...part('row')} key={folder.id} data-testid={`new-session-folder-row-${folder.id}`} className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-card px-3 py-1.5 text-xs">
                  <label className="flex min-w-0 flex-1 cursor-pointer items-center gap-2">
                    <input
                      {...part('checkbox', { state: { checked } })}
                      type="checkbox"
                      data-testid={`new-session-folder-check-${folder.id}`}
                      checked={checked}
                      className="size-3.5 accent-primary"
                      onChange={(e) => { onToggleFolder(folder.id, e.target.checked); }}
                    />
                    <Icon name="folder" className="size-3.5 shrink-0 text-muted-foreground" />
                    <span className="truncate font-medium text-foreground">{folder.label}</span>
                    <span {...part('badge', { tone: 'neutral' })} className="rounded-sm bg-secondary px-1.5 py-0.5 text-3xs text-secondary-foreground">{folder.access}</span>
                    {folder.link_status && folder.link_status !== 'Ready' ? (
                      <span data-testid={`new-session-folder-status-${folder.id}`} className={folder.link_status === 'NotFound' || folder.link_status === 'NotWritable' ? 'rounded-sm bg-status-error/14 px-1.5 py-0.5 text-3xs text-status-error' : 'rounded-sm bg-status-warning/14 px-1.5 py-0.5 text-3xs text-status-warning'}>
                        {folder.link_status}
                      </span>
                    ) : null}
                    {reading !== null ? (
                      <span data-testid={`new-session-folder-identity-${folder.id}`} title={tr('newSession.mergesCommittedAs', { identity: formatGitIdentity(reading), source: reading.source })} className="truncate text-2xs text-muted-foreground">
                        {tr('newSession.mergesAs', { identity: formatGitIdentity(reading) })}
                      </span>
                    ) : null}
                  </label>
                </div>
              );
            })}
          </div>
        )}
        {folderScopeError !== null ? (
          <div data-testid="new-session-folder-scope-error" className="flex items-center gap-1.5 text-2xs text-status-error">
            <Icon name="alert-triangle" className="size-3.5 shrink-0" /><span>{folderScopeError}</span>
          </div>
        ) : null}
      </section>

      {chosenProject !== undefined && selectedFlowProducesCode ? (
        <section className="space-y-1.5" data-testid="new-session-delivery">
          <button
            {...part('row')}
            type="button"
            aria-expanded={workShown}
            data-testid="new-session-delivery-toggle"
            onClick={(): void => setWorkOpen((o) => !o)}
            className="flex w-full items-center gap-2 rounded-md px-1 py-1 text-left text-xs transition-colors hover:bg-accent"
          >
            <span className="shrink-0 font-medium text-foreground">{tr('newSession.whereWorkGoes')}</span>
            <span data-testid="new-session-delivery-summary" className="min-w-0 flex-1 truncate text-muted-foreground">
              {[
                deliveryTimingLabel(shownTiming),
                ...deliveryFolders.map((f) => {
                  const made = f.access === 'ReadWrite' ? newBranchByFolderId[f.id] : undefined;
                  const target = made !== undefined
                    ? tr('newSession.newBranchSummary', { name: made.name.trim() || '…' })
                    : targetBranchByFolderId[f.id] || tr('newSession.itsDefaultBranch');
                  return `${f.label} → ${target}`;
                }),
              ].join(' · ')}
            </span>
            <Icon name="chevron-down" className={`size-3.5 shrink-0 text-muted-foreground transition-transform ${workShown ? 'rotate-180' : ''}`} aria-hidden="true" />
          </button>
          {workShown ? (
            <div {...part('panel')} className="space-y-2 rounded-md bg-muted/50 p-3 text-xs">
              <label className="flex items-center justify-between gap-3">
                <span className="text-muted-foreground"><TermHint term="delivery" /></span>
                <span className="flex items-center gap-2">
                  {timingSource !== null ? (
                    <span data-testid="new-session-delivery-timing-source" className="text-2xs text-muted-foreground">
                      {tr(timingSource === 'project' ? 'newSession.timingFromProject' : 'newSession.timingFromTemplate')}
                    </span>
                  ) : null}
                  <DeliveryTimingSelect value={shownTiming} testId="new-session-delivery-timing" onChange={onChangeTiming} />
                </span>
              </label>
              {chosenProject.linked_folders.filter((f) => checkedFolderIds.has(f.id)).map((folder) => {
                const making = newBranchByFolderId[folder.id] !== undefined && folder.access === 'ReadWrite' && folderHasGit(folder);
                return (
                <div key={folder.id} className={`flex justify-between gap-3 ${making ? 'items-start' : 'items-center'}`}>
                  <span className={`min-w-0 truncate text-foreground ${making ? 'py-2' : ''}`}>{folder.label}</span>
                  <div className={`flex justify-end ${making ? 'min-w-0 flex-1' : 'max-w-[60%]'}`}>
                    <TargetBranchPicker
                      folder={folder}
                      value={targetBranchByFolderId[folder.id] ?? ''}
                      branches={[...(localBranchesByFolderId[folder.id] ?? []), ...(storeFolderBranches[folder.id] ?? [])].filter((b) => isUsableTargetBranch(b))}
                      error={branchErrorByFolderId[folder.id]}
                      onRetry={(): void => { onRetryFolderBranches(folder.id); }}
                      noneLabel={tr('newSession.itsDefaultBranch')}
                      placeholder={tr('newSession.defaultBranch')}
                      align="end"
                      testIdPrefix="new-session-folder-branch"
                      testIdSuffix={`-${folder.id}`}
                      onChange={(b): void => { onChangeTargetBranch(folder.id, b); }}
                      {...(folder.access === 'ReadWrite'
                        ? { newBranch: newBranchByFolderId[folder.id] ?? null, newBranchRefusal: newBranchRefusalByFolderId[folder.id], onNewBranchChange: (draft: NewBranchDraft | null): void => { onChangeNewBranch(folder.id, draft); } }
                        : {})}
                    />
                  </div>
                </div>
                );
              })}
            </div>
          ) : null}
        </section>
      ) : null}
    </>
  );
}
