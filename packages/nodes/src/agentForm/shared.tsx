import type { Dispatch, ReactElement, SetStateAction } from 'react';
import type {
  AgentCategory,
  AgentKind,
  AssetWorkerConfig,
  ContextMode,
  DataFieldDef,
  EffortId,
  HarnessId,
  OutputKind,
  PlanQuotaWindow,
  PluginOverride,
  ProjectId,
  ToolPermissions,
  Value,
} from '@prometheon/contracts';
import { Badge, Button, part, useI18n } from '@prometheon/ui';
import { joinClassNames } from '../classNames';

export type AgentScopeChoice = 'global' | 'project';

export interface AgentNamedItem {
  readonly id: string;
  readonly name: string;
}

export interface AgentFormValues {
  readonly scope: AgentScopeChoice;
  readonly name: string;
  readonly role: string;
  /** Fixed once the agent is saved. */
  readonly agentKind: AgentKind;
  readonly customSourcePath: string;
  readonly customRecognizedFramework: string;
  readonly customEnabled: boolean;
  readonly customApprovedHash: string | null;
  readonly category: AgentCategory;
  readonly archived: boolean;
  readonly iconGlyph: string;
  readonly iconColor: string;
  readonly plugins: Readonly<Record<string, PluginOverride>> | undefined;
  readonly stopOnRepeat: boolean;
  readonly fallbackModels: readonly string[];
  readonly fallbackWhenJudging: boolean;
  readonly quotaWindows: readonly PlanQuotaWindow[];
  readonly provider: HarnessId;
  readonly isCustomModel: boolean;
  readonly catalogModelId: string;
  readonly customModel: string;
  readonly effort: EffortId | null;
  readonly systemPrompt: string;
  readonly mainPrompt: string;
  readonly tools: ToolPermissions;
  readonly outputKind: OutputKind;
  readonly expectedFilesText: string;
  readonly checkCommand: string;
  readonly acceptedMimesText: string;
  readonly timeoutSecsText: string;
  readonly maxTurnsText: string;
  readonly maxConsultsText: string;
  readonly avatarCasHash: string | null;
  readonly avatarFile: string | null;
  readonly avatarUpdatedAt: number;
  readonly contextMode: ContextMode | null;
  readonly envNames: readonly string[];
  readonly dataFields: readonly DataFieldDef[];
  readonly jsonSchema: Value | null;
  /** The agent's asset settings, carried unchanged until the form edits them. */
  readonly assetWorker?: AssetWorkerConfig | undefined;
}

export const INPUT_BASE_CLASS: string =
  'h-8 w-full rounded-md border bg-field px-2.5 text-xs text-foreground placeholder:text-muted-foreground transition-colors focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25 disabled:cursor-not-allowed disabled:opacity-50';

export interface ScopeSectionProps {
  readonly isEditing: boolean;
  readonly hasProjectContext: boolean;
  readonly effectiveProjectId: ProjectId | null;
  readonly scope: AgentScopeChoice;
  readonly submitting: boolean;
  readonly setValues: Dispatch<SetStateAction<AgentFormValues>>;
  readonly clearLocalErrors: (fields: readonly string[]) => void;
}

export function ScopeSection(props: ScopeSectionProps): ReactElement {
  const {
    isEditing,
    hasProjectContext,
    effectiveProjectId,
    scope,
    submitting,
    setValues,
    clearLocalErrors,
  } = props;
  const { t } = useI18n();

  return !isEditing && hasProjectContext ? (
    <fieldset className="flex flex-col gap-1.5">
      <legend className="text-xs font-medium text-foreground">
        {t('agentForm.scope')}
      </legend>
      <div
        role="radiogroup"
        aria-label={t('agentForm.scope')}
        className="grid grid-cols-2 gap-2"
      >
        <label
          {...part('chip', { tone: scope === 'global' ? 'accent' : 'neutral', state: { selected: scope === 'global', disabled: submitting } })}
          className={joinClassNames(
            'flex cursor-pointer items-center gap-2 rounded-md px-3 py-2 text-xs font-medium transition-colors',
            scope === 'global'
              ? 'bg-primary/14 text-foreground'
              : 'bg-secondary text-muted-foreground hover:bg-accent hover:text-foreground',
          )}
        >
          <input
            {...part('radio', { state: { checked: scope === 'global', disabled: submitting } })}
            type="radio"
            name="agent-scope"
            value="global"
            checked={scope === 'global'}
            disabled={submitting}
            onChange={(): void => {
              setValues((prev) => ({ ...prev, scope: 'global' }));
              clearLocalErrors(['name']);
            }}
            className="accent-primary"
          />
          <span>{t('agentForm.global')}</span>
        </label>

        <label
          {...part('chip', { tone: scope === 'project' ? 'accent' : 'neutral', state: { selected: scope === 'project', disabled: submitting } })}
          className={joinClassNames(
            'flex cursor-pointer items-center gap-2 rounded-md px-3 py-2 text-xs font-medium transition-colors',
            scope === 'project'
              ? 'bg-primary/14 text-foreground'
              : 'bg-secondary text-muted-foreground hover:bg-accent hover:text-foreground',
          )}
        >
          <input
            {...part('radio', { state: { checked: scope === 'project', disabled: submitting } })}
            type="radio"
            name="agent-scope"
            value="project"
            checked={scope === 'project'}
            disabled={submitting}
            onChange={(): void => {
              setValues((prev) => ({ ...prev, scope: 'project' }));
              clearLocalErrors(['name']);
            }}
            className="accent-primary"
          />
          <span>{t('agentForm.thisProject')}</span>
        </label>
      </div>
    </fieldset>
  ) : (
    <div className="flex items-center gap-2">
      <span className="text-xs text-muted-foreground">{t('agentForm.scopeShort')}</span>
      <Badge tone={effectiveProjectId !== null ? 'info' : 'neutral'}>
        {t(effectiveProjectId !== null ? 'agentForm.thisProject' : 'agentForm.global')}
      </Badge>
    </div>
  );
}

export interface DrawerFooterActionsProps {
  readonly isEditing: boolean;
  readonly submitting: boolean;
  /** True while a part of the form shows why it cannot be saved yet. */
  readonly saveDisabled?: boolean | undefined;
  readonly onCancel: () => void;
}

export function DrawerFooterActions(
  props: DrawerFooterActionsProps,
): ReactElement {
  const { isEditing, submitting, saveDisabled = false, onCancel } = props;

  return (
    <div className="flex items-center justify-end gap-2 border-t border-border pt-4">
      <Button
        type="button"
        variant="secondary"
        disabled={submitting}
        onClick={onCancel}
        testId="agent-form-cancel"
      >
        Cancel
      </Button>
      <Button
        type="submit"
        variant="primary"
        disabled={submitting || saveDisabled}
        testId="agent-form-submit"
      >
        {submitting
          ? 'Saving...'
          : isEditing
            ? 'Save Changes'
            : 'Create Agent'}
      </Button>
    </div>
  );
}
