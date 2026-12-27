import { useLayoutEffect, useRef } from 'react';
import type { MouseEvent, ReactElement } from 'react';
import {
  OUTPUT_PATH_NAMES,
  assetFolderProblem,
  expandOutputPath,
  outputPathForWay,
  outputPathProblem,
  outsideAssetPaths,
} from '@prometheon/contracts';
import type { AssetWay, OutputPathName, OutputPathNames } from '@prometheon/contracts';
import { Button, FieldErrorText, useI18n } from '@prometheon/ui';
import { joinClassNames } from './classNames';
import { INPUT_BASE_CLASS } from './agentForm/shared';

export interface OutputPathFieldProps {
  readonly id: string;
  readonly label: string;
  readonly value: string;
  readonly disabled?: boolean | undefined;
  /** A sentence about the value from the form or the daemon; it comes before the field's own check. */
  readonly error?: string | undefined;
  /** The asset paths of the folder the files go to (`effectiveAssetPaths`); undefined when no folder is known. */
  readonly assetPaths?: readonly string[] | undefined;
  /** Adds a pattern to that folder's asset paths; without it the warning offers no button. */
  readonly onAddAssetPath?: ((pattern: string) => void) | undefined;
  /** The way the preview puts in for `{way}`. */
  readonly exampleWay?: AssetWay | undefined;
  readonly onChange: (next: string) => void;
}

const EXAMPLE = { card: 'Title screen', round: 2, agent: 'Asset worker' } as const;
const EXAMPLE_NAMES: OutputPathNames = EXAMPLE;
const CHIP_CLASS =
  'inline-flex items-center rounded-sm bg-secondary px-2 py-0.5 font-mono text-[11px] text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45 disabled:cursor-not-allowed disabled:opacity-45';

/** What the path check says about `value`, or null when it can be used. */
export function outputPathSentence(value: string): string | null {
  return assetFolderProblem(value) ?? outputPathProblem(value)?.message ?? null;
}

/** The pattern that puts `value` inside the asset paths: its folders before the first name in braces, then `/**`. */
export function assetPathPatternFor(value: string): string {
  const parts = value.split('/');
  const named = parts.findIndex((part) => part.includes('{'));
  return `${(named < 0 ? parts : parts.slice(0, named)).join('/')}/**`;
}

/** `{name}` at the cursor, after a `/` when the text before it ends inside a folder name. */
function insertName(value: string, name: OutputPathName, start: number, end: number): { readonly next: string; readonly cursor: number } {
  const before = value.slice(0, start);
  const token = before.length > 0 && !/[/_-]$/.test(before) ? `/{${name}}` : `{${name}}`;
  return { next: `${before}${token}${value.slice(end)}`, cursor: start + token.length };
}

/** An asset worker's output path: the four names to insert, the path check, an example and the asset-path warning. */
export function OutputPathField(props: OutputPathFieldProps): ReactElement {
  const { id, label, value, disabled = false, error, assetPaths, onAddAssetPath, exampleWay = 'template', onChange } = props;
  const { t } = useI18n();
  const inputRef = useRef<HTMLInputElement | null>(null);
  const pendingCursor = useRef<number | null>(null);

  // After a name is inserted the cursor goes after it.
  useLayoutEffect(() => {
    const cursor = pendingCursor.current;
    pendingCursor.current = null;
    if (cursor !== null) inputRef.current?.setSelectionRange(cursor, cursor);
  });

  const sentence = error ?? outputPathSentence(value);
  const expanded = sentence === null && value.includes('{') ? expandOutputPath(value, EXAMPLE_NAMES) : null;
  const preview = expanded?.ok === true ? outputPathForWay(expanded.path, exampleWay) : null;
  const outside = sentence === null && assetPaths !== undefined && outsideAssetPaths(value, assetPaths);

  function handleInsert(name: OutputPathName): void {
    const el = inputRef.current;
    const focused = el !== null && el === el.ownerDocument.activeElement;
    const start = focused ? (el.selectionStart ?? value.length) : value.length;
    const end = focused ? (el.selectionEnd ?? start) : start;
    const { next, cursor } = insertName(value, name, start, end);
    pendingCursor.current = focused ? cursor : null;
    onChange(next);
  }

  return (
    <div data-testid="output-path-field" className="flex flex-col gap-1">
      <label htmlFor={id} className="text-xs font-medium text-foreground">{label}</label>
      <input
        ref={inputRef}
        id={id}
        data-testid={id}
        type="text"
        disabled={disabled}
        value={value}
        aria-invalid={sentence !== null}
        aria-describedby={`${id}-check`}
        onChange={(event): void => { onChange(event.currentTarget.value); }}
        className={joinClassNames(INPUT_BASE_CLASS, 'font-mono', sentence !== null ? 'border-status-error/70' : 'border-input hover:border-border-strong')}
      />
      <div className="flex flex-wrap items-center gap-1.5" aria-label={t('nodes.outputPath.insert')}>
        {OUTPUT_PATH_NAMES.map((name) => (
          <button
            key={name}
            type="button"
            data-testid={`${id}-name-${name}`}
            disabled={disabled}
            onMouseDown={(event: MouseEvent<HTMLButtonElement>): void => { event.preventDefault(); }}
            onClick={(): void => { handleInsert(name); }}
            className={CHIP_CLASS}
          >
            {`{${name}}`}
          </button>
        ))}
      </div>
      <div id={`${id}-check`}>
        <FieldErrorText testId={`${id}-error`} message={sentence} />
        {preview !== null ? (
          <p data-testid={`${id}-preview`} title={t('nodes.outputPath.exampleTitle', EXAMPLE)} className="text-[11px] leading-4 text-muted-foreground">
            {t('nodes.outputPath.example')} <span className="font-mono text-foreground">{preview}</span>
          </p>
        ) : null}
        {outside ? (
          <p role="status" data-testid={`${id}-outside`} className="flex flex-wrap items-center gap-x-2 text-[11px] leading-4 text-status-warning">
            {t('nodes.outputPath.outside')}
            {onAddAssetPath !== undefined ? (
              <Button
                type="button"
                variant="link"
                size="xs"
                disabled={disabled}
                testId={`${id}-add-asset-path`}
                className="h-auto px-0"
                onClick={(): void => { onAddAssetPath(assetPathPatternFor(value)); }}
              >
                {t('nodes.outputPath.add')}
              </Button>
            ) : null}
          </p>
        ) : null}
      </div>
    </div>
  );
}
