import { createContext, useContext } from 'react';
import type { Context } from 'react';
import type { AgentProfile } from '@prometheon/contracts';

/** Where an agent's own picture is served: a stored picture by its hash, a picture file beside an agent's definition. */
export interface AgentAvatarUrls {
  readonly picture: ((hash: string) => string) | null;
  readonly file: (agentId: AgentProfile['id'], updatedAtUtcMs: number) => string;
}

export type AgentAvatarSource = Pick<AgentProfile, 'id' | 'avatar_cas_hash' | 'ui_meta' | 'updated_at_utc_ms'>;

/**
 * The one answer to "which picture is this agent's": a project agent's uploaded picture
 * (`avatar_cas_hash`), else the file beside its definition (`ui_meta.avatar_file`). `undefined`:
 * it has none, so the identicon is drawn.
 */
export function agentAvatarSrc(agent: AgentAvatarSource | undefined, urls: AgentAvatarUrls): string | undefined {
  if (agent === undefined) return undefined;
  const hash = agent.avatar_cas_hash?.trim() ?? '';
  if (hash.length > 0 && urls.picture !== null) return urls.picture(hash);
  const file = agent.ui_meta?.avatar_file?.trim() ?? '';
  return file.length > 0 ? urls.file(agent.id, agent.updated_at_utc_ms) : undefined;
}

/** Given by canvas: where agent pictures are served, for cards drawn in packages that reach no daemon client. */
export const AgentAvatarUrlsContext: Context<AgentAvatarUrls | null> = createContext<AgentAvatarUrls | null>(null);

export function useAgentAvatarUrls(): AgentAvatarUrls | null {
  return useContext(AgentAvatarUrlsContext);
}
