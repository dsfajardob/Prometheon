import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { ArtifactRecord } from '@prometheon/contracts';
import { Badge, DrawerShell, ErrorBanner, SectionHeading, formatDateTime, getLocale, part, translate, useI18n } from '@prometheon/ui';
import { MarkdownDocumentViewer } from './MarkdownDocumentViewer';
import { UnifiedDiffViewer } from './UnifiedDiffViewer';

export interface ArtifactPreviewDrawerProps {
  readonly artifacts: readonly ArtifactRecord[];
  readonly contentUrl: (id: string) => string;
  readonly loadText: (id: string) => Promise<string>;
}

type PreviewMode = 'markdown' | 'json' | 'text' | 'image' | 'diff' | 'download';

const INLINE_MODES: Readonly<Record<string, PreviewMode>> = {
  'text/markdown': 'markdown',
  'application/json': 'json',
  'text/plain': 'text',
  'image/png': 'image',
  'image/jpeg': 'image',
  'image/webp': 'image',
};

/** How an artifact is shown: only the safe inline allowlist renders; HTML, SVG and the rest download. */
export function artifactPreviewMode(artifact: ArtifactRecord): PreviewMode {
  if (artifact.type === 'code_diff') {
    return 'diff';
  }
  const essence = (artifact.mime.split(';')[0] ?? '').trim().toLowerCase();
  return INLINE_MODES[essence] ?? 'download';
}

type TextState =
  | { readonly id: string; readonly kind: 'loaded'; readonly text: string }
  | { readonly id: string; readonly kind: 'error'; readonly message: string };

function formatJson(text: string): string {
  try {
    return JSON.stringify(JSON.parse(text), null, 2);
  } catch {
    return text;
  }
}

function ArtifactPreview(props: Omit<ArtifactPreviewDrawerProps, 'artifacts'> & { readonly artifact: ArtifactRecord }): ReactElement {
  const { artifact, contentUrl, loadText } = props;
  const mode = artifactPreviewMode(artifact);
  const needsText = mode !== 'image' && mode !== 'download';
  const { t } = useI18n();
  const [textState, setTextState] = useState<TextState | null>(null);

  useEffect(() => {
    if (!needsText) {
      return undefined;
    }
    let cancelled = false;
    loadText(artifact.id).then(
      (text) => { if (!cancelled) setTextState({ id: artifact.id, kind: 'loaded', text }); },
      (err: unknown) => {
        if (!cancelled) setTextState({ id: artifact.id, kind: 'error', message: err instanceof Error ? err.message : translate(getLocale(), 'artifactPreview.loadFailed') });
      },
    );
    return (): void => { cancelled = true; };
  }, [artifact.id, loadText, needsText]);

  if (mode === 'image') {
    return <img src={contentUrl(artifact.id)} alt={artifact.name} className="max-w-full rounded-md" />;
  }
  if (mode === 'download') {
    return (
      <p data-testid="artifact-download-fallback" className="text-xs text-muted-foreground">
        {t('artifactPreview.notShown')}
      </p>
    );
  }
  if (textState === null || textState.id !== artifact.id) {
    return <p className="font-mono text-xs text-muted-foreground">{t('ui.common.loading')}</p>;
  }
  if (textState.kind === 'error') {
    return <ErrorBanner title={t('artifactPreview.unavailable')} messages={[textState.message]} />;
  }
  switch (mode) {
    case 'markdown':
      return <MarkdownDocumentViewer markdown={textState.text} />;
    case 'diff':
      return <UnifiedDiffViewer patch={textState.text} testIdSuffix={artifact.id} />;
    case 'json':
    case 'text':
      return (
        <pre {...part('code')} className="overflow-auto whitespace-pre-wrap break-words rounded-md bg-muted p-3 font-mono text-xs leading-5">
          {mode === 'json' ? formatJson(textState.text) : textState.text}
        </pre>
      );
    default:
      return mode satisfies never;
  }
}

/** The session's artifacts with their provenance; one opens in a drawer with a safe preview. */
export function ArtifactPreviewDrawer(props: ArtifactPreviewDrawerProps): ReactElement | null {
  const { artifacts, contentUrl, loadText } = props;
  const [openId, setOpenId] = useState<string | null>(null);
  const { locale, t } = useI18n();
  const open = artifacts.find((artifact) => artifact.id === openId) ?? null;
  if (artifacts.length === 0) {
    return null;
  }

  return (
    <section data-testid="artifacts-section" className="space-y-2">
      <SectionHeading title={t('artifactPreview.title')} count={artifacts.length} />
      <ul {...part('card')} className="divide-y divide-border rounded-lg border border-border bg-card">
        {artifacts.map((artifact) => (
          <li key={artifact.id}>
            <button
              {...part('row')}
              type="button"
              data-testid={`artifact-row-${artifact.id}`}
              onClick={() => { setOpenId(artifact.id); }}
              className="grid w-full grid-cols-[minmax(0,1fr)_auto_auto_auto] items-center gap-4 px-4 py-2.5 text-left text-xs transition-colors hover:bg-muted/50"
            >
              <span className="min-w-0">
                <span className="block truncate font-medium text-card-foreground">{artifact.name}</span>
                <span className="block truncate font-mono text-2xs text-muted-foreground">{artifact.relative_path}</span>
              </span>
              <Badge tone="neutral">{artifact.type.replace(/_/g, ' ')}</Badge>
              <span className="text-muted-foreground">
                {artifact.producer} · <span className="tabular-nums">{t('artifactPreview.iteration', { n: artifact.iteration })}</span>
              </span>
              <span className="tabular-nums text-muted-foreground">{formatDateTime(artifact.created_at_utc_ms, locale)}</span>
            </button>
          </li>
        ))}
      </ul>
      {open !== null ? (
        <div className="fixed inset-y-0 right-0 z-40 flex">
          <DrawerShell
            title={open.name}
            subtitle={open.relative_path}
            onClose={() => { setOpenId(null); }}
            testId="artifact-preview-drawer"
            defaultWidth={640}
            maxWidth={880}
            headerActions={
              <a
                {...part('button', { variant: 'secondary', size: 'sm' })}
                href={`${contentUrl(open.id)}?download=1`}
                download={open.name}
                data-testid={`artifact-download-${open.id}`}
                className="inline-flex h-7 items-center rounded-md bg-secondary px-2.5 text-xs font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
              >
                {t('invocation.download')}
              </a>
            }
          >
            <ArtifactPreview artifact={open} contentUrl={contentUrl} loadText={loadText} />
          </DrawerShell>
        </div>
      ) : null}
    </section>
  );
}
