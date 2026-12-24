import type { Dispatch, ReactElement, SetStateAction } from 'react';
import type { AgentId, AgentKind } from '@prometheon/contracts';
import { FieldErrorText } from '@prometheon/ui';
import {
  AGENT_CATEGORIES_META,
  getAgentCategoryMeta,
} from '../agentHelpers';
import { joinClassNames } from '../classNames';
import { AvatarField } from './AvatarField';
import { withAgentKind } from './helpers';
import { INPUT_BASE_CLASS } from './shared';
import type { AgentFormValues } from './shared';

const AGENT_KINDS: readonly { readonly kind: AgentKind; readonly label: string; readonly testId: string; readonly clears: readonly string[] }[] = [
  { kind: 'cli_harness', label: 'CLI agent', testId: 'agent-kind-cli-harness', clears: ['runtime.source_path'] },
  { kind: 'custom_program', label: 'Custom program', testId: 'agent-kind-custom-program', clears: ['runtime.provider', 'runtime.model', 'runtime.effort'] },
  { kind: 'asset_worker', label: 'Asset worker', testId: 'agent-kind-asset-worker', clears: ['runtime.source_path'] },
];

export interface IdentitySectionProps {
  readonly agentId: AgentId | null;
  readonly avatarUrl: string | null;
  readonly values: AgentFormValues;
  readonly submitting: boolean;
  readonly uploadingAvatar: boolean;
  readonly avatarError: string | undefined;
  readonly nameError: string | undefined;
  readonly roleError: string | undefined;
  /** A saved agent keeps its kind: the three are shown, none can be chosen. */
  readonly kindFixed: boolean;
  /** The project's own folder for assets, proposed to a new asset worker. */
  readonly projectAssetSubdir?: string | undefined;
  readonly onUploadAvatarFile: (file: File) => void;
  readonly onRemoveAvatar: () => void;
  readonly setValues: Dispatch<SetStateAction<AgentFormValues>>;
  readonly clearLocalErrors: (fields: readonly string[]) => void;
}

export function IdentitySection(props: IdentitySectionProps): ReactElement {
  const {
    agentId,
    avatarUrl,
    values,
    submitting,
    uploadingAvatar,
    avatarError,
    nameError,
    roleError,
    kindFixed,
    projectAssetSubdir,
    onUploadAvatarFile,
    onRemoveAvatar,
    setValues,
    clearLocalErrors,
  } = props;

  const selectedCategoryMeta = getAgentCategoryMeta(values.category);

  return (
    <section className="space-y-4">
      <h2 className="text-sm font-semibold tracking-tight text-foreground">Identity</h2>

      <div className="flex flex-col gap-5 sm:flex-row sm:items-start">
        <div className="shrink-0">
          <AvatarField
            agentId={agentId}
            agentName={values.name}
            avatarFile={values.avatarFile}
            avatarUrl={avatarUrl}
            iconGlyph={values.iconGlyph}
            iconColor={values.iconColor}
            submitting={submitting}
            uploadingAvatar={uploadingAvatar}
            avatarError={avatarError}
            onUploadFile={onUploadAvatarFile}
            onRemoveAvatar={onRemoveAvatar}
            onChangeIconGlyph={(glyph): void => {
              setValues((prev) => ({ ...prev, iconGlyph: glyph }));
            }}
            onChangeIconColor={(colorId): void => {
              setValues((prev) => ({ ...prev, iconColor: colorId }));
            }}
          />
        </div>

        {/* Name, Role, Kind, Category */}
        <div className="min-w-0 flex-1 space-y-4">
          <div className="flex flex-col gap-1">
            <label
              htmlFor="agent-name"
              className="flex items-center gap-1 text-xs font-medium text-foreground"
            >
              <span>Name</span>
              <span aria-hidden="true" className="text-destructive">
                *
              </span>
            </label>
            <input
              id="agent-name"
              name="name"
              type="text"
              required
              disabled={submitting}
              value={values.name}
              placeholder="Agent name"
              aria-invalid={nameError !== undefined}
              {...(nameError !== undefined
                ? { 'aria-describedby': 'agent-name-error' }
                : { 'aria-describedby': 'agent-name-hint' })}
              onChange={(event): void => {
                const nextName = event.currentTarget.value;
                setValues((prev) => ({ ...prev, name: nextName }));
                clearLocalErrors(['name']);
              }}
              className={joinClassNames(
                INPUT_BASE_CLASS,
                nameError !== undefined
                  ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                  : 'border-input hover:border-border-strong',
              )}
            />
            <p
              id="agent-name-hint"
              className="text-[11px] leading-4 text-muted-foreground"
            >
              Unique in the library. Other agents address this agent by this
              name.
            </p>
            <FieldErrorText id="agent-name-error" message={nameError} />
          </div>

          <div className="flex flex-col gap-1">
            <label
              htmlFor="agent-role"
              className="flex items-center gap-1 text-xs font-medium text-foreground"
            >
              <span>Role description</span>
              <span aria-hidden="true" className="text-destructive">
                *
              </span>
            </label>
            <input
              id="agent-role"
              name="role"
              type="text"
              required
              disabled={submitting}
              value={values.role}
              placeholder="Describe this agent's role"
              aria-invalid={roleError !== undefined}
              {...(roleError !== undefined
                ? { 'aria-describedby': 'agent-role-error' }
                : {})}
              onChange={(event): void => {
                const nextRole = event.currentTarget.value;
                setValues((prev) => ({ ...prev, role: nextRole }));
                clearLocalErrors(['role']);
              }}
              className={joinClassNames(
                INPUT_BASE_CLASS,
                roleError !== undefined
                  ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                  : 'border-input hover:border-border-strong',
              )}
            />
            <p className="text-[11px] leading-4 text-muted-foreground">
              Shown on the node and in the team roster given to other agents.
            </p>
            <FieldErrorText id="agent-role-error" message={roleError} />
          </div>

          <div className="flex flex-col gap-1.5">
            <span id="agent-kind-label" className="text-xs font-medium text-foreground">
              Agent kind
            </span>
            <div role="radiogroup" aria-labelledby="agent-kind-label" className="inline-flex w-fit gap-0.5 rounded-md bg-muted p-0.5">
              {AGENT_KINDS.map((entry) => {
                const active = values.agentKind === entry.kind;
                return (
                  <button
                    key={entry.kind}
                    type="button"
                    role="radio"
                    aria-checked={active}
                    data-testid={entry.testId}
                    disabled={submitting || kindFixed}
                    onClick={(): void => {
                      setValues((prev) => withAgentKind(prev, entry.kind, projectAssetSubdir));
                      clearLocalErrors(entry.clears);
                    }}
                    className={joinClassNames(
                      'h-7 rounded-sm px-3 text-xs font-medium transition-colors',
                      active ? 'bg-card text-foreground shadow-card' : 'text-muted-foreground',
                      kindFixed ? 'cursor-default' : 'cursor-pointer',
                      !active && !kindFixed ? 'hover:text-foreground' : '',
                    )}
                  >
                    {entry.label}
                  </button>
                );
              })}
            </div>
            {kindFixed ? (
              <p data-testid="agent-kind-fixed-hint" className="text-[11px] leading-4 text-muted-foreground">
                Fixed once the agent is saved. Make a new agent to get another kind.
              </p>
            ) : null}
          </div>

          {/* Category Pill Bar */}
          <div className="flex flex-col gap-2">
            <span className="text-xs font-medium text-foreground">
              Category
            </span>
            <div className="flex flex-wrap gap-1.5">
              {AGENT_CATEGORIES_META.map((meta) => {
                const isActive = values.category === meta.id;
                return (
                  <button
                    key={meta.id}
                    type="button"
                    disabled={submitting}
                    data-testid={`agent-category-pill-${meta.id}`}
                    aria-pressed={isActive}
                    onClick={(): void => {
                      setValues((prev) => ({ ...prev, category: meta.id }));
                    }}
                    className={joinClassNames(
                      'inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md px-2.5 text-xs font-medium transition-colors',
                      isActive
                        ? 'bg-primary/14 text-foreground'
                        : 'bg-secondary text-muted-foreground hover:bg-accent hover:text-foreground',
                    )}
                  >
                    <span>{meta.label}</span>
                  </button>
                );
              })}
            </div>
            <div className="space-y-0.5 text-[11px] leading-4 text-muted-foreground">
              <p>{selectedCategoryMeta.description}</p>
              <p>Groups the agent in the library and the flow editor palette.</p>
            </div>
          </div>
        </div>
      </div>
    </section>
  );
}
