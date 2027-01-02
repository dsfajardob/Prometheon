import { useCallback, useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  EntityVersionDetail,
  EntityVersionSummary,
  PromptTarget,
  VersionDiffResponse,
  VersionedEntityKind,
} from '@prometheon/contracts';
import { createVersionsApiClient } from '@prometheon/domain';
import type { VersionsApiClient } from '@prometheon/domain';
import {
  Badge,
  Button,
  DrawerShell,
  ErrorBanner,
  Icon,
  NativeSelect,
  cn,
  formatDateTime,
  getLocale,
  part,
  translate,
  useI18n,
} from '@prometheon/ui';
import type { NativeSelectOption } from '@prometheon/ui';
import { PromptHistoryPanel } from '../workspace/PromptHistoryPanel';
import type { PromptHistoryClient } from '../workspace/PromptHistoryPanel';

const EMPTY_VERSIONS: readonly EntityVersionSummary[] = [];

export interface VersionHistoryDrawerProps {
  readonly kind: VersionedEntityKind;
  readonly entityId: string;
  readonly entityName: string;
  readonly apiBaseUrl: string;
  readonly versionsClient?: VersionsApiClient | undefined;
  readonly onClose: () => void;
  readonly onRestored?:
    | ((detail: EntityVersionDetail) => void | Promise<void>)
    | undefined;
}

function formatVersionTimestamp(utcMs: number): string {
  try {
    return formatDateTime(utcMs, getLocale());
  } catch {
    return String(utcMs);
  }
}

function extractErrorMessage(err: unknown, fallback: string): string {
  if (err instanceof Error && err.message.trim().length > 0) {
    return err.message;
  }
  return fallback;
}

export function VersionHistoryDrawer(
  props: VersionHistoryDrawerProps,
): ReactElement {
  const {
    kind,
    entityId,
    entityName,
    apiBaseUrl,
    versionsClient,
    onClose,
    onRestored,
  } = props;
  const { t } = useI18n();

  const client = useMemo<VersionsApiClient>(
    () => versionsClient ?? createVersionsApiClient(apiBaseUrl),
    [apiBaseUrl, versionsClient],
  );

  const targetKey = `${kind}:${entityId}`;
  const [versionsState, setVersionsState] = useState<{
    readonly key: string;
    readonly items: readonly EntityVersionSummary[];
  } | null>(null);
  const [selectedRevision, setSelectedRevision] = useState<number | null>(null);
  const [fromRevision, setFromRevision] = useState<number | null>(null);
  const [toRevision, setToRevision] = useState<number | null>(null);
  const [diffState, setDiffState] = useState<{
    readonly key: string;
    readonly value: VersionDiffResponse;
  } | null>(null);
  const [diffError, setDiffError] = useState<string | null>(null);
  const [restoring, setRestoring] = useState<boolean>(false);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [promptHistoryReloadKey, setPromptHistoryReloadKey] =
    useState<number>(0);

  const promptTargets = useMemo<readonly PromptTarget[]>(
    () =>
      kind === 'agent'
        ? [
            { kind: 'agent_system_prompt', agent_id: entityId },
            { kind: 'agent_main_prompt', agent_id: entityId },
          ]
        : [],
    [entityId, kind],
  );

  const promptHistoryClient = useMemo<PromptHistoryClient | null>(() => {
    if (kind !== 'agent' || client.listPromptHistory === undefined) {
      return null;
    }
    return {
      promptHistory: (target: PromptTarget) =>
        client.listPromptHistory !== undefined
          ? client.listPromptHistory(target)
          : Promise.resolve([]),
      restoreVersion: async (_target, revision, ifMatch): Promise<void> => {
        const detail = await client.restoreVersion(
          kind,
          entityId,
          revision,
          ifMatch,
        );
        const refreshed = await client.listVersions(kind, entityId);
        setVersionsState({ key: targetKey, items: refreshed });
        const newLatest = refreshed[0];
        const previous = refreshed[1];
        if (newLatest !== undefined) {
          setSelectedRevision(newLatest.revision);
          setFromRevision(previous?.revision ?? newLatest.revision);
          setToRevision(newLatest.revision);
        }
        await onRestored?.(detail);
      },
    };
  }, [client, entityId, kind, onRestored, targetKey]);

  const versions =
    versionsState !== null && versionsState.key === targetKey
      ? versionsState.items
      : EMPTY_VERSIONS;
  const loadingVersions =
    versionsState === null || versionsState.key !== targetKey;

  const currentDiffKey =
    fromRevision !== null && toRevision !== null
      ? `${targetKey}:${String(fromRevision)}->${String(toRevision)}`
      : null;
  const diff =
    currentDiffKey !== null &&
    diffState !== null &&
    diffState.key === currentDiffKey
      ? diffState.value
      : null;
  const loadingDiff =
    currentDiffKey !== null &&
    (diffState === null || diffState.key !== currentDiffKey) &&
    diffError === null;

  const applyDefaultSelection = useCallback(
    (list: readonly EntityVersionSummary[]): void => {
      const latest = list[0];
      const previous = list[1];
      if (latest === undefined) {
        setSelectedRevision(null);
        setFromRevision(null);
        setToRevision(null);
        return;
      }
      if (previous !== undefined) {
        setSelectedRevision(previous.revision);
        setFromRevision(previous.revision);
        setToRevision(latest.revision);
      } else {
        setSelectedRevision(latest.revision);
        setFromRevision(latest.revision);
        setToRevision(latest.revision);
      }
    },
    [],
  );

  useEffect(() => {
    let cancelled = false;

    void client
      .listVersions(kind, entityId)
      .then((list) => {
        if (cancelled) {
          return;
        }
        setErrorMessage(null);
        setVersionsState({ key: targetKey, items: list });
        applyDefaultSelection(list);
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          setVersionsState({ key: targetKey, items: [] });
          setErrorMessage(
            extractErrorMessage(err, translate(getLocale(), 'versionHistory.loadFailed')),
          );
        }
      });

    return (): void => {
      cancelled = true;
    };
  }, [applyDefaultSelection, client, entityId, kind, targetKey]);

  useEffect(() => {
    if (
      fromRevision === null ||
      toRevision === null ||
      currentDiffKey === null
    ) {
      return undefined;
    }
    let cancelled = false;
    const keyForRequest = currentDiffKey;

    void client
      .diffVersions(kind, entityId, fromRevision, toRevision)
      .then((result) => {
        if (!cancelled) {
          setDiffError(null);
          setDiffState({ key: keyForRequest, value: result });
        }
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          const msg = extractErrorMessage(
            err,
            translate(getLocale(), 'versionHistory.compareFailed'),
          );
          setDiffError(msg);
          setErrorMessage(msg);
        }
      });

    return (): void => {
      cancelled = true;
    };
  }, [client, currentDiffKey, entityId, fromRevision, kind, toRevision]);

  const latestRevision = versions[0]?.revision ?? null;
  const canRestoreSelected =
    selectedRevision !== null &&
    latestRevision !== null &&
    selectedRevision !== latestRevision &&
    !restoring;

  const revisionOptions = useMemo<readonly NativeSelectOption[]>(
    () =>
      versions.map((ver, idx) => ({
        value: String(ver.revision),
        label:
          idx === 0
            ? `v${String(ver.revision)} (Current)`
            : `v${String(ver.revision)}`,
      })),
    [versions],
  );

  const handleSelectVersion = (ver: EntityVersionSummary): void => {
    setSelectedRevision(ver.revision);
    if (latestRevision === null) {
      return;
    }
    setDiffError(null);
    if (ver.revision !== latestRevision) {
      setFromRevision(ver.revision);
      setToRevision(latestRevision);
    } else if (versions[1] !== undefined) {
      setFromRevision(versions[1].revision);
      setToRevision(latestRevision);
    }
  };

  const handleRestore = async (): Promise<void> => {
    if (selectedRevision === null || selectedRevision === latestRevision) {
      return;
    }
    setRestoring(true);
    setErrorMessage(null);
    setDiffError(null);
    try {
      const detail = await client.restoreVersion(
        kind,
        entityId,
        selectedRevision,
      );
      const refreshed = await client.listVersions(kind, entityId);
      setVersionsState({ key: targetKey, items: refreshed });
      const newLatest = refreshed[0];
      const previous = refreshed[1];
      if (newLatest !== undefined) {
        setSelectedRevision(newLatest.revision);
        setFromRevision(previous?.revision ?? newLatest.revision);
        setToRevision(newLatest.revision);
      }
      setPromptHistoryReloadKey((prev) => prev + 1);
      await onRestored?.(detail);
    } catch (err: unknown) {
      setErrorMessage(
        extractErrorMessage(err, translate(getLocale(), 'versionHistory.restoreFailed')),
      );
    } finally {
      setRestoring(false);
    }
  };

  const kindLabel = t(kind === 'agent' ? 'versionHistory.kind.agent' : 'versionHistory.kind.flow');

  return (
    <DrawerShell
      title={`${t('versionHistory.title')} · ${entityName}`}
      subtitle={`${kindLabel} · ${entityId}`}
      onClose={onClose}
      testId="version-history-drawer"
      defaultWidth={500}
      minWidth={380}
      maxWidth={640}
    >
      <div className="flex flex-col gap-4">
        {errorMessage !== null ? (
          <ErrorBanner
            title={t('versionHistory.error')}
            messages={[errorMessage]}
            onDismiss={(): void => {
              setErrorMessage(null);
            }}
            testId="version-history-error"
          />
        ) : null}

        {loadingVersions ? (
          <p
            data-testid="version-history-loading"
            className="py-6 text-xs text-muted-foreground"
          >
            {t('versionHistory.loading')}
          </p>
        ) : versions.length === 0 ? (
          <div
            {...part('empty')}
            data-testid="version-history-empty"
            className="rounded-lg border border-border bg-card p-4 text-xs text-muted-foreground"
          >
            {t('versionHistory.empty')}
          </div>
        ) : (
          <>
            <section
              aria-label={t('versionHistory.saved')}
              className="flex flex-col gap-2"
            >
              <div className="flex items-center justify-between gap-2">
                <h3 className="flex items-center gap-1.5 text-xs font-medium text-foreground">
                  <Icon name="history" className="size-3.5 text-muted-foreground" aria-hidden="true" />
                  <span>{t('versionHistory.saved')}</span>
                  <span className="tabular-nums text-muted-foreground">
                    ({String(versions.length)})
                  </span>
                </h3>
              </div>

              <ul
                data-testid="version-history-list"
                className="flex max-h-60 flex-col gap-1.5 overflow-y-auto pr-0.5"
              >
                {versions.map((ver, idx) => {
                  const isLatest = idx === 0;
                  const isSelected = selectedRevision === ver.revision;
                  return (
                    <li key={ver.revision}>
                      <button
                        {...part('row', { state: { selected: isSelected } })}
                        type="button"
                        data-testid={`version-item-${String(ver.revision)}`}
                        data-selected={isSelected ? 'true' : 'false'}
                        aria-pressed={isSelected}
                        onClick={(): void => {
                          handleSelectVersion(ver);
                        }}
                        className={cn(
                          'flex w-full cursor-pointer flex-col gap-1 rounded-lg border px-3 py-2 text-left transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
                          isSelected
                            ? 'border-primary/50 bg-primary/8'
                            : 'border-border bg-card hover:bg-muted/50',
                        )}
                      >
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <div className="flex items-center gap-1.5">
                            <Badge
                              tone={isLatest ? 'info' : 'neutral'}
                              className="font-mono tabular-nums"
                              testId={`version-badge-${String(ver.revision)}`}
                            >
                              {`v${String(ver.revision)}`}
                            </Badge>
                            {isLatest ? (
                              <span className="text-2xs font-medium text-status-running">
                                {t('versionHistory.current')}
                              </span>
                            ) : null}
                            {ver.restored_from !== undefined &&
                            ver.restored_from !== null ? (
                              <span
                                data-testid={`version-restored-from-${String(ver.revision)}`}
                                className="text-2xs tabular-nums text-status-accent"
                              >
                                {t('versionHistory.restoredFrom', { n: ver.restored_from })}
                              </span>
                            ) : null}
                          </div>
                          <time className="text-2xs tabular-nums text-muted-foreground">
                            {formatVersionTimestamp(ver.saved_at_utc_ms)}
                          </time>
                        </div>
                        <p className="text-xs leading-relaxed text-foreground">
                          {ver.summary}
                        </p>
                      </button>
                    </li>
                  );
                })}
              </ul>
            </section>

            <section
              {...part('card')}
              aria-label={t('versionHistory.restoreSelected')}
              className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border bg-card px-3 py-2.5"
            >
              <span className="text-xs tabular-nums text-muted-foreground">
                {selectedRevision !== null &&
                selectedRevision !== latestRevision
                  ? t('versionHistory.selected', { n: selectedRevision })
                  : t('versionHistory.selectEarlier')}
              </span>
              <Button
                type="button"
                variant="primary"
                size="sm"
                disabled={!canRestoreSelected}
                onClick={(): void => {
                  void handleRestore();
                }}
                testId="version-restore-button"
              >
                <Icon name="rotate-ccw" className="size-3.5" aria-hidden="true" />
                <span>
                  {restoring ? t('versionHistory.restoring') : t('versionHistory.restore')}
                </span>
              </Button>
            </section>

            <section
              aria-label={t('versionHistory.compare')}
              className="flex flex-col gap-3 border-t border-border pt-3"
            >
              <div className="grid grid-cols-2 gap-2">
                <NativeSelect
                  id="version-diff-from"
                  label={t('versionHistory.compareFrom')}
                  value={fromRevision !== null ? String(fromRevision) : ''}
                  onChange={(raw): void => {
                    const parsed = Number.parseInt(raw, 10);
                    if (Number.isFinite(parsed)) {
                      setDiffError(null);
                      setFromRevision(parsed);
                    }
                  }}
                  options={revisionOptions}
                  testId="version-diff-from-select"
                />
                <NativeSelect
                  id="version-diff-to"
                  label={t('versionHistory.compareTo')}
                  value={toRevision !== null ? String(toRevision) : ''}
                  onChange={(raw): void => {
                    const parsed = Number.parseInt(raw, 10);
                    if (Number.isFinite(parsed)) {
                      setDiffError(null);
                      setToRevision(parsed);
                    }
                  }}
                  options={revisionOptions}
                  testId="version-diff-to-select"
                />
              </div>

              {loadingDiff ? (
                <p
                  data-testid="version-diff-loading"
                  className="text-xs text-muted-foreground"
                >
                  {t('versionHistory.computing')}
                </p>
              ) : diff === null || diff.entries.length === 0 ? (
                <p
                  {...part('well')}
                  data-testid="version-diff-empty"
                  className="rounded-md border border-border bg-muted/30 px-3 py-2 text-xs text-muted-foreground"
                >
                  {fromRevision !== null && toRevision !== null
                    ? t('versionHistory.noDiff', { from: fromRevision, to: toRevision })
                    : t('versionHistory.selectTwo')}
                </p>
              ) : (
                <ul
                  data-testid="version-diff-list"
                  className="flex flex-col gap-2"
                >
                  {diff.entries.map((entry) => (
                    <li
                      {...part('card')}
                      key={entry.field}
                      data-testid={`version-diff-entry-${entry.field}`}
                      className="rounded-lg border border-border bg-card p-2.5"
                    >
                      <div className="mb-2 flex items-center justify-between gap-2">
                        <code className="truncate font-mono text-2xs font-medium text-foreground">
                          {entry.field}
                        </code>
                      </div>
                      <div className="grid grid-cols-2 gap-2 text-xs">
                        <div
                          {...part('code')}
                          className={cn(
                            'min-w-0 rounded-md border p-2',
                            entry.before !== undefined && entry.before !== null
                              ? 'border-status-error/25 bg-status-error/8'
                              : 'border-border bg-muted/30',
                          )}
                        >
                          <div className="mb-1 text-3xs font-medium uppercase tracking-wide text-muted-foreground">
                            {t('mediaCompare.before')}
                          </div>
                          <pre className="whitespace-pre-wrap break-words font-mono text-2xs text-foreground">
                            {entry.before ?? '—'}
                          </pre>
                        </div>
                        <div
                          {...part('code')}
                          className={cn(
                            'min-w-0 rounded-md border p-2',
                            entry.after !== undefined && entry.after !== null
                              ? 'border-status-success/25 bg-status-success/8'
                              : 'border-border bg-muted/30',
                          )}
                        >
                          <div className="mb-1 text-3xs font-medium uppercase tracking-wide text-muted-foreground">
                            {t('mediaCompare.after')}
                          </div>
                          <pre className="whitespace-pre-wrap break-words font-mono text-2xs text-foreground">
                            {entry.after ?? '—'}
                          </pre>
                        </div>
                      </div>
                    </li>
                  ))}
                </ul>
              )}
            </section>
          </>
        )}

        {promptHistoryClient !== null ? (
          <section
            aria-label={t('versionHistory.promptChanges')}
            data-testid="version-history-prompt-section"
            className="flex flex-col gap-2 border-t border-border pt-3"
          >
            <h3 className="text-xs font-medium text-foreground">
              {t('versionHistory.promptChanges')}
            </h3>
            <PromptHistoryPanel
              client={promptHistoryClient}
              targets={promptTargets}
              reloadKey={promptHistoryReloadKey}
            />
          </section>
        ) : null}
      </div>
    </DrawerShell>
  );
}
