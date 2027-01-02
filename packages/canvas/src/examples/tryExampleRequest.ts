import { useEffect, useSyncExternalStore } from 'react';

/**
 * "Try an example" is asked for from two places (Home's empty line, the Flows Templates
 * heading) and answered by the one `TryExampleHost` the shell draws, which holds what the
 * dialog needs (the folder picker, the project store, the New session form). The two places
 * only ask; nothing travels through the pages in between.
 */
const hosts = new Set<() => void>();
const watchers = new Set<() => void>();

function changed(): void {
  for (const watch of watchers) watch();
}

/** Opens the dialog, when a host is drawn. */
export function openTryExample(): void {
  for (const open of hosts) open();
}

/** The host answers `openTryExample` with `onOpen` while it is mounted. */
export function useTryExampleHost(onOpen: () => void): void {
  useEffect(() => {
    hosts.add(onOpen);
    changed();
    return (): void => {
      hosts.delete(onOpen);
      changed();
    };
  }, [onOpen]);
}

function subscribe(watch: () => void): () => void {
  watchers.add(watch);
  return (): void => {
    watchers.delete(watch);
  };
}

const hasHost = (): boolean => hosts.size > 0;

/** Whether asking opens anything: the places that ask hide their entry without a host. */
export function useCanTryExample(): boolean {
  return useSyncExternalStore(subscribe, hasHost, hasHost);
}
