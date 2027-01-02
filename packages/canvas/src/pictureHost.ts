import type { ProjectId } from '@prometheon/contracts';
import { createAssetCatalogApiClient } from '@prometheon/domain';
import type { AssetCatalogApiClient } from '@prometheon/domain';
import type { AttachmentHost } from '@prometheon/ui';
import { resolveApiBaseUrl } from './origin';

/** Pasted and picked pictures of one project go to its workspace CAS; null without a project. */
export function projectPictureHost(
  projectId: ProjectId | null | undefined,
  client: AssetCatalogApiClient = createAssetCatalogApiClient(resolveApiBaseUrl()),
): AttachmentHost | null {
  const { uploadProjectPicture, pictureUrl } = client;
  if (projectId == null || uploadProjectPicture === undefined || pictureUrl === undefined) return null;
  return {
    upload: async (file) => {
      const stored = await uploadProjectPicture(projectId, file);
      return { hash: stored.hash, name: stored.filename };
    },
    url: pictureUrl,
  };
}
