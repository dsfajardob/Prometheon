import type { Dispatch, ReactElement, SetStateAction } from 'react';
import { Badge } from '@prometheon/ui';
import { TriangleAlert } from 'lucide-react';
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
      <h2 className="text-sm font-semibold tracking-tight text-foreground">Skills and tools</h2>

      <div className="space-y-1.5">
        <p className="text-xs font-medium text-foreground">Skills</p>
        {librarySkills.length > 0 ? (
          <div className="flex flex-wrap gap-1.5">
            {librarySkills.map((skill) => {
              const selected = values.tools.library_item_ids.includes(
                skill.id,
              );
              return (
                <button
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
            No skills in the library yet.
          </p>
        )}
      </div>

      <fieldset className="space-y-2.5">
        <legend className="text-xs font-medium text-foreground">
          Permissions
        </legend>
        <div className="flex flex-col gap-2">
          {(
            [
              {
                key: 'read',
                label: 'Read',
                description: 'Read and search files',
                id: 'agent-tool-read',
              },
              {
                key: 'edit',
                label: 'Edit',
                description: 'Create and change files',
                id: 'agent-tool-edit',
              },
              {
                key: 'shell',
                label: 'Shell',
                description: 'Run commands',
                id: 'agent-tool-shell',
              },
              {
                key: 'web',
                label: 'Web',
                description: 'Search and fetch from the web',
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
                  {item.label}
                </span>
                <span className="text-muted-foreground">
                  {item.description}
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
            <TriangleAlert
              className="mt-0.5 h-4 w-4 shrink-0 text-status-warning"
              aria-hidden="true"
            />
            <span>
              With Shell this agent can run any command you can, with your
              permissions. It is not in a sandbox on any CLI: commands can
              read, change or delete files anywhere on this machine, also in
              folders linked as read only.
            </span>
          </div>
        ) : null}
      </fieldset>

      {/* Project Brain */}
      <div className="space-y-1.5">
        <p className="text-xs font-medium text-foreground">Project Brain</p>
        <label
          htmlFor="agent-brain-write"
          className="flex cursor-pointer items-center gap-2.5 text-xs"
        >
          <input
            id="agent-brain-write"
            type="checkbox"
            disabled={submitting}
            checked={values.brainWrite}
            onChange={(event): void => {
              const checked = event.currentTarget.checked;
              setValues((prev) => ({ ...prev, brainWrite: checked }));
            }}
            className="h-3.5 w-3.5 accent-primary"
          />
          <span className="font-medium text-foreground underline decoration-dotted underline-offset-4">
            May write to the Brain
          </span>
          <span className="text-muted-foreground">
            A flow, a project or a session can say otherwise
          </span>
        </label>
      </div>

      {/* MCP servers */}
      <div data-testid="agent-mcp-servers" aria-disabled={!mcpSupported} className={mcpSupported ? 'space-y-1.5' : 'space-y-1.5 opacity-50'}>
        <p className="text-xs font-medium text-foreground">MCP servers</p>
        {!mcpSupported ? (
          <p className="text-xs text-muted-foreground">This CLI does not take MCP servers.</p>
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
            No MCP servers registered yet.
          </p>
        )}
      </div>
    </section>
  );
}
