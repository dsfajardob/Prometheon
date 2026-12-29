import type { Dispatch, ReactElement, SetStateAction } from 'react';
import { Badge, Icon, part, useI18n } from '@prometheon/ui';
import { joinClassNames } from '../classNames';
import type { AgentFormValues, AgentNamedItem } from './shared';

export interface SkillsAndToolsSectionProps {
  readonly values: AgentFormValues;
  readonly submitting: boolean;
  readonly librarySkills: readonly AgentNamedItem[];
  readonly mcpServers: readonly AgentNamedItem[];
  /** False when the selected CLI does not take MCP servers. */
  readonly mcpSupported?: boolean | undefined;
  readonly setValues: Dispatch<SetStateAction<AgentFormValues>>;
}

export function SkillsAndToolsSection(
  props: SkillsAndToolsSectionProps,
): ReactElement {
  const { values, submitting, librarySkills, mcpServers, mcpSupported = true, setValues } = props;
  const { t } = useI18n();

  function handleToolToggle(
    toolKey: 'read' | 'edit' | 'shell' | 'web',
    checked: boolean,
  ): void {
    setValues((prev) => ({
      ...prev,
      tools: {
        ...prev.tools,
        [toolKey]: checked,
      },
    }));
  }

  return (
    <section className="space-y-4">
      <h2 className="text-sm font-semibold tracking-tight text-foreground">{t('agentDialogs.tools.title')}</h2>

      <div className="space-y-1.5">
        <p className="text-xs font-medium text-foreground">{t('agentDialogs.tools.skills')}</p>
        {librarySkills.length > 0 ? (
          <div className="flex flex-wrap gap-1.5">
            {librarySkills.map((skill) => {
              const selected = values.tools.library_item_ids.includes(
                skill.id,
              );
              return (
                <button
                  {...part('chip', { tone: selected ? 'accent' : 'neutral', state: { selected, disabled: submitting } })}
                  key={skill.id}
                  type="button"
                  disabled={submitting}
                  onClick={(): void => {
                    setValues((prev) => ({
                      ...prev,
                      tools: {
                        ...prev.tools,
                        library_item_ids: selected
                          ? prev.tools.library_item_ids.filter(
                              (id) => id !== skill.id,
                            )
                          : [...prev.tools.library_item_ids, skill.id],
                      },
                    }));
                  }}
                  className={joinClassNames(
                    'cursor-pointer rounded-sm px-2 py-1 text-xs transition-colors',
                    selected
                      ? 'bg-primary/14 text-foreground'
                      : 'bg-secondary text-muted-foreground hover:bg-accent hover:text-foreground',
                  )}
                >
                  {skill.name}
                </button>
              );
            })}
          </div>
        ) : (
          <p className="text-xs text-muted-foreground">
            {t('agentDialogs.tools.noSkills')}
          </p>
        )}
      </div>

      <fieldset className="space-y-2.5">
        <legend className="text-xs font-medium text-foreground">
          {t('agentDialogs.tools.permissions')}
        </legend>
        <div className="flex flex-col gap-2">
          {(
            [
              {
                key: 'read',
                id: 'agent-tool-read',
              },
              {
                key: 'edit',
                id: 'agent-tool-edit',
              },
              {
                key: 'shell',
                id: 'agent-tool-shell',
              },
              {
                key: 'web',
                id: 'agent-tool-web',
              },
            ] as const
          ).map((item) => {
            const checked = values.tools[item.key];
            return (
              <label
                key={item.key}
                htmlFor={item.id}
                className="flex cursor-pointer items-center gap-2.5 text-xs text-foreground"
              >
                <input
                  {...part('checkbox', { state: { checked, disabled: submitting } })}
                  id={item.id}
                  type="checkbox"
                  disabled={submitting}
                  checked={checked}
                  onChange={(event): void => {
                    handleToolToggle(item.key, event.currentTarget.checked);
                  }}
                  className="h-3.5 w-3.5 accent-primary"
                />
                <span className="font-medium text-foreground">
                  {t(`agentDialogs.tools.${item.key}`)}
                </span>
                <span className="text-muted-foreground">
                  {t(`agentDialogs.tools.${item.key}.description`)}
                </span>
              </label>
            );
          })}
        </div>

        {values.tools.shell ? (
          <div
            role="note"
            data-testid="agent-shell-warning"
            className="mt-2 flex items-start gap-2.5 rounded-md bg-status-warning/10 px-3 py-2.5 text-xs leading-relaxed text-status-warning"
          >
            <Icon name="alert-triangle"
              className="mt-0.5 h-4 w-4 shrink-0 text-status-warning"
              aria-hidden="true"
            />
            <span>
              {t('agentDialogs.tools.shellWarning')}
            </span>
          </div>
        ) : null}

      </fieldset>

      {/* MCP servers */}
      <div data-testid="agent-mcp-servers" aria-disabled={!mcpSupported} className={mcpSupported ? 'space-y-1.5' : 'space-y-1.5 opacity-50'}>
        <p className="text-xs font-medium text-foreground">{t('agentDialogs.tools.mcp')}</p>
        {!mcpSupported ? (
          <p className="text-xs text-muted-foreground">{t('agentDialogs.tools.mcpUnsupported')}</p>
        ) : mcpServers.length > 0 ? (
          <div className="flex flex-wrap gap-1.5">
            {mcpServers.map((server) => (
              <Badge key={server.id} tone="neutral">
                {server.name}
              </Badge>
            ))}
          </div>
        ) : (
          <p className="text-xs text-muted-foreground">
            {t('agentDialogs.tools.noMcp')}
          </p>
        )}
      </div>
    </section>
  );
}
