import type { Dispatch, ReactElement, SetStateAction } from 'react';
import type { AgentId, AgentKind } from '@prometheon/contracts';
import { FieldErrorText, part, useI18n } from '@prometheon/ui';
import {
  AGENT_CATEGORIES_META,
  getAgentCategoryMeta,
} from '../agentHelpers';
import { joinClassNames } from '../classNames';
import { AvatarField } from './AvatarField';
import { withAgentKind } from './helpers';
import { INPUT_BASE_CLASS } from './shared';
import type { AgentFormValues } from './shared';

const AGENT_KINDS: readonly { readonly kind: AgentKind; readonly testId: string; readonly clears: readonly string[] }[] = [
  { kind: 'cli_harness', testId: 'agent-kind-cli-harness', clears: ['runtime.source_path'] },
  { kind: 'custom_program', testId: 'agent-kind-custom-program', clears: ['runtime.provider', 'runtime.model', 'runtime.effort'] },
  { kind: 'asset_worker', testId: 'agent-kind-asset-worker', clears: ['runtime.source_path'] },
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
  const { t } = useI18n();

  return (
    <section className="space-y-4">
      <h2 className="text-sm font-semibold tracking-tight text-foreground">{t('agentForm.identity')}</h2>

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
              <span>{t('agentForm.name')}</span>
              <span aria-hidden="true" className="text-destructive">
                *
              </span>
            </label>
            <input
              {...part('field', { size: 'md', state: { disabled: submitting, invalid: nameError !== undefined } })}
              id="agent-name"
              name="name"
              type="text"
              required
              disabled={submitting}
              value={values.name}
              placeholder={t('agentForm.namePlaceholder')}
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
              className="text-2xs leading-4 text-muted-foreground"
            >
              {t('agentForm.nameHint')}
            </p>
            <FieldErrorText id="agent-name-error" message={nameError} />
          </div>

          <div className="flex flex-col gap-1">
            <label
              htmlFor="agent-role"
              className="flex items-center gap-1 text-xs font-medium text-foreground"
            >
              <span>{t('agentForm.role')}</span>
              <span aria-hidden="true" className="text-destructive">
                *
              </span>
            </label>
            <input
              {...part('field', { size: 'md', state: { disabled: submitting, invalid: roleError !== undefined } })}
              id="agent-role"
              name="role"
              type="text"
              required
              disabled={submitting}
              value={values.role}
              placeholder={t('agentForm.rolePlaceholder')}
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
            <p className="text-2xs leading-4 text-muted-foreground">
              {t('agentForm.roleHint')}
            </p>
            <FieldErrorText id="agent-role-error" message={roleError} />
          </div>

          <div className="flex flex-col gap-1.5">
            <span id="agent-kind-label" className="text-xs font-medium text-foreground">
              {t('agentForm.kind')}
            </span>
            <div {...part('toggle-group', { size: 'sm' })} role="radiogroup" aria-labelledby="agent-kind-label" className="inline-flex w-fit gap-0.5 rounded-md bg-muted p-0.5">
              {AGENT_KINDS.map((entry) => {
                const active = values.agentKind === entry.kind;
                return (
                  <button
                    {...part('toggle-item', { size: 'sm', state: { pressed: active, disabled: submitting || kindFixed } })}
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
                    {t(`agentForm.kind.${entry.kind}`)}
                  </button>
                );
              })}
            </div>
            {kindFixed ? (
              <p data-testid="agent-kind-fixed-hint" className="text-2xs leading-4 text-muted-foreground">
                {t('agentForm.kindFixed')}
              </p>
            ) : null}
          </div>

          {/* Category Pill Bar */}
          <div className="flex flex-col gap-2">
            <span className="text-xs font-medium text-foreground">
              {t('agentForm.category')}
            </span>
            <div className="flex flex-wrap gap-1.5">
              {AGENT_CATEGORIES_META.map((meta) => {
                const isActive = values.category === meta.id;
                return (
                  <button
                    {...part('chip', { tone: isActive ? 'accent' : 'neutral', state: { pressed: isActive, disabled: submitting } })}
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
            <div className="space-y-0.5 text-2xs leading-4 text-muted-foreground">
              <p>{selectedCategoryMeta.description}</p>
              <p>{t('agentForm.categoryHint')}</p>
            </div>
          </div>
        </div>
      </div>
    </section>
  );
}
