import { useState } from 'react';
import type { ReactElement } from 'react';
import type { PluginSettingField, Value } from '@prometheon/contracts';
import { FieldErrorText } from './FieldErrorText';
import { formatNumber, useI18n } from './i18n';
import type { UseI18nResult } from './i18n';
import { Input, Select, SelectItem } from './ShadcnInputs';
import { Switch } from './Switch';

export interface PluginSettingsFormProps {
  /** The fields of a plugin's `settings_schema` to show. */
  readonly schema: readonly PluginSettingField[];
  readonly values: Readonly<Record<string, Value>>;
  readonly onChange: (key: string, value: Value) => void;
  /** What the daemon said about a refused value, by setting key; shown beside that field. */
  readonly errors?: Readonly<Record<string, string>> | undefined;
}

/** The value typed so far, within the field's range; `null` while it is not a number yet. */
function toNumber(f: PluginSettingField, raw: string): number | null {
  const parsed = f.field_type === 'integer' ? Number.parseInt(raw, 10) : Number.parseFloat(raw);
  if (Number.isNaN(parsed)) return null;
  let next = parsed;
  if (f.min != null) next = Math.max(f.min, next);
  if (f.max != null) next = Math.min(f.max, next);
  return next;
}

function helpText(f: PluginSettingField, { locale, t }: UseI18nResult): string {
  const [min, max] = [f.min == null ? null : formatNumber(f.min, locale), f.max == null ? null : formatNumber(f.max, locale)];
  const range = min !== null && max !== null ? t('ui.plugin.range', { min, max })
    : min !== null ? t('ui.plugin.atLeast', { min }) : max !== null ? t('ui.plugin.atMost', { max }) : '';
  const safe = f.permission === true ? t('ui.plugin.safe') : '';
  return [f.description ?? '', range, safe].filter((part) => part.length > 0).join(' ');
}

/** A plugin's settings drawn from its schema. Values are plain settings: there is no secret or password field. */
export function PluginSettingsForm(props: PluginSettingsFormProps): ReactElement {
  const { schema, values, onChange, errors } = props;
  const i18n = useI18n();
  // A number field keeps the text being typed; on blur it shows the value kept, parsed and within range.
  const [drafts, setDrafts] = useState<Readonly<Record<string, string>>>({});
  return (
    <div className="space-y-3" data-testid="plugin-settings-form">
      {schema.map((f) => {
        const value = values[f.key] ?? f.default_value ?? null;
        const testId = `plugin-setting-${f.key}`;
        const help = helpText(f, i18n);
        const error = errors?.[f.key];
        const control = f.field_type === 'enum' ? (
          <Select value={typeof value === 'string' ? value : ''} ariaLabel={f.label} ariaInvalid={error !== undefined} testId={testId} className="w-full" onValueChange={(v): void => { onChange(f.key, v); }}>
            {(f.options ?? []).map((o) => <SelectItem key={o} value={o}>{o}</SelectItem>)}
          </Select>
        ) : f.field_type === 'integer' || f.field_type === 'number' ? (
          <Input
            type="number" step={f.field_type === 'integer' ? 1 : undefined} min={f.min ?? undefined} max={f.max ?? undefined}
            value={drafts[f.key] ?? (typeof value === 'number' ? value : '')} ariaLabel={f.label} ariaInvalid={error !== undefined} testId={testId} className="tabular-nums"
            onChange={(e): void => {
              const raw = e.currentTarget.value;
              setDrafts((d) => ({ ...d, [f.key]: raw }));
              const next = toNumber(f, raw);
              if (next !== null) onChange(f.key, next);
            }}
            onBlur={(): void => { setDrafts((d) => Object.fromEntries(Object.entries(d).filter(([k]) => k !== f.key))); }}
          />
        ) : (
          <Input
            type="text" value={typeof value === 'string' ? value : ''} ariaLabel={f.label} ariaInvalid={error !== undefined} testId={testId}
            onChange={(e): void => { onChange(f.key, e.currentTarget.value); }}
          />
        );
        return (
          <div key={f.key} className="space-y-1">
            {f.field_type === 'boolean' ? (
              <div className="flex items-center gap-2 text-xs text-foreground">
                <Switch
                  id={testId}
                  checked={value === true}
                  ariaLabel={f.label}
                  testId={testId}
                  onCheckedChange={(checked): void => { onChange(f.key, checked); }}
                />
                <label htmlFor={testId} className="cursor-pointer select-none">
                  {f.label}
                </label>
              </div>
            ) : (
              <label className="block space-y-1">
                <span className="text-xs font-medium text-foreground">{f.label}</span>
                {control}
              </label>
            )}
            {help.length > 0 ? <p className="text-xs text-muted-foreground tabular-nums">{help}</p> : null}
            <FieldErrorText message={error} testId={`${testId}-error`} />
          </div>
        );
      })}
    </div>
  );
}
