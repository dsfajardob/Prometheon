import { createAssetCatalogApiClient, createWorkerApiClient, versionedAgentAvatarUrl } from '@prometheon/domain';
import type { AgentAvatarUrls } from '@prometheon/ui';
import { resolveApiBaseUrl } from './origin';

/** Where the daemon at `apiBaseUrl` serves agent pictures: stored ones by hash, definition files by agent. */
export function daemonAgentAvatarUrls(apiBaseUrl: string = resolveApiBaseUrl()): AgentAvatarUrls {
  const worker = createWorkerApiClient(apiBaseUrl);
  return {
    picture: createAssetCatalogApiClient(apiBaseUrl).pictureUrl ?? null,
    file: (agentId, updatedAtUtcMs) => versionedAgentAvatarUrl(worker, agentId, updatedAtUtcMs),
  };
}
