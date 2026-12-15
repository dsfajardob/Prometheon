import { useCallback, useEffect, useRef, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type {
  AssetHandle,
  FlowValue,
  GitSnapshot,
  OutputCheckResult,
  OutputFinding,
  OutputKind,
} from '@prometheon/contracts';
import {
  Alert,
  AlertDescription,
  AlertTitle,
  Badge,
  Button,
  Card,
  CardContent,
  CardFooter,
  CardHeader,
  CardTitle,
  cn,
} from '@prometheon/ui';
import { Check, Copy, ExternalLink } from 'lucide-react';
import { formatBytes } from '../AssetAndDiffPanel';
import {
  buildAssetDownloadUrl,
  formatFlowValueForCopy,
  formatShortSha,
  getOutputKindLabel,
  getOutputKindTone,
  summarizeOutputCheck,
} from './outputHelpers';

export interface OutputFrameProps {
  readonly kind: OutputKind;
  readonly name: string;
  readonly value: FlowValue | null;
  readonly check: OutputCheckResult | null;
  readonly headerActions?: ReactNode | undefined;
  readonly footer?: ReactNode | undefined;
  readonly testId: string;
  readonly children: ReactNode;
}

function CheckStatusBadge(props: {
  readonly check: OutputCheckResult | null;
}): ReactElement | null {
  const summary = summarizeOutputCheck(props.check);
  switch (summary.status) {
    case 'unchecked':
      return null;
    case 'passed':
      return (
        <Badge tone="success" testId="output-check-status">
          Passed
        </Badge>
      );
    case 'warning':
      return (
        <Badge
          tone="warning"
          testId="output-check-status"
          className="tabular-nums"
        >
          {summary.warningCount === 1
            ? '1 warning'
            : `${String(summary.warningCount)} warnings`}
        </Badge>
      );
    case 'failed':
      return (
        <Badge
          tone="danger"
          testId="output-check-status"
          className="tabular-nums"
        >
          {summary.errorCount === 1
            ? '1 error'
            : `${String(summary.errorCount)} errors`}
        </Badge>
      );
    default:
      return summary.status satisfies never;
  }
}

function OutputCheckFindings(props: {
  readonly findings: readonly OutputFinding[];
}): ReactElement | null {
  const { findings } = props;
  if (findings.length === 0) {
    return null;
  }
  const hasErrors = findings.some((finding) => finding.severity === 'error');
  const title = hasErrors
    ? 'Output check failed'
    : 'Output check warnings';

  return (
    <Alert
      variant={hasErrors ? 'destructive' : 'warning'}
      testId="output-check-findings"
    >
      <AlertTitle>{title}</AlertTitle>
      <AlertDescription>
        <ul className="mt-1 flex flex-col gap-1">
          {findings.map((finding, index) => (
            <li
              key={`${finding.severity}-${finding.path ?? String(index)}-${finding.message}`}
              className="flex flex-wrap items-baseline gap-1.5 text-xs"
            >
              <span
                className={cn(
                  'font-medium capitalize',
                  finding.severity === 'error'
                    ? 'text-status-error'
                    : 'text-status-warning',
                )}
              >
                {finding.severity}
              </span>
              <span className="text-foreground">{finding.message}</span>
              {finding.path !== undefined &&
              finding.path !== null &&
              finding.path.length > 0 ? (
                <span className="font-mono text-[11px] text-muted-foreground">
                  {finding.path}
                </span>
              ) : null}
            </li>
          ))}
        </ul>
      </AlertDescription>
    </Alert>
  );
}

export function OutputFrame(props: OutputFrameProps): ReactElement {
  const {
    kind,
    name,
    value,
    check,
    headerActions,
    footer,
    testId,
    children,
  } = props;
  const [copied, setCopied] = useState<boolean>(false);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const copyText = formatFlowValueForCopy(value);
  const displayName = name.trim().length > 0 ? name : getOutputKindLabel(kind);

  useEffect(() => {
    return (): void => {
      if (timerRef.current !== null) {
        clearTimeout(timerRef.current);
      }
    };
  }, []);

  const handleCopy = useCallback((): void => {
    if (copyText === null || copyText.length === 0) {
      return;
    }
    const clipboard = globalThis.navigator?.clipboard;
    if (clipboard === undefined) {
      return;
    }
    void clipboard
      .writeText(copyText)
      .then(() => {
        setCopied(true);
        if (timerRef.current !== null) {
          clearTimeout(timerRef.current);
        }
        timerRef.current = setTimeout(() => {
          setCopied(false);
        }, 1600);
      })
      .catch(() => {
        setCopied(false);
      });
  }, [copyText]);

  const findings = check?.findings ?? [];

  return (
    <Card testId={testId} className="min-w-0">
      <CardHeader>
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex min-w-0 flex-wrap items-center gap-2">
            <CardTitle className="truncate" testId="output-renderer-name">
              {displayName}
            </CardTitle>
            <Badge tone={getOutputKindTone(kind)} testId="output-renderer-kind">
              {getOutputKindLabel(kind)}
            </Badge>
            <CheckStatusBadge check={check} />
          </div>
          <div className="flex shrink-0 items-center gap-1.5">
            {headerActions}
            {copyText !== null && copyText.length > 0 ? (
              <Button
                variant="ghost"
                size="xs"
                onClick={handleCopy}
                ariaLabel="Copy output"
                testId="output-renderer-copy"
              >
                {copied ? (
                  <Check data-icon="inline-start" aria-hidden="true" />
                ) : (
                  <Copy data-icon="inline-start" aria-hidden="true" />
                )}
                {copied ? 'Copied' : 'Copy'}
              </Button>
            ) : null}
          </div>
        </div>
      </CardHeader>

      <CardContent className="flex min-w-0 flex-col gap-3">
        {value === null ? (
          <p
            data-testid="output-empty-state"
            className="text-xs text-muted-foreground"
          >
            No output submitted.
          </p>
        ) : value === 'Skip' ? (
          <p
            data-testid="output-skipped-state"
            className="text-xs text-muted-foreground"
          >
            Output was skipped.
          </p>
        ) : (
          children
        )}

        {findings.length > 0 ? <OutputCheckFindings findings={findings} /> : null}
      </CardContent>

      {footer !== undefined ? (
        <CardFooter className="justify-between text-[11px] tabular-nums text-muted-foreground">
          {footer}
        </CardFooter>
      ) : null}
    </Card>
  );
}

export function AssetValueSummary(props: {
  readonly asset: AssetHandle;
  readonly apiBaseUrl: string;
}): ReactElement {
  const { asset, apiBaseUrl } = props;
  const downloadUrl = buildAssetDownloadUrl(apiBaseUrl, asset.hash);

  return (
    <div
      data-testid="output-asset-summary"
      className="flex flex-col gap-2 rounded-md bg-muted/50 px-3.5 py-3"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-2">
          <span className="truncate font-mono text-xs font-medium text-foreground">
            {asset.filename}
          </span>
          <Badge tone="neutral">{asset.kind}</Badge>
        </div>
        <a
          href={downloadUrl}
          target="_blank"
          rel="noreferrer"
          data-testid="output-asset-link"
          className="inline-flex items-center gap-1 text-xs font-medium text-primary underline-offset-4 hover:underline"
        >
          <span>Open asset</span>
          <ExternalLink className="size-3" aria-hidden="true" />
        </a>
      </div>
      <dl className="grid grid-cols-[minmax(5rem,auto)_1fr] gap-x-4 gap-y-1 text-xs">
        <dt className="text-muted-foreground">MIME type</dt>
        <dd className="font-mono text-foreground">{asset.mime}</dd>
        <dt className="text-muted-foreground">Size</dt>
        <dd className="tabular-nums text-foreground">
          {formatBytes(asset.size_bytes)}
        </dd>
        <dt className="text-muted-foreground">Digest</dt>
        <dd className="font-mono text-muted-foreground">
          {formatShortSha(asset.hash)}
        </dd>
      </dl>
    </div>
  );
}

export function WorkspaceValueSummary(props: {
  readonly snapshot: GitSnapshot;
  readonly apiBaseUrl: string;
}): ReactElement {
  const { snapshot, apiBaseUrl } = props;
  const diffAsset = snapshot.diff_asset ?? null;

  return (
    <div
      data-testid="output-workspace-summary"
      className="flex flex-col gap-2 rounded-md bg-muted/50 px-3.5 py-3"
    >
      <dl className="grid grid-cols-[minmax(6rem,auto)_1fr] gap-x-4 gap-y-1 text-xs">
        <dt className="text-muted-foreground">Repository</dt>
        <dd className="truncate font-mono text-foreground">
          {snapshot.repo_root}
        </dd>
        <dt className="text-muted-foreground">Commit</dt>
        <dd className="font-mono text-foreground">
          {formatShortSha(snapshot.commit_sha)}
        </dd>
        <dt className="text-muted-foreground">Snapshot ref</dt>
        <dd className="truncate font-mono text-muted-foreground">
          {snapshot.hidden_ref}
        </dd>
        {diffAsset !== null ? (
          <>
            <dt className="text-muted-foreground">Diff</dt>
            <dd className="flex items-center gap-2">
              <a
                href={buildAssetDownloadUrl(apiBaseUrl, diffAsset.hash)}
                target="_blank"
                rel="noreferrer"
                data-testid="output-workspace-diff-link"
                className="inline-flex items-center gap-1 font-mono text-primary underline-offset-4 hover:underline"
              >
                <span>{diffAsset.filename}</span>
                <ExternalLink className="size-3" aria-hidden="true" />
              </a>
              <span className="tabular-nums text-muted-foreground">
                {formatBytes(diffAsset.size_bytes)}
              </span>
            </dd>
          </>
        ) : null}
      </dl>
    </div>
  );
}
