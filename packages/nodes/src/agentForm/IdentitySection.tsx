import type { Dispatch, ReactElement, SetStateAction } from 'react';
import type { AgentId } from '@prometheon/contracts';
import { Button, FieldErrorText } from '@prometheon/ui';
import {
  AGENT_CATEGORIES_META,
  AGENT_ICON_COLORS,
  AGENT_ICON_GLYPHS,
  getAgentCategoryMeta,
} from '../agentHelpers';
import { joinClassNames } from '../classNames';
import { AvatarField } from './AvatarField';
import { INPUT_BASE_CLASS } from './shared';
import type { AgentFormValues } from './shared';

export interface IdentitySectionProps {
  readonly agentId: AgentId | null;
  readonly avatarUrl: string | null;
  readonly values: AgentFormValues;
  readonly submitting: boolean;
  readonly uploadingAvatar: boolean;
  readonly isPicturePickerOpen: boolean;
  readonly avatarError: string | undefined;
  readonly nameError: string | undefined;
  readonly roleError: string | undefined;
  readonly onUploadAvatarFile: (file: File) => void;
  readonly onRemoveAvatar: () => void;
  readonly setValues: Dispatch<SetStateAction<AgentFormValues>>;
  readonly setIsPicturePickerOpen: Dispatch<SetStateAction<boolean>>;
  readonly clearLocalErrors: (fields: readonly string[]) => void;
}

export function IdentitySection(props: IdentitySectionProps): ReactElement {
  const {
    agentId,
    avatarUrl,
    values,
    submitting,
    uploadingAvatar,
    isPicturePickerOpen,
    avatarError,
    nameError,
    roleError,
    onUploadAvatarFile,
    onRemoveAvatar,
    setValues,
    setIsPicturePickerOpen,
    clearLocalErrors,
  } = props;

  const selectedCategoryMeta = getAgentCategoryMeta(values.category);

  return (
    <section className="space-y-4">
      <h2 className="text-sm font-semibold tracking-tight text-foreground">Identity</h2>

      <div className="flex flex-col gap-5 sm:flex-row sm:items-start">
        {/* Square Icon Preview + Choose picture */}
        <div className="flex shrink-0 flex-col items-center gap-2">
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
          />

          <Button
            type="button"
            variant="secondary"
            size="sm"
            testId="agent-choose-picture-btn"
            onClick={(): void => {
              setIsPicturePickerOpen((prev) => !prev);
            }}
          >
            Choose picture
          </Button>

          {isPicturePickerOpen ? (
            <div
              data-testid="agent-picture-picker"
              className="w-52 space-y-2.5 rounded-lg border border-border bg-popover p-3 text-popover-foreground shadow-pop"
            >
              <div className="flex items-center justify-between">
                <span className="text-xs font-medium text-popover-foreground">
                  Icon
                </span>
                <button
                  type="button"
                  data-testid="agent-picture-picker-close"
                  onClick={(): void => {
                    setIsPicturePickerOpen(false);
                  }}
                  className="text-xs text-muted-foreground transition-colors hover:text-foreground"
                >
                  Close
                </button>
              </div>
              <div>
                <p className="mb-1.5 text-[11px] text-muted-foreground">
                  Glyph
                </p>
                <div className="grid grid-cols-4 gap-1">
                  {AGENT_ICON_GLYPHS.map((glyph) => (
                    <button
                      key={glyph}
                      type="button"
                      data-testid={`agent-glyph-${glyph}`}
                      onClick={(): void => {
                        setValues((prev) => ({ ...prev, iconGlyph: glyph }));
                      }}
                      className={joinClassNames(
                        'flex h-8 cursor-pointer items-center justify-center rounded-md font-mono text-xs transition-colors',
                        values.iconGlyph === glyph
                          ? 'bg-primary/14 text-primary'
                          : 'bg-secondary text-muted-foreground hover:bg-accent hover:text-foreground',
                      )}
                    >
                      {glyph}
                    </button>
                  ))}
                </div>
              </div>
              <div>
                <p className="mb-1.5 text-[11px] text-muted-foreground">
                  Accent
                </p>
                <div className="flex flex-wrap gap-1.5">
                  {AGENT_ICON_COLORS.map((color) => (
                    <button
                      key={color.id}
                      type="button"
                      aria-label={`Icon color ${color.label}`}
                      data-testid={`agent-icon-color-${color.id}`}
                      onClick={(): void => {
                        setValues((prev) => ({
                          ...prev,
                          iconColor: color.id,
                        }));
                      }}
                      className={joinClassNames(
                        'h-5 w-5 cursor-pointer rounded-full transition-[transform,opacity]',
                        color.swatchClassName,
                        values.iconColor === color.id
                          ? 'scale-110 ring-2 ring-ring/60 ring-offset-2 ring-offset-popover'
                          : 'opacity-75 hover:opacity-100',
                      )}
                    />
                  ))}
                </div>
              </div>
            </div>
          ) : null}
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

          {/* Agent Kind Toggle (CLI Harness vs Custom Program (Source File)) */}
          <div className="flex flex-col gap-1.5">
            <span className="text-xs font-medium text-foreground">
              Agent kind
            </span>
            <div className="inline-flex w-fit gap-0.5 rounded-md bg-muted p-0.5">
              <button
                type="button"
                data-testid="agent-kind-cli-harness"
                disabled={submitting}
                onClick={(): void => {
                  setValues((prev) => ({ ...prev, agentKind: 'cli_harness' }));
                  clearLocalErrors(['runtime.source_path']);
                }}
                className={joinClassNames(
                  'h-7 cursor-pointer rounded-sm px-3 text-xs font-medium transition-colors',
                  values.agentKind === 'cli_harness'
                    ? 'bg-card text-foreground shadow-card'
                    : 'text-muted-foreground hover:text-foreground',
                )}
              >
                CLI Harness
              </button>
              <button
                type="button"
                data-testid="agent-kind-custom-program"
                disabled={submitting}
                onClick={(): void => {
                  setValues((prev) => ({
                    ...prev,
                    agentKind: 'custom_program',
                  }));
                  clearLocalErrors([
                    'runtime.provider',
                    'runtime.model',
                    'runtime.effort',
                  ]);
                }}
                className={joinClassNames(
                  'h-7 cursor-pointer rounded-sm px-3 text-xs font-medium transition-colors',
                  values.agentKind === 'custom_program'
                    ? 'bg-card text-foreground shadow-card'
                    : 'text-muted-foreground hover:text-foreground',
                )}
              >
                Custom Program (Source File)
              </button>
            </div>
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
