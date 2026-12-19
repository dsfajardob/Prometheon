import { useState } from 'react';
import type { ReactElement } from 'react';
import type { PluginSettingField, Value } from '@prometheon/contracts';
import { FieldErrorText } from './FieldErrorText';
import { Input, Select, SelectItem } from './ShadcnInputs';

export interface PluginSettingsFormProps {
  /** The fields of a plugin's `settings_schema` to show. */
  readonly schema: readonly PluginSettingField[];
  readonly values: Readonly<Record<string, Value>>;
  readonly onChange: (key: string, value: Value) => void;
  /** What the daemon said about a refused value, by setting key; shown beside that field. */
  readonly errors?: Readonly<Record<string, string>> | undefined;
}

/** Each field's starting value: its default, else an empty value of its type. */
export function pluginSettingDefaults(schema: readonly PluginSettingField[]): Record<string, Value> {
  const empty = (f: PluginSettingField): Value => (f.field_type === 'boolean' ? false
    : f.field_type === 'integer' || f.field_type === 'number' ? (f.min ?? 0)
      : f.field_type === 'enum' ? (f.options?.[0] ?? '') : '');
  return Object.fromEntries(schema.map((f) => [f.key, f.default_value ?? empty(f)]));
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

function helpText(f: PluginSettingField): string {
  const range = f.min != null && f.max != null ? `From ${String(f.min)} to ${String(f.max)}.`
    : f.min != null ? `At least ${String(f.min)}.` : f.max != null ? `At most ${String(f.max)}.` : '';
  const safe = f.permission === true ? 'Starts at its safe value; consult and trial runs always use it.' : '';
  return [f.description ?? '', range, safe].filter((t) => t.length > 0).join(' ');
}

/** A plugin's settings drawn from its schema. Values are plain settings: there is no secret or password field. */
export function PluginSettingsForm(props: PluginSettingsFormProps): ReactElement {
  const { schema, values, onChange, errors } = props;
  // A number field keeps the text being typed; on blur it shows the value kept, parsed and within range.
  const [drafts, setDrafts] = useState<Readonly<Record<string, string>>>({});
  return (
    <div className="space-y-3" data-testid="plugin-settings-form">
      {schema.map((f) => {
        const value = values[f.key] ?? f.default_value ?? null;
        const testId = `plugin-setting-${f.key}`;
        const help = helpText(f);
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
              <label className="flex items-center gap-2 text-xs text-foreground">
                <input
                  type="checkbox" role="switch" aria-checked={value === true} checked={value === true} data-testid={testId}
                  className="size-4 accent-primary" onChange={(e): void => { onChange(f.key, e.currentTarget.checked); }}
                />
                {f.label}
              </label>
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
