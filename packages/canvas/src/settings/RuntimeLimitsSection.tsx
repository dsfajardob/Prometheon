import { useCallback, useContext, useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type { SettingsSectionProps } from '@prometheon/contracts';
import { createPlatformApiClient, useAgentRosterStore, useAppSettingsStore } from '@prometheon/domain';
import type { PlatformApiClient, WorkerApiClient } from '@prometheon/domain';
import { resolveApiBaseUrl } from '../origin';
import { PlatformServicesPanel } from '../platform/PlatformServicesPanel';
import { SettingsGeneralPanel } from '../pages/SettingsGeneralPanel';
import { GeneralGuardSettings } from './GeneralGuardSettings';
import { LocalModelServerSettings } from './LocalModelServerSettings';
import { ModelsCatalogSettings } from './ModelsCatalogSettings';
import { SettingsClientsContext } from './settingsClientsContext';

/** One older panel, kept whole; the search focuses it by its entry id. */
function PanelSlot(props: { readonly id: string; readonly focused: boolean; readonly children: ReactNode }): ReactElement {
  const { id, focused, children } = props;
  const ref = useRef<HTMLElement>(null);
  useEffect((): (() => void) | undefined => {
    const slot = ref.current;
    if (!focused || slot === null) return undefined;
    const take = (): void => { slot.scrollIntoView?.({ block: 'start' }); slot.focus({ preventScroll: true }); };
    take();
    // A panel that finishes loading later focuses its own first field; keep the found row until the person acts.
    const keep = (event: FocusEvent): void => { if (event.target instanceof Node && !slot.contains(event.target)) take(); };
    const release = (): void => {
      document.removeEventListener('focusin', keep);
      document.removeEventListener('pointerdown', release, true);
      document.removeEventListener('keydown', release, true);
    };
    document.addEventListener('focusin', keep);
    document.addEventListener('pointerdown', release, true);
    document.addEventListener('keydown', release, true);
    return release;
  }, [focused]);
  return (
    <section ref={ref} tabIndex={-1} data-testid={`settings-section-${id}`} aria-labelledby={`settings-section-${id}-heading`} className="rounded-md outline-none focus-visible:ring-2 focus-visible:ring-ring">
      {children}
    </section>
  );
}

/** Runtime and limits: the panels of the older Settings screen, unchanged, each with its own Save. */
export default function RuntimeLimitsSection(props: SettingsSectionProps): ReactElement {
  const { onDirtyChange, focusedEntryId } = props;
  const { harnesses, workerClient: rawWorkerClient, catalogClient, spec003Client } = useContext(SettingsClientsContext);
  // The older panels save through the client directly; reload the settings store after each save so
  // every screen reads the saved values and the store's next patch compares against them.
  const workerClient = useMemo((): WorkerApiClient | null => {
    if (rawWorkerClient == null) return null;
    return {
      ...rawWorkerClient,
      patchSettings: async (patch) => {
        const saved = await rawWorkerClient.patchSettings(patch);
        // load also re-reads every project it holds.
        await useAppSettingsStore.getState().load(rawWorkerClient).catch((): void => undefined);
        return saved;
      },
    };
  }, [rawWorkerClient]);
  const platformClient = useMemo((): PlatformApiClient | null => (rawWorkerClient == null ? null : createPlatformApiClient(resolveApiBaseUrl())), [rawWorkerClient]);
  const getDataFolder = useMemo(() => (rawWorkerClient == null ? undefined : async (): Promise<string> => (await rawWorkerClient.getSettingsStorage()).data_dir), [rawWorkerClient]);
  const storeHarnesses = useAgentRosterStore((s) => s.harnesses);
  const resolvedHarnesses = harnesses ?? storeHarnesses;
  const [dirtyPanels, setDirtyPanels] = useState<ReadonlySet<string>>(() => new Set<string>());

  const markDirty = useCallback((id: string, dirty: boolean): void => {
    setDirtyPanels((prev) => {
      if (prev.has(id) === dirty) return prev;
      const next = new Set(prev);
      if (dirty) next.add(id); else next.delete(id);
      return next;
    });
  }, []);
  const onModelsDirty = useCallback((dirty: boolean): void => { markDirty('models', dirty); }, [markDirty]);
  const onLocalModelsDirty = useCallback((dirty: boolean): void => { markDirty('local-models', dirty); }, [markDirty]);
  const onStallGuardDirty = useCallback((dirty: boolean): void => { markDirty('stall-guard', dirty); }, [markDirty]);

  const anyDirty = dirtyPanels.size > 0;
  useEffect((): void => { onDirtyChange(anyDirty); }, [anyDirty, onDirtyChange]);

  return (
    <div className="flex flex-col gap-10">
      {spec003Client !== undefined ? (
        <PanelSlot id="general" focused={focusedEntryId === 'general' || focusedEntryId === 'kept-rounds'}><SettingsGeneralPanel client={spec003Client} harnesses={resolvedHarnesses} settingsClient={workerClient ?? undefined} /></PanelSlot>
      ) : null}
      <PanelSlot id="models" focused={focusedEntryId === 'models'}>
        <ModelsCatalogSettings harnesses={resolvedHarnesses} catalogClient={catalogClient} onDirtyChange={onModelsDirty} />
      </PanelSlot>
      {workerClient != null ? (
        <>
          <PanelSlot id="local-models" focused={focusedEntryId === 'local-models'}>
            <LocalModelServerSettings workerClient={workerClient} onDirtyChange={onLocalModelsDirty} />
          </PanelSlot>
          <PanelSlot id="stall-guard" focused={focusedEntryId === 'stall-guard'}>
            <GeneralGuardSettings workerClient={workerClient} onDirtyChange={onStallGuardDirty} />
          </PanelSlot>
          {platformClient !== null ? (
            <PanelSlot id="platform" focused={focusedEntryId === 'platform'}>
              <PlatformServicesPanel client={platformClient} getDataFolder={getDataFolder} />
            </PanelSlot>
          ) : null}
        </>
      ) : null}
    </div>
  );
}
