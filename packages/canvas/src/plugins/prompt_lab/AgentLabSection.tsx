import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { PluginSurfaceProps, PromptTarget } from '@prometheon/contracts';
import { Button, Dialog, DialogContent, SectionHeading, useI18n } from '@prometheon/ui';
import { PromptHistoryPanel } from './PromptHistoryPanel';
import { PromptLabPage } from './PromptLabPage';
import type { PromptLabClient } from './PromptLabPage';

export interface AgentLabSectionProps extends PluginSurfaceProps {
  readonly client: PromptLabClient;
}

/**
 * The Prompt Lab in the agent editor (`agent_section`): the agent's last three prompt versions
 * and Open in Prompt Lab with this agent chosen. Mounted by the slot only while the plugin is on.
 */
export function AgentLabSection(props: AgentLabSectionProps): ReactElement | null {
  const { client, scope } = props;
  const agentId = scope.kind === 'agent' ? scope.agentId : null;
  const [open, setOpen] = useState(false);
  const [reloadKey, setReloadKey] = useState(0);
  const { t } = useI18n();
  const targets = useMemo<readonly PromptTarget[]>(() => (agentId === null ? [] : [
    { kind: 'agent_system_prompt', agent_id: agentId }, { kind: 'agent_main_prompt', agent_id: agentId },
  ]), [agentId]);
  if (agentId === null) return null;
  return (
    <section className="space-y-2" data-testid="agent-lab-section">
      <SectionHeading title={t('promptLab.title')} hint={t('promptLab.agentSectionHint')}
        actions={<Button variant="secondary" size="sm" testId="agent-lab-open" onClick={(): void => { setOpen(true); }}>{t('promptLab.openIn')}</Button>} />
      <PromptHistoryPanel client={client} targets={targets} limit={3} reloadKey={reloadKey} testId="agent-lab-history" />
      <Dialog open={open} onOpenChange={(next): void => { setOpen(next); if (!next) setReloadKey((k) => k + 1); }}>
        <DialogContent ariaLabel={t('promptLab.title')} className="max-w-4xl" testId="agent-lab-dialog">
          {open ? <PromptLabPage {...props} agentId={agentId} /> : null}
        </DialogContent>
      </Dialog>
    </section>
  );
}
