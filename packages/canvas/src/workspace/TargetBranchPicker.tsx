import { useState } from 'react';
import type { ReactElement } from 'react';
import type { DeliveryPolicy, LinkedFolder } from '@prometheon/contracts';
import {
  Button,
  Command,
  CommandEmpty,
  CommandInput,
  CommandItem,
  CommandList,
  FIELD_CLASS,
  Icon,
  Popover,
  PopoverContent,
  PopoverTrigger,
  getLocale,
  part,
  translate,
  useI18n,
} from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** When a session's finished work goes into the target branches, in the words the screens use. */
export function deliveryTimingLabel(policy: DeliveryPolicy): string {
  return tr(`deliveryTiming.${policy}`);
}

const DELIVERY_TIMINGS: readonly DeliveryPolicy[] = ['AfterEachCard', 'AfterEachRoundIntegration', 'AfterFinalTurn', 'Manual'];

export interface DeliveryTimingSelectProps {
  readonly value: DeliveryPolicy;
  readonly onChange: (value: DeliveryPolicy) => void;
  readonly disabled?: boolean | undefined;
  readonly testId: string;
  readonly id?: string | undefined;
  readonly 'aria-labelledby'?: string | undefined;
  readonly 'aria-describedby'?: string | undefined;
}

export function DeliveryTimingSelect(props: DeliveryTimingSelectProps): ReactElement {
  const { value, onChange, disabled = false, testId, ...aria } = props;
  useI18n();
  return (
    <select
      {...aria}
      {...part('field')}
      data-testid={testId}
      value={value}
      disabled={disabled}
      onChange={(e): void => {
        const raw = e.currentTarget.value;
        const parsed = DELIVERY_TIMINGS.find((t) => t === raw);
        if (parsed !== undefined) onChange(parsed);
      }}
      className={FIELD_CLASS}
    >
      {DELIVERY_TIMINGS.map((t) => <option key={t} value={t}>{deliveryTimingLabel(t)}</option>)}
    </select>
  );
}

/** The text of a failed branch read, for the picker's `error`. */
export function branchReadError(err: unknown): string {
  return err instanceof Error && err.message.length > 0 ? err.message : tr('branchPicker.noAnswer');
}

/** A folder Git can deliver into: a repository that is on disk. */
export function folderHasGit(folder: LinkedFolder): boolean {
  return folder.is_git_repo !== false && folder.link_status !== 'NonGit' && folder.link_status !== 'NotFound';
}

export interface TargetBranchPickerProps {
  readonly folder: LinkedFolder;
  /** The chosen branch; empty when none is chosen. */
  readonly value: string;
  /** The folder's local branches, as the daemon lists them. */
  readonly branches: readonly string[];
  readonly onChange: (branch: string) => void;
  readonly loading?: boolean | undefined;
  /** Why the branches could not be read; shown with `onRetry` in place of the list. */
  readonly error?: string | undefined;
  readonly onRetry?: (() => void) | undefined;
  /** Offers clearing the choice under this label. */
  readonly noneLabel?: string | undefined;
  readonly placeholder?: string | undefined;
  readonly align?: 'start' | 'end' | undefined;
  readonly className?: string | undefined;
  /** Test ids: `<prefix>-trigger<suffix>`, `<prefix>-search<suffix>`, `<prefix>-option<suffix>-<branch>`. */
  readonly testIdPrefix: string;
  readonly testIdSuffix?: string | undefined;
}

/** Searches a linked folder's local branches; a folder that is not a Git repository gets one quiet line instead. */
export function TargetBranchPicker(props: TargetBranchPickerProps): ReactElement {
  const { folder, value, branches, onChange, loading = false, error, onRetry, noneLabel, placeholder, align = 'start', className, testIdPrefix, testIdSuffix = '' } = props;
  const [open, setOpen] = useState(false);
  useI18n();
  if (!folderHasGit(folder)) {
    return (
      <p data-testid={`${testIdPrefix}-not-git${testIdSuffix}`} className="text-2xs text-muted-foreground">
        {tr('branchPicker.notGit')}
      </p>
    );
  }
  if (error !== undefined) {
    return (
      <p data-testid={`${testIdPrefix}-error${testIdSuffix}`} className="flex items-center gap-2 text-2xs text-muted-foreground">
        <span className="min-w-0 truncate">{tr('branchPicker.unread', { error })}</span>
        {onRetry !== undefined ? (
          <Button type="button" variant="ghost" size="xs" testId={`${testIdPrefix}-retry${testIdSuffix}`} onClick={onRetry}>{tr('ui.common.retry')}</Button>
        ) : null}
      </p>
    );
  }
  const options = [...new Set([...branches, ...(value.length > 0 ? [value] : [])])];
  const choose = (branch: string): void => {
    onChange(branch);
    setOpen(false);
  };
  return (
    <Popover open={open} onOpenChange={setOpen} className={className}>
      <PopoverTrigger variant="secondary" testId={`${testIdPrefix}-trigger${testIdSuffix}`} className="h-7 w-full min-w-[140px] justify-between border border-input bg-field font-mono text-2xs">
        <span className="truncate">{value || (loading ? tr('branchPicker.loading') : (placeholder ?? tr('branchPicker.select')))}</span>
        <Icon name="chevron-down" className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
      </PopoverTrigger>
      <PopoverContent align={align} className="w-64 p-0" testId={`${testIdPrefix}-popover${testIdSuffix}`}>
        <Command>
          <CommandInput placeholder={tr('branchPicker.search')} testId={`${testIdPrefix}-search${testIdSuffix}`} />
          <CommandList>
            <CommandEmpty>{tr('branchPicker.noMatch')}</CommandEmpty>
            {noneLabel !== undefined ? (
              <CommandItem keywords={['none', 'default']} testId={`${testIdPrefix}-none${testIdSuffix}`} onSelect={(): void => choose('')}>
                <span className="text-muted-foreground">{noneLabel}</span>
              </CommandItem>
            ) : null}
            {options.map((b) => (
              <CommandItem key={b} keywords={[b]} testId={`${testIdPrefix}-option${testIdSuffix}-${b}`} onSelect={(): void => choose(b)}>
                <span className="font-mono">{b}</span>
              </CommandItem>
            ))}
          </CommandList>
        </Command>
      </PopoverContent>
    </Popover>
  );
}
