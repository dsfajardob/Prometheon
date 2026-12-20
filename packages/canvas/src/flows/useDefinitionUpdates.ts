import { useCallback, useEffect, useState } from 'react';
import type { DefinitionUpdate, DefinitionUpdates } from '@prometheon/contracts';
import type { HarnessConfigApiClient, VersionsApiClient } from '@prometheon/domain';
import { toast } from '@prometheon/ui';

export type DefinitionUpdateKind = 'flow_template' | 'agent';

export interface DefinitionUpdatesOptions {
  /** Lists and restores an agent's kept versions (the way back after installing an agent). */
  readonly versionsClient?: VersionsApiClient | undefined;
  /** Reads the page's list again after an install or a way back. */
  readonly onChanged?: ((kind: DefinitionUpdateKind, id: string) => void | Promise<void>) | undefined;
}

export interface DefinitionUpdatesView {
  /** `null` until read, and when the read failed: offers are optional, so a failure shows nothing. */
  readonly updates: DefinitionUpdates | null;
  readonly install: (kind: DefinitionUpdateKind, offer: DefinitionUpdate, name: string) => Promise<void>;
}

/** The badge's title and accessible name. */
export function definitionUpdateLabel(offer: DefinitionUpdate): string {
  return `Version ${String(offer.available_version)} is available (you have ${String(offer.installed_version)})`;
}

function messageOf(err: unknown, fallback: string): string {
  return err instanceof Error && err.message.trim().length > 0 ? err.message : fallback;
}

/**
 * Reads `GET /api/definition-updates` once when the page mounts and once more after an install or a
 * way back succeeded; never without a daemon client. Installing shows a toast whose action brings the
 * user's copy back (the revision just below the newest).
 */
export function useDefinitionUpdates(
  client: HarnessConfigApiClient | undefined,
  options: DefinitionUpdatesOptions = {},
): DefinitionUpdatesView {
  const { versionsClient, onChanged } = options;
  const [updates, setUpdates] = useState<DefinitionUpdates | null>(null);

  const refresh = useCallback(async (): Promise<void> => {
    const pending = client?.getDefinitionUpdates?.();
    if (pending === undefined) return;
    try {
      setUpdates(await pending);
    } catch {
      setUpdates(null);
    }
  }, [client]);

  useEffect(() => {
    let cancelled = false;
    client?.getDefinitionUpdates?.().then(
      (read): void => { if (!cancelled) setUpdates(read); },
      (): void => { if (!cancelled) setUpdates(null); },
    );
    return (): void => { cancelled = true; };
  }, [client]);

  const afterChange = async (kind: DefinitionUpdateKind, id: string): Promise<void> => {
    try {
      await onChanged?.(kind, id);
    } catch {
      // The list keeps what it showed; the offers below are still read again.
    }
    await refresh();
  };

  const bringBack = async (kind: DefinitionUpdateKind, id: string, name: string): Promise<void> => {
    try {
      const versions = kind === 'agent' ? await versionsClient?.listVersions('agent', id) : await client?.listFlowTemplateVersions?.(id);
      const yourCopy = versions?.[1];
      if (yourCopy === undefined) {
        toast(`There is no earlier copy of ${name} to bring back.`);
        return;
      }
      if (kind === 'agent') await versionsClient?.restoreVersion('agent', id, yourCopy.revision);
      else await client?.restoreFlowTemplateVersion?.(id, yourCopy.revision);
    } catch (err: unknown) {
      toast.error(messageOf(err, `Your copy of ${name} could not be brought back.`));
      return;
    }
    await afterChange(kind, id);
    toast.success(`Your copy of ${name} is back`);
  };

  const install = async (kind: DefinitionUpdateKind, offer: DefinitionUpdate, name: string): Promise<void> => {
    try {
      const pending = kind === 'agent' ? client?.installAgentUpdate?.(offer.id) : client?.installFlowTemplateUpdate?.(offer.id);
      if (pending === undefined) return;
      await pending;
    } catch (err: unknown) {
      toast.error(messageOf(err, `Version ${String(offer.available_version)} of ${name} could not be installed.`));
      return;
    }
    await afterChange(kind, offer.id);
    toast.success(`Version ${String(offer.available_version)} of ${name} installed`, {
      durationMs: 10_000,
      action: { label: 'Bring back my copy', onClick: (): void => { void bringBack(kind, offer.id, name); } },
    });
  };

  return { updates, install };
}
