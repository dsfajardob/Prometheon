import { useCallback, useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { HarnessCommandReport, HarnessId, HarnessOverview, PluginRegistry } from '@prometheon/contracts';
import type { HarnessConfigApiClient } from '@prometheon/domain';
import { Button, ErrorBanner, PageContainer, PageHeader, Skeleton } from '@prometheon/ui';
import { ArrowLeft } from 'lucide-react';
import { HarnessScreenShell, extractDaemonError } from './HarnessScreenShell';

export interface HarnessesPageProps {
  readonly harnessId: HarnessId;
  readonly harnesses?: readonly HarnessOverview[] | undefined;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly registry: PluginRegistry;
  readonly onBack: () => void;
}

export function HarnessesPage(props: HarnessesPageProps): ReactElement {
  const { harnessId, harnesses, harnessClient, registry, onBack } = props;
  const [loaded, setLoaded] = useState<{
    readonly client: HarnessConfigApiClient;
    readonly overviews: readonly HarnessOverview[];
    readonly error: string | null;
  } | null>(null);

  useEffect(() => {
    if (harnesses !== undefined || harnessClient === undefined) return undefined;
    let cancelled = false;
    void harnessClient
      .listHarnesses()
      .then((overviews) => { if (!cancelled) setLoaded({ client: harnessClient, overviews, error: null }); })
      .catch((err: unknown) => {
        if (!cancelled) setLoaded({ client: harnessClient, overviews: [], error: extractDaemonError(err) });
      });
    return (): void => { cancelled = true; };
  }, [harnesses, harnessClient]);

  const current = harnessClient !== undefined && loaded?.client === harnessClient ? loaded : null;
  const effectiveOverviews = harnesses ?? current?.overviews ?? null;
  const overview = effectiveOverviews?.find((o) => o.descriptor.harness_id === harnessId) ?? null;

  const runCommand = useCallback(
    (command: string): Promise<HarnessCommandReport> =>
      harnessClient !== undefined
        ? harnessClient.runHarnessCommand(harnessId, { command })
        : Promise.reject(new Error('Harness command execution requires a running daemon.')),
    [harnessClient, harnessId],
  );

  if (overview !== null) {
    return (
      <HarnessScreenShell
        key={overview.descriptor.harness_id}
        overview={overview}
        plugin={registry.getHarnessScreen(overview.descriptor.harness_class)}
        runCommand={runCommand}
        onBack={onBack}
      />
    );
  }

  return (
    <main data-testid="harnesses-page-fallback" className="prometheon-sidebar-scroll flex-1 overflow-y-auto text-foreground">
      <PageContainer>
        <PageHeader
          title="Harness"
          eyebrow={
            <Button variant="ghost" size="sm" onClick={onBack} testId="harness-back-to-agents" className="-ml-2.5">
              <ArrowLeft aria-hidden="true" />
              <span>Back to Agents</span>
            </Button>
          }
        />
        {harnesses === undefined && harnessClient !== undefined && current === null ? (
          <div data-testid="harness-screen-loading" className="space-y-3">
            <Skeleton className="h-5 w-48" />
            <Skeleton className="h-16 w-full" />
          </div>
        ) : current?.error !== null && current?.error !== undefined ? (
          <ErrorBanner title="Failed to load harness" messages={[current.error]} testId="harness-load-error" />
        ) : (
          <p data-testid="harness-not-found" className="text-[13px] text-muted-foreground">
            {harnessClient === undefined ? 'Harness details require a running daemon.' : `Harness "${harnessId}" was not found.`}
          </p>
        )}
      </PageContainer>
    </main>
  );
}
