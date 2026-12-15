import type { ReactElement } from 'react';
import type { FlowValue, OutputRendererProps } from '@prometheon/contracts';
import { ScrollArea } from '@prometheon/ui';
import {
  AssetValueSummary,
  OutputFrame,
  WorkspaceValueSummary,
} from './OutputFrame';

function renderPlainBody(
  value: Exclude<FlowValue, 'Skip'>,
  apiBaseUrl: string,
): ReactElement {
  if ('Text' in value) {
    if (value.Text.length === 0) {
      return (
        <p
          data-testid="plain-output-empty"
          className="text-xs text-muted-foreground"
        >
          Empty output.
        </p>
      );
    }
    return (
      <ScrollArea className="max-h-96 rounded-md bg-muted/50 px-3.5 py-3">
        <pre
          data-testid="plain-output-text"
          className="whitespace-pre-wrap break-words font-mono text-xs leading-relaxed text-foreground"
        >
          {value.Text}
        </pre>
      </ScrollArea>
    );
  }

  if ('Json' in value) {
    return (
      <ScrollArea className="max-h-96 rounded-md bg-muted/50 px-3.5 py-3">
        <pre
          data-testid="plain-output-json"
          className="whitespace-pre-wrap break-words font-mono text-xs leading-relaxed text-foreground"
        >
          {JSON.stringify(value.Json, null, 2)}
        </pre>
      </ScrollArea>
    );
  }

  if ('Asset' in value) {
    return <AssetValueSummary asset={value.Asset} apiBaseUrl={apiBaseUrl} />;
  }

  if ('Workspace' in value) {
    return (
      <WorkspaceValueSummary
        snapshot={value.Workspace}
        apiBaseUrl={apiBaseUrl}
      />
    );
  }

  return value satisfies never;
}

export function PlainOutputRenderer(props: OutputRendererProps): ReactElement {
  const { kind, name, value, check, apiBaseUrl } = props;

  return (
    <OutputFrame
      kind={kind}
      name={name}
      value={value}
      check={check}
      testId="output-renderer-plain"
    >
      {value !== null && value !== 'Skip'
        ? renderPlainBody(value, apiBaseUrl)
        : null}
    </OutputFrame>
  );
}

export default PlainOutputRenderer;
