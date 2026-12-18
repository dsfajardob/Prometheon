import { useCallback, useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { BrowseDirectoryResponse, CheckDirectoryResponse, HarnessOverview } from '@prometheon/contracts';
import { useAgentRosterStore, useNavigationStore } from '@prometheon/domain';
import type { CatalogApiClient, WorkerApiClient } from '@prometheon/domain';
import {
  AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter,
  AlertDialogHeader, AlertDialogTitle, Button, PageContainer, PageHeader,
} from '@prometheon/ui';
import { RuntimeSection } from './RuntimeSection';
import { ModelsCatalogSettings } from './ModelsCatalogSettings';
import { LocalModelServerSettings } from './LocalModelServerSettings';
import { GeneralGuardSettings } from './GeneralGuardSettings';

export interface SettingsSectionDefinition {
  readonly id: string;
  readonly title: string;
  readonly render: () => ReactElement;
}

export interface SettingsPageProps {
  readonly harnesses?: readonly HarnessOverview[] | undefined;
  /** The daemon's worker client, created in `main.tsx`. Without one the sections it backs are not shown and nothing is fetched. */
  readonly workerClient?: WorkerApiClient | null | undefined;
  readonly catalogClient?: CatalogApiClient | null | undefined;
  readonly onBrowseDirectory?: ((path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>) | undefined;
  readonly onCheckDirectory?: ((path: string) => Promise<CheckDirectoryResponse>) | undefined;
  readonly onCreateDirectory?: ((parentPath: string, name: string) => Promise<BrowseDirectoryResponse>) | undefined;
  /** Sections the host puts first, such as General, whose clients this page does not hold. */
  readonly leadingSections?: readonly SettingsSectionDefinition[] | undefined;
}

export function SettingsPage(props: SettingsPageProps): ReactElement {
  const { harnesses, workerClient, catalogClient, onBrowseDirectory, onCheckDirectory, onCreateDirectory, leadingSections = [] } = props;
  const storeHarnesses = useAgentRosterStore((s) => s.harnesses);
  const resolvedHarnesses = harnesses ?? storeHarnesses;
  const [dirtySections, setDirtySections] = useState<ReadonlySet<string>>(() => new Set<string>());
  const [pendingLeave, setPendingLeave] = useState<(() => void) | null>(null);

  const markDirty = useCallback((id: string, dirty: boolean): void => {
    setDirtySections((prev) => {
      if (prev.has(id) === dirty) return prev;
      const next = new Set(prev);
      if (dirty) next.add(id); else next.delete(id);
      return next;
    });
  }, []);
  const handleRuntimeDirty = useCallback((dirty: boolean): void => { markDirty('runtime', dirty); }, [markDirty]);
  const handleModelsDirty = useCallback((dirty: boolean): void => { markDirty('models', dirty); }, [markDirty]);
  const handleLocalModelsDirty = useCallback((dirty: boolean): void => { markDirty('local-models', dirty); }, [markDirty]);
  const handleStallGuardDirty = useCallback((dirty: boolean): void => { markDirty('stall-guard', dirty); }, [markDirty]);

  const hasUnsaved = dirtySections.size > 0;
  useEffect((): (() => void) => {
    const nav = useNavigationStore.getState();
    if (!hasUnsaved) { nav.setBeforeLeaveGuard(null); return (): void => {}; }
    nav.setBeforeLeaveGuard((proceed: () => void): boolean => { setPendingLeave(() => proceed); return false; });
    const onBeforeUnload = (e: BeforeUnloadEvent): void => { e.preventDefault(); e.returnValue = ''; };
    window.addEventListener('beforeunload', onBeforeUnload);
    return (): void => { useNavigationStore.getState().setBeforeLeaveGuard(null); window.removeEventListener('beforeunload', onBeforeUnload); };
  }, [hasUnsaved]);

  const models: SettingsSectionDefinition = {
    id: 'models',
    title: 'Models',
    render: (): ReactElement => (
      <ModelsCatalogSettings harnesses={resolvedHarnesses} catalogClient={catalogClient} onDirtyChange={handleModelsDirty} />
    ),
  };
  const sections: readonly SettingsSectionDefinition[] = workerClient == null ? [models] : [{
    id: 'runtime',
    title: 'Runtime',
    render: (): ReactElement => (
      <RuntimeSection
        harnesses={resolvedHarnesses} workerClient={workerClient}
        onBrowseDirectory={onBrowseDirectory} onCheckDirectory={onCheckDirectory}
        onCreateDirectory={onCreateDirectory} onDirtyChange={handleRuntimeDirty}
      />
    ),
  }, models, {
    id: 'local-models',
    title: 'Local model server',
    render: (): ReactElement => <LocalModelServerSettings workerClient={workerClient} onDirtyChange={handleLocalModelsDirty} />,
  }, {
    id: 'stall-guard',
    title: 'Stall guard',
    render: (): ReactElement => <GeneralGuardSettings workerClient={workerClient} onDirtyChange={handleStallGuardDirty} />,
  }];

  return (
    <main data-testid="page-settings" className="min-h-0 flex-1 overflow-y-auto text-foreground">
      <PageContainer width="default">
        <PageHeader title="Settings" titleTestId="settings-page-title" />
        <div className="flex flex-col gap-10">
          {[...leadingSections, ...sections].map((section) => (
            <section key={section.id} data-testid={`settings-section-${section.id}`} aria-labelledby={`settings-section-${section.id}-heading`}>
              {section.render()}
            </section>
          ))}
        </div>
      </PageContainer>
      <AlertDialog open={pendingLeave !== null} onOpenChange={(open): void => { if (!open) setPendingLeave(null); }}>
        <AlertDialogContent testId="settings-leave-dialog">
          <AlertDialogHeader>
            <AlertDialogTitle>Leave without saving?</AlertDialogTitle>
            <AlertDialogDescription>You have unsaved changes in Settings. Leave without saving?</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button type="button" variant="secondary" size="sm" testId="settings-leave-stay" onClick={(): void => { setPendingLeave(null); }}>Stay</Button>
            <Button type="button" variant="primary" size="sm" testId="settings-leave-confirm" onClick={(): void => { const go = pendingLeave; setPendingLeave(null); go?.(); }}>Leave</Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </main>
  );
}
