import type { ReactElement } from 'react';
import type { FlowValue, OutputRendererProps } from '@prometheon/contracts';
import { ScrollArea } from '@prometheon/ui';
import {
  AssetValueSummary,
  OutputFrame,
  WorkspaceValueSummary,
} from './OutputFrame';
import { countTextStats } from './outputHelpers';

function renderTextBody(
  value: Exclude<FlowValue, 'Skip'>,
  apiBaseUrl: string,
): { readonly content: ReactElement; readonly footer?: ReactElement } {
  if ('Text' in value) {
    if (value.Text.length === 0) {
      return {
        content: (
          <p
            data-testid="text-output-empty"
            className="text-xs text-muted-foreground"
          >
            Empty text output.
          </p>
        ),
      };
    }
    const stats = countTextStats(value.Text);
    return {
      content: (
        <ScrollArea className="max-h-96 rounded-md bg-muted/50 px-3.5 py-3">
          <div
            data-testid="text-output-content"
            className="max-w-[65ch] whitespace-pre-wrap break-words text-[13px] leading-relaxed text-foreground"
          >
            {value.Text}
          </div>
        </ScrollArea>
      ),
      footer: (
        <span data-testid="text-output-stats">
          {stats.lines === 1 ? '1 line' : `${stats.lines.toLocaleString()} lines`}
          {' · '}
          {stats.chars === 1 ? '1 char' : `${stats.chars.toLocaleString()} chars`}
        </span>
      ),
    };
  }

  if ('Json' in value) {
    if (typeof value.Json === 'string') {
      const stats = countTextStats(value.Json);
      return {
        content: (
          <ScrollArea className="max-h-96 rounded-md bg-muted/50 px-3.5 py-3">
            <div
              data-testid="text-output-content"
              className="max-w-[65ch] whitespace-pre-wrap break-words text-[13px] leading-relaxed text-foreground"
            >
              {value.Json}
            </div>
          </ScrollArea>
        ),
        footer: (
          <span data-testid="text-output-stats">
            {stats.lines === 1 ? '1 line' : `${stats.lines.toLocaleString()} lines`}
            {' · '}
            {stats.chars === 1
              ? '1 char'
              : `${stats.chars.toLocaleString()} chars`}
          </span>
        ),
      };
    }
    const formatted = JSON.stringify(value.Json, null, 2);
    return {
      content: (
        <ScrollArea className="max-h-96 rounded-md bg-muted/50 px-3.5 py-3">
          <pre
            data-testid="text-output-content"
            className="whitespace-pre-wrap break-words font-mono text-xs leading-relaxed text-foreground"
          >
            {formatted}
          </pre>
        </ScrollArea>
      ),
    };
  }

  if ('Asset' in value) {
    return {
      content: (
        <AssetValueSummary asset={value.Asset} apiBaseUrl={apiBaseUrl} />
      ),
    };
  }

  if ('Workspace' in value) {
    return {
      content: (
        <WorkspaceValueSummary
          snapshot={value.Workspace}
          apiBaseUrl={apiBaseUrl}
        />
      ),
    };
  }

  return value satisfies never;
}

export function TextOutputRenderer(props: OutputRendererProps): ReactElement {
  const { kind, name, value, check, apiBaseUrl } = props;
  const rendered =
    value !== null && value !== 'Skip'
      ? renderTextBody(value, apiBaseUrl)
      : null;

  return (
    <OutputFrame
      kind={kind}
      name={name}
      value={value}
      check={check}
      footer={rendered?.footer}
      testId="output-renderer-text"
    >
      {rendered?.content ?? null}
    </OutputFrame>
  );
}

export default TextOutputRenderer;
