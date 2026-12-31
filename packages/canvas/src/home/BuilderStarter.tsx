import { useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import type { ProjectId } from '@prometheon/contracts';
import { createBuilderApiClient, useBuilderStore, useNavigationStore } from '@prometheon/domain';
import type { BuilderApiClient } from '@prometheon/domain';
import { Button, Icon, part, useI18n } from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';
import { leaveNewSessionDraft } from '../session/newSession/newSessionDraft';
import { buildInputClassName } from '../workspace/shared';

export interface BuilderStarterProps {
  /** The project a chat started here belongs to; none when `null`. */
  readonly activeProjectId: ProjectId | null;
  /** Starts the chat; without one it is made for the daemon's address. */
  readonly builderClient?: BuilderApiClient | undefined;
  /** Opens the Builder once the chat started; without it the app's navigation does. */
  readonly onOpenBuilder?: (() => void) | undefined;
  /** Opens the New session form, which takes what was typed as its brief; without it Start designs a team. */
  readonly onOpenNewSession?: (() => void) | undefined;
}

/**
 * One line with two intents: Enter or Start opens the New session form with what was typed as its
 * brief; "Design a team instead" starts a Builder chat with it, then opens the Builder.
 */
export function BuilderStarter(props: BuilderStarterProps): ReactElement {
  const { activeProjectId, builderClient, onOpenBuilder, onOpenNewSession } = props;
  const { t } = useI18n();
  const [builderPrompt, setBuilderPrompt] = useState<string>('');
  const [launchingBuilder, setLaunchingBuilder] = useState<boolean>(false);
  // Why the Builder refused the chat, in its words; the person stays here to act on it.
  const [refusal, setRefusal] = useState<string | null>(null);
  const blank = builderPrompt.trim().length === 0;

  function handleStarterSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    const trimmed = builderPrompt.trim();
    if (trimmed.length === 0 || launchingBuilder) return;
    if (onOpenNewSession === undefined) {
      void designTeam();
      return;
    }
    leaveNewSessionDraft(trimmed);
    onOpenNewSession();
  }

  async function designTeam(): Promise<void> {
    const trimmed = builderPrompt.trim();
    if (trimmed.length === 0 || launchingBuilder) return;
    setLaunchingBuilder(true);
    setRefusal(null);
    try {
      const client = builderClient ?? createBuilderApiClient(resolveApiBaseUrl());
      const store = useBuilderStore.getState();
      const created = await store.startChat(client, {
        title: trimmed.slice(0, 48),
        ...(activeProjectId !== null ? { project_id: activeProjectId } : {}),
        initial_message: trimmed,
      });
      const refused = created === null ? useBuilderStore.getState().error : null;
      if (refused !== null) {
        setRefusal(refused);
        return;
      }
      if (created !== null) {
        await store.sendChatMessage(
          client,
          created.id,
          trimmed,
          activeProjectId !== null ? { projectId: activeProjectId } : undefined,
        );
      }
      setBuilderPrompt('');
      if (onOpenBuilder !== undefined) onOpenBuilder();
      else useNavigationStore.getState().setActivePage('builder');
    } finally {
      setLaunchingBuilder(false);
    }
  }

  return (
    <section
      {...part('card')}
      data-testid="home-builder-starter"
      aria-label={t('home.builder.label')}
      className="rounded-lg border border-border bg-card p-3.5 shadow-card"
    >
      <form onSubmit={handleStarterSubmit} className="flex flex-wrap items-center gap-2">
        <Icon name="sparkles" className="size-4 shrink-0 text-primary" aria-hidden="true" />
        <input
          {...part('field')}
          type="text"
          data-testid="home-builder-prompt-input"
          aria-label={t('home.builder.prompt')}
          value={builderPrompt}
          disabled={launchingBuilder}
          onChange={(e): void => { setBuilderPrompt(e.currentTarget.value); setRefusal(null); }}
          placeholder={t('home.builder.placeholder')}
          className={buildInputClassName(false, 'min-w-[240px] flex-1')}
        />
        <Button
          type="submit"
          variant="secondary"
          size="md"
          disabled={launchingBuilder || blank}
          testId="home-builder-prompt-submit"
        >
          <span>{t('home.builder.start')}</span>
        </Button>
        <Button
          variant="ghost"
          size="md"
          disabled={launchingBuilder || blank}
          testId="home-builder-design-team"
          onClick={(): void => { void designTeam(); }}
        >
          <span>{t(launchingBuilder ? 'home.builder.opening' : 'home.builder.designTeam')}</span>
        </Button>
      </form>
      {refusal !== null ? (
        <p role="alert" data-testid="home-builder-refusal" className="mt-2 pl-6 text-xs text-status-error">{refusal}</p>
      ) : null}
    </section>
  );
}
