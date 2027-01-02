import type { ChangeEvent, ReactElement } from 'react';
import { ASSET_FILE_LIMIT_MAX_BYTES, ASSET_FILE_LIMIT_MIN_BYTES, ASSET_FILE_MAX_BYTES, DEFAULT_ASSET_PATHS } from '@prometheon/contracts';
import { Field, FieldDescription, FieldErrorText, FieldLabel, Input, Textarea, useI18n } from '@prometheon/ui';
import { ASSET_RULES_MB } from './shared';
import type { AssetRulesDraft, CheckedAssetRules } from './shared';

export interface FolderAssetRulesFieldsProps {
  readonly draft: AssetRulesDraft;
  /** The draft read by `checkAssetRulesDraft`: its sentences are shown at their fields. */
  readonly checked: CheckedAssetRules;
  readonly disabled: boolean;
  readonly onChange: (patch: Partial<AssetRulesDraft>) => void;
}

/** A linked folder's asset rules in its dialog: where files that are not text belong, and how large one may be. */
export function FolderAssetRulesFields(props: FolderAssetRulesFieldsProps): ReactElement {
  const { draft, checked, disabled, onChange } = props;
  const { t } = useI18n();
  return (
    <div data-testid="folder-asset-rules" className="grid grid-cols-1 gap-3 sm:grid-cols-[minmax(0,1fr)_9rem]">
      <Field invalid={checked.pathsError !== null} disabled={disabled}>
        <FieldLabel htmlFor="dialog-folder-asset-paths">{t('assetRules.paths')}</FieldLabel>
        <Textarea
          id="dialog-folder-asset-paths"
          testId="dialog-folder-asset-paths"
          rows={2}
          value={draft.assetPaths}
          placeholder={DEFAULT_ASSET_PATHS.join('\n')}
          disabled={disabled}
          ariaInvalid={checked.pathsError !== null}
          ariaDescribedBy="dialog-folder-asset-paths-hint"
          onChange={(e: ChangeEvent<HTMLTextAreaElement>): void => onChange({ assetPaths: e.currentTarget.value })}
          className="font-mono"
        />
        <FieldDescription id="dialog-folder-asset-paths-hint">{t('assetRules.pathsHint')}</FieldDescription>
        <FieldErrorText message={checked.pathsError} testId="dialog-folder-asset-paths-error" />
      </Field>
      <Field invalid={checked.sizeError !== null} disabled={disabled}>
        <FieldLabel htmlFor="dialog-folder-max-file-mb">{t('assetRules.largest')}</FieldLabel>
        <div className="flex items-center gap-2">
          <Input
            id="dialog-folder-max-file-mb"
            testId="dialog-folder-max-file-mb"
            type="number"
            min={ASSET_FILE_LIMIT_MIN_BYTES / ASSET_RULES_MB}
            max={ASSET_FILE_LIMIT_MAX_BYTES / ASSET_RULES_MB}
            step={1}
            value={draft.maxFileMb}
            placeholder={String(ASSET_FILE_MAX_BYTES / ASSET_RULES_MB)}
            disabled={disabled}
            ariaInvalid={checked.sizeError !== null}
            onChange={(e: ChangeEvent<HTMLInputElement>): void => onChange({ maxFileMb: e.currentTarget.value })}
            className="tabular-nums"
          />
          <span className="text-xs text-muted-foreground">MB</span>
        </div>
        <FieldErrorText message={checked.sizeError} testId="dialog-folder-max-file-mb-error" />
      </Field>
    </div>
  );
}
