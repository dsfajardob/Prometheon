import { useId, useState } from 'react';
import type { ReactElement } from 'react';
import type { DeliveryPolicy, LinkedFolder } from '@prometheon/contracts';
import {
  Button,
  Command,
  CommandEmpty,
  CommandInput,
  CommandItem,
  CommandList,
  CommandSeparator,
  FIELD_CLASS,
  Icon,
  Popover,
  PopoverContent,
  PopoverTrigger,
  cn,
  getLocale,
  part,
  translate,
  useI18n,
} from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { branchNameKey, branchProblemText, defaultStartBranch, newBranchProblem, startBranches } from './newBranchName';
import type { NewBranchDraft } from './newBranchName';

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
  /** A branch to make when the session starts, shown in place of the list; null while `value` is chosen. */
  readonly newBranch?: NewBranchDraft | null | undefined;
  /** Offers "Create a branch" (with a branch to start from); called with the draft, or null to pick again. */
  readonly onNewBranchChange?: ((draft: NewBranchDraft | null) => void) | undefined;
  /** Why the daemon refused this draft when the session tried to start (a check only it can make). */
  readonly newBranchRefusal?: string | undefined;
}

interface NewBranchFieldsProps {
  readonly draft: NewBranchDraft;
  readonly branches: readonly string[];
  readonly onChange: (draft: NewBranchDraft | null) => void;
  readonly refusal?: string | undefined;
  readonly className?: string | undefined;
  readonly testIdPrefix: string;
  readonly testIdSuffix: string;
}

/** The name of the branch to make and the branch it starts from, checked as the person types. */
function NewBranchFields(props: NewBranchFieldsProps): ReactElement {
  const { draft, branches, onChange, refusal, className, testIdPrefix, testIdSuffix } = props;
  const hintId = useId();
  const problem = newBranchProblem(draft, branches);
  const shownProblem = problem?.kind === 'empty' && draft.name.length === 0 ? null : problem;
  // What the dialog finds first; else what the daemon refused, until the draft changes.
  const shownText = shownProblem !== null ? branchProblemText(shownProblem) : (refusal ?? null);
  return (
    <div data-testid={`${testIdPrefix}-new${testIdSuffix}`} className={cn('flex w-full min-w-0 flex-col gap-1', className)}>
      <div className="flex min-w-0 items-center gap-1.5">
        <Icon name="git-branch" className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
        <input
          {...part('field', { state: shownText !== null ? 'invalid' : undefined })}
          type="text"
          autoFocus
          autoComplete="off"
          spellCheck={false}
          value={draft.name}
          placeholder={tr('branchPicker.new.placeholder')}
          aria-label={tr('branchPicker.new.name')}
          aria-invalid={shownText !== null}
          aria-describedby={hintId}
          data-testid={`${testIdPrefix}-new-name${testIdSuffix}`}
          onChange={(e): void => { onChange({ ...draft, name: e.currentTarget.value }); }}
          // Enter never submits the form around it: starting a session is the Start button's.
          onKeyDown={(e): void => { if (e.key === 'Enter') e.preventDefault(); }}
          className={cn(FIELD_CLASS, 'min-w-0 flex-1 font-mono', shownText !== null && 'border-status-error')}
        />
        <span className="shrink-0 text-2xs text-muted-foreground">{tr('branchPicker.new.from')}</span>
        <select
          {...part('field')}
          value={draft.startFrom}
          aria-label={tr('branchPicker.new.start')}
          data-testid={`${testIdPrefix}-new-start${testIdSuffix}`}
          onChange={(e): void => { onChange({ ...draft, startFrom: e.currentTarget.value }); }}
          className={cn(FIELD_CLASS, 'w-auto min-w-0 max-w-[10rem] shrink font-mono')}
        >
          {startBranches(branches).map((b) => <option key={b} value={b}>{b}</option>)}
        </select>
        <Button type="button" variant="ghost" size="icon-sm" ariaLabel={tr('branchPicker.new.cancel')} title={tr('branchPicker.new.cancel')} testId={`${testIdPrefix}-new-cancel${testIdSuffix}`} onClick={(): void => { onChange(null); }}>
          <Icon name="x" className="size-3.5" aria-hidden="true" />
        </Button>
      </div>
      <p
        id={hintId}
        role={shownText !== null ? 'alert' : undefined}
        data-testid={`${testIdPrefix}-new-hint${testIdSuffix}`}
        className={cn('text-2xs', shownText !== null ? 'text-status-error' : 'text-muted-foreground')}
      >
        {shownText ?? tr('branchPicker.new.madeAtStart', { start: draft.startFrom })}
      </p>
    </div>
  );
}

/** Searches a linked folder's local branches; a folder that is not a Git repository gets one quiet line instead. */
export function TargetBranchPicker(props: TargetBranchPickerProps): ReactElement {
  const { folder, value, branches, onChange, loading = false, error, onRetry, noneLabel, placeholder, align = 'start', className, testIdPrefix, testIdSuffix = '', newBranch = null, onNewBranchChange, newBranchRefusal } = props;
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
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
  if (newBranch !== null && onNewBranchChange !== undefined) {
    return (
      <NewBranchFields draft={newBranch} branches={branches} onChange={onNewBranchChange} refusal={newBranchRefusal} className={className} testIdPrefix={testIdPrefix} testIdSuffix={testIdSuffix} />
    );
  }
  const options = [...new Set([...branches, ...(value.length > 0 ? [value] : [])])];
  const typed = query.trim();
  const matches = options.filter((b) => b.toLowerCase().includes(typed.toLowerCase()));
  const startFrom = defaultStartBranch(folder, value, branches);
  const offerCreate = onNewBranchChange !== undefined && startFrom !== undefined && !options.some((b) => branchNameKey(b) === branchNameKey(typed));
  const setOpenAndClear = (next: boolean): void => {
    setOpen(next);
    if (!next) setQuery('');
  };
  const choose = (branch: string): void => {
    onChange(branch);
    setOpenAndClear(false);
  };
  const create = (): void => {
    if (onNewBranchChange === undefined || startFrom === undefined) return;
    onNewBranchChange({ name: typed, startFrom });
    setOpenAndClear(false);
  };
  return (
    <Popover open={open} onOpenChange={setOpenAndClear} className={className}>
      <PopoverTrigger variant="secondary" testId={`${testIdPrefix}-trigger${testIdSuffix}`} className="h-7 w-full min-w-[140px] justify-between border border-input bg-field font-mono text-2xs">
        <span className="truncate">{value || (loading ? tr('branchPicker.loading') : (placeholder ?? tr('branchPicker.select')))}</span>
        <Icon name="chevron-down" className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
      </PopoverTrigger>
      <PopoverContent align={align} className="w-64 p-0" testId={`${testIdPrefix}-popover${testIdSuffix}`}>
        <Command query={query} onQueryChange={setQuery}>
          <CommandInput
            placeholder={tr('branchPicker.search')}
            testId={`${testIdPrefix}-search${testIdSuffix}`}
            onKeyDown={(e): void => {
              // Enter on a name no branch has offers it as a new branch.
              if (e.key === 'Enter' && offerCreate && typed.length > 0 && matches.length === 0) {
                e.preventDefault();
                create();
              }
            }}
          />
          <CommandList>
            {matches.length === 0 && !(offerCreate && typed.length > 0) ? <CommandEmpty>{tr('branchPicker.noMatch')}</CommandEmpty> : null}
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
            {offerCreate ? (
              <>
                {matches.length > 0 || (noneLabel !== undefined && typed.length === 0) ? <CommandSeparator /> : null}
                <CommandItem testId={`${testIdPrefix}-create${testIdSuffix}`} onSelect={create} className="justify-start">
                  <Icon name="plus" className="text-muted-foreground" aria-hidden="true" />
                  <span className="truncate">{typed.length > 0 ? tr('branchPicker.createNamed', { name: typed }) : tr('branchPicker.create')}</span>
                </CommandItem>
              </>
            ) : null}
          </CommandList>
        </Command>
      </PopoverContent>
    </Popover>
  );
}
