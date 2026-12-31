import { useMemo } from 'react';
import type { ReactElement } from 'react';
import type { AgentProfile } from '@prometheon/contracts';
import { useAgentRosterStore } from '@prometheon/domain';
import { IdenticonAvatar, agentAvatarSrc, cn, useAgentAvatarUrls } from '@prometheon/ui';
import { daemonAgentAvatarUrls } from '../../agentAvatarUrls';

export interface AgentFaceProps {
  /** The agent's id when known. It is the seed, so one agent has one face everywhere. */
  readonly agentId?: string | undefined;
  /** The name shown in the tooltip and used for the monogram; the seed when no id is known. */
  readonly name: string;
  /** The profiles to look the picture up in; the roster when left out. */
  readonly agents?: readonly AgentProfile[] | undefined;
  readonly size?: number | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

/** The one seed rule for an agent's face: its id, else its name. */
export function agentFaceSeed(agentId: string | undefined, name: string): string {
  const id = agentId?.trim() ?? '';
  return id.length > 0 ? id : name;
}

/**
 * An agent's face in a session: its own picture when it has one, else the identicon or the
 * monogram the theme's `avatar.model` slot chooses. Same agent, same face: the seed is
 * `agentFaceSeed`, on Home, the Graph, Talk and the card drawer alike.
 */
export function AgentFace(props: AgentFaceProps): ReactElement {
  const { agentId, name, size = 16, className, testId } = props;
  const roster = useAgentRosterStore((state) => state.agents);
  const agents = props.agents ?? roster;
  const given = useAgentAvatarUrls();
  const urls = useMemo(() => given ?? daemonAgentAvatarUrls(), [given]);
  const profile = agentId === undefined ? undefined : agents.find((agent) => agent.id === agentId);
  return (
    <IdenticonAvatar
      seed={agentFaceSeed(agentId, name)}
      name={profile?.name ?? name}
      avatarUrl={agentAvatarSrc(profile, urls)}
      size={size}
      className={cn('shrink-0 rounded-full', className)}
      testId={testId}
    />
  );
}
