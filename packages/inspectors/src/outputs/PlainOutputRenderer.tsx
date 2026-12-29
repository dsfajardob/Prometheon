import type { ComponentType, ReactElement } from 'react';
import type { FlowValue, OutputRendererProps } from '@prometheon/contracts';
import { getLocale, part, translate } from '@prometheon/ui';
import { buildAssetUrl, formatBytes, formatShortHash } from '../AssetAndDiffPanel';
import { JsonBlock, OutputFrame, ProseBlock } from './OutputFrame';

export function renderPlainValue(value: Exclude<FlowValue, 'Skip'>, apiBaseUrl: string): ReactElement {
  if ('Text' in value) return <ProseBlock text={value.Text} />;
  if ('Json' in value) return <JsonBlock value={value.Json} />;
  if ('Asset' in value) {
    return (
      <div className="flex flex-wrap items-center gap-2 text-xs">
        <span className="truncate font-mono text-foreground">{value.Asset.filename}</span>
        <span className="tabular-nums text-muted-foreground">{formatBytes(value.Asset.size_bytes)}</span>
        <a
          {...part('link')}
          href={buildAssetUrl(apiBaseUrl, value.Asset.hash)}
          target="_blank"
          rel="noopener noreferrer"
          className="font-medium text-primary underline-offset-4 hover:underline"
        >
          {translate(getLocale(), 'plainOutput.open')}
        </a>
      </div>
    );
  }
  if ('Workspace' in value) {
    return (
      <p className="truncate font-mono text-xs text-foreground">
        {value.Workspace.repo_root} · {formatShortHash(value.Workspace.commit_sha)}
      </p>
    );
  }
  return value satisfies never;
}

export function makePlainRenderer(testId: string): ComponentType<OutputRendererProps> {
  return function PlainRenderer({ value, check, apiBaseUrl }: OutputRendererProps): ReactElement {
    return (
      <OutputFrame value={value} check={check} testId={testId}>
        {value !== null && value !== 'Skip' ? renderPlainValue(value, apiBaseUrl) : null}
      </OutputFrame>
    );
  };
}

export const TextOutputRenderer: ComponentType<OutputRendererProps> = makePlainRenderer('output-renderer-text');
export const DataOutputRenderer: ComponentType<OutputRendererProps> = makePlainRenderer('output-renderer-data');
export const VerdictOutputRenderer: ComponentType<OutputRendererProps> = makePlainRenderer('output-renderer-verdict');
export const PlainOutputRenderer: ComponentType<OutputRendererProps> = makePlainRenderer('output-renderer-plain');

export default PlainOutputRenderer;
