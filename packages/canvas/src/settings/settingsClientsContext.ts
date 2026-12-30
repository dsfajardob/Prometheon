import { createContext } from 'react';
import type { Context } from 'react';
import type { BrowseDirectoryResponse, CheckDirectoryResponse, HarnessOverview } from '@prometheon/contracts';
import type { CreateFolderOptions } from '@prometheon/ui';
import type {
  CatalogApiClient,
  EnvironmentApiClient,
  HarnessConfigApiClient,
  PlansApiClient,
  RetentionApiClient,
  SettingsApiClient,
  Spec002ApiClient,
  Spec003ApiClient,
  StorageApiClient,
  WorkerApiClient,
} from '@prometheon/domain';

/** The clients and folder callbacks the host holds; sections read them from `SettingsClientsContext`. */
export interface SettingsClients {
  readonly harnesses?: readonly HarnessOverview[] | undefined;
  /** The daemon's worker client. Without one only sections that need none are listed and nothing is fetched. */
  readonly workerClient?: WorkerApiClient | null | undefined;
  readonly storageClient?: StorageApiClient | null | undefined;
  readonly catalogClient?: CatalogApiClient | null | undefined;
  /** Re-detects the installed CLIs; without one nothing offers to check again. */
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  /** What each CLI declares about the run environment; with a worker client and none given, the daemon's. */
  readonly environmentClient?: Pick<EnvironmentApiClient, 'getHarnessFacts'> | undefined;
  readonly spec003Client?: Pick<Spec003ApiClient, 'getGeneralSettings' | 'updateGeneralSettings'> | undefined;
  /** Opens a project from the Projects section; without one its rows only list the projects. */
  readonly spec002Client?: Spec002ApiClient | undefined;
  /** Reads and saves who answers a session's chat (Orchestrator); without one that section only shows. */
  readonly settingsApiClient?: SettingsApiClient | undefined;
  /** Plan prices, plan worth, model prices; with a worker client and none given, the daemon's. */
  readonly plansClient?: PlansApiClient | undefined;
  /** Recently Deleted and the blob cleanup; with a storage client and none given, the daemon's. */
  readonly retentionClient?: RetentionApiClient | undefined;
  readonly onBrowseDirectory?: ((path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>) | undefined;
  readonly onCheckDirectory?: ((path: string) => Promise<CheckDirectoryResponse>) | undefined;
  readonly onCreateDirectory?: ((parentPath: string, name: string, options?: CreateFolderOptions) => Promise<BrowseDirectoryResponse>) | undefined;
}

export const SettingsClientsContext: Context<SettingsClients> = createContext<SettingsClients>({});
