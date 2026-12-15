import { useCallback, useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { BrowseDirectoryResponse, CheckDirectoryResponse, HarnessOverview } from '@prometheon/contracts';
import { createWorkerApiClient, useAgentRosterStore, useNavigationStore } from '@prometheon/domain';
import type { WorkerApiClient } from '@prometheon/domain';
import {
  AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter,
  AlertDialogHeader, AlertDialogTitle, Button, PageContainer, PageHeader,
} from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';
import { RuntimeSection } from './RuntimeSection';

export interface SettingsSectionDefinition {
  readonly id: string;
  readonly title: string;
  readonly render: () => ReactElement;
}

export interface SettingsPageProps {
  readonly harnesses?: readonly HarnessOverview[] | undefined;
  readonly workerClient?: WorkerApiClient | undefined;
  readonly onBrowseDirectory?: ((path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>) | undefined;
  readonly onCheckDirectory?: ((path: string) => Promise<CheckDirectoryResponse>) | undefined;
  readonly onCreateDirectory?: ((parentPath: string, name: string) => Promise<BrowseDirectoryResponse>) | undefined;
}

export function SettingsPage(props: SettingsPageProps): ReactElement {
  const { harnesses, workerClient, onBrowseDirectory, onCheckDirectory, onCreateDirectory } = props;
  const storeHarnesses = useAgentRosterStore((s) => s.harnesses);
  const resolvedHarnesses = harnesses ?? storeHarnesses;
  const resolvedWorkerClient = useMemo<WorkerApiClient>(
    () => workerClient ?? createWorkerApiClient(resolveApiBaseUrl()),
    [workerClient],
  );

  const [dirtySections, setDirtySections] = useState<ReadonlySet<string>>(() => new Set<string>());
  const [pendingLeave, setPendingLeave] = useState<(() => void) | null>(null);

  const handleRuntimeDirty = useCallback((dirty: boolean): void => {
    setDirtySections((prev) => {
      if (prev.has('runtime') === dirty) return prev;
      const next = new Set(prev);
      if (dirty) next.add('runtime'); else next.delete('runtime');
      return next;
    });
  }, []);

  const hasUnsaved = dirtySections.size > 0;

  useEffect((): (() => void) => {
    const nav = useNavigationStore.getState();
    if (!hasUnsaved) {
      nav.setBeforeLeaveGuard(null);
      return (): void => {};
    }
    nav.setBeforeLeaveGuard((proceed: () => void): boolean => {
      setPendingLeave(() => proceed);
      return false;
    });
    function onBeforeUnload(event: BeforeUnloadEvent): void {
      event.preventDefault();
      event.returnValue = '';
    }
    window.addEventListener('beforeunload', onBeforeUnload);
    return (): void => {
      useNavigationStore.getState().setBeforeLeaveGuard(null);
      window.removeEventListener('beforeunload', onBeforeUnload);
    };
  }, [hasUnsaved]);

  const sections: readonly SettingsSectionDefinition[] = [
    {
      id: 'runtime',
      title: 'Runtime',
      render: (): ReactElement => (
        <RuntimeSection
          harnesses={resolvedHarnesses}
          workerClient={resolvedWorkerClient}
          onBrowseDirectory={onBrowseDirectory}
          onCheckDirectory={onCheckDirectory}
          onCreateDirectory={onCreateDirectory}
          onDirtyChange={handleRuntimeDirty}
        />
      ),
    },
  ];

  return (
    <main data-testid="page-settings" className="min-h-0 flex-1 overflow-y-auto text-foreground">
      <PageContainer width="default">
        <PageHeader title="Settings" titleTestId="settings-page-title" />
        <div className="flex flex-col gap-10">
          {sections.map((section) => (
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
